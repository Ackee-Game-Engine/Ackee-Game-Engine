//! Trails and ribbons (Phase 41e): the points something has passed through, kept for a while
//! and drawn as a camera-facing ribbon.
//!
//! A [`Trail`] is a history on the CPU: its head follows whatever leaves it -- an entity
//! ([`TrailRenderer`]) or a particle ([`TrailDesc`] on a `ParticlesDesc`) -- and leaves a point
//! behind each time it has moved [`TrailDesc::min_distance`]; each point lasts
//! [`TrailDesc::lifetime`] seconds. What is drawn is one quad a pair of neighbouring points,
//! widened across the trail toward the camera in the vertex shader by the ribbon expansion hair
//! uses (`common/ribbon.wgsl`). Both tiers build the same segments and draw them the same way.

use std::collections::VecDeque;

use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::Component;
use ackee_scene::format::TrailDesc;

use crate::renderer::GpuTexture;

/// One point of a trail: where it was left and how long ago.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailPoint {
    pub position: Vec3,
    pub age: f32,
}

/// The points a trail has, newest (the head) first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trail {
    points: VecDeque<TrailPoint>,
}

impl Trail {
    /// Moves every point by `-delta` (a floating origin's rebase, Phase 55c).
    pub fn shift_origin(&mut self, delta: Vec3) {
        for point in &mut self.points {
            point.position -= delta;
        }
    }

    /// Ages the points by `delta` seconds, drops the ones older than the trail's lifetime and,
    /// while `recording`, moves the head to `head` -- leaving a point behind where it has gone
    /// [`TrailDesc::min_distance`] from the last one.
    pub fn update(&mut self, desc: &TrailDesc, delta: f32, head: Vec3, recording: bool) {
        for point in &mut self.points {
            point.age += delta;
        }
        let lifetime = desc.lifetime.max(1e-3);
        while self.points.back().is_some_and(|p| p.age > lifetime) {
            self.points.pop_back();
        }
        if !recording {
            return;
        }
        let fresh = TrailPoint {
            position: head,
            age: 0.0,
        };
        // The newest point is the head itself until it is far enough from the one before it
        // to be left there, and then the next head starts from it; a trail of one point starts
        // its first segment at once. The head is measured where the last update put it, not
        // where it is going now, or the point left behind would be one short of the distance.
        let left_behind = match (self.points.front(), self.points.get(1)) {
            (Some(last), Some(before)) => {
                before.position.distance(last.position) >= desc.min_distance.max(0.0)
            }
            _ => true,
        };
        if left_behind {
            self.points.push_front(fresh);
        } else {
            self.points[0] = fresh;
        }
        while self.points.len() > (desc.max_points as usize).max(2) {
            self.points.pop_back();
        }
    }

    /// The points, head first.
    pub fn points(&self) -> impl ExactSizeIterator<Item = &TrailPoint> + '_ {
        self.points.iter()
    }

    /// Forgets every point.
    pub fn clear(&mut self) {
        self.points.clear();
    }

    /// Appends the trail's segments to `out`: one per pair of neighbouring points, each end
    /// with its width and colour from `desc` at how old it is, times `tint`. `textured`
    /// stretches the texture head to tail; without, the ribbon reads the middle of the soft
    /// dot, solid down its centre and soft at its edges.
    pub fn segments(
        &self,
        desc: &TrailDesc,
        tint: [f32; 4],
        textured: bool,
        out: &mut Vec<TrailSegment>,
    ) {
        let n = self.points.len();
        if n < 2 {
            return;
        }
        let lifetime = desc.lifetime.max(1e-3);
        let end = |i: usize| -> TrailEnd {
            let point = self.points[i];
            let t = (point.age / lifetime).clamp(0.0, 1.0);
            let (width, color) = desc.sample(t);
            // Toward the head, from the neighbours either side (one side at the ends).
            let ahead = self.points[i.saturating_sub(1)].position;
            let behind = self.points[(i + 1).min(n - 1)].position;
            let tangent = (ahead - behind).normalize_or(Vec3::Y);
            TrailEnd {
                position: point.position.to_array(),
                width,
                tangent: tangent.to_array(),
                along: if textured { t } else { 0.5 },
                color: std::array::from_fn(|c| color[c] * tint[c]),
            }
        };
        out.extend((0..n - 1).map(|i| TrailSegment {
            head: end(i),
            tail: end(i + 1),
        }));
    }
}

/// A trail an entity leaves where it goes: the engine moves its head to the entity's world
/// position each frame.
#[derive(Debug, Clone)]
pub struct TrailRenderer {
    pub desc: TrailDesc,
    /// `None` draws the built-in soft dot's middle.
    pub texture: Option<Handle<GpuTexture>>,
    /// Whether the head is leaving points; off, the trail fades out where it was.
    pub emitting: bool,
    pub trail: Trail,
}

impl Component for TrailRenderer {}

impl TrailRenderer {
    pub fn new(desc: TrailDesc, texture: Option<Handle<GpuTexture>>) -> Self {
        Self {
            desc,
            texture,
            emitting: true,
            trail: Trail::default(),
        }
    }

