//! Probe module used by `ackee_script_host` integration tests.
//!
//! Variant `a` (default) exports `Probe` and `Despawner`; variant `b`
//! (`ACKEE_PROBE_VARIANT=b`) changes `Probe`'s behaviour and defaults, drops
//! `Despawner` and adds `Added`, to exercise hot reload.

use ackee::prelude::*;
use ackee::{AccessRole, CrowdBands, EqBand, Impostor, InputBinding};

#[derive(Component, Debug)]
pub struct Probe {
    #[property]
    ticks: i32,
    #[property]
    speed: f32,
    #[property]
    panic_on_tick: bool,
    #[property]
    offset: Vec3,
    #[property]
    variant_b: bool,
    /// Not reflected: reset to its default by a reload.
    scratch: Vec<u32>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            ticks: 0,
            speed: if cfg!(probe_variant_b) { 2.0 } else { 1.0 },
            panic_on_tick: false,
            offset: Vec3::ZERO,
            variant_b: false,
            scratch: Vec::with_capacity(4),
        }
    }
}

impl Behaviour for Probe {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.transform_mut().translation.x += 100.0;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.ticks += 1;
        self.scratch.push(self.ticks as u32);
        if self.panic_on_tick {
            panic!("probe asked to panic");
        }
        self.variant_b = cfg!(probe_variant_b);
        let step = if cfg!(probe_variant_b) { 10.0 } else { 1.0 };
        ctx.transform_mut().translation.y += self.speed * dt * step;
    }

    fn on_end_play(&mut self, ctx: &mut Context<'_>) {
        // Leave a marker the test can find.
        let marker = ctx.spawn();
        ctx.set_transform_of(marker, &Transform::from_xyz(777.0, self.ticks as f32, 0.0));
    }
}

#[derive(Component, Debug)]
pub struct Despawner {
    #[property]
    after_ticks: i32,
    counted: i32,
}

impl Default for Despawner {
    fn default() -> Self {
        Self {
            after_ticks: 2,
            counted: 0,
        }
    }
}

impl Behaviour for Despawner {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.counted += 1;
        if self.counted >= self.after_ticks {
            let me = ctx.entity();
            ctx.despawn(me);
        }
    }
}

/// Exercises ABI 1.9: a type whose ticks run on several threads at once. Must behave exactly
/// like `CppParallel` in `probe_cpp`, and give the same report on any thread count.
#[derive(Component, Debug, Default)]
#[component(parallel)]
pub struct Parallel {
    /// Counted by this entity's own tick only, so the total across entities is the tick count
    /// however the chunks were split.
    #[property]
    ticks: i32,
    #[property]
    fixed_ticks: i32,
    /// Set from the entity's own transform, which a parallel tick may read when it is a root.
    #[property]
    own_y: f32,
    /// Set when a call the parallel subset refuses returned its default.
    #[property]
    refused: bool,
}

impl Behaviour for Parallel {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _delta: f32) {
        self.ticks += 1;
        self.own_y = ctx.transform().translation.y;
        // Spawning changes the world's shape, so a parallel tick may not: the call returns a
        // default and the host logs it once for the type.
        let spawned = ctx.spawn();
        if !ctx.is_alive(spawned) {
            self.refused = true;
        }
    }

    fn on_fixed_tick(&mut self, _ctx: &mut Context<'_>, _step: f32) {
        self.fixed_ticks += 1;
    }
}

#[derive(Component, Debug, Default)]
pub struct Added {
    #[property]
    value: u64,
}

impl Behaviour for Added {}

/// Exercises ABI 1.3: fixed ticks and the transform hierarchy. Must behave exactly like
/// `CppRig` in `probe_cpp`.
#[derive(Component, Debug, Default)]
pub struct Rig {
    #[property]
    fixed_ticks: i32,
    #[property]
    last_fixed_tick: u64,
    #[property]
    fixed_step: f32,
    #[property]
    parented: bool,
    #[property]
    child_count: u32,
    #[property]
    child_world_y: f32,
    #[property]
    child_local_y: f32,
    #[property]
    parent_matches: bool,
}

impl Behaviour for Rig {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        let child = ctx.spawn();
        ctx.set_transform_of(child, &Transform::from_xyz(0.0, 0.0, 0.0));
        self.parented = ctx.set_parent(child, Some(me), false);
        ctx.set_local_transform_of(child, &Transform::from_xyz(0.0, 1.0, 0.0));
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        self.fixed_ticks += 1;
        self.last_fixed_tick = ctx.fixed_tick();
        self.fixed_step = step;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        let children = ctx.children_of(me);
        self.child_count = children.len() as u32;
        if let Some(&child) = children.first() {
            self.child_world_y = ctx.transform_of(child).map_or(-1.0, |t| t.translation.y);
            self.child_local_y = ctx
                .local_transform_of(child)
                .map_or(-1.0, |t| t.translation.y);
            self.parent_matches = ctx.parent_of(child) == Some(me);
        }
    }
}

/// Exercises ABI 1.5: forces and torques, angular velocity, layer masks, shape casts and
/// joints, against the world `check_thruster` builds. Must behave exactly like `CppThruster`
/// in `probe_cpp`.
#[derive(Component, Debug, Default)]
pub struct Thruster {
    #[property]
    fixed_ticks: i32,
    /// Own velocity after 10 N and 1 N·m every fixed tick.
    #[property]
    speed_y: f32,
    #[property]
    spin_z: f32,
    /// The `ghost` layer's bit.
    #[property]
    layer_bits: u32,
    /// Distances along +Z from (10, 0.5, 0): every layer, then `default` only.
    #[property]
    ray_all: f32,
    #[property]
    ray_masked: f32,
    /// A ball cast down onto the floor from (10, 3, 0).
    #[property]
    cast_distance: f32,
    #[property]
    cast_inside: bool,
    /// What the `Zone` sensor holds: everything, then `debris` only.
    #[property]
    overlap_all: u32,
    #[property]
    overlap_debris: u32,
    /// `Kicked` after an off-center impulse, a torque impulse and a set angular velocity.
    #[property]
    kick_speed_x: f32,
    #[property]
    kick_spin_z: f32,
    #[property]
    kick_spin_y: f32,
    #[property]
    angular_set: bool,
    /// `Door`'s motor retargeted to 1 rad/s, and how far it has turned.
    #[property]
    motor_set: bool,
    #[property]
    door_angle: f32,
}

impl Behaviour for Thruster {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        self.fixed_ticks += 1;
        let me = ctx.entity();
        ctx.add_force(me, Vec3::new(0.0, 10.0, 0.0));
        ctx.add_torque(me, Vec3::new(0.0, 0.0, 1.0));
        if self.fixed_ticks != 1 {
            return;
        }
        if let Some(kicked) = ctx.find_entity("Kicked") {
            let at = ctx
                .transform_of(kicked)
                .map_or(Vec3::ZERO, |t| t.translation);
            ctx.apply_impulse_at_point(
                kicked,
                Vec3::new(2.0, 0.0, 0.0),
                at + Vec3::new(0.0, 0.5, 0.0),
            );
            self.kick_speed_x = ctx.velocity(kicked).map_or(0.0, |v| v.x);
            self.kick_spin_z = ctx.angular_velocity(kicked).map_or(0.0, |w| w.z);
            ctx.apply_torque_impulse(kicked, Vec3::new(0.0, 1.0, 0.0));
            self.kick_spin_y = ctx.angular_velocity(kicked).map_or(0.0, |w| w.y);
            let spin = Vec3::new(1.0, 2.0, 3.0);
            self.angular_set = ctx.set_angular_velocity(kicked, spin)
                && ctx.angular_velocity(kicked) == Some(spin);
        }
        if let Some(door) = ctx.find_entity("Door") {
            self.motor_set = ctx.set_joint_motor_target(door, JointAxis::AngularX, 0.0, 1.0);
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        self.speed_y = ctx.velocity(me).map_or(0.0, |v| v.y);
        self.spin_z = ctx.angular_velocity(me).map_or(0.0, |w| w.z);
        self.layer_bits = ctx.layer_mask(&["ghost"]).0;
        let origin = Vec3::new(10.0, 0.5, 0.0);
        self.ray_all = ctx
            .raycast(origin, Vec3::Z, 20.0, None)
            .map_or(-1.0, |hit| hit.distance);
        self.ray_masked = ctx
            .raycast_layers(origin, Vec3::Z, 20.0, None, ctx.layer_mask(&["default"]))
            .map_or(-1.0, |hit| hit.distance);
        match ctx.shape_cast(
            Shape::Ball { radius: 0.25 },
            Vec3::new(10.0, 3.0, 0.0),
            Quat::IDENTITY,
            Vec3::NEG_Y,
            10.0,
            None,
            LayerMask::ALL,
        ) {
            Some(hit) => {
                self.cast_distance = hit.distance;
                self.cast_inside = hit.started_inside;
            }
            None => self.cast_distance = -1.0,
        }
        if let Some(zone) = ctx.find_entity("Zone") {
            self.overlap_all = ctx.overlaps_of(zone, LayerMask::ALL).len() as u32;
            self.overlap_debris = ctx.overlaps_of(zone, ctx.layer_mask(&["debris"])).len() as u32;
        }
        if let Some(door) = ctx.find_entity("Door") {
            self.door_angle = ctx
                .joint_position(door, JointAxis::AngularX)
                .unwrap_or(-1.0);
        }
    }
}

/// Exercises ABI 1.6: ragdoll control of the `Doll` entity `check_puppet` builds. Must behave
/// exactly like `CppPuppet` in `probe_cpp`.
#[derive(Component, Debug, Default)]
pub struct Puppet {
    #[property]
    fixed_ticks: i32,
    /// The doll's bones, and the head's number.
    #[property]
    bone_count: u32,
    #[property]
    head_index: i32,
    #[property]
    tail_index: i32,
    /// Set at tick 1 after the doll was knocked over: mode changes accepted, then refused.
    #[property]
    set_ok: bool,
    #[property]
    bad_mode_refused: bool,
    /// The hips' height at tick 2 and at tick 120.
    #[property]
    hips_y_start: f32,
    #[property]
    hips_y_end: f32,
    /// A ray down onto the hips at tick 120: the entity index and the bone.
    #[property]
    hit_entity: u32,
    #[property]
    hit_bone: i32,
    /// The state at tick 120 (dynamic, blended in) and after the get-up starts.
    #[property]
    mode_before: u32,
    #[property]
    blend_before: f32,
    #[property]
    mode_after: u32,
    #[property]
    getting_up: bool,
}

impl Behaviour for Puppet {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        self.fixed_ticks += 1;
        let Some(doll) = ctx.find_entity("Doll") else {
            return;
        };
        match self.fixed_ticks {
            1 => {
                self.bone_count = ctx.ragdoll_state(doll).map_or(0, |s| s.bone_count);
                self.head_index = ctx
                    .ragdoll_bone_index(doll, "head")
                    .map_or(-1, |i| i as i32);
                self.tail_index = ctx
                    .ragdoll_bone_index(doll, "tail")
                    .map_or(-1, |i| i as i32);
                self.set_ok = ctx.ragdoll_set_strength(doll, 0.0, 0.0)
                    && ctx.ragdoll_set_mode(doll, RagdollMode::Dynamic, 0.0)
                    && ctx.ragdoll_apply_impulse(
                        doll,
                        self.head_index.max(0) as u32,
                        Vec3::new(40.0, 0.0, -20.0),
                        Vec3::new(0.0, 1.5, 0.0),
                    );
                self.bad_mode_refused =
                    !ctx.ragdoll_set_mode(
                        doll,
                        RagdollMode::Partial {
                            root_bone: "tail".into(),
                        },
                        0.0,
                    ) && !ctx.ragdoll_apply_impulse(doll, 99, Vec3::X, Vec3::ZERO);
            }
            2 => {
                self.hips_y_start = ctx
                    .ragdoll_bone_transform(doll, 0)
                    .map_or(-1.0, |t| t.translation.y);
            }
            120 => {
                let hips = ctx
                    .ragdoll_bone_transform(doll, 0)
                    .map_or(Vec3::NEG_ONE, |t| t.translation);
                self.hips_y_end = hips.y;
                if let Some(shot) = ctx.raycast_bone(
                    hips + Vec3::Y * 3.0,
                    Vec3::NEG_Y,
                    10.0,
                    None,
                    LayerMask::ALL,
                ) {
                    self.hit_entity = shot.hit.entity.index();
                    self.hit_bone = shot.bone.map_or(-1, |b| b as i32);
                }
                if let Some(state) = ctx.ragdoll_state(doll) {
                    self.mode_before = state.mode as u32;
                    self.blend_before = state.blend;
                }
                ctx.ragdoll_get_up(doll, 0.5);
            }
            121 => {
                if let Some(state) = ctx.ragdoll_state(doll) {
                    self.mode_after = state.mode as u32;
                    self.getting_up = state.getting_up;
                }
            }
            _ => {}
        }
    }
}

/// Exercises reflection v2 (ABI 1.4). Must match `CppInventory` in `probe_cpp` property for
/// property and function for function.
#[derive(ackee::Enum, Debug, Clone, Copy, PartialEq)]
#[repr(i32)]
pub enum Mood {
    Calm = 0,
    Angry = 3,
    Sleepy = 7,
}

#[derive(ackee::Struct, Debug, Clone, PartialEq)]
pub struct Stats {
    #[property(range(0.0, 100.0))]
    health: f32,
    level: i32,
    title: AString,
    mood: Mood,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            health: 100.0,
            level: 1,
            title: AString::from("Rookie"),
            mood: Mood::Calm,
        }
    }
}

#[derive(Component, Debug)]
#[event(item_added(name: &str, count: i32), mood_changed(mood: Mood))]
pub struct Inventory {
    #[property(tooltip = "Who owns it", category = "Identity")]
    owner: AString,
    #[property(category = "Identity")]
    icon: AssetPath,
    #[property]
    items: AArray<AString>,
    #[property]
    counts: AArray<i32>,
    #[property(replicated, notify = on_mood)]
    mood: Mood,
    #[property]
    target: Entity,
    #[property]
    stats: Stats,
    #[property]
    history: AArray<Stats>,
    #[property]
    slots: [u32; 3],
    #[property]
    tint: Color,
    #[property]
    offset: Vec2,
    #[property]
    plane: Vec4,
    #[property]
    basis: Mat4,
    #[property(transient)]
    cache: u32,
    #[property(save_game, read_only)]
    gold: i64,
    #[property(hidden, step = 0.5)]
    secret: f64,
    #[property(quantize(-10.0, 10.0, 12))]
    velocity: Vec3,
    /// Set by `on_mood`.
    #[property]
    notified: bool,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            owner: AString::from("Nobody"),
            icon: AssetPath::new("textures/chest.png"),
            items: [AString::from("sword")].into_iter().collect(),
            counts: [1].into_iter().collect(),
            mood: Mood::Calm,
            target: Entity::default(),
            stats: Stats::default(),
            history: AArray::new(),
            slots: [1, 2, 3],
            tint: Color::WHITE,
            offset: Vec2::new(0.5, -0.5),
            plane: Vec4::new(0.0, 1.0, 0.0, 2.0),
            basis: Mat4::IDENTITY,
            cache: 0,
            gold: 250,
            secret: 0.25,
            velocity: Vec3::ZERO,
            notified: false,
        }
    }
}

#[ackee::functions]
impl Inventory {
    /// Adds an item and returns how many kinds of items there are.
    #[function(graph)]
    fn add_item(&mut self, ctx: &mut Context<'_>, name: &str, count: i32) -> i32 {
        self.items.push(AString::from(name));
        self.counts.push(count);
        let mut record = self.stats.clone();
        record.level = self.items.len() as i32;
        self.history.push(record);
        ctx.emit_event("item_added", &[Value::String(name), Value::I32(count)]);
        self.items.len() as i32
    }

    #[function(pure, graph)]
    fn total(&self) -> i32 {
        self.counts.iter().sum()
    }

    /// Sets the mood and returns the previous one.
    #[function]
    fn set_mood(&mut self, ctx: &mut Context<'_>, mood: Mood) -> Mood {
        let previous = self.mood;
        self.mood = mood;
        self.stats.mood = mood;
        ctx.emit_event("mood_changed", &[Value::Enum(mood as i32)]);
        previous
    }

    #[function]
    fn on_mood(&mut self) {
        self.notified = true;
    }

    #[function(server, reliable)]
    fn aim(&mut self, target: Entity, scale: f64, direction: Vec3) -> Vec3 {
        self.target = target;
        direction * scale as f32
    }

    /// Calls `total` on another entity's inventory in whichever language it is written.
    #[function]
    fn total_of(&mut self, ctx: &mut Context<'_>, other: Entity, component: &str) -> i32 {
        match ctx.call_function(other, component, "total", &[]) {
            Some(Some(Value::I32(total))) => total,
            _ => -1,
        }
    }

    /// Reads and writes another entity's reflected field through the engine.
    #[function]
    fn copy_owner_from(&mut self, ctx: &mut Context<'_>, other: Entity, component: &str) -> bool {
        match ctx.field(other, component, "owner") {
            Some(ackee::OwnedValue::String(owner)) => {
                self.owner.set(&owner);
                ctx.set_field(other, component, "gold", Value::I64(self.gold))
            }
            _ => false,
        }
    }

    /// Moves another entity up through its engine `Transform` and returns the length of its
    /// engine `Name`, or -1 if something unexpected happened.
    #[function]
    fn lift(&mut self, ctx: &mut Context<'_>, other: Entity, height: f32) -> i32 {
        let Some(ackee::OwnedValue::Value(Value::Vec3(position))) =
            ctx.field(other, "Transform", "translation")
        else {
            return -1;
        };
        let raised = Vec3::new(position.x, position.y + height, position.z);
        if !ctx.set_field(other, "Transform", "translation", Value::Vec3(raised))
            || ctx.set_field(other, "Transform", "translation", Value::F32(height))
            || ctx.set_field(other, "Transform", "nope", Value::F32(height))
        {
            return -1;
        }
        match ctx.field(other, "Name", "name") {
            Some(ackee::OwnedValue::String(name)) => name.len() as i32,
            _ => -1,
        }
    }
}

impl Behaviour for Inventory {}

/// Moves along X by the `MoveRight` axis and counts `Jump` presses each fixed tick. On a
/// server, networked input from the client that owns the entity reaches it through the
/// same calls. Its RPCs count what reached them.
#[derive(Component, Debug, Default)]
pub struct Mover {
    /// Metres per second at full axis; 0 means the default of 2.
    #[property]
    speed: f32,
    #[property]
    jumps: i32,
    #[property]
    moved: f32,
    /// Calls to `boost`, their amounts added up, and the latest amount.
    #[property]
    boosts: i32,
    #[property]
    boost_total: f32,
    #[property]
    last_boost: f32,
    /// Calls to `ping` and the entity the latest named.
    #[property]
    pings: i32,
    #[property]
    pinged: Entity,
    /// Values `notice` brought, added up.
    #[property]
    notices: i32,
    /// Calls to `cheer`.
    #[property]
    cheers: i32,
    /// When set, the next frame calls `boost` with it through the engine, and records 1 in
    /// `request_result` if the call went through or -1 if it did not.
    #[property]
    request_boost: f32,
    #[property]
    request_result: i32,
    /// Calls to `shoot`, and what the latest hit (a null entity and -1 for a miss).
    #[property]
    shots: i32,
    #[property]
    shot_hit: Entity,
    #[property]
    shot_distance: f32,
}

#[ackee::functions]
impl Mover {
    /// Server RPC, reliable.
    #[function(server, reliable)]
    fn boost(&mut self, amount: f32) {
        self.boosts += 1;
        self.boost_total += amount;
        self.last_boost = amount;
    }

    /// Server RPC, unreliable.
    #[function(server)]
    fn ping(&mut self, target: Entity) {
        self.pings += 1;
        self.pinged = target;
    }

    /// Client RPC, reliable.
    #[function(client, reliable)]
    fn notice(&mut self, value: i32) {
        self.notices += value;
    }

    /// Multicast RPC, reliable.
    #[function(multicast, reliable)]
    fn cheer(&mut self) {
        self.cheers += 1;
    }

    /// Server RPC: casts a ray from the entity along `direction` and records the hit.
    #[function(server, reliable)]
    fn shoot(&mut self, ctx: &mut Context<'_>, direction: Vec3) {
        let me = ctx.entity();
        let Some(transform) = ctx.transform_of(me) else {
            return;
        };
        self.shots += 1;
        match ctx.raycast(transform.translation, direction, 100.0, Some(me)) {
            Some(hit) => {
                self.shot_hit = hit.entity;
                self.shot_distance = hit.distance;
            }
            None => {
                self.shot_hit = Entity::default();
                self.shot_distance = -1.0;
            }
        }
    }
}

impl Behaviour for Mover {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if self.request_boost != 0.0 {
            let me = ctx.entity();
            let amount = std::mem::take(&mut self.request_boost);
            self.request_result =
                match ctx.call_function(me, "Mover", "boost", &[Value::F32(amount)]) {
                    Some(_) => 1,
                    None => -1,
                };
        }
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        let speed = if self.speed == 0.0 { 2.0 } else { self.speed };
        let dx = ctx.axis("MoveRight") * speed * step;
        if dx != 0.0 {
            let me = ctx.entity();
            if let Some(mut transform) = ctx.transform_of(me) {
                transform.translation.x += dx;
                ctx.set_transform_of(me, &transform);
                self.moved += dx;
            }
        }
        if ctx.action_pressed("Jump") {
            self.jumps += 1;
        }
    }
}

/// Networking from gameplay code (ABI 1.7): role and ownership queries, handing the entity
/// over, networked spawns, an RPC through its generated wrapper, replicated notifications
/// and client connections. `CppNetter` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Netter {
    /// What `query` found: the `NetMode` as 0 to 3, and so on.
    #[property]
    mode: u32,
    #[property]
    is_server: bool,
    #[property]
    local_client: u32,
    #[property]
    authority: bool,
    #[property]
    controlled: bool,
    /// The owner's client id, 0 for the server, or 0xFFFFFFFF when not replicated.
    #[property]
    owner: u32,
    #[property(replicated, notify = on_health)]
    health: i32,
    /// Calls to `on_health`, and to `on_rep_notify` with the property it named.
    #[property]
    health_notices: i32,
    #[property]
    rep_notices: i32,
    #[property]
    notified_field: AString,
    #[property]
    connected: i32,
    #[property]
    disconnected: i32,
    #[property]
    last_client: u32,
    /// Calls to `ping` and their amounts added up.
    #[property]
    pings: i32,
    #[property]
    ping_total: i32,
}

fn net_owner_of(id: u32) -> NetOwner {
    if id == 0 {
        NetOwner::Server
    } else {
        NetOwner::Client(id)
    }
}

#[ackee::functions]
impl Netter {
    #[function(rpc = server, reliable)]
    fn ping(&mut self, amount: i32) {
        self.pings += 1;
        self.ping_total += amount;
    }

    #[function]
    fn on_health(&mut self) {
        self.health_notices += 1;
    }

    /// Records what the engine says about this machine and this entity.
    #[function]
    fn query(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.mode = match ctx.net_mode() {
            NetMode::Standalone => 0,
            NetMode::DedicatedServer => 1,
            NetMode::ListenServer => 2,
            NetMode::Client => 3,
        };
        self.is_server = ctx.net_is_server();
        self.local_client = ctx.net_local_client().unwrap_or(0);
        self.authority = ctx.net_has_authority(me);
        self.controlled = ctx.net_is_locally_controlled(me);
        self.owner = match ctx.net_owner(me) {
            None => u32::MAX,
            Some(NetOwner::Server) => 0,
            Some(NetOwner::Client(id)) => id,
        };
    }

    /// Calls `ping` as an RPC through the generated wrapper.
    #[function]
    fn send_ping(&mut self, ctx: &mut Context<'_>, amount: i32) -> bool {
        self.rpc_ping(ctx, amount)
    }

    /// `net_call_rpc` on a function that is not an RPC: must fail.
    #[function]
    fn call_plain(&mut self, ctx: &mut Context<'_>) -> bool {
        let me = ctx.entity();
        ctx.net_call_rpc(me, "Netter", "on_health", &[]).is_some()
    }

    #[function]
    fn give(&mut self, ctx: &mut Context<'_>, owner: u32) -> bool {
        let me = ctx.entity();
        ctx.net_set_owner(me, net_owner_of(owner))
    }

    #[function]
    fn spawn(&mut self, ctx: &mut Context<'_>, prefab: &str, owner: u32) -> Entity {
        ctx.net_spawn(prefab, Vec3::new(1.0, 2.0, 3.0), net_owner_of(owner))
            .unwrap_or_default()
    }
}

impl Behaviour for Netter {
    fn on_rep_notify(&mut self, _ctx: &mut Context<'_>, field: &str) {
        self.rep_notices += 1;
        self.notified_field.set(field);
    }

    fn on_client_connected(&mut self, _ctx: &mut Context<'_>, client: u32) {
        self.connected += 1;
        self.last_client = client;
    }

    fn on_client_disconnected(&mut self, _ctx: &mut Context<'_>, client: u32) {
        self.disconnected += 1;
        self.last_client = client;
    }
}

/// Terrain queries from gameplay code (ABI 1.8). `CppSurveyor` in the C++ probe does exactly
/// the same.
#[derive(Component, Debug, Default)]
pub struct Surveyor {
    /// What `survey` found under its point; zeros, -1 and an empty name without ground.
    #[property]
    found: bool,
    #[property]
    height: f32,
    #[property]
    normal_x: f32,
    #[property]
    normal_y: f32,
    #[property]
    normal_z: f32,
    #[property]
    layer: i32,
    #[property]
    layer_name: AString,
}

#[ackee::functions]
impl Surveyor {
    #[function]
    fn survey(&mut self, ctx: &mut Context<'_>, x: f32, z: f32) {
        let height = ctx.terrain_height_at(x, z);
        self.found = height.is_some();
        self.height = height.unwrap_or(0.0);
        let normal = ctx.terrain_normal_at(x, z).unwrap_or(Vec3::ZERO);
        (self.normal_x, self.normal_y, self.normal_z) = (normal.x, normal.y, normal.z);
        match ctx.terrain_layer_at(x, z) {
            Some(layer) => {
                self.layer = layer.index as i32;
                self.layer_name.set(&layer.name);
            }
            None => {
                self.layer = -1;
                self.layer_name.set("");
            }
        }
    }
}

impl Behaviour for Surveyor {}

/// Every ABI 1.14 character call from gameplay code. `CppActor` in the C++ probe does exactly
/// the same, in the same order, so the two report the same numbers on the same character.
#[derive(Component, Debug, Default)]
pub struct Actor {
    /// What `perform` saw. Written in one go so a test reads one snapshot.
    #[property]
    speed: f32,
    #[property]
    moving: bool,
    #[property]
    weapon: AString,
    #[property]
    state: AString,
    #[property]
    graph_swapped: bool,
    #[property]
    reached: bool,
    #[property]
    looked: bool,
    #[property]
    feet: bool,
    #[property]
    socket_x: f32,
    #[property]
    socket_y: f32,
    #[property]
    socket_z: f32,
    #[property]
    socket_w: f32,
    #[property]
    morph: f32,
    #[property]
    face: f32,
    #[property]
    variant: bool,
    #[property]
    missing_is_refused: bool,
    /// How many `Footstep` notifies `watch` has seen, counted the way a footstep handler counts.
    #[property]
    footsteps: i32,
    /// The same tally from `animation_event_fired`, which must agree with it.
    #[property]
    footsteps_by_name: i32,
    /// Which clip the last footstep came from.
    #[property]
    footstep_clip: AString,
    /// The wind `blow` read back, and whether one that is not finite was refused. The weather
    /// belongs to the world rather than to this character, which is why it takes no entity.
    #[property]
    wind_x: f32,
    #[property]
    wind_y: f32,
    #[property]
    wind_z: f32,
    #[property]
    wind_refused: bool,
}

