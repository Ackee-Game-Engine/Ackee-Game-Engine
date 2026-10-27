//! Keyed float curves with tangents (Phase 80a, 80d; a crate of its own since Phase 81a): what
//! a clip's float curves are made of (a weapon's trail, a foot's planted weight, a material's
//! glow keyed with the motion), what the editor's pose keying writes each control's channels
//! as, and what a sequence's curve tracks key a field with.
//!
//! A [`Curve`] is keys in time order, each with a value and how the curve leaves and enters
//! it ([`TangentMode`]). Between two keys the curve is a cubic Hermite segment from the first
//! key's out-slope to the second's in-slope, so an eased key arrives as the curve and not as
//! the straight line between keys. *Auto* tangents are Catmull-Rom slopes clamped flat at a
//! local extreme, so an automatic curve never overshoots the keys it passes through. Before
//! the first key and after the last the curve holds. Evaluation is plain `f32` arithmetic in a
//! fixed order, so a curve reads the same bits on every machine.
//!
//! It lives below both `ackee_anim` (which re-exports it as `ackee_anim::curve`) and
//! `ackee_scene` (whose sequences key fields with it), and needs nothing but serde.

use serde::{Deserialize, Serialize};

/// How a key's tangents are found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TangentMode {
    /// Smooth through the key, flat where the key is a peak or a trough.
    #[default]
    Auto,
    /// Flat in and out: the curve eases in and out of the key.
    Flat,
    /// Straight to the neighbouring keys.
    Linear,
    /// The key's value is held until the next key.
    Step,
    /// The slopes written in the key (`in_tangent`, `out_tangent`, units per second).
    Free,
}

fn is_auto(mode: &TangentMode) -> bool {
    *mode == TangentMode::Auto
}

fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

/// One key of a curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurveKey {
    /// Seconds.
    pub time: f32,
    pub value: f32,
    #[serde(default, skip_serializing_if = "is_auto")]
    pub mode: TangentMode,
    /// The slope arriving at the key, units per second; read in [`TangentMode::Free`] only.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub in_tangent: f32,
    /// The slope leaving the key; read in [`TangentMode::Free`] only.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub out_tangent: f32,
}

impl CurveKey {
    /// A key with automatic tangents.
    pub fn new(time: f32, value: f32) -> Self {
        Self {
            time,
            value,
            mode: TangentMode::Auto,
            in_tangent: 0.0,
            out_tangent: 0.0,
        }
    }
}

/// Keys in time order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Curve {
    pub keys: Vec<CurveKey>,
}

/// Two keys closer than this are the same key.
pub const SAME_TIME: f32 = 1e-4;

