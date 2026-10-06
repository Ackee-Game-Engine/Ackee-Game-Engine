//! ABI 1.14: animation graphs, rigs, sockets, blendshapes, faces, character variants and
//! the wind their hair and clothes feel.
//!
//! Everything here moves the simulation rather than the renderer, so a `--simulate` run does
//! exactly what a windowed one does, and every one of these functions has the same name and the
//! same behaviour in the C++ SDK.
//!
//! A host older than ABI 1.14 has none of these calls in its table. Reading a function pointer
//! that is not there would be undefined, so each wrapper checks the host's minor version first
//! and answers `false` or `None` — a module built against a newer SDK than the engine it is
//! loaded into degrades instead of crashing.

use ackee_script_api::*;
use glam::{Quat, Vec3};

use crate::context::raw_vec3;
use crate::{Context, Entity};

/// A value an animation-graph parameter can hold.
///
/// The ABI carries one as an `AckeeValue`, the same tagged union reflection v2 passes function
/// arguments and component fields in, so a parameter of any of these types is one call rather
/// than one call per type. [`IntoAnimationParameter`] lets a plain `f32`, `bool`, `i32`,
/// `Vec2`, `Vec3` or `&str` be passed where one is wanted.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationParameter {
    Bool(bool),
    Int(i32),
    Float(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    /// Text, and the name of an enumerator: the graph holds an enum as its index, and a name is
    /// what gameplay has.
    Text(String),
}

impl AnimationParameter {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Self::Float(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_vec3(&self) -> Option<Vec3> {
        match self {
            Self::Vec3(v) => Some(Vec3::from(*v)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(v) => Some(v),
            _ => None,
        }
    }
}

/// A named moment a clip passed over: the clip it belongs to and the moment's own name.
///
/// A character file names where they are (`events: {"Walk": [(time: 0.15, name: "Footstep")]}`),
/// the graph fires them as it passes them, and gameplay reads them back with
/// [`Context::animation_events`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnimationEvent {
    /// The clip the moment belongs to, so that one handler can tell a walk's step from a run's.
    pub clip: String,
    pub name: String,
}

/// Foot features a character can switch per foot at run time (ABI 1.24): any of them, or'd
/// together, for [`Context::set_foot_features`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FootFeatures(pub u32);

impl FootFeatures {
    pub const NONE: Self = Self(0);
    /// A planted foot is pinned where it landed until the animation lifts it.
    pub const LOCK: Self = Self(ACKEE_FOOT_LOCK);
    /// The foot pivots onto its ball where the heel is higher than the ground under the toes.
    pub const TOE_ROLL: Self = Self(ACKEE_FOOT_TOE_ROLL);
    /// The stride is scaled to the speed the character moves at over its root motion's.
    pub const STRIDE_WARP: Self = Self(ACKEE_FOOT_STRIDE_WARP);
    pub const ALL: Self = Self(ACKEE_FOOT_LOCK | ACKEE_FOOT_TOE_ROLL | ACKEE_FOOT_STRIDE_WARP);

    /// Whether every feature in `other` is in `self`.
    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl std::ops::BitOr for FootFeatures {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// What one of a character's feet is doing ([`Context::foot_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FootState {
    /// Pinned where it planted.
    pub locked: bool,
    /// Where it is pinned, in world space; zero while it is not.
    pub pinned_at: Vec3,
    /// How far it rolled onto its ball at the last fixed step, radians.
    pub toe_roll: f32,
    /// The ratio its stride is scaled by along the direction of travel: one unless stride
    /// warping is on and the character outpaces or lags its root motion.
    pub stride_ratio: f32,
    /// The features on for the foot.
    pub features: FootFeatures,
}

/// What can be passed to [`Context::set_animation_parameter`]: the parameter types themselves,
/// so `ctx.set_animation_parameter(e, "Speed", 3.2f32)` needs no wrapper at the call site.
pub trait IntoAnimationParameter {
    fn into_parameter(self) -> AnimationParameter;
}

impl IntoAnimationParameter for AnimationParameter {
    fn into_parameter(self) -> AnimationParameter {
        self
    }
}

impl IntoAnimationParameter for bool {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Bool(self)
    }
}

impl IntoAnimationParameter for i32 {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Int(self)
    }
}