#[ackee::functions]
impl Actor {
    /// Drives the character this component is on: sets and reads graph parameters of every
    /// type, reads the machine's state, reaches and looks, reads a socket, sets a blendshape
    /// and a face shape, and switches the variant.
    #[function]
    fn perform(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.set_animation_parameter(me, "speed", 3.5f32);
        ctx.set_animation_parameter(me, "is_moving", true);
        ctx.set_animation_parameter(me, "weapon", "Rifle");
        self.speed = ctx
            .animation_parameter(me, "speed")
            .and_then(|v| v.as_f32())
            .unwrap_or(-1.0);
        self.moving = ctx
            .animation_parameter(me, "is_moving")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let weapon = ctx
            .animation_parameter(me, "weapon")
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        self.weapon.set(&weapon);
        self.state
            .set(&ctx.animation_state(me, "Locomotion").unwrap_or_default());
        self.graph_swapped = ctx.play_animation_graph(me, "hero.animgraph.ron");

        self.reached = ctx.ik_target(me, "left_arm", Vec3::new(0.4, 1.2, -0.3), None, 1.0);
        self.looked = ctx.look_at(me, "head", Vec3::new(0.0, 1.6, -5.0), 1.0);
        self.feet = ctx.set_foot_placement(me, true);

        let (position, rotation) = ctx
            .socket_transform(me, "Grip")
            .unwrap_or((Vec3::ZERO, Quat::IDENTITY));
        (self.socket_x, self.socket_y, self.socket_z) = (position.x, position.y, position.z);
        self.socket_w = rotation.w;

        ctx.set_morph_weight(me, "jawOpen", 0.25);
        self.face = f32::from(ctx.set_face_weight(me, "eyeBlinkLeft", 0.8));
        self.variant = ctx.set_character_variant(me, "Formal");

        // Names nothing has: every one of them is refused rather than quietly accepted.
        self.missing_is_refused = !ctx.set_animation_parameter(me, "nope", 1.0f32)
            && ctx.animation_parameter(me, "nope").is_none()
            && ctx.animation_state(me, "NoSuchMachine").is_none()
            && !ctx.ik_target(me, "tail", Vec3::ZERO, None, 1.0)
            && !ctx.clear_ik_target(me, "tail")
            && ctx.socket_transform(me, "NoSuchSocket").is_none()
            && !ctx.set_face_weight(me, "notAnArkitShape", 0.5)
            && !ctx.set_character_variant(me, "NoSuchVariant");
    }

    /// Reads back what only shows after a step: a blendshape held on the face's manual layer
    /// is written into the entity's weights when the faces are advanced, not when it is set.
    #[function]
    fn observe(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.morph = ctx.morph_weight(me, "jawOpen");
        self.state
            .set(&ctx.animation_state(me, "Locomotion").unwrap_or_default());
    }

    /// Polls this entity's clip events the way a footstep handler does, once for each step the
    /// test takes. The two tallies are kept apart so that a test can see the list and the
    /// by-name question agree on how many footsteps there were.
    #[function]
    fn watch(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        for event in ctx.animation_events(me) {
            if event.name == "Footstep" {
                self.footsteps += 1;
                self.footstep_clip.set(&event.clip);
            }
        }
        if ctx.animation_event_fired(me, "Footstep") {
            self.footsteps_by_name += 1;
        }
    }

    /// Releases what `perform` set, so a test can see the character go back to its animation.
    #[function]
    fn release(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.clear_ik_target(me, "left_arm");
        ctx.clear_look_at(me, "head");
        ctx.set_foot_placement(me, false);
        ctx.set_morph_weight(me, "jawOpen", -1.0);
        ctx.stop_face(me);
    }

    /// Puts a hand on another character's socket.
    #[function]
    fn hold(&mut self, ctx: &mut Context<'_>, other: Entity) -> bool {
        let me = ctx.entity();
        ctx.ik_target_socket(me, "right_arm", other, "Grip", 1.0)
    }

    /// Sets the wind the world's hair and cloth feel, refuses one that is not a vector, and
    /// reads back what stuck.
    #[function]
    fn blow(&mut self, ctx: &mut Context<'_>) {
        ctx.set_wind(Vec3::new(-0.5, 0.0, 2.2));
        self.wind_refused = !ctx.set_wind(Vec3::new(f32::INFINITY, 0.0, 0.0));
        let wind = ctx.wind();
        (self.wind_x, self.wind_y, self.wind_z) = (wind.x, wind.y, wind.z);
    }

    /// Plays a facial performance, so a test can see one start.
    #[function]
    fn speak(&mut self, ctx: &mut Context<'_>, path: &str) -> bool {
        let me = ctx.entity();
        ctx.play_face_performance(me, path, false)
    }
}

impl Behaviour for Actor {}

#[cfg(not(probe_variant_b))]
ackee::module!(
    "probe_rust",
    [
        Probe,
        Despawner,
        Rig,
        Inventory,
        Thruster,
        Puppet,
        Mover,
        Netter,
        Surveyor,
        Parallel,
        Actor,
        Agent,
        AlarmReader,
        Weatherman,
        Gamer,
        Navigator,
        Chronicler,
        Handheld,
        Shopper,
        Scoper,
        Woodsman,
        Caller,
        Gunner,
        Sketcher,
        Mixer,
        Screener,
        Steward,
        Concierge,
        Timekeeper,
        Strider,
        Listener,
        Mechanic,
        Skywatcher,
        Forager,
        Forecaster,
        Ruler,
        Wayfarer,
        Plateau,
        Placard,
        Menus,
        Typist,
        Couch,
        Lifeline,
        Rubble,
        Crowded,
        Synthesist,
        Reacher,
        Observer,
        Crowder,
        FollowUp,
        Patient,
        Medic,
        Waiter,
        Notifier,
        Diver,
        Shipper,
        Heard,
        Director,
        Driver,
        Streamer,
        Storefront,
        Stall,
        Referee,
        MixDesk,
        Rambler,
        Choreographer,
        Groundskeeper,
        Quartermaster,
        Bolt,
        Cinematographer,
        Designer,
        Pacer,
        Broadcaster,
        Operator,
        Ranker,
        Scribe,
        Sparker,
        Painter,
        Cartographer,
        Wader,
        Flipbook,
        FailsOnFrame,
        PassesQuietly,
        SavesFirst,
        SavesSecond,
        OwnsTheFakedDlc,
        Layouts
    ]
);

#[cfg(probe_variant_b)]
ackee::module!(
    "probe_rust",
    [
        Probe,
        Added,
        Rig,
        Inventory,
        Thruster,
        Puppet,
        Mover,
        Netter,
        Surveyor,
        Parallel,
        Actor,
        Agent,
        AlarmReader,
        Weatherman,
        Gamer,
        Navigator,
        Chronicler,
        Handheld,
        Shopper,
        Scoper,
        Woodsman,
        Caller,
        Gunner,
        Sketcher,
        Mixer,
        Screener,
        Steward,
        Concierge,
        Timekeeper,
        Strider,
        Listener,
        Mechanic,
        Skywatcher,
        Forager,
        Forecaster,
        Ruler,
        Wayfarer,
        Plateau,
        Placard,
        Menus,
        Typist,
        Couch,
        Lifeline,
        Rubble,
        Crowded,
        Synthesist,
        Reacher,
        Observer,
        Crowder,
        FollowUp,
        Patient,
        Medic,
        Waiter,
        Notifier,
        Diver,
        Shipper,
        Heard,
        Director,
        Driver,
        Streamer,
        Storefront,
        Stall,
        Referee,
        MixDesk,
        Rambler,
        Choreographer,
        Groundskeeper,
        Quartermaster,
        Bolt,
        Cinematographer,
        Designer,
        Pacer,
        Broadcaster,
        Operator,
        Ranker,
        Scribe,
        Sparker,
        Painter,
        Cartographer,
        Wader,
        Flipbook,
        FailsOnFrame,
        PassesQuietly,
        SavesFirst,
        SavesSecond,
        OwnsTheFakedDlc,
        Layouts
    ]
);

/// Every ABI 1.24 call from gameplay code, on its own character: foot locking, toe roll and
/// stride warping switched per foot and for every foot, what is refused, and what each foot is
/// doing. `CppStrider` in the C++ probe does exactly the same, so the two leave the same feet
/// behind and read the same answers.
#[derive(Component, Debug, Default)]
pub struct Strider {
    /// Whether the host has the per-foot switches.
    #[property]
    has: bool,
    /// What switching answered: lock and toe roll on every foot, stride warping on the left,
    /// the lock off on the right, and every refusal refused.
    #[property]
    all_on: bool,
    #[property]
    stride_on: bool,
    #[property]
    lock_off: bool,
    #[property]
    refused: bool,
    /// The features each foot reports afterwards, and whether a foot it has not got is nothing.
    #[property]
    left_features: u32,
    #[property]
    right_features: u32,
    #[property]
    missing: bool,
    /// What the left foot was doing when `observe` asked.
    #[property]
    locked: bool,
    #[property]
    pinned_x: f32,
    #[property]
    pinned_y: f32,
    #[property]
    pinned_z: f32,
    #[property]
    roll: f32,
    #[property]
    ratio: f32,
}

#[ackee::functions]
impl Strider {
    #[function]
    fn toggle(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.has = ctx.has_foot_features();
        self.all_on =
            ctx.set_foot_features(me, "", FootFeatures::LOCK | FootFeatures::TOE_ROLL, true);
        self.stride_on = ctx.set_foot_features(me, "left_leg", FootFeatures::STRIDE_WARP, true);
        self.lock_off = ctx.set_foot_features(me, "right_leg", FootFeatures::LOCK, false);
        self.refused = !ctx.set_foot_features(me, "tail", FootFeatures::LOCK, true)
            && !ctx.set_foot_features(me, "", FootFeatures(8), true);
        self.left_features = ctx.foot_state(me, "left_leg").map_or(99, |s| s.features.0);
        self.right_features = ctx.foot_state(me, "right_leg").map_or(99, |s| s.features.0);
        self.missing = ctx.foot_state(me, "tail").is_none();
    }

    #[function]
    fn observe(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        if let Some(state) = ctx.foot_state(me, "left_leg") {
            self.locked = state.locked;
            self.pinned_x = state.pinned_at.x;
            self.pinned_y = state.pinned_at.y;
            self.pinned_z = state.pinned_at.z;
            self.roll = state.toe_roll;
            self.ratio = state.stride_ratio;
        }
    }
}

impl Behaviour for Strider {}

/// Every ABI 1.25 call from gameplay code (`CppListener` in the C++ probe does the same): a
/// handler bound to another entity's event, and components found, added and removed by type.
/// Each call of the handler takes the next number of the world's `seq` global, so a test sees
/// who was called in what order, whatever the language.
#[derive(Component, Debug, Default)]
pub struct Listener {
    /// What the bound events carried, added up, and how many arrived.
    #[property]
    heard: i32,
    #[property]
    calls: i32,
    /// The `seq` the last call took.
    #[property]
    seq: f64,
    /// What the component calls answered.
    #[property]
    bound: bool,
    #[property]
    has_inventory: bool,
    #[property]
    with_inventory: i32,
}

#[ackee::functions]
impl Listener {
    #[function]
    fn on_rang(&mut self, ctx: &mut Context<'_>, count: i32) {
        self.heard += count;
        self.calls += 1;
        self.seq = ctx.global("seq");
        ctx.set_global("seq", self.seq + 1.0);
    }

    #[function]
    fn listen(&mut self, ctx: &mut Context<'_>, source: Entity, event: &str, bind: bool) {
        let me = ctx.entity();
        self.bound = if bind {
            ctx.bind_event(source, event, me, "Listener", "on_rang")
        } else {
            ctx.unbind_event(source, event, me, "Listener", "on_rang")
        };
    }

    #[function]
    fn survey(&mut self, ctx: &mut Context<'_>, other: Entity) {
        self.has_inventory = ctx.has_component(other, "Inventory");
        self.with_inventory = ctx.entities_with("probe_rust.Inventory").len() as i32;
    }

    #[function]
    fn equip(&mut self, ctx: &mut Context<'_>, other: Entity, add: bool) -> bool {
        if add {
            ctx.add_component(other, "Inventory")
        } else {
            ctx.remove_component(other, "Inventory")
        }
    }
}

impl Behaviour for Listener {}

/// The assets the probes preload and ask about: two they ask for, one the empty path the host
/// refuses, and two whose preloads the test has already finished (one well, one badly).
const TIMEKEEPER_ASKED: [&str; 3] = ["prefabs/boss.ron", "models/boss.glb", ""];
const TIMEKEEPER_LISTED: [&str; 4] = ["done.ron", "broken.ron", "prefabs/boss.ron", "nobody.ron"];

/// Every ABI 1.23 call from gameplay code: the pause, the time scale, the real frame time and
/// preloading. `CppTimekeeper` in the C++ probe does exactly the same, so the two leave the same
/// clock and the same preloads behind and read the same answers.
#[derive(Component, Debug, Default)]
pub struct Timekeeper {
    /// Whether the host has the clock and the preloads.
    #[property]
    has: bool,
    /// What pausing and unpausing answered, and what the clock said in between.
    #[property]
    paused_ok: bool,
    #[property]
    was_paused: bool,
    #[property]
    unpaused_ok: bool,
    /// What the scales answered: half speed taken, a negative one refused, and the scale after.
    #[property]
    half_ok: bool,
    #[property]
    negative_ok: bool,
    #[property]
    scale: f32,
    #[property]
    real_dt: f32,
    /// How many preloads the host took, the states of the listed assets (`ACKEE_ASSET_*`, in a
    /// number, four bits each) and the list's progress.
    #[property]
    taken: u32,
    #[property]
    states: u32,
    #[property]
    progress: f32,
    /// In a network session: whether the pause and a scale were refused.
    #[property]
    refused: bool,
}

#[ackee::functions]
impl Timekeeper {
    #[function]
    fn clock(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_time_control() && ctx.has_preload();
        self.paused_ok = ctx.set_paused(true);
        self.was_paused = ctx.paused();
        self.unpaused_ok = ctx.set_paused(false);
        self.half_ok = ctx.set_time_scale(0.5);
        self.negative_ok = ctx.set_time_scale(-1.0);
        self.scale = ctx.time_scale();
        self.real_dt = ctx.real_dt();
        // Paused again, for the test to find the clock stopped.
        ctx.set_paused(true);
    }

    #[function]
    fn loading(&mut self, ctx: &mut Context<'_>) {
        self.taken = ctx.preload(&TIMEKEEPER_ASKED);
        self.states = TIMEKEEPER_LISTED
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let raw = match ctx.asset_state(path) {
                    AssetState::None => 0,
                    AssetState::Loading => 1,
                    AssetState::Ready => 2,
                    AssetState::Failed => 3,
                };
                raw << (4 * i)
            })
            .sum();
        self.progress = ctx.preload_progress(&TIMEKEEPER_LISTED);
    }

    #[function]
    fn networked(&mut self, ctx: &mut Context<'_>) {
        self.refused = !ctx.set_paused(false) && !ctx.set_time_scale(1.0);
    }
}

impl Behaviour for Timekeeper {}

/// The text the probes lay out: a CJK word the fallback font draws, and enough Latin to wrap.
const CONCIERGE_TEXT: &str = "你好 world, the quick brown fox";

/// Every ABI 1.22 call from gameplay code, and the SDK's easing. `CppConcierge` in the C++ probe
/// does exactly the same, so the two post the same sounds, draw the same text and debug lines
/// and read the same answers.
#[derive(Component, Debug, Default)]
pub struct Concierge {
    /// Whether the host has the four groups of 1.22 calls.
    #[property]
    has: bool,
    /// The positional one-shot's and loop's handles, and whether the loop was attached.
    #[property]
    shot: u32,
    #[property]
    hum: u32,
    #[property]
    attached: bool,
    /// The font `text` loaded, and the size it measured its text at.
    #[property]
    font: u32,
    #[property]
    measured_width: f32,
    #[property]
    measured_height: f32,
    /// What `typing` read.
    #[property]
    typed: AString,
    #[property]
    label: AString,
    /// What `easing` worked out.
    #[property]
    ease_fingerprint: u32,
    #[property]
    eased: f32,
}

#[ackee::functions]
impl Concierge {
    #[function]
    fn sounds(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_spatial_sound()
            && ctx.has_fonts()
            && ctx.has_text_input()
            && ctx.has_debug_lines();
        let me = ctx.entity();
        self.shot = ctx
            .play_sound_at(
                "sounds/shot.wav",
                Vec3::new(4.0, 0.0, -2.0),
                0.8,
                Spatial::default(),
            )
            .0;
        let hum = ctx.play_sound_at(
            "sounds/hum.ogg",
            Vec3::ZERO,
            0.5,
            Spatial {
                min_distance: 2.0,
                max_distance: 12.0,
                rolloff: Rolloff::Linear,
                bus: Bus::Ambience,
                looping: true,
            },
        );
        self.hum = hum.0;
        self.attached = ctx.attach_sound(hum, me);
    }

    #[function]
    fn text(&mut self, ctx: &mut Context<'_>) {
        let font = ctx.ui_font("NotoSansSC-subset.otf");
        self.font = font.0;
        let size = ctx.ui_measure_text(font, 20.0, CONCIERGE_TEXT, 120.0);
        self.measured_width = size.x;
        self.measured_height = size.y;
        ctx.ui_set_clip(Some(Rect::new(10.0, 10.0, 200.0, 100.0)));
        ctx.ui_text_box(
            font,
            Vec2::new(12.0, 12.0),
            20.0,
            120.0,
            CONCIERGE_TEXT,
            Color::WHITE,
            Align::Left,
        );
        ctx.ui_set_clip(None);
    }

    #[function]
    fn typing(&mut self, ctx: &mut Context<'_>) {
        self.typed = AString::from(ctx.input_text().as_str());
        self.label = AString::from(ctx.key_label(Key::W).as_str());
        ctx.set_text_capture(true);
    }

    #[function]
    fn draw(&mut self, ctx: &mut Context<'_>) {
        let red = Color::rgb(1.0, 0.0, 0.0);
        ctx.debug_line(Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0), red, true);
        // A quarter turn about Y and a bit, so the rotation is not trivial.
        let turn = Quat::from_xyzw(0.0, 0.38268343, 0.0, 0.9238795);
        ctx.debug_box(
            Vec3::new(1.0, 0.5, -1.0),
            Vec3::new(0.5, 0.25, 1.5),
            turn,
            red,
            false,
        );
        ctx.debug_sphere(Vec3::new(0.0, 1.0, 0.0), 0.75, Color::WHITE, false);
        ctx.debug_capsule(
            Vec3::new(0.3, 0.0, 0.1),
            Vec3::new(0.7, 1.8, -0.2),
            0.4,
            Color::WHITE,
            true,
        );
        ctx.debug_arrow(
            Vec3::new(-1.0, 0.2, 0.0),
            Vec3::new(2.0, 1.1, 0.7),
            Color::rgba(0.2, 0.9, 0.2, 0.5),
            false,
        );
    }

    #[function]
    fn easing(&mut self, _ctx: &mut Context<'_>) {
        self.ease_fingerprint = ackee::ease::fingerprint();
        self.eased = ackee::ease::lerp(2.0, 7.0, ackee::ease::bounce_out(0.3));
    }
}

impl Behaviour for Concierge {}

/// Every ABI 1.19 bus reverb call from gameplay code. `CppMixer` in the C++ probe does exactly
/// the same, so the two post the same requests.
#[derive(Component, Debug, Default)]
pub struct Mixer {
    /// What the last `reverb` or `preset` answered.
    #[property]
    set_ok: bool,
    /// What the last `clear` answered.
    #[property]
    clear_ok: bool,
}

#[ackee::functions]
impl Mixer {
    #[function]
    #[allow(clippy::too_many_arguments)]
    fn reverb(
        &mut self,
        ctx: &mut Context<'_>,
        bus: i32,
        mix: f32,
        feedback: f32,
        damping: f32,
        pre_delay: f32,
        seconds: f32,
    ) {
        self.set_ok = match bus_of(bus) {
            Some(bus) => ctx.set_bus_reverb(
                bus,
                ackee::Reverb::new(mix, feedback, damping, pre_delay),
                seconds,
            ),
            None => false,
        };
    }

    #[function]
    fn preset(&mut self, ctx: &mut Context<'_>, bus: i32, preset: i32, seconds: f32) {
        let reverb = ackee::Reverb::PRESETS.get(preset as usize).copied();
        self.set_ok = match (bus_of(bus), reverb) {
            (Some(bus), Some(reverb)) => ctx.set_bus_reverb(bus, reverb, seconds),
            _ => false,
        };
    }

    #[function]
    fn clear(&mut self, ctx: &mut Context<'_>, bus: i32, seconds: f32) {
        self.clear_ok = bus_of(bus).is_some_and(|bus| ctx.clear_bus_reverb(bus, seconds));
    }
}

/// Every ABI 1.20 window mode and monitor call from gameplay code. `CppScreener` in the C++
/// probe does exactly the same, so the two read the same and ask for the same.
#[derive(Component, Debug, Default)]
pub struct Screener {
    /// What `read` found: whether there is a window, its mode, monitor (-1 for none), size and
    /// refresh, how many monitors and display modes the first has, and whether the first's
    /// name and fastest mode are the ones expected.
    #[property]
    has_window: bool,
    #[property]
    mode: i32,
    #[property]
    monitor: i32,
    #[property]
    width: i32,
    #[property]
    height: i32,
    #[property]
    refresh: i32,
    #[property]
    monitors: i32,
    #[property]
    modes: i32,
    #[property]
    name_ok: bool,
    #[property]
    primary: bool,
    #[property]
    fastest: i32,
    /// What the last request answered.
    #[property]
    set_ok: bool,
}

#[ackee::functions]
impl Screener {
    #[function]
    fn read(&mut self, ctx: &mut Context<'_>, name: &str) {
        let state = ctx.window_mode();
        self.has_window = state.is_some();
        if let Some(state) = state {
            self.mode = state.mode as i32;
            self.monitor = state.monitor.map_or(-1, |monitor| monitor as i32);
            self.width = state.size.0 as i32;
            self.height = state.size.1 as i32;
            self.refresh = state.refresh_millihertz as i32;
        }
        let monitors = ctx.monitors();
        self.monitors = monitors.len() as i32;
        self.name_ok = monitors.first().is_some_and(|first| first.name == name);
        self.primary = monitors
            .first()
            .is_some_and(|first| first.primary && first.has_window);
        let modes = ctx.display_modes(0);
        self.modes = modes.len() as i32;
        self.fastest = modes
            .iter()
            .map(|m| m.refresh_millihertz as i32)
            .max()
            .unwrap_or(0);
    }

    #[function]
    fn ask(&mut self, ctx: &mut Context<'_>, mode: i32, monitor: i32, width: i32, height: i32) {
        let mode = ackee::WindowMode::ALL.get(mode as usize).copied();
        let monitor = (monitor >= 0).then_some(monitor as u32);
        let size = (width != 0 || height != 0).then_some((width as u32, height as u32));
        self.set_ok = mode.is_some_and(|mode| ctx.set_window_mode(mode, monitor, size));
    }

    #[function]
    fn fullscreen(
        &mut self,
        ctx: &mut Context<'_>,
        monitor: i32,
        width: i32,
        height: i32,
        refresh: i32,
    ) {
        let monitor = (monitor >= 0).then_some(monitor as u32);
        let mode = ackee::DisplayMode::new(width as u32, height as u32, refresh as u32);
        self.set_ok = ctx.set_fullscreen_mode(monitor, mode);
    }
}

impl Behaviour for Screener {}

/// The SDK's bus for a number, as a game that stores one would map it.
fn bus_of(bus: i32) -> Option<ackee::Bus> {
    Some(match bus {
        0 => ackee::Bus::Master,
        1 => ackee::Bus::Ambience,
        2 => ackee::Bus::Sfx,
        3 => ackee::Bus::Music,
        _ => return None,
    })
}

impl Behaviour for Mixer {}

/// Every ABI 1.26 call from gameplay code: a bus's volume, the three overlap queries (with what
/// they found, in order, beside a sensor's overlaps) and a character's resize. `CppShipper` in
/// the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Shipper {
    #[property]
    volume_ok: bool,
    #[property]
    read_volume: f32,
    #[property]
    spheres: i32,
    #[property]
    boxes: i32,
    #[property]
    capsules: i32,
    /// What each query found first and second, and what the sensor `sensor` names (set by
    /// the test) overlaps, so the results are compared by entity and in order.
    #[property]
    sphere_first: Entity,
    #[property]
    sphere_second: Entity,
    #[property]
    box_first: Entity,
    #[property]
    box_second: Entity,
    #[property]
    capsule_first: Entity,
    #[property]
    capsule_second: Entity,
    #[property]
    sensor: Entity,
    #[property]
    sensor_first: Entity,
    #[property]
    sensor_second: Entity,
    #[property]
    resize_ok: bool,
}

#[ackee::functions]
impl Shipper {
    #[function]
    fn volume(&mut self, ctx: &mut Context<'_>, bus: i32, value: f32) {
        self.volume_ok = bus_of(bus).is_some_and(|bus| ctx.set_bus_volume(bus, value));
        self.read_volume = bus_of(bus).map_or(-1.0, |bus| ctx.bus_volume(bus));
    }

    #[function]
    fn overlaps(&mut self, ctx: &mut Context<'_>, x: f32, y: f32, z: f32, size: f32) {
        let at = ackee::Vec3::new(x, y, z);
        let all = ackee::LayerMask::ALL;
        let nth = |found: &[Entity], n: usize| found.get(n).copied().unwrap_or_default();
        let spheres = ctx.overlap_sphere(at, size, all);
        self.spheres = spheres.len() as i32;
        (self.sphere_first, self.sphere_second) = (nth(&spheres, 0), nth(&spheres, 1));
        let boxes = ctx.overlap_box(at, ackee::Vec3::splat(size), ackee::Quat::IDENTITY, all);
        self.boxes = boxes.len() as i32;
        (self.box_first, self.box_second) = (nth(&boxes, 0), nth(&boxes, 1));
        let capsules = ctx.overlap_capsule(at, size, size * 0.5, ackee::Quat::IDENTITY, all);
        self.capsules = capsules.len() as i32;
        (self.capsule_first, self.capsule_second) = (nth(&capsules, 0), nth(&capsules, 1));
        let sensed = ctx.overlaps_of(self.sensor, all);
        (self.sensor_first, self.sensor_second) = (nth(&sensed, 0), nth(&sensed, 1));
    }

    #[function]
    fn resize(&mut self, ctx: &mut Context<'_>, half_height: f32) {
        self.resize_ok = ctx.resize_character(half_height);
    }
}

impl Behaviour for Shipper {}

/// Every ABI 1.27 call from gameplay code: a bus found by name and filtered, snapshots (one
/// the project has and one it has not), a container's voices with and without a place, a
/// loop's filter, and the music. `CppHeard` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Heard {
    #[property]
    bus: i32,
    #[property]
    filter_ok: bool,
    #[property]
    snapshot_ok: bool,
    #[property]
    missing_ok: bool,
    #[property]
    voice: i32,
    #[property]
    placed: i32,
    #[property]
    voice_filter_ok: bool,
    #[property]
    music_ok: bool,
    #[property]
    stinger_ok: bool,
}

#[ackee::functions]
impl Heard {
    #[function]
    fn mix(&mut self, ctx: &mut Context<'_>) {
        let dialogue = ctx.find_bus("dialogue");
        self.bus = dialogue.map_or(-1, |bus| bus.0 as i32);
        self.filter_ok = dialogue.is_some_and(|bus| ctx.set_bus_filter(bus, 800.0, 100.0, 0.5));
        self.snapshot_ok = ctx.blend_snapshot("underwater", 1.0, 1.0);
        self.missing_ok = ctx.blend_snapshot("pause", 1.0, 0.0);
        let voice = ctx.play_container("sounds/steps.sound.ron", 0.9);
        self.voice = voice.0 as i32;
        self.placed = ctx
            .play_container_at(
                "sounds/shot.sound.ron",
                ackee::Vec3::new(1.0, 2.0, 3.0),
                1.0,
            )
            .0 as i32;
        self.voice_filter_ok = ctx.set_sound_filter(voice, 900.0, 0.0, 0.25);
        self.music_ok = ctx.play_music("music/explore.music.ron", ackee::Quantize::Bar, 1.5);
        self.stinger_ok = ctx.music_stinger("music/hit.wav", ackee::Quantize::Beat, 0.8);
        ctx.set_music_intensity(0.6, 2.0);
        ctx.stop_music(ackee::Quantize::Now, 0.5);
    }
}

impl Behaviour for Heard {}

