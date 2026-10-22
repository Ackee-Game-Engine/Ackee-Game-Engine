//! The networked arena in Rust. `samples/net_arena_cpp` implements the same components in
//! C++20 under the same module name, so a C++ server takes Rust clients and the other way
//! round; both run the shared scene in `samples/net_arena_assets`.
//!
//! Controls: W/S move, A/D strafe, the arrows (or Q/E) turn, Space shoots.
//!
//! - `GameMode` spawns a player for every client that joins, owned by that client (and one
//!   for the local player when playing alone or hosting).
//! - `Player` moves with its owner's input on the server and, predicted, on the owning client.
//!   Shots are a `server` RPC, so the server judges them against the world the shooter saw
//!   (lag compensation). A kill scores for the shooter, and the victim's death reaches every
//!   machine as a `multicast` RPC that turns its body into a ragdoll; it respawns after three
//!   seconds, which clients hear about through a RepNotify.
//! - `Pickup` gems give a point and some health; clients learn they were taken or came back
//!   through a RepNotify function.
//! - `ArenaCamera` follows the local player.
//!
//! Directions come from sines and cosines rather than quaternion rotation, so the C++ and Rust
//! versions compute the same bits.

use ackee::prelude::*;

/// Where the players stand when they spawn: evenly around a circle, facing the middle.
const SPAWN_POINTS: i32 = 16;
const SPAWN_RADIUS: f32 = 11.0;
/// The layers a shot hits: not the ragdoll bodies' (default) layer.
const SHOT_LAYERS: &[&str] = &["arena", "crate", "player"];
const PICKUPS: [&str; 3] = ["Pickup1", "Pickup2", "Pickup3"];
/// Degree conversions spelled out, as the C++ version computes them.
const RADIANS_PER_DEGREE: f32 = std::f32::consts::PI / 180.0;
const DEGREES_PER_RADIAN: f32 = 180.0 / std::f32::consts::PI;

/// The world direction a yaw (degrees left of -Z) faces.
fn forward(yaw_degrees: f32) -> Vec3 {
    let yaw = yaw_degrees * RADIANS_PER_DEGREE;
    Vec3::new(-yaw.sin(), 0.0, -yaw.cos())
}

/// `degrees` brought into `[-180, 180)`, where the replicated yaw is quantized.
fn wrap_degrees(degrees: f32) -> f32 {
    (degrees + 180.0).rem_euclid(360.0) - 180.0
}

/// A rotation of `yaw_degrees` about +Y, built from its half-angle sine and cosine.
fn yaw_rotation(yaw_degrees: f32) -> Quat {
    let half = yaw_degrees * RADIANS_PER_DEGREE * 0.5;
    Quat::from_xyzw(0.0, half.sin(), 0.0, half.cos())
}

/// Spawn point `slot` (wrapping) and the yaw that faces the middle from it.
fn spawn_point(slot: i32) -> (Vec3, f32) {
    let degrees = (slot.rem_euclid(SPAWN_POINTS) as f32) * (360.0 / SPAWN_POINTS as f32);
    let angle = degrees * RADIANS_PER_DEGREE;
    (
        Vec3::new(angle.sin() * SPAWN_RADIUS, 1.0, angle.cos() * SPAWN_RADIUS),
        degrees,
    )
}

/// Runs the match: spawns players and draws the HUD.
#[derive(Component, Debug, Default)]
pub struct GameMode {
    /// The next spawn point to hand out.
    #[property]
    next_slot: i32,
}

impl GameMode {
    fn spawn_player(&mut self, ctx: &mut Context<'_>, owner: NetOwner) {
        let (position, _) = spawn_point(self.next_slot);
        if ctx
            .net_spawn("prefabs/player.ron", position, owner)
            .is_some()
        {
            self.next_slot += 1;
        }
    }
}

impl Behaviour for GameMode {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if matches!(ctx.net_mode(), NetMode::Standalone | NetMode::ListenServer) {
            self.spawn_player(ctx, NetOwner::Server);
        }
    }

    fn on_client_connected(&mut self, ctx: &mut Context<'_>, client: u32) {
        self.spawn_player(ctx, NetOwner::Client(client));
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let screen = ctx.ui_screen_size();
        let white = Color::rgb(1.0, 1.0, 1.0);
        if ctx.global("has_view") > 0.5 {
            let text = format!(
                "Health {}   Score {}",
                ctx.global("my_health") as i32,
                ctx.global("my_score") as i32
            );
            ctx.ui_text(Vec2::new(16.0, 16.0), 24.0, &text, white, Align::Left);
            ctx.ui_text(
                Vec2::new(screen.x * 0.5, screen.y * 0.5 - 12.0),
                24.0,
                "+",
                white,
                Align::Center,
            );
        } else {
            let text = match ctx.net_mode() {
                NetMode::DedicatedServer => "Dedicated server",
                _ => "Waiting to spawn",
            };
            ctx.ui_text(Vec2::new(16.0, 16.0), 24.0, text, white, Align::Left);
        }
    }
}

