//! Sync markers: where in a clip a foot lands (or anything else a clip author names), so that
//! clips whose feet land at different moments can still be played in step.
//!
//! A clip with markers has a *sync phase* besides its time. The markers split the cycle into
//! segments, and the phase runs from 0 to 1 through them at an even rate per segment: with
//! `LeftFoot` at 0.1 s and `RightFoot` at 0.6 s of a 1 s walk, phase 0 is the left foot
//! landing and phase 0.5 the right. Two clips with the same markers in the same order are at
//! the same point of their stride at the same phase, however their contacts are spaced; that
//! is what blend spaces and sync groups advance (see `graph.rs`).
//!
//! Phase 0 is the first marker, in time, of the alphabetically first name, so that every
//! clip carrying the same names agrees on where its cycle begins without being told.
//!
//! Markers come from the character asset, or are found from the feet: [`foot_markers`] looks
//! for where each foot comes down, from its height and its speed over the ground.

use ackee_asset::animation::{AnimationClip, Skeleton};
use glam::Vec3;

/// The marker names [`foot_markers`] gives.
pub const LEFT_FOOT: &str = "LeftFoot";
pub const RIGHT_FOOT: &str = "RightFoot";

/// A named point of a clip's cycle.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncMarker {
    /// Seconds from the clip's start.
    pub time: f32,
    pub name: String,
}

/// A clip's markers in the order its sync phase visits them.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncTrack {
    names: Vec<String>,
    /// Marker times from phase 0 on, increasing: each is in `[times[0], times[0] + duration)`.
    times: Vec<f32>,
    duration: f32,
}