/// FNV-1a over a text's bytes: how the 1.53 probes report a string as a number.
fn chronicler_hash(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// Every ABI 1.53 call from gameplay code: a navigation link's ends and the wall clock.
/// `CppChronicler` in the C++ probe does exactly the same, in the same order, so the two read
/// the same link and the same clock and report the same numbers.
#[derive(Component, Debug, Default)]
pub struct Chronicler {
    /// Whether the host has both calls.
    #[property]
    has: bool,
    /// The link a path took, as `nav_link` hands it back.
    #[property]
    found: bool,
    #[property]
    start_x: f32,
    #[property]
    start_y: f32,
    #[property]
    start_z: f32,
    #[property]
    end_x: f32,
    #[property]
    end_y: f32,
    #[property]
    end_z: f32,
    #[property]
    span_y: f32,
    #[property]
    kind: i32,
    #[property]
    bidirectional: bool,
    #[property]
    enabled: bool,
    #[property]
    joined: bool,
    #[property]
    radius: f32,
    #[property]
    cost: f32,
    /// Switched off, it said so; switched on again, it said that.
    #[property]
    off: bool,
    #[property]
    on_again: bool,
    /// Whether the null entity has a link (it has not).
    #[property]
    nobody: bool,
    /// The probe's own entity's link: one no path goes through.
    #[property]
    loose_found: bool,
    #[property]
    loose_joined: bool,
    #[property]
    loose_end_y: f32,
    /// The clock.
    #[property]
    clock_found: bool,
    #[property]
    simulated: bool,
    #[property]
    offset: i32,
    #[property]
    stamp_high: i32,
    #[property]
    stamp_low: u32,
    #[property]
    year: i32,
    #[property]
    month: i32,
    #[property]
    day: i32,
    #[property]
    hour: i32,
    #[property]
    minute: i32,
    #[property]
    second: i32,
    #[property]
    weekday: i32,
    #[property]
    local_hour: i32,
    #[property]
    local_minute: i32,
    /// Seconds since a stamp three minutes before the clock's.
    #[property]
    since: i32,
    /// The local date and time as text, hashed.
    #[property]
    iso: u32,
}

#[ackee::functions]
impl Chronicler {
    #[function]
    #[allow(clippy::too_many_arguments)]
    fn survey(
        &mut self,
        ctx: &mut Context<'_>,
        fx: f32,
        fy: f32,
        fz: f32,
        tx: f32,
        ty: f32,
        tz: f32,
    ) {
        self.has = ctx.has_nav_link_ends() && ctx.has_clock();
        let (from, to) = (Vec3::new(fx, fy, fz), Vec3::new(tx, ty, tz));
        // The link's entity is the one the path names.
        let ladder = ctx
            .nav_agent("human")
            .and_then(|agent| ctx.nav_path(agent, from, to))
            .and_then(|path| path.points.iter().find_map(|p| p.link))
            .and_then(|(_, entity)| entity);
        let Some(ladder) = ladder else {
            return;
        };
        let link = ctx.nav_link(ladder);
        self.found = link.is_some();
        if let Some(link) = link {
            (self.start_x, self.start_y, self.start_z) = (link.start.x, link.start.y, link.start.z);
            (self.end_x, self.end_y, self.end_z) = (link.end.x, link.end.y, link.end.z);
            self.span_y = link.span().y;
            self.kind = link.kind as i32;
            self.bidirectional = link.bidirectional;
            self.enabled = link.enabled;
            self.joined = link.joined;
            self.radius = link.radius;
            self.cost = link.cost;
        }
        self.off = ctx.nav_set_link_enabled(ladder, false)
            && ctx.nav_link(ladder).is_some_and(|link| !link.enabled);
        self.on_again = ctx.nav_set_link_enabled(ladder, true)
            && ctx.nav_link(ladder).is_some_and(|link| link.enabled);
        self.nobody = ctx.nav_link(Entity::default()).is_some();
        let own = ctx.nav_link(ctx.entity());
        self.loose_found = own.is_some();
        self.loose_joined = own.is_some_and(|link| link.joined);
        self.loose_end_y = own.map_or(-1.0, |link| link.end.y);
    }

    #[function]
    fn tell_time(&mut self, ctx: &mut Context<'_>) {
        let Some(clock) = ctx.clock() else {
            return;
        };
        self.clock_found = true;
        self.simulated = clock.simulated;
        self.offset = clock.utc_offset_seconds;
        self.stamp_high = (clock.unix_seconds >> 32) as i32;
        self.stamp_low = clock.unix_seconds as u32;
        let utc = clock.utc();
        self.year = utc.year;
        self.month = utc.month as i32;
        self.day = utc.day as i32;
        self.hour = utc.hour as i32;
        self.minute = utc.minute as i32;
        self.second = utc.second as i32;
        self.weekday = utc.weekday as i32;
        let local = clock.local();
        self.local_hour = local.hour as i32;
        self.local_minute = local.minute as i32;
        self.since = clock.seconds_since(clock.unix_seconds - 180) as i32;
        self.iso = chronicler_hash(&format!("{} {}", local.iso_date(), local.iso_time()));
    }
}

impl Behaviour for Chronicler {}

/// Every ABI 1.54 call from gameplay code: the fingers and their gestures, the safe area, which
/// way up, sensors, haptics, permissions and whether the app is in front. `CppHandheld` in the
/// C++ probe does exactly the same, in the same order, and reports the same numbers.
#[derive(Component, Debug, Default)]
pub struct Handheld {
    #[property]
    has: bool,
    #[property]
    touches: i32,
    #[property]
    touch_id: i32,
    #[property]
    touch_x: f32,
    #[property]
    touch_y: f32,
    #[property]
    start_x: f32,
    #[property]
    start_y: f32,
    /// -1 where the screen does not measure it.
    #[property]
    pressure: f32,
    #[property]
    gestures: i32,
    #[property]
    gesture_kind: i32,
    #[property]
    gesture_x: f32,
    #[property]
    gesture_y: f32,
    #[property]
    inset_top: f32,
    #[property]
    inset_bottom: f32,
    #[property]
    orientation: i32,
    #[property]
    locked: bool,
    #[property]
    accelerometer: bool,
    #[property]
    accelerometer_y: f32,
    #[property]
    gyroscope: bool,
    #[property]
    buzzed: bool,
    #[property]
    microphone: i32,
    #[property]
    camera: i32,
    #[property]
    lifecycle: i32,
    #[property]
    device: i32,
}

#[ackee::functions]
impl Handheld {
    #[function]
    fn feel(&mut self, ctx: &mut Context<'_>) {
        use ackee::{Gesture, Haptic, OrientationLock, Permission, Sensor};
        self.has = ctx.has_mobile();
        let touches = ctx.touches();
        self.touches = touches.len() as i32;
        if let Some(touch) = touches.first() {
            self.touch_id = touch.id as i32;
            (self.touch_x, self.touch_y) = (touch.position.x, touch.position.y);
            (self.start_x, self.start_y) = (touch.start.x, touch.start.y);
            self.pressure = touch.pressure.unwrap_or(-1.0);
        }
        let gestures = ctx.gestures();
        self.gestures = gestures.len() as i32;
        if let Some(gesture) = gestures.first() {
            let (kind, at) = match *gesture {
                Gesture::Tap { position } => (0, position),
                Gesture::DoubleTap { position } => (1, position),
                Gesture::LongPress { position } => (2, position),
                Gesture::Swipe {
                    start, direction, ..
                } => {
                    let kind = match direction.x.abs() >= direction.y.abs() {
                        true if direction.x < 0.0 => 3,
                        true => 4,
                        false if direction.y < 0.0 => 5,
                        false => 6,
                    };
                    (kind, start)
                }
                Gesture::Pinch { center, .. } => (7, center),
                Gesture::Rotate { center, .. } => (8, center),
            };
            self.gesture_kind = kind;
            (self.gesture_x, self.gesture_y) = (at.x, at.y);
        }
        let insets = ctx.safe_area();
        (self.inset_top, self.inset_bottom) = (insets.top, insets.bottom);
        self.orientation = ctx.orientation() as i32;
        self.locked = ctx.set_orientation(OrientationLock::Landscape);
        let accelerometer = ctx.sensor(Sensor::Accelerometer);
        self.accelerometer = accelerometer.is_some();
        self.accelerometer_y = accelerometer.map_or(0.0, |a| a.y);
        self.gyroscope = ctx.sensor(Sensor::Gyroscope).is_some();
        self.buzzed = ctx.haptic(Haptic::Medium, 0.5);
        self.microphone = ctx.request_permission(Permission::Microphone) as i32;
        self.camera = ctx.permission(Permission::Camera) as i32;
        self.lifecycle = ctx.lifecycle() as i32;
        self.device = ctx.last_input_device() as i32;
    }
}

impl Behaviour for Handheld {}

/// In-app purchases from gameplay code (ABI 1.54, Phase 100A25). `CppShopper` in the C++ probe
/// does exactly the same, in the same order, and hears the same.
#[derive(Component, Debug, Default)]
pub struct Shopper {
    /// What the store said, an event a line.
    #[property]
    heard: AString,
    #[property]
    asked: i32,
}

#[ackee::functions]
impl Shopper {
    #[function]
    fn browse(&mut self, ctx: &mut Context<'_>) {
        self.asked = i32::from(ctx.request_products(&["remove_ads", "coins", "nothing"]));
        self.asked += i32::from(ctx.request_products(&[]));
        self.hear(ctx);
    }

    #[function]
    fn buy(&mut self, ctx: &mut Context<'_>, product: &str) {
        self.asked = i32::from(ctx.buy_product(product));
        self.hear(ctx);
    }

    #[function]
    fn restore(&mut self, ctx: &mut Context<'_>) {
        self.asked = i32::from(ctx.restore_purchases());
        self.hear(ctx);
    }
}

impl Shopper {
    fn hear(&mut self, ctx: &mut Context<'_>) {
        use ackee::PurchaseEvent;
        let mut heard = String::new();
        while let Some(event) = ctx.next_purchase_event() {
            let line = match event {
                PurchaseEvent::Product {
                    product,
                    kind,
                    title,
                    price,
                } => format!("product {product} {} {title} {price}", kind as i32),
                PurchaseEvent::ProductsEnd => "products end".into(),
                PurchaseEvent::Purchased {
                    product,
                    transaction,
                } => {
                    ctx.finish_purchase(&transaction);
                    format!("purchased {product} {transaction}")
                }
                PurchaseEvent::Cancelled { product } => format!("cancelled {product}"),
                PurchaseEvent::Pending { product } => format!("pending {product}"),
                PurchaseEvent::Failed { product, reason } => format!("failed {product} {reason}"),
                PurchaseEvent::Unavailable { product } => format!("unavailable {product}"),
                PurchaseEvent::Restored { product } => format!("restored {product}"),
                PurchaseEvent::RestoreEnd => "restore end".into(),
            };
            heard.push_str(&line);
            heard.push('\n');
        }
        self.heard = AString::from(heard.as_str());
    }
}

impl Behaviour for Shopper {}

/// A scope's lens from gameplay code (ABI 1.55, ADR 0154). `CppScoper` in the C++ probe does
/// exactly the same, in the same order, and is answered the same.
#[derive(Component, Debug, Default)]
pub struct Scoper {
    /// The engine has the call.
    #[property]
    has_scope: bool,
    /// What raising a 6x scope answered.
    #[property]
    raised: bool,
    /// What a lens with no radius answered.
    #[property]
    no_radius: bool,
    /// What a 4x scope off centre, with a hard edge, answered.
    #[property]
    switched: bool,
    /// What lowering it answered.
    #[property]
    lowered: bool,
}

#[ackee::functions]
impl Scoper {
    #[function]
    fn raise(&mut self, ctx: &mut Context<'_>) {
        use ackee::ScopeView;
        let six = ScopeView {
            fov_degrees: 75.0 / 6.0,
            center: Vec2::new(0.5, 0.5),
            radius: 0.3,
            feather: 0.05,
        };
        self.has_scope = ctx.has_scope_view();
        self.raised = ctx.set_scope_view(Some(six));
        self.no_radius = ctx.set_scope_view(Some(ScopeView { radius: 0.0, ..six }));
        self.switched = ctx.set_scope_view(Some(ScopeView {
            fov_degrees: 75.0 / 4.0,
            center: Vec2::new(0.7, 0.4),
            radius: 0.25,
            feather: 0.0,
        }));
    }

    #[function]
    fn lower(&mut self, ctx: &mut Context<'_>) {
        self.lowered = ctx.set_scope_view(None);
    }
}

impl Behaviour for Scoper {}

/// Painted trees from gameplay code (ABI 1.57, ADR 0156). `CppWoodsman` in the C++ probe does
/// exactly the same, in the same order, and is answered the same.
#[derive(Component, Debug, Default)]
pub struct Woodsman {
    /// The engine has the calls.
    #[property]
    has_trees: bool,
    /// The index of the tree nearest (8.2, 3, 0), and where it stands.
    #[property]
    found: i32,
    #[property]
    at: Vec3,
    /// Whether there is one at (4, 3, 0).
    #[property]
    beside: bool,
    /// How many a blow of 50 fells, and one of 150.
    #[property]
    stands: i32,
    #[property]
    fell: i32,
    /// How many it is told of, and the way the first goes.
    #[property]
    told: i32,
    #[property]
    way: Vec3,
    /// Nothing stands there any more.
    #[property]
    gone: bool,
}

#[ackee::functions]
impl Woodsman {
    #[function]
    fn work(&mut self, ctx: &mut Context<'_>) {
        let point = Vec3::new(8.2, 3.0, 0.0);
        self.has_trees = ctx.has_terrain_trees();
        let tree = ctx.terrain_tree_at(point, 0.5);
        self.found = tree.map_or(-1, |tree| tree.index as i32);
        self.at = tree.map_or(Vec3::ZERO, |tree| tree.position);
        self.beside = ctx.terrain_tree_at(Vec3::new(4.0, 3.0, 0.0), 0.5).is_some();
        self.stands = ctx.terrain_fell_trees(point, 1.0, Vec3::Z, 50.0) as i32;
        self.fell = ctx.terrain_fell_trees(point, 1.0, Vec3::Z, 150.0) as i32;
        let felled = ctx.terrain_trees_felled();
        self.told = felled.len() as i32;
        self.way = felled.first().map_or(Vec3::ZERO, |tree| tree.direction);
        self.gone = ctx.terrain_tree_at(point, 0.5).is_none();
    }
}

impl Behaviour for Woodsman {}

/// Joining, hosting and leaving from gameplay code (ABI 1.57, ADR 0158). `CppCaller` in the C++
/// probe does exactly the same, in the same order, and is answered the same.
#[derive(Component, Debug, Default)]
pub struct Caller {
    /// The engine has the calls.
    #[property]
    has_join: bool,
    /// What joining no address, and with no token, answered.
    #[property]
    nowhere: bool,
    #[property]
    no_token: bool,
    /// Where the machine stood before it joined, what joining answered, and where it stood then.
    #[property]
    before: i32,
    #[property]
    dialled: bool,
    #[property]
    after: i32,
    #[property]
    hung_up: bool,
    #[property]
    hosting: bool,
    /// Whether there was a token to give away.
    #[property]
    a_token: bool,
}

#[ackee::functions]
impl Caller {
    #[function]
    fn dial(&mut self, ctx: &mut Context<'_>) {
        self.has_join = ctx.has_net_join();
        self.before = ctx.net_state() as i32;
        self.nowhere = ctx.net_connect("not an address", None);
        self.no_token = ctx.net_connect("play.example.org", Some("not a token"));
        self.dialled = ctx.net_connect("play.example.org:9000", None);
        self.after = ctx.net_state() as i32;
    }

    #[function]
    fn hang_up(&mut self, ctx: &mut Context<'_>) {
        self.hung_up = ctx.net_disconnect();
    }

    #[function]
    fn host(&mut self, ctx: &mut Context<'_>) {
        self.hosting = ctx.net_listen(9001, true);
        self.a_token = ctx.net_issue_token(7, 60).is_some();
    }
}

impl Behaviour for Caller {}

/// A thermal sight from gameplay code (ABI 1.57, ADR 0159). `CppGunner` in the C++ probe does
/// exactly the same, in the same order, and is answered the same.
#[derive(Component, Debug, Default)]
pub struct Gunner {
    /// The engine has the call.
    #[property]
    has_thermal: bool,
    /// What switching it on, asking for a view with no gain, and switching it off answered.
    #[property]
    on: bool,
    #[property]
    no_gain: bool,
    #[property]
    off: bool,
}

#[ackee::functions]
impl Gunner {
    #[function]
    fn look(&mut self, ctx: &mut Context<'_>) {
        use ackee::ThermalView;
        let sight = ThermalView {
            white_hot: false,
            gain: 2.0,
            noise: 0.5,
            resolution: 0.5,
        };
        self.has_thermal = ctx.has_thermal_view();
        self.on = ctx.set_thermal_view(Some(sight));
        self.no_gain = ctx.set_thermal_view(Some(ThermalView { gain: 0.0, ..sight }));
    }

    #[function]
    fn look_up(&mut self, ctx: &mut Context<'_>) {
        self.off = ctx.set_thermal_view(None);
    }
}

impl Behaviour for Gunner {}

/// Filled triangles from gameplay code (ABI 1.58, ADR 0160). `CppSketcher` in the C++ probe does
/// exactly the same, in the same order, and draws the same.
#[derive(Component, Debug, Default)]
pub struct Sketcher {
    /// The engine has the call.
    #[property]
    has_triangles: bool,
}

#[ackee::functions]
impl Sketcher {
    /// One triangle, its corners red, green and half-clear blue, and a point left over; then a
    /// list with too few colours for a triangle, which draws nothing.
    #[function]
    fn sketch(&mut self, ctx: &mut Context<'_>) {
        self.has_triangles = ctx.has_ui_triangles();
        ctx.ui_triangles(
            &[
                Vec2::new(10.0, 20.0),
                Vec2::new(110.0, 20.0),
                Vec2::new(10.0, 120.0),
                Vec2::new(500.0, 500.0),
            ],
            &[
                Color::rgb(1.0, 0.0, 0.0),
                Color::rgb(0.0, 1.0, 0.0),
                Color::rgba(0.0, 0.0, 1.0, 0.5),
                Color::WHITE,
            ],
        );
        ctx.ui_triangles(
            &[Vec2::ZERO, Vec2::X, Vec2::Y],
            &[Color::WHITE, Color::WHITE],
        );
    }
}

impl Behaviour for Sketcher {}

/// Every ABI 1.18 navigation call from gameplay code. `CppNavigator` in the C++ probe does
/// exactly the same, in the same order, so the two report the same numbers on the same mesh.
#[derive(Component, Debug, Default)]
pub struct Navigator {
    /// What `navigate` found.
    #[property]
    agent: i32,
    #[property]
    found: bool,
    #[property]
    partial: bool,
    #[property]
    points: i32,
    #[property]
    length: f32,
    #[property]
    link_kind: i32,
    #[property]
    link_index: i32,
    #[property]
    height: f32,
    #[property]
    wall: f32,
    #[property]
    random_x: f32,
    #[property]
    random_z: f32,
    #[property]
    water: i32,
    #[property]
    stale: bool,
    path: Option<ackee::NavPath>,
}

#[ackee::functions]
impl Navigator {
    #[function]
    #[allow(clippy::too_many_arguments)]
    fn navigate(
        &mut self,
        ctx: &mut Context<'_>,
        fx: f32,
        fy: f32,
        fz: f32,
        tx: f32,
        ty: f32,
        tz: f32,
    ) {
        let (from, to) = (Vec3::new(fx, fy, fz), Vec3::new(tx, ty, tz));
        let Some(agent) = ctx.nav_agent("human") else {
            self.agent = -1;
            return;
        };
        self.agent = agent.index() as i32;
        self.path = ctx.nav_path(agent, from, to);
        self.found = self.path.is_some();
        let path = self.path.clone().unwrap_or_default();
        self.partial = path.partial;
        self.points = path.points.len() as i32;
        self.length = path.length();
        let link = path.points.iter().find_map(|p| p.link);
        self.link_kind = link.map_or(-1, |(kind, _)| kind as i32);
        self.link_index = link.and_then(|(_, e)| e).map_or(-1, |e| e.index() as i32);
        self.height = ctx.nav_height(agent, to).unwrap_or(-100.0);
        self.wall = ctx
            .nav_raycast(agent, from, to)
            .map_or(-1.0, |hit| hit.fraction);
        let random = ctx
            .nav_random_point(agent, from, 4.0, 7)
            .unwrap_or(Vec3::ZERO);
        (self.random_x, self.random_z) = (random.x, random.z);
        self.water = ctx.nav_area("water").map_or(-1, i32::from);
    }

    #[function]
    #[allow(clippy::too_many_arguments)]
    fn rebuild(
        &mut self,
        ctx: &mut Context<'_>,
        ax: f32,
        ay: f32,
        az: f32,
        bx: f32,
        by: f32,
        bz: f32,
    ) {
        ctx.nav_rebuild(Vec3::new(ax, ay, az), Vec3::new(bx, by, bz));
    }

    #[function]
    fn check_stale(&mut self, ctx: &mut Context<'_>) {
        let agent = ctx.nav_agent("human");
        self.stale = match (agent, &self.path) {
            (Some(agent), Some(path)) => ctx.nav_path_stale(agent, path),
            _ => false,
        };
    }
}

impl Behaviour for Navigator {}

/// Every ABI 1.15 weather, clock and looping-sound call from gameplay code. `CppWeather` in the
/// C++ probe does exactly the same, in the same order, so the two report the same numbers about
/// the same weather.
#[derive(Component, Debug, Default)]
pub struct Weatherman {
    /// What `read` saw of the state in force.
    #[property]
    cloud: f32,
    #[property]
    wind_speed: f32,
    #[property]
    temperature: f32,
    #[property]
    hours: f32,
    #[property]
    date: i32,
    #[property]
    snowing: bool,
    /// The sun's direction, and whether it is up.
    #[property]
    sun_x: f32,
    #[property]
    sun_y: f32,
    #[property]
    sun_z: f32,
    /// What the setters answered.
    #[property]
    set_ok: bool,
    #[property]
    preset_ok: bool,
    #[property]
    clock_ok: bool,
    /// Whether a field that is not a number was refused, and a preset that is not there.
    #[property]
    refused: bool,
    /// The loop `listen` started, and what its volume and stop answered.
    #[property]
    loop_started: bool,
    #[property]
    loop_handle: i32,
    /// This step's events, as a component that flinches at thunder counts them.
    #[property]
    changes: i32,
    #[property]
    strikes: i32,
    #[property]
    nearest_strike: f32,
    #[property]
    strike_tick: i32,
}

#[ackee::functions]
impl Weatherman {
    /// Reads the state, the clock and the sun. Every machine may do this, client or not.
    #[function]
    fn read(&mut self, ctx: &mut Context<'_>) {
        let weather = ctx.weather().unwrap_or_default();
        self.cloud = weather.cloud_cover;
        self.wind_speed = weather.wind_speed;
        self.temperature = weather.temperature;
        self.date = weather.date as i32;
        self.snowing = weather.precipitation == Precipitation::Snow;
        self.hours = ctx.time_of_day();
        let sun = ctx.sun_direction();
        (self.sun_x, self.sun_y, self.sun_z) = (sun.x, sun.y, sun.z);
    }

    /// Asks for a storm: reads the state, changes the four fields a storm is, and sets it back
    /// over `seconds`. The fields it says nothing about ask for what they already have.
    #[function]
    fn brew(&mut self, ctx: &mut Context<'_>, seconds: f32) {
        let mut weather = ctx.weather().unwrap_or_default();
        weather.cloud_cover = 1.0;
        weather.precipitation_intensity = 0.8;
        weather.wind_speed = 18.0;
        weather.lightning_rate = 240.0;
        self.set_ok = ctx.set_weather(&weather, seconds);
        // A field that is not a number sets nothing at all, rather than half of it.
        weather.temperature = f32::NAN;
        let nan_refused = !ctx.set_weather(&weather, seconds);
        let nonesuch_refused = !ctx.set_weather_preset("nonesuch", 1.0);
        self.refused = nan_refused && nonesuch_refused;
    }

    /// Applies a preset by name and moves the clock.
    #[function]
    fn settle(&mut self, ctx: &mut Context<'_>, preset: &str, hours: f32) {
        self.preset_ok = ctx.set_weather_preset(preset, 0.0);
        self.clock_ok = ctx.set_time_of_day(hours);
    }

    /// Polls this step's weather events the way a component that flinches at thunder does.
    #[function]
    fn watch_sky(&mut self, ctx: &mut Context<'_>) {
        for event in ctx.weather_events() {
            match event {
                WeatherEvent::Changed => self.changes += 1,
                WeatherEvent::Lightning { distance, tick, .. } => {
                    self.strikes += 1;
                    self.nearest_strike = distance;
                    self.strike_tick = tick as i32;
                }
            }
        }
    }

    /// Starts an ambience loop, turns it down and stops it with a fade.
    #[function]
    fn listen(&mut self, ctx: &mut Context<'_>) {
        let bed = ctx.play_loop("wind.wav", 0.4);
        self.loop_started = bed.is_valid();
        self.loop_handle = bed.0 as i32;
        ctx.set_loop_volume(bed, 0.9);
        ctx.stop_loop(bed, 1.5);
    }
}

impl Behaviour for Weatherman {}

/// Every ABI 1.17 gamepad call from gameplay code. `CppGamer` in the C++ probe does exactly the
/// same, in the same order, so the two report the same pad the same way.
#[derive(Component, Debug, Default)]
pub struct Gamer {
    #[property]
    count: i32,
    #[property]
    connected: bool,
    /// Slot 2 by number, and slot 5, which is empty.
    #[property]
    slot2: bool,
    #[property]
    slot5: bool,
    #[property]
    south_down: bool,
    #[property]
    north_pressed: bool,
    #[property]
    east_released: bool,
    #[property]
    trigger_down: bool,
    #[property]
    trigger: f32,
    #[property]
    stick_x: f32,
    #[property]
    stick_y: f32,
    #[property]
    look_x: f32,
    /// `ACKEE_PAD_FAMILY_*`.
    #[property]
    family: i32,
    #[property]
    on_pad: bool,
    /// The input map's names for "Jump" on each device, and how many "Move" has on the pad.
    #[property]
    jump_pad: bool,
    #[property]
    jump_keys: bool,
    #[property]
    move_pad: i32,
    #[property]
    rumbled: bool,
    #[property]
    rumbled_nothing: bool,
    /// The wheel this frame.
    #[property]
    wheel_y: f32,
}

#[ackee::functions]
impl Gamer {
    /// Reads the player's pad and one by its slot.
    #[function]
    fn read(&mut self, ctx: &mut Context<'_>) {
        self.count = ctx.pad_count() as i32;
        self.connected = ctx.pad_connected(Pad::PLAYER);
        self.slot2 = ctx.pad_connected(Pad::slot(2));
        self.slot5 = ctx.pad_connected(Pad::slot(5));
        self.south_down = ctx.pad_down(Pad::PLAYER, PadButton::South);
        self.north_pressed = ctx.pad_pressed(Pad::PLAYER, PadButton::North);
        self.east_released = ctx.pad_released(Pad::slot(2), PadButton::East);
        self.trigger_down = ctx.pad_down(Pad::PLAYER, PadButton::RightTrigger);
        self.trigger = ctx.pad_axis(Pad::PLAYER, PadAxis::RightTrigger);
        let stick = ctx.pad_stick(Pad::PLAYER, PadStick::Left);
        (self.stick_x, self.stick_y) = (stick.x, stick.y);
        self.look_x = ctx.pad_axis(Pad::PLAYER, PadAxis::RightX);
        self.family = match ctx.pad_family(Pad::PLAYER) {
            None => 0,
            Some(PadFamily::Generic) => 1,
            Some(PadFamily::Xbox) => 2,
            Some(PadFamily::PlayStation) => 3,
            Some(PadFamily::Nintendo) => 4,
            Some(PadFamily::Steam) => 5,
        };
        self.on_pad = ctx.last_input_device() == InputDevice::Gamepad;
        self.jump_pad = ctx.binding_names("Jump", InputDevice::Gamepad) == ["PadSouth"];
        self.jump_keys = ctx.binding_names("Jump", InputDevice::KeyboardMouse) == ["Space"];
        self.move_pad = ctx.binding_names("Move", InputDevice::Gamepad).len() as i32;
        self.wheel_y = ctx.mouse_wheel().y;
    }

    /// Rumbles the player's pad and one that is not there, and widens the deadzones.
    #[function]
    fn shake(&mut self, ctx: &mut Context<'_>) {
        self.rumbled = ctx.rumble(Pad::PLAYER, 0.75, 0.25, 0.2);
        self.rumbled_nothing = ctx.rumble(Pad::slot(5), 1.0, 1.0, 1.0);
        ctx.set_pad_deadzones(0.2, 0.4);
    }
}

impl Behaviour for Gamer {}

/// Every ABI 1.21 consent call from gameplay code. `CppSteward` in the C++ probe does exactly
/// the same, so the two read and record the same.
#[derive(Component, Debug, Default)]
pub struct Steward {
    /// What `read` found: whether the host has the calls, the two answers (-1 not asked, 0
    /// refused, 1 agreed) and the reports waiting.
    #[property]
    has: bool,
    #[property]
    crash: i32,
    #[property]
    telemetry: i32,
    #[property]
    pending: i32,
    /// What the last `answer` answered.
    #[property]
    set_ok: bool,
}

fn answer_code(consent: ackee::Consent) -> i32 {
    match consent {
        ackee::Consent::Unset => -1,
        ackee::Consent::Refused => 0,
        ackee::Consent::Granted => 1,
    }
}

#[ackee::functions]
impl Steward {
    #[function]
    fn read(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_consent();
        self.crash = answer_code(ctx.consent(ackee::Sharing::CrashReports));
        self.telemetry = answer_code(ctx.consent(ackee::Sharing::Telemetry));
        self.pending = ctx.crash_reports_pending() as i32;
    }

    #[function]
    fn answer(&mut self, ctx: &mut Context<'_>, telemetry: bool, granted: bool) {
        let kind = if telemetry {
            ackee::Sharing::Telemetry
        } else {
            ackee::Sharing::CrashReports
        };
        self.set_ok = ctx.set_consent(kind, granted);
    }
}

impl Behaviour for Steward {}

/// Every ABI 1.28 call from gameplay code (Phase 42e): a sequence played, timed and stopped
/// twice, one that does not load, a montage into a slot from a section, its state, a jump to a
/// section it has and one it has not, its stop, and a property clip played and stopped.
/// `CppDirector` in the C++ probe does exactly the same, so the two leave the same calls behind.
#[derive(Component, Debug, Default)]
pub struct Director {
    #[property]
    sequence: i32,
    #[property]
    time: f32,
    #[property]
    missing: i32,
    #[property]
    stopped: bool,
    #[property]
    stopped_again: bool,
    #[property]
    montage: i32,
    #[property]
    state: i32,
    #[property]
    jumped: bool,
    #[property]
    missed_jump: bool,
    #[property]
    montage_stopped: bool,
    #[property]
    clip_ok: bool,
    #[property]
    clip_stopped: bool,
}

#[ackee::functions]
impl Director {
    #[function]
    fn direct(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        let intro = ctx.play_sequence("cutscenes/intro.sequence.ron");
        self.sequence = intro.map_or(0, |h| h.0 as i32);
        self.time = intro.and_then(|h| ctx.sequence_time(h)).unwrap_or(-1.0);
        self.missing = ctx
            .play_sequence("missing.sequence.ron")
            .map_or(0, |h| h.0 as i32);
        self.stopped = intro.is_some_and(|h| ctx.stop_sequence(h));
        self.stopped_again = intro.is_some_and(|h| ctx.stop_sequence(h));
        let punch = ctx.play_montage(
            me,
            "UpperBody",
            "montages/punch.montage.ron",
            Some("Second"),
        );
        self.montage = punch.map_or(0, |m| m.0 as i32);
        self.state = punch.map_or(-1, |m| match ctx.montage_state(me, m) {
            ackee::MontageState::Unknown => 0,
            ackee::MontageState::Playing => 1,
            ackee::MontageState::Completed => 2,
            ackee::MontageState::Interrupted => 3,
            ackee::MontageState::Stopped => 4,
        });
        self.jumped = ctx.jump_montage(me, "UpperBody", "Finish");
        self.missed_jump = ctx.jump_montage(me, "UpperBody", "Nowhere");
        self.montage_stopped = ctx.stop_montage(me, "UpperBody", 0.25);
        self.clip_ok = ctx.play_property_clip(me, "clips/door.propclip.ron");
        self.clip_stopped = ctx.stop_property_clip(me);
    }
}

impl Behaviour for Director {}

/// Every ABI 1.29 call from gameplay code (Phase 43e): a scene added and its state, an empty
/// path, a scene change and its progress before and after it is asked for, a second change in
/// the same frame, and the added scene removed twice. `CppStreamer` in the C++ probe does
/// exactly the same, so the two leave the same world behind.
#[derive(Component, Debug, Default)]
pub struct Streamer {
    #[property]
    east: i32,
    #[property]
    east_state: i32,
    #[property]
    empty: i32,
    #[property]
    progress_before: f32,
    #[property]
    changed: bool,
    #[property]
    progress: f32,
    #[property]
    changed_again: bool,
    #[property]
    removed: bool,
    #[property]
    removed_again: bool,
    #[property]
    east_after: i32,
}

fn added_number(state: ackee::AddedScene) -> i32 {
    match state {
        ackee::AddedScene::None => 0,
        ackee::AddedScene::Pending => 1,
        ackee::AddedScene::Loaded => 2,
    }
}

#[ackee::functions]
impl Streamer {
    #[function]
    fn stream(&mut self, ctx: &mut Context<'_>) {
        let east = ctx.add_scene("levels/east.ron");
        self.east = east.map_or(0, |h| h.0 as i32);
        self.east_state = east.map_or(-1, |h| added_number(ctx.added_scene(h)));
        self.empty = ctx.add_scene("").map_or(0, |h| h.0 as i32);
        self.progress_before = ctx.scene_change_progress().unwrap_or(-1.0);
        self.changed = ctx.change_scene("levels/next.ron");
        self.progress = ctx.scene_change_progress().unwrap_or(-1.0);
        self.changed_again = ctx.change_scene("levels/other.ron");
        self.removed = east.is_some_and(|h| ctx.remove_scene(h));
        self.removed_again = east.is_some_and(|h| ctx.remove_scene(h));
        self.east_after = east.map_or(-1, |h| added_number(ctx.added_scene(h)));
    }
}

impl Behaviour for Streamer {}

/// Every ABI 1.30 call from gameplay code (Phase 44e): an achievement unlocked twice and read,
/// a stat set and a NaN refused, a stat nobody set, two scores, a presence, the overlay, a lobby
/// and a relay host. `CppStorefront` in the C++ probe does exactly the same, so the two leave the
/// same record behind.
#[derive(Component, Debug, Default)]
pub struct Storefront {
    #[property]
    first: bool,
    #[property]
    again: bool,
    #[property]
    unlocked: bool,
    #[property]
    stat_set: bool,
    #[property]
    nan_refused: bool,
    #[property]
    kills: f64,
    #[property]
    missing_stat: bool,
    #[property]
    overlay: bool,
    #[property]
    lobby: bool,
    #[property]
    relay: bool,
}

#[ackee::functions]
impl Storefront {
    #[function]
    fn store(&mut self, ctx: &mut Context<'_>) {
        self.first = ctx.unlock_achievement("first_blood");
        self.again = ctx.unlock_achievement("first_blood");
        self.unlocked = ctx.achievement_unlocked("first_blood");
        self.stat_set = ctx.set_stat("kills", 3.0);
        self.nan_refused = !ctx.set_stat("kills", f64::NAN);
        self.kills = ctx.stat("kills").unwrap_or(-1.0);
        self.missing_stat = ctx.stat("deaths").is_none();
        ctx.submit_score("arena", 40);
        ctx.submit_score("arena", 25);
        ctx.set_presence("status", "In the arena");
        self.overlay = ctx.overlay_active();
        self.lobby = ctx.create_lobby(4, true).is_some();
        self.relay = ctx.host_over_relay();
    }
}

impl Behaviour for Storefront {}

/// Every ABI 1.50 call from gameplay code (Phase 44f): DLC owned and not, the store's page for
/// one in the cart, and one installed while the game runs, taken once. `CppStall` in the C++
/// probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Stall {
    #[property]
    has: bool,
    #[property]
    owned: bool,
    #[property]
    not_owned: bool,
    #[property]
    opened: bool,
    #[property]
    installed: i32,
    #[property]
    none_left: bool,
}

