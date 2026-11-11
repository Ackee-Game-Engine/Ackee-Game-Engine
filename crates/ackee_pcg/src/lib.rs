//! Procedural content beyond terrain (Phase 79): point graphs.
//!
//! Phase 51's generator graph makes terrain heights, masks and scatter. A point graph
//! (`*.pcg.ron`, [`graph`]) makes anything else: points with attributes taken from the ground,
//! splines, volumes and meshes; filtered, thinned, pruned, moved and combined; run through
//! subgraphs and loops; and prefabs or meshes spawned at them. Unreal's PCG framework sets the
//! expectations; this is the engine's own, in its own terms:
//!
//! - **Seeded per cell** ([`eval`]): the world is cut into square cells and each is made from
//!   its own seed, as Phase 51 seeds scatter, so editing one area never moves another, and the
//!   same graph and seed give the same bytes on every machine and at any thread count.
//! - **On the GPU** ([`gpu`]): the point-wise nodes run through Phase 57's tool jobs, in exact
//!   arithmetic, so the GPU gives the CPU's bytes and `--verify` holds it to them.
//! - **Hand edits survive regeneration** ([`edits`]): every output instance is named by the key
//!   of the point it stands on.
//! - **At run time** ([`stream`]): cells generated around the game's streaming sources within
//!   a budget, the same on a server and its clients.
//!
//! What a graph reads from the world goes through small traits ([`sources`]): [`Ground`],
//! [`SplinePath`] and the [`Library`] of splines, meshes and subgraphs.

pub mod edits;
pub mod eval;
pub mod gpu;
pub mod graph;
pub mod points;
pub mod random;
pub mod sources;
pub mod stream;

pub use eval::{Aabb, Run, cells_in};
pub use graph::{Node, Op, Place, PointGraph};
pub use points::{CellOutput, Instance, Point, Points, hash_cells};
pub use sources::{Ground, Heightfield, Library, Plane, Polyline, SplinePath, Triangles};

/// A glTF model's triangles in its own metres (every primitive, with its node's transform):
/// what an [`Op::Mesh`] samples.
pub fn load_triangles(path: &std::path::Path) -> Result<Triangles, String> {
    let model = ackee_asset::load_gltf(path)
        .map_err(|e| format!("cannot load `{}`: {e}", path.display()))?;
    let mut out = Vec::new();
    for primitive in &model.primitives {
        let m = primitive.transform;
        let place = |p: [f32; 3]| {
            [
                m[0][0] * p[0] + m[1][0] * p[1] + m[2][0] * p[2] + m[3][0],
                m[0][1] * p[0] + m[1][1] * p[1] + m[2][1] * p[2] + m[3][1],
                m[0][2] * p[0] + m[1][2] * p[1] + m[2][2] * p[2] + m[3][2],
            ]
        };
        let positions = &primitive.mesh.positions;
        for tri in primitive.mesh.indices.as_chunks::<3>().0 {
            let corner = |k: usize| positions.get(tri[k] as usize).copied().map(place);
            if let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) {
                out.push([a, b, c]);
            }
        }
    }
    Ok(out)
}

/// A graph file and everything its nodes name, read from beside it.
pub fn load(path: &std::path::Path) -> Result<(PointGraph, Library), String> {
    let text = ackee_vfs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let graph = PointGraph::parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
    let dir = path.parent().unwrap_or(std::path::Path::new(""));
    let library = Library::load(&graph, dir, &load_triangles)?;
    Ok((graph, library))
}