impl Curve {
    /// A curve of these keys, sorted by time.
    pub fn new(mut keys: Vec<CurveKey>) -> Self {
        keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        Self { keys }
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Sets a key at `time`: the key already there (within [`SAME_TIME`]) takes the value and
    /// keeps its tangents; otherwise a new automatic key goes in its place in time. Returns the
    /// key's index.
    pub fn set_key(&mut self, time: f32, value: f32) -> usize {
        if let Some(index) = self.key_at(time) {
            self.keys[index].value = value;
            return index;
        }
        let index = self.keys.partition_point(|k| k.time < time);
        self.keys.insert(index, CurveKey::new(time, value));
        index
    }

    /// The key at `time`, within [`SAME_TIME`].
    pub fn key_at(&self, time: f32) -> Option<usize> {
        self.keys
            .iter()
            .position(|k| (k.time - time).abs() <= SAME_TIME)
    }

    /// Takes away the key at `index`, if there is one.
    pub fn remove_key(&mut self, index: usize) -> Option<CurveKey> {
        (index < self.keys.len()).then(|| self.keys.remove(index))
    }

    /// Moves a key in time, keeping the keys in order; returns its new index.
    pub fn move_key(&mut self, index: usize, time: f32) -> Option<usize> {
        let mut key = self.remove_key(index)?;
        key.time = time;
        let at = self.keys.partition_point(|k| k.time < time);
        self.keys.insert(at, key);
        Some(at)
    }

    /// The slopes arriving at and leaving key `i`, units per second.
    pub fn slopes(&self, i: usize) -> (f32, f32) {
        let keys = &self.keys;
        let Some(key) = keys.get(i) else {
            return (0.0, 0.0);
        };
        let previous = i.checked_sub(1).and_then(|p| keys.get(p));
        let next = keys.get(i + 1);
        let slope = |a: &CurveKey, b: &CurveKey| {
            let span = b.time - a.time;
            if span > 0.0 {
                (b.value - a.value) / span
            } else {
                0.0
            }
        };
        match key.mode {
            TangentMode::Free => (key.in_tangent, key.out_tangent),
            TangentMode::Flat | TangentMode::Step => (0.0, 0.0),
            TangentMode::Linear => (
                previous.map_or(0.0, |p| slope(p, key)),
                next.map_or(0.0, |n| slope(key, n)),
            ),
            TangentMode::Auto => {
                let s = match (previous, next) {
                    (Some(p), Some(n)) => {
                        let rising = key.value - p.value;
                        let falling = n.value - key.value;
                        // A peak or a trough stays flat, so the curve does not overshoot it.
                        if rising * falling <= 0.0 {
                            0.0
                        } else {
                            slope(p, n)
                        }
                    }
                    _ => 0.0,
                };
                (s, s)
            }
        }
    }

    /// The curve's value at `time`.
    pub fn evaluate(&self, time: f32) -> f32 {
        let keys = &self.keys;
        let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
            return 0.0;
        };
        if time <= first.time {
            return first.value;
        }
        if time >= last.time {
            return last.value;
        }
        let i = keys.partition_point(|k| k.time <= time).saturating_sub(1);
        let (a, b) = (keys[i], keys[i + 1]);
        if a.mode == TangentMode::Step {
            return a.value;
        }
        let span = b.time - a.time;
        if span <= 0.0 {
            return b.value;
        }
        let t = (time - a.time) / span;
        let (_, out) = self.slopes(i);
        let (into, _) = self.slopes(i + 1);
        let (t2, t3) = (t * t, t * t * t);
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        h00 * a.value + h10 * span * out + h01 * b.value + h11 * span * into
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_passes_through_its_keys_and_holds_outside_them() {
        let curve = Curve::new(vec![
            CurveKey::new(0.5, 2.0),
            CurveKey::new(0.0, 0.0),
            CurveKey::new(1.0, 1.0),
        ]);
        assert_eq!(curve.keys[0].time, 0.0, "sorted");
        for key in &curve.keys {
            assert!((curve.evaluate(key.time) - key.value).abs() < 1e-6);
        }
        assert_eq!(curve.evaluate(-1.0), 0.0);
        assert_eq!(curve.evaluate(5.0), 1.0);
    }

    #[test]
    fn auto_tangents_do_not_overshoot_a_peak() {
        let curve = Curve::new(vec![
            CurveKey::new(0.0, 0.0),
            CurveKey::new(0.5, 1.0),
            CurveKey::new(1.0, 0.0),
        ]);
        let mut highest = 0.0f32;
        for i in 0..=100 {
            highest = highest.max(curve.evaluate(i as f32 / 100.0));
        }
        assert!(highest <= 1.0 + 1e-6, "{highest}");
    }

    #[test]
    fn linear_step_and_free_tangents() {
        let mut curve = Curve::new(vec![CurveKey::new(0.0, 0.0), CurveKey::new(1.0, 1.0)]);
        curve.keys[0].mode = TangentMode::Linear;
        curve.keys[1].mode = TangentMode::Linear;
        assert!((curve.evaluate(0.25) - 0.25).abs() < 1e-6);
        curve.keys[0].mode = TangentMode::Step;
        assert_eq!(curve.evaluate(0.9), 0.0);
        curve.keys[0].mode = TangentMode::Free;
        curve.keys[0].out_tangent = 4.0;
        curve.keys[1].mode = TangentMode::Flat;
        // Leaving steeply: above the straight line early on.
        assert!(curve.evaluate(0.1) > 0.2);
    }

    #[test]
    fn keys_are_set_moved_and_removed_in_order() {
        let mut curve = Curve::default();
        assert_eq!(curve.set_key(1.0, 1.0), 0);
        assert_eq!(curve.set_key(0.0, 0.0), 0);
        assert_eq!(curve.set_key(1.0, 3.0), 1, "the same key takes the value");
        assert_eq!(curve.keys.len(), 2);
        assert_eq!(curve.move_key(0, 2.0), Some(1));
        assert_eq!(curve.keys[1].value, 0.0);
        assert!(curve.remove_key(0).is_some());
        assert_eq!(curve.keys.len(), 1);
        let text = ron::to_string(&curve).unwrap();
        assert_eq!(ron::from_str::<Curve>(&text).unwrap(), curve);
    }
}
