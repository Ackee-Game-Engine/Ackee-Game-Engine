//! The first-person shooter template (Phase 91a), in Rust: a firing range.
//!
//! `ackee new my_game --template fps --lang rust` copies this project, with the starter pack and
//! the range in `assets/`; `samples/starter_fps_cpp` and `samples/starter_fps_graph` are the same
//! game in C++ and as graphs, and the three play a replay to the same numbers.
//!
//! - [`Player`] walks, jumps, looks and shoots: a ray from the eye, and an effect on what it hits.
//! - [`Range`] runs the round's clock and draws the heads-up display.
//! - [`Target`] scores, sinks and stands up again when its health (an attribute) runs out.
//!
//! The components update in the order `module!` lists them (alphabetical, so the graph version,
//! whose graphs load by file name, updates in the same order). Every value that lasts from one
//! frame to the next is a property or a global, so saves keep it and the editor shows it.

use ackee::prelude::*;

/// How far above the capsule's centre the eye (and the camera) is, metres.
const EYE: f32 = 0.7;

/// Walks, jumps, looks and shoots.
#[derive(Component, Debug)]
pub struct Player {
    /// Metres a second.
    #[property]
    move_speed: f32,
    #[property]
    jump_speed: f32,
    #[property]
    gravity: f32,
    /// Radians a second the arrow keys and the stick turn the view.
    #[property]
    turn_speed: f32,
    /// Radians a pixel of mouse movement turns the view.
    #[property]
    mouse_sensitivity: f32,
    /// Rounds a magazine holds.
    #[property]
    magazine: i32,
    /// Seconds between shots while the trigger is held.
    #[property]
    fire_interval: f32,
    #[property]
    reload_seconds: f32,
    /// How far a shot reaches, metres.
    #[property]
    range: f32,
    #[property]
    yaw: f32,
    #[property]
    pitch: f32,
    #[property]
    vertical_velocity: f32,
    #[property]
    grounded: bool,
    #[property]
    ammo: i32,
    /// Seconds until the next shot may be fired.
    #[property]
    cooldown: f32,
    /// Seconds of the reload left; zero when not reloading.
    #[property]
    reloading: f32,
    #[property]
    spawn_point: Vec3,
    #[property]
    initialized: bool,
}

impl Default for Player {
    fn default() -> Self {
        Self {
            move_speed: 5.0,
            jump_speed: 6.0,
            gravity: 18.0,
            turn_speed: 2.0,
            mouse_sensitivity: 0.0025,
            magazine: 12,
            fire_interval: 0.15,
            reload_seconds: 1.2,
            range: 60.0,
            yaw: 0.0,
            pitch: 0.0,
            vertical_velocity: 0.0,
            grounded: false,
            ammo: 0,
            cooldown: 0.0,
            reloading: 0.0,
            spawn_point: Vec3::ZERO,
            initialized: false,
        }
    }
}

impl Player {
    fn count(ctx: &mut Context<'_>, global: &str) {
        let value = ctx.global(global) + 1.0;
        ctx.set_global(global, value);
    }

    fn start_reload(&mut self, ctx: &mut Context<'_>) {
        self.reloading = self.reload_seconds;
        ctx.play_sound("sounds/reload.wav", 0.6);
        Self::count(ctx, "reloads");
    }

    /// One shot: a ray from the eye along the view, sparks where it lands, and the shot's
    /// effect on a target it hits.
    fn fire(&mut self, ctx: &mut Context<'_>) {
        self.ammo -= 1;
        self.cooldown = self.fire_interval;
        Self::count(ctx, "shots");
        ctx.play_sound("sounds/shoot.wav", 0.6);
        let at = ctx.transform().translation;
        let origin = Vec3::new(at.x, at.y + EYE, at.z);
        let level = self.pitch.cos();
        let direction = Vec3::new(
            -self.yaw.sin() * level,
            self.pitch.sin(),
            -self.yaw.cos() * level,
        );
        let me = ctx.entity();
        let Some(hit) = ctx.raycast_layers(origin, direction, self.range, Some(me), LayerMask::ALL)
        else {
            return;
        };
        ctx.spawn_prefab(
            "effects/sparks.ron",
            &Transform::from_xyz(hit.point.x, hit.point.y, hit.point.z),
        );
        if ctx.has_tag(hit.entity, "Target") {
            ctx.apply_effect(hit.entity, "fps/shot.effect.ron", false);
            Self::count(ctx, "hits");
            ctx.play_sound("sounds/hit.wav", 0.7);
        }
    }
}

