//! Tunnels through a terrain (ABI 1.60, ADR 0160): where a path runs under the ground, the
//! holes its openings need, and the geometry that lines them.
//!
//! The path is the middle of the tunnel's floor. Across it the tube is `2 × radius` wide, with
//! walls `radius / 2` high under a round arch, so `1.5 × radius` tall in the middle. Ground is a
//! height field, one height to a point, so the tube runs beneath it untouched wherever the
//! whole tube is buried. Only where the ground's surface passes *through* the tube, on the
//! hillside at each end, are cells cut out.
//!
//! Cells are metres across, so a cut's edge is a staircase. What hides it is the tunnel's
//! outside: a shell over the tube draped onto the ground, past the widest cut and wherever a
//! cell is cut, which is also the portal's collar.
//!
//! Everything here is in the terrain's own space (metres from its centre, heights above its
//! entity), and nothing here changes the terrain: [`plan`] says which cells to cut.

use std::collections::BTreeSet;

use ackee_core::math::{Vec2, Vec3};

use crate::TerrainStreamer;
use crate::edit::Grid;

/// Spans of the arch.
const ARCH: usize = 16;
/// How far the outside sits over the ground it is draped on, so the two never fight.
const DRAPE_LIFT: f32 = 0.12;
/// Ground less than this over the floor is left under it.
const FLOOR_LIFT: f32 = 0.05;
/// How far under the ground the outer edge of the collar is, to leave a clean line on it.
const TUCK: f32 = 0.3;
/// Ground this far over the floor is a hillside, not a bump on the road.
const BURIED: f32 = 0.1;
/// The most cross-sections a tunnel has; a longer path's stand further apart.
const MAX_STATIONS: usize = 8192;

/// A tunnel's submeshes, by material slot.
pub const SLOT_LINING: u32 = 0;
pub const SLOT_FLOOR: u32 = 1;
pub const SLOT_OUTSIDE: u32 = 2;

/// A stretch of a tunnel's inside, for lighting: a tube of `radius` between two points of its
/// floor, and how much of the sky each end sees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shelter {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    pub sky_a: f32,
    pub sky_b: f32,
}

/// A tunnel's geometry, about its [`TunnelPlan::anchor`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TunnelMesh {
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    /// Triangles per material slot ([`SLOT_LINING`] and the rest).
    pub indices: [Vec<u32>; 3],
}

/// A tunnel worked out for a terrain.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TunnelPlan {
    /// What the mesh is relative to: the path's first point.
    pub anchor: Vec3,
    pub mesh: TunnelMesh,
    /// The cells to cut, over the whole terrain, in order.
    pub cells: Vec<(u32, u32)>,
    /// The cells under the outside, whose trees and grass would grow through it.
    pub clear: Vec<(u32, u32)>,
    pub shelters: Vec<Shelter>,
    /// Metres of tube, along the floor.
    pub length: f32,
    /// Where the tube meets open air.
    pub openings: u32,
}

/// The height of a tunnel `radius` metres to a side.
pub fn height(radius: f32) -> f32 {
    radius * 1.5
}

/// How thick a tunnel's shell is.
fn thickness(radius: f32) -> f32 {
    (radius * 0.08).clamp(0.2, 0.6)
}

/// The height over the floor of a shell whose half width is `half`, `u` metres from the middle.
fn arch(radius: f32, half: f32, u: f32) -> f32 {
    radius * 0.5 + (half * half - u * u).max(0.0).sqrt()
}

/// A cross-section: its point on the floor and the way across it.
#[derive(Debug, Clone, Copy)]
struct Station {
    at: Vec3,
    right: Vec3,
    /// Metres along the path, negative on the run-out before its start.
    along: f32,
    /// On the path, not on the run-out past an end of it.
    on_path: bool,
}