#[ackee::functions]
impl Stall {
    #[function]
    fn shop(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_dlc();
        self.owned = ctx.dlc_owned(1001);
        self.not_owned = !ctx.dlc_owned(1002);
        self.opened = ctx.open_store(1002, true);
        self.installed = ctx.take_dlc_installed().map_or(-1, |id| id as i32);
        self.none_left = ctx.take_dlc_installed().is_none();
    }
}

impl Behaviour for Stall {}

/// Every ABI 1.51 2D call from gameplay code (Phases 58d and 58c): the events a 2D
/// skeleton's clip passed, one with a name longer than the SDK's first buffer, and a 2D light
/// shaped and refused a negative softness. `CppFlipbook` in the C++ probe does exactly the
/// same.
#[derive(Component, Debug, Default)]
pub struct Flipbook {
    #[property]
    has: bool,
    #[property]
    count: i32,
    #[property]
    first_step: bool,
    #[property]
    second_length: i32,
    #[property]
    second_sound: bool,
    #[property]
    shaped: bool,
    #[property]
    refused: bool,
}

#[ackee::functions]
impl Flipbook {
    #[function]
    fn listen(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.has = ctx.has_2d_extras();
        let events = ctx.skeleton2d_events(me);
        self.count = events.len() as i32;
        self.first_step = events
            .first()
            .is_some_and(|e| e.name == "step" && e.kind == ackee::Skeleton2dEventKind::Event);
        self.second_length = events.get(1).map_or(-1, |e| e.name.len() as i32);
        self.second_sound = events
            .get(1)
            .is_some_and(|e| e.kind == ackee::Skeleton2dEventKind::Sound);
        self.shaped = ctx.set_light_2d_shape(me, 2.5, 0.75, 0.125);
        self.refused = !ctx.set_light_2d_shape(me, 1.0, -1.0, 0.0);
    }
}

impl Behaviour for Flipbook {}

/// Every ABI 1.51 weather surface call and `weather_for` from gameplay code (Phases 53f and
/// 54a): deep snow on a ploughed path and in the drift beside it, a rut in the mud, and the
/// weather the probe's own (undead) entity feels and an entity with no place does not.
/// `CppWader` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Wader {
    #[property]
    has: bool,
    #[property]
    resistance_path: f32,
    #[property]
    resistance_drift: f32,
    #[property]
    depth_path: f32,
    #[property]
    mud: f32,
    #[property]
    felt: bool,
    #[property]
    felt_temperature: f32,
    #[property]
    bare_feels: bool,
}

#[ackee::functions]
impl Wader {
    #[function]
    fn wade(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_weather_surfaces();
        self.resistance_path = ctx.deep_snow_resistance(Vec3::new(5.0, 0.0, 0.0));
        self.resistance_drift = ctx.deep_snow_resistance(Vec3::new(5.0, 0.0, 3.0));
        self.depth_path = ctx.deep_snow_at(Vec3::new(5.0, 0.0, 0.0));
        self.mud = ctx.mud_at(Vec3::new(4.0, 0.0, -10.0));
        let felt = ctx.weather_for(ctx.entity());
        self.felt = felt.is_some();
        self.felt_temperature = felt.map_or(0.0, |w| w.temperature);
        self.bare_feels = ctx
            .find_entity("Bare")
            .is_some_and(|bare| ctx.weather_for(bare).is_some());
    }
}

impl Behaviour for Wader {}

/// Every ABI 1.51 far field call from gameplay code (Phase 77): a data layer switched and one
/// the scene lacks, the grid's cells in the world, loading, not asked for and missing, and
/// whether a place is ready and the clock held, at points relative to a moved origin.
/// `CppCartographer` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Cartographer {
    #[property]
    has: bool,
    #[property]
    night_before: i32,
    #[property]
    switched: bool,
    #[property]
    night_after: i32,
    #[property]
    day: i32,
    #[property]
    nowhere_switched: bool,
    #[property]
    nowhere: i32,
    #[property]
    in_world: i32,
    #[property]
    loading: i32,
    #[property]
    idle: i32,
    #[property]
    no_cell: i32,
    #[property]
    no_layer: i32,
    #[property]
    ready: bool,
    #[property]
    not_ready: bool,
    #[property]
    held: bool,
}

/// A layer's state as the probes keep it: 1 on, 0 off, -1 not declared.
fn layer_code(on: Option<bool>) -> i32 {
    on.map_or(-1, i32::from)
}

/// A cell's state as the probes keep it: the ABI's numbers.
fn cell_code(cell: ackee::GridCell) -> i32 {
    match cell {
        ackee::GridCell::None => -1,
        ackee::GridCell::Idle => 0,
        ackee::GridCell::Loading => 1,
        ackee::GridCell::Loaded => 2,
        ackee::GridCell::InWorld => 3,
    }
}

#[ackee::functions]
impl Cartographer {
    #[function]
    fn survey(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_far_field();
        self.night_before = layer_code(ctx.data_layer("night"));
        self.switched = ctx.set_data_layer("night", true);
        self.night_after = layer_code(ctx.data_layer("night"));
        self.day = layer_code(ctx.data_layer("day"));
        self.nowhere_switched = ctx.set_data_layer("nowhere", true);
        self.nowhere = layer_code(ctx.data_layer("nowhere"));
        let home = Vec3::new(-246.0, 0.0, 10.0);
        self.in_world = cell_code(ctx.grid_cell("main", home));
        self.loading = cell_code(ctx.grid_cell("main", Vec3::new(44.0, 0.0, 10.0)));
        self.idle = cell_code(ctx.grid_cell("main", Vec3::new(-246.0, 0.0, 300.0)));
        self.no_cell = cell_code(ctx.grid_cell("main", Vec3::new(-556.0, 0.0, 10.0)));
        self.no_layer = cell_code(ctx.grid_cell("far", home));
        self.ready = ctx.world_ready_at(home);
        self.not_ready = ctx.world_ready_at(Vec3::new(44.0, 0.0, 10.0));
        self.held = ctx.world_streaming_held();
    }
}

impl Behaviour for Cartographer {}

/// Every ABI 1.51 per-entity material call from gameplay code (Phase 74c), headless: a
/// parameter set on the probe's own entity and read back, one never set (which without a
/// renderer has no graph to answer it), refusals, and then the values cleared. `CppPainter`
/// in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Painter {
    #[property]
    has: bool,
    #[property]
    set: bool,
    #[property]
    read_y: f32,
    #[property]
    missing: bool,
    #[property]
    refused_nan: bool,
    #[property]
    refused_empty: bool,
    #[property]
    cleared: bool,
    #[property]
    gone: bool,
}

#[ackee::functions]
impl Painter {
    #[function]
    fn paint(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.has = ctx.has_entity_materials();
        self.set = ctx.set_material_parameter_on(me, "glow", [1.0, 0.5, 0.25, 1.0]);
        self.read_y = ctx.material_parameter_on(me, "glow").map_or(-1.0, |v| v[1]);
        self.missing = ctx.material_parameter_on(me, "never").is_none();
        self.refused_nan = !ctx.set_material_parameter_on(me, "glow", [f32::NAN, 0.0, 0.0, 0.0]);
        self.refused_empty = !ctx.set_material_parameter_on(me, "", [1.0; 4]);
    }

    #[function]
    fn wipe(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.cleared = ctx.clear_material_parameters_on(me);
        self.gone = ctx.material_parameter_on(me, "glow").is_none();
    }
}

impl Behaviour for Painter {}

/// Every ABI 1.51 data channel call from gameplay code (Phases 76d and 76f): two impacts
/// written to a channel, one to a channel no effect declares and one at a place that is not
/// finite, and the channel's counts before and after the frame drains it. `CppSparker` in the
/// C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Sparker {
    #[property]
    has: bool,
    #[property]
    written: bool,
    #[property]
    nowhere: bool,
    #[property]
    refused: bool,
    #[property]
    count_written: i64,
    #[property]
    count_taken: i64,
    #[property]
    count_culled: i64,
    #[property]
    count_over_budget: i64,
    #[property]
    count_particles: i64,
    #[property]
    no_stats: bool,
}

#[ackee::functions]
impl Sparker {
    #[function]
    fn spark(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_fx_channels();
        let up = Vec3::new(0.0, 1.0, 0.0);
        self.written = ctx.write_channel("impacts", Vec3::new(1.0, 0.0, 2.0), up, 1.0)
            && ctx.write_channel("impacts", Vec3::new(500.0, 0.0, 0.0), up, 0.5);
        self.nowhere = ctx.write_channel("nowhere", Vec3::ZERO, up, 1.0);
        self.refused = !ctx.write_channel("impacts", Vec3::new(f32::NAN, 0.0, 0.0), up, 1.0);
        self.read(ctx);
    }

    #[function]
    fn read(&mut self, ctx: &mut Context<'_>) {
        let stats = ctx.channel_stats("impacts").unwrap_or_default();
        self.count_written = stats.written as i64;
        self.count_taken = stats.taken as i64;
        self.count_culled = stats.culled as i64;
        self.count_over_budget = stats.over_budget as i64;
        self.count_particles = stats.particles as i64;
        self.no_stats = ctx.channel_stats("nowhere").is_none();
    }
}

impl Behaviour for Sparker {}

/// Every ABI 1.51 text call from gameplay code (Phases 70c, 70d and 70f): the IME's
/// composition, its candidate window, Home, End and Delete, the clipboard, styled text and the
/// language switched; then the widget kit over the engine's input, three frames of a text field
/// whose last pastes the clipboard, goes Home and shows the composition, and a fourth that
/// selects everything and copies it to the clipboard. `CppScribe` in the C++ probe does exactly the
/// same.
#[derive(Component, Debug, Default)]
pub struct Scribe {
    #[property]
    has: bool,
    #[property]
    composing: AString,
    #[property]
    composing_caret: i64,
    #[property]
    pressed_home: bool,
    #[property]
    pressed_end: bool,
    #[property]
    pressed_delete: bool,
    #[property]
    pasted: AString,
    #[property]
    switched: bool,
    #[property]
    refused: bool,
    #[property]
    locale: AString,
    #[property]
    field: AString,
    #[property]
    field_caret: i64,
    #[property]
    field_ime: i64,
    #[property]
    field_copied: bool,
    /// The kit between the calls, and the field's text.
    ui: ackee::widgets::Widgets,
    text: String,
}

impl Scribe {
    fn frame(&mut self, ctx: &mut Context<'_>) {
        self.ui.begin(ctx, false);
        self.ui.text_field(
            ctx,
            ackee::Rect::new(40.0, 20.0, 400.0, 36.0),
            "Name",
            &mut self.text,
            24,
        );
        self.field = AString::from(self.text.as_str());
        self.field_caret = self.ui.edit.caret as i64;
        self.field_ime = self
            .ui
            .ime_area
            .map_or(-1, |area| (area.x * 100.0).round() as i64);
        self.field_copied = self.ui.copied;
    }
}

#[ackee::functions]
impl Scribe {
    #[function]
    fn write(&mut self, ctx: &mut Context<'_>) {
        use ackee::{Align, Color, Font, Key, Rect, TextStyle, Vec2};
        self.has = ctx.has_text_extras();
        let composition = ctx.input_composition().unwrap_or_default();
        self.composing = AString::from(composition.text.as_str());
        self.composing_caret = composition.caret as i64;
        self.pressed_home = ctx.key_pressed(Key::Home);
        self.pressed_end = ctx.key_pressed(Key::End);
        self.pressed_delete = ctx.key_pressed(Key::Delete);
        ctx.set_ime_area(Some(Rect::new(10.0, 20.0, 2.0, 17.0)));
        ctx.set_clipboard("\u{30B3}\u{30D4}\u{30FC} copied");
        self.pasted = AString::from(ctx.clipboard().as_str());
        let style = TextStyle {
            distance_field: true,
            ellipsis: true,
            max_lines: 2,
            letter_spacing: 1.5,
            line_height: 1.25,
            outline_width: 2.0,
            outline_color: Color::rgb(0.0, 0.0, 0.0),
            shadow_offset: Vec2::new(2.0, 3.0),
            shadow_softness: 1.5,
            shadow_color: Color::rgba(0.0, 0.0, 0.0, 0.5),
            ..Default::default()
        };
        ctx.ui_text_styled(
            Font::DEFAULT,
            Vec2::new(40.0, 60.0),
            24.0,
            300.0,
            "Styled \u{65E5}\u{672C}",
            Color::rgba(1.0, 0.5, 0.25, 1.0),
            Align::Center,
            &style,
        );
        self.switched = ctx.set_locale("de");
        self.refused = !ctx.set_locale("");
        self.locale = AString::from(ctx.locale().as_str());
    }

    #[function]
    fn edit(&mut self, ctx: &mut Context<'_>) {
        // The field has the keyboard from the third frame: the kit knows a text field has the
        // focus from the frame after the one that drew it.
        self.text = "xyz".into();
        for _ in 0..3 {
            self.frame(ctx);
        }
    }

    #[function]
    fn copy(&mut self, ctx: &mut Context<'_>) {
        self.frame(ctx);
    }
}

impl Behaviour for Scribe {}

/// Every ABI 1.51 online call from gameplay code (Phases 69b and 69c): a board that has no
/// rows, the top of a board asked for and read (one name past the SDKs' first buffer), an empty
/// top range refused, the friends' rows, a lobby search with a text and a number filter and
/// places free (each lobby's name read back, a key it has not got left out), a search with
/// more filters than a query holds, and why the server refused this client. `CppRanker` in the
/// C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Ranker {
    #[property]
    has: bool,
    #[property]
    none_before: bool,
    #[property]
    requested: bool,
    #[property]
    top: AString,
    #[property]
    refused: bool,
    #[property]
    friends: AString,
    #[property]
    found: i64,
    #[property]
    lobbies: AString,
    #[property]
    too_many: bool,
    #[property]
    refusal: AString,
}

fn rows_text(rows: &[ackee::LeaderboardEntry]) -> String {
    rows.iter()
        .map(|row| format!("{}:{}:{};", row.rank, row.name, row.score))
        .collect()
}

#[ackee::functions]
impl Ranker {
    #[function]
    fn rank(&mut self, ctx: &mut Context<'_>) {
        use ackee::{LobbyComparison, LobbyDistance, LobbyQuery, ScoreRange};
        self.has = ctx.has_online_extras();
        self.none_before = ctx.scores("ghost").is_none();
        self.requested = ctx.request_scores("arena", ScoreRange::Top { first: 2, last: 4 });
        self.top = AString::from(rows_text(&ctx.scores("arena").unwrap_or_default()).as_str());
        self.refused = !ctx.request_scores("arena", ScoreRange::Top { first: 3, last: 1 });
        ctx.request_scores("arena", ScoreRange::Friends);
        self.friends = AString::from(rows_text(&ctx.scores("arena").unwrap_or_default()).as_str());
        let query = LobbyQuery {
            open_slots: 1,
            distance: Some(LobbyDistance::Worldwide),
            max_results: 10,
            ..Default::default()
        }
        .text("mode", LobbyComparison::Equal, "coop")
        .number("level", LobbyComparison::GreaterOrEqual, 5);
        let found = ctx
            .search_lobbies(&query, &["name", "missing"])
            .unwrap_or_default();
        self.found = found.len() as i64;
        let lobbies: String = found
            .iter()
            .map(|lobby| {
                format!(
                    "{}:{}/{}:{}:{};",
                    lobby.id,
                    lobby.members,
                    lobby.max_members,
                    lobby.get("name").unwrap_or("-"),
                    lobby.data.len()
                )
            })
            .collect();
        self.lobbies = AString::from(lobbies.as_str());
        let mut crowded = LobbyQuery::default();
        for i in 0..9 {
            crowded = crowded.number(&format!("k{i}"), LobbyComparison::Equal, i);
        }
        self.too_many = ctx.search_lobbies(&crowded, &[]).is_none();
        self.refusal = AString::from(ctx.net_refusal().unwrap_or_default().as_str());
    }
}

impl Behaviour for Ranker {}

/// Every ABI 1.51 console call from gameplay code (Phases 85b and 85c): four variables
/// registered (a float, a cheat flag, a choice, an int) and one with a default out of its range
/// refused, the same definition again and another refused, values read and set (out of range
/// refused, the generation moving), a cheat command registered (a built-in's and a variable's
/// names refused), nothing waiting; then, after the console ran lines, the lines taken (one past
/// the SDKs' first buffer), the values the console set, and lines printed. `CppOperator` in
/// the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Operator {
    #[property]
    has: bool,
    #[property]
    registered: i32,
    #[property]
    bad_default: bool,
    #[property]
    same_again: bool,
    #[property]
    other_def: bool,
    #[property]
    gravity: f64,
    #[property]
    god: bool,
    #[property]
    mode: AString,
    #[property]
    lives_text: AString,
    #[property]
    unknown: bool,
    #[property]
    set_ok: bool,
    #[property]
    set_refused: bool,
    #[property]
    lives_after: f64,
    #[property]
    generation_moved: bool,
    #[property]
    command_ok: bool,
    #[property]
    built_in_refused: bool,
    #[property]
    variable_refused: bool,
    #[property]
    none_waiting: bool,
    #[property]
    first: AString,
    #[property]
    second_length: i32,
    #[property]
    third_none: bool,
    #[property]
    mode_now: AString,
    #[property]
    god_now: bool,
}

#[ackee::functions]
impl Operator {
    #[function]
    fn configure(&mut self, ctx: &mut Context<'_>) {
        use ackee::{CvarDef, CvarKind};
        self.has = ctx.has_instruments();
        let gravity = CvarDef {
            name: "probe.gravity",
            kind: CvarKind::Float {
                min: 0.0,
                max: 100.0,
            },
            default: "9.5",
            help: "how fast things fall",
            shipping: true,
            cheat: false,
        };
        let defs = [
            gravity,
            CvarDef {
                name: "probe.god",
                kind: CvarKind::Bool,
                default: "false",
                help: "nothing hurts",
                shipping: false,
                cheat: true,
            },
            CvarDef {
                name: "probe.mode",
                kind: CvarKind::Choice(&["easy", "normal", "hard"]),
                default: "normal",
                help: "how hard",
                shipping: true,
                cheat: false,
            },
            CvarDef {
                name: "probe.lives",
                kind: CvarKind::Int { min: 1, max: 9 },
                default: "3",
                help: "lives at the start",
                shipping: false,
                cheat: false,
            },
        ];
        self.registered = defs.iter().filter(|def| ctx.register_cvar(def)).count() as i32;
        self.bad_default = !ctx.register_cvar(&CvarDef {
            name: "probe.bad",
            kind: CvarKind::Int { min: 1, max: 9 },
            default: "12",
            help: "",
            shipping: false,
            cheat: false,
        });
        self.same_again = ctx.register_cvar(&gravity);
        self.other_def = !ctx.register_cvar(&CvarDef {
            default: "1",
            ..gravity
        });
        self.gravity = ctx.cvar_number("probe.gravity").unwrap_or(-1.0);
        self.god = ctx.cvar_bool("probe.god");
        self.mode = AString::from(ctx.cvar_text("probe.mode").as_str());
        self.lives_text = AString::from(ctx.cvar_text("probe.lives").as_str());
        self.unknown =
            ctx.cvar_number("probe.none").is_none() && ctx.cvar_text("probe.none").is_empty();
        let before = ctx.cvar_generation();
        self.set_ok = ctx.set_cvar("probe.lives", "5");
        self.set_refused = !ctx.set_cvar("probe.lives", "12");
        self.lives_after = ctx.cvar_number("probe.lives").unwrap_or(-1.0);
        self.generation_moved = ctx.cvar_generation() > before;
        self.command_ok = ctx.register_console_command(
            "probe.give",
            "<item> [count]",
            "gives the player something",
            true,
        );
        self.built_in_refused = !ctx.register_console_command("help", "", "", false);
        self.variable_refused = !ctx.register_console_command("probe.gravity", "", "", false);
        self.none_waiting = ctx.take_console_command("probe.give").is_none();
        ctx.console_print("probe ready");
    }

    #[function]
    fn listen(&mut self, ctx: &mut Context<'_>) {
        let first = ctx.take_console_command("probe.give").unwrap_or_default();
        self.first = AString::from(first.as_str());
        self.second_length = ctx
            .take_console_command("probe.give")
            .map_or(-1, |args| args.len() as i32);
        self.third_none = ctx.take_console_command("probe.give").is_none();
        self.mode_now = AString::from(ctx.cvar_text("probe.mode").as_str());
        self.god_now = ctx.cvar_bool("probe.god");
        ctx.console_print(&format!("gave {first}"));
    }
}

