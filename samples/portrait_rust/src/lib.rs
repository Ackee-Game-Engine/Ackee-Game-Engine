//! The portrait sample in Rust. `samples/portrait_cpp` implements the same seven components in
//! C++20; both run the shared scene in `samples/portrait_assets` and render identically.
//!
//! Ada is a character built in the creator and baked into the repository, and the sample is
//! everything Phase 20 can do to her at once: a facial performance on her face, a look-at that
//! keeps her eyes on the lens, a wardrobe that changes what she is wearing, a stroll up the
//! lawn with her feet on the ground, and a knockdown she gets up from. Every one of them is one
//! call of the ABI 1.14 character surface, and every one of them leaves a number in the report,
//! so C++ and Rust can be held to the same run rather than to the same screenshot alone.
//!
//! Nothing here rotates a vector by a quaternion: the Rust SDK and the C++ SDK do not agree on
//! that arithmetic to the bit, so every direction in this file comes out of a sine and a
//! cosine, and the one place a rotation is built is `looking_at`, which both SDKs share. That
//! matters most for the fan, whose direction is the world's wind and so reaches the cloth and
//! hair solvers, whose particle hashes are in the report.

use ackee::prelude::*;

/// Where the camera sits: metres from Ada, how high, and the height it looks at. She stands
/// 1.79 m tall with her sliders on, so the lens is a little under her eyes and the frame is a
/// head and shoulders with the backdrop behind it.
const RADIUS: f32 = 2.45;
const HEIGHT: f32 = 1.575;
const TARGET_HEIGHT: f32 = 1.545;
/// The arc the camera swings through, in degrees either side of straight in front, and how
/// long one swing takes. It is an arc rather than a turntable because the backdrop is a
/// backdrop: past sixty degrees there is nothing behind her to photograph.
const SWEEP: f32 = 30.0;
const SWEEP_SECONDS: f32 = 22.0;

/// How fast the stroll carries Ada, in metres a second. The base's walk cycle is one second
/// long and covers 1.10 m, so moving her at anything else would slide her feet however good
/// the foot placement is.
const STROLL_SPEED: f32 = 1.10;
/// Where the stroll stops, in metres along Z: half way up the slope.
const STROLL_END: f32 = -6.5;

/// The performance, and when it starts on its own if nobody presses anything.
const PERFORMANCE: &str = "hello.facecap.ron";
const PERFORMANCE_SECONDS: f32 = 6.0;
const PERFORMANCE_START: f32 = 1.2;

/// The outfits `Wardrobe` cycles: the two `KHR_materials_variants` the generator adds to the
/// baked model over the dress.
const OUTFITS: [&str; 2] = ["Ivory", "Indigo"];

/// The knockdown: how long she lies there, how long the get-up blend takes, and how long the
/// get-up clip runs after it.
const DOWN_SECONDS: f32 = 1.6;
const GET_UP_SECONDS: f32 = 1.0;
const GET_UP_CLIP_SECONDS: f32 = 1.5;

/// The fan: which way it blows in degrees about Y from +Z, how hard in metres a second, and how
/// long the wind takes to rise or fall when it is switched.
const FAN_FACING: f32 = -12.8;
const FAN_SPEED: f32 = 2.25;
const FAN_EASE_SECONDS: f32 = 1.2;
/// When she reaches out (Phase 65), how long she holds it and how long she takes to get there
/// and back, in seconds.
const REACH_START: f32 = 3.0;
const REACH_HOLD: f32 = 1.4;
const REACH_EASE: f32 = 0.6;
/// Where her right hand goes, from where she stands: in front of her and a little out.
const REACH_OFFSET: Vec3 = Vec3::new(-0.3, 1.0, 0.42);

/// The character's name in the scene, which is how the components find each other's entities.
const ADA: &str = "Ada";
const CAMERA: &str = "Camera";

/// A name as a number, so that a state machine's state can go in a report of `f64`s.
///
/// FNV-1a over the bytes, which is four lines in either language and gives the same number in
/// both. The test checks the states it expects against this function rather than against a
/// constant, so a renamed state is a failing test and not a silent zero.
pub fn hashed(name: &str) -> f64 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in name.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    f64::from(hash)
}

