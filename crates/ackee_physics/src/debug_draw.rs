//! Debug drawing: line segments for collider shapes, body axes, joints, contacts and bounding
//! boxes, from rapier's debug render pipeline. The renderer draws them (see the engine's
//! `PhysicsDebugDraw`).

use rapier3d::pipeline::{
    DebugColor, DebugRenderBackend, DebugRenderMode, DebugRenderObject, DebugRenderPipeline,
    DebugRenderStyle,
};

use super::*;

/// What physics debug drawing shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicsDebugMode {
    pub colliders: bool,
    /// Each body's local axes.
    pub body_axes: bool,
    pub joints: bool,
    pub contacts: bool,
    /// Collider bounding boxes.
    pub bounding_boxes: bool,
}

impl Default for PhysicsDebugMode {
    /// Colliders and joints.
    fn default() -> Self {
        Self {
            colliders: true,
            body_axes: false,
            joints: true,
            contacts: false,
            bounding_boxes: false,
        }
    }
}

impl PhysicsDebugMode {
    fn rapier(self) -> DebugRenderMode {
        let mut mode = DebugRenderMode::empty();
        for (on, flag) in [
            (self.colliders, DebugRenderMode::COLLIDER_SHAPES),
            (self.body_axes, DebugRenderMode::RIGID_BODY_AXES),
            (self.joints, DebugRenderMode::JOINTS),
            (self.contacts, DebugRenderMode::CONTACTS),
            (self.bounding_boxes, DebugRenderMode::COLLIDER_AABBS),
        ] {
            if on {
                mode |= flag;
            }
        }
        mode
    }
}

/// A world-space line segment with a linear RGBA color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicsDebugLine {
    pub from: Vec3,
    pub to: Vec3,
    pub color: [f32; 4],
}

struct LineCollector {
    lines: Vec<PhysicsDebugLine>,
    /// The anchor body for joints to the world: its axes aren't worth drawing.
    hidden_body: Option<RigidBodyHandle>,
}

impl DebugRenderBackend for LineCollector {
    fn filter_object(&self, object: DebugRenderObject) -> bool {
        !matches!(object, DebugRenderObject::RigidBody(handle, _) if Some(handle) == self.hidden_body)
    }

    fn draw_line(&mut self, _object: DebugRenderObject, a: Vec3, b: Vec3, color: DebugColor) {
        self.lines.push(PhysicsDebugLine {
            from: a,
            to: b,
            color: linear_rgba(color),
        });
    }
}

/// rapier's HSLA debug color as linear RGBA (the HSL color taken as sRGB).
fn linear_rgba([hue, saturation, lightness, alpha]: DebugColor) -> [f32; 4] {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = (hue.rem_euclid(360.0)) / 60.0;
    let x = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (r, g, b) = match sector as u32 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = lightness - chroma / 2.0;
    let to_linear = |c: f32| {
        let c = (c + m).clamp(0.0, 1.0);
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    [to_linear(r), to_linear(g), to_linear(b), alpha]
}

impl Physics {
    /// Line segments showing what `mode` asks for, as the simulation has it now.
    pub fn debug_lines(&mut self, mode: PhysicsDebugMode) -> Vec<PhysicsDebugLine> {
        let pipeline = self.debug_pipeline.get_or_insert_with(|| {
            DebugRenderPipeline::new(DebugRenderStyle::default(), mode.rapier())
        });
        pipeline.mode = mode.rapier();
        let mut collector = LineCollector {
            lines: Vec::new(),
            hidden_body: self.world_anchor,
        };
        let w = &self.world;
        pipeline.render(
            &mut collector,
            &w.bodies,
            &w.colliders,
            &w.impulse_joints,
            &w.multibody_joints,
            &w.narrow_phase,
        );
        collector.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_colors_convert_from_hsla() {
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(close(
            linear_rgba([0.0, 1.0, 0.5, 1.0]),
            [1.0, 0.0, 0.0, 1.0]
        ));
        assert!(close(
            linear_rgba([120.0, 1.0, 0.5, 0.5]),
            [0.0, 1.0, 0.0, 0.5]
        ));
        assert!(close(
            linear_rgba([240.0, 1.0, 0.5, 1.0]),
            [0.0, 0.0, 1.0, 1.0]
        ));
        assert!(close(
            linear_rgba([60.0, 0.0, 1.0, 1.0]),
            [1.0, 1.0, 1.0, 1.0]
        ));
        // Mid grey in sRGB is about 0.214 linear.
        assert!(close(
            linear_rgba([0.0, 0.0, 0.5, 1.0]),
            [0.2140, 0.2140, 0.2140, 1.0]
        ));
    }
}