impl Behaviour for Player {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.initialized {
            self.initialized = true;
            self.spawn_point = ctx.transform().translation;
            self.ammo = self.magazine;
            ctx.capture_mouse(true);
        }

        // Look: the keys and the stick turn at a speed, the mouse by how far it moved.
        let mouse = ctx.mouse_delta();
        self.yaw =
            self.yaw - ctx.axis("Turn") * self.turn_speed * dt - mouse.x * self.mouse_sensitivity;
        self.pitch = (self.pitch + ctx.axis("LookUp") * self.turn_speed * dt
            - mouse.y * self.mouse_sensitivity)
            .clamp(-1.4, 1.4);
        ctx.transform_mut().rotation = Quat::from_rotation_y(self.yaw);
        if let Some(camera) = ctx.find_entity("Camera") {
            let eye = Transform {
                translation: Vec3::new(0.0, EYE, 0.0),
                rotation: Quat::from_rotation_x(self.pitch),
                scale: Vec3::ONE,
            };
            ctx.set_local_transform_of(camera, &eye);
        }

        // Walk where the view faces, at most at full speed on a diagonal.
        let sin = self.yaw.sin();
        let cos = self.yaw.cos();
        let forward = ctx.axis("MoveForward");
        let right = ctx.axis("MoveRight");
        let mut x = -sin * forward + cos * right;
        let mut z = -cos * forward - sin * right;
        let length = (x * x + z * z).sqrt();
        if length > 1.0 {
            x /= length;
            z /= length;
        }
        self.vertical_velocity -= self.gravity * dt;
        if self.grounded && ctx.action_pressed("Jump") {
            self.vertical_velocity = self.jump_speed;
            ctx.play_sound("sounds/jump.wav", 0.5);
        }
        let stride = self.move_speed * dt;
        let desired = Vec3::new(x * stride, self.vertical_velocity * dt, z * stride);
        self.grounded = ctx.move_character(desired, dt).is_some_and(|m| m.grounded);
        if self.grounded && self.vertical_velocity < 0.0 {
            self.vertical_velocity = -1.0;
        }

        // The rifle: a reload runs out its time, R reloads early, an empty magazine reloads
        // itself, and a held trigger fires every `fire_interval`.
        self.cooldown = (self.cooldown - dt).max(0.0);
        if self.reloading > 0.0 {
            self.reloading -= dt;
            if self.reloading <= 0.0 {
                self.reloading = 0.0;
                self.ammo = self.magazine;
            }
        } else if ctx.action_pressed("Reload") && self.ammo < self.magazine {
            self.start_reload(ctx);
        } else if ctx.action_down("Fire") && self.cooldown <= 0.0 {
            if self.ammo > 0 {
                self.fire(ctx);
            } else {
                self.start_reload(ctx);
            }
        }
        ctx.set_global("ammo", f64::from(self.ammo));
        ctx.set_global("reloading", if self.reloading > 0.0 { 1.0 } else { 0.0 });

        // Off the edge of the world: back to the start.
        if ctx.transform().translation.y < -10.0 {
            let mut back = ctx.transform();
            back.translation = self.spawn_point;
            ctx.set_transform(&back);
            self.vertical_velocity = 0.0;
        }
    }
}

/// The round: a clock that runs down, and the heads-up display.
#[derive(Component, Debug)]
pub struct Range {
    #[property]
    round_seconds: f32,
    #[property]
    time_left: f32,
    #[property]
    started: bool,
    #[property]
    over: bool,
}

impl Default for Range {
    fn default() -> Self {
        Self {
            round_seconds: 90.0,
            time_left: 0.0,
            started: false,
            over: false,
        }
    }
}

impl Behaviour for Range {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started {
            self.started = true;
            self.time_left = self.round_seconds;
        }
        if !self.over {
            self.time_left -= dt;
            if self.time_left <= 0.0 {
                self.time_left = 0.0;
                self.over = true;
                ctx.set_global("round_over", 1.0);
                ctx.play_sound("sounds/horn.wav", 0.8);
            }
        }
        ctx.set_global("time_left", f64::from(self.time_left));