/// Smoothstep, the easing every component here uses.
fn eased(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The camera: an arc in front of Ada, following her as she walks up the lawn.
///
/// Its angle is a function of the elapsed time rather than something accumulated, so a replay
/// puts the lens in the same place on every run, and the arc is a sine rather than a turntable
/// so the backdrop stays behind her.
#[derive(Component, Debug)]
pub struct PortraitCamera {
    #[property]
    radius: f32,
    #[property]
    height: f32,
    #[property]
    target_height: f32,
    /// Degrees either side of straight in front, and the seconds one swing takes.
    #[property]
    sweep: f32,
    #[property]
    sweep_seconds: f32,
    /// Where the arc starts, in degrees; 0 is straight in front of her.
    #[property]
    start_degrees: f32,
    /// Where the lens is now, in degrees, for the report.
    #[property]
    orbit: f32,
}

impl Default for PortraitCamera {
    fn default() -> Self {
        Self {
            radius: RADIUS,
            height: HEIGHT,
            target_height: TARGET_HEIGHT,
            sweep: SWEEP,
            sweep_seconds: SWEEP_SECONDS,
            start_degrees: 8.0,
            orbit: 0.0,
        }
    }
}

impl Behaviour for PortraitCamera {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let elapsed = ctx.elapsed() as f32;
        let phase = elapsed / self.sweep_seconds.max(0.01) * std::f32::consts::TAU;
        self.orbit = self.start_degrees + self.sweep * phase.sin();

        let stage = ctx
            .find_entity(ADA)
            .and_then(|ada| ctx.transform_of(ada))
            .map_or(Vec3::ZERO, |transform| transform.translation);
        let angle = self.orbit.to_radians();
        // Straight in front of her is -Z, which is the way a character faces.
        let position = Vec3::new(
            stage.x + angle.sin() * self.radius,
            stage.y + self.height,
            stage.z - angle.cos() * self.radius,
        );
        let target = Vec3::new(stage.x, stage.y + self.target_height, stage.z);
        let camera = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(target, Vec3::Y);
        ctx.set_transform(&camera);
        ctx.set_global("orbit", f64::from(self.orbit));
    }
}

/// The facial performance: `hello.facecap.ron` on Ada's face.
///
/// It starts by itself a moment into the scene and again whenever Space is pressed, and X stops
/// it — which drops the face back to the blinking the engine does on its own, rather than to a
/// mask. How far through it is goes into the report, because a performance is the one thing
/// here with no position to compare.
#[derive(Component, Debug)]
pub struct Performance {
    #[property]
    seconds: f32,
    /// When it starts on its own, in seconds from the top of the scene.
    #[property]
    start_at: f32,
    /// How far into the performance it is; negative while nothing is playing.
    #[property]
    at: f32,
    #[property]
    started: bool,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            seconds: PERFORMANCE_SECONDS,
            start_at: PERFORMANCE_START,
            at: -1.0,
            started: false,
        }
    }
}

impl Performance {
    fn play(&mut self, ctx: &mut Context<'_>) {
        let me = ctx.entity();
        ctx.play_face_performance(me, PERFORMANCE, false);
        self.at = 0.0;
    }
}

impl Behaviour for Performance {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !self.started && ctx.elapsed() as f32 >= self.start_at {
            self.started = true;
            self.play(ctx);
        }
        if ctx.action_pressed("Speak") {
            self.play(ctx);
        }
        if ctx.action_pressed("Hush") {
            let me = ctx.entity();
            ctx.stop_face(me);
            self.at = -1.0;
        }
        if self.at >= 0.0 {
            self.at += dt;
            if self.at > self.seconds {
                self.at = -1.0;
            }
        }
        ctx.set_global("face", f64::from(self.at.max(0.0)));
        ctx.set_global("speaking", f64::from(u8::from(self.at >= 0.0)));
    }
}

/// The look-at: Ada's head and both eye chains on the lens, within the limits her rig sets.
///
/// The weight eases in and out rather than switching, because a head that snaps onto the camera
/// is the one thing that makes a look-at look like code. It eases all the way out while she is
/// down: a ragdoll with its eyes politely on the lens is worse than no look-at at all.
#[derive(Component, Debug)]
pub struct LookAt {
    /// How much of the way to the lens the chains go when the look is fully on.
    #[property]
    weight: f32,
    /// How fast the weight eases, in units a second.
    #[property]
    speed: f32,
    /// Where the ease is now, 0 to 1.
    #[property]
    at: f32,
}

impl Default for LookAt {
    fn default() -> Self {
        Self {
            weight: 0.85,
            speed: 1.4,
            at: 0.0,
        }
    }
}

