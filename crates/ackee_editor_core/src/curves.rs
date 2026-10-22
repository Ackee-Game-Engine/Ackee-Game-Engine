//! Editing curves and gradients (Phase 41f): what the editor's one curve widget does to a
//! [`CurveDesc`] or a [`GradientDesc`], here so it is tested headless and shared by every panel
//! that draws one -- particles now, the sequencer's tracks later (Phase 42).
//!
//! Keys stay sorted by `t` and inside 0 to 1 after every edit, a key dragged past a neighbour
//! changes places with it (its new index is returned, so a drag can follow it), and a curve or
//! gradient never loses its last key.

use ackee_engine::scene::format::{CurveDesc, CurveKey, GradientDesc, GradientKey};

fn clamp_t(t: f32) -> f32 {
    if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) }
}

/// Sorts the keys by `t`, keeping keys at the same `t` in the order they were.
fn sorted<K>(keys: &mut [K], t: impl Fn(&K) -> f32) {
    keys.sort_by(|a, b| t(a).total_cmp(&t(b)));
}

/// Where a key that was at `index` went after a sort that moved it.
fn find<K: PartialEq>(keys: &[K], key: &K) -> usize {
    keys.iter().position(|k| k == key).unwrap_or(0)
}

/// Adds a key at `t` with `value`, returning its index.
pub fn insert_key(curve: &mut CurveDesc, t: f32, value: f32) -> usize {
    let key = CurveKey {
        t: clamp_t(t),
        value,
    };
    curve.keys.push(key);
    sorted(&mut curve.keys, |k| k.t);
    find(&curve.keys, &key)
}

/// Adds a key on the curve where it already is at `t`: a new handle that changes nothing yet.
pub fn split_at(curve: &mut CurveDesc, t: f32) -> usize {
    let value = if curve.keys.is_empty() {
        0.0
    } else {
        curve.sample(clamp_t(t))
    };
    insert_key(curve, t, value)
}

/// Where a key moved to `to` goes among `keys` (which no longer hold it): after any key
/// already at that time, whichever way it came, so the key that was there keeps its place and
/// an end key stays the end.
fn place<K>(keys: &[K], to: f32, t: impl Fn(&K) -> f32) -> usize {
    keys.partition_point(|k| t(k) <= to)
}

/// Moves key `index` to `t` and `value`, returning where it is now.
pub fn move_key(curve: &mut CurveDesc, index: usize, t: f32, value: f32) -> usize {
    if index >= curve.keys.len() {
        return index;
    }
    curve.keys.remove(index);
    let key = CurveKey {
        t: clamp_t(t),
        value,
    };
    let at = place(&curve.keys, key.t, |k| k.t);
    curve.keys.insert(at, key);
    at
}

/// Removes key `index`, unless it is the last one. Whether it went.
pub fn remove_key(curve: &mut CurveDesc, index: usize) -> bool {
    if curve.keys.len() <= 1 || index >= curve.keys.len() {
        return false;
    }
    curve.keys.remove(index);
    true
}

/// The values a widget should show the curve between: its keys' lowest and highest, widened to
/// include 0 and 1, and never empty.
pub fn value_range(curve: &CurveDesc) -> (f32, f32) {
    let (low, high) = curve.keys.iter().fold((0.0f32, 1.0f32), |(low, high), k| {
        (low.min(k.value), high.max(k.value))
    });
    if high - low < 1e-3 {
        (low, low + 1.0)
    } else {
        (low, high)
    }
}

/// Adds a gradient key at `t` in `color`, returning its index.
pub fn insert_color(gradient: &mut GradientDesc, t: f32, color: [f32; 4]) -> usize {
    let key = GradientKey {
        t: clamp_t(t),
        color,
    };
    gradient.keys.push(key);
    sorted(&mut gradient.keys, |k| k.t);
    find(&gradient.keys, &key)
}

/// Adds a gradient key in the colour the gradient already has at `t`.
pub fn split_color_at(gradient: &mut GradientDesc, t: f32) -> usize {
    let color = if gradient.keys.is_empty() {
        [1.0; 4]
    } else {
        gradient.sample(clamp_t(t))
    };
    insert_color(gradient, t, color)
}