impl SyncTrack {
    /// The track of a clip `duration` seconds long. `None` without markers or without length.
    pub fn new(markers: &[SyncMarker], duration: f32) -> Option<Self> {
        if markers.is_empty() || duration <= 0.0 || !duration.is_finite() {
            return None;
        }
        let mut sorted: Vec<(f32, &str)> = markers
            .iter()
            .filter(|m| m.time.is_finite())
            .map(|m| (m.time.rem_euclid(duration), m.name.as_str()))
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        // `min_by` keeps the first of equals: the earliest marker of the first name.
        let anchor = sorted
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.1.cmp(b.1.1))
            .map(|(index, _)| index)?;
        sorted.rotate_left(anchor);
        let start = sorted[0].0;
        Some(Self {
            names: sorted.iter().map(|(_, name)| (*name).to_owned()).collect(),
            times: sorted
                .iter()
                .map(|(time, _)| if *time < start { time + duration } else { *time })
                .collect(),
            duration,
        })
    }

    /// The markers' names from phase 0 on. Two tracks with the same names can be synced.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// How long each segment is, from each marker to the next (the last to the first,
    /// around the loop).
    pub fn segments(&self) -> impl Iterator<Item = f32> + '_ {
        let n = self.times.len();
        (0..n).map(move |k| self.segment_end(k) - self.times[k])
    }

    fn segment_end(&self, k: usize) -> f32 {
        self.times
            .get(k + 1)
            .copied()
            .unwrap_or(self.times[0] + self.duration)
    }

    /// The clip time at a sync phase.
    pub fn time_at(&self, phase: f32) -> f32 {
        let n = self.times.len();
        let position = phase.rem_euclid(1.0) * n as f32;
        let k = (position.floor() as usize).min(n - 1);
        let fraction = (position - k as f32).clamp(0.0, 1.0);
        let start = self.times[k];
        let time = start + fraction * (self.segment_end(k) - start);
        time.rem_euclid(self.duration)
    }

    /// The sync phase at a clip time.
    pub fn phase_at(&self, time: f32) -> f32 {
        let n = self.times.len();
        let mut time = time.rem_euclid(self.duration);
        if time < self.times[0] {
            time += self.duration;
        }
        let k = self.times.iter().rposition(|&t| t <= time).unwrap_or(0);
        let length = self.segment_end(k) - self.times[k];
        let fraction = if length > 0.0 {
            ((time - self.times[k]) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        ((k as f32 + fraction) / n as f32).rem_euclid(1.0)
    }
}

/// Moves a sync phase on by `seconds` through segments `lengths` seconds long (a blend of
/// several clips' segments, normally). Backwards moves are taken modulo the cycle.
pub fn advance_segments(phase: f32, seconds: f32, lengths: &[f32]) -> f32 {
    let n = lengths.len();
    let cycle: f32 = lengths.iter().sum();
    if n == 0 || cycle <= 0.0 || !seconds.is_finite() {
        return phase;
    }
    let mut remaining = seconds.rem_euclid(cycle);
    let mut position = phase.rem_euclid(1.0) * n as f32;
    // Each pass finishes a segment or stops inside one; the cycle bounds the passes.
    for _ in 0..=n {
        let k = (position.floor() as usize).min(n - 1);
        let fraction = position - k as f32;
        let left = (1.0 - fraction) * lengths[k];
        if remaining < left {
            position = k as f32 + fraction + remaining / lengths[k];
            break;
        }
        remaining -= left;
        position = if k + 1 == n { 0.0 } else { (k + 1) as f32 };
    }
    (position / n as f32).rem_euclid(1.0)
}

/// Where each foot comes down in a clip, as `LeftFoot` and `RightFoot` markers.
///
/// The clip is sampled at 60 Hz around its cycle. Each foot gets a score per sample, its
/// height above its lowest point plus half its speed relative to `root` over the ground, both
/// as fractions of their range over the clip, and is on the ground where the score is in the
/// bottom quarter of its range. A marker goes where a stretch on the ground begins, placed
/// between samples where the score crosses the threshold. A foot that never leaves the ground
/// (or never touches it) gets none.
pub fn foot_markers(
    skeleton: &Skeleton,
    clip: &AnimationClip,
    feet: [Option<usize>; 2],
    root: Option<usize>,
) -> Vec<SyncMarker> {
    let duration = clip.duration;
    if duration <= 0.0 || !duration.is_finite() {
        return Vec::new();
    }
    let samples = ((duration * 60.0).ceil() as usize).max(8);
    let step = duration / samples as f32;
    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let positions: Vec<Vec<Vec3>> = (0..samples)
        .map(|i| {
            let mut joints = skeleton.rest_pose();
            clip.sample(i as f32 * step, &mut joints);
            skeleton
                .global_poses(&joints)
                .iter()
                .map(|m| m.transform_point3(Vec3::ZERO))
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for (foot, name) in feet.into_iter().zip([LEFT_FOOT, RIGHT_FOOT]) {
        let Some(foot) = foot.filter(|&f| f < skeleton.joints.len()) else {
            continue;
        };
        let relative = |i: usize| {
            let p = positions[i][foot];
            match root {
                Some(root) if root < skeleton.joints.len() => p - flat(positions[i][root]),
                _ => p,
            }
        };
        let heights: Vec<f32> = (0..samples).map(|i| positions[i][foot].y).collect();
        let speeds: Vec<f32> = (0..samples)
            .map(|i| {
                let next = (i + 1) % samples;
                flat(relative(next) - relative(i)).length() / step
            })
            .collect();
        let range = |values: &[f32]| {
            let low = values.iter().copied().fold(f32::INFINITY, f32::min);
            let high = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            (low, (high - low).max(1e-6))
        };
        let (low_h, span_h) = range(&heights);
        let (low_s, span_s) = range(&speeds);
        let scores: Vec<f32> = (0..samples)
            .map(|i| (heights[i] - low_h) / span_h + 0.5 * (speeds[i] - low_s) / span_s)
            .collect();
        let (low, span) = range(&scores);
        if span <= 1e-4 {
            continue;
        }
        let threshold = low + 0.25 * span;
        for i in 0..samples {
            let previous = (i + samples - 1) % samples;
            let (before, now) = (scores[previous], scores[i]);
            if before > threshold && now <= threshold {
                let t = (before - threshold) / (before - now);
                let time = (previous as f32 + t) * step;
                out.push(SyncMarker {
                    time: time.rem_euclid(duration),
                    name: name.to_owned(),
                });
            }
        }
    }
    out.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(time: f32, name: &str) -> SyncMarker {
        SyncMarker {
            time,
            name: name.into(),
        }
    }

    #[test]
    fn a_track_starts_at_the_first_name_and_maps_phase_through_its_segments() {
        // Right foot first in time, left foot first by name.
        let track = SyncTrack::new(&[marker(0.2, "RightFoot"), marker(0.7, "LeftFoot")], 1.0)
            .expect("markers");
        assert_eq!(track.names(), ["LeftFoot", "RightFoot"]);
        assert_eq!(track.time_at(0.0), 0.7);
        assert!((track.time_at(0.5) - 0.2).abs() < 1e-6);
        assert!((track.time_at(0.25) - 0.95).abs() < 1e-6);
        for time in [0.0, 0.1, 0.2, 0.45, 0.7, 0.99] {
            let back = track.time_at(track.phase_at(time));
            assert!((back - time).abs() < 1e-5, "{time} -> {back}");
        }
        let segments: Vec<f32> = track.segments().collect();
        assert!(segments.iter().all(|s| (s - 0.5).abs() < 1e-6), "{segments:?}");
        assert!(SyncTrack::new(&[], 1.0).is_none());
    }

    #[test]
    fn segments_advance_at_their_own_lengths() {
        // A short segment then a long one: a quarter second covers all of the first.
        let lengths = [0.25, 0.75];
        assert!((advance_segments(0.0, 0.25, &lengths) - 0.5).abs() < 1e-6);
        assert!((advance_segments(0.0, 0.625, &lengths) - 0.75).abs() < 1e-6);
        assert!((advance_segments(0.75, 0.375, &lengths) - 0.0).abs() < 1e-6);
        assert_eq!(advance_segments(0.3, 1.0, &[]), 0.3);
    }
}