impl Behaviour for LookAt {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        let down = ctx.global("down") > 0.5;
        let wanted = if down { 0.0 } else { 1.0 };
        let step = self.speed * dt;
        self.at = (self.at + (wanted - self.at).clamp(-step, step)).clamp(0.0, 1.0);
        let weight = self.weight * eased(self.at);
        ctx.set_global("look", f64::from(weight));

        if weight <= 0.0 {
            for chain in ["head", "left_eye", "right_eye"] {
                ctx.clear_look_at(me, chain);
            }
            return;
        }
        let Some(lens) = ctx
            .find_entity(CAMERA)
            .and_then(|camera| ctx.transform_of(camera))
        else {
            return;
        };
        let target = lens.translation;
        // The head takes most of the turn and the eyes finish it, which is what the rig's own
        // limits work out: the chains share the angle and each stops where its limit is.
        ctx.look_at(me, "head", target, weight);
        ctx.look_at(me, "left_eye", target, weight);
        ctx.look_at(me, "right_eye", target, weight);
    }
}

/// The wardrobe: which of the model's material variants Ada has on.
///
/// A baked character wears the outfits its recipe named and cannot take one off again, so what
/// changes here is a `KHR_materials_variants` variant the generator adds over the dress. It is
/// simulation either way — the variant is recorded on the character whether or not anything is
/// being drawn — so a headless run reports the same outfit a windowed one wears.
#[derive(Component, Debug, Default)]
pub struct Wardrobe {
    /// Which of [`OUTFITS`] is on. She starts in the first, which is also what her character
    /// file says she is wearing.
    #[property]
    outfit: u32,
    #[property]
    dressed: bool,
}

impl Behaviour for Wardrobe {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        if !self.dressed {
            self.dressed = true;
            ctx.set_character_variant(me, OUTFITS[self.outfit as usize % OUTFITS.len()]);
        }
        if ctx.action_pressed("Wardrobe") {
            self.outfit = (self.outfit + 1) % OUTFITS.len() as u32;
            let outfit = OUTFITS[self.outfit as usize];
            ctx.set_character_variant(me, outfit);
            ctx.set_status(&format!("Wearing {outfit}"));
        }
        ctx.set_global("outfit", f64::from(self.outfit));
    }
}

/// The knockdown: Ada goes limp, lies there, and gets up again.
///
/// The ragdoll does the falling and the standing, and the graph does the rest: `getting_up` is
/// set for a moment when the ragdoll starts to rise, which is what sends the state machine into
/// `GetUp`, and the transition out of it is automatic when the clip ends.
#[derive(Component, Debug)]
pub struct Knockdown {
    /// Seconds she lies loose before getting up.
    #[property]
    down_seconds: f32,
    /// Seconds the ragdoll blends back to the animation over.
    #[property]
    get_up_seconds: f32,
    /// 0 standing, 1 down, 2 getting up.
    #[property]
    phase: u32,
    #[property]
    elapsed_seconds: f32,
    #[property]
    knockdowns: u32,
    #[property]
    get_ups: u32,
}

impl Default for Knockdown {
    fn default() -> Self {
        Self {
            down_seconds: DOWN_SECONDS,
            get_up_seconds: GET_UP_SECONDS,
            phase: 0,
            elapsed_seconds: 0.0,
            knockdowns: 0,
            get_ups: 0,
        }
    }
}

impl Behaviour for Knockdown {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        self.elapsed_seconds += dt;
        if self.phase == 0 && ctx.action_pressed("Knock") {
            ctx.ragdoll_set_mode(me, RagdollMode::Dynamic, 0.12);
            ctx.set_animation_parameter(me, "moving", false);
            self.phase = 1;
            self.elapsed_seconds = 0.0;
            self.knockdowns += 1;
        }

        if self.phase == 1 && self.elapsed_seconds >= self.down_seconds {
            ctx.ragdoll_get_up(me, self.get_up_seconds);
            ctx.set_animation_parameter(me, "getting_up", true);
            self.phase = 2;
            self.elapsed_seconds = 0.0;
        } else if self.phase == 2 {
            // One step in the state is enough to take the transition; holding it would keep
            // her there for as long as the knockdown lasted.
            if self.elapsed_seconds >= 0.2 {
                ctx.set_animation_parameter(me, "getting_up", false);
            }
            if self.elapsed_seconds >= self.get_up_seconds + GET_UP_CLIP_SECONDS {
                self.phase = 0;
                self.elapsed_seconds = 0.0;
                self.get_ups += 1;
            }
        }