/// Moves gradient key `index` to `t`, returning where it is now.
pub fn move_color(gradient: &mut GradientDesc, index: usize, t: f32) -> usize {
    if index >= gradient.keys.len() {
        return index;
    }
    let mut key = gradient.keys.remove(index);
    key.t = clamp_t(t);
    let at = place(&gradient.keys, key.t, |k| k.t);
    gradient.keys.insert(at, key);
    at
}

/// Removes gradient key `index`, unless it is the last one. Whether it went.
pub fn remove_color(gradient: &mut GradientDesc, index: usize) -> bool {
    if gradient.keys.len() <= 1 || index >= gradient.keys.len() {
        return false;
    }
    gradient.keys.remove(index);
    true
}

/// A curve that is the straight line from `start` to `end`: what an emitter's two-number
/// setting becomes when a curve is first asked for, so turning one on changes nothing.
pub fn line(start: f32, end: f32) -> CurveDesc {
    CurveDesc::new(&[(0.0, start), (1.0, end)])
}

/// The gradient from `start` to `end`, for the same reason.
pub fn color_line(start: [f32; 4], end: [f32; 4]) -> GradientDesc {
    GradientDesc::new(&[(0.0, start), (1.0, end)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_stay_sorted_and_inside_the_life() {
        let mut curve = line(1.0, 0.0);
        assert_eq!(insert_key(&mut curve, 0.5, 2.0), 1);
        // Moved onto the first key's t, it goes after it.
        assert_eq!(move_key(&mut curve, 1, 0.0, 2.0), 1);
        assert_eq!(insert_key(&mut curve, 0.2, 5.0), 2);
        // Dragged past its neighbour, a key changes places and the drag follows it.
        let moved = move_key(&mut curve, 1, 0.5, 2.0);
        assert_eq!(moved, 2);
        assert_eq!(curve.keys[2], CurveKey { t: 0.5, value: 2.0 });
        assert!(curve.keys.windows(2).all(|w| w[0].t <= w[1].t));
        assert_eq!(insert_key(&mut curve, 7.0, 3.0), 4, "clamped to the end");
        assert_eq!(curve.keys[4].t, 1.0);
        assert_eq!(
            move_key(&mut curve, 2, f32::NAN, 2.0),
            1,
            "NaN goes to the start"
        );
    }

    #[test]
    fn splitting_changes_nothing_and_the_last_key_stays() {
        let mut curve = line(0.0, 4.0);
        let before: Vec<f32> = (0..=10).map(|i| curve.sample(i as f32 / 10.0)).collect();
        split_at(&mut curve, 0.25);
        let after: Vec<f32> = (0..=10).map(|i| curve.sample(i as f32 / 10.0)).collect();
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() < 1e-5);
        }
        assert!(remove_key(&mut curve, 0));
        assert!(remove_key(&mut curve, 0));
        assert!(!remove_key(&mut curve, 0), "a curve keeps its last key");
        assert_eq!(curve.keys.len(), 1);
        assert_eq!(value_range(&line(2.0, 2.0)), (0.0, 2.0));
        assert_eq!(value_range(&line(-3.0, 0.5)), (-3.0, 1.0));
    }

    #[test]
    fn gradients_edit_the_same_way() {
        let mut gradient = color_line([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        let middle = split_color_at(&mut gradient, 0.5);
        assert_eq!(middle, 1);
        let [r, _, b, _] = gradient.keys[1].color;
        assert!(
            (r - 0.5).abs() < 1e-5 && (b - 0.5).abs() < 1e-5,
            "the colour already there"
        );
        assert_eq!(
            move_color(&mut gradient, 1, 1.5),
            2,
            "clamped to the end, after it"
        );
        assert!(remove_color(&mut gradient, 2));
        assert!(remove_color(&mut gradient, 1));
        assert!(!remove_color(&mut gradient, 0));
        assert_eq!(insert_color(&mut gradient, 0.3, [0.0; 4]), 1);
    }
}
