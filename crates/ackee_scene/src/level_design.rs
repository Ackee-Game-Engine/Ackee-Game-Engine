//! The level designer's sections (Phase 78): blockout shapes, splines and per-instance vertex
//! paint.
//!
//! Each is the *source* of something the editor builds: a blockout's mesh and collider, a
//! spline's bent mesh and the instances on it, a painted copy of a model. The editor writes
//! what it builds into the entity's ordinary sections (a `mesh` naming a generated `.glb`, a
//! `TriMesh` collider, child entities), so a game never needs to know these sections exist:
//! it draws and collides with what the editor made, through the same paths as any imported
//! model. Generated files are named by a hash of their bytes under [`GENERATED_DIR`], so the
//! same blockout always names the same file and a changed one never shows a stale mesh.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::format::is_default;

/// Where under the asset directory the editor keeps the meshes it builds from these
/// sections: `generated/blockout`, `generated/spline` and `generated/paint`.
pub const GENERATED_DIR: &str = "generated";

/// The name the editor gives the child entities a spline places. A child renamed to
/// something else is the designer's from then on, and stays when the spline is rebuilt.
pub const SPLINE_INSTANCE_NAME: &str = "Spline Instance";

fn yes() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn one() -> f32 {
    1.0
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

/// A parametric solid, in metres: `size` is width (X), height (Y) and depth (Z).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum BlockoutShape {
    Box {
        size: [f32; 3],
    },
    /// A solid flight of equal steps, rising towards -Z.
    Stairs {
        size: [f32; 3],
        steps: u32,
    },
    /// A wedge, rising towards -Z.
    Ramp {
        size: [f32; 3],
    },
    /// A wall with a round-topped opening through it: straight sides `spring` high under a
    /// half circle of `radius`.
    Arch {
        size: [f32; 3],
        radius: f32,
        spring: f32,
        segments: u32,
    },
    /// An upright prism of `segments` sides.
    Cylinder {
        radius: f32,
        height: f32,
        segments: u32,
    },
}

impl Default for BlockoutShape {
    fn default() -> Self {
        Self::Box {
            size: [1.0, 1.0, 1.0],
        }
    }
}

impl BlockoutShape {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Box { .. } => "Box",
            Self::Stairs { .. } => "Stairs",
            Self::Ramp { .. } => "Ramp",
            Self::Arch { .. } => "Arch",
            Self::Cylinder { .. } => "Cylinder",
        }
    }

    /// Width, height and depth.
    pub fn size(&self) -> [f32; 3] {
        match *self {
            Self::Box { size }
            | Self::Stairs { size, .. }
            | Self::Ramp { size }
            | Self::Arch { size, .. } => size,
            Self::Cylinder { radius, height, .. } => [2.0 * radius, height, 2.0 * radius],
        }
    }

    /// The shape with its size snapped to `step` metres (at least one step along each axis).
    /// Counts (steps, segments) and an arch's opening keep their values.
    pub fn snapped(&self, step: f32) -> Self {
        if step.is_nan() || step <= 0.0 {
            return *self;
        }
        let snap = |v: f32| ((v / step).round() * step).max(step);
        let size = |s: [f32; 3]| s.map(snap);
        match *self {
            Self::Box { size: s } => Self::Box { size: size(s) },
            Self::Stairs { size: s, steps } => Self::Stairs {
                size: size(s),
                steps,
            },
            Self::Ramp { size: s } => Self::Ramp { size: size(s) },
            Self::Arch {
                size: s,
                radius,
                spring,
                segments,
            } => Self::Arch {
                size: size(s),
                radius,
                spring,
                segments,
            },
            Self::Cylinder {
                radius,
                height,
                segments,
            } => Self::Cylinder {
                radius: snap(radius * 2.0) / 2.0,
                height: snap(height),
                segments,
            },
        }
    }
}