/// A player: moves, turns and shoots with its owner's input.
#[derive(Component, Debug)]
pub struct Player {
    #[property]
    move_speed: f32,
    /// Degrees per second at full turn.
    #[property]
    turn_speed: f32,
    #[property]
    gravity: f32,
    #[property]
    damage: i32,
    /// Degrees left of -Z the player faces, in `[-180, 180)`, replicated to about a fiftieth of
    /// a degree.
    #[property(replicated, quantize(-180.0, 180.0, 14))]
    yaw_degrees: f32,
    #[property(replicated)]
    vertical_speed: f32,
    #[property(replicated)]
    health: i32,
    #[property(replicated)]
    score: i32,
    #[property(replicated, notify = on_dead)]
    dead: bool,
    /// Whether it walked this tick, for the animation other machines show.
    #[property(replicated)]
    moving: bool,
    /// Server: seconds until a dead player respawns, and where.
    #[property]
    respawn_in: f32,
    #[property]
    home: Vec3,
    #[property]
    home_yaw: f32,
    /// Owning machine: seconds until the next shot.
    #[property]
    cooldown: f32,
    /// Server: shots judged, and how many hit a player.
    #[property]
    shots: i32,
    #[property]
    hits: i32,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            move_speed: 5.0,
            turn_speed: 120.0,
            gravity: 20.0,
            damage: 25,
            yaw_degrees: 0.0,
            vertical_speed: 0.0,
            health: 100,
            score: 0,
            dead: false,
            moving: false,
            respawn_in: 0.0,
            home: Vec3::ZERO,
            home_yaw: 0.0,
            cooldown: 0.0,
            shots: 0,
            hits: 0,
        }
    }
}

/// The robot body under a player or the gem under a pickup.
fn first_child(ctx: &Context<'_>, entity: Entity) -> Option<Entity> {
    ctx.children_of(entity).first().copied()
}

#[ackee::functions]
impl Player {
    /// Server RPC: a shot from `origin` along `direction`, judged where the shooter saw the
    /// world. Hits hurt players and push crates.
    #[function(server, reliable)]
    fn fire(&mut self, ctx: &mut Context<'_>, origin: Vec3, direction: Vec3) {
        let me = ctx.entity();
        let Some(transform) = ctx.transform_of(me) else {
            return;
        };
        // A shot from somewhere else, or from beyond the grave, is ignored.
        if self.dead || (origin - transform.translation).length() > 2.0 || direction.length() < 0.5
        {
            return;
        }
        let direction = direction.normalize();
        self.shots += 1;
        ctx.set_global("shots", ctx.global("shots") + 1.0);
        // The shot's sound, from the muzzle: a container's voice, occluded by the arena's walls
        // and ducking the ambience (Phase 40; the project's `[audio]`).
        ctx.play_container_at("sounds/shot.sound.ron", origin, 1.0);
        let mask = ctx.layer_mask(SHOT_LAYERS);
        let Some(hit) = ctx.raycast_layers(origin, direction, 60.0, Some(me), mask) else {
            return;
        };
        if ctx.field(hit.entity, "Player", "health").is_some() {
            let killed = ctx.call_function(
                hit.entity,
                "Player",
                "take_damage",
                &[Value::I32(self.damage), Value::Vec3(direction)],
            );
            self.hits += 1;
            ctx.set_global("hits", ctx.global("hits") + 1.0);
            if killed == Some(Some(Value::Bool(true))) {
                self.score += 1;
                ctx.set_global("kills", ctx.global("kills") + 1.0);
            }
        } else {
            ctx.apply_impulse_at_point(hit.entity, direction * 25.0, hit.point);
        }
    }

    /// Server: takes a hit. Returns whether it killed.
    #[function]
    fn take_damage(&mut self, ctx: &mut Context<'_>, amount: i32, direction: Vec3) -> bool {
        if self.dead {
            return false;
        }
        self.health -= amount;
        if self.health > 0 {
            return false;
        }
        self.health = 0;
        self.dead = true;
        self.respawn_in = 3.0;
        self.rpc_die(ctx, direction);
        true
    }

    /// Multicast RPC: the body goes limp and is thrown along `direction`, on every machine.
    #[function(multicast, reliable)]
    fn die(&mut self, ctx: &mut Context<'_>, direction: Vec3) {
        let me = ctx.entity();
        let Some(body) = first_child(ctx, me) else {
            return;
        };
        ctx.ragdoll_set_mode(body, RagdollMode::Dynamic, 0.1);
        if let (Some(bone), Some(transform)) =
            (ctx.ragdoll_bone_index(body, "spine"), ctx.transform_of(me))
        {
            ctx.ragdoll_apply_impulse(body, bone, direction * 30.0, transform.translation);
        }
    }