/// The path as cross-sections about `spacing` apart, with `run_out` metres more at each end.
/// `None` for a path with no length on the ground plane or a stretch too near vertical.
fn stations(points: &[Vec3], spacing: f32, run_out: f32) -> Option<Vec<Station>> {
    let mut path: Vec<Vec3> = Vec::with_capacity(points.len());
    for &p in points {
        if path.last().is_none_or(|last| last.distance(p) > 1e-2) {
            path.push(p);
        }
    }
    if path.len() < 2 {
        return None;
    }
    let mut total = 0.0;
    for pair in path.windows(2) {
        let step = pair[1] - pair[0];
        if Vec2::new(step.x, step.z).length() < step.y.abs() {
            return None;
        }
        total += step.length();
    }
    let spacing = spacing.max(total / (MAX_STATIONS as f32 * 0.9));
    let steps = (total / spacing).ceil().max(1.0) as usize;
    let extra = (run_out / spacing).ceil() as usize;
    let first = (path[1] - path[0]).normalize();
    let last = (path[path.len() - 1] - path[path.len() - 2]).normalize();
    // The run-outs are level: they only carry the floor over a cut cell's edge.
    let level = |d: Vec3| Vec3::new(d.x, 0.0, d.z).normalize();
    let mut centres: Vec<(Vec3, f32, bool)> = Vec::with_capacity(steps + 2 * extra + 1);
    for i in (1..=extra).rev() {
        let d = i as f32 * spacing;
        centres.push((path[0] - level(first) * d, -d, false));
    }
    let (mut segment, mut before) = (0, 0.0);
    for i in 0..=steps {
        let d = total * i as f32 / steps as f32;
        while segment + 2 < path.len() && d > before + path[segment].distance(path[segment + 1]) {
            before += path[segment].distance(path[segment + 1]);
            segment += 1;
        }
        let (a, b) = (path[segment], path[segment + 1]);
        let t = ((d - before) / a.distance(b)).clamp(0.0, 1.0);
        centres.push((a.lerp(b, t), d, true));
    }
    for i in 1..=extra {
        let d = i as f32 * spacing;
        centres.push((path[path.len() - 1] + level(last) * d, total + d, false));
    }
    Some(
        (0..centres.len())
            .map(|i| {
                let (at, along, on_path) = centres[i];
                let next = centres[(i + 1).min(centres.len() - 1)].0;
                let previous = centres[i.saturating_sub(1)].0;
                let forward = (next - previous) * Vec3::new(1.0, 0.0, 1.0);
                let forward = forward.normalize_or(level(first));
                Station {
                    at,
                    right: Vec3::new(-forward.z, 0.0, forward.x),
                    along,
                    on_path,
                }
            })
            .collect(),
    )
}

/// A stretch of stations the tube runs through, both ends included.
#[derive(Debug, Clone, Copy)]
struct Run {
    first: usize,
    last: usize,
    /// Whether each end meets open air, and the station the hillside starts at there.
    open_first: Option<usize>,
    open_last: Option<usize>,
}

/// Works out a tunnel of `radius` along `points` (the middle of its floor) through a terrain.
/// `None` where no part of the path is deep enough to hold the tube, for a path with no length
/// or steeper than one in one, and for a radius that is not positive.
///
/// Where a path comes out of one hill and goes into the next, each hill gets its own tube. An
/// end of the path still deep underground is left open to what is there, so two tunnels can
/// meet.
pub fn plan(stream: &mut TerrainStreamer, points: &[Vec3], radius: f32) -> Option<TunnelPlan> {
    if !(radius > 0.0 && radius.is_finite()) || points.iter().any(|p| !p.is_finite()) {
        return None;
    }
    let mut grid = Grid::new(stream);
    let result = plan_on(&mut grid, points, radius);
    // Nothing was changed: this only gives the tiles back.
    grid.finish();
    result
}

fn plan_on(grid: &mut Grid<'_>, points: &[Vec3], radius: f32) -> Option<TunnelPlan> {
    let margin = grid.cell * 1.5;
    let spacing = grid.cell.min(radius * 0.5).max(0.25);
    let stations = stations(points, spacing, margin)?;
    let half = radius + thickness(radius);
    let crown = radius * 0.5 + half;
    let ground = |grid: &mut Grid<'_>, p: Vec3| {
        let (x, z) = grid.to_grid((f64::from(p.x), f64::from(p.z)));
        grid.ground(x, z)
    };
    // How far over the floor the ground is at each station: in the middle, and at most across it.
    let cover: Vec<(f32, f32)> = stations
        .iter()
        .map(|s| {
            let mut most = f32::NEG_INFINITY;
            for i in -4i32..=4 {
                let u = half * i as f32 / 4.0;
                if let Some(h) = ground(grid, s.at + s.right * u) {
                    most = most.max(h - s.at.y);
                }
            }
            let middle = ground(grid, s.at).map_or(f32::NEG_INFINITY, |h| h - s.at.y);
            (middle, most)
        })
        .collect();
    let runs = runs(&stations, &cover, radius, crown, margin);
    if runs.is_empty() {
        return None;
    }
    let anchor = points[0];
    let mut out = TunnelPlan {
        anchor,
        ..TunnelPlan::default()
    };
    let mut cells = BTreeSet::new();
    let mut clear = BTreeSet::new();
    for run in &runs {
        out.length += stations[run.last].along - stations[run.first].along;
        out.openings += u32::from(run.open_first.is_some()) + u32::from(run.open_last.is_some());
        let cut = cut_cells(grid, &stations, run, half, radius);
        let over_cut = rows_over(grid, &stations, run, &cut);
        cells.extend(cut);
        out.shelters.extend(shelters(&stations, run, radius));
        inside(&mut out.mesh, &stations, run, radius, anchor);
        let collar = grid.cell * 2.0;
        let drawn = outside(
            &mut out.mesh,
            &stations,
            run,
            radius,
            anchor,
            collar,
            &over_cut,
            |p| ground(grid, p),
        );
        let across = ((half + collar) / (grid.cell * 0.5)).ceil() as i32;
        for (s, _) in stations[run.first..].iter().zip(drawn).filter(|(_, d)| *d) {
            for k in -across..=across {
                let p = s.at + s.right * ((half + collar) * k as f32 / across as f32);
                let (x, z) = grid.to_grid((f64::from(p.x), f64::from(p.z)));
                clear.extend(grid.cell_at(x, z));
            }
        }
    }
    out.cells = cells.into_iter().collect();
    out.clear = clear.into_iter().collect();
    Some(out)
}