/// Where a blockout's origin is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockoutOrigin {
    /// The middle of its base.
    #[default]
    Bottom,
    /// The middle of its bounds.
    Center,
    /// The corner with the least X, Y and Z, so that a grid-sized shape's edges are on the
    /// grid.
    Corner,
}

/// A shape taken away from a blockout (a doorway, a window), in the blockout's own space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlockoutCut {
    pub shape: BlockoutShape,
    #[serde(default, skip_serializing_if = "is_default")]
    pub origin: BlockoutOrigin,
    /// Where the cut's origin is.
    #[serde(default, skip_serializing_if = "is_default")]
    pub offset: [f32; 3],
    /// Degrees about Y.
    #[serde(default, skip_serializing_if = "is_default")]
    pub yaw: f32,
}

impl BlockoutCut {
    /// A door-sized opening (1 m by 2.1 m) at `offset`, deep enough to go through a wall of
    /// up to `depth` metres.
    pub fn doorway(offset: [f32; 3], depth: f32) -> Self {
        Self {
            shape: BlockoutShape::Box {
                size: [1.0, 2.1, depth + 0.2],
            },
            origin: BlockoutOrigin::Bottom,
            offset,
            yaw: 0.0,
        }
    }
}

/// A blockout shape (Phase 78a). The editor builds it into the entity's `mesh` (a generated
/// `.glb` under `generated/blockout`) and, with `collision`, a `TriMesh` collider of the same
/// file; editing the section rebuilds both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockoutDesc {
    pub shape: BlockoutShape,
    #[serde(default, skip_serializing_if = "is_default")]
    pub origin: BlockoutOrigin,
    /// Shapes taken away, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<BlockoutCut>,
    /// Texture repeats per metre of the box-projected UVs.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub uv_scale: f32,
    /// Give it a collider of its triangles (on by default: a blockout is for walking
    /// through).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub collision: bool,
}

impl Default for BlockoutDesc {
    /// What an entry naming only a shape reads as: a metre box, one UV repeat a metre, with
    /// collision.
    fn default() -> Self {
        Self {
            shape: BlockoutShape::default(),
            origin: BlockoutOrigin::Bottom,
            cuts: Vec::new(),
            uv_scale: 1.0,
            collision: true,
        }
    }
}

/// A point of a spline, in the spline entity's space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct SplinePointDesc {
    pub position: [f32; 3],
    /// The handle the curve leaves the point along, relative to it (it arrives along the
    /// opposite one); without one the point gets the automatic, Catmull–Rom handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<[f32; 3]>,
    /// Degrees the curve's frame is turned about it here: a banked road.
    #[serde(default, skip_serializing_if = "is_default")]
    pub roll: f32,
}

/// Which axis of a mesh runs along a spline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplineAxis {
    X,
    Y,
    Z,
    NegX,
    NegY,
    #[default]
    NegZ,
}

/// A mesh bent along a spline: a road, a pipe, a cable, a kerb.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplineMeshDesc {
    /// A glTF file (relative to the asset directory) whose first primitive is bent.
    pub mesh: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub forward: SplineAxis,
    /// Repeat the mesh end to end (stretched a little to fit); off stretches one copy over
    /// the whole spline.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub repeat: bool,
    /// Give the spline entity a collider of the bent triangles.
    #[serde(default, skip_serializing_if = "is_default")]
    pub collision: bool,
}

impl Default for SplineMeshDesc {
    /// What an empty entry in a scene file gives: repeated, without collision.
    fn default() -> Self {
        Self {
            mesh: String::new(),
            forward: SplineAxis::NegZ,
            repeat: true,
            collision: false,
        }
    }
}