impl Behaviour for Operator {}

/// Every ABI 1.51 server call from gameplay code (Phases 88c, 88d and 88e), on a server's
/// replicated crate: three fields that replicate under conditions (owner only, skip owner,
/// initial only); `serve` groups the crate and the client, puts the crate to sleep, flushes and
/// wakes it, makes the client a spectator and starts recording; `save` writes the recording
/// (a path out of the save directory refused); in a third world `watch` plays it (from the end
/// of the frame), `scrub` reads where it is, seeks to tick 100, pauses it and reads the
/// anti-cheat's word, `finish` stops it (at the end of the frame) and `after` sees it gone.
/// Refusals are kept as the calls answered, so the graph probe keeps the same.
/// `CppBroadcaster` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Broadcaster {
    #[property(replicated, owner_only)]
    secret: i32,
    #[property(replicated, skip_owner)]
    score: i32,
    #[property(replicated, initial_only)]
    motd: i32,
    #[property]
    grouped: bool,
    #[property]
    groups: u64,
    #[property]
    client_grouped: bool,
    #[property]
    stranger: bool,
    #[property]
    slept: bool,
    #[property]
    flushed: bool,
    #[property]
    woke: bool,
    #[property]
    flush_awake: bool,
    #[property]
    spectating: bool,
    #[property]
    recording: bool,
    #[property]
    record_again: bool,
    #[property]
    server_violation: AString,
    #[property]
    saved: bool,
    #[property]
    save_escape: bool,
    #[property]
    save_again: bool,
    #[property]
    play_missing: bool,
    #[property]
    playing: bool,
    #[property]
    play_twice: bool,
    #[property]
    playing_at_once: bool,
    #[property]
    first: u64,
    #[property]
    last: u64,
    #[property]
    keyframes: u32,
    #[property]
    start_tick: u64,
    #[property]
    seek_ok: bool,
    #[property]
    seek_tick: u64,
    #[property]
    violation: AString,
    #[property]
    playing_after: bool,
    #[property]
    seek_after: bool,
}

#[ackee::functions]
impl Broadcaster {
    #[function]
    fn serve(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.secret = 7;
        self.score = 11;
        self.motd = 3;
        self.grouped = ctx.net_set_groups(me, 0b101);
        self.groups = ctx.net_groups(me);
        self.client_grouped = ctx.net_set_client_groups(1, 0b100);
        self.stranger = ctx.net_set_client_groups(99, 1);
        self.slept = ctx.net_set_dormant(me, true);
        self.flushed = ctx.net_flush_dormancy(me);
        self.woke = ctx.net_set_dormant(me, false);
        self.flush_awake = ctx.net_flush_dormancy(me);
        self.spectating = ctx.net_set_spectator(1, true);
        self.recording = ctx.net_record_start(30, 0);
        self.record_again = ctx.net_record_start(30, 0);
        self.server_violation =
            AString::from(ctx.net_anti_cheat_violation().unwrap_or_default().as_str());
    }

    #[function]
    fn save(&mut self, ctx: &mut Context<'_>) {
        self.save_escape = ctx.net_record_save("../escape.acknrep");
        self.saved = ctx.net_record_save("replays/probe.acknrep");
        self.save_again = ctx.net_record_save("replays/again.acknrep");
    }

    #[function]
    fn watch(&mut self, ctx: &mut Context<'_>) {
        self.play_missing = ctx.net_replay_start("replays/none.acknrep");
        self.playing = ctx.net_replay_start("replays/probe.acknrep");
        self.play_twice = ctx.net_replay_start("replays/probe.acknrep");
        self.playing_at_once = ctx.net_replay_state().is_some();
    }

    #[function]
    fn scrub(&mut self, ctx: &mut Context<'_>) {
        let state = ctx.net_replay_state().unwrap_or_default();
        self.first = state.first;
        self.last = state.last;
        self.keyframes = state.keyframes;
        self.start_tick = state.tick;
        self.seek_ok = ctx.net_replay_seek(100);
        ctx.net_replay_set_speed(0.0);
        self.seek_tick = ctx.net_replay_state().map_or(0, |state| state.tick);
        self.violation = AString::from(ctx.net_anti_cheat_violation().unwrap_or_default().as_str());
    }

    #[function]
    fn finish(&mut self, ctx: &mut Context<'_>) {
        ctx.net_replay_stop();
    }

    #[function]
    fn after(&mut self, ctx: &mut Context<'_>) {
        self.playing_after = ctx.net_replay_state().is_some();
        self.seek_after = ctx.net_replay_seek(5);
    }
}

impl Behaviour for Broadcaster {}

/// Every ABI 1.51 game rules call (Phases 87a-87f): a state graph started, told and read; abilities
/// granted, activated (one as a client's prediction), told, finished, cancelled, revoked and
/// their cues read; the camera directed, shaken, kicked and a rig turned; a match joined, scored,
/// a player killed and a pawn possessed; values kept across scene changes; a typed record saved
/// and read back; and the team and touch senses. `common::check_game_rules` runs `begin`, then
/// the frame's systems, `middle`, the machine's next step and `finish`. `CppReferee` in the C++
/// probe does exactly the same.
#[derive(Debug, Default, Component)]
pub struct Referee {
    #[property]
    stranger: Entity,
    #[property]
    camera: Entity,
    #[property]
    rig: Entity,
    #[property]
    told: Entity,
    #[property]
    toucher: Entity,
    #[property]
    has: bool,
    #[property]
    started: bool,
    #[property]
    state_before: AString,
    #[property]
    stranger_sent: bool,
    #[property]
    granted: bool,
    #[property]
    granted_again: bool,
    #[property]
    granted_missing: bool,
    #[property]
    granted_dash: bool,
    #[property]
    strike_id: u64,
    #[property]
    activate_again: i32,
    #[property]
    active_strike: bool,
    #[property]
    early_finish: u32,
    #[property]
    evented: bool,
    #[property]
    finished: u32,
    #[property]
    active_after: bool,
    #[property]
    cooling: i32,
    #[property]
    dash_id: u64,
    #[property]
    cancelled_missing: bool,
    #[property]
    revoked: bool,
    #[property]
    revoked_again: bool,
    #[property]
    event_stranger: bool,
    #[property]
    viewed: bool,
    #[property]
    viewed_stranger: bool,
    #[property]
    shaken: bool,
    #[property]
    modifier: u64,
    #[property]
    removed: bool,
    #[property]
    removed_missing: bool,
    #[property]
    turned: bool,
    #[property]
    turned_stranger: bool,
    #[property]
    phase_before: u32,
    #[property]
    ada: u32,
    #[property]
    bo: u32,
    #[property]
    bo_name: AString,
    #[property]
    bo_team: AString,
    #[property]
    scored_waiting: bool,
    #[property]
    possessed: bool,
    #[property]
    pawn_is_me: bool,
    #[property]
    no_pawn: bool,
    #[property]
    killed: bool,
    #[property]
    killed_again: bool,
    #[property]
    bo_deaths: u32,
    #[property]
    bo_alive: bool,
    #[property]
    ada_kills: u32,
    #[property]
    no_player: bool,
    #[property]
    kept_coins: i64,
    #[property]
    kept_hard: bool,
    #[property]
    kept_speed: f64,
    #[property]
    kept_hero: AString,
    #[property]
    forgot: bool,
    #[property]
    forgot_again: bool,
    #[property]
    coins_gone: bool,
    #[property]
    saved: bool,
    #[property]
    saved_wrong: bool,
    #[property]
    written_at: u32,
    #[property]
    record_coins: i64,
    #[property]
    record_visited: AString,
    #[property]
    record_speed: f64,
    #[property]
    record_hard: bool,
    #[property]
    record_hero: AString,
    #[property]
    record_fields: i32,
    #[property]
    no_slot: bool,
    #[property]
    sense_team: u32,
    #[property]
    sense_touch: u32,
    #[property]
    state_first: AString,
    #[property]
    sent: bool,
    #[property]
    cues: AString,
    #[property]
    cue_count: i32,
    #[property]
    scored: bool,
    #[property]
    phase_playing: u32,
    #[property]
    ada_score: i32,
    #[property]
    state_after: AString,
    #[property]
    stranger_state: bool,
}

const REFEREE_STRIKE: &str = "abilities/strike.ability.ron";
const REFEREE_DASH: &str = "abilities/dash.ability.ron";
const REFEREE_SCHEMA: &str = "progress.schema.ron";

/// Why an activation was refused, as the ABI numbers it (0 when it activated).
fn blocked_code(result: Result<u64, ackee::AbilityBlocked>) -> i32 {
    match result {
        Ok(_) => 0,
        Err(ackee::AbilityBlocked::Refused) => -1,
        Err(ackee::AbilityBlocked::NotGranted) => 1,
        Err(ackee::AbilityBlocked::Active) => 2,
        Err(ackee::AbilityBlocked::MissingTags) => 3,
        Err(ackee::AbilityBlocked::BlockedByTags) => 4,
        Err(ackee::AbilityBlocked::OnCooldown) => 5,
        Err(ackee::AbilityBlocked::CannotAfford) => 6,
        Err(ackee::AbilityBlocked::MissingEffect) => 7,
    }
}

/// The match's phase as the ABI numbers it (0 for none).
fn phase_code(phase: Option<ackee::MatchPhase>) -> u32 {
    match phase {
        None => 0,
        Some(ackee::MatchPhase::Waiting) => 1,
        Some(ackee::MatchPhase::Warmup) => 2,
        Some(ackee::MatchPhase::Playing) => 3,
        Some(ackee::MatchPhase::Ended) => 4,
    }
}

/// A sense as the ABI numbers it (0 for none).
fn sense_code(sense: Option<ackee::Sense>) -> u32 {
    match sense {
        None => 0,
        Some(ackee::Sense::Hearing) => 1,
        Some(ackee::Sense::Sight) => 2,
        Some(ackee::Sense::Damage) => 3,
        Some(ackee::Sense::Team) => 4,
        Some(ackee::Sense::Touch) => 5,
    }
}

fn referee_hero() -> String {
    format!("Ada {}", "h".repeat(300))
}

#[ackee::functions]
impl Referee {
    #[function]
    fn begin(&mut self, ctx: &mut Context<'_>) {
        use ackee::{CameraBlend, CameraModifier, CameraShake, PersistValue, RecordValue};
        let me = ctx.entity();
        self.has = ctx.has_game_rules();
        // State graphs.
        self.started = ctx.start_state_machine(me, "ai/guard.states.ron");
        self.state_before = AString::from(ctx.current_state(me).unwrap_or_default().as_str());
        self.stranger_sent = ctx.send_state_event(self.stranger, "alert");
        // Abilities.
        self.granted = ctx.grant_ability(me, REFEREE_STRIKE);
        self.granted_again = ctx.grant_ability(me, REFEREE_STRIKE);
        self.granted_missing = ctx.grant_ability(me, "abilities/none.ability.ron");
        self.granted_dash = ctx.grant_ability(me, REFEREE_DASH);
        self.strike_id = ctx.activate_ability(me, REFEREE_STRIKE, false).unwrap_or(0);
        self.activate_again = blocked_code(ctx.activate_ability(me, REFEREE_STRIKE, false));
        self.active_strike = ctx.ability_active(me, REFEREE_STRIKE);
        self.early_finish = ctx.finish_ability_task(me, "Aim", true);
        self.evented = ctx.send_ability_event(me, "Hit");
        self.finished = ctx.finish_ability_task(me, "Aim", true);
        self.active_after = ctx.ability_active(me, REFEREE_STRIKE);
        self.cooling = blocked_code(ctx.activate_ability(me, REFEREE_STRIKE, false));
        self.dash_id = ctx.activate_ability(me, REFEREE_DASH, true).unwrap_or(0);
        self.cancelled_missing = ctx.cancel_ability(me, REFEREE_STRIKE);
        self.revoked = ctx.revoke_ability(me, REFEREE_DASH);
        self.revoked_again = ctx.revoke_ability(me, REFEREE_DASH);
        self.event_stranger = ctx.send_ability_event(self.stranger, "Hit");
        // Cameras.
        self.viewed = ctx.set_view_target(self.camera, self.rig, 0.5, CameraBlend::EaseOut);
        self.viewed_stranger =
            ctx.set_view_target(self.camera, self.stranger, 0.0, CameraBlend::Linear);
        let shake = CameraShake {
            duration: 0.5,
            position: Vec3::new(0.0, 0.2, 0.0),
            rotation: Vec3::new(2.0, 1.0, 0.0),
            blend_out: 0.25,
            seed: 77,
            ..CameraShake::default()
        };
        self.shaken = ctx.shake_camera(&shake, 1.5);
        let kick = CameraModifier {
            fov: 10.0,
            offset: Vec3::new(0.0, 0.0, -0.5),
            duration: 1.0,
            blend_in: 0.1,
            blend_out: 0.2,
        };
        self.modifier = ctx.add_camera_modifier(&kick).unwrap_or(0);
        self.removed = ctx.remove_camera_modifier(self.modifier);
        self.removed_missing = ctx.remove_camera_modifier(99);
        self.turned = ctx.turn_camera_rig(self.rig, 30.0, -10.0);
        self.turned_stranger = ctx.turn_camera_rig(self.stranger, 30.0, -10.0);
        // The match.
        self.phase_before = phase_code(ctx.match_phase());
        self.ada = ctx.join_match("Ada").unwrap_or(u32::MAX);
        self.bo = ctx.join_match("Bo").unwrap_or(u32::MAX);
        let bo = ctx.match_player(self.bo).unwrap_or_default();
        self.bo_name = AString::from(bo.name.as_str());
        self.bo_team = AString::from(bo.team.unwrap_or_default().as_str());
        self.scored_waiting = ctx.add_score(self.ada, 5);
        self.possessed = ctx.possess(self.ada, me);
        self.pawn_is_me = ctx.pawn_of(self.ada) == Some(me);
        self.no_pawn = ctx.pawn_of(7).is_none();
        self.killed = ctx.player_killed(self.bo, Some(self.ada));
        self.killed_again = ctx.player_killed(self.bo, Some(self.ada));
        let bo = ctx.match_player(self.bo).unwrap_or_default();
        self.bo_deaths = bo.deaths;
        self.bo_alive = bo.alive;
        self.ada_kills = ctx.match_player(self.ada).map_or(0, |p| p.kills);
        self.no_player = ctx.match_player(9).is_none();
        // Values kept across scene changes.
        let hero = format!("a name kept across levels: {}", "n".repeat(60));
        ctx.persist("run.coins", &PersistValue::Int(42));
        ctx.persist("run.hard", &PersistValue::Bool(true));
        ctx.persist("run.speed", &PersistValue::Float(2.5));
        ctx.persist("run.hero", &PersistValue::Text(hero));
        if let Some(PersistValue::Int(v)) = ctx.persisted("run.coins") {
            self.kept_coins = v;
        }
        self.kept_hard = ctx.persisted("run.hard") == Some(PersistValue::Bool(true));
        if let Some(PersistValue::Float(v)) = ctx.persisted("run.speed") {
            self.kept_speed = v;
        }
        if let Some(PersistValue::Text(v)) = ctx.persisted("run.hero") {
            self.kept_hero = AString::from(v.as_str());
        }
        self.forgot = ctx.forget_persisted("run.coins");
        self.forgot_again = ctx.forget_persisted("run.coins");
        self.coins_gone = ctx.persisted("run.coins").is_none();
        // A typed record.
        let visited = RecordValue::TextList(vec!["docks".into(), "mill".into()]);
        let fields = [
            ("hero", RecordValue::Text(referee_hero())),
            ("hard", RecordValue::Bool(true)),
            ("coins", RecordValue::Int(42)),
            ("speed", RecordValue::Float(2.25)),
            ("visited", visited.clone()),
        ];
        self.saved = ctx.save_record(REFEREE_SCHEMA, "slot1", &fields);
        let wrong = [
            ("hero", RecordValue::Text("Bo".into())),
            ("hard", RecordValue::Bool(true)),
            ("coins", RecordValue::Float(1.0)),
            ("speed", RecordValue::Float(2.25)),
            ("visited", visited),
        ];
        self.saved_wrong = ctx.save_record(REFEREE_SCHEMA, "slot2", &wrong);
        if let Some(record) = ctx.load_record(REFEREE_SCHEMA, "slot1") {
            self.written_at = record.written_at;
            self.record_fields = record.fields.len() as i32;
            for (name, value) in &record.fields {
                match (name.as_str(), value) {
                    ("coins", RecordValue::Int(v)) => self.record_coins = *v,
                    ("visited", RecordValue::TextList(items)) => {
                        self.record_visited = AString::from(items.join("|").as_str());
                    }
                    ("speed", RecordValue::Float(v)) => self.record_speed = *v,
                    ("hard", RecordValue::Bool(v)) => self.record_hard = *v,
                    ("hero", RecordValue::Text(v)) => self.record_hero = AString::from(v.as_str()),
                    _ => {}
                }
            }
        }
        self.no_slot = ctx.load_record(REFEREE_SCHEMA, "missing").is_none();
        // The senses.
        self.sense_team = sense_code(ctx.perception_sense(me, self.told));
        self.sense_touch = sense_code(ctx.perception_sense(me, self.toucher));
    }

    #[function]
    fn middle(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.state_first = AString::from(ctx.current_state(me).unwrap_or_default().as_str());
        self.sent = ctx.send_state_event(me, "alert");
        let mut cues = String::new();
        while let Some(cue) = ctx.next_ability_cue(me) {
            cues.push_str(&format!(
                "{}#{}#{}#{};",
                cue.ability, cue.serial, cue.cue, cue.predicted
            ));
            self.cue_count += 1;
        }
        self.cues = AString::from(cues.as_str());
        self.scored = ctx.add_score(self.ada, 5);
        self.phase_playing = phase_code(ctx.match_phase());
        self.ada_score = ctx.match_player(self.ada).map_or(0, |p| p.score);
    }

    #[function]
    fn finish(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.state_after = AString::from(ctx.current_state(me).unwrap_or_default().as_str());
        self.stranger_state = ctx.current_state(self.stranger).is_none();
    }
}

impl Behaviour for Referee {}

/// Every ABI 1.51 mix desk call from gameplay code (Phase 83): a value bus set and an envelope
/// gated (each refused for the other kind), a bus read, a sound on the bar, a hum fading by the
/// project's curve and given a box, a click falling logarithmically, headphones on, and
/// middleware told of an event on this entity and one on none, a parameter and a stop.
/// `CppMixDesk` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct MixDesk {
    #[property]
    has: bool,
    #[property]
    set: bool,
    #[property]
    set_wrong: bool,
    #[property]
    gated: bool,
    #[property]
    gate_wrong: bool,
    #[property]
    duck: f32,
    #[property]
    no_control: bool,
    #[property]
    beat: u32,
    #[property]
    beat_refused: u32,
    #[property]
    curve: u32,
    #[property]
    no_curve: bool,
    #[property]
    hum: u32,
    #[property]
    click: u32,
    #[property]
    shaped: bool,
    #[property]
    shape_refused: bool,
    #[property]
    binaural: bool,
    #[property]
    posted: u32,
    #[property]
    global: u32,
    #[property]
    no_post: bool,
}

#[ackee::functions]
impl MixDesk {
    #[function]
    fn mix(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_mix_desk();
        self.set = ctx.set_control("duck", 0.5);
        self.set_wrong = ctx.set_control("swell", 0.5);
        self.gated = ctx.gate_control("swell", true);
        self.gate_wrong = ctx.gate_control("duck", true);
        self.duck = ctx.control("duck").unwrap_or(-1.0);
        self.no_control = ctx.control("nothing").is_none();
        self.beat = ctx
            .play_on_beat(Bus::Ambience, "sounds/hit.wav", 0.8, ackee::Quantize::Bar)
            .0;
        self.beat_refused = ctx
            .play_on_beat(Bus::Sfx, "sounds/hit.wav", f32::NAN, ackee::Quantize::Beat)
            .0;
        let curve = ctx.find_audio_curve("probe_muffled");
        self.curve = curve.map_or(0, Rolloff::raw);
        self.no_curve = ctx.find_audio_curve("no_such_curve").is_none();
        let hum = ctx.play_sound_at(
            "sounds/hum.ogg",
            Vec3::new(0.0, 0.0, -4.0),
            0.5,
            Spatial {
                rolloff: curve.unwrap_or_default(),
                ..Spatial::default()
            }
            .looping(),
        );
        self.hum = hum.0;
        self.click = ctx
            .play_sound_at(
                "sounds/click.wav",
                Vec3::ZERO,
                1.0,
                Spatial {
                    rolloff: Rolloff::Logarithmic,
                    ..Spatial::range(2.0, 20.0)
                },
            )
            .0;
        self.shaped = ctx.set_sound_shape(
            hum,
            ackee::SoundShape::Box {
                half_extents: Vec3::new(1.0, 2.0, 3.0),
                rotation: Quat::IDENTITY,
            },
        );
        self.shape_refused =
            !ctx.set_sound_shape(Sound(0), ackee::SoundShape::Sphere { radius: 1.0 });
        ctx.set_headphones(true);
        self.binaural = ctx.headphones();
        let me = ctx.entity();
        self.posted = ctx
            .post_middleware_event("event:/Hum", Some(me))
            .unwrap_or(0);
        self.global = ctx.post_middleware_event("event:/Music", None).unwrap_or(0);
        self.no_post = ctx.post_middleware_event("", None).is_none();
        ctx.set_middleware_parameter("Speed", 0.25, Some(me));
        ctx.stop_middleware_event(self.posted, 0.5);
    }
}

impl Behaviour for MixDesk {}

/// Every ABI 1.51 spline call from gameplay code (Phase 78b): a road's length, the frame 5 m
/// along it and where a distance before its start lands, the distance of a point beside it,
/// and the same asked of an entity without a spline. `CppRambler` in the C++ probe does exactly
/// the same.
#[derive(Component, Debug, Default)]
pub struct Rambler {
    #[property]
    road: Entity,
    #[property]
    rock: Entity,
    #[property]
    has: bool,
    #[property]
    length: f32,
    #[property]
    no_length: bool,
    #[property]
    at: Vec3,
    #[property]
    forward: Vec3,
    #[property]
    right: Vec3,
    #[property]
    up: Vec3,
    #[property]
    start: Vec3,
    #[property]
    no_frame: bool,
    #[property]
    nan_refused: bool,
    #[property]
    nearest: f32,
    #[property]
    no_nearest: bool,
}

#[ackee::functions]
impl Rambler {
    #[function]
    fn ramble(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_splines();
        self.length = ctx.spline_length(self.road).unwrap_or(-2.0);
        self.no_length = ctx.spline_length(self.rock).is_none();
        if let Some(frame) = ctx.spline_at(self.road, 5.0) {
            self.at = frame.position;
            self.forward = frame.forward;
            self.right = frame.right;
            self.up = frame.up;
        }
        self.start = ctx
            .spline_at(self.road, -3.0)
            .map_or(Vec3::ZERO, |f| f.position);
        self.no_frame = ctx.spline_at(self.rock, 1.0).is_none();
        self.nan_refused = ctx.spline_at(self.road, f32::NAN).is_none();
        self.nearest = ctx
            .spline_nearest(self.road, Vec3::new(12.0, 0.0, -5.0))
            .unwrap_or(-2.0);
        self.no_nearest = ctx.spline_nearest(self.rock, Vec3::ZERO).is_none();
    }
}

impl Behaviour for Rambler {}

/// Every ABI 1.51 animators' call from gameplay code (Phase 80): the swing's curve and open
/// windows, a layer linked and unlinked, a warp set and cleared, the clips the hero can play,
/// and the motion-matching choice of another character (asked once to start the record, then
/// again a tick later). `CppChoreographer` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Choreographer {
    #[property]
    hero: Entity,
    #[property]
    matcher: Entity,
    #[property]
    rock: Entity,
    #[property]
    has: bool,
    #[property]
    glow: f32,
    #[property]
    no_curve: bool,
    #[property]
    rock_no_curve: bool,
    #[property]
    trail_open: bool,
    #[property]
    hit_open: bool,
    #[property]
    linked: bool,
    #[property]
    link_refused: bool,
    #[property]
    unlinked: bool,
    #[property]
    unlink_refused: bool,
    #[property]
    warped: bool,
    #[property]
    warp_refused: bool,
    #[property]
    cleared: bool,
    #[property]
    clear_refused: bool,
    #[property]
    has_swing: bool,
    #[property]
    no_fly: bool,
    #[property]
    rock_no_clip: bool,
    #[property]
    first_match: bool,
    #[property]
    matched: bool,
    #[property]
    match_clip: AString,
    #[property]
    match_time: f32,
    #[property]
    match_cost: f32,
    #[property]
    match_searched: bool,
    #[property]
    match_switched: bool,
    #[property]
    hero_no_match: bool,
}

#[ackee::functions]
impl Choreographer {
    #[function]
    fn observe(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_animators();
        self.glow = ctx.animation_curve(self.hero, "Glow").unwrap_or(-1.0);
        self.no_curve = ctx.animation_curve(self.hero, "Nothing").is_none();
        self.rock_no_curve = ctx.animation_curve(self.rock, "Glow").is_none();
        self.trail_open = ctx.animation_notify_active(self.hero, "Trail");
        self.hit_open = ctx.animation_notify_active(self.hero, "Hit");
        self.linked = ctx.link_animation_layer(self.hero, "Guarded");
        self.link_refused = !ctx.link_animation_layer(self.hero, "NoSuchLayer");
        self.unlinked = ctx.unlink_animation_layer(self.hero, "Guarded");
        self.unlink_refused = !ctx.unlink_animation_layer(self.hero, "Guarded");
        self.warped = ctx.set_warp_target(self.hero, "Vault", Vec3::new(1.0, 0.0, -3.0), 0.75);
        self.warp_refused =
            !ctx.set_warp_target(self.hero, "Vault", Vec3::new(f32::NAN, 0.0, 0.0), 1.0)
                && !ctx.set_warp_target(self.hero, "Ledge", Vec3::ZERO, 0.0)
                && !ctx.set_warp_target(self.rock, "Vault", Vec3::ZERO, 1.0);
        self.cleared = ctx.clear_warp(self.hero, "Vault");
        self.clear_refused = !ctx.clear_warp(self.hero, "Vault");
        self.has_swing = ctx.has_clip(self.hero, "Swing");
        self.no_fly = !ctx.has_clip(self.hero, "Fly");
        self.rock_no_clip = !ctx.has_clip(self.rock, "Swing");
        self.first_match = ctx.motion_match_state(self.matcher).is_some();
    }

    #[function]
    fn read_match(&mut self, ctx: &mut Context<'_>) {
        if let Some(choice) = ctx.motion_match_state(self.matcher) {
            self.matched = true;
            self.match_clip = AString::from(choice.clip);
            self.match_time = choice.time;
            self.match_cost = choice.cost;
            self.match_searched = choice.searched;
            self.match_switched = choice.switched;
        }
        self.hero_no_match = ctx.motion_match_state(self.hero).is_none();
    }
}

impl Behaviour for Choreographer {}

/// Every ABI 1.51 procedural call from gameplay code (Phases 79c, 79d): two cells asked of a
/// runtime volume, then (after the engine made them) the cells and their hashes, the instances
/// near a point, the nearest one's key, that instance removed for good, and the volume handed
/// back to the streaming sources; each asked of an entity that is not a volume too.
/// `CppGroundskeeper` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Groundskeeper {
    #[property]
    meadow: Entity,
    #[property]
    walker: Entity,
    #[property]
    has: bool,
    #[property]
    asked: bool,
    #[property]
    ask_refused: bool,
    #[property]
    cells: u32,
    #[property]
    first_x: i32,
    #[property]
    last_x: i32,
    #[property]
    first_hash: u64,
    #[property]
    last_hash: u64,
    #[property]
    no_cells: bool,
    #[property]
    near: u32,
    #[property]
    nearest: Entity,
    #[property]
    farthest: Entity,
    #[property]
    key: u64,
    #[property]
    no_key: bool,
    #[property]
    removed: bool,
    #[property]
    remove_refused: bool,
    #[property]
    followed: bool,
    #[property]
    follow_refused: bool,
}