/// Where the tube runs: stretches with ground over the floor that somewhere cover the crown,
/// each carried `margin` past the hillside it opens from.
fn runs(
    stations: &[Station],
    cover: &[(f32, f32)],
    radius: f32,
    crown: f32,
    margin: f32,
) -> Vec<Run> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (i, s) in stations.iter().enumerate() {
        if !s.on_path || cover[i].1 <= BURIED {
            continue;
        }
        match spans.last_mut() {
            // A gap too short to be worth coming out into is part of the same tunnel.
            Some((_, last)) if s.along - stations[*last].along <= 2.0 * radius + margin => {
                *last = i;
            }
            _ => spans.push((i, i)),
        }
    }
    spans
        .into_iter()
        .filter(|&(a, b)| a < b && (a..=b).any(|i| cover[i].0 >= crown))
        .map(|(a, b)| {
            // An end of the path deep in the hill has no hillside to open from.
            let end_of_path = |i: usize, next: Option<usize>| {
                next.and_then(|n| stations.get(n))
                    .is_none_or(|n| !n.on_path)
                    && cover[i].0 >= crown
            };
            let open_first = (!end_of_path(a, a.checked_sub(1))).then_some(a);
            let open_last = (!end_of_path(b, Some(b + 1))).then_some(b);
            let (mut first, mut last) = (a, b);
            if open_first.is_some() {
                while first > 0 && stations[a].along - stations[first].along < margin {
                    first -= 1;
                }
            }
            if open_last.is_some() {
                while last + 1 < stations.len() && stations[last].along - stations[b].along < margin
                {
                    last += 1;
                }
            }
            Run {
                first,
                last,
                open_first,
                open_last,
            }
        })
        .collect()
}

/// Which cross-sections of a run (from its first) a cut cell is at: those within a cell's
/// diagonal of its middle.
fn rows_over(
    grid: &Grid<'_>,
    stations: &[Station],
    run: &Run,
    cells: &BTreeSet<(u32, u32)>,
) -> Vec<bool> {
    let row = &stations[run.first..=run.last];
    let at: Vec<Vec2> = row
        .iter()
        .map(|s| {
            let (x, z) = grid.to_grid((f64::from(s.at.x), f64::from(s.at.z)));
            Vec2::new(x, z)
        })
        .collect();
    let mut over = vec![false; row.len()];
    for &(c, r) in cells {
        let middle = Vec2::new(c as f32 + 0.5, r as f32 + 0.5);
        // Along the tube, at the part of it the cell is beside.
        let nearest = (0..at.len())
            .min_by(|&a, &b| {
                let to = |i: usize| at[i].distance_squared(middle);
                to(a).total_cmp(&to(b))
            })
            .unwrap_or(0);
        let reach = 0.75 * grid.cell;
        let along = |i: usize| (row[i].along - row[nearest].along).abs();
        over[nearest] = true;
        for i in (0..nearest).rev().take_while(|&i| along(i) <= reach) {
            over[i] = true;
        }
        for (i, over) in over.iter_mut().enumerate().skip(nearest + 1) {
            if along(i) > reach {
                break;
            }
            *over = true;
        }
    }
    over
}

