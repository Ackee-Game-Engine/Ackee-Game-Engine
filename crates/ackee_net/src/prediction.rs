//! Client prediction: the pieces a client uses to simulate its own entities ahead of the
//! server and to put them right when the server disagrees.
//!
//! A predicted entity is one the client owns with [`Predict::Owner`]. Each tick the client
//! records the replicated values of its predicted entities ([`PredictionHistory`]). When an
//! authoritative snapshot for tick `T` arrives, the values it carries are compared with the
//! record at `T` ([`values_match`], with tolerances that absorb quantization). On a
//! mismatch the engine restores the snapshot's state at `T` and re-simulates the ticks since,
//! replaying the commands it sent, up to [`MAX_RESIMULATE_TICKS`]. The jump that leaves on
//! screen is hidden by a [`Smoothing`] offset that decays over a fraction of a second.
//!
//! The [`Ownership`] message tells clients who owns a replicated entity, since a client can
//! only predict what it knows to be its own.
//!
//! [`Predict::Owner`]: crate::replicated::Predict::Owner

use std::collections::VecDeque;

use ackee_core::math::{Quat, Vec3};
use ackee_reflect::PropertyValue;
use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use crate::ids::NetId;
use crate::replicated::Owner;
use crate::snapshot::EntityValues;
use crate::transport::PeerId;
use crate::wire;

/// The most ticks a client re-simulates after a correction. Further behind than this it
/// takes the server's state as it is.
pub const MAX_RESIMULATE_TICKS: u64 = 16;
/// Ticks of history kept: the re-simulation window with room for the snapshot delay.
pub const HISTORY_TICKS: usize = 64;
/// Position and float tolerance when comparing a prediction with the server (quantization
/// is a millimetre and a few millimetres per second).
pub const FLOAT_TOLERANCE: f32 = 0.02;
/// The smallest rotation difference that counts (a quaternion dot product below this).
pub const ROTATION_TOLERANCE: f32 = 0.9995;
/// How long a visual correction takes to fade, in seconds (an exponential decay's time
/// constant).
pub const SMOOTHING_SECONDS: f32 = 0.1;
/// Offsets below this are dropped (a millimetre, a hundredth of a degree).
const SMOOTHING_EPSILON: f32 = 0.001;

/// The replicated values of the predicted entities after each tick.
#[derive(Debug, Default)]
pub struct PredictionHistory {
    ticks: VecDeque<(u64, Vec<(NetId, EntityValues)>)>,
}

impl PredictionHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the state after `tick` (replacing a record of the same tick).
    pub fn record(&mut self, tick: u64, states: Vec<(NetId, EntityValues)>) {
        self.ticks.retain(|(t, _)| *t != tick);
        let at = self.ticks.partition_point(|(t, _)| *t < tick);
        self.ticks.insert(at, (tick, states));
        while self.ticks.len() > HISTORY_TICKS {
            self.ticks.pop_front();
        }
    }

    /// The state of `id` after `tick`, if recorded.
    pub fn state(&self, tick: u64, id: NetId) -> Option<&EntityValues> {
        let (_, states) = self.ticks.iter().find(|(t, _)| *t == tick)?;
        states.iter().find(|(e, _)| *e == id).map(|(_, v)| v)
    }

    pub fn has_tick(&self, tick: u64) -> bool {
        self.ticks.iter().any(|(t, _)| *t == tick)
    }

    /// Moves every recorded world position by `-delta`: the world was rebased (Phase 55c),
    /// and a prediction made before it is compared with the server's state after it.
    pub fn shift_positions(
        &mut self,
        registry: &crate::registry::ReplicationRegistry,
        delta: [f32; 3],
    ) {
        for (_, states) in &mut self.ticks {
            for (_, values) in states {
                registry.shift_positions(values, delta);
            }
        }
    }

    /// Drops records older than `tick`.
    pub fn forget_before(&mut self, tick: u64) {
        self.ticks.retain(|(t, _)| *t >= tick);
    }

    pub fn len(&self) -> usize {
        self.ticks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ticks.is_empty()
    }
}

fn floats_match(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| (x - y).abs() <= FLOAT_TOLERANCE)
}