        ctx.set_global("down", f64::from(u8::from(self.phase != 0)));
        ctx.set_global("knockdowns", f64::from(self.knockdowns));
        ctx.set_global("get_ups", f64::from(self.get_ups));
        let state = ctx
            .animation_state(me, "Body")
            .unwrap_or_else(|| "None".to_owned());
        ctx.set_global("state", hashed(&state));
    }
}

/// The stroll: Ada walks off the flagstones and up the lawn, with her feet on it.
///
/// The graph's `speed` parameter carries the blend space from the idle into the walk, and
/// `set_foot_placement` is what keeps the soles on a slope that is not flat and not level
/// across. The footsteps are the walk clip's own notifies, heard through the graph rather than
/// counted off a stride length, which is why the number is the same in both languages.
#[derive(Component, Debug)]
pub struct Stroll {
    #[property]
    speed: f32,
    /// Where the walk stops, in metres along Z.
    #[property]
    stop_at: f32,
    #[property]
    walking: bool,
    /// Footsteps heard since the scene opened.
    #[property]
    steps: u32,
    #[property]
    planted: bool,
}

impl Default for Stroll {
    fn default() -> Self {
        Self {
            speed: STROLL_SPEED,
            stop_at: STROLL_END,
            walking: false,
            steps: 0,
            planted: false,
        }
    }
}

impl Behaviour for Stroll {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let me = ctx.entity();
        if !self.planted {
            self.planted = true;
            ctx.set_foot_placement(me, true);
        }
        if ctx.action_pressed("Stroll") {
            self.walking = !self.walking;
        }

        // Every notify the graph fired in its last evaluation, offered once.
        if ctx.animation_event_fired(me, "Footstep") {
            self.steps += 1;
        }

        let down = ctx.global("down") > 0.5;
        let mut transform = ctx.transform();
        if self.walking && transform.translation.z <= self.stop_at {
            self.walking = false;
        }
        let moving = self.walking && !down;
        if moving {
            transform.translation.z -= self.speed * dt;
        }
        if !down {
            // The ground she stands on, read out of the heightfield rather than off a
            // collider: the same number in a windowed run and a headless one.
            if let Some(ground) =
                ctx.terrain_height_at(transform.translation.x, transform.translation.z)
            {
                transform.translation.y = ground;
            }
            ctx.set_transform(&transform);
        }

        let speed = if moving { self.speed } else { 0.0 };
        ctx.set_animation_parameter(me, "speed", speed);
        ctx.set_animation_parameter(me, "moving", moving);
        ctx.set_global("speed", f64::from(speed));
        ctx.set_global("steps", f64::from(self.steps));
    }
}

/// The fan in the corner: turning, and blowing.
///
/// The wind that moves her hair and her skirt is this component's. While the fan is running it
/// sets the world's wind along the way it faces at `speed`; F switches it off, and the wind
/// eases back to still air over `ease_seconds` rather than stopping dead, because hair that
/// halts in one frame reads as a bug rather than as a fan being switched off.
///
/// The direction comes out of a sine and a cosine rather than a quaternion turning a vector,
/// for the reason the module's own docs give: the two SDKs do not agree on that arithmetic to
/// the bit, and this number goes into the cloth solver, so one bit of difference would be a
/// different hash in the report.
#[derive(Component, Debug)]
pub struct FanSpin {
    #[property]
    turns_per_second: f32,
    /// Which way it blows, in degrees about Y from +Z. The fan stands in the corner facing
    /// along Z, and this is the few degrees off it that put the draught across her.
    #[property]
    facing_degrees: f32,
    /// How hard it blows, in metres a second.
    #[property]
    speed: f32,
    /// Seconds the wind takes to rise or fall when the fan is switched.
    #[property]
    ease_seconds: f32,
    #[property]
    running: bool,
    /// How much of `speed` is blowing now, 0 to 1.
    #[property]
    at: f32,
}

impl Default for FanSpin {
    fn default() -> Self {
        Self {
            turns_per_second: 1.35,
            facing_degrees: FAN_FACING,
            speed: FAN_SPEED,
            ease_seconds: FAN_EASE_SECONDS,
            running: true,
            at: 1.0,
        }
    }
}

impl Behaviour for FanSpin {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if ctx.action_pressed("Fan") {
            self.running = !self.running;
            ctx.set_status(if self.running { "Fan on" } else { "Fan off" });
        }
        let wanted = f32::from(u8::from(self.running));
        let step = dt / self.ease_seconds.max(0.01);
        self.at = (self.at + (wanted - self.at).clamp(-step, step)).clamp(0.0, 1.0);