/// The cells of a run whose ground passes through its tube, and those wholly under its floor and
/// collar whose ground is level with the floor, which would show through.
fn cut_cells(
    grid: &mut Grid<'_>,
    stations: &[Station],
    run: &Run,
    half: f32,
    radius: f32,
) -> BTreeSet<(u32, u32)> {
    let mut cells = BTreeSet::new();
    let step = grid.cell / 3.0;
    let across = (half / step).ceil() as i32;
    let hillside = run.open_first.unwrap_or(run.first)..=run.open_last.unwrap_or(run.last);
    let forward = |s: &Station| Vec3::new(s.right.z, 0.0, -s.right.x);
    let ends = [
        (stations[run.first].at, forward(&stations[run.first])),
        (stations[run.last].at, -forward(&stations[run.last])),
    ];
    let mut floor_and_top = |at: Vec3, right: Vec3, in_hillside: bool| {
        for k in -across..=across {
            let u = half * k as f32 / across as f32;
            let p = at + right * u;
            let (x, z) = grid.to_grid((f64::from(p.x), f64::from(p.z)));
            let Some(cell) = grid.cell_at(x, z) else {
                continue;
            };
            if cells.contains(&cell) {
                continue;
            }
            let Some(corners) = grid.cell_corners(cell.0, cell.1) else {
                continue;
            };
            let low = corners.into_iter().fold(f32::INFINITY, f32::min);
            let high = corners.into_iter().fold(f32::NEG_INFINITY, f32::max);
            let on_floor = || {
                [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter().all(|(c, r)| {
                    let corner = grid.grid_point((cell.0 + c) as f32, (cell.1 + r) as f32);
                    let to = |from: Vec3| Vec3::new(corner.0 - from.x, 0.0, corner.1 - from.z);
                    to(at).dot(right).abs() < half + grid.cell * 1.3
                        && ends.iter().all(|&(end, inward)| to(end).dot(inward) > 0.0)
                })
            };
            let through = low < at.y + arch(radius, half, u) && high > at.y + FLOOR_LIFT;
            let level = high > at.y - FLOOR_LIFT && high <= at.y + 2.0 * BURIED;
            if (in_hillside && through) || (level && on_floor()) {
                cells.insert(cell);
            }
        }
    };
    for (i, pair) in stations[run.first..=run.last].windows(2).enumerate() {
        let in_hillside =
            hillside.contains(&(run.first + i)) && hillside.contains(&(run.first + i + 1));
        let steps = ((pair[1].at.distance(pair[0].at)
            + half * (pair[1].right - pair[0].right).length())
            / step)
            .ceil()
            .max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            floor_and_top(
                pair[0].at.lerp(pair[1].at, t),
                pair[0].right.lerp(pair[1].right, t),
                in_hillside,
            );
        }
    }
    cells
}

/// How much of the sky is seen `distance` metres in from the nearest opening.
fn sky_at(distance: f32, radius: f32) -> f32 {
    let sky = (-distance.max(0.0) / (1.5 * radius)).exp();
    if sky < 0.005 { 0.0 } else { sky }
}

/// A run's inside as few straight stretches, closer together near the openings where the
/// daylight falls off. The shaders' tube is half the shell's thickness wider than the lining, so
/// a stretch that strays less than that from the path holds the lining and not the outside.
fn shelters(stations: &[Station], run: &Run, radius: f32) -> Vec<Shelter> {
    let along = |i: usize| stations[i].along;
    let depth = |i: usize| {
        let first = run
            .open_first
            .map_or(f32::INFINITY, |o| along(i) - along(o));
        let last = run.open_last.map_or(f32::INFINITY, |o| along(o) - along(i));
        first.min(last)
    };
    let sky = |i: usize| sky_at(depth(i), radius);
    let mut out = Vec::new();
    let mut from = run.first;
    while from < run.last {
        // As far on as one straight stretch stays true to the path and the daylight.
        let mut to = from + 1;
        while to < run.last {
            let next = to + 1;
            let (a, b) = (stations[from].at, stations[next].at);
            let (sky_a, sky_b) = (sky(from), sky(next));
            let true_to = (from + 1..next).all(|i| {
                let t = (along(i) - along(from)) / (along(next) - along(from));
                a.lerp(b, t).distance(stations[i].at) < 0.4 * thickness(radius)
                    && (sky_a + (sky_b - sky_a) * t - sky(i)).abs() < 0.06
            });
            if !true_to {
                break;
            }
            to = next;
        }
        out.push(Shelter {
            a: stations[from].at,
            b: stations[to].at,
            radius,
            sky_a: sky(from),
            sky_b: sky(to),
        });
        from = to;
    }
    out
}

impl TunnelMesh {
    fn vertex(&mut self, position: Vec3, normal: Vec3, uv: Vec2) -> u32 {
        self.positions.push(position);
        self.normals.push(normal);
        self.uvs.push(uv);
        self.positions.len() as u32 - 1
    }