#[ackee::functions]
impl Groundskeeper {
    #[function]
    fn ask(&mut self, ctx: &mut Context<'_>) {
        self.has = ctx.has_procedural();
        self.asked = ctx.request_procedural_cells(self.meadow, &[(0, 0), (1, 0)]);
        self.ask_refused = !ctx.request_procedural_cells(self.walker, &[(0, 0)]);
    }

    #[function]
    fn look(&mut self, ctx: &mut Context<'_>) {
        let cells = ctx.procedural_cells(self.meadow);
        self.cells = cells.len() as u32;
        if let (Some(first), Some(last)) = (cells.first(), cells.last()) {
            self.first_x = first.cell.0;
            self.last_x = last.cell.0;
            self.first_hash = first.hash;
            self.last_hash = last.hash;
        }
        self.no_cells = ctx.procedural_cells(self.walker).is_empty();
        let near = ctx.procedural_near(self.meadow, Vec3::new(8.0, 0.0, 8.0), 6.0);
        self.near = near.len() as u32;
        self.nearest = near.first().copied().unwrap_or_default();
        self.farthest = near.last().copied().unwrap_or_default();
        self.key = ctx.procedural_key(self.nearest).unwrap_or(0);
        self.no_key = ctx.procedural_key(self.walker).is_none();
        self.removed = ctx.procedural_remove(self.meadow, self.key);
        self.remove_refused = !ctx.procedural_remove(self.meadow, 0)
            && !ctx.procedural_remove(self.walker, self.key)
            && ctx
                .procedural_near(self.walker, Vec3::ZERO, 100.0)
                .is_empty();
        self.followed = ctx.follow_streaming_sources(self.meadow);
        self.follow_refused = !ctx.follow_streaming_sources(self.walker);
    }
}

impl Behaviour for Groundskeeper {}

/// A spawned prefab's component for `Quartermaster` (ABI 1.51's `prefab_spawn_with`): what it
/// held when it began to play.
#[derive(Component, Debug, Default)]
pub struct Bolt {
    #[property]
    dir_x: f32,
    #[property]
    owner: AString,
    #[property]
    hp: i32,
    #[property]
    seen_dir_x: f32,
    #[property]
    seen_owner: AString,
    #[property]
    seen_hp: i32,
}

impl Behaviour for Bolt {
    fn on_begin_play(&mut self, _ctx: &mut Context<'_>) {
        self.seen_dir_x = self.dir_x;
        self.seen_owner = self.owner.clone();
        self.seen_hp = self.hp;
    }
}

/// ABI 1.51's `prefab_spawn_with` from gameplay code (Phase 91): a bolt spawned with its
/// direction, owner and hit points set before it begins to play, and three spawns refused (a
/// type, a field, a value of the wrong type). `CppQuartermaster` in the C++ probe does exactly the
/// same, with its own bolt type (`bolt_type`).
#[derive(Component, Debug, Default)]
pub struct Quartermaster {
    #[property]
    bolt_type: AString,
    #[property]
    has: bool,
    #[property]
    spawned: Entity,
    #[property]
    no_type: bool,
    #[property]
    no_field: bool,
    #[property]
    wrong_value: bool,
}

#[ackee::functions]
impl Quartermaster {
    #[function]
    fn spawn(&mut self, ctx: &mut Context<'_>) {
        let bolt: &str = &self.bolt_type;
        let at = Transform::from_xyz(3.0, 0.0, 0.0);
        self.has = ctx.has_spawn_with();
        self.spawned = ctx.spawn_prefab_with(
            "prefabs/bolt.ron",
            &at,
            &[
                (bolt, "dir_x", Value::F32(0.5)),
                (bolt, "owner", Value::String("ranger")),
                (bolt, "hp", Value::I32(3)),
            ],
        );
        let none = Entity::default();
        self.no_type = ctx.spawn_prefab_with(
            "prefabs/bolt.ron",
            &at,
            &[("NoSuchType", "hp", Value::I32(1))],
        ) == none;
        self.no_field =
            ctx.spawn_prefab_with("prefabs/bolt.ron", &at, &[(bolt, "speed", Value::F32(1.0))])
                == none;
        self.wrong_value =
            ctx.spawn_prefab_with("prefabs/bolt.ron", &at, &[(bolt, "hp", Value::F32(1.0))])
                == none;
    }
}

impl Behaviour for Quartermaster {}

/// Every ABI 1.51 cinematics call from gameplay code (Phase 81): `begin` plays the probe's
/// sequence bound to a stand-in and its close shot alone, drives a rig and starts a take; after
/// six ticks `middle` pauses the sequence and seeks it; after the shot has ended `finish` lets the
/// sequence go and writes the take. `CppCinematographer` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Cinematographer {
    #[property]
    lamp: Entity,
    #[property]
    stand_in: Entity,
    #[property]
    rig: Entity,
    #[property]
    cut: u32,
    #[property]
    shot: u32,
    #[property]
    has: bool,
    #[property]
    no_path: bool,
    #[property]
    bound: bool,
    #[property]
    no_shot: bool,
    #[property]
    fade_before: f32,
    #[property]
    rail_set: bool,
    #[property]
    arm_set: bool,
    #[property]
    rig_refused: bool,
    #[property]
    rail: f32,
    #[property]
    no_rig: bool,
    #[property]
    looked: bool,
    #[property]
    focused: bool,
    #[property]
    focus_offset: f32,
    #[property]
    look_refused: bool,
    #[property]
    recording: bool,
    #[property]
    record_refused: bool,
    #[property]
    bind_late: bool,
    #[property]
    time_before: f32,
    #[property]
    paused: bool,
    #[property]
    sought: bool,
    #[property]
    sought_time: f32,
    #[property]
    seek_refused: bool,
    #[property]
    pause_refused: bool,
    #[property]
    shot_time: f32,
    #[property]
    fade: f32,
    #[property]
    shot_done: bool,
    #[property]
    held_time: f32,
    #[property]
    resumed: bool,
    #[property]
    stop_refused: bool,
    #[property]
    stopped: bool,
    #[property]
    stop_again: bool,
    #[property]
    fade_after: f32,
}

#[ackee::functions]
impl Cinematographer {
    #[function]
    fn begin(&mut self, ctx: &mut Context<'_>) {
        const PATH: &str = "cutscenes/probe.sequence.ron";
        self.has = ctx.has_cinematics();
        let cut = ctx.play_sequence(PATH);
        self.cut = cut.map_or(0, |h| h.0);
        let cut = ackee::SequenceHandle(self.cut);
        self.no_path = !ctx.bind_sequence(cut, "Nobody", self.stand_in);
        self.bound = ctx.bind_sequence(cut, "Lamp", self.stand_in);
        self.shot = ctx.play_shot(PATH, "close").map_or(0, |h| h.0);
        self.no_shot = ctx.play_shot(PATH, "missing").is_none();
        self.fade_before = ctx.screen_fade();
        self.rail_set = ctx.set_cine_camera(self.rig, ackee::CineControl::Rail, 0.25);
        self.arm_set = ctx.set_cine_camera(self.rig, ackee::CineControl::CraneArm, 3.0);
        self.rig_refused = !ctx.set_cine_camera(self.lamp, ackee::CineControl::Rail, 0.5)
            && !ctx.set_cine_camera(self.rig, ackee::CineControl::Rail, f32::NAN);
        self.rail = ctx
            .cine_camera(self.rig, ackee::CineControl::Rail)
            .unwrap_or(-1.0);
        self.no_rig = ctx
            .cine_camera(self.lamp, ackee::CineControl::Rail)
            .is_none();
        self.looked = ctx.cine_look_at(self.rig, "Stand-in", 0.5);
        self.focused = ctx.cine_focus_on(self.rig, "Stand-in", 0.25, 0.1);
        self.focus_offset = ctx
            .cine_camera(self.rig, ackee::CineControl::FocusOffset)
            .unwrap_or(-1.0);
        self.look_refused = !ctx.cine_look_at(self.rig, "Lamp", -1.0)
            && !ctx.cine_focus_on(self.lamp, "Lamp", 0.0, 0.0);
        self.recording = ctx.record_take(&["Stand-in"]);
        self.record_refused = !ctx.record_take(&[]);
    }

    #[function]
    fn middle(&mut self, ctx: &mut Context<'_>) {
        let (cut, shot) = (
            ackee::SequenceHandle(self.cut),
            ackee::SequenceHandle(self.shot),
        );
        self.bind_late = !ctx.bind_sequence(cut, "Lamp", self.lamp);
        self.time_before = ctx.sequence_time(cut).unwrap_or(-1.0);
        self.paused = ctx.pause_sequence(cut, true);
        self.sought = ctx.seek_sequence(cut, 0.4);
        self.sought_time = ctx.sequence_time(cut).unwrap_or(-1.0);
        self.seek_refused =
            !ctx.seek_sequence(cut, -1.0) && !ctx.seek_sequence(ackee::SequenceHandle(999), 0.5);
        self.pause_refused = !ctx.pause_sequence(ackee::SequenceHandle(999), true);
        self.shot_time = ctx.sequence_time(shot).unwrap_or(-1.0);
        self.fade = ctx.screen_fade();
    }

    #[function]
    fn finish(&mut self, ctx: &mut Context<'_>) {
        let (cut, shot) = (
            ackee::SequenceHandle(self.cut),
            ackee::SequenceHandle(self.shot),
        );
        self.shot_done = ctx.sequence_time(shot).is_none();
        self.held_time = ctx.sequence_time(cut).unwrap_or(-1.0);
        self.resumed = ctx.pause_sequence(cut, false);
        self.stop_refused =
            !ctx.stop_take("../escape.sequence.ron") && !ctx.stop_take("takes/probe.ron");
        self.stopped = ctx.stop_take("takes/probe.sequence.ron");
        self.stop_again = !ctx.stop_take("takes/probe.sequence.ron");
        self.fade_after = ctx.screen_fade();
    }
}

impl Behaviour for Cinematographer {}

/// Every ABI 1.51 UI designer call from gameplay code (Phase 82): `open` reads `ui/parity.ui.ron`
/// from the assets, loads it as this SDK's own `Ui` and opens it as the engine's, and gives both
/// the same values, theme, animation and state; each frame `draw_local` draws the SDK's and
/// `draw_engine` the engine's, which must make the very same draws; `reload` reloads the SDK's
/// after the file changed (the engine's reloads itself as it draws); the `screens_*` functions do
/// the same with a stack of screens. `CppDesigner` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Designer {
    #[property]
    text_length: u32,
    #[property]
    missing: bool,
    #[property]
    escape: bool,
    #[property]
    binary: bool,
    #[property]
    generation: u64,
    #[property]
    no_generation: bool,
    #[property]
    loaded: bool,
    #[property]
    no_load: bool,
    #[property]
    layout: u32,
    #[property]
    no_layout: bool,
    #[property]
    set_all: bool,
    #[property]
    set_refused: bool,
    #[property]
    themed: bool,
    #[property]
    played: bool,
    #[property]
    no_animation: bool,
    #[property]
    went: bool,
    #[property]
    no_state: bool,
    #[property]
    number: f64,
    #[property]
    no_number: bool,
    #[property]
    text: AString,
    #[property]
    local_back: bool,
    #[property]
    local_fired: AString,
    #[property]
    local_subtitles: f64,
    #[property]
    engine_back: bool,
    #[property]
    engine_fired: AString,
    #[property]
    engine_subtitles: f64,
    #[property]
    reloaded: bool,
    #[property]
    generation_after: u64,
    #[property]
    reload_again: bool,
    #[property]
    menu: u32,
    #[property]
    confirm: u32,
    #[property]
    pushed: bool,
    #[property]
    push_refused: bool,
    #[property]
    top: AString,
    #[property]
    local_closed: AString,
    #[property]
    top_after: AString,
    #[property]
    popped: bool,
    #[property]
    pop_empty: bool,
    #[property]
    top_none: bool,
    #[property]
    closed_on_stack: bool,
    #[property]
    close_again: bool,
    ui: Option<ackee::layout::Ui>,
    screens: ackee::layout::Screens,
}

/// The layout the designer probes open, and the ids whose firing they report.
const DESIGNED: &str = "ui/parity.ui.ron";
const DESIGNED_IDS: [&str; 7] = [
    "tabs",
    "play",
    "subtitles",
    "volume",
    "difficulty",
    "name",
    "pick",
];
const SCREEN_IDS: [&str; 3] = ["play", "options", "quit"];

#[ackee::functions]
impl Designer {
    #[function]
    fn open(&mut self, ctx: &mut Context<'_>) {
        use ackee::LayoutHandle;
        use ackee::layout::Ui;
        self.text_length = ctx.read_asset_text(DESIGNED).map_or(0, |t| t.len() as u32);
        self.missing = ctx.read_asset_text("ui/missing.ui.ron").is_none();
        self.escape = ctx.read_asset_text("../escape.ui.ron").is_none();
        self.binary = ctx.read_asset_text("ui/binary.ui.ron").is_none();
        self.generation = ctx.asset_generation(DESIGNED).unwrap_or(0);
        self.no_generation = ctx.asset_generation("ui/missing.ui.ron").is_none();
        let mut ui = Ui::load(ctx, DESIGNED).ok();
        self.loaded = ui.is_some();
        self.no_load = Ui::load(ctx, "ui/missing.ui.ron").is_err()
            && Ui::load(ctx, "ui/binary.ui.ron").is_err();
        self.layout = ctx.open_layout(DESIGNED).map_or(0, |h| h.0);
        self.no_layout = ctx.open_layout("ui/missing.ui.ron").is_none()
            && ctx.open_layout("ui/binary.ui.ron").is_none();
        let h = LayoutHandle(self.layout);
        let gone = LayoutHandle(999);
        let mut set_all = true;
        for (name, value) in [
            ("score", 1234.0),
            ("hp", 0.456),
            ("lives", 3.0),
            ("volume", 0.5),
            ("difficulty", 1.0),
            ("scroll", 10.0),
            ("fade", 0.75),
        ] {
            set_all &= ctx.set_layout_number(h, name, value);
            if let Some(ui) = &mut ui {
                ui.set(name, value);
            }
        }
        set_all &= ctx.set_layout_text(h, "name", "Ada");
        for (name, value) in [("subtitles", true), ("alive", true), ("debug", false)] {
            set_all &= ctx.set_layout_bool(h, name, value);
            if let Some(ui) = &mut ui {
                ui.set(name, value);
            }
        }
        self.set_all = set_all;
        self.set_refused = !ctx.set_layout_number(h, "", 1.0)
            && !ctx.set_layout_text(gone, "name", "x")
            && !ctx.set_layout_bool(gone, "alive", true);
        self.themed =
            ctx.set_layout_theme(h, "contrast") && !ctx.set_layout_theme(gone, "contrast");
        self.played = ctx.play_layout_animation(h, "intro");
        self.no_animation = !ctx.play_layout_animation(h, "nope");
        self.went = ctx.go_to_layout_state(h, "open");
        self.no_state = !ctx.go_to_layout_state(h, "nope");
        if let Some(ui) = &mut ui {
            ui.set("name", "Ada");
            ui.theme = "contrast".into();
            ui.play("intro");
            ui.go_to("open");
        }
        self.number = ctx.layout_number(h, "score").unwrap_or(-1.0);
        self.no_number = ctx.layout_number(gone, "score").is_none();
        self.text = AString::from(ctx.layout_text(h, "name").as_str());
        self.ui = ui;
    }

    /// The SDK's own layout, moved on by `dt` and drawn.
    #[function]
    fn draw_local(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(ui) = &mut self.ui else {
            return;
        };
        ui.update(dt);
        self.local_back = ui.draw(ctx);
        let fired: Vec<&str> = DESIGNED_IDS.into_iter().filter(|id| ui.fired(id)).collect();
        self.local_fired = AString::from(fired.join(",").as_str());
        self.local_subtitles = ui.number("subtitles");
    }

    /// The engine's, drawn (it moves itself on by the frame's time).
    #[function]
    fn draw_engine(&mut self, ctx: &mut Context<'_>) {
        let h = ackee::LayoutHandle(self.layout);
        self.engine_back = ctx.draw_layout(h);
        let fired: Vec<&str> = DESIGNED_IDS
            .into_iter()
            .filter(|id| ctx.layout_fired(h, id))
            .collect();
        self.engine_fired = AString::from(fired.join(",").as_str());
        self.engine_subtitles = ctx.layout_number(h, "subtitles").unwrap_or(-1.0);
    }

    /// The SDK's layout after its file changed.
    #[function]
    fn reload(&mut self, ctx: &mut Context<'_>) {
        let Some(ui) = &mut self.ui else {
            return;
        };
        self.reloaded = ui.reload_if_changed(ctx);
        self.generation_after = ctx.asset_generation(DESIGNED).unwrap_or(0);
        self.reload_again = ui.reload_if_changed(ctx);
    }

    /// A menu and a modal confirmation on the SDK's stack of screens and on the engine's.
    #[function]
    fn screens_open(&mut self, ctx: &mut Context<'_>) {
        use ackee::LayoutHandle;
        use ackee::layout::Ui;
        self.menu = ctx.open_layout("ui/menu.ui.ron").map_or(0, |h| h.0);
        self.confirm = ctx.open_layout("ui/confirm.ui.ron").map_or(0, |h| h.0);
        let (menu, confirm) = (LayoutHandle(self.menu), LayoutHandle(self.confirm));
        let (Ok(menu_ui), Ok(confirm_ui)) = (
            Ui::load(ctx, "ui/menu.ui.ron"),
            Ui::load(ctx, "ui/confirm.ui.ron"),
        ) else {
            return;
        };
        self.screens.push(ctx, "menu", menu_ui);
        self.pushed = ctx.push_screen(menu, "menu");
        self.push_refused = !ctx.push_screen(menu, "again")
            && !ctx.push_screen(confirm, "")
            && !ctx.push_screen(LayoutHandle(999), "gone");
        self.screens.push(ctx, "confirm", confirm_ui);
        self.pushed &= ctx.push_screen(confirm, "confirm");
        self.top = AString::from(ctx.top_screen().unwrap_or_default().as_str());
    }

    #[function]
    fn screens_local(&mut self, ctx: &mut Context<'_>) {
        let closed = self.screens.draw(ctx);
        self.local_closed = AString::from(closed.unwrap_or_default().as_str());
        let fired: Vec<&str> = match self.screens.get_mut("menu") {
            Some(menu) => SCREEN_IDS
                .into_iter()
                .filter(|id| menu.ui.fired(id))
                .collect(),
            None => Vec::new(),
        };
        self.local_fired = AString::from(fired.join(",").as_str());
    }

    #[function]
    fn screens_engine(&mut self, ctx: &mut Context<'_>) {
        let menu = ackee::LayoutHandle(self.menu);
        self.engine_back = ctx.draw_screens();
        self.top_after = AString::from(ctx.top_screen().unwrap_or_default().as_str());
        let fired: Vec<&str> = SCREEN_IDS
            .into_iter()
            .filter(|id| ctx.layout_fired(menu, id))
            .collect();
        self.engine_fired = AString::from(fired.join(",").as_str());
    }

    #[function]
    fn screens_close(&mut self, ctx: &mut Context<'_>) {
        use ackee::LayoutHandle;
        let (menu, confirm) = (LayoutHandle(self.menu), LayoutHandle(self.confirm));
        self.popped = ctx.pop_screen();
        self.pop_empty = !ctx.pop_screen();
        self.top_none = ctx.top_screen().is_none();
        self.closed_on_stack = ctx.push_screen(confirm, "confirm")
            && ctx.close_layout(confirm)
            && ctx.top_screen().is_none();
        self.close_again = !ctx.close_layout(confirm) && ctx.close_layout(menu);
    }
}

impl Behaviour for Designer {}

/// Every ABI 1.51 low latency call from gameplay code (ADR 0126): the window's technology by
/// its name and the reason it has none, the mode read, asked to be on and then on with boost
/// and read back each time, and the latency report. `CppPacer` in the C++ probe does exactly
/// the same.
#[derive(Component, Debug, Default)]
pub struct Pacer {
    #[property]
    has: bool,
    /// The technology's name; empty with none.
    #[property]
    technology: AString,
    /// Why there is none; empty where there is one.
    #[property]
    reason: AString,
    /// The modes as the engine numbers them: 0 off, 1 on, 2 boost.
    #[property]
    mode_before: u32,
    #[property]
    set_on: bool,
    #[property]
    mode_on: u32,
    #[property]
    set_boost: bool,
    #[property]
    mode_boost: u32,
    #[property]
    reported: bool,
    #[property]
    frame: u64,
    #[property]
    driver_frames: u32,
    #[property]
    input_to_present_ms: f32,
    #[property]
    driver_total_ms: f32,
    #[property]
    driver_game_ms: f32,
    #[property]
    driver_render_ms: f32,
    #[property]
    simulation_ms: f32,
    #[property]
    render_submit_ms: f32,
    #[property]
    present_ms: f32,
    #[property]
    driver_ms: f32,
    #[property]
    os_render_queue_ms: f32,
    #[property]
    gpu_render_ms: f32,
}

#[ackee::functions]
impl Pacer {
    #[function]
    fn pace(&mut self, ctx: &mut Context<'_>) {
        use ackee::LowLatencyMode;
        let number = |mode: LowLatencyMode| match mode {
            LowLatencyMode::Off => 0,
            LowLatencyMode::On => 1,
            LowLatencyMode::Boost => 2,
        };
        self.has = ctx.has_low_latency();
        self.technology = AString::from(
            ctx.low_latency_technology()
                .map_or("", |found| found.name()),
        );
        self.reason = AString::from(ctx.low_latency_reason().unwrap_or_default());
        self.mode_before = number(ctx.low_latency());
        self.set_on = ctx.set_low_latency(LowLatencyMode::On);
        self.mode_on = number(ctx.low_latency());
        self.set_boost = ctx.set_low_latency(LowLatencyMode::Boost);
        self.mode_boost = number(ctx.low_latency());
        let report = ctx.latency_report();
        self.reported = report.is_some();
        let report = report.unwrap_or_default();
        let driver = report.driver.unwrap_or_default();
        self.frame = report.frame;
        self.driver_frames = driver.frames;
        self.input_to_present_ms = report.input_to_present_ms;
        self.driver_total_ms = driver.total_ms;
        self.driver_game_ms = driver.game_ms;
        self.driver_render_ms = driver.render_ms;
        self.simulation_ms = driver.simulation_ms;
        self.render_submit_ms = driver.render_submit_ms;
        self.present_ms = driver.present_ms;
        self.driver_ms = driver.driver_ms;
        self.os_render_queue_ms = driver.os_render_queue_ms;
        self.gpu_render_ms = driver.gpu_render_ms;
    }
}

impl Behaviour for Pacer {}

// ----- end of the ABI 1.51 probes -----

/// Every ABI 1.31 call from gameplay code (Phase 45): blackboard keys of each type, read as
/// the wrong type and missing; a tree started, its external task finished once; a noise, a
/// hurt, what is perceived and forgetting it; a query and a missing one. `CppAgent` in the C++
/// probe does exactly the same, so the two read the same answers and leave the same behind.
#[derive(Component, Debug, Default)]
pub struct Agent {
    #[property]
    alarm: f32,
    #[property]
    wrong_type: bool,
    #[property]
    missing: bool,
    #[property]
    alert: bool,
    #[property]
    home_z: f32,
    #[property]
    target_set: bool,
    #[property]
    mood_ok: bool,
    #[property]
    cleared: bool,
    #[property]
    started: bool,
    #[property]
    task_ok: bool,
    #[property]
    finished: bool,
    #[property]
    perceived_self: bool,
    #[property]
    sense: i32,
    #[property]
    forgot: bool,
    #[property]
    query_count: i32,
    #[property]
    best_x: f32,
    #[property]
    best_score: f32,
    #[property]
    no_query: bool,
    /// What `survey` found (Phase 45d): how many points each of two real queries answered,
    /// and a fingerprint of every point and score in their order, ties included.
    #[property]
    grid_count: i32,
    #[property]
    grid_hash: i64,
    #[property]
    cover_count: i32,
    #[property]
    cover_hash: i64,
}

/// FNV-1a over each item's position and score, by their bits, in order: equal only for the
/// same points, scores and ranking. `CppAgent` computes the same.
fn query_hash(items: &[ackee::QueryItem]) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for item in items {
        let p = item.position;
        for value in [p.x, p.y, p.z, item.score] {
            for byte in value.to_bits().to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    hash as i64
}

#[ackee::functions]
impl Agent {
    #[function]
    fn think(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.set_blackboard_float(me, "alarm", 0.75);
        self.alarm = ctx.blackboard_float(me, "alarm").unwrap_or(-1.0);
        self.wrong_type =
            ctx.blackboard_int(me, "alarm").is_none() && !ctx.set_blackboard_int(me, "alarm", 3);
        self.missing = ctx.blackboard_bool(me, "missing").is_none();
        self.alert = ctx.set_blackboard_bool(me, "alert", true)
            && ctx.blackboard_bool(me, "alert") == Some(true);
        ctx.set_blackboard_vector(me, "home", Vec3::new(1.0, 2.0, 3.0));
        self.home_z = ctx.blackboard_vector(me, "home").map_or(-1.0, |v| v.z);
        self.target_set = ctx.set_blackboard_entity(me, "target", Some(me))
            && ctx.blackboard_is_set(me, "target")
            && ctx.blackboard_entity(me, "target") == Some(me);
        self.mood_ok = ctx.set_blackboard_name(me, "mood", "wary")
            && ctx.blackboard_name(me, "mood").as_deref() == Some("wary");
        self.cleared =
            ctx.clear_blackboard_key(me, "target") && !ctx.blackboard_is_set(me, "target");
        self.started = ctx.start_behaviour(me, "ai/hound.behaviour.ron")
            && ctx.behaviour_running(me)
            && ctx.set_behaviour_running(me, true);
        self.task_ok = ctx.behaviour_task(me).as_deref() == Some("bark");
        self.finished = ctx.finish_behaviour_task(me, "bark", true)
            && !ctx.finish_behaviour_task(me, "bark", true)
            && ctx.behaviour_task(me).is_none();
        ctx.report_noise(Vec3::new(4.0, 0.0, 0.0), 12.0, Some(me));
        ctx.report_damage(me, None, 5.0);
        self.perceived_self = ctx.perception_target(me) == Some(me);
        self.sense = match ctx.perception_sense(me, me) {
            None => 0,
            Some(ackee::Sense::Hearing) => 1,
            Some(ackee::Sense::Sight) => 2,
            Some(ackee::Sense::Damage) => 3,
            Some(ackee::Sense::Team) => 4,
            Some(ackee::Sense::Touch) => 5,
        };
        self.forgot = ctx.forget_perception(me) && ctx.perception_target(me).is_none();
        let items = ctx.env_query(me, "ai/cover.query.ron").unwrap_or_default();
        self.query_count = items.len() as i32;
        self.best_x = items.first().map_or(0.0, |i| i.position.x);
        self.best_score = items.first().map_or(0.0, |i| i.score);
        self.no_query = ctx.env_query(me, "ai/missing.query.ron").is_none();
    }

    /// Runs `ai/grid.query.ron` and `ai/cover.query.ron` against the engine's own agents
    /// (Phase 45d), for a test to compare with C++ and with the engine.
    #[function]
    fn survey(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        let grid = ctx.env_query(me, "ai/grid.query.ron").unwrap_or_default();
        self.grid_count = grid.len() as i32;
        self.grid_hash = query_hash(&grid);
        let cover = ctx.env_query(me, "ai/cover.query.ron").unwrap_or_default();
        self.cover_count = cover.len() as i32;
        self.cover_hash = query_hash(&cover);
    }
}

impl Behaviour for Agent {}

/// Reads its entity's `alarm` key every fixed step (Phase 45b), -1 while it is unset:
/// `CppAlarmWriter` in the C++ probe writes it on even steps and clears it on odd ones, earlier
/// in the same step, and a behaviour graph copies it later in it.
#[derive(Component, Debug, Default)]
pub struct AlarmReader {
    #[property]
    seen: i32,
}

impl Behaviour for AlarmReader {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        let me = ctx.entity();
        // A cleared key holds its type's zero; whether it is set is what says it was cleared.
        self.seen = if ctx.blackboard_is_set(me, "alarm") {
            ctx.blackboard_int(me, "alarm").unwrap_or(-1)
        } else {
            -1
        };
    }
}

/// Drives its own vehicle by the networked `Throttle` and `Steer` axes and the `Brake` action
/// each fixed step (Phase 46a), which a predicting client re-runs as it re-simulates.
#[derive(Component, Debug, Default)]
pub struct Driver;