/// Instances placed along a spline: fence posts, lamps, cable pylons.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplineInstancesDesc {
    /// A prefab (`.ron`) or a glTF model, relative to the asset directory.
    pub asset: String,
    /// Metres between instances.
    pub spacing: f32,
    /// Metres from the start to the first, and kept clear before the end.
    #[serde(default, skip_serializing_if = "is_default")]
    pub start: f32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub end: f32,
    /// Right, up and forward of the curve, in metres.
    #[serde(default, skip_serializing_if = "is_default")]
    pub offset: [f32; 3],
    /// Turn each instance to follow the curve.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub align: bool,
    /// A random turn about up of up to this many degrees either way.
    #[serde(default, skip_serializing_if = "is_default")]
    pub yaw_jitter: f32,
    /// A random scale in this range.
    #[serde(default = "unit_range", skip_serializing_if = "is_unit_range")]
    pub scale: [f32; 2],
    #[serde(default, skip_serializing_if = "is_default")]
    pub seed: u64,
}

fn unit_range() -> [f32; 2] {
    [1.0, 1.0]
}

fn is_unit_range(range: &[f32; 2]) -> bool {
    *range == [1.0, 1.0]
}

impl Default for SplineInstancesDesc {
    fn default() -> Self {
        Self {
            asset: String::new(),
            spacing: 2.0,
            start: 0.0,
            end: 0.0,
            offset: [0.0; 3],
            align: true,
            yaw_jitter: 0.0,
            scale: unit_range(),
            seed: 0,
        }
    }
}

/// A spline (Phase 78b): a curve through points for roads, fences, cables and paths. The
/// editor bends `mesh` along it into the entity's own `mesh` (a generated `.glb` under
/// `generated/spline`) and places `instances` as children named [`SPLINE_INSTANCE_NAME`];
/// editing the section rebuilds both.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SplineDesc {
    pub points: Vec<SplinePointDesc>,
    /// The last point joins the first.
    #[serde(default, skip_serializing_if = "is_default")]
    pub closed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<SplineMeshDesc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instances: Option<SplineInstancesDesc>,
}

/// One run of equal values in a per-vertex list: `count` vertices in a row with `value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaintRun<T> {
    pub count: u32,
    pub value: T,
}

/// A list of per-vertex values as runs of equal ones, which is what painting leaves: most of
/// a mesh one colour, with strokes across it.
pub fn encode_runs<T: Copy + PartialEq>(values: &[T]) -> Vec<PaintRun<T>> {
    let mut runs: Vec<PaintRun<T>> = Vec::new();
    for &value in values {
        match runs.last_mut() {
            Some(run) if run.value == value => run.count += 1,
            _ => runs.push(PaintRun { count: 1, value }),
        }
    }
    runs
}

/// The values runs describe, one per vertex.
pub fn decode_runs<T: Copy>(runs: &[PaintRun<T>]) -> Vec<T> {
    runs.iter()
        .flat_map(|run| std::iter::repeat_n(run.value, run.count as usize))
        .collect()
}

/// Vertex colour painted on one placed instance of a model (Phase 78c). The editor bakes the
/// colours into a copy of `source` (under `generated/paint`, its `COLOR_0`, which the renderer
/// multiplies into the base colour) and points the entity's `mesh` at it; taking the section
/// off points it back at `source`.
///
/// Colours are per vertex of the source's first primitive, in its order, as sRGB bytes with
/// alpha. A source that no longer has `vertices` vertices (reimported with other topology) is
/// drawn unpainted, and the editor says so.
///
/// Texture-blend paint (Phase 74's material layers, not built yet) is meant to sit beside the
/// colours as `layers`: a weight per vertex for each layer, by the layer's name, in the same
/// order and the same runs. The field is read and written so that paint made later survives
/// a round trip through an editor of this phase; nothing draws it yet (ADR 0111).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct VertexPaintDesc {
    pub source: String,
    pub vertices: u32,
    pub colors: Vec<PaintRun<[u8; 4]>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layers: BTreeMap<String, Vec<PaintRun<u8>>>,
}

impl VertexPaintDesc {
    /// Every vertex white: paint that changes nothing yet.
    pub fn blank(source: &str, vertices: u32) -> Self {
        Self {
            source: source.to_owned(),
            vertices,
            colors: vec![PaintRun {
                count: vertices,
                value: [255; 4],
            }],
            layers: BTreeMap::new(),
        }
    }