    /// RepNotify of `dead` (and called by the server itself): back on its feet on respawn.
    #[function]
    fn on_dead(&mut self, ctx: &mut Context<'_>) {
        if self.dead {
            return;
        }
        let me = ctx.entity();
        if let Some(body) = first_child(ctx, me) {
            ctx.ragdoll_set_mode(body, RagdollMode::Kinematic, 0.0);
        }
    }

    fn respawn(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.health = 100;
        self.dead = false;
        self.vertical_speed = 0.0;
        self.yaw_degrees = self.home_yaw;
        ctx.set_transform_of(
            me,
            &Transform {
                translation: self.home,
                rotation: yaw_rotation(self.yaw_degrees),
                ..Default::default()
            },
        );
        self.on_dead(ctx);
    }
}

impl Behaviour for Player {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        if !ctx.net_has_authority(me) {
            return;
        }
        // Face the middle from where the game mode put us, and come back here on respawn.
        let position = ctx.transform().translation;
        self.home = position;
        self.home_yaw = position.x.atan2(position.z) * DEGREES_PER_RADIAN;
        self.yaw_degrees = self.home_yaw;
        ctx.transform_mut().rotation = yaw_rotation(self.yaw_degrees);
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        let me = ctx.entity();
        let authority = ctx.net_has_authority(me);
        let local = ctx.net_is_locally_controlled(me);
        // Other players on a client are shown where the server had them.
        if !authority && !local {
            return;
        }
        if self.dead {
            if authority {
                self.respawn_in -= step;
                if self.respawn_in <= 0.0 {
                    self.respawn(ctx);
                }
            }
            return;
        }

        self.yaw_degrees =
            wrap_degrees(self.yaw_degrees - ctx.axis("Turn") * self.turn_speed * step);
        let ahead = forward(self.yaw_degrees);
        let right = Vec3::new(-ahead.z, 0.0, ahead.x);
        let mut direction = ahead * ctx.axis("MoveY") + right * ctx.axis("MoveX");
        if direction.length() > 1.0 {
            direction = direction.normalize();
        }
        // Walk, then fall, as two moves: a single move angled into the floor sometimes loses
        // its horizontal part against the ground.
        if direction != Vec3::ZERO {
            ctx.move_character(direction * (self.move_speed * step), step);
        }
        self.vertical_speed -= self.gravity * step;
        if let Some(movement) = ctx.move_character(Vec3::Y * (self.vertical_speed * step), step)
            && movement.grounded
            && self.vertical_speed < 0.0
        {
            self.vertical_speed = -1.0;
        }
        self.moving = direction.length() > 0.1;
        ctx.transform_mut().rotation = yaw_rotation(self.yaw_degrees);

        // The owner shoots; the server judges the shot.
        self.cooldown = (self.cooldown - step).max(0.0);
        if local && self.cooldown <= 0.0 && ctx.action_pressed("Fire") {
            self.cooldown = 0.25;
            let eye = ctx.transform().translation + Vec3::Y * 0.6;
            self.rpc_fire(ctx, eye, ahead);
        }

        // The server hands out pickups.
        if authority {
            let position = ctx.transform().translation;
            for name in PICKUPS {
                let Some(pickup) = ctx.find_entity(name) else {
                    continue;
                };
                let Some(at) = ctx.transform_of(pickup) else {
                    continue;
                };
                let flat = Vec3::new(
                    at.translation.x - position.x,
                    0.0,
                    at.translation.z - position.z,
                );
                if flat.length() < 1.2
                    && ctx.call_function(pickup, "Pickup", "take", &[])
                        == Some(Some(Value::Bool(true)))
                {
                    self.score += 1;
                    self.health = (self.health + 25).min(100);
                }
            }
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        if !self.dead
            && let Some(body) = first_child(ctx, me)
        {
            let clip = if self.moving { "Walk" } else { "Idle" };
            ctx.play_animation(body, clip, 0.2, true);
        }
        if ctx.net_is_locally_controlled(me) {
            let position = ctx.transform().translation;
            ctx.set_global("has_view", 1.0);
            ctx.set_global("view_x", f64::from(position.x));
            ctx.set_global("view_y", f64::from(position.y));
            ctx.set_global("view_z", f64::from(position.z));
            ctx.set_global("view_yaw", f64::from(self.yaw_degrees));
            ctx.set_global("my_health", f64::from(self.health));
            ctx.set_global("my_score", f64::from(self.score));
        }
    }