        // The heads-up display, in UI units (the screen is 720 tall).
        let screen = ctx.ui_screen_size();
        let cx = screen.x * 0.5;
        let cy = screen.y * 0.5;
        let white = Color::rgba(1.0, 1.0, 1.0, 0.9);
        ctx.ui_rect(Rect::new(cx - 10.0, cy - 1.0, 20.0, 2.0), white);
        ctx.ui_rect(Rect::new(cx - 1.0, cy - 10.0, 2.0, 20.0), white);

        let score = ctx.global("score") as i32;
        ctx.ui_rect(
            Rect::new(20.0, 20.0, 240.0, 56.0),
            Color::rgba(0.0, 0.0, 0.0, 0.45),
        );
        let text = format!("SCORE {score}");
        ctx.ui_text(
            Vec2::new(36.0, 30.0),
            34.0,
            &text,
            Color::rgb(1.0, 0.85, 0.3),
            Align::Left,
        );
        let seconds = self.time_left.ceil() as i32;
        let text = format!("{seconds}");
        ctx.ui_text(
            Vec2::new(cx, 24.0),
            40.0,
            &text,
            Color::WHITE,
            Align::Center,
        );

        let ammo = ctx.global("ammo") as i32;
        let text = format!("AMMO {ammo}");
        ctx.ui_text(
            Vec2::new(screen.x - 36.0, screen.y - 80.0),
            40.0,
            &text,
            Color::WHITE,
            Align::Right,
        );
        if ctx.global("reloading") > 0.5 {
            ctx.ui_text(
                Vec2::new(cx, cy + 40.0),
                28.0,
                "RELOADING",
                Color::rgb(1.0, 0.85, 0.3),
                Align::Center,
            );
        }
        if self.over {
            ctx.ui_rect(
                Rect::new(cx - 260.0, cy - 110.0, 520.0, 120.0),
                Color::rgba(0.0, 0.0, 0.0, 0.6),
            );
            ctx.ui_text(
                Vec2::new(cx, cy - 96.0),
                64.0,
                "ROUND OVER",
                Color::WHITE,
                Align::Center,
            );
        }
        ctx.ui_text(
            Vec2::new(24.0, screen.y - 44.0),
            22.0,
            "WASD move   mouse or arrows look   click or Ctrl fire   R reload   Space jump",
            Color::rgba(1.0, 1.0, 1.0, 0.75),
            Align::Left,
        );
    }
}

/// A target that sways from side to side, goes down when its health runs out, scores, and
/// stands up again `respawn_seconds` later.
#[derive(Component, Debug)]
pub struct Target {
    /// How far either side of where it stands it sways, metres.
    #[property]
    sway: f32,
    /// Radians a second.
    #[property]
    sway_speed: f32,
    #[property]
    points: i32,
    #[property]
    respawn_seconds: f32,
    #[property]
    home: Vec3,
    /// Seconds it has been standing, which is where it is in its sway.
    #[property]
    age: f32,
    /// Seconds until it stands up again; zero while it stands.
    #[property]
    down: f32,
    #[property]
    initialized: bool,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            sway: 0.0,
            sway_speed: 1.0,
            points: 10,
            respawn_seconds: 3.0,
            home: Vec3::ZERO,
            age: 0.0,
            down: 0.0,
            initialized: false,
        }
    }
}

impl Behaviour for Target {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.initialized {
            self.initialized = true;
            self.home = ctx.transform().translation;
        }
        let me = ctx.entity();
        if self.down > 0.0 {
            self.down -= dt;
            if self.down <= 0.0 {
                self.down = 0.0;
                ctx.set_attribute_base(me, "health", 100.0);
            }
        } else {
            self.age += dt;
            let health = ctx.attribute(me, "health").unwrap_or(0.0);
            if health <= 0.0 {
                self.down = self.respawn_seconds;
                let score = ctx.global("score") + f64::from(self.points);
                ctx.set_global("score", score);
                let fallen = ctx.global("targets_down") + 1.0;
                ctx.set_global("targets_down", fallen);
                ctx.play_sound("sounds/break.wav", 0.8);
                let at = ctx.transform().translation;
                ctx.spawn_prefab("effects/dust.ron", &Transform::from_xyz(at.x, at.y, at.z));
            }
        }
        let sunk = if self.down > 0.0 { 1.6 } else { 0.0 };
        let x = self.home.x + self.sway * (self.age * self.sway_speed).sin();
        ctx.transform_mut().translation = Vec3::new(x, self.home.y - sunk, self.home.z);
    }
}

ackee::module!("starter_fps_rust", [Player, Range, Target]);