        // The blades turn about Z, which is the way the fan faces.
        let turns = ctx.elapsed() as f32 * self.turns_per_second;
        let fan = Transform {
            rotation: Quat::from_rotation_z(turns * std::f32::consts::TAU),
            ..ctx.transform()
        };
        ctx.set_transform(&fan);

        let angle = self.facing_degrees.to_radians();
        let blowing = self.speed * eased(self.at);
        ctx.set_wind(Vec3::new(angle.sin() * blowing, 0.0, angle.cos() * blowing));
        ctx.set_global("fan", f64::from(turns.fract()));
        ctx.set_global("wind", f64::from(blowing));
    }
}

/// The reach (Phase 65): a moment into the performance, Ada reaches her right hand out in front
/// of her and back again. Full-body IK carries it: the hand goes to the point, her feet are
/// pinned where the animation has them, and her hips and spine give what the arm alone
/// cannot. How far the hand ended from the point goes into the report, which is what holds the
/// solve to the bit in both languages.
#[derive(Component, Debug)]
pub struct Reach {
    #[property]
    start_at: f32,
    #[property]
    hold: f32,
    #[property]
    ease: f32,
    /// How far in the reach is, 0 to 1.
    #[property]
    weight: f32,
}

impl Default for Reach {
    fn default() -> Self {
        Self {
            start_at: REACH_START,
            hold: REACH_HOLD,
            ease: REACH_EASE,
            weight: 0.0,
        }
    }
}

impl Behaviour for Reach {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        let t = ctx.elapsed() as f32 - self.start_at;
        let ease = self.ease.max(1e-3);
        let rise = t / ease;
        let fall = (2.0 * ease + self.hold - t) / ease;
        let down = ctx.global("down") > 0.5;
        let was = self.weight;
        self.weight = if down { 0.0 } else { eased(rise.min(fall)) };
        ctx.set_global("reach", f64::from(self.weight));
        if self.weight <= 0.0 {
            if was > 0.0 {
                for effector in ["right_hand", "left_foot", "right_foot"] {
                    ctx.clear_effector(me, effector);
                }
            }
            return;
        }
        let target = ctx.transform().translation + REACH_OFFSET;
        ctx.set_effector(me, "right_hand", target, None, self.weight);
        ctx.pin_effector(me, "left_foot", self.weight);
        ctx.pin_effector(me, "right_foot", self.weight);
        if let Some(miss) = ctx.effector_error(me, "right_hand") {
            ctx.set_global("reach_miss", f64::from(miss));
        }
    }
}

// The order here is the order the components update in, and it matches the source list in
// samples/portrait_cpp/CMakeLists.txt so both languages run the frame the same way round. The
// camera moves first because the look-at aims at where it has just gone; the knockdown runs
// before the stroll because the stroll asks whether she is down.
ackee::module!(
    "portrait_rust",
    [
        PortraitCamera,
        Performance,
        LookAt,
        Wardrobe,
        Knockdown,
        Stroll,
        FanSpin,
        Reach
    ]
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_hash_is_fnv_1a() {
        // The numbers the report carries, worked out by hand from the algorithm so that a
        // change to either side of it fails here rather than in a parity run.
        assert_eq!(hashed(""), 2_166_136_261.0);
        assert_eq!(hashed("a"), 0xe40c_292c_u32 as f64);
        // The three states of the graph's machine, all different.
        let states: Vec<f64> = ["Idle", "Stroll", "GetUp"]
            .iter()
            .map(|s| hashed(s))
            .collect();
        assert_ne!(states[0], states[1]);
        assert_ne!(states[1], states[2]);
        assert_ne!(states[0], states[2]);
    }

    #[test]
    fn the_camera_arc_stays_in_front_of_her() {
        let camera = PortraitCamera::default();
        for seconds in [0.0f32, 3.0, 11.0, 17.5, 22.0] {
            let phase = seconds / camera.sweep_seconds * std::f32::consts::TAU;
            let orbit = camera.start_degrees + camera.sweep * phase.sin();
            assert!(
                orbit.abs() < 60.0,
                "the lens stays off the backdrop at {seconds} s: {orbit}"
            );
        }
    }

    #[test]
    fn easing_starts_and_ends_at_rest() {
        assert_eq!(eased(0.0), 0.0);
        assert_eq!(eased(1.0), 1.0);
        assert!((eased(0.5) - 0.5).abs() < 1e-6);
        assert_eq!(eased(-2.0), 0.0);
        assert_eq!(eased(4.0), 1.0);
    }
}
