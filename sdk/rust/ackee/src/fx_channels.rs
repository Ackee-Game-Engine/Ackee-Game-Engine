//! Effects' data channels (ABI 1.51, Phases 76d and 76f): gameplay writing an event (an
//! impact, a footstep) to a channel an effect declares, and reading what the channel did.
//!
//! An event is drained into the channel's pool at the end of the frame: culled by its
//! distance from the camera, held to the channel's budget, a burst along its normal. On an
//! older host [`Context::write_channel`] answers `false` and [`Context::channel_stats`] `None`.

use ackee_script_api::*;

use crate::{Context, Vec3};

/// What a data channel has done since it was made ([`Context::channel_stats`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChannelStats {
    /// Events written.
    pub written: u64,
    /// Events drained into the pool.
    pub taken: u64,
    /// Events dropped for their distance from the camera.
    pub culled: u64,
    /// Events dropped for the channel's budget.
    pub over_budget: u64,
    /// Particles burst.
    pub particles: u64,
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

fn abi_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 data channel calls.
    pub fn has_fx_channels(&self) -> bool {
        self.api().abi_minor >= ACKEE_FX_CHANNELS_MINOR
    }

    /// Writes an event to the data channel `channel`: at `position` (world metres), facing
    /// `normal`, its burst scaled by `strength` (0 to 1). False when no loaded effect declares
    /// the channel, for a position or normal that is not finite, and on an older host.
    pub fn write_channel(
        &mut self,
        channel: &str,
        position: Vec3,
        normal: Vec3,
        strength: f32,
    ) -> bool {
        if !self.has_fx_channels() {
            return false;
        }
        let event = AckeeChannelEvent {
            struct_size: size_of::<AckeeChannelEvent>() as u32,
            position: abi_vec3(position),
            normal: abi_vec3(normal),
            strength,
        };
        host_call!(self, fx_channel_write, abi_str(channel), &event)
    }

    /// What the data channel `channel` has done since it was made. `None` when no loaded
    /// effect declares it, and on an older host.
    pub fn channel_stats(&self, channel: &str) -> Option<ChannelStats> {
        if !self.has_fx_channels() {
            return None;
        }
        let mut out = [0u64; 5];
        host_call!(self, fx_channel_stats, abi_str(channel), out.as_mut_ptr()).then(|| {
            ChannelStats {
                written: out[ACKEE_CHANNEL_WRITTEN],
                taken: out[ACKEE_CHANNEL_TAKEN],
                culled: out[ACKEE_CHANNEL_CULLED],
                over_budget: out[ACKEE_CHANNEL_OVER_BUDGET],
                particles: out[ACKEE_CHANNEL_PARTICLES],
            }
        })
    }
}
