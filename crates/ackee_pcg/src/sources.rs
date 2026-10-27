//! What a graph reads from the world: the ground, splines, meshes and other graphs. Each is a
//! small trait, so the same graph runs over a terrain in the editor, a plane at run time, or a
//! test's own ground, and so other spline types plug in without a second spline in the engine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::graph::PointGraph;

/// The ground under a point, in world metres.
pub trait Ground: Sync {
    /// Its height at a point, or `None` off it (a source drops such points).
    fn height(&self, x: f32, z: f32) -> Option<f32>;
    /// Its slope in degrees.
    fn slope(&self, _x: f32, _z: f32) -> f32 {
        0.0
    }
    /// A named attribute of the ground ([`crate::graph::Op::Sample`]): `biome`, `splat0`...
    fn attribute(&self, _name: &str, _x: f32, _z: f32) -> Option<f32> {
        None
    }
}

/// Level ground at a height.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Plane(pub f32);

impl Ground for Plane {
    fn height(&self, _x: f32, _z: f32) -> Option<f32> {
        Some(self.0)
    }
}

/// A heightfield: `heights` row by row (+Z), `size` samples a side, `spacing` metres apart,
/// sample (0, 0) at `origin` (x, z). Height between samples is bilinear; off it, none.
#[derive(Debug, Clone, PartialEq)]
pub struct Heightfield {
    pub origin: [f32; 2],
    pub spacing: f32,
    pub size: (usize, usize),
    pub heights: Vec<f32>,
    /// Named attributes sampled the same way (nearest sample).
    pub attributes: BTreeMap<String, Vec<f32>>,
}

impl Heightfield {
    fn sample(&self, x: f32, z: f32) -> Option<(usize, usize, f32, f32)> {
        let gx = (x - self.origin[0]) / self.spacing;
        let gz = (z - self.origin[1]) / self.spacing;
        let (w, d) = self.size;
        if w < 2 || d < 2 || gx.is_nan() || gz.is_nan() || gx < 0.0 || gz < 0.0 {
            return None;
        }
        if gx > (w - 1) as f32 || gz > (d - 1) as f32 {
            return None;
        }
        let (ix, iz) = (
            (gx.floor() as usize).min(w - 2),
            (gz.floor() as usize).min(d - 2),
        );
        Some((ix, iz, gx - ix as f32, gz - iz as f32))
    }

    fn at(&self, x: usize, z: usize) -> f32 {
        self.heights[z * self.size.0 + x]
    }
}

impl Ground for Heightfield {
    fn height(&self, x: f32, z: f32) -> Option<f32> {
        let (ix, iz, fx, fz) = self.sample(x, z)?;
        let top = self.at(ix, iz) + (self.at(ix + 1, iz) - self.at(ix, iz)) * fx;
        let bottom = self.at(ix, iz + 1) + (self.at(ix + 1, iz + 1) - self.at(ix, iz + 1)) * fx;
        Some(top + (bottom - top) * fz)
    }

    fn slope(&self, x: f32, z: f32) -> f32 {
        let Some((ix, iz, _, _)) = self.sample(x, z) else {
            return 90.0;
        };
        let dx = (self.at(ix + 1, iz) - self.at(ix, iz)) / self.spacing;
        let dz = (self.at(ix, iz + 1) - self.at(ix, iz)) / self.spacing;
        libm::atanf((dx * dx + dz * dz).sqrt()).to_degrees()
    }

    fn attribute(&self, name: &str, x: f32, z: f32) -> Option<f32> {
        let (ix, iz, fx, fz) = self.sample(x, z)?;
        let column = self.attributes.get(name)?;
        let (nx, nz) = (ix + usize::from(fx >= 0.5), iz + usize::from(fz >= 0.5));
        column.get(nz * self.size.0 + nx).copied()
    }
}

/// A spline as a graph reads it: its pieces (from one control point to the next) as
/// polylines in world metres. Phase 51's terrain splines (roads, paths, rivers) are one,
/// Phase 78's level-design spline (`ackee_geometry::spline::Spline`) another.
pub trait SplinePath {
    fn pieces(&self) -> Vec<Vec<[f32; 3]>>;
}

impl SplinePath for ackee_terragen::spline::Spline {
    fn pieces(&self) -> Vec<Vec<[f32; 3]>> {
        ackee_terragen::spline::Spline::pieces(self)
    }
}

/// Samples per piece of a level-design spline: its Bézier segments become polylines this fine.
const LEVEL_SPLINE_SAMPLES: usize = 16;

