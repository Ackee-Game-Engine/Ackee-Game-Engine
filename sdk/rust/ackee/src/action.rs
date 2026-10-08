//! Sequences, property clips and montages (ABI 1.28, Phase 42).
//!
//! A sequence (`*.sequence.ron`) is a cutscene or a scripted moment: tracks of the scene's
//! entities played on the fixed tick, the same in every language and replay. A property clip
//! (`*.propclip.ron`) keys fields of one entity and its children. A montage plays a one-shot --
//! an attack, a reload -- into a named slot of an entity's animation graph without owning its
//! state machine, and says how it ended.
//!
//! On an engine older than 1.28 every call does nothing and answers `None`, `false` or
//! [`MontageState::Unknown`].

use ackee_script_api::*;

use crate::{Context, Entity};

/// A sequence playing, from [`Context::play_sequence`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SequenceHandle(pub u32);

/// A montage played into a slot, from [`Context::play_montage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MontageId(pub u32);

/// Where a montage is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MontageState {
    /// No montage with that id was played on the entity.
    Unknown,
    Playing,
    /// It played to its end.
    Completed,
    /// Another montage played into its slot cut it short.
    Interrupted,
    /// It was stopped.
    Stopped,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.28 calls: sequences, property clips and montages.
    pub fn has_action(&self) -> bool {
        self.api().abi_minor >= ACKEE_ACTION_MINOR
    }

    /// Plays the `*.sequence.ron` at `path` from its start on the next fixed tick; `None` if
    /// it does not load.
    pub fn play_sequence(&mut self, path: &str) -> Option<SequenceHandle> {
        if !self.has_action() {
            return None;
        }
        // SAFETY: `path` is valid for its length.
        let handle =
            unsafe { (self.api().sequence_play)(self.raw.host, path.as_ptr().cast(), path.len()) };
        (handle != 0).then_some(SequenceHandle(handle))
    }

    /// Stops a sequence, leaving what its `stop` setting says. Whether it was playing.
    pub fn stop_sequence(&mut self, sequence: SequenceHandle) -> bool {
        // SAFETY: plain values.
        self.has_action() && unsafe { (self.api().sequence_stop)(self.raw.host, sequence.0) }
    }

    /// Seconds into a playing sequence; `None` once it has stopped.
    pub fn sequence_time(&self, sequence: SequenceHandle) -> Option<f32> {
        if !self.has_action() {
            return None;
        }
        // SAFETY: plain values.
        let time = unsafe { (self.api().sequence_time)(self.raw.host, sequence.0) };
        (time >= 0.0).then_some(time)
    }

    /// Plays the property clip at `path` (`*.propclip.ron`) on `entity` from its start.
    pub fn play_property_clip(&mut self, entity: Entity, path: &str) -> bool {
        // SAFETY: `path` is valid for its length.
        self.has_action()
            && unsafe {
                (self.api().property_clip_play)(
                    self.raw.host,
                    entity.0,
                    path.as_ptr().cast(),
                    path.len(),
                )
            } == ACKEE_OK
    }

    /// Stops `entity`'s property clip where it is. Whether one was playing.
    pub fn stop_property_clip(&mut self, entity: Entity) -> bool {
        // SAFETY: plain values.
        self.has_action() && unsafe { (self.api().property_clip_stop)(self.raw.host, entity.0) }
    }

    /// Plays `montage` (a `*.montage.ron` path, or a clip's name with the default blends) into
    /// the slot `slot` of `entity`'s animation graph, from `section` if given. A montage
    /// already in the slot is interrupted. `None` for an entity with no graph.
    pub fn play_montage(
        &mut self,
        entity: Entity,
        slot: &str,
        montage: &str,
        section: Option<&str>,
    ) -> Option<MontageId> {
        if !self.has_action() {
            return None;
        }
        let section = section.unwrap_or("");
        // SAFETY: the strings are valid for their lengths.
        let id = unsafe {
            (self.api().montage_play)(
                self.raw.host,
                entity.0,
                slot.as_ptr().cast(),
                slot.len(),
                montage.as_ptr().cast(),
                montage.len(),
                section.as_ptr().cast(),
                section.len(),
            )
        };
        (id != 0).then_some(MontageId(id))
    }

    /// Eases the montage in `slot` out over `seconds`. Whether one was playing.
    pub fn stop_montage(&mut self, entity: Entity, slot: &str, seconds: f32) -> bool {
        // SAFETY: `slot` is valid for its length.
        self.has_action()
            && unsafe {
                (self.api().montage_stop)(
                    self.raw.host,
                    entity.0,
                    slot.as_ptr().cast(),
                    slot.len(),
                    seconds,
                )
            }
    }

    /// Jumps the montage in `slot` to one of its sections. Whether it could.
    pub fn jump_montage(&mut self, entity: Entity, slot: &str, section: &str) -> bool {
        // SAFETY: the strings are valid for their lengths.
        self.has_action()
            && unsafe {
                (self.api().montage_jump)(
                    self.raw.host,
                    entity.0,
                    slot.as_ptr().cast(),
                    slot.len(),
                    section.as_ptr().cast(),
                    section.len(),
                )
            }
    }

    /// Where a montage is.
    pub fn montage_state(&self, entity: Entity, montage: MontageId) -> MontageState {
        if !self.has_action() {
            return MontageState::Unknown;
        }
        // SAFETY: plain values.
        match unsafe { (self.api().montage_state)(self.raw.host, entity.0, montage.0) } {
            ACKEE_MONTAGE_PLAYING => MontageState::Playing,
            ACKEE_MONTAGE_COMPLETED => MontageState::Completed,
            ACKEE_MONTAGE_INTERRUPTED => MontageState::Interrupted,
            ACKEE_MONTAGE_STOPPED => MontageState::Stopped,
            _ => MontageState::Unknown,
        }
    }
}