    /// Moves the trail on by `delta` seconds with its head at `head`.
    pub fn update(&mut self, delta: f32, head: Vec3) {
        self.trail.update(&self.desc, delta, head, self.emitting);
    }
}

/// One end of a drawn segment.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TrailEnd {
    pub position: [f32; 3],
    pub width: f32,
    /// Along the trail toward its head.
    pub tangent: [f32; 3],
    /// The texture's u: 0 at the head, 1 at the tail (0.5 untextured).
    pub along: f32,
    pub color: [f32; 4],
}

/// One quad of a trail, between two neighbouring points: an instance of the trail pipeline.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct TrailSegment {
    pub head: TrailEnd,
    pub tail: TrailEnd,
}

/// The trails a frame draws, each run of them sharing a texture and blending.
#[derive(Debug, Clone, Default)]
pub(crate) struct TrailDraws {
    pub(crate) segments: Vec<TrailSegment>,
    /// The texture (`None` the soft dot), whether additive, and the segments it draws.
    pub(crate) batches: Vec<(Option<Handle<GpuTexture>>, bool, std::ops::Range<u32>)>,
}

impl TrailDraws {
    /// Colours every trail by how hot it looks, for a thermal frame ([`crate::thermal_view`]).
    pub(crate) fn heat(&mut self) {
        for (_, additive, range) in &self.batches {
            for segment in &mut self.segments[range.start as usize..range.end as usize] {
                for end in [&mut segment.head, &mut segment.tail] {
                    end.color = crate::thermal_view::particle(end.color, *additive, false, None);
                }
            }
        }
    }

    /// Adds a trail's segments, joining the last batch where they share a texture and blending.
    pub(crate) fn push(
        &mut self,
        trail: &Trail,
        desc: &TrailDesc,
        texture: Option<Handle<GpuTexture>>,
        tint: [f32; 4],
    ) {
        let first = self.segments.len() as u32;
        trail.segments(desc, tint, texture.is_some(), &mut self.segments);
        let end = self.segments.len() as u32;
        if end == first {
            return;
        }
        match self.batches.last_mut() {
            Some((t, additive, range)) if *t == texture && *additive == desc.additive => {
                range.end = end;
            }
            _ => self.batches.push((texture, desc.additive, first..end)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::format::CurveDesc;

    fn desc() -> TrailDesc {
        TrailDesc {
            lifetime: 1.0,
            min_distance: 0.5,
            max_points: 8,
            width: [0.2, 0.0],
            color_start: [1.0, 0.5, 0.0, 1.0],
            color_end: [1.0, 0.5, 0.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn a_trail_leaves_points_behind_and_forgets_them() {
        let desc = desc();
        let mut trail = Trail::default();
        // A metre a second along x for a second, in tenths.
        for i in 0..=10 {
            trail.update(&desc, 0.1, Vec3::new(i as f32 * 0.1, 0.0, 0.0), true);
        }
        let points: Vec<_> = trail.points().copied().collect();
        assert_eq!(
            points[0].position,
            Vec3::new(1.0, 0.0, 0.0),
            "the head is where it is"
        );
        assert_eq!(points[0].age, 0.0);
        // Points every half metre behind it, never closer.
        for pair in points.windows(2).skip(1) {
            assert!(pair[0].position.distance(pair[1].position) >= 0.5 - 1e-5);
        }
        // Standing still, the rest age out and the head stays.
        for _ in 0..12 {
            trail.update(&desc, 0.1, Vec3::new(1.0, 0.0, 0.0), true);
        }
        assert!(trail.points().all(|p| p.age <= desc.lifetime));
        assert_eq!(trail.points().len(), 2, "the head and the point it left");
        // Stopped, everything goes.
        for _ in 0..12 {
            trail.update(&desc, 0.1, Vec3::ZERO, false);
        }
        assert_eq!(trail.points().len(), 0);
    }

    #[test]
    fn segments_take_width_and_colour_from_the_curves() {
        let mut desc = desc();
        let mut trail = Trail::default();
        for i in 0..=10 {
            trail.update(&desc, 0.1, Vec3::new(0.0, i as f32 * 0.1, 0.0), true);
        }
        let mut segments = Vec::new();
        trail.segments(&desc, [1.0, 1.0, 1.0, 0.5], false, &mut segments);
        assert_eq!(segments.len(), trail.points().len() - 1);
        let head = segments[0].head;
        assert!((head.width - 0.2).abs() < 1e-6, "full width at the head");
        assert_eq!(head.color, [1.0, 0.5, 0.0, 0.5], "times the tint");
        assert_eq!(head.tangent, [0.0, 1.0, 0.0], "pointing toward the head");
        assert_eq!(head.along, 0.5, "untextured: the dot's middle");
        let tail = segments.last().unwrap().tail;
        assert!(tail.width < head.width && tail.color[3] < head.color[3]);
        // A width curve replaces the straight line.
        desc.width_curve = Some(CurveDesc::new(&[(0.0, 0.05), (1.0, 0.05)]));
        segments.clear();
        trail.segments(&desc, [1.0; 4], true, &mut segments);
        assert!(segments.iter().all(|s| (s.head.width - 0.05).abs() < 1e-6));
        assert_eq!(segments[0].head.along, 0.0, "textured: the head is u = 0");
    }
}