/// Whether two values agree within the tolerances a snapshot's quantization allows.
pub fn value_matches(a: &PropertyValue, b: &PropertyValue) -> bool {
    match (a, b) {
        (PropertyValue::F32(x), PropertyValue::F32(y)) => (x - y).abs() <= FLOAT_TOLERANCE,
        (PropertyValue::F64(x), PropertyValue::F64(y)) => {
            (x - y).abs() <= f64::from(FLOAT_TOLERANCE)
        }
        (PropertyValue::Vec2(x), PropertyValue::Vec2(y)) => floats_match(x, y),
        (PropertyValue::Vec3(x), PropertyValue::Vec3(y)) => floats_match(x, y),
        (PropertyValue::Vec4(x), PropertyValue::Vec4(y))
        | (PropertyValue::Color(x), PropertyValue::Color(y)) => floats_match(x, y),
        (PropertyValue::Quat(x), PropertyValue::Quat(y)) => {
            Quat::from_array(*x).dot(Quat::from_array(*y)).abs() >= ROTATION_TOLERANCE
        }
        (PropertyValue::Array(x), PropertyValue::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| value_matches(a, b))
        }
        (PropertyValue::Struct(x), PropertyValue::Struct(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((na, a), (nb, b))| na == nb && value_matches(a, b))
        }
        _ => a == b,
    }
}

/// Whether the server's values for an entity agree with a prediction: every component the
/// server sent must be in the prediction with matching fields.
pub fn values_match(predicted: &EntityValues, authoritative: &EntityValues) -> bool {
    authoritative.iter().all(|(component, fields)| {
        predicted
            .iter()
            .find(|(c, _)| c == component)
            .is_some_and(|(_, mine)| {
                mine.len() == fields.len()
                    && mine.iter().zip(fields).all(|(a, b)| value_matches(a, b))
            })
    })
}

/// Counts of what prediction did, for stats overlays and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PredictionStats {
    /// Snapshot ticks compared with a prediction.
    pub checks: u64,
    /// Snapshots that disagreed (mispredictions).
    pub corrections: u64,
    /// Ticks simulated again after corrections.
    pub resimulated_ticks: u64,
    /// Corrections too far behind to re-simulate: the server's state was taken as is.
    pub snapped: u64,
    /// Snapshots taken over without a prediction to compare (an entity just became
    /// predicted): restored and re-simulated like a correction, but no misprediction.
    pub adopted: u64,
}

/// The difference between where an entity was shown and where a correction put it,
/// fading out so the correction is not a jump on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Smoothing {
    pub translation: Vec3,
    pub rotation: Quat,
}

impl Smoothing {
    /// The offset that shows `shown` where the entity now is at `actual`.
    pub fn between(
        shown_translation: Vec3,
        shown_rotation: Quat,
        actual_translation: Vec3,
        actual_rotation: Quat,
    ) -> Self {
        Self {
            translation: shown_translation - actual_translation,
            rotation: (shown_rotation * actual_rotation.inverse()).normalize(),
        }
    }

    /// Fades the offset by `seconds` of elapsed time; `false` once it is gone.
    pub fn decay(&mut self, seconds: f32) -> bool {
        let keep = (-seconds / SMOOTHING_SECONDS).exp();
        self.translation *= keep;
        self.rotation = Quat::IDENTITY.slerp(self.rotation, keep).normalize();
        self.translation.length() > SMOOTHING_EPSILON
            || self.rotation.dot(Quat::IDENTITY).abs() < 1.0 - SMOOTHING_EPSILON * 0.01
    }

    /// `actual` with the offset applied, for showing.
    pub fn apply(&self, actual_translation: Vec3, actual_rotation: Quat) -> (Vec3, Quat) {
        (
            actual_translation + self.translation,
            (self.rotation * actual_rotation).normalize(),
        )
    }
}

/// Who owns a replicated entity, sent to clients when it changes (reliable ordered).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ownership {
    pub tick: u64,
    pub id: NetId,
    pub owner: Owner,
}