impl Behaviour for Driver {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _step: f32) {
        let me = ctx.entity();
        let input = VehicleInput {
            throttle: ctx.axis("Throttle"),
            brake: if ctx.action_down("Brake") { 1.0 } else { 0.0 },
            steer: ctx.axis("Steer"),
            handbrake: false,
        };
        ctx.set_vehicle_input(me, input);
    }
}

/// Every ABI 1.32 call from gameplay code (Phase 46): an input set on its own vehicle and
/// refused for an entity that is none, its state, a wheel and one it lacks. `CppMechanic` in
/// the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Mechanic {
    #[property]
    set: bool,
    #[property]
    refused: bool,
    #[property]
    gear: i32,
    #[property]
    wheel_count: i32,
    #[property]
    wheel_y: f32,
    #[property]
    no_wheel: bool,
}

#[ackee::functions]
impl Mechanic {
    #[function]
    fn inspect(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        let input = VehicleInput {
            throttle: 0.5,
            brake: 0.0,
            steer: -1.0,
            handbrake: true,
        };
        self.set = ctx.set_vehicle_input(me, input);
        let rock = ctx.find_entity("Rock").unwrap_or_default();
        self.refused = !ctx.set_vehicle_input(rock, input) && ctx.vehicle_state(rock).is_none();
        let state = ctx.vehicle_state(me).unwrap_or_default();
        self.gear = state.gear;
        self.wheel_count = state.wheel_count as i32;
        self.wheel_y = ctx.vehicle_wheel(me, 0).map_or(-1.0, |w| w.position.y);
        self.no_wheel = ctx.vehicle_wheel(me, 9).is_none();
    }
}

impl Behaviour for Mechanic {}

/// Every ABI 1.33 call from gameplay code (Phase 50): a sky set, blended to, blended away,
/// turned and exposed, in that order. `CppSkywatcher` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Skywatcher {
    #[property]
    taken: bool,
}

#[ackee::functions]
impl Skywatcher {
    #[function]
    fn change_sky(&mut self, ctx: &mut Context<'_>) {
        self.taken = ctx.sky_set(Some("skies/noon.sky.ron"))
            && ctx.sky_blend(Some("skies/dusk.sky.ron"), 3.0)
            && ctx.sky_blend(None, 0.0);
        ctx.sky_rotation(45.0);
        ctx.sky_exposure(-1.0);
    }
}

impl Behaviour for Skywatcher {}

/// Every ABI 1.34 call from gameplay code (Phase 51): the biome under a point and a runtime
/// scatter layer's points near it. `CppForager` in the C++ probe does exactly the same.
#[derive(Component, Debug, Default)]
pub struct Forager {
    #[property]
    biome: i32,
    #[property]
    biome_name_length: i32,
    #[property]
    ferns: i32,
    #[property]
    nearest_x: f32,
    #[property]
    nearest_z: f32,
}

#[ackee::functions]
impl Forager {
    #[function]
    fn forage(&mut self, ctx: &mut Context<'_>) {
        let here = ackee::Vec3::new(4.0, 0.0, -6.0);
        match ctx.terrain_biome_at(here) {
            Some(biome) => {
                self.biome = biome.index as i32;
                self.biome_name_length = biome.name.len() as i32;
            }
            None => self.biome = -1,
        }
        let ferns = ctx.terrain_scatter_near("ferns", here, 12.0);
        self.ferns = ferns.len() as i32;
        if let Some(nearest) = ferns.first() {
            self.nearest_x = nearest.position.x;
            self.nearest_z = nearest.position.z;
        }
    }
}

impl Behaviour for Forager {}

/// Every ABI 1.35 call from gameplay code (Phase 52): the water over a point, a floating
/// body's settings and whether it is in the water. `CppDiver` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Diver {
    #[property]
    height: f32,
    #[property]
    depth: f32,
    #[property]
    flow_x: f32,
    #[property]
    dry_found: bool,
    #[property]
    buoyed: bool,
    #[property]
    wet: bool,
}

#[ackee::functions]
impl Diver {
    #[function]
    fn dive(&mut self, ctx: &mut Context<'_>) {
        let at = ackee::Vec3::new(10.0, 0.0, 0.0);
        self.height = ctx.water_height_at(at).unwrap_or(-1.0);
        self.depth = ctx.water_depth_at(at).unwrap_or(-1.0);
        self.flow_x = ctx.water_flow_at(at).map_or(-1.0, |f| f.x);
        self.dry_found = ctx
            .water_height_at(ackee::Vec3::new(500.0, 0.0, 500.0))
            .is_some();
        let me = ctx.entity();
        self.buoyed = ctx.set_buoyancy(me, 1025.0, 0.8, 0.3);
        self.wet = ctx.in_water(me);
    }
}

impl Behaviour for Diver {}

/// Every ABI 1.38 call from gameplay code (Phase 55): where the origin is, and a rebase asked
/// for before a long teleport. `CppWayfarer` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Wayfarer {
    #[property]
    floating: bool,
    #[property]
    origin_x: f64,
    #[property]
    epoch: i32,
    #[property]
    absolute_x: f64,
    #[property]
    asked: bool,
}

#[ackee::functions]
impl Wayfarer {
    #[function]
    fn travel(&mut self, ctx: &mut Context<'_>) {
        let origin = ctx.world_origin();
        self.floating = origin.floating;
        self.origin_x = origin.x;
        self.epoch = origin.epoch as i32;
        self.absolute_x = origin.absolute(ackee::Vec3::new(10.0, 0.0, 0.0))[0];
        self.asked = ctx.rebase_world_origin([8192.0, 0.0, 0.0]);
    }
}

impl Behaviour for Wayfarer {}

/// Every ABI 1.37 call from gameplay code (Phase 54): a tag and its parent, a base set and two
/// effects laid over it (one a prediction the server rejects), a table's cells and rows, a smart
/// object found and claimed, an input context pushed and its stick read, and an action rebound.
/// `CppRuler` in the C++ probe does the same, and both must read the same numbers.
#[derive(Component, Debug, Default)]
pub struct Ruler {
    #[property]
    has_status: bool,
    #[property]
    speed: f32,
    #[property]
    health_hit: f32,
    #[property]
    health_rolled: f32,
    #[property]
    effect_id: i32,
    #[property]
    damage: f32,
    #[property]
    label_length: i32,
    #[property]
    rows: i32,
    #[property]
    slots: i32,
    #[property]
    slot_yaw: f32,
    #[property]
    claimed: bool,
    #[property]
    pushed: bool,
    #[property]
    steer: f32,
    #[property]
    rebound: bool,
}

#[ackee::functions]
impl Ruler {
    #[function]
    fn rule(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.add_tag(me, "Status.Burning");
        self.has_status = ctx.has_tag(me, "Status") && !ctx.has_tag(me, "Weapon");
        ctx.set_attribute_base(me, "health", 90.0);
        self.effect_id = ctx
            .apply_effect(me, "effects/haste.effect.ron", false)
            .map_or(-1, |id| id as i32);
        self.speed = ctx.attribute(me, "speed").unwrap_or(-1.0);
        let hit = ctx.apply_effect(me, "effects/hit.effect.ron", true);
        self.health_hit = ctx.attribute(me, "health").unwrap_or(-1.0);
        if let Some(hit) = hit {
            ctx.settle_effect(me, hit, false);
        }
        self.health_rolled = ctx.attribute(me, "health").unwrap_or(-1.0);
        let table = "tables/weapons.table.ron";
        self.damage = ctx
            .table_cell(table, "rifle", "damage")
            .and_then(|c| c.as_f64())
            .map_or(-1.0, |v| v as f32);
        self.label_length = ctx
            .table_cell(table, "rifle", "label")
            .and_then(|c| c.as_text().map(str::len))
            .map_or(-1, |n| n as i32);
        self.rows = ctx.table_rows(table).len() as i32;
        let slots = ctx.find_smart_slots("Furniture, !Status.Broken", ackee::Vec3::ZERO, 10.0);
        self.slots = slots.len() as i32;
        if let Some(slot) = slots.first() {
            self.slot_yaw = slot.yaw;
            self.claimed = ctx.claim_slot(slot.object, slot.slot, me);
        }
        self.pushed = ctx.push_input_context("Vehicle");
        self.steer = ctx.input_vector("Steer").x;
        self.rebound = ctx.rebind_action("", "Jump");
    }
}

impl Behaviour for Ruler {}

/// Every ABI 1.36 call from gameplay code (Phase 53): the weather at two places, a storm
/// spawned and read back, the forecast stopped and refused, and the season. `CppForecaster` in
/// the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Forecaster {
    #[property]
    inside_temperature: f32,
    #[property]
    inside_kind: i32,
    #[property]
    visibility: f32,
    #[property]
    outside_temperature: f32,
    #[property]
    storm_id: i32,
    #[property]
    storms: i32,
    #[property]
    storm_x: f32,
    #[property]
    forecast_stopped: bool,
    #[property]
    forecast_missing: bool,
    #[property]
    season: i32,
}

#[ackee::functions]
impl Forecaster {
    #[function]
    fn forecast(&mut self, ctx: &mut Context<'_>) {
        use ackee::PrecipitationKind as Kind;
        if let Some(inside) = ctx.weather_at(ackee::Vec3::new(0.0, 10.0, 0.0)) {
            self.inside_temperature = inside.temperature;
            self.inside_kind = match inside.kind {
                Kind::Rain => 0,
                Kind::Snow => 1,
                Kind::Sleet => 3,
                Kind::Hail => 4,
                Kind::Dust => 5,
                Kind::Ash => 6,
            };
            self.visibility = inside.visibility;
        }
        self.outside_temperature = ctx
            .weather_at(ackee::Vec3::new(500.0, 10.0, 0.0))
            .map_or(-100.0, |w| w.temperature);
        let cell = ackee::StormCell {
            radius: 300.0,
            ..Default::default()
        };
        self.storm_id = ctx
            .spawn_storm(ackee::Vec3::new(-200.0, 0.0, 0.0), cell)
            .map_or(-1, |id| id as i32);
        let storms = ctx.storms();
        self.storms = storms.len() as i32;
        self.storm_x = storms.first().map_or(0.0, |s| s.position.x);
        self.forecast_stopped = ctx.set_forecast("");
        self.forecast_missing = !ctx.set_forecast("weather/none.forecast.ron");
        self.season = ctx.season().map_or(-1, |s| match s.season {
            ackee::Season::Spring => 0,
            ackee::Season::Summer => 1,
            ackee::Season::Autumn => 2,
            ackee::Season::Winter => 3,
        });
    }
}

impl Behaviour for Forecaster {}

/// A test (ABI 1.30) that fails on its fifth frame; `CppFailsOnFrame` in the C++ probe too.
#[ackee::test(scene = "level.ron", frames = 30)]
#[derive(Component, Debug, Default)]
pub struct FailsOnFrame {
    ticks: u32,
}

impl Behaviour for FailsOnFrame {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks == 5 {
            ctx.check(false, "the door is shut");
        }
    }
}

/// A test that says nothing, and so passes when its frames run out.
#[ackee::test(scene = "level.ron", frames = 10)]
#[derive(Component, Debug, Default)]
pub struct PassesQuietly;

impl Behaviour for PassesQuietly {}

/// Two tests that save into the same slot name with a marker each and read it back: run side
/// by side, each must find its own (Phase 44d), since each test has a save directory of its own.
fn save_and_check(ctx: &mut Context<'_>, ticks: u32, marker: f64) {
    match ticks {
        1 => {
            ctx.set_global("marker", marker);
            ctx.save_game("shared");
        }
        12 => {
            let found = ctx.save_peek("shared", "marker");
            ctx.check(
                found == Some(marker),
                &format!("found marker {found:?} in its slot, not {marker}"),
            );
            ctx.test_pass();
        }
        _ => {}
    }
}

#[ackee::test(scene = "level.ron", frames = 20)]
#[derive(Component, Debug, Default)]
pub struct SavesFirst {
    ticks: u32,
}

impl Behaviour for SavesFirst {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        save_and_check(ctx, self.ticks, 1.0);
    }
}

#[ackee::test(scene = "level.ron", frames = 20)]
#[derive(Component, Debug, Default)]
pub struct SavesSecond {
    ticks: u32,
}

impl Behaviour for SavesSecond {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        save_and_check(ctx, self.ticks, 2.0);
    }
}

/// Run with `ACKEE_FAKE_DLC=1001` (Phase 44f): the faked DLC is owned on the null backend a test
/// runs on, nothing else is, and the store "opens" without one. `module_tests.rs` runs it in a
/// process of its own with the variable set.
#[ackee::test(scene = "level.ron", frames = 5)]
#[derive(Component, Debug, Default)]
pub struct OwnsTheFakedDlc;

impl Behaviour for OwnsTheFakedDlc {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let (owned, other) = (ctx.dlc_owned(1001), ctx.dlc_owned(1002));
        let opened = ctx.open_store(1002, false);
        let installed = ctx.take_dlc_installed();
        ctx.check(owned, "the faked DLC 1001 is not owned");
        ctx.check(!other, "DLC 1002 is owned, though not faked");
        ctx.check(opened, "the faked store did not open");
        ctx.check(installed.is_none(), "a DLC installed from nowhere");
        ctx.test_pass();
    }
}

/// Every ABI 1.41 call from gameplay code (Phase 60): local players, their actions and rumble,
/// and a pad's extras. `CppCouch` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Couch {
    #[property]
    count: i32,
    #[property]
    keyboard: bool,
    #[property]
    second_pad: i32,
    #[property]
    second_family: i32,
    #[property]
    jumped: bool,
    #[property]
    keyboard_jumped: bool,
    #[property]
    moving: f32,
    #[property]
    rumbled: bool,
    #[property]
    keyboard_rumbled: bool,
    #[property]
    motion: bool,
    #[property]
    gyro_y: f32,
    #[property]
    trigger_set: bool,
    #[property]
    haptic: bool,
    #[property]
    deck: bool,
    #[property]
    steam_pad: bool,
    #[property]
    player_pad_steam: bool,
    #[property]
    empty_slot_steam: bool,
    #[property]
    events: i32,
    #[property]
    rebound: bool,
    #[property]
    pad_rebound: bool,
    #[property]
    jumps_rebound: bool,
    #[property]
    menu_pushed: bool,
    #[property]
    look_x: f32,
    #[property]
    popped: bool,
    #[property]
    popped_again: bool,
    #[property]
    look_after: f32,
    #[property]
    pushed: bool,
    #[property]
    removed: bool,
}

#[ackee::functions]
impl Couch {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        use ackee::{Pad, TriggerEffect};
        ctx.set_players_joining(true);
        self.count = ctx.player_count() as i32;
        self.keyboard = ctx.player_info(0).is_some_and(|p| p.pad.is_none());
        let second = ctx.player_info(1);
        self.second_pad = second.and_then(|p| p.pad).map_or(-1, |p| p.raw() as i32);
        self.second_family = second.and_then(|p| p.family).map_or(-1, |f| f as i32);
        self.jumped = ctx.player_action_down(1, "Jump");
        self.keyboard_jumped = ctx.player_action_down(0, "Jump");
        self.moving = ctx.player_axis(0, "MoveRight");
        self.rumbled = ctx.player_rumble(1, 0.5, 0.5, 0.1);
        self.keyboard_rumbled = ctx.player_rumble(0, 0.5, 0.5, 0.1);
        let pad = Pad::slot(1);
        self.motion = ctx.pad_capabilities(pad).motion;
        self.gyro_y = ctx.pad_motion(pad).map_or(0.0, |m| m.gyro.y);
        self.trigger_set = ctx.set_trigger_effect(
            pad,
            true,
            TriggerEffect::Feedback {
                start: 0.3,
                strength: 0.7,
            },
        );
        self.haptic = ctx.haptic_pulse(pad, false, 1.0, 0.1);
        self.deck = ctx.on_steam_deck();
        // ABI 1.53: Steam Input reads slot 7, and nothing on it has been pressed.
        self.steam_pad = ctx.pad_steam_input(Pad::slot(7));
        self.player_pad_steam = ctx.pad_steam_input(Pad::PLAYER);
        self.empty_slot_steam = ctx.pad_steam_input(Pad::slot(4));
        self.events = ctx.player_events().len() as i32;
        // The keyboard pressed D this frame: Jump is D for player 0 now. The pad pressed
        // nothing new, so player 1 has nothing to rebind to.
        self.rebound = ctx.player_rebind(0, "", "Jump");
        self.pad_rebound = ctx.player_rebind(1, "", "Jump");
        self.jumps_rebound = ctx.player_action_down(0, "Jump");
        // Player 0's menu has a Look vector, read while it is open.
        self.menu_pushed = ctx.player_push_context(0, "Menu");
        self.look_x = ctx.player_vector(0, "Look").x;
        self.popped = ctx.player_pop_context(0, "Menu");
        self.popped_again = ctx.player_pop_context(0, "Menu");
        self.look_after = ctx.player_vector(0, "Look").x;
        self.pushed = ctx.player_push_context(1, "Menu");
        self.removed = ctx.remove_player(1);
    }
}

impl Behaviour for Couch {}

/// Every ABI 1.42 call from gameplay code (Phase 61): voice chat's controls and the
/// connection's events. `CppLifeline` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Lifeline {
    #[property]
    talking: bool,
    #[property]
    quiet: bool,
    #[property]
    sending: bool,
    #[property]
    reconnecting: bool,
    #[property]
    events: i32,
    #[property]
    rejoined_old: i32,
    #[property]
    rejoined_new: i32,
    #[property]
    successor: i32,
    #[property]
    became_host: bool,
}

#[ackee::functions]
impl Lifeline {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        use ackee::{ConnectionEvent, TalkMode};
        ctx.voice_set_mode(TalkMode::PushToTalk);
        ctx.voice_set_push_to_talk(true);
        ctx.voice_set_muted(false);
        ctx.voice_mute_player(3, true);
        ctx.voice_set_volume(2, 1.5);
        ctx.voice_set_range(Some(20.0));
        ctx.voice_set_range(None);
        self.talking = ctx.voice_talking(2);
        self.quiet = !ctx.voice_talking(3);
        self.sending = ctx.voice_sending();
        self.reconnecting = ctx.net_reconnecting();
        let events = ctx.connection_events();
        self.events = events.len() as i32;
        for event in events {
            match event {
                ConnectionEvent::Rejoined { old, new } => {
                    self.rejoined_old = old as i32;
                    self.rejoined_new = new as i32;
                }
                ConnectionEvent::HostLeft { successor } => self.successor = successor as i32,
                ConnectionEvent::BecameHost => self.became_host = true,
                ConnectionEvent::Away(_) | ConnectionEvent::Lost => {}
            }
        }
    }
}

impl Behaviour for Lifeline {}

/// Every ABI 1.45 call from gameplay code (Phase 64): synths started, moved, played by
/// parameter and trigger, and stopped. `CppSynthesist` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Synthesist {
    #[property]
    engine: i32,
    #[property]
    missing: bool,
    #[property]
    horn: i32,
    #[property]
    moved: bool,
    #[property]
    revved: bool,
    #[property]
    unknown: bool,
    #[property]
    rpm: f32,
    #[property]
    fired: bool,
    #[property]
    playing: bool,
    #[property]
    stopped: bool,
}

#[ackee::functions]
impl Synthesist {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        let engine = ctx.play_synth("engine.synth.ron", 0.8);
        self.engine = engine.map_or(-1, |s| s.0 as i32);
        self.missing = ctx.play_synth("nope.synth.ron", 1.0).is_none();
        let horn = ctx.play_synth_at("horn.synth.ron", Vec3::new(3.0, 0.0, 1.0), 1.0);
        self.horn = horn.map_or(-1, |s| s.0 as i32);
        self.moved = horn.is_some_and(|h| ctx.set_synth_position(h, Vec3::new(0.0, 0.0, 9.0)));
        let engine = engine.unwrap_or_default();
        self.revved = ctx.set_synth_parameter(engine, "rpm", 2500.0);
        self.unknown = ctx.set_synth_parameter(engine, "load", 1.0);
        self.rpm = ctx.synth_parameter(engine, "rpm").unwrap_or(-1.0);
        self.fired = ctx.fire_synth_trigger(engine, "backfire");
        self.playing = ctx.synth_playing(engine);
        self.stopped = ctx.stop_synth(engine, 0.5);
    }
}

impl Behaviour for Synthesist {}

/// Every ABI 1.46 call from gameplay code (Phase 65): full-body IK's effectors set, pinned and
/// cleared, a joint and the body tuned, and an effector's error read. `CppReacher` in the C++
/// probe does the same.
#[derive(Component, Debug, Default)]
pub struct Reacher {
    #[property]
    reached: bool,
    #[property]
    turned: bool,
    #[property]
    unknown: bool,
    #[property]
    elsewhere: bool,
    #[property]
    pinned: bool,
    #[property]
    cleared: bool,
    #[property]
    stiffened: bool,
    #[property]
    no_joint: bool,
    #[property]
    leaning: bool,
    #[property]
    error: f32,
    #[property]
    unsolved: bool,
}

#[ackee::functions]
impl Reacher {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, hero: Entity) {
        let ledge = Vec3::new(0.5, 1.5, 0.0);
        self.reached = ctx.set_effector(hero, "left_hand", ledge, None, 1.0);
        self.turned = ctx.set_effector(
            hero,
            "head",
            Vec3::new(0.0, 1.75, 0.0),
            Some(Quat::IDENTITY),
            0.5,
        );
        self.unknown = ctx.set_effector(hero, "tail", Vec3::ZERO, None, 1.0);
        let me = ctx.entity();
        self.elsewhere = ctx.set_effector(me, "left_hand", ledge, None, 1.0);
        self.pinned = ctx.pin_effector(hero, "left_foot", 1.0);
        self.cleared = ctx.clear_effector(hero, "head");
        self.stiffened = ctx.set_ik_joint(hero, "spine", 0.5, 30.0);
        self.no_joint = ctx.set_ik_joint(hero, "tail", 0.5, 30.0);
        self.leaning = ctx.set_ik_body(hero, 0.25, 0.75);
        self.error = ctx.effector_error(hero, "left_hand").unwrap_or(-1.0);
        self.unsolved = ctx.effector_error(hero, "head").is_none();
    }
}

impl Behaviour for Reacher {}

/// Every ABI 1.47 call from gameplay code (Phase 66): components required (an engine one by
/// another, and this one by an engine one), observers added for a component added and removed
/// and for an event, one stopped, and an event triggered; `seen`, `heard` and `lost` are what
/// the observers call. `CppObserver` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Observer {
    #[property]
    required: bool,
    #[property]
    chained: bool,
    #[property]
    itself: bool,
    #[property]
    unknown: bool,
    #[property]
    added: bool,
    #[property]
    removed: bool,
    #[property]
    event: bool,
    #[property]
    no_function: bool,
    #[property]
    no_subject: bool,
    #[property]
    elsewhere: bool,
    #[property]
    stopped: bool,
    #[property]
    stale: bool,
    #[property]
    triggered: bool,
    #[property]
    unnamed: bool,
    /// Calls to `seen`, `heard` and `lost`, and the entity the latest was about.
    #[property]
    seen: i32,
    #[property]
    heard: i32,
    #[property]
    lost: i32,
    #[property]
    subject: Entity,
}

#[ackee::functions]
impl Observer {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, hero: Entity) {
        self.required = ctx.require_component("Ward", "Shield");
        self.chained = ctx.require_component("Shield", "Observer");
        self.itself = ctx.require_component("Ward", "Ward");
        self.unknown = ctx.require_component("Ward", "Nothing");
        let me = ctx.entity();
        self.added = ctx
            .observe(me, "Observer", "seen", Observe::Added("Shield"))
            .is_some();
        self.removed = ctx
            .observe(me, "Observer", "lost", Observe::Removed("Shield"))
            .is_some();
        self.event = ctx
            .observe(me, "Observer", "heard", Observe::Event("ping"))
            .is_some();
        self.no_function = ctx
            .observe(me, "Observer", "nothing", Observe::Added("Shield"))
            .is_none();
        self.no_subject = ctx
            .observe(me, "Observer", "seen", Observe::Added("Nothing"))
            .is_none();
        self.elsewhere = ctx
            .observe(hero, "Observer", "seen", Observe::Added("Shield"))
            .is_none();
        let changed = ctx.observe(me, "Observer", "seen", Observe::Changed("Ward"));
        self.stopped = changed.is_some_and(|id| ctx.stop_observing(id));
        self.stale = changed.is_some_and(|id| !ctx.stop_observing(id));
        self.triggered = ctx.trigger_event(hero, "ping");
        self.unnamed = ctx.trigger_event(hero, "");
    }

    #[function]
    fn seen(&mut self, subject: Entity) {
        self.seen += 1;
        self.subject = subject;
    }

    #[function]
    fn heard(&mut self, subject: Entity) {
        self.heard += 1;
        self.subject = subject;
    }

    #[function]
    fn lost(&mut self, subject: Entity) {
        self.lost += 1;
        self.subject = subject;
    }
}

impl Behaviour for Observer {}

/// Every ABI 1.48 call from gameplay code (Phase 67): a walking crowd's agents counted, one
/// added (with a y that is dropped) and one refused, one read, sent somewhere else and removed.
/// `CppCrowder` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Crowder {
    #[property]
    agents: i32,
    #[property]
    arrived: i32,
    #[property]
    added: i32,
    #[property]
    refused: bool,
    /// Agent 3 as it reads.
    #[property]
    x: f32,
    #[property]
    height: f32,
    #[property]
    z: f32,
    #[property]
    pace: f32,
    #[property]
    goal_z: f32,
    #[property]
    there: bool,
    #[property]
    band: i32,
    #[property]
    missing: bool,
    #[property]
    sent: bool,
    #[property]
    removed: bool,
    #[property]
    stale: bool,
}

#[ackee::functions]
impl Crowder {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, crowd: Entity) {
        self.agents = ctx.crowd_agent_count(crowd) as i32;
        self.arrived = ctx.crowd_arrived_count(crowd) as i32;
        self.added = ctx
            .add_crowd_agent(crowd, Vec3::new(0.0, 5.0, -5.0), Vec3::new(20.0, 0.0, 10.0))
            .map_or(-1, |agent| agent as i32);
        let me = ctx.entity();
        self.refused = ctx.add_crowd_agent(me, Vec3::ZERO, Vec3::ZERO).is_none();
        let agent = ctx.crowd_agent(crowd, 3).unwrap_or_default();
        self.x = agent.position.x;
        self.height = agent.position.y;
        self.z = agent.position.z;
        self.pace = agent.velocity.x;
        self.goal_z = agent.goal.z;
        self.there = agent.arrived;
        self.band = agent.band as i32;
        self.missing = ctx.crowd_agent(crowd, 30).is_none();
        self.sent = ctx.set_crowd_agent_goal(crowd, 3, Vec3::new(-20.0, 1.0, 10.0));
        self.removed = ctx.remove_crowd_agent(crowd, 3);
        self.stale = !ctx.remove_crowd_agent(crowd, 30);
    }
}

impl Behaviour for Crowder {}

/// Every ABI 1.44 call from gameplay code (Phase 63): a crowd's members read, placed, added
/// and played, and a post effect's parameter. `CppCrowded` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Crowded {
    #[property]
    members: i32,
    #[property]
    clip: i32,
    #[property]
    speed: f32,
    #[property]
    placed: bool,
    #[property]
    added: i32,
    #[property]
    played: bool,
    #[property]
    strength: f32,
    #[property]
    tuned: bool,
    #[property]
    missing: bool,
    #[property]
    disabled: bool,
}

#[ackee::functions]
impl Crowded {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, crowd: Entity) {
        self.members = ctx.crowd_member_count(crowd) as i32;
        let member = ctx.crowd_member(crowd, 4).unwrap_or_default();
        self.clip = member.clip as i32;
        self.speed = member.speed;
        let walker = ackee::CrowdMember {
            clip: 2,
            speed: 0.5,
            ..member
        };
        self.placed = ctx.set_crowd_member(crowd, 3, walker);
        let newcomer = ackee::CrowdMember {
            position: Vec3::new(4.0, 0.0, 0.0),
            ..walker
        };
        self.added = ctx
            .add_crowd_member(crowd, newcomer)
            .map_or(-1, |i| i as i32);
        self.played = ctx.play_crowd_clip(crowd, 5, "wave", 0.5, 2.0);
        self.strength = ctx
            .post_effect_parameter("vignette", "strength")
            .map_or(-1.0, |v| v[0]);
        self.tuned = ctx.set_post_effect_parameter("vignette", "strength", [0.7, 0.0, 0.0, 1.0]);
        self.missing = ctx.post_effect_parameter("grain", "amount").is_none();
        self.disabled = ctx.enable_post_effect("vignette", false);
    }
}

