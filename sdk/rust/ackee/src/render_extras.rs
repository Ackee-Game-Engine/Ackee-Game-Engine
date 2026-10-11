//! Crowds and post effects (ABI 1.44, Phase 63).
//!
//! A crowd is one entity drawing many members of a baked mesh in one draw, each playing a clip
//! of its own from the crowd's `*.vat.ron`. Members play on by the fixed step, so a crowd is
//! the same at any frame rate and in a replay; gameplay places them, adds them and tells them
//! which clip to play.
//!
//! Post effects are the game's own full-screen shaders, listed in the scene's environment
//! (`post_effects`) and named by their files' stems. Their parameters are set by the names
//! their `*.post.ron` gives them, from the next frame on.
//!
//! On an engine older than 1.44 no entity is a crowd and no post effect is there.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

/// One member of a crowd.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdMember {
    /// Relative to the crowd's entity.
    pub position: Vec3,
    /// About +Y, radians.
    pub yaw: f32,
    pub scale: f32,
    /// Index into the crowd's clips, in the order its `*.vat.ron` lists them.
    pub clip: u32,
    /// Seconds into the clip.
    pub time: f32,
    /// 1 at the clip's own rate.
    pub speed: f32,
}

impl CrowdMember {
    fn raw(&self) -> AckeeVatMember {
        AckeeVatMember {
            position: AckeeVec3 {
                x: self.position.x,
                y: self.position.y,
                z: self.position.z,
            },
            yaw: self.yaw,
            scale: self.scale,
            clip: self.clip,
            time: self.time,
            speed: self.speed,
        }
    }
}

impl Context<'_> {
    /// Whether the engine has crowds and post effects (ABI 1.44).
    pub fn has_render_extras(&self) -> bool {
        self.api().abi_minor >= ACKEE_RENDER_EXTRAS_MINOR
    }

    /// How many members a crowd has; 0 for an entity that is not one.
    pub fn crowd_member_count(&self, crowd: Entity) -> u32 {
        if !self.has_render_extras() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().vat_member_count)(self.raw.host, crowd.0) }
    }

    /// A member of a crowd.
    pub fn crowd_member(&self, crowd: Entity, member: u32) -> Option<CrowdMember> {
        if !self.has_render_extras() {
            return None;
        }
        let mut out = AckeeVatMember::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().vat_member)(self.raw.host, crowd.0, member, &mut out) };
        found.then(|| CrowdMember {
            position: Vec3::new(out.position.x, out.position.y, out.position.z),
            yaw: out.yaw,
            scale: out.scale,
            clip: out.clip,
            time: out.time,
            speed: out.speed,
        })
    }

    /// Replaces a member. False for a member past the end or a clip the crowd does not have.
    pub fn set_crowd_member(&mut self, crowd: Entity, member: u32, value: CrowdMember) -> bool {
        let raw = value.raw();
        // SAFETY: `raw` is readable for the call.
        self.has_render_extras()
            && unsafe { (self.api().vat_set_member)(self.raw.host, crowd.0, member, &raw) }
    }

    /// Adds a member; its index.
    pub fn add_crowd_member(&mut self, crowd: Entity, value: CrowdMember) -> Option<u32> {
        if !self.has_render_extras() {
            return None;
        }
        let raw = value.raw();
        // SAFETY: `raw` is readable for the call.
        let index = unsafe { (self.api().vat_add_member)(self.raw.host, crowd.0, &raw) };
        (index != ACKEE_NO_MEMBER).then_some(index)
    }

    /// Plays a clip by name on a member, from `time` seconds at `speed` times its rate.
    pub fn play_crowd_clip(
        &mut self,
        crowd: Entity,
        member: u32,
        clip: &str,
        time: f32,
        speed: f32,
    ) -> bool {
        // SAFETY: `clip` is valid for its length.
        self.has_render_extras()
            && unsafe {
                (self.api().vat_play)(
                    self.raw.host,
                    crowd.0,
                    member,
                    clip.as_ptr().cast(),
                    clip.len(),
                    time,
                    speed,
                )
            }
    }

    /// Sets a post effect's parameter from the next frame on.
    pub fn set_post_effect_parameter(
        &mut self,
        effect: &str,
        parameter: &str,
        value: [f32; 4],
    ) -> bool {
        let [x, y, z, w] = value;
        // SAFETY: the names are valid for their lengths.
        self.has_render_extras()
            && unsafe {
                (self.api().post_effect_set)(
                    self.raw.host,
                    effect.as_ptr().cast(),
                    effect.len(),
                    parameter.as_ptr().cast(),
                    parameter.len(),
                    x,
                    y,
                    z,
                    w,
                )
            }
    }

    /// A post effect's parameter.
    pub fn post_effect_parameter(&self, effect: &str, parameter: &str) -> Option<[f32; 4]> {
        if !self.has_render_extras() {
            return None;
        }
        let mut value = [0.0f32; 4];
        // SAFETY: the names are valid and the four floats writable.
        let found = unsafe {
            (self.api().post_effect_get)(
                self.raw.host,
                effect.as_ptr().cast(),
                effect.len(),
                parameter.as_ptr().cast(),
                parameter.len(),
                value.as_mut_ptr(),
            )
        };
        found.then_some(value)
    }

    /// Turns a post effect on or off.
    pub fn enable_post_effect(&mut self, effect: &str, enabled: bool) -> bool {
        // SAFETY: the name is valid for its length.
        self.has_render_extras()
            && unsafe {
                (self.api().post_effect_enable)(
                    self.raw.host,
                    effect.as_ptr().cast(),
                    effect.len(),
                    enabled,
                )
            }
    }
}

