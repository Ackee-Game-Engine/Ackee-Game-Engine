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
