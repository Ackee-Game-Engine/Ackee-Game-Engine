//! The meshes water is drawn on (Phase 52c): the body's surface at rest, which the renderer's
//! vertex stage lifts by the same waves the CPU evaluates.
//!
//! - An ocean is a polar grid around the camera out to the horizon, its rings closer near the
//!   middle; the renderer moves it with the camera, snapped to its inner spacing.
//! - A lake is a grid over its outline, kept a cell beyond its shore so the water meets the
//!   bank under the ground.
//! - A river is a strip along its spline, at its level there.
//! - A basin is a grid over the ground it may cover, coarser away from its edges, which the
//!   ground itself hides where it is above the water.
//! - A custom body is a grid over its rectangle.

use crate::basin::BedGrid;
use crate::body::{Shape, WaterBody, inside};

/// Vertices at rest (in the body's space; an ocean's around the camera) and triangles.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfaceMesh {
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    /// The water's flow at each vertex, m/s in XZ: what a river's ripples are carried along by.
    pub flow: Vec<[f32; 2]>,
    /// How white the water is at each vertex, 0 to 1, or 2 for water in the air; empty for none.
    pub foam: Vec<f32>,
    /// Whether it follows the camera (an ocean).
    pub follows_camera: bool,
}

/// Rings and spokes of the ocean grid, and how far it reaches.
const OCEAN_RINGS: u32 = 96;
const OCEAN_SPOKES: u32 = 128;
const OCEAN_INNER: f32 = 1.0;
const OCEAN_REACH: f32 = 20_000.0;