/// A crowd's distance bands (ABI 1.49), in metres from the camera.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdBands {
    /// Within it members play every baked frame.
    pub near_distance: f32,
    /// Within it every second frame, past it every fourth; at least `near_distance`.
    pub mid_distance: f32,
    /// Past it nobody is drawn; 0 for never.
    pub cull_distance: f32,
}

/// An entity's impostor (ABI 1.49), as a scene's `impostor` section gives one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Impostor {
    /// Metres from the camera past which the impostor is drawn.
    pub distance: f32,
    /// Metres over which the model dithers out as the impostor dithers in.
    pub fade: f32,
    /// Views across the octahedron's side.
    pub frames: u32,
    /// Texels across each view.
    pub resolution: u32,
    /// Views from above only (things standing on the ground), or from every side.
    pub hemisphere: bool,
    /// Whether the impostor casts shadows past its distance.
    pub shadows: bool,
}

impl Default for Impostor {
    /// A scene section's defaults.
    fn default() -> Self {
        Self {
            distance: 60.0,
            fade: 6.0,
            frames: 8,
            resolution: 128,
            hemisphere: true,
            shadows: true,
        }
    }
}

impl Context<'_> {
    /// Whether the engine sets and reads a crowd's distance bands (ABI 1.49).
    pub fn has_crowd_bands(&self) -> bool {
        self.api().abi_minor >= ACKEE_CROWD_BANDS_MINOR
    }

    /// A crowd's distance bands; a crowd whose scene gave none answers `f32::MAX` for both
    /// (every member plays every frame at any distance). `None` for an entity that is not a
    /// crowd, and on an older engine.
    pub fn crowd_bands(&self, crowd: Entity) -> Option<CrowdBands> {
        if !self.has_crowd_bands() {
            return None;
        }
        let mut out = AckeeCrowdBands::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().crowd_bands_get)(self.raw.host, crowd.0, &mut out) };
        found.then_some(CrowdBands {
            near_distance: out.near_distance,
            mid_distance: out.mid_distance,
            cull_distance: out.cull_distance,
        })
    }

    /// Sets a crowd's distance bands. False for an entity that is not a crowd, bands that are
    /// not finite or not in order, and on an older engine.
    pub fn set_crowd_bands(&mut self, crowd: Entity, bands: CrowdBands) -> bool {
        let raw = AckeeCrowdBands {
            near_distance: bands.near_distance,
            mid_distance: bands.mid_distance,
            cull_distance: bands.cull_distance,
        };
        // SAFETY: `raw` is readable for the call.
        self.has_crowd_bands()
            && unsafe { (self.api().crowd_bands_set)(self.raw.host, crowd.0, &raw) }
    }

    /// Whether the engine sets and clears impostors (ABI 1.49).
    pub fn has_impostors(&self) -> bool {
        self.api().abi_minor >= ACKEE_IMPOSTOR_MINOR
    }

    /// Draws an entity's model as an impostor past a distance, baked from the model when the
    /// renderer next can; one it had is replaced. False for a dead entity, an impostor whose
    /// numbers are not finite or whose frames or resolution are 0, and on an older engine.
    pub fn set_impostor(&mut self, entity: Entity, impostor: Impostor) -> bool {
        let raw = AckeeImpostor {
            distance: impostor.distance,
            fade: impostor.fade,
            frames: impostor.frames,
            resolution: impostor.resolution,
            hemisphere: u32::from(impostor.hemisphere),
            shadows: u32::from(impostor.shadows),
        };
        // SAFETY: `raw` is readable for the call.
        self.has_impostors() && unsafe { (self.api().impostor_set)(self.raw.host, entity.0, &raw) }
    }

    /// Draws an entity's model whole again at every distance. False when it had no impostor.
    pub fn clear_impostor(&mut self, entity: Entity) -> bool {
        // SAFETY: a plain call.
        self.has_impostors() && unsafe { (self.api().impostor_clear)(self.raw.host, entity.0) }
    }

    /// Whether the engine counts and hashes an entity's particles (ABI 1.49).
    pub fn has_particle_state(&self) -> bool {
        self.api().abi_minor >= ACKEE_PARTICLE_STATE_MINOR
    }

    /// How many particles an entity's emitter and its sub-emitters have alive; 0 for an entity
    /// without one, and on an older engine.
    pub fn particle_count(&self, entity: Entity) -> u32 {
        if !self.has_particle_state() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().particle_count)(self.raw.host, entity.0) }
    }

    /// A hash of an entity's particles, as the game report hashes an emitter's, for comparing
    /// two runs; 0 for an entity without an emitter, and on an older engine.
    pub fn particle_state_hash(&self, entity: Entity) -> u64 {
        if !self.has_particle_state() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().particle_state_hash)(self.raw.host, entity.0) }
    }
}