impl Ownership {
    pub fn encode(&self) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::OWNER), 8);
        writer.write_varint(self.tick);
        writer.write_varint(u64::from(self.id.0));
        writer.write_varint(match self.owner {
            Owner::Server => 0,
            Owner::Client(peer) => peer.0,
        });
        writer.finish()
    }

    /// Decodes an ownership message; `None` for another kind of message.
    pub fn decode(bytes: &[u8]) -> Option<Result<Ownership, DecodeError>> {
        let mut reader = BitReader::new(bytes);
        if reader.read_bits(8).ok()? != u64::from(wire::OWNER) {
            return None;
        }
        Some((|| {
            let tick = reader.read_varint()?;
            let id = NetId(
                u32::try_from(reader.read_varint()?).map_err(|_| DecodeError::Invalid("net id"))?,
            );
            let owner = match reader.read_varint()? {
                0 => Owner::Server,
                peer => Owner::Client(PeerId(peer)),
            };
            Ok(Ownership { tick, id, owner })
        })())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(a: i32, x: f32) -> EntityValues {
        vec![(
            0,
            vec![PropertyValue::I32(a), PropertyValue::Vec3([x, 0.0, 0.0])],
        )]
    }

    #[test]
    fn history_keeps_the_latest_ticks_in_order() {
        let mut history = PredictionHistory::new();
        for tick in (1..=70).rev() {
            history.record(tick, vec![(NetId(1), values(tick as i32, 0.0))]);
        }
        assert_eq!(history.len(), HISTORY_TICKS);
        assert!(!history.has_tick(1), "the oldest fell off");
        assert!(history.has_tick(70));
        assert_eq!(
            history.state(50, NetId(1)).unwrap()[0].1[0],
            PropertyValue::I32(50)
        );
        assert!(history.state(50, NetId(2)).is_none());
        history.record(50, vec![(NetId(1), values(-1, 0.0))]);
        assert_eq!(
            history.state(50, NetId(1)).unwrap()[0].1[0],
            PropertyValue::I32(-1)
        );
        history.forget_before(60);
        assert!(!history.has_tick(59) && history.has_tick(60));
        assert_eq!(history.len(), 11);
    }

    #[test]
    fn matching_allows_quantization_but_not_disagreement() {
        assert!(values_match(&values(3, 1.0), &values(3, 1.015)));
        assert!(!values_match(&values(3, 1.0), &values(3, 1.05)));
        assert!(!values_match(&values(3, 1.0), &values(4, 1.0)));
        assert!(
            values_match(&values(3, 1.0), &Vec::new()),
            "the server sent nothing to disagree with"
        );
        assert!(
            !values_match(&Vec::new(), &values(3, 1.0)),
            "a component the prediction lacks"
        );
        let a = PropertyValue::Quat(Quat::from_rotation_y(0.0).to_array());
        let b = PropertyValue::Quat(Quat::from_rotation_y(0.01).to_array());
        let c = PropertyValue::Quat(Quat::from_rotation_y(0.2).to_array());
        assert!(value_matches(&a, &b) && !value_matches(&a, &c));
        assert!(value_matches(
            &PropertyValue::Struct(vec![("v".into(), PropertyValue::F32(1.0))]),
            &PropertyValue::Struct(vec![("v".into(), PropertyValue::F32(1.01))])
        ));
        assert!(!value_matches(
            &PropertyValue::Bool(true),
            &PropertyValue::Bool(false)
        ));
    }

    #[test]
    fn smoothing_fades_out() {
        let mut smoothing = Smoothing::between(
            Vec3::new(1.0, 0.0, 0.0),
            Quat::from_rotation_y(0.5),
            Vec3::ZERO,
            Quat::IDENTITY,
        );
        assert!((smoothing.translation.x - 1.0).abs() < 1e-6);
        let (shown, rotation) = smoothing.apply(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY);
        assert!((shown.x - 6.0).abs() < 1e-6);
        assert!((rotation.dot(Quat::from_rotation_y(0.5)).abs() - 1.0).abs() < 1e-5);
        assert!(smoothing.decay(0.1));
        assert!(
            (smoothing.translation.x - (-1.0f32).exp()).abs() < 1e-4,
            "{}",
            smoothing.translation.x
        );
        let mut steps = 0;
        while smoothing.decay(1.0 / 60.0) {
            steps += 1;
            assert!(steps < 120, "should be gone within two seconds");
        }
        assert!(smoothing.translation.length() <= SMOOTHING_EPSILON);
    }

    #[test]
    fn ownership_round_trips() {
        for owner in [Owner::Server, Owner::Client(PeerId(9))] {
            let message = Ownership {
                tick: 7,
                id: NetId(42),
                owner,
            };
            let bytes = message.encode();
            assert_eq!(wire::kind(&bytes), Some(wire::OWNER));
            assert_eq!(Ownership::decode(&bytes).unwrap().unwrap(), message);
            assert!(Ownership::decode(&bytes[..2]).unwrap().is_err());
        }
        assert!(Ownership::decode(&[wire::ACK, 0]).is_none());
    }
}