impl SplinePath for ackee_geometry::spline::Spline {
    fn pieces(&self) -> Vec<Vec<[f32; 3]>> {
        (0..self.segments())
            .map(|segment| {
                (0..=LEVEL_SPLINE_SAMPLES)
                    .map(|i| {
                        let p = self.point(segment, i as f64 / LEVEL_SPLINE_SAMPLES as f64);
                        [p.x as f32, p.y as f32, p.z as f32]
                    })
                    .collect()
            })
            .collect()
    }
}

/// A spline moved into the world: a terrain's splines are in metres from its −X −Z corner.
#[derive(Debug, Clone)]
pub struct Placed<S> {
    pub spline: S,
    pub origin: [f32; 3],
}

impl<S: SplinePath> SplinePath for Placed<S> {
    fn pieces(&self) -> Vec<Vec<[f32; 3]>> {
        self.spline
            .pieces()
            .into_iter()
            .map(|piece| {
                piece
                    .into_iter()
                    .map(|p| {
                        [
                            p[0] + self.origin[0],
                            p[1] + self.origin[1],
                            p[2] + self.origin[2],
                        ]
                    })
                    .collect()
            })
            .collect()
    }
}

/// A polyline as one piece: for tests and simple paths.
#[derive(Debug, Clone, PartialEq)]
pub struct Polyline(pub Vec<[f32; 3]>);

impl SplinePath for Polyline {
    fn pieces(&self) -> Vec<Vec<[f32; 3]>> {
        self.0.windows(2).map(|w| w.to_vec()).collect()
    }
}

/// Triangles in a mesh's own metres.
pub type Triangles = Vec<[[f32; 3]; 3]>;

/// Where a graph's splines, meshes and subgraphs come from, by the names its nodes give.
#[derive(Default)]
pub struct Library {
    pub splines: BTreeMap<String, Box<dyn SplinePath + Send + Sync>>,
    pub meshes: BTreeMap<String, Triangles>,
    pub graphs: BTreeMap<String, PointGraph>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library")
            .field("splines", &self.splines.keys().collect::<Vec<_>>())
            .field("meshes", &self.meshes.keys().collect::<Vec<_>>())
            .field("graphs", &self.graphs.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Library {
    /// Reads what a graph's nodes name, and what its subgraphs' nodes name, from beside it:
    /// `*.spline.ron` terrain splines (in world metres unless placed), `*.pcg.ron` subgraphs
    /// and glTF meshes (through `meshes`, which turns a path into triangles).
    pub fn load(
        graph: &PointGraph,
        dir: &Path,
        meshes: &dyn Fn(&Path) -> Result<Triangles, String>,
    ) -> Result<Self, String> {
        let mut library = Library::default();
        library.load_into(graph, dir, meshes, 0)?;
        Ok(library)
    }

    fn load_into(
        &mut self,
        graph: &PointGraph,
        dir: &Path,
        meshes: &dyn Fn(&Path) -> Result<Triangles, String>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "subgraphs nest more than {MAX_DEPTH} deep (does one run itself?)"
            ));
        }
        let read = |name: &str| -> Result<(PathBuf, String), String> {
            let path = dir.join(name);
            ackee_vfs::read_to_string(&path)
                .map(|text| (path.clone(), text))
                .map_err(|e| format!("cannot read `{}`: {e}", path.display()))
        };
        for node in &graph.nodes {
            match &node.op {
                crate::graph::Op::Spline { spline, .. } if !self.splines.contains_key(spline) => {
                    let (_, text) = read(spline)?;
                    let parsed = ackee_terragen::spline::Spline::parse(&text)
                        .map_err(|e| format!("`{spline}`: {e}"))?;
                    self.splines.insert(spline.clone(), Box::new(parsed));
                }
                crate::graph::Op::Mesh { mesh, .. } if !self.meshes.contains_key(mesh) => {
                    let triangles = meshes(&dir.join(mesh))?;
                    self.meshes.insert(mesh.clone(), triangles);
                }
                crate::graph::Op::Subgraph { graph: name }
                | crate::graph::Op::Loop { graph: name, .. }
                    // One already read is a graph two others share, or one that runs itself,
                    // which evaluation stops at `MAX_DEPTH`.
                    if !self.graphs.contains_key(name) =>
                {
                    let (path, text) = read(name)?;
                    let sub = PointGraph::parse(&text)
                        .map_err(|e| format!("`{}`: {e}", path.display()))?;
                    self.graphs.insert(name.clone(), sub.clone());
                    self.load_into(&sub, dir, meshes, depth + 1)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// How deep subgraphs may nest.
pub const MAX_DEPTH: usize = 8;
