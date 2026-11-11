//! Phase 80's tools for animators from gameplay (ABI 1.51): a clip's float curves, notify states
//! that are open, linked layers, warping root motion onto a target, the first motion-matching
//! node's choice, and whether an entity can play a clip.
//!
//! Notify states themselves are heard as clip events (`<state>:begin`, `<state>:tick`,
//! `<state>:end`) through [`Context::animation_events`]. On an older host every call answers
//! `None` or `false`.

use ackee_script_api::*;

use crate::text::read_text;
use crate::{Context, Entity, Vec3};

/// What a graph's first motion-matching node chose on its last tick
/// ([`Context::motion_match_state`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MatchState {
    /// The clip it plays after the tick, and seconds into it.
    pub clip: String,
    pub time: f32,
    /// The cheapest candidate's cost on a tick it searched; 0 on one it did not.
    pub cost: f32,
    /// Whether it searched this tick, and whether it switched to what it found.
    pub searched: bool,
    pub switched: bool,
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 animators' calls.
    pub fn has_animators(&self) -> bool {
        self.api().abi_minor >= ACKEE_ANIMATORS_MINOR
    }

    /// The float curve `name`'s value as of `entity`'s graph's last tick (the playing clips'
    /// mean by weight); `None` for an entity with no graph, a curve no playing clip carries, and
    /// on an older host.
    pub fn animation_curve(&self, entity: Entity, name: &str) -> Option<f32> {
        if !self.has_animators() {
            return None;
        }
        let mut value = 0.0f32;
        host_call!(
            self,
            animation_curve,
            entity.0,
            name.as_ptr().cast(),
            name.len(),
            &mut value
        )
        .then_some(value)
    }

    /// Whether the notify state `state` is open on `entity`'s graph now (begun, not ended), so a
    /// component that starts listening inside the window knows it is in it.
    pub fn animation_notify_active(&self, entity: Entity, state: &str) -> bool {
        self.has_animators()
            && host_call!(
                self,
                animation_notify_active,
                entity.0,
                state.as_ptr().cast(),
                state.len()
            )
    }

    /// Links one of the character file's `layers` from the graph's next tick (the last linked
    /// wins). False for no graph, a layer the file has not got, and on an older host.
    pub fn link_animation_layer(&mut self, entity: Entity, layer: &str) -> bool {
        self.has_animators()
            && host_call!(
                self,
                animation_link_layer,
                entity.0,
                layer.as_ptr().cast(),
                layer.len()
            ) == ACKEE_OK
    }

    /// Unlinks a linked layer. False for no graph, a layer that is not linked, and on an older
    /// host.
    pub fn unlink_animation_layer(&mut self, entity: Entity, layer: &str) -> bool {
        self.has_animators()
            && host_call!(
                self,
                animation_unlink_layer,
                entity.0,
                layer.as_ptr().cast(),
                layer.len()
            ) == ACKEE_OK
    }

    /// Warps `entity`'s root motion onto `position` (its transform's space) over the next
    /// `seconds`, so it arrives there as the time runs out; setting `name` again moves the
    /// target. False for no graph, root motion off, an empty name, values not finite, `seconds`
    /// not above zero, and on an older host.
    pub fn set_warp_target(
        &mut self,
        entity: Entity,
        name: &str,
        position: Vec3,
        seconds: f32,
    ) -> bool {
        self.has_animators()
            && host_call!(
                self,
                animation_warp_target,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                AckeeVec3 {
                    x: position.x,
                    y: position.y,
                    z: position.z,
                },
                seconds
            ) == ACKEE_OK
    }

    /// Stops the warp `name`. False for no graph, a name that is not set, and on an older host.
    pub fn clear_warp(&mut self, entity: Entity, name: &str) -> bool {
        self.has_animators()
            && host_call!(
                self,
                animation_clear_warp,
                entity.0,
                name.as_ptr().cast(),
                name.len()
            ) == ACKEE_OK
    }

    /// What `entity`'s graph's first motion-matching node chose on its last tick. The first ask
    /// starts writing the entity's ticks down, so it answers from the next tick. `None` for no
    /// graph, no motion-matching node, until then, and on an older host.
    pub fn motion_match_state(&mut self, entity: Entity) -> Option<MatchState> {
        if !self.has_animators() {
            return None;
        }
        let answer = std::cell::Cell::new(None::<AckeeMatchState>);
        let clip = read_text(|buffer| {
            let mut state = AckeeMatchState::default();
            let found = host_call!(
                self,
                animation_match_state,
                entity.0,
                &mut state,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            );
            answer.set(found.then_some(state));
            if found { state.clip_length as usize } else { 0 }
        });
        let state = answer.get()?;
        Some(MatchState {
            clip,
            time: state.time,
            cost: state.cost,
            searched: state.searched,
            switched: state.switched,
        })
    }

    /// Whether `entity` can play the clip `clip` ([`Context::play_animation`] would take it).
    /// False for an entity with no animator and on an older host.
    pub fn has_clip(&self, entity: Entity, clip: &str) -> bool {
        self.has_animators() && host_call!(self, animation_has_clip, entity.0, abi_str(clip))
    }
}