    /// The colours, one per vertex, or `None` when the runs do not cover exactly `vertices`.
    pub fn colors(&self) -> Option<Vec<[u8; 4]>> {
        let colors = decode_runs(&self.colors);
        (colors.len() == self.vertices as usize).then_some(colors)
    }

    pub fn set_colors(&mut self, colors: &[[u8; 4]]) {
        self.vertices = colors.len() as u32;
        self.colors = encode_runs(colors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_round_trip() {
        let values = [[1u8; 4], [1; 4], [2; 4], [1; 4], [1; 4], [1; 4]];
        let runs = encode_runs(&values);
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[2].count, 3);
        assert_eq!(decode_runs(&runs), values);
        assert!(encode_runs::<u8>(&[]).is_empty());
    }

    #[test]
    fn sections_read_as_written_and_leave_defaults_out() {
        let blockout = BlockoutDesc {
            shape: BlockoutShape::Box {
                size: [4.0, 3.0, 0.25],
            },
            cuts: vec![BlockoutCut::doorway([0.0, 0.0, 0.0], 0.25)],
            collision: true,
            uv_scale: 1.0,
            ..Default::default()
        };
        let text = ron::to_string(&blockout).unwrap();
        assert!(
            !text.contains("collision") && !text.contains("uv_scale"),
            "{text}"
        );
        assert_eq!(ron::from_str::<BlockoutDesc>(&text).unwrap(), blockout);
        let short: BlockoutDesc = ron::from_str("(shape: Ramp(size: (2.0, 1.0, 4.0)))").unwrap();
        assert_eq!(
            short,
            BlockoutDesc {
                shape: BlockoutShape::Ramp {
                    size: [2.0, 1.0, 4.0]
                },
                ..Default::default()
            }
        );

        let spline = SplineDesc {
            points: vec![
                SplinePointDesc::default(),
                SplinePointDesc {
                    position: [0.0, 0.0, -10.0],
                    handle: Some([1.0, 0.0, 0.0]),
                    roll: 10.0,
                },
            ],
            instances: Some(SplineInstancesDesc {
                asset: "prefabs/post.ron".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let text = ron::to_string(&spline).unwrap();
        assert_eq!(ron::from_str::<SplineDesc>(&text).unwrap(), spline);

        // `Default` is what an empty entry reads as.
        assert_eq!(
            ron::from_str::<SplineMeshDesc>("(mesh: \"\")").unwrap(),
            SplineMeshDesc::default()
        );
        assert_eq!(
            ron::from_str::<SplineInstancesDesc>("(asset: \"\", spacing: 2.0)").unwrap(),
            SplineInstancesDesc::default()
        );

        let mut paint = VertexPaintDesc::blank("models/rock.glb", 4);
        assert_eq!(paint.colors().unwrap(), vec![[255; 4]; 4]);
        paint.set_colors(&[[255, 0, 0, 255], [255; 4], [255; 4], [255; 4]]);
        let text = ron::to_string(&paint).unwrap();
        assert!(!text.contains("layers"), "{text}");
        assert_eq!(ron::from_str::<VertexPaintDesc>(&text).unwrap(), paint);
    }

    #[test]
    fn shapes_snap_to_the_grid() {
        let shape = BlockoutShape::Stairs {
            size: [1.3, 2.74, 0.1],
            steps: 9,
        };
        assert_eq!(
            shape.snapped(0.5),
            BlockoutShape::Stairs {
                size: [1.5, 2.5, 0.5],
                steps: 9
            }
        );
        let cylinder = BlockoutShape::Cylinder {
            radius: 0.6,
            height: 2.2,
            segments: 16,
        };
        assert_eq!(
            cylinder.snapped(0.5),
            BlockoutShape::Cylinder {
                radius: 0.5,
                height: 2.0,
                segments: 16
            }
        );
    }
}