    fn on_client_disconnected(&mut self, ctx: &mut Context<'_>, client: u32) {
        let me = ctx.entity();
        if ctx.net_has_authority(me) && ctx.net_owner(me) == Some(NetOwner::Client(client)) {
            ctx.despawn(me);
        }
    }
}

/// A gem that gives a point and some health, and comes back after a while.
#[derive(Component, Debug)]
pub struct Pickup {
    #[property(replicated, notify = on_available)]
    available: bool,
    #[property]
    respawn_seconds: f32,
    /// Server: seconds until it comes back.
    #[property]
    timer: f32,
    /// Degrees the gem has spun.
    #[property]
    spin: f32,
    /// Times this machine saw it change.
    #[property]
    changes: i32,
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            available: true,
            respawn_seconds: 8.0,
            timer: 0.0,
            spin: 0.0,
            changes: 0,
        }
    }
}

#[ackee::functions]
impl Pickup {
    /// Server: takes the gem if it is there.
    #[function]
    fn take(&mut self, ctx: &mut Context<'_>) -> bool {
        if !self.available {
            return false;
        }
        self.available = false;
        self.timer = self.respawn_seconds;
        ctx.set_global("pickups", ctx.global("pickups") + 1.0);
        self.on_available(ctx);
        true
    }

    /// RepNotify of `available` (and called by the server itself).
    #[function]
    fn on_available(&mut self, ctx: &mut Context<'_>) {
        self.changes += 1;
        if !self.available {
            ctx.play_sound("sounds/pickup.wav", 0.7);
        }
    }
}

impl Behaviour for Pickup {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        let me = ctx.entity();
        if self.available || !ctx.net_has_authority(me) {
            return;
        }
        self.timer -= step;
        if self.timer <= 0.0 {
            self.available = true;
            self.on_available(ctx);
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let Some(gem) = first_child(ctx, me) else {
            return;
        };
        self.spin = (self.spin + 90.0 * dt) % 360.0;
        let size = if self.available { 0.5 } else { 0.0 };
        ctx.set_local_transform_of(
            gem,
            &Transform {
                translation: Vec3::ZERO,
                rotation: yaw_rotation(self.spin),
                scale: Vec3::splat(size),
            },
        );
    }
}

/// Follows the local player from behind and above; looks over the arena otherwise. It starts
/// the arena's ambience bed, which is heard wherever the camera is and which the gunfire ducks
/// (Phase 40).
#[derive(Component, Debug)]
pub struct ArenaCamera {
    #[property]
    distance: f32,
    #[property]
    height: f32,
    /// The ambience bed's handle; zero before it is started.
    #[property]
    hum: u32,
}

impl Default for ArenaCamera {
    fn default() -> Self {
        Self {
            distance: 7.0,
            height: 4.0,
            hum: 0,
        }
    }
}

impl Behaviour for ArenaCamera {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if self.hum == 0 && ctx.has_heard() {
            self.hum = ctx.play_container("sounds/arena_hum.sound.ron", 1.0).0;
        }
        if ctx.global("has_view") < 0.5 {
            return;
        }
        let target = Vec3::new(
            ctx.global("view_x") as f32,
            ctx.global("view_y") as f32,
            ctx.global("view_z") as f32,
        );
        let ahead = forward(ctx.global("view_yaw") as f32);
        let eye = target - ahead * self.distance + Vec3::Y * self.height;
        let look = target + ahead * 4.0;
        ctx.set_transform(
            &Transform {
                translation: eye,
                ..Default::default()
            }
            .looking_at(look, Vec3::Y),
        );
    }
}

ackee::module!("net_arena", [GameMode, Player, Pickup, ArenaCamera]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_points_face_the_middle() {
        for slot in 0..SPAWN_POINTS {
            let (position, yaw) = spawn_point(slot);
            let to_middle = Vec3::new(-position.x, 0.0, -position.z).normalize();
            assert!((forward(yaw) - to_middle).length() < 1e-4, "slot {slot}");
        }
        assert_eq!(spawn_point(SPAWN_POINTS).0, spawn_point(0).0);
    }

    #[test]
    fn yaw_wraps_into_a_half_open_turn() {
        assert_eq!(wrap_degrees(0.0), 0.0);
        assert_eq!(wrap_degrees(190.0), -170.0);
        assert_eq!(wrap_degrees(-190.0), 170.0);
        assert_eq!(wrap_degrees(180.0), -180.0);
        assert!((forward(wrap_degrees(725.0)) - forward(5.0)).length() < 1e-4);
    }

    #[test]
    fn yaw_rotation_turns_minus_z_to_forward() {
        for yaw in [0.0, 30.0, -90.0, 180.0] {
            let turned = yaw_rotation(yaw) * Vec3::NEG_Z;
            assert!((turned - forward(yaw)).length() < 1e-5, "{yaw}");
        }
    }
}
