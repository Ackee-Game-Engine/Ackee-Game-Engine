//! Cinematics from gameplay (ABI 1.51, Phase 81): pausing, seeking and binding the sequences
//! [`Context::play_sequence`] starts (the same handles), playing one shot of a sequence alone,
//! the fade a sequence lays over the frame, cinematic rigs (`cine_camera` sections) and the take
//! recorder. Everything happens on the fixed tick, the same in every language and replay.
//!
//! On an older host every call does nothing and answers `false`, `None` or 0.

use ackee_script_api::*;

use crate::{Context, Entity, SequenceHandle};

/// A cinematic rig's keyable numbers, the `CineCamera` fields a sequence keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum CineControl {
    /// Where along its rail the camera is, 0 to 1 (`rail_position`).
    Rail = ACKEE_CINE_RAIL,
    /// The crane's turn about the vertical, degrees (`crane_yaw`).
    CraneYaw = ACKEE_CINE_CRANE_YAW,
    /// The crane's lift, degrees above the horizontal (`crane_lift`).
    CraneLift = ACKEE_CINE_CRANE_LIFT,
    /// The crane's arm, metres (`crane_arm`).
    CraneArm = ACKEE_CINE_CRANE_ARM,
    /// Metres added to the focus distance (`focus_offset`).
    FocusOffset = ACKEE_CINE_FOCUS_OFFSET,
    /// The handheld shake's scale, 1 as rigged (`shake_scale`).
    Shake = ACKEE_CINE_SHAKE,
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 cinematics calls.
    pub fn has_cinematics(&self) -> bool {
        self.api().abi_minor >= ACKEE_CINEMATICS_MINOR
    }

    /// Holds a playing sequence where it is (`paused`), or lets it go on: held, its moments and
    /// tracks stop moving and its fade, takes' poses and cameras stay. Paused before its first
    /// tick, it does not start until let go. False for a sequence not playing, in a parallel
    /// tick, and on an older host.
    pub fn pause_sequence(&mut self, sequence: SequenceHandle, paused: bool) -> bool {
        self.has_cinematics() && host_call!(self, sequence_pause, sequence.0, paused)
    }

    /// Jumps a playing sequence to `seconds`: on its next tick its tracks are written at that
    /// time and only the moments exactly at it happen, none of those skipped over; then it goes
    /// on from there (paused, it stays there). A time past its end ends it. False for a sequence
    /// not playing, a time that is not finite or below 0, in a parallel tick, and on an older
    /// host.
    pub fn seek_sequence(&mut self, sequence: SequenceHandle, seconds: f32) -> bool {
        self.has_cinematics() && host_call!(self, sequence_seek, sequence.0, seconds)
    }

    /// Before the sequence's first tick, plays every track naming `path` (and the paths under
    /// it, found under `entity`) on `entity` instead: a cutscene played on whichever character
    /// the player has. False once it has started, for a path none of its tracks names, a dead
    /// entity, in a parallel tick, and on an older host.
    pub fn bind_sequence(&mut self, sequence: SequenceHandle, path: &str, entity: Entity) -> bool {
        self.has_cinematics()
            && host_call!(self, sequence_bind, sequence.0, abi_str(path), entity.0)
    }

    /// Plays the shot `shot` of the `*.sequence.ron` at `path` alone: from the shot's start on
    /// the next fixed tick, stopped at its end (its [`Context::sequence_time`] is `None` from
    /// then). `None` for a sequence that does not load, a shot it has not got, in a parallel
    /// tick, and on an older host.
    pub fn play_shot(&mut self, path: &str, shot: &str) -> Option<SequenceHandle> {
        if !self.has_cinematics() {
            return None;
        }
        let handle = host_call!(self, sequence_play_shot, abi_str(path), abi_str(shot));
        (handle != 0).then_some(SequenceHandle(handle))
    }

    /// How far a sequence's fade covers the frame now, 0 (clear) to 1; 0 without one and on
    /// an older host.
    pub fn screen_fade(&self) -> f32 {
        if !self.has_cinematics() {
            return 0.0;
        }
        host_call!(self, sequence_fade)
    }

    /// Sets a keyable number of the cinematic rig on `camera`, as a sequence's track keys it;
    /// the camera moves on the next fixed step. False for an entity with no rig, a value that is
    /// not finite, and on an older host.
    pub fn set_cine_camera(&mut self, camera: Entity, control: CineControl, value: f32) -> bool {
        self.has_cinematics() && host_call!(self, cine_camera_set, camera.0, control as u32, value)
    }

    /// A keyable number of the cinematic rig on `camera`; `None` for an entity with no rig and
    /// on an older host.
    pub fn cine_camera(&self, camera: Entity, control: CineControl) -> Option<f32> {
        if !self.has_cinematics() {
            return None;
        }
        let value = host_call!(self, cine_camera_get, camera.0, control as u32);
        (!value.is_nan()).then_some(value)
    }

    /// Aims the rig on `camera` at the entity at the path `target` from the next fixed step, its
    /// aim closing most of the gap in `lag` seconds; an empty `target` stops it aiming. False for
    /// an entity with no rig, a lag that is not finite or below 0, and on an older host.
    pub fn cine_look_at(&mut self, camera: Entity, target: &str, lag: f32) -> bool {
        self.has_cinematics()
            && host_call!(self, cine_camera_look_at, camera.0, abi_str(target), lag)
    }

    /// Focuses the rig on `camera`'s lens on the entity at the path `target`, `offset` metres
    /// further, closing most of the gap in `lag` seconds; an empty `target` stops it focusing.
    /// False for an entity with no rig, an offset or a lag that is not finite (or a lag below 0),
    /// and on an older host.
    pub fn cine_focus_on(&mut self, camera: Entity, target: &str, offset: f32, lag: f32) -> bool {
        self.has_cinematics()
            && host_call!(
                self,
                cine_camera_focus_on,
                camera.0,
                abi_str(target),
                offset,
                lag
            )
    }

    /// Starts recording a take of the entities at the paths `targets` (none: every named
    /// top-level entity): their transforms and the camera, at the end of every fixed tick. False
    /// while a take records, in a parallel tick, and on an older host.
    pub fn record_take(&mut self, targets: &[&str]) -> bool {
        if !self.has_cinematics() {
            return false;
        }
        let targets: Vec<AckeeStr> = targets.iter().map(|t| abi_str(t)).collect();
        host_call!(self, take_record_start, targets.as_ptr(), targets.len())
    }

    /// Stops the take and writes it to `path` under the save directory as a sequence (relative,
    /// without `..`, ending in `.sequence.ron`). False with no take recording, for such a path
    /// (which leaves it recording), in a parallel tick, and on an older host.
    pub fn stop_take(&mut self, path: &str) -> bool {
        self.has_cinematics() && host_call!(self, take_record_stop, abi_str(path))
    }
}