impl IntoAnimationParameter for f32 {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Float(self)
    }
}

impl IntoAnimationParameter for glam::Vec2 {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Vec2(self.to_array())
    }
}

impl IntoAnimationParameter for Vec3 {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Vec3(self.to_array())
    }
}

impl IntoAnimationParameter for &str {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Text(self.to_owned())
    }
}

impl IntoAnimationParameter for String {
    fn into_parameter(self) -> AnimationParameter {
        AnimationParameter::Text(self)
    }
}

impl Context<'_> {
    /// Whether the host is new enough for the character calls. A module built against a newer
    /// SDK than the engine it runs in must not read function pointers the host's table has not
    /// got, so every wrapper below asks this first.
    fn has_characters(&self) -> bool {
        self.api().abi_minor >= ACKEE_CHARACTERS_MINOR
    }

    /// Sets one parameter of the entity's animation graph, by the name the graph gives it:
    /// `ctx.set_animation_parameter(e, "Speed", 3.2f32)`.
    ///
    /// False for an entity with no animation graph, a name the graph has not got, and a value
    /// of the wrong type for that parameter.
    pub fn set_animation_parameter(
        &mut self,
        entity: Entity,
        name: &str,
        value: impl IntoAnimationParameter,
    ) -> bool {
        if !self.has_characters() {
            return false;
        }
        let value = value.into_parameter();
        let (type_, data) = match &value {
            AnimationParameter::Bool(v) => (ACKEE_PROPERTY_BOOL, AckeeValueData { boolean: *v }),
            AnimationParameter::Int(v) => (ACKEE_PROPERTY_I32, AckeeValueData { i32_: *v }),
            AnimationParameter::Float(v) => (ACKEE_PROPERTY_F32, AckeeValueData { f32_: *v }),
            AnimationParameter::Vec2([x, y]) => (
                ACKEE_PROPERTY_VEC2,
                AckeeValueData {
                    vec2: AckeeVec2 { x: *x, y: *y },
                },
            ),
            AnimationParameter::Vec3([x, y, z]) => (
                ACKEE_PROPERTY_VEC3,
                AckeeValueData {
                    vec3: AckeeVec3 {
                        x: *x,
                        y: *y,
                        z: *z,
                    },
                },
            ),
            AnimationParameter::Text(text) => (
                ACKEE_PROPERTY_STRING,
                AckeeValueData {
                    string: AckeeStr {
                        data: text.as_ptr().cast(),
                        length: text.len(),
                    },
                },
            ),
        };
        let raw = AckeeValue {
            type_,
            _reserved: 0,
            data,
        };
        // SAFETY: `name` is valid for its length and `raw` for the duration of the call.
        let status = unsafe {
            (self.api().animation_set_parameter)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                &raw,
            )
        };
        status == ACKEE_OK
    }

    /// One parameter of the entity's animation graph. `None` for an entity with no graph and a
    /// name the graph has not got.
    pub fn animation_parameter(&self, entity: Entity, name: &str) -> Option<AnimationParameter> {
        if !self.has_characters() {
            return None;
        }
        let mut out = AckeeValue {
            type_: 0,
            _reserved: 0,
            data: AckeeValueData { i64_: 0 },
        };
        // SAFETY: `name` is valid for its length and `out` is writable.
        let status = unsafe {
            (self.api().animation_get_parameter)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                &mut out,
            )
        };
        if status != ACKEE_OK {
            return None;
        }
        // SAFETY: the tag names the initialized member, and a string points at engine text that
        // lives until this script update finishes.
        unsafe {
            Some(match out.type_ {
                ACKEE_PROPERTY_BOOL => AnimationParameter::Bool(out.data.boolean),
                ACKEE_PROPERTY_I32 | ACKEE_PROPERTY_ENUM => AnimationParameter::Int(out.data.i32_),
                ACKEE_PROPERTY_F32 => AnimationParameter::Float(out.data.f32_),
                ACKEE_PROPERTY_VEC2 => AnimationParameter::Vec2([out.data.vec2.x, out.data.vec2.y]),
                ACKEE_PROPERTY_VEC3 => {
                    AnimationParameter::Vec3([out.data.vec3.x, out.data.vec3.y, out.data.vec3.z])
                }
                ACKEE_PROPERTY_STRING | ACKEE_PROPERTY_ASSET => {
                    let text = out.data.string;
                    let value = if text.data.is_null() {
                        String::new()
                    } else {
                        String::from_utf8_lossy(std::slice::from_raw_parts(
                            text.data.cast::<u8>(),
                            text.length,
                        ))
                        .into_owned()
                    };
                    AnimationParameter::Text(value)
                }
                _ => return None,
            })
        }
    }

    /// Swaps the animation graph an entity plays, keeping the clips it can play. Parameters
    /// start at the new graph's defaults. False for an entity with no graph, and for a file
    /// that will not load or compile (which is logged).
    pub fn play_animation_graph(&mut self, entity: Entity, path: &str) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `path` is valid for its length.
        let status = unsafe {
            (self.api().animation_play_graph)(
                self.raw.host,
                entity.0,
                path.as_ptr().cast(),
                path.len(),
            )
        };
        status == ACKEE_OK
    }

    /// The state a machine of the entity's animation graph is in, by the name the graph gives
    /// the machine. `None` for an entity with no graph, a machine the graph has not got, and a
    /// machine no tick has reached yet.
    pub fn animation_state(&self, entity: Entity, machine: &str) -> Option<String> {
        if !self.has_characters() {
            return None;
        }
        let state = self.api().animation_state;
        // SAFETY: `machine` is valid for its length; a null buffer only asks for the length.
        let length = unsafe {
            state(
                self.raw.host,
                entity.0,
                machine.as_ptr().cast(),
                machine.len(),
                std::ptr::null_mut(),
                0,
            )
        };
        if length == 0 {
            return None;
        }
        let mut buffer = vec![0u8; length];
        // SAFETY: `buffer` is writable for `length` bytes.
        unsafe {
            state(
                self.raw.host,
                entity.0,
                machine.as_ptr().cast(),
                machine.len(),
                buffer.as_mut_ptr().cast(),
                length,
            )
        };
        String::from_utf8(buffer).ok()
    }

    /// The clip events the entity's animation graph fired during its most recent evaluation, in
    /// the order they fired. Empty for an entity with no graph.
    ///
    /// They are **polled**, not delivered to a callback, so that every language and every run sees
    /// the same footsteps in the same order. They stand until that entity's graph is evaluated
    /// again — one fixed step — and reading them takes nothing away from anything else that reads
    /// them, so a component may poll from `on_fixed_tick` or from `on_tick` and will see each
    /// event exactly once either way. Gameplay's fixed tick runs *before* the animation graphs of
    /// the same step, so `on_fixed_tick` sees the previous step's events.
    ///
    /// ```ignore
    /// for event in ctx.animation_events(me) {
    ///     if event.name == "Footstep" {
    ///         ctx.play_sound("sounds/step.wav", 0.6);
    ///     }
    /// }
    /// ```
    pub fn animation_events(&self, entity: Entity) -> Vec<AnimationEvent> {
        if !self.has_characters() {
            return Vec::new();
        }
        // SAFETY: no pointers.
        let count = unsafe { (self.api().animation_event_count)(self.raw.host, entity.0) };
        (0..count)
            .filter_map(|index| self.animation_event(entity, index))
            .collect()
    }

    /// Whether the entity's graph fired an event of this name in its most recent evaluation —
    /// what a footstep handler asks when it does not care which clip the step came from.
    pub fn animation_event_fired(&self, entity: Entity, name: &str) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: no pointers.
        let count = unsafe { (self.api().animation_event_count)(self.raw.host, entity.0) };
        (0..count).any(|index| {
            self.animation_event(entity, index)
                .is_some_and(|event| event.name == name)
        })
    }

    /// One event by index, asked for twice as every string this ABI returns is: once for the
    /// lengths and once to fill the buffers.
    fn animation_event(&self, entity: Entity, index: u32) -> Option<AnimationEvent> {
        let call = self.api().animation_event;
        let (mut clip_length, mut name_length) = (0usize, 0usize);
        // SAFETY: null buffers ask only for the lengths; both length pointers are writable.
        let status = unsafe {
            call(
                self.raw.host,
                entity.0,
                index,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                &mut clip_length,
                &mut name_length,
            )
        };
        if status != ACKEE_OK {
            return None;
        }
        let mut clip = vec![0u8; clip_length];
        let mut name = vec![0u8; name_length];
        // SAFETY: both buffers are writable for the lengths the call just reported.
        let status = unsafe {
            call(
                self.raw.host,
                entity.0,
                index,
                clip.as_mut_ptr().cast(),
                clip.len(),
                name.as_mut_ptr().cast(),
                name.len(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != ACKEE_OK {
            return None;
        }
        Some(AnimationEvent {
            clip: String::from_utf8(clip).ok()?,
            name: String::from_utf8(name).ok()?,
        })
    }

    /// Points a chain of the entity's rig at a world-space position, and at a rotation when one
    /// is given. `weight` is how much of the way there the chain goes; zero releases it.
    ///
    /// The target is held in world space, so a character walking past a handle keeps reaching
    /// for the handle. False for an entity with no rig and a chain the rig has not got.
    pub fn ik_target(
        &mut self,
        entity: Entity,
        chain: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        if !self.has_characters() {
            return false;
        }
        let position = raw_vec3(position);
        let rotation = rotation.map(|q| AckeeQuat {
            x: q.x,
            y: q.y,
            z: q.z,
            w: q.w,
        });
        // SAFETY: `chain` is valid for its length and both values for the call; a null rotation
        // leaves the end's rotation to the animation.
        let status = unsafe {
            (self.api().ik_set_target)(
                self.raw.host,
                entity.0,
                chain.as_ptr().cast(),
                chain.len(),
                &position,
                rotation.as_ref().map_or(std::ptr::null(), |q| q),
                weight,
            )
        };
        status == ACKEE_OK
    }

    /// Releases a chain, so the animation alone decides where it is again.
    pub fn clear_ik_target(&mut self, entity: Entity, chain: &str) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `chain` is valid for its length.
        let status = unsafe {
            (self.api().ik_clear_target)(
                self.raw.host,
                entity.0,
                chain.as_ptr().cast(),
                chain.len(),
            )
        };
        status == ACKEE_OK
    }

    /// Puts a chain's end on another entity's socket - a hand on the grip of a rifle another
    /// character is holding - and keeps it there as both move. The socket is resolved every
    /// step, so the two need not spawn in any particular order.
    pub fn ik_target_socket(
        &mut self,
        entity: Entity,
        chain: &str,
        other: Entity,
        socket: &str,
        weight: f32,
    ) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: both names are valid for their lengths.
        let status = unsafe {
            (self.api().ik_set_target_socket)(
                self.raw.host,
                entity.0,
                chain.as_ptr().cast(),
                chain.len(),
                other.0,
                socket.as_ptr().cast(),
                socket.len(),
                weight,
            )
        };
        status == ACKEE_OK
    }

    /// Turns a look-at chain of the entity's rig towards a world-space point, by `weight` of
    /// the way and within the chain's own limits.
    pub fn look_at(&mut self, entity: Entity, chain: &str, target: Vec3, weight: f32) -> bool {
        if !self.has_characters() {
            return false;
        }
        let target = raw_vec3(target);
        // SAFETY: `chain` is valid for its length and `target` for the call.
        let status = unsafe {
            (self.api().look_at)(
                self.raw.host,
                entity.0,
                chain.as_ptr().cast(),
                chain.len(),
                &target,
                weight,
            )
        };
        status == ACKEE_OK
    }

    /// Stops a look-at chain looking. False only for an entity with no rig.
    pub fn clear_look_at(&mut self, entity: Entity, chain: &str) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `chain` is valid for its length.
        let status = unsafe {
            (self.api().look_at_clear)(self.raw.host, entity.0, chain.as_ptr().cast(), chain.len())
        };
        status == ACKEE_OK
    }

    /// Turns foot placement on or off: the feet follow the ground under them rather than the
    /// clip's flat floor. False for an entity with no rig.
    pub fn set_foot_placement(&mut self, entity: Entity, enabled: bool) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().foot_placement_set)(self.raw.host, entity.0, enabled) == ACKEE_OK }
    }

    /// Whether the engine has the per-foot switches (ABI 1.24).
    pub fn has_foot_features(&self) -> bool {
        self.api().abi_minor >= ACKEE_FOOT_FEATURES_MINOR
    }

    /// Turns foot locking, toe roll or stride warping on or off for the foot on the leg `foot`
    /// names (`"left_leg"`), or for every foot when `foot` is empty. The rest of each setting
    /// stays as the rig file has it, and all three act while foot placement is on. False,
    /// changing nothing, for an entity with no rig, a foot it has not got, and toe roll on a
    /// foot without toes (for every foot, only where no foot has them), and on an engine older
    /// than 1.24.
    pub fn set_foot_features(
        &mut self,
        entity: Entity,
        foot: &str,
        features: FootFeatures,
        enabled: bool,
    ) -> bool {
        if !self.has_foot_features() {
            return false;
        }
        // SAFETY: `foot` is valid for its length.
        let status = unsafe {
            (self.api().foot_features_set)(
                self.raw.host,
                entity.0,
                foot.as_ptr().cast(),
                foot.len(),
                features.0,
                enabled,
            )
        };
        status == ACKEE_OK
    }

    /// What the foot on the leg `foot` names is doing: pinned or not and where, how far it
    /// rolled onto its ball, its stride ratio and its features. `None` for an entity with no
    /// rig, a foot it has not got, and on an engine older than 1.24.
    pub fn foot_state(&self, entity: Entity, foot: &str) -> Option<FootState> {
        if !self.has_foot_features() {
            return None;
        }
        let mut out = AckeeFootState::default();
        // SAFETY: `foot` is valid for its length and `out` is writable.
        let status = unsafe {
            (self.api().foot_state)(
                self.raw.host,
                entity.0,
                foot.as_ptr().cast(),
                foot.len(),
                &mut out,
            )
        };
        (status == ACKEE_OK).then_some(FootState {
            locked: out.locked,
            pinned_at: Vec3::new(out.pinned_at.x, out.pinned_at.y, out.pinned_at.z),
            toe_roll: out.toe_roll,
            stride_ratio: out.stride_ratio,
            features: FootFeatures(out.features),
        })
    }

    /// Where one of the entity's sockets is in world space, from the pose after everything that
    /// changes it. `name` is a joint of the skeleton or a socket the character file names: what
    /// to ask before spawning a muzzle flash or parenting a torch.
    pub fn socket_transform(&self, entity: Entity, name: &str) -> Option<(Vec3, Quat)> {
        if !self.has_characters() {
            return None;
        }
        let mut position = AckeeVec3::default();
        let mut rotation = AckeeQuat {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            w: 1.0,
        };
        // SAFETY: `name` is valid for its length and both outputs are writable.
        let status = unsafe {
            (self.api().socket_transform)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                &mut position,
                &mut rotation,
            )
        };
        (status == ACKEE_OK).then(|| {
            (
                Vec3::new(position.x, position.y, position.z),
                Quat::from_xyzw(rotation.x, rotation.y, rotation.z, rotation.w),
            )
        })
    }

    /// Holds one of the model's blendshapes at `weight`, by the target's own name. The weight is
    /// kept on a manual layer written after the animation, so it holds even for a target a clip
    /// or a facial performance also drives; a negative weight gives the target back to them.
    pub fn set_morph_weight(&mut self, entity: Entity, name: &str, weight: f32) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `name` is valid for its length.
        let status = unsafe {
            (self.api().morph_set_weight)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                weight,
            )
        };
        status == ACKEE_OK
    }

    /// The weight a blendshape is at after the last step, whatever set it. Zero for an entity
    /// with no blendshapes and a target the model has not got.
    pub fn morph_weight(&self, entity: Entity, name: &str) -> f32 {
        if !self.has_characters() {
            return 0.0;
        }
        // SAFETY: `name` is valid for its length.
        unsafe {
            (self.api().morph_get_weight)(self.raw.host, entity.0, name.as_ptr().cast(), name.len())
        }
    }

    /// Holds one ARKit shape of the entity's face at `weight`, over whatever is playing. A
    /// negative weight releases it. False for an entity with no face, and for a name that is not
    /// one of the fifty-two ARKit shapes.
    pub fn set_face_weight(&mut self, entity: Entity, name: &str, weight: f32) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `name` is valid for its length.
        let status = unsafe {
            (self.api().face_set_weight)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                weight,
            )
        };
        status == ACKEE_OK
    }

    /// Plays a `*.facecap.ron` on the entity's face from its start. False for an entity with no
    /// face, and for a file that will not load (which is logged).
    pub fn play_face_performance(&mut self, entity: Entity, path: &str, looping: bool) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `path` is valid for its length.
        let status = unsafe {
            (self.api().face_play_performance)(
                self.raw.host,
                entity.0,
                path.as_ptr().cast(),
                path.len(),
                looping,
            )
        };
        status == ACKEE_OK
    }

    /// Stops whatever the face is playing; it falls back to blinking.
    pub fn stop_face(&mut self, entity: Entity) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: no pointers.
        unsafe { (self.api().face_stop)(self.raw.host, entity.0) == ACKEE_OK }
    }

    /// Wears one of the model's material variants - a uniform, a season, a faction's colours.
    /// False for an entity that is not a character, and for a variant its model has not got.
    pub fn set_character_variant(&mut self, entity: Entity, name: &str) -> bool {
        if !self.has_characters() {
            return false;
        }
        // SAFETY: `name` is valid for its length.
        let status = unsafe {
            (self.api().character_set_variant)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
            )
        };
        status == ACKEE_OK
    }
}

/// The weather, which is one thing for the whole world (ABI 1.14).
impl Context<'_> {
    /// Sets the wind every groom and every garment feels, in metres a second, world space. It
    /// takes effect on the next fixed tick.
    ///
    /// There is one wind and it is not per entity: a scene's `environment.wind` says what it
    /// starts at, and this is how a fan, a storm or a passing lorry moves it. A game that wants
    /// wind falling off with distance works the falloff out itself and sets what the character
    /// in shot should feel. False for a vector that is not finite; the wind is then unchanged.
    pub fn set_wind(&mut self, wind: Vec3) -> bool {
        if !self.has_characters() {
            return false;
        }
        let wind = raw_vec3(wind);
        // SAFETY: the pointer is to a local that outlives the call.
        unsafe { (self.api().wind_set)(self.raw.host, &wind) == ACKEE_OK }
    }

    /// The wind in force, which is still air where nothing has set any.
    pub fn wind(&self) -> Vec3 {
        if !self.has_characters() {
            return Vec3::ZERO;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: the output is writable.
        let status = unsafe { (self.api().wind_get)(self.raw.host, &mut out) };
        match status == ACKEE_OK {
            true => Vec3::new(out.x, out.y, out.z),
            false => Vec3::ZERO,
        }
    }
}