impl Behaviour for Crowded {}

/// Every ABI 1.43 call from gameplay code (Phase 62): blows, a destructible's state and hash,
/// and soft bodies. `CppRubble` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Rubble {
    #[property]
    area: i32,
    #[property]
    hit: i32,
    #[property]
    shattered: i32,
    #[property]
    pieces_off: i32,
    #[property]
    hash_low: i32,
    #[property]
    pushed: bool,
    #[property]
    volume: f32,
    #[property]
    softened: bool,
}

#[ackee::functions]
impl Rubble {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, wall: Entity, jelly: Entity) {
        self.area = ctx.destruction_damage_at(Vec3::new(0.0, 2.0, 0.0), 1.5, 400.0) as i32;
        self.hit = ctx.destructible_damage(wall, Vec3::ZERO, 1.0, 50.0) as i32;
        self.shattered = ctx.destructible_shatter(wall) as i32;
        self.pieces_off = ctx
            .destructible_state(wall)
            .map_or(-1, |s| s.pieces_off as i32);
        self.hash_low = ctx.destructible_hash(wall) as u32 as i32;
        self.pushed = ctx.soft_body_impulse(jelly, Vec3::ZERO, 0.5, Vec3::new(0.0, 9.0, 0.0));
        self.volume = ctx.soft_body_volume(jelly).unwrap_or(-1.0);
        self.softened = ctx.soft_body_set_compliance(jelly, 0.01, 0.0);
    }
}

impl Behaviour for Rubble {}

/// A text field's editing (Phase 70d) through a scripted session: typing, a word selected
/// and copied, typing over it, pasting, undo and redo, cutting everything and pasting it back,
/// and an IME composing Japanese in place before it commits, then Delete and Backspace. Each
/// frame logs the text, the caret and the selection's other end, the clipboard, whether it
/// copied and changed, and where the IME's window goes. `CppTypist` in the C++ probe runs the
/// same session; the logs and the draws must match.
#[derive(Component, Debug, Default)]
pub struct Typist {
    #[property]
    log: AString,
}

#[ackee::functions]
impl Typist {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        use ackee::widgets::{Composition, WidgetInput, Widgets};
        use ackee::{Rect, Vec2};
        let mut ui = Widgets::default();
        let mut text = String::new();
        let field = Some(Vec2::new(300.0, 38.0));
        let frame = |edit: fn(&mut WidgetInput)| {
            let mut input = WidgetInput {
                mouse: field,
                ..Default::default()
            };
            edit(&mut input);
            input
        };
        let script = [
            frame(|i| {
                i.click = true;
                i.held = true;
                i.typed = "hello world".into();
            }),
            frame(|i| {
                i.left = true;
                i.word = true;
                i.select = true;
            }),
            frame(|i| i.copy = true),
            frame(|i| i.typed = "there".into()),
            frame(|i| i.home = true),
            frame(|i| i.paste = true),
            frame(|i| i.undo = true),
            frame(|i| i.undo = true),
            frame(|i| i.redo = true),
            frame(|i| {
                i.select_all = true;
                i.cut = true;
            }),
            frame(|i| i.paste = true),
            frame(|i| {
                i.composing = Some(Composition {
                    text: "\u{306B}\u{307B}".into(),
                    caret: 6,
                });
            }),
            frame(|i| {
                i.composing = Some(Composition {
                    text: "\u{65E5}\u{672C}".into(),
                    caret: 3,
                });
            }),
            frame(|i| i.typed = "\u{65E5}\u{672C}".into()),
            frame(|i| i.left = true),
            frame(|i| i.delete = true),
            frame(|i| i.erase = true),
            frame(|i| {
                i.right = true;
                i.select = true;
            }),
        ];
        let mut log = String::new();
        for (number, input) in script.into_iter().enumerate() {
            ui.begin_with(input, false);
            let changed = ui.text_field(
                ctx,
                Rect::new(40.0, 20.0, 400.0, 36.0),
                "Name",
                &mut text,
                24,
            );
            let ime = ui
                .ime_area
                .map_or(-1, |area| (area.x * 100.0).round() as i32);
            log += &format!(
                "{number}:{text}|{}|{}|{}|{}|{}|{ime};",
                ui.edit.caret,
                ui.edit.anchor,
                ui.clipboard,
                i32::from(ui.copied),
                i32::from(changed),
            );
        }
        self.log = AString::from(log.as_str());
    }
}

impl Behaviour for Typist {}

/// The widget kit (Phase 59f) through a scripted run: every widget, driven by the same 18
/// frames of input, logging what each did. `CppMenus` in the C++ probe runs the same script;
/// the log and the draws must match.
#[derive(Component, Debug, Default)]
pub struct Menus {
    #[property]
    log: AString,
}

#[ackee::functions]
impl Menus {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        use ackee::widgets::{WidgetInput, Widgets};
        use ackee::{Rect, Vec2};
        let mut ui = Widgets::default();
        let (mut subtitles, mut difficulty, mut volume) = (false, 0i32, 0.5f32);
        let (mut picked, mut first, mut tab) = (0usize, 0usize, 0usize);
        let mut name = String::new();
        let mut waiting = false;
        let items = ["Ash", "Birch", "Cedar", "Dogwood", "Elm"];
        let slider = Some(Vec2::new(305.0, 197.0));
        let list = Some(Vec2::new(100.0, 240.0));
        let field = Some(Vec2::new(300.0, 318.0));
        let script = [
            WidgetInput::default(),
            WidgetInput {
                down: true,
                ..Default::default()
            },
            WidgetInput {
                accept: true,
                ..Default::default()
            },
            WidgetInput {
                down: true,
                right: true,
                ..Default::default()
            },
            WidgetInput {
                down: true,
                right: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: slider,
                click: true,
                held: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: slider,
                down: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: slider,
                down: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: slider,
                down: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: slider,
                accept: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: list,
                wheel: 1.0,
                ..Default::default()
            },
            WidgetInput {
                mouse: list,
                next_tab: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                click: true,
                held: true,
                typed: "Ada".into(),
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                erase: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                down: true,
                accept: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                back: true,
                accept: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                down: true,
                ..Default::default()
            },
            WidgetInput {
                mouse: field,
                up: true,
                ..Default::default()
            },
        ];
        let mut log = String::new();
        for (frame, input) in script.into_iter().enumerate() {
            let back = ui.begin_with(input, waiting);
            let mut line = format!("{frame}:");
            if back {
                line += " back";
                waiting = false;
            }
            ui.panel(ctx, Rect::new(20.0, 10.0, 440.0, 420.0));
            if let Some(t) = ui.tabs(
                ctx,
                Rect::new(40.0, 20.0, 400.0, 30.0),
                &["Game", "Audio"],
                tab,
            ) {
                tab = t;
                line += &format!(" tab={t}");
            }
            if ui.button(ctx, Rect::new(40.0, 60.0, 400.0, 36.0), "Play", true) {
                line += " play";
            }
            if let Some(on) = ui.toggle(
                ctx,
                Rect::new(40.0, 100.0, 400.0, 36.0),
                "Subtitles",
                subtitles,
            ) {
                subtitles = on;
                line += &format!(" sub={}", i32::from(on));
            }
            let levels = ["Easy", "Normal", "Hard"];
            let step = ui.cycle(
                ctx,
                Rect::new(40.0, 140.0, 400.0, 36.0),
                "Difficulty",
                levels[difficulty as usize],
                true,
            );
            if step != 0 {
                difficulty = (difficulty + step).rem_euclid(3);
                line += &format!(" diff={difficulty}");
            }
            let percent = format!("{}%", (volume * 100.0).round() as i32);
            if let Some(v) = ui.slider(
                ctx,
                Rect::new(40.0, 180.0, 400.0, 36.0),
                "Volume",
                volume,
                &percent,
            ) {
                volume = v;
                line += &format!(" vol={}", (v * 1000.0).round() as i32);
            }
            if let Some(i) = ui.list(
                ctx,
                Rect::new(40.0, 220.0, 400.0, 72.0),
                &items,
                picked,
                &mut first,
            ) {
                picked = i;
                line += &format!(" pick={i}");
            }
            if ui.text_field(
                ctx,
                Rect::new(40.0, 300.0, 400.0, 36.0),
                "Name",
                &mut name,
                8,
            ) {
                line += &format!(" name={name}");
            }
            if ui.rebind(
                ctx,
                Rect::new(40.0, 340.0, 400.0, 36.0),
                "Jump",
                "Space",
                waiting,
            ) {
                waiting = true;
                line += " rebind";
            }
            if ui.button(ctx, Rect::new(40.0, 380.0, 400.0, 36.0), "Locked", false) {
                line += " locked";
            }
            line += &format!(" focus={} first={first}", ui.focus);
            if ui.clicked {
                line += " c";
            }
            if ui.hovered {
                line += " h";
            }
            log += &line;
            log += ";";
        }
        self.log = AString::from(log.as_str());
    }
}

impl Behaviour for Menus {}

/// Every ABI 1.40 call from gameplay code (Phase 59): the new draws to the screen and to the
/// entity's world canvas, strings in the run's locale with a plural, the locale, a caption and
/// a world canvas hit. `CppPlacard` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Placard {
    #[property]
    coins: AString,
    #[property]
    greeting: AString,
    #[property]
    missing: AString,
    #[property]
    locale: AString,
    #[property]
    captioned: bool,
    #[property]
    on_canvas: bool,
    #[property]
    on_nothing: bool,
    #[property]
    hit: bool,
}

#[ackee::functions]
impl Placard {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        use ackee::{Align, Color, Font, Rect, Vec2};
        let me = ctx.entity();
        let r = Rect::new(10.0, 10.0, 100.0, 40.0);
        ctx.ui_rounded_rect(r, 8.0, Color::WHITE);
        ctx.ui_border(r, 2.0, 8.0, Color::BLACK);
        ctx.ui_linear_gradient(r, 0.0, Color::WHITE, Color::BLACK);
        ctx.ui_radial_gradient(r, Color::WHITE, Color::BLACK);
        ctx.ui_nine_slice(
            r,
            "ui/panel.png",
            Rect::new(0.25, 0.25, 0.25, 0.25),
            Rect::new(8.0, 8.0, 8.0, 8.0),
            Color::WHITE,
        );
        ctx.ui_quad(
            Vec2::new(60.0, 30.0),
            Vec2::new(20.0, 20.0),
            0.5,
            Color::WHITE,
            None,
        );
        ctx.ui_rich_text(
            Vec2::new(10.0, 60.0),
            20.0,
            "[b]Go[/b] [color=#ff0000]now[/color]",
            Color::WHITE,
            Align::Left,
            Font::DEFAULT,
            Font::DEFAULT,
        );
        self.coins = AString::from(ctx.text_count("hud.coins", 1).as_str());
        self.greeting = AString::from(ctx.text("hud.greet", &[("name", "Ada")]).as_str());
        self.missing = AString::from(ctx.text("no.such.key", &[]).as_str());
        self.locale = AString::from(ctx.locale().as_str());
        self.captioned = ctx.show_caption("ada", "line.hello", 2.0);
        self.on_canvas = ctx.ui_on_world(me, |ctx| ctx.ui_rounded_rect(r, 4.0, Color::WHITE));
        let floor = ctx.find_entity("floor");
        self.on_nothing = floor.is_some_and(|floor| ctx.ui_world_target(Some(floor)));
        self.hit = ctx.ui_world_hit(me).is_some();
    }
}

impl Behaviour for Placard {}

/// Every ABI 1.39 call from gameplay code (Phase 58): a 2D body's velocity and impulse, a ray
/// in the plane, a character move, tiles read, set and painted, a skeleton's clip and a 2D
/// light. `CppPlateau` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct Plateau {
    #[property]
    found: bool,
    #[property]
    speed: f32,
    #[property]
    pushed: bool,
    #[property]
    hit_distance: f32,
    #[property]
    hit_other: bool,
    #[property]
    moved: bool,
    #[property]
    tile: i32,
    #[property]
    empty: bool,
    #[property]
    tile_set: bool,
    #[property]
    terrain: i32,
    #[property]
    played: bool,
    #[property]
    lit: bool,
}

#[ackee::functions]
impl Plateau {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        self.found = ctx.body2d_velocity(me).is_some();
        ctx.set_body2d_velocity(me, ackee::Vec2::new(3.0, 0.0), 0.0);
        self.speed = ctx.body2d_velocity(me).map_or(0.0, |(v, _)| v.x);
        self.pushed = ctx.body2d_impulse(me, ackee::Vec2::new(0.0, 1.0));
        let hit = ctx.raycast_2d(
            ackee::Vec2::new(5.0, 10.0),
            ackee::Vec2::new(0.0, -1.0),
            50.0,
            Some(me),
        );
        self.hit_distance = hit.map_or(-1.0, |h| h.distance);
        self.hit_other = hit.is_some_and(|h| h.entity != me);
        self.moved = ctx.move_character_2d(me, ackee::Vec2::new(1.0, 0.0)).moved;
        self.tile = ctx.tile(me, "ground", 0, 0).map_or(-1, |t| t as i32);
        self.empty = ctx.tile(me, "ground", 9, 9).is_none();
        self.tile_set = ctx.set_tile(me, "ground", 1, 0, Some(2));
        ctx.paint_terrain(me, "ground", "water", 5, 5);
        self.terrain = ctx.tile(me, "ground", 5, 5).map_or(-1, |t| t as i32);
        self.played = ctx.play_skeleton_2d(me, "walk");
        self.lit = ctx.set_light_2d(me, ackee::Vec3::new(1.0, 0.5, 0.0), 2.0, 7.0);
    }
}

impl Behaviour for Plateau {}

/// Every ABI 1.49 call from gameplay code: host migration, the store's reason, a save deleted,
/// the sky's image and night, the equalisers, the lens drops, an action's bindings read and set,
/// a widget for a screen reader, a world canvas's depth test, a crowd's bands, an impostor set
/// and cleared, and an entity's particles. `CppFollowUp` in the C++ probe does the same.
#[derive(Component, Debug, Default)]
pub struct FollowUp {
    #[property]
    migration_took: bool,
    #[property]
    migration_on: bool,
    #[property]
    reason_length: i32,
    #[property]
    deleted: bool,
    #[property]
    deleted_again: bool,
    #[property]
    bus_eq: bool,
    #[property]
    sound_eq: bool,
    #[property]
    silent_eq: bool,
    #[property]
    lens_before: bool,
    #[property]
    lens_after: bool,
    #[property]
    bindings_before: i32,
    #[property]
    first_is_space: bool,
    #[property]
    bound: bool,
    #[property]
    bindings_after: i32,
    #[property]
    axis_threshold: f32,
    #[property]
    other_key_refused: bool,
    #[property]
    depth_set: bool,
    #[property]
    no_canvas: bool,
    #[property]
    near_band: f32,
    #[property]
    mid: f32,
    #[property]
    cull: f32,
    #[property]
    bands_set: bool,
    #[property]
    bands_refused: bool,
    #[property]
    impostor_set: bool,
    #[property]
    impostor_cleared: bool,
    #[property]
    particles: i32,
    #[property]
    hash_matches: bool,
}

#[ackee::functions]
impl FollowUp {
    #[function]
    fn play(&mut self, ctx: &mut Context<'_>, crowd: Entity, canvas: Entity) {
        self.migration_took = ctx.net_set_host_migration(true);
        self.migration_on = ctx.net_host_migration();
        self.reason_length = ctx
            .platform_services_reason()
            .map_or(-1, |reason| reason.len() as i32);
        self.deleted = ctx.delete_save("slot1");
        self.deleted_again = ctx.delete_save("slot1");
        ctx.sky_image_weight(0.25);
        ctx.sky_night(2.0, true);
        self.bus_eq = ctx.set_bus_eq(Bus::Music, EqBand::Peak, 3000.0, -6.0, 1.4, 0.5);
        self.sound_eq = ctx.set_sound_eq(Sound(7), EqBand::HighShelf, 8000.0, 3.0, 0.7, 0.0);
        self.silent_eq = ctx.set_sound_eq(Sound(0), EqBand::LowShelf, 100.0, 0.0, 1.0, 0.0);
        self.lens_before = ctx.lens_drops();
        ctx.set_lens_drops(false);
        self.lens_after = ctx.lens_drops();
        let before = ctx.input_bindings("", "Jump");
        self.bindings_before = before.len() as i32;
        self.first_is_space = before.first() == Some(&InputBinding::Key(Key::Space));
        self.bound = ctx.set_input_bindings(
            "",
            "Jump",
            &[
                InputBinding::Key(Key::Up),
                InputBinding::PadAxis {
                    axis: PadAxis::LeftY,
                    negative: true,
                    threshold: 0.25,
                },
            ],
        );
        let after = ctx.input_bindings("", "Jump");
        self.bindings_after = after.len() as i32;
        self.axis_threshold = match after.get(1) {
            Some(InputBinding::PadAxis { threshold, .. }) => *threshold,
            _ => -1.0,
        };
        self.other_key_refused = !ctx.set_input_bindings("", "Jump", &[InputBinding::OtherKey]);
        ctx.ui_accessible(AccessRole::Slider, "Volume: 80%", true);
        self.depth_set = ctx.set_world_canvas_depth_test(canvas, true);
        let me = ctx.entity();
        self.no_canvas = !ctx.set_world_canvas_depth_test(me, true);
        let bands = ctx.crowd_bands(crowd).unwrap_or_default();
        self.near_band = bands.near_distance;
        self.mid = bands.mid_distance;
        self.cull = bands.cull_distance;
        self.bands_set = ctx.set_crowd_bands(
            crowd,
            CrowdBands {
                near_distance: 10.0,
                mid_distance: 40.0,
                cull_distance: 0.0,
            },
        );
        self.bands_refused = !ctx.set_crowd_bands(
            crowd,
            CrowdBands {
                near_distance: 50.0,
                mid_distance: 40.0,
                cull_distance: 0.0,
            },
        );
        self.impostor_set = ctx.set_impostor(crowd, Impostor::default());
        self.impostor_cleared = ctx.clear_impostor(crowd);
        self.particles = ctx.particle_count(crowd) as i32;
        self.hash_matches = ctx.particle_state_hash(crowd) == 0x1234_5678_9abc_def0;
    }
}

impl Behaviour for FollowUp {}

/// ABI 1.49 (Phase 66a): a component that says in the module what it requires -- another of this
/// module's components by its type, and an engine component by its name. Variant `b` drops the
/// engine component, for a hot reload to read again. `CppPatient` does the same.
#[derive(Component, Debug, Default)]
#[cfg_attr(not(probe_variant_b), require(Medic, "Shield"))]
#[cfg_attr(probe_variant_b, require(Medic))]
pub struct Patient {
    #[property]
    ticks: i32,
}

impl Behaviour for Patient {}

/// What a [`Patient`] brings with it.
#[derive(Component, Debug, Default)]
pub struct Medic {
    #[property]
    visits: i32,
}

impl Behaviour for Medic {}

/// ABI 1.49: a requirement on a component of a module loaded later (`later.Wanted`), pending
/// until that module loads. `CppWaiter` does the same.
#[derive(Component, Debug, Default)]
#[require("later.Wanted")]
pub struct Waiter {
    #[property]
    ticks: i32,
}

impl Behaviour for Waiter {}

/// Phase 80a: hears a character's notify states through the event calls ABI 1.14 already has,
/// a fixed tick at a time. `CppNotifier` does exactly the same, so the two write the same log on
/// the same ticks.
#[derive(Component, Debug, Default)]
pub struct Notifier {
    /// Ticks `listen` has run.
    #[property]
    ticks: i32,
    /// Every beginning and end heard, as `tick name;`.
    #[property]
    log: AString,
    /// Ticks heard inside a window, over every window.
    #[property]
    inside: i32,
    /// Windows open now: beginnings less ends.
    #[property]
    open: i32,
}

#[ackee::functions]
impl Notifier {
    /// Reads this tick's events: beginnings and ends into the log, ticks counted.
    #[function]
    fn listen(&mut self, ctx: &mut Context<'_>) {
        self.ticks += 1;
        let me = ctx.entity();
        let mut log = self.log.as_str().to_owned();
        for event in ctx.animation_events(me) {
            if event.name.ends_with(":tick") {
                self.inside += 1;
                continue;
            }
            if event.name.ends_with(":begin") {
                self.open += 1;
            } else if event.name.ends_with(":end") {
                self.open -= 1;
            } else {
                continue;
            }
            log.push_str(&format!("{} {};", self.ticks, event.name));
        }
        self.log.set(&log);
    }
}

impl Behaviour for Notifier {}

/// UI layouts (Phase 82): a layout laid out at a screen size after some seconds of its
/// animations, a scripted run of a layout's widgets, and a scripted stack of screens.
/// `CppLayouts` in the C++ probe does the same; the rectangles must match the engine's
/// (`ackee_scene::ui_layout`) to the bit, and the logs and draws must match each other.
#[derive(Component, Debug, Default)]
pub struct Layouts {
    #[property]
    rects: AString,
    #[property]
    log: AString,
}

/// The rectangles as the layout tests compare them: each node's number and copy, its
/// rectangle's and clip's bits, and its opacity's.
fn describe_placed(placed: &[ackee::layout::Placed]) -> String {
    let mut out = String::new();
    for p in placed {
        out += &format!(
            "{}.{}:{:08x},{:08x},{:08x},{:08x}",
            p.node,
            p.copy,
            p.rect[0].to_bits(),
            p.rect[1].to_bits(),
            p.rect[2].to_bits(),
            p.rect[3].to_bits()
        );
        if let Some(c) = p.clip {
            out += &format!(
                "/{:08x},{:08x},{:08x},{:08x}",
                c[0].to_bits(),
                c[1].to_bits(),
                c[2].to_bits(),
                c[3].to_bits()
            );
        }
        out += &format!("@{:08x};", p.opacity.to_bits());
    }
    out
}

/// The values, as the scripted runs log them.
fn describe_values(values: &ackee::layout::Values) -> String {
    values
        .iter()
        .map(|(k, v)| format!("{k}={}", ackee::layout::format_value(v, "")))
        .collect::<Vec<_>>()
        .join(",")
}

/// The middle of a node, laid out on the screen.
fn centre_of(ui: &ackee::layout::Ui, screen: Vec2, id: &str) -> Option<Vec2> {
    let node = ui.layout.find(id)?;
    let placed = ui.lay_out(screen);
    let p = placed.iter().find(|p| p.node == node)?;
    let half_w = p.rect[2] * 0.5;
    let half_h = p.rect[3] * 0.5;
    Some(Vec2::new(p.rect[0] + half_w, p.rect[1] + half_h))
}

#[ackee::functions]
impl Layouts {
    /// Lays `source` out on a screen `width` by `height` UI units with a safe area 3% in from
    /// the sides and 4% from the top and bottom, after going to its `open` state (if it has
    /// one), starting every animation in name order and moving on `seconds` in sixtieths.
    #[function]
    fn lay_out(
        &mut self,
        _ctx: &mut Context<'_>,
        source: &str,
        width: f32,
        height: f32,
        seconds: f32,
    ) {
        use ackee::layout::{Animator, Frame, Layout};
        let layout = match Layout::parse(source) {
            Ok(layout) => layout,
            Err(error) => {
                self.rects = AString::from(format!("error: {error}").as_str());
                return;
            }
        };
        let mut animator = Animator::default();
        if layout.states.contains_key("open") {
            animator.go_to(&layout, "open");
        }
        for name in layout.animations.keys() {
            animator.play(&layout, name);
        }
        let steps = (seconds * 60.0).round() as i32;
        for _ in 0..steps {
            animator.update(1.0 / 60.0);
        }
        let frame = Frame {
            screen: [width, height],
            safe: [width * 0.03, height * 0.04, width * 0.03, height * 0.04],
        };
        let placed = ackee::layout::lay_out(&layout, &frame, &layout.preview, &animator);
        self.rects = AString::from(describe_placed(&placed).as_str());
    }

    /// Twelve frames of scripted input on `source`'s widgets, starting from its preview
    /// values: what fired, where the focus is and the values, frame by frame.
    #[function]
    fn draw(&mut self, ctx: &mut Context<'_>, source: &str) {
        use ackee::layout::Ui;
        use ackee::widgets::WidgetInput;
        let mut ui = match Ui::parse(source) {
            Ok(ui) => ui,
            Err(error) => {
                self.log = AString::from(format!("error: {error}").as_str());
                return;
            }
        };
        ui.values = ui.layout.preview.clone();
        let screen = ctx.ui_screen_size();
        let mut log = String::new();
        for frame in 0..12 {
            let mut input = WidgetInput::default();
            match frame {
                1 | 5 => input.down = true,
                2 | 7 => input.accept = true,
                3 | 6 => input.right = true,
                4 => {
                    input.mouse = centre_of(&ui, screen, "play");
                    input.click = true;
                    input.held = true;
                }
                8 => {
                    input.mouse = centre_of(&ui, screen, "scroll");
                    input.wheel = -1.0;
                }
                9 => {
                    input.mouse = centre_of(&ui, screen, "name");
                    input.click = true;
                    input.held = true;
                    input.typed = "Ada".into();
                }
                10 => {
                    input.mouse = centre_of(&ui, screen, "name");
                    input.erase = true;
                }
                11 => input.back = true,
                _ => {}
            }
            if frame == 7 {
                ui.theme = "contrast".into();
            }
            ui.update(1.0 / 60.0);
            let back = ui.draw_with(ctx, input);
            log += &format!(
                "{frame}:{}|focus={}|{}{};",
                ui.events().join(","),
                ui.widgets.focus,
                describe_values(&ui.values),
                if back { "|back" } else { "" }
            );
        }
        self.log = AString::from(log.as_str());
    }

    /// A scripted stack of screens: a menu that opens options and, on quit, a modal
    /// confirmation. Frame by frame, the stack, what fired on the top screen and what closed.
    #[function]
    fn screens(&mut self, ctx: &mut Context<'_>, menu: &str, options: &str, confirm: &str) {
        use ackee::layout::{Screens, Ui};
        use ackee::widgets::WidgetInput;
        let parse = |text: &str| Ui::parse(text).ok();
        let (Some(menu_ui), Some(_), Some(_)) = (parse(menu), parse(options), parse(confirm))
        else {
            self.log = AString::from("error: a screen's layout");
            return;
        };
        let screen = ctx.ui_screen_size();
        let mut screens = Screens::default();
        screens.push(ctx, "menu", menu_ui);
        let mut log = String::new();
        for frame in 0..12 {
            let mut input = WidgetInput::default();
            match frame {
                1 => {
                    input.mouse = screens
                        .top()
                        .and_then(|top| centre_of(&top.ui, screen, "options"));
                    input.click = true;
                    input.held = true;
                }
                2 | 9 => input.down = true,
                3 => {
                    // Where the menu's quit button is, under the options: the menu must not
                    // hear it.
                    input.mouse = screens
                        .get_mut("menu")
                        .and_then(|menu| centre_of(&menu.ui, screen, "quit"));
                    input.click = true;
                    input.held = true;
                }
                4 | 11 => input.back = true,
                5 | 7 => {
                    input.mouse = screens
                        .top()
                        .and_then(|top| centre_of(&top.ui, screen, "quit"));
                    input.click = true;
                    input.held = true;
                }
                6 | 10 => input.accept = true,
                _ => {}
            }
            let closed = screens.draw_with(ctx, input);
            let fired = screens
                .top()
                .map(|top| top.ui.events().join(","))
                .unwrap_or_default();
            log += &format!(
                "{frame}:{}|{fired}|{}",
                screens.names().join(">"),
                closed.as_deref().unwrap_or("-")
            );
            // The game's side: what the menus' buttons do.
            let has = |id: &str| fired.split(',').any(|f| f == id);
            if has("options") {
                screens.push(ctx, "options", parse(options).expect("parsed above"));
            }
            if has("quit") {
                screens.push(ctx, "confirm", parse(confirm).expect("parsed above"));
            }
            if has("no") || has("yes") {
                screens.pop(ctx);
                if has("yes") {
                    log += "|quit";
                }
            }
            log += ";";
        }
        self.log = AString::from(log.as_str());
    }
}

impl Behaviour for Layouts {}