    /// Two triangles over `[a, b, c, d]` (round the quad), wound to face the way their vertices'
    /// normals do. A triangle with no area is left out.
    fn quad(&mut self, slot: u32, [a, b, c, d]: [u32; 4]) {
        for tri in [[a, b, c], [a, c, d]] {
            let p = tri.map(|i| self.positions[i as usize]);
            let face = (p[1] - p[0]).cross(p[2] - p[0]);
            if face.length() < 1e-6 {
                continue;
            }
            let normal: Vec3 = tri.iter().map(|&i| self.normals[i as usize]).sum();
            let wound = match face.dot(normal) >= 0.0 {
                true => tri,
                false => [tri[0], tri[2], tri[1]],
            };
            self.indices[slot as usize].extend(wound);
        }
    }

    /// A flat-shaded quad facing toward `facing`.
    fn flat_quad(&mut self, slot: u32, p: [Vec3; 4], uv: [Vec2; 4], facing: Vec3) {
        let mut normal = (p[2] - p[0]).cross(p[3] - p[1]).normalize_or_zero();
        if normal == Vec3::ZERO {
            return;
        }
        if normal.dot(facing) < 0.0 {
            normal = -normal;
        }
        let v = std::array::from_fn(|i| self.vertex(p[i], normal, uv[i]));
        self.quad(slot, v);
    }
}

/// The inside's outline from the floor's left edge over the arch to its right: across, up, and
/// the normal facing in, for a shell of half width `half` on walls `radius / 2` high.
fn outline(radius: f32, half: f32) -> Vec<(f32, f32, Vec2)> {
    let wall = radius * 0.5;
    let mut points = vec![(-half, 0.0, Vec2::X)];
    for i in 0..=ARCH {
        let angle = std::f32::consts::PI * (1.0 - i as f32 / ARCH as f32);
        let (sin, cos) = angle.sin_cos();
        points.push((half * cos, wall + half * sin, Vec2::new(-cos, -sin)));
    }
    points.push((half, 0.0, Vec2::NEG_X));
    points
}

/// The walls, the arch and the floor, seen from within.
fn inside(mesh: &mut TunnelMesh, stations: &[Station], run: &Run, radius: f32, anchor: Vec3) {
    let outline = outline(radius, radius);
    let mut perimeter = vec![0.0];
    for pair in outline.windows(2) {
        let step = Vec2::new(pair[1].0 - pair[0].0, pair[1].1 - pair[0].1).length();
        perimeter.push(perimeter[perimeter.len() - 1] + step);
    }
    let mut previous: Option<(Vec<u32>, [u32; 2])> = None;
    for s in &stations[run.first..=run.last] {
        let at = s.at - anchor;
        let ring: Vec<u32> = outline
            .iter()
            .zip(&perimeter)
            .map(|(&(u, y, n), &p)| {
                mesh.vertex(
                    at + s.right * u + Vec3::Y * y,
                    s.right * n.x + Vec3::Y * n.y,
                    Vec2::new(p, s.along),
                )
            })
            .collect();
        let floor = [-radius, radius]
            .map(|u| mesh.vertex(at + s.right * u, Vec3::Y, Vec2::new(u + radius, s.along)));
        if let Some((last_ring, last_floor)) = previous {
            for i in 0..ring.len() - 1 {
                mesh.quad(
                    SLOT_LINING,
                    [last_ring[i], last_ring[i + 1], ring[i + 1], ring[i]],
                );
            }
            mesh.quad(
                SLOT_FLOOR,
                [last_floor[0], last_floor[1], floor[1], floor[0]],
            );
        }
        previous = Some((ring, floor));
    }
}