/// The mesh for a body, its grid `spacing` metres apart.
pub fn surface_mesh(body: &WaterBody, spacing: f32) -> SurfaceMesh {
    let spacing = spacing.max(0.1);
    let mut mesh = match &body.shape {
        Shape::Ocean => ocean(),
        Shape::Lake { shore } => {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in shore {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
            grid(lo, hi, spacing, body.level, |x, z| {
                // Keep a cell beyond the shore: any corner of the cell within a cell of it.
                inside(shore, x, z) || crate::body::edge_distance(shore, x, z) < spacing * 1.5
            })
        }
        Shape::Custom { min, max } => grid(*min, *max, spacing, body.level, |_, _| true),
        Shape::River { points, width } => river(points, *width + 2.0 * spacing, spacing),
        Shape::Basin(bed) => basin(bed, body),
    };
    mesh.flow = mesh
        .positions
        .iter()
        .map(|p| match mesh.follows_camera {
            true => [0.0; 2],
            false => body.flow(p[0], p[2]),
        })
        .collect();
    // An ocean's mesh follows the camera, so its vertices are no one place.
    if !body.inflows.is_empty() && !mesh.follows_camera {
        let churn = |p: &[f32; 3]| body.churn(p[0], p[2]);
        mesh.foam = mesh.positions.iter().map(churn).collect();
    }
    mesh
}

/// Cells along the largest square a basin is laid in.
const LARGEST: u32 = 16;

/// Squares over every cell of the ground with a corner the body may cover, as large as fits.
/// It is flat, so squares of unlike sizes meet without a crack.
fn basin(bed: &BedGrid, body: &WaterBody) -> SurfaceMesh {
    let mut mesh = SurfaceMesh::default();
    let (w, h) = (bed.size[0].saturating_sub(1), bed.size[1].saturating_sub(1));
    let mut index = vec![u32::MAX; (bed.size[0] * bed.size[1]) as usize];
    let mut corner = |mesh: &mut SurfaceMesh, i: u32, j: u32| {
        let slot = &mut index[(j * bed.size[0] + i) as usize];
        if *slot == u32::MAX {
            *slot = mesh.positions.len() as u32;
            mesh.positions.push([
                bed.min[0] + i as f32 * bed.cell,
                body.level,
                bed.min[1] + j as f32 * bed.cell,
            ]);
        }
        *slot
    };
    // Fine where something pours in, for its foam and its current.
    let pours = |i: u32, j: u32, n: u32| {
        let half = n as f32 * 0.5;
        let at = [
            bed.min[0] + (i as f32 + half) * bed.cell,
            bed.min[1] + (j as f32 + half) * bed.cell,
        ];
        body.inflows.iter().any(|inflow| {
            let [x, _, z] = inflow.at(inflow.fall(body.level));
            let reach = inflow.reach() + half * 1.5 * bed.cell;
            (x - at[0]).powi(2) + (z - at[1]).powi(2) < reach * reach
        })
    };
    let mut stack: Vec<(u32, u32, u32)> = Vec::new();
    for j in (0..h).step_by(LARGEST as usize) {
        for i in (0..w).step_by(LARGEST as usize) {
            stack.push((i, j, LARGEST));
        }
    }
    while let Some((i, j, n)) = stack.pop() {
        if i >= w || j >= h {
            continue;
        }
        let whole = i + n <= w && j + n <= h;
        let (mut known, mut unknown) = (false, !whole);
        for v in j..=(j + n).min(h) {
            for u in i..=(i + n).min(w) {
                let here = bed.at(u, v).is_finite();
                known |= here;
                unknown |= !here;
            }
        }
        if !known {
            continue;
        }
        if n > 1 && (unknown || pours(i, j, n)) {
            let half = n / 2;
            for (di, dj) in [(0, 0), (half, 0), (0, half), (half, half)] {
                stack.push((i + di, j + dj, half));
            }
            continue;
        }
        let [a, b, c, d] =
            [(i, j), (i + n, j), (i, j + n), (i + n, j + n)].map(|(u, v)| corner(&mut mesh, u, v));
        mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
    }
    mesh
}

/// What pours into a body while it is in the air: a sheet from where each comes out to just
/// under the surface at `level`. `None` when nothing falls.
pub fn falls(body: &WaterBody, level: f32) -> Option<SurfaceMesh> {
    const DOWN: u32 = 16;
    const ACROSS: u32 = 8;
    let mut mesh = SurfaceMesh::default();
    for inflow in &body.inflows {
        if inflow.point[1] - level < 0.05 {
            continue;
        }
        let time = inflow.fall(level - 0.15);
        let [hx, hz] = inflow.heading().unwrap_or([1.0, 0.0]);
        let first = mesh.positions.len() as u32;
        for k in 0..=DOWN {
            let t = time * k as f32 / DOWN as f32;
            let centre = inflow.at(t);
            let wide = inflow.width * (1.0 + 0.25 * t);
            for m in 0..=ACROSS {
                let s = (m as f32 / ACROSS as f32 - 0.5) * wide;
                // Bowed, so it is not a board seen from the side.
                let bow = (1.0 - (2.0 * s / wide).powi(2)) * 0.12 * inflow.width;
                mesh.positions.push([
                    centre[0] - hz * s + hx * bow,
                    centre[1],
                    centre[2] + hx * s + hz * bow,
                ]);
                mesh.flow.push([0.0, inflow.speed + 9.81 * t]);
                mesh.foam.push(2.0);
            }
        }
        for k in 0..DOWN {
            for m in 0..ACROSS {
                let a = first + k * (ACROSS + 1) + m;
                let c = a + ACROSS + 1;
                mesh.indices
                    .extend_from_slice(&[a, c, a + 1, a + 1, c, c + 1]);
            }
        }
    }
    (!mesh.indices.is_empty()).then_some(mesh)
}

fn ocean() -> SurfaceMesh {
    let mut mesh = SurfaceMesh {
        follows_camera: true,
        ..Default::default()
    };
    mesh.positions.push([0.0, 0.0, 0.0]);
    // Ring radii grow geometrically from the inner spacing to the horizon.
    let growth = (OCEAN_REACH / OCEAN_INNER).powf(1.0 / (OCEAN_RINGS - 1) as f32);
    for ring in 0..OCEAN_RINGS {
        let r = OCEAN_INNER * growth.powi(ring as i32);
        for spoke in 0..OCEAN_SPOKES {
            let a = spoke as f32 / OCEAN_SPOKES as f32 * std::f32::consts::TAU;
            mesh.positions.push([r * a.cos(), 0.0, r * a.sin()]);
        }
    }
    let at = |ring: u32, spoke: u32| 1 + ring * OCEAN_SPOKES + spoke % OCEAN_SPOKES;
    for spoke in 0..OCEAN_SPOKES {
        mesh.indices
            .extend_from_slice(&[0, at(0, spoke + 1), at(0, spoke)]);
    }
    for ring in 0..OCEAN_RINGS - 1 {
        for spoke in 0..OCEAN_SPOKES {
            let (a, b) = (at(ring, spoke), at(ring, spoke + 1));
            let (c, d) = (at(ring + 1, spoke), at(ring + 1, spoke + 1));
            // Counter-clockwise seen from above.
            mesh.indices.extend_from_slice(&[a, b, c, b, d, c]);
        }
    }
    mesh
}

/// A grid from `lo` to `hi` at `level`, keeping the cells `keep` says yes to at any corner.
fn grid(
    lo: [f32; 2],
    hi: [f32; 2],
    spacing: f32,
    level: f32,
    keep: impl Fn(f32, f32) -> bool,
) -> SurfaceMesh {
    let (lo, hi) = (
        [lo[0] - spacing, lo[1] - spacing],
        [hi[0] + spacing, hi[1] + spacing],
    );
    let nx = ((hi[0] - lo[0]) / spacing).ceil() as u32 + 1;
    let nz = ((hi[1] - lo[1]) / spacing).ceil() as u32 + 1;
    let mut mesh = SurfaceMesh::default();
    let mut index = vec![u32::MAX; (nx * nz) as usize];
    let mut vertex = |mesh: &mut SurfaceMesh, i: u32, j: u32| -> u32 {
        let slot = (j * nx + i) as usize;
        if index[slot] == u32::MAX {
            index[slot] = mesh.positions.len() as u32;
            mesh.positions.push([
                lo[0] + i as f32 * spacing,
                level,
                lo[1] + j as f32 * spacing,
            ]);
        }
        index[slot]
    };
    for j in 0..nz - 1 {
        for i in 0..nx - 1 {
            let corners = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)];
            let kept = corners
                .iter()
                .any(|&(ci, cj)| keep(lo[0] + ci as f32 * spacing, lo[1] + cj as f32 * spacing));
            if !kept {
                continue;
            }
            let [a, b, c, d] = corners.map(|(ci, cj)| vertex(&mut mesh, ci, cj));
            mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    mesh
}

fn river(points: &[[f32; 3]], width: f32, spacing: f32) -> SurfaceMesh {
    let mut mesh = SurfaceMesh::default();
    // Resample the centre line every `spacing`, then cross it with `across` vertices.
    let mut line: Vec<[f32; 3]> = Vec::new();
    for w in points.windows(2) {
        let length = ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt();
        let steps = ((length / spacing).ceil() as u32).max(1);
        for k in 0..steps {
            let t = k as f32 / steps as f32;
            line.push(std::array::from_fn(|c| w[0][c] + (w[1][c] - w[0][c]) * t));
        }
    }
    if let Some(last) = points.last() {
        line.push(*last);
    }
    let across = ((width / spacing).ceil() as u32).max(1) + 1;
    for (i, p) in line.iter().enumerate() {
        let prev = line[i.saturating_sub(1)];
        let next = line[(i + 1).min(line.len() - 1)];
        let (dx, dz) = (next[0] - prev[0], next[2] - prev[2]);
        let length = (dx * dx + dz * dz).sqrt().max(1e-6);
        let (rx, rz) = (-dz / length, dx / length);
        for k in 0..across {
            let s = k as f32 / (across - 1) as f32 - 0.5;
            mesh.positions
                .push([p[0] + rx * s * width, p[1], p[2] + rz * s * width]);
        }
    }
    for i in 0..line.len().saturating_sub(1) as u32 {
        for k in 0..across - 1 {
            let a = i * across + k;
            let (b, c, d) = (a + 1, a + across, a + across + 1);
            // Counter-clockwise from above, as the grids are: along is +X, across is +Z.
            mesh.indices.extend_from_slice(&[a, b, c, c, b, d]);
        }
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(shape: &str) -> WaterBody {
        WaterBody::parse(&format!("(shape: {shape}, level: 5.0)")).unwrap()
    }

    #[test]
    fn a_basin_is_coarse_inside_fine_at_its_edge_and_covers_every_cell_once() {
        let n = 41u32;
        // A square of ground with a bite out of a corner.
        let bed = (0..n * n)
            .map(|k| match (k % n < 5, k / n < 5) {
                (true, true) => f32::INFINITY,
                _ => 0.0,
            })
            .collect();
        let grid = BedGrid {
            min: [-10.0, 0.0],
            cell: 2.0,
            size: [n, n],
            bed,
        };
        let mut pool = body("Ocean");
        pool.shape = Shape::Basin(grid.into());
        let mesh = surface_mesh(&pool, 2.0);
        let area = |mesh: &SurfaceMesh| -> f32 {
            mesh.indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|t| {
                    let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
                    let (u, v) = ([b[0] - a[0], b[2] - a[2]], [c[0] - a[0], c[2] - a[2]]);
                    (u[1] * v[0] - u[0] * v[1]) * 0.5
                })
                .sum()
        };
        // All but the 4 x 4 cells with no known corner; every triangle facing up.
        assert_eq!(area(&mesh), (40.0 * 40.0 - 16.0) * 4.0);
        assert!(mesh.indices.len() < 1600 * 2, "{}", mesh.indices.len());
        assert!(mesh.foam.is_empty() && falls(&pool, 5.0).is_none());
        pool.inflows.push(crate::Inflow {
            point: [30.0, 9.0, 40.0],
            direction: [0.0, 0.0, 1.0],
            speed: 2.0,
            width: 3.0,
        });
        let finer = surface_mesh(&pool, 2.0);
        assert!(finer.indices.len() > mesh.indices.len());
        assert_eq!(area(&finer), area(&mesh));
        assert!(finer.foam.iter().any(|f| *f > 0.5));
        let falls = falls(&pool, 5.0).unwrap();
        assert!(falls.positions.iter().all(|p| p[1] > 4.8 && p[1] <= 9.0));
    }

    #[test]
    fn every_shape_has_a_mesh_at_its_level() {
        let lake = surface_mesh(
            &body("Lake(shore: [(0.0, 0.0), (40.0, 0.0), (20.0, 30.0)])"),
            2.0,
        );
        assert!(lake.indices.len() > 100 && lake.indices.len().is_multiple_of(3));
        assert!(lake.positions.iter().all(|p| p[1] == 5.0));
        // Nothing far outside the triangle.
        assert!(lake.positions.iter().all(|p| p[0] > -6.0 && p[2] < 36.0));
        let river = surface_mesh(
            &body("River(points: [(0.0, 3.0, 0.0), (50.0, 2.0, 0.0)], width: 8.0)"),
            1.0,
        );
        assert!(
            river.positions.iter().any(|p| p[1] == 3.0)
                && river.positions.iter().any(|p| p[1] == 2.0)
        );
        let ocean = surface_mesh(&body("Ocean"), 1.0);
        assert!(ocean.follows_camera);
        let far = ocean
            .positions
            .iter()
            .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
            .fold(0.0, f32::max);
        assert!(far > 19_000.0);
        let pool = surface_mesh(&body("Custom(min: (0.0, 0.0), max: (10.0, 4.0))"), 1.0);
        assert!(!pool.indices.is_empty());
        // The river's middle flows along it; still water does not flow.
        let middle = river
            .positions
            .iter()
            .position(|p| (p[0] - 25.0).abs() < 0.6 && p[2].abs() < 0.6)
            .unwrap();
        assert!(river.flow[middle][0] > 0.5, "{:?}", river.flow[middle]);
        assert!(lake.flow.iter().all(|f| *f == [0.0, 0.0]));
        for mesh in [&lake, &river, &ocean, &pool] {
            assert_eq!(mesh.flow.len(), mesh.positions.len());
            assert!(
                mesh.indices
                    .iter()
                    .all(|&i| (i as usize) < mesh.positions.len())
            );
        }
    }
}