/// The shell and its collar, draped on the ground, where the tube is not wholly buried; and the
/// face round each opening. `over_cut` says which cross-sections a cut cell is at; the answer,
/// which of them the outside is over.
#[allow(clippy::too_many_arguments)]
fn outside(
    mesh: &mut TunnelMesh,
    stations: &[Station],
    run: &Run,
    radius: f32,
    anchor: Vec3,
    collar: f32,
    over_cut: &[bool],
    mut ground: impl FnMut(Vec3) -> Option<f32>,
) -> Vec<bool> {
    let half = radius + thickness(radius);
    // Across: the collar on the ground, then the shell, then the collar. The shell's edges are
    // there twice, once on the ground and once on the wall, which makes the wall.
    let mut across: Vec<(f32, bool)> = Vec::new();
    for i in 0..=3 {
        across.push((-half - collar * (1.0 - i as f32 / 3.0), false));
    }
    for i in 0..=ARCH {
        let angle = std::f32::consts::PI * (1.0 - i as f32 / ARCH as f32);
        across.push((half * angle.cos(), true));
    }
    for i in 0..=3 {
        across.push((half + collar * i as f32 / 3.0, false));
    }
    // Each station's outline, and whether the ground anywhere across it is below the shell.
    let rows: Vec<(Vec<Vec3>, bool)> = stations[run.first..=run.last]
        .iter()
        .map(|s| {
            let mut bare = false;
            let row = across
                .iter()
                .enumerate()
                .map(|(k, &(u, shell))| {
                    let at = s.at + s.right * u;
                    let over = ground(at).map_or(-radius, |h| h - s.at.y);
                    let y = if shell {
                        let top = arch(radius, half, u);
                        bare |= over < top;
                        top.max(over + DRAPE_LIFT)
                    } else if k == 0 || k == across.len() - 1 {
                        over - TUCK
                    } else {
                        over + DRAPE_LIFT
                    };
                    at - anchor + Vec3::Y * y
                })
                .collect();
            (row, bare)
        })
        .collect();
    let along = |i: usize| stations[run.first + i].along;
    // Drawn where the shell is bare or a cell is cut, and a little past that: over the staircase
    // the cut left.
    let drawn: Vec<bool> = (0..rows.len())
        .map(|i| {
            let near = |j: &usize| (along(*j) - along(i)).abs() <= collar * 0.5;
            (0..=i)
                .rev()
                .take_while(near)
                .any(|j| rows[j].1 || over_cut[j])
                || (i..rows.len())
                    .take_while(near)
                    .any(|j| rows[j].1 || over_cut[j])
        })
        .collect();
    for i in 0..rows.len().saturating_sub(1) {
        if !(drawn[i] || drawn[i + 1]) {
            continue;
        }
        let (a, b) = (&rows[i].0, &rows[i + 1].0);
        let right = stations[run.first + i].right;
        for k in 0..across.len() - 1 {
            // Over the ground or the tube it faces up, however the hillside leans; only the
            // walls, which have no width across, face to their side.
            let outward = match across[k + 1].0 - across[k].0 > 1e-3 {
                true => Vec3::Y,
                false => right * across[k].0,
            };
            let uv = |k: usize, d: f32| Vec2::new(across[k].0, d);
            mesh.flat_quad(
                SLOT_OUTSIDE,
                [a[k], a[k + 1], b[k + 1], b[k]],
                [
                    uv(k, along(i)),
                    uv(k + 1, along(i)),
                    uv(k + 1, along(i + 1)),
                    uv(k, along(i + 1)),
                ],
                outward,
            );
        }
    }
    // The faces: the shell's thickness, seen from the road.
    let (inner, outer) = (outline(radius, radius), outline(radius, half));
    let mut face = |at: usize, outward: f32| {
        let s = stations[at];
        let forward = Vec3::new(s.right.z, 0.0, -s.right.x) * outward;
        let point = |(u, y, _): (f32, f32, Vec2)| s.at - anchor + s.right * u + Vec3::Y * y;
        let uv = |(u, y, _): (f32, f32, Vec2)| Vec2::new(u, y);
        for i in 0..inner.len() - 1 {
            let round = [inner[i], outer[i], outer[i + 1], inner[i + 1]];
            mesh.flat_quad(SLOT_OUTSIDE, round.map(point), round.map(uv), forward);
        }
    };
    if run.open_first.is_some() {
        face(run.first, -1.0);
    }
    if run.open_last.is_some() {
        face(run.last, 1.0);
    }
    drawn
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        CELL_RESOLUTION, StreamingSettings, TerrainLayer, TerrainLayout, TerrainManifest, TileData,
    };

    /// A 2 × 2 terrain, 512 m across (1 m cells) and 100 m tall: flat at 10 m with a ridge along
    /// Z over the middle, 40 m higher at its crest and 60 m to each foot.
    fn ridge() -> TerrainStreamer {
        let manifest = TerrainManifest::new((2, 2), vec![TerrainLayer::new("ground")]);
        let layout = TerrainLayout {
            tiles: (2, 2),
            world_size: 512.0,
            height_scale: 100.0,
        };
        let mut stream = TerrainStreamer::new(
            std::path::Path::new("/nowhere/test.terrain.ron"),
            manifest,
            layout,
            StreamingSettings::default(),
        );
        for z in 0..2 {
            for x in 0..2 {
                let mut tile = TileData::flat(0);
                for r in 0..=CELL_RESOLUTION {
                    for c in 0..=CELL_RESOLUTION {
                        let from_crest = ((x * CELL_RESOLUTION + c) as f32 - 256.0).abs();
                        let h = 10.0 + 40.0 * (1.0 - from_crest / 60.0).max(0.0);
                        tile.set_height(c, r, (h / 100.0 * 65535.0).round() as u16);
                    }
                }
                stream.set_tile_override(x, z, std::sync::Arc::new(tile));
            }
        }
        stream
    }

    fn through() -> [Vec3; 2] {
        [Vec3::new(-100.0, 10.0, 0.0), Vec3::new(100.0, 10.0, 0.0)]
    }

    #[test]
    fn a_path_through_a_ridge_opens_on_both_sides_and_cuts_only_the_hillsides() {
        let mut stream = ridge();
        let plan = plan(&mut stream, &through(), 5.0).expect("there is a ridge");
        assert_eq!(plan.openings, 2);
        assert!((115.0..130.0).contains(&plan.length), "{}", plan.length);
        assert!(!plan.cells.is_empty());
        for &(c, r) in &plan.cells {
            let (x, z) = (c as f32 + 0.5 - 256.0, r as f32 + 0.5 - 256.0);
            assert!(z.abs() < 7.0, "beside the tube: {x} {z}");
            // The crown is 7.9 m up, 12 m in from the foot.
            assert!((46.0..62.0).contains(&x.abs()), "over the tube: {x} {z}");
        }
        assert!(plan.cells.iter().any(|c| c.0 < 256) && plan.cells.iter().any(|c| c.0 > 256));
    }

    /// Done-when: no gap shows. Every point of a cut cell has the tunnel's outside over it: the
    /// lining under it is not enough, seen from behind.
    #[test]
    fn the_mesh_covers_every_cut_cell() {
        let mut stream = ridge();
        // On a slant and climbing, so the staircase has every shape.
        let path = [Vec3::new(-100.0, 10.0, -40.0), Vec3::new(100.0, 16.0, 30.0)];
        assert_covered(&plan(&mut stream, &path, 4.0).expect("there is a ridge"));
    }

    fn assert_covered(plan: &TunnelPlan) {
        let triangles: Vec<[Vec3; 3]> = plan.mesh.indices[SLOT_OUTSIDE as usize]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| std::array::from_fn(|i| plan.mesh.positions[t[i] as usize] + plan.anchor))
            .collect();
        let covered = |x: f32, z: f32| {
            triangles.iter().any(|t| {
                let side = |a: Vec3, b: Vec3| (b.x - a.x) * (z - a.z) - (b.z - a.z) * (x - a.x);
                let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
                s.iter().all(|&v| v >= -1e-3) || s.iter().all(|&v| v <= 1e-3)
            })
        };
        for &(c, r) in &plan.cells {
            for (u, v) in [
                (0.02, 0.02),
                (0.98, 0.02),
                (0.02, 0.98),
                (0.98, 0.98),
                (0.5, 0.5),
            ] {
                let (x, z) = (c as f32 + u - 256.0, r as f32 + v - 256.0);
                assert!(covered(x, z), "a gap at {x} {z}");
            }
        }
    }

    #[test]
    fn the_inside_faces_in_and_the_outside_out() {
        let mut stream = ridge();
        let plan = plan(&mut stream, &through(), 5.0).unwrap();
        let mesh = &plan.mesh;
        for (slot, indices) in mesh.indices.iter().enumerate() {
            assert!(!indices.is_empty(), "slot {slot}");
            for t in indices.as_chunks::<3>().0 {
                let p: [Vec3; 3] = std::array::from_fn(|i| mesh.positions[t[i] as usize]);
                let face = (p[1] - p[0]).cross(p[2] - p[0]);
                let centre = (p[0] + p[1] + p[2]) / 3.0;
                let inward = Vec3::new(0.0, 2.5 - centre.y, -centre.z);
                match slot as u32 {
                    SLOT_LINING => assert!(face.dot(inward) > 0.0, "{p:?}"),
                    SLOT_FLOOR => assert!(face.y > 0.0),
                    _ => {}
                }
            }
        }
    }

    /// Beside a tube that runs along a slope the collar leans toward the tube on its high side,
    /// and is still seen from above.
    #[test]
    fn the_outside_is_seen_from_above_on_a_slope() {
        let mut stream = ridge();
        let path = [Vec3::new(-75.0, 12.0, -60.0), Vec3::new(-20.0, 12.0, 60.0)];
        let plan = plan(&mut stream, &path, 4.0).expect("the ridge's side");
        let mesh = &plan.mesh;
        for t in mesh.indices[SLOT_OUTSIDE as usize].as_chunks::<3>().0 {
            let p: [Vec3; 3] = std::array::from_fn(|i| mesh.positions[t[i] as usize]);
            let face = (p[1] - p[0]).cross(p[2] - p[0]);
            assert!(face.y > -1e-3 * face.length().max(1.0), "{p:?}");
        }
        assert!(plan.clear.len() > plan.cells.len());
    }

    #[test]
    fn daylight_falls_off_inward() {
        let mut stream = ridge();
        let plan = plan(&mut stream, &through(), 5.0).unwrap();
        let (first, last) = (plan.shelters[0], plan.shelters[plan.shelters.len() - 1]);
        assert_eq!((first.sky_a, last.sky_b), (1.0, 1.0));
        let darkest = plan
            .shelters
            .iter()
            .fold(1.0f32, |sky, s| sky.min(s.sky_a).min(s.sky_b));
        assert!(darkest < 0.01, "{darkest}");
        assert!(plan.shelters.len() < 24, "{}", plan.shelters.len());
        for pair in plan.shelters.windows(2) {
            assert_eq!((pair[0].b, pair[0].sky_b), (pair[1].a, pair[1].sky_a));
        }
    }

    /// The same where the ground is rough, which puts cells in the cut whose own middle the tube
    /// does not reach.
    #[test]
    fn the_mesh_covers_every_cut_cell_on_rough_ground() {
        for (seed, slant) in [(1u32, 0.0), (2, 25.0), (3, -40.0), (4, 60.0), (5, 10.0)] {
            let mut stream = ridge();
            let bumps = crate::edit::Sculpt {
                tool: crate::edit::SculptTool::Noise,
                center: (0.0, 0.0),
                radius: 150.0,
                hardness: 1.0,
                amount: 4.0,
                target: 0.0,
                noise_size: 5.0,
                seed,
                clear: Default::default(),
            };
            crate::edit::sculpt(&mut stream, &bumps);
            let path = [
                Vec3::new(-100.0, 12.0, -slant),
                Vec3::new(100.0, 14.0, slant),
            ];
            let plan = plan(&mut stream, &path, 4.0).expect("there is a ridge");
            assert_covered(&plan);
        }
    }

    /// The shaders allow half the shell's thickness round a stretch (`sky_shelter` in
    /// `common/frame.wesl`): all of a bending tunnel's lining is inside one, and none of its shell.
    #[test]
    fn shelters_hold_the_lining_of_a_bend_and_not_its_outside() {
        let mut stream = ridge();
        let bend: Vec<Vec3> = (0..=40)
            .map(|i| {
                let t = i as f32 / 40.0;
                let z = 25.0 * (std::f32::consts::PI * t).sin();
                Vec3::new(-100.0 + 200.0 * t, 10.0, z)
            })
            .collect();
        let radius = 5.0;
        let plan = plan(&mut stream, &bend, radius).unwrap();
        assert!(plan.shelters.len() < 24, "{}", plan.shelters.len());
        let inside = |p: Vec3| {
            plan.shelters.iter().any(|s| {
                let (along, to) = (s.b - s.a, p - s.a);
                let flat = Vec2::new(along.x, along.z);
                let t = (Vec2::new(to.x, to.z).dot(flat) / flat.length_squared()).clamp(0.0, 1.0);
                let off = to - along * t;
                Vec2::new(off.x, off.z).length() <= radius + thickness(radius) * 0.5
            })
        };
        for (slot, expected) in [(SLOT_LINING, true), (SLOT_OUTSIDE, false)] {
            for &i in &plan.mesh.indices[slot as usize] {
                let p = plan.mesh.positions[i as usize] + plan.anchor;
                let t = (p.x + 100.0) / 200.0;
                let middle = 25.0 * (std::f32::consts::PI * t).sin();
                // Of the outside, its walls: not the face round the opening nor the crown.
                let wall = p.y < 12.0 && (p.z - middle).abs() > radius + 0.38 && p.x.abs() < 60.0;
                if slot == SLOT_LINING || wall {
                    assert_eq!(inside(p), expected, "slot {slot} at {p}");
                }
            }
        }
    }

    #[test]
    fn a_path_ending_inside_the_hill_has_one_opening() {
        let mut stream = ridge();
        let path = [Vec3::new(-100.0, 10.0, 0.0), Vec3::new(0.0, 10.0, 0.0)];
        let plan = plan(&mut stream, &path, 5.0).unwrap();
        assert_eq!(plan.openings, 1);
        assert_eq!(plan.shelters.last().unwrap().sky_b, 0.0);
    }

    #[test]
    fn no_hill_no_tunnel() {
        let mut stream = ridge();
        let over = [Vec3::new(-250.0, 10.0, 0.0), Vec3::new(-90.0, 10.0, 0.0)];
        assert!(plan(&mut stream, &over, 5.0).is_none(), "open ground");
        // Under the crest but higher than the tube can be buried.
        let high = [Vec3::new(-100.0, 46.0, 0.0), Vec3::new(100.0, 46.0, 0.0)];
        assert!(plan(&mut stream, &high, 5.0).is_none());
        assert!(plan(&mut stream, &through()[..1], 5.0).is_none());
        assert!(plan(&mut stream, &through(), 0.0).is_none());
        let shaft = [Vec3::new(0.0, 10.0, 0.0), Vec3::new(1.0, 40.0, 0.0)];
        assert!(plan(&mut stream, &shaft, 2.0).is_none());
    }
}
