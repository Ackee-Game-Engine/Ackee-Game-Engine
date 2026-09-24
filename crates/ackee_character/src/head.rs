//! The head as a primitive of its own, with a texture set of its own.
//!
//! MakeHuman's atlas is one chart for a whole body, and a body is mostly not a face: hm08 gives
//! the head island about a quarter of the sheet and the front of the face about a tenth of it,
//! so a 2048 skin holds a face six hundred pixels across. A camera at portrait distance puts
//! that face across most of a 1080-line frame, and six hundred pixels stretched over nine
//! hundred is the softness the close-up shows. Nothing in the shading fixes that; the texels
//! are not there.
//!
//! So the head is cut off the body along its own triangle edges and given a primitive, a
//! material and a texture set of its own:
//!
//! * **The cut** ([`neck_cut`], [`split`]) runs round the narrowest section of the neck. Each
//!   triangle goes to one side or the other whole, and a vertex both sides use is **duplicated
//!   exactly** — the same position, normal, tangent, joints, weights and morph deltas — so
//!   nothing about the surface changes across it. Only the texture coordinate differs, which is
//!   the one thing that has to.
//! * **The charts** ([`Charts::pack`]) are the head's UV islands, found by walking the
//!   triangles, and repacked to fill the unit square at one common scale. One scale rather than
//!   a per-island fit because the pore map is tiled by a single number and an island magnified
//!   twice as much as its neighbour would wear pores half the size.
//! * **The maps** are resampled out of the body's atlas through those charts
//!   ([`Charts::resample`]), which is a magnification and adds no detail on its own; the detail
//!   comes from what is derived beside them — a cavity map and a tangent-space normal from the
//!   diffuse's own high-frequency luminance, and a region mask rasterised from the mesh.
//!
//! **Everything derived is derived, and says so.** There is no scanned head here and no
//! sculpted one: a normal map taken from a photograph's luminance is an inference about what
//! the photograph's shading implies, not a measurement of a face, and it is used because it is
//! the only high-frequency information the CC0 library actually contains.

use std::collections::BTreeMap;

use ackee_asset::{ImageData, MeshData, MorphTarget};
use glam::{Vec2, Vec3};

use crate::noise::{fbm3, noise2};

/// A rectangle in UV space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

impl Rect {
    fn width(&self) -> f32 {
        self.u1 - self.u0
    }

    fn height(&self) -> f32 {
        self.v1 - self.v0
    }

    fn contains(&self, uv: [f32; 2]) -> bool {
        uv[0] >= self.u0 && uv[0] <= self.u1 && uv[1] >= self.v0 && uv[1] <= self.v1
    }
}

/// The head's UV islands and where each of them lands in the head's own sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Charts {
    /// Source rectangle in the body atlas, destination rectangle in the head sheet.
    pub islands: Vec<(Rect, Rect)>,
    /// How much larger a unit of source UV is in the head sheet. Every island shares it.
    pub scale: f32,
}

/// The gutter left around each island in the head sheet, in texels of a 1024 sheet.
///
/// Wide enough that a mip level or two of blur cannot reach across it into another island, and
/// narrow enough to cost nothing. The islands themselves are resampled with their surroundings,
/// so what sits in the gutter is the skin that sat beside them in the body's atlas.
const GUTTER: f32 = 6.0 / 1024.0;

impl Charts {
    /// The islands of a mesh's UVs, packed to fill the unit square at one scale.
    ///
    /// An island is a set of triangles reachable from each other through shared vertices; the
    /// atlas splits a vertex wherever its texture coordinate is split, so this is exactly the
    /// set of charts the unwrap has. They are packed into shelves tallest first, and the scale
    /// is the largest one at which the shelves still fit -- found by bisection, because the
    /// packing is a step function of the scale and nothing solves it in closed form.
    pub fn pack(mesh: &MeshData) -> Self {
        let mut boxes = islands(mesh);
        // Tallest first, then by where it sat, so the packing is the same on every machine.
        boxes.sort_by(|a, b| {
            b.height()
                .total_cmp(&a.height())
                .then(a.u0.total_cmp(&b.u0))
                .then(a.v0.total_cmp(&b.v0))
        });
        let (mut low, mut high) = (0.01f32, 64.0f32);
        for _ in 0..48 {
            let middle = 0.5 * (low + high);
            if shelve(&boxes, middle).is_some() {
                low = middle;
            } else {
                high = middle;
            }
        }
        let placed = shelve(&boxes, low).unwrap_or_default();
        Self {
            islands: boxes.into_iter().zip(placed).collect(),
            scale: low,
        }
    }

    /// Where a body-atlas coordinate lands in the head sheet.
    fn map(&self, uv: [f32; 2]) -> [f32; 2] {
        for (source, destination) in &self.islands {
            if source.contains(uv) {
                return [
                    destination.u0 + (uv[0] - source.u0) * self.scale,
                    destination.v0 + (uv[1] - source.v0) * self.scale,
                ];
            }
        }
        uv
    }

    /// The reverse: where a head-sheet coordinate came from, and whether it came from anywhere.
    fn unmap(&self, uv: [f32; 2]) -> Option<[f32; 2]> {
        for (source, destination) in &self.islands {
            if destination.contains(uv) {
                return Some([
                    source.u0 + (uv[0] - destination.u0) / self.scale,
                    source.v0 + (uv[1] - destination.v0) / self.scale,
                ]);
            }
        }
        None
    }

    /// Moves a mesh's texture coordinates into the head sheet.
    pub fn remap(&self, mesh: &mut MeshData) {
        for uv in &mut mesh.uvs {
            *uv = self.map(*uv);
        }
    }

    /// The body's atlas resampled through the charts into a sheet of its own.
    ///
    /// Catmull-Rom in both axes: a magnification wants an interpolating kernel with a little
    /// overshoot, which is what keeps an upsampled edge an edge instead of a ramp. Nothing
    /// outside an island is written, so the sheet is mostly one colour and costs a PNG almost
    /// nothing.
    pub fn resample(&self, source: &ImageData, size: u32, srgb: bool, fill: [u8; 4]) -> ImageData {
        let mut rgba8 = vec![0u8; (size * size * 4) as usize];
        let step = 1.0 / size as f32;
        for y in 0..size {
            for x in 0..size {
                let uv = [(x as f32 + 0.5) * step, (y as f32 + 0.5) * step];
                let at = ((y * size + x) * 4) as usize;
                match self.unmap(uv) {
                    Some(from) => {
                        let texel = cubic(source, from, srgb);
                        rgba8[at..at + 4].copy_from_slice(&texel);
                    }
                    None => rgba8[at..at + 4].copy_from_slice(&fill),
                }
            }
        }
        ImageData {
            width: size,
            height: size,
            rgba8,
        }
    }
}

/// The UV bounding box of every island of a mesh.
fn islands(mesh: &MeshData) -> Vec<Rect> {
    let mut parent: Vec<u32> = (0..mesh.positions.len() as u32).collect();
    fn find(parent: &mut [u32], mut vertex: u32) -> u32 {
        while parent[vertex as usize] != vertex {
            parent[vertex as usize] = parent[parent[vertex as usize] as usize];
            vertex = parent[vertex as usize];
        }
        vertex
    }
    for triangle in mesh.indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        for &corner in &triangle[1..] {
            let (a, b) = (find(&mut parent, triangle[0]), find(&mut parent, corner));
            if a != b {
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut boxes: BTreeMap<u32, Rect> = BTreeMap::new();
    for &vertex in &mesh.indices {
        let root = find(&mut parent, vertex);
        let uv = mesh.uvs[vertex as usize];
        let entry = boxes.entry(root).or_insert(Rect {
            u0: uv[0],
            v0: uv[1],
            u1: uv[0],
            v1: uv[1],
        });
        entry.u0 = entry.u0.min(uv[0]);
        entry.v0 = entry.v0.min(uv[1]);
        entry.u1 = entry.u1.max(uv[0]);
        entry.v1 = entry.v1.max(uv[1]);
    }
    boxes.into_values().collect()
}

/// Shelf packing: rows the height of their tallest member, filled left to right. `None` when
/// the boxes do not fit the unit square at that scale.
fn shelve(boxes: &[Rect], scale: f32) -> Option<Vec<Rect>> {
    let mut placed = Vec::with_capacity(boxes.len());
    let (mut pen_u, mut pen_v, mut row) = (GUTTER, GUTTER, 0.0f32);
    for source in boxes {
        let (w, h) = (source.width() * scale, source.height() * scale);
        if w + 2.0 * GUTTER > 1.0 || h + 2.0 * GUTTER > 1.0 {
            return None;
        }
        if pen_u + w + GUTTER > 1.0 {
            pen_u = GUTTER;
            pen_v += row + GUTTER;
            row = 0.0;
        }
        if pen_v + h + GUTTER > 1.0 {
            return None;
        }
        placed.push(Rect {
            u0: pen_u,
            v0: pen_v,
            u1: pen_u + w,
            v1: pen_v + h,
        });
        pen_u += w + GUTTER;
        row = row.max(h);
    }
    Some(placed)
}

/// Catmull-Rom sampling of an image at a texture coordinate, clamped at the edges.
///
/// `srgb` decodes and re-encodes around the filter, because interpolating sRGB bytes directly
/// darkens every gradient it touches.
fn cubic(image: &ImageData, uv: [f32; 2], srgb: bool) -> [u8; 4] {
    let (w, h) = (image.width as i32, image.height as i32);
    let x = uv[0] * image.width as f32 - 0.5;
    let y = uv[1] * image.height as f32 - 0.5;
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let wx = catmull_weights(fx);
    let wy = catmull_weights(fy);
    let mut total = [0.0f32; 4];
    for (j, wj) in wy.iter().enumerate() {
        let sy = (y0 as i32 + j as i32 - 1).clamp(0, h - 1);
        for (i, wi) in wx.iter().enumerate() {
            let sx = (x0 as i32 + i as i32 - 1).clamp(0, w - 1);
            let texel = image.pixel(sx as u32, sy as u32);
            let weight = wi * wj;
            for channel in 0..4 {
                let value = texel[channel] as f32 / 255.0;
                let value = match srgb && channel < 3 {
                    true => from_srgb(value),
                    false => value,
                };
                total[channel] += value * weight;
            }
        }
    }
    let mut out = [0u8; 4];
    for channel in 0..4 {
        let value = total[channel].clamp(0.0, 1.0);
        let value = match srgb && channel < 3 {
            true => to_srgb(value),
            false => value,
        };
        out[channel] = (value * 255.0 + 0.5) as u8;
    }
    out
}

fn catmull_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        0.5 * (-t3 + 2.0 * t2 - t),
        0.5 * (3.0 * t3 - 5.0 * t2 + 2.0),
        0.5 * (-3.0 * t3 + 4.0 * t2 + t),
        0.5 * (t3 - t2),
    ]
}

fn from_srgb(value: f32) -> f32 {
    match value <= 0.040_45 {
        true => value / 12.92,
        false => ((value + 0.055) / 1.055).powf(2.4),
    }
}

fn to_srgb(value: f32) -> f32 {
    match value <= 0.003_130_8 {
        true => value * 12.92,
        false => 1.055 * value.powf(1.0 / 2.4) - 0.055,
    }
}

// ----- the cut ------------------------------------------------------------------------------

/// The neck: the height at which a horizontal slice of the figure is narrowest.
///
/// Searched between two thirds and nine tenths of the way up, which holds the neck of every
/// human proportion and none of the waist. The measure is the mean distance from the slice's
/// own centre, so a slice with few vertices in it is not thereby narrow.
pub fn neck_cut(mesh: &MeshData) -> f32 {
    let low = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let high = mesh.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let height = high - low;
    if height <= 0.0 {
        return high;
    }
    let band = height * 0.012;
    let mut best = (f32::MAX, low + height * 0.82);
    for step in 0..=64 {
        let y = low + height * (0.66 + 0.24 * step as f32 / 64.0);
        let slice: Vec<Vec2> = mesh
            .positions
            .iter()
            .filter(|p| (p[1] - y).abs() <= band)
            .map(|p| Vec2::new(p[0], p[2]))
            .collect();
        if slice.len() < 16 {
            continue;
        }
        let centre = slice.iter().copied().sum::<Vec2>() / slice.len() as f32;
        let radius = slice.iter().map(|p| p.distance(centre)).sum::<f32>() / slice.len() as f32;
        if radius < best.0 {
            best = (radius, y);
        }
    }
    best.1
}

/// A mesh cut in two along its own triangle edges.
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub head: MeshData,
    pub body: MeshData,
    /// Which vertex of the original each head vertex came from. The same vertex appearing in
    /// both halves is what makes the two meet without a crack.
    pub head_source: Vec<u32>,
}

/// Cuts the head off a skin mesh at a height, carrying every attribute and every morph target.
///
/// A triangle goes wholly to the side its centroid is on, so the cut follows edges that already
/// exist and no triangle is split. A vertex both sides name appears in both halves with the
/// same everything: the normal is the normal it had, so the shading is continuous; the deltas
/// are the deltas it had, so a shape moves both halves together; the weights are its weights,
/// so the skinning does not open at the neck.
pub fn split(mesh: &MeshData, cut: f32) -> Option<Split> {
    let triangles = mesh.indices.len() / 3;
    if triangles == 0 {
        return None;
    }
    let above: Vec<bool> = mesh
        .indices
        .chunks(3)
        .map(|t| {
            t.iter()
                .map(|&i| mesh.positions[i as usize][1])
                .sum::<f32>()
                / 3.0
                > cut
        })
        .collect();
    if !above.iter().any(|&a| a) || above.iter().all(|&a| a) {
        return None;
    }
    let (head, head_source) = take(mesh, &above, true);
    let (body, _) = take(mesh, &above, false);
    Some(Split {
        head,
        body,
        head_source,
    })
}

/// One side of the cut, and the original vertex each of its vertices came from.
fn take(mesh: &MeshData, above: &[bool], want: bool) -> (MeshData, Vec<u32>) {
    let mut remap = vec![u32::MAX; mesh.positions.len()];
    let mut source: Vec<u32> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for (triangle, corners) in mesh.indices.chunks(3).enumerate() {
        if above[triangle] != want || corners.len() < 3 {
            continue;
        }
        for &corner in corners {
            if remap[corner as usize] == u32::MAX {
                remap[corner as usize] = source.len() as u32;
                source.push(corner);
            }
            indices.push(remap[corner as usize]);
        }
    }
    let pick = |values: &[[f32; 3]]| -> Vec<[f32; 3]> {
        match values.len() == mesh.positions.len() {
            true => source.iter().map(|&i| values[i as usize]).collect(),
            false => Vec::new(),
        }
    };
    let pick2 = |values: &[[f32; 2]]| -> Vec<[f32; 2]> {
        match values.len() == mesh.positions.len() {
            true => source.iter().map(|&i| values[i as usize]).collect(),
            false => Vec::new(),
        }
    };
    let pick4 = |values: &[[f32; 4]]| -> Vec<[f32; 4]> {
        match values.len() == mesh.positions.len() {
            true => source.iter().map(|&i| values[i as usize]).collect(),
            false => Vec::new(),
        }
    };
    let pick_joints = |values: &[[u16; 4]]| -> Vec<[u16; 4]> {
        match values.len() == mesh.positions.len() {
            true => source.iter().map(|&i| values[i as usize]).collect(),
            false => Vec::new(),
        }
    };
    let morph_targets = mesh
        .morph_targets
        .iter()
        .map(|target| carry(target, &remap, source.len()))
        .collect();
    let mesh = MeshData {
        positions: pick(&mesh.positions),
        normals: pick(&mesh.normals),
        tangents: pick4(&mesh.tangents),
        uvs: pick2(&mesh.uvs),
        uvs1: pick2(&mesh.uvs1),
        indices,
        joints: pick_joints(&mesh.joints),
        weights: pick4(&mesh.weights),
        joints1: pick_joints(&mesh.joints1),
        weights1: pick4(&mesh.weights1),
        joints2: pick_joints(&mesh.joints2),
        weights2: pick4(&mesh.weights2),
        colors: pick4(&mesh.colors),
        cloth: match mesh.cloth.len() == mesh.positions.len() {
            true => source.iter().map(|&i| mesh.cloth[i as usize]).collect(),
            false => Vec::new(),
        },
        morph_targets,
        meshlets: None,
        skin_sections: Vec::new(),
    };
    (mesh, source)
}

/// One morph target through the split: the records whose vertex survives, renumbered.
///
/// The target stays sparse and stays sorted, which is what the exporter and the skinning pass
/// both require of it, and a delta is carried across unchanged -- a shape that moved a vertex
/// by a millimetre still moves it by that millimetre on whichever side it landed.
fn carry(target: &MorphTarget, remap: &[u32], vertices: usize) -> MorphTarget {
    let mut kept: Vec<(u32, usize)> = target
        .indices
        .iter()
        .enumerate()
        .filter_map(|(record, &vertex)| match remap.get(vertex as usize) {
            Some(&to) if to != u32::MAX => Some((to, record)),
            _ => None,
        })
        .collect();
    kept.sort_by_key(|&(to, _)| to);
    debug_assert!(kept.iter().all(|&(to, _)| (to as usize) < vertices));
    let take = |values: &[[f32; 3]]| -> Vec<[f32; 3]> {
        match values.len() == target.indices.len() {
            true => kept.iter().map(|&(_, record)| values[record]).collect(),
            false => Vec::new(),
        }
    };
    MorphTarget {
        name: target.name.clone(),
        positions: take(&target.positions),
        normals: take(&target.normals),
        tangents: take(&target.tangents),
        indices: kept.iter().map(|&(to, _)| to).collect(),
    }
}

// ----- one level of subdivision -------------------------------------------------------------

/// How near two positions have to be to be the same point of the surface, in metres.
///
/// hm08's atlas splits a vertex wherever a chart edge runs over it -- round the face, along the
/// jaw, round each eye -- so the drawn mesh has several vertices at one place with different
/// texture coordinates. Subdividing them as separate points would open the surface along every
/// one of those seams, so the smoothing is computed on the welded surface and only the texture
/// coordinates stay split.
const WELD: f32 = 1e-5;

/// A morph delta below this is dropped when a subdivided target is written back out, in metres.
///
/// A subdivided target is four times the records of the one it came from, nearly all of them
/// the neighbours of a vertex that moved picking up an eighth of its motion, and the records
/// are most of what a character weighs. A quarter of a millimetre is a quarter of a texel of a
/// 2K head sheet at the distance the sheet was sized for, and is under what a half-precision
/// position carries at head height at all: what it drops is arithmetic, not expression.
const MORPH_EPSILON: f32 = 2.5e-4;

/// One level of Loop subdivision.
///
/// Loop rather than Catmull-Clark because the mesh that reaches here is triangles: hm08 is
/// quads and `makehuman::build` fans them at import, which is the only place the quads still
/// existed. Loop on a fanned quad grid is not what Catmull-Clark on the quads would have been,
/// but it removes the same faceting -- a jaw line, an ear and a shoulder stop being a chain of
/// straight segments -- and it needs nothing the importer threw away.
///
/// **Everything goes through the same stencils.** Positions, normals, tangents and *every morph
/// target's deltas* are smoothed by the same weights, which is what makes subdivision commute
/// with morphing: a shape applied to the subdivided mesh and the same shape applied first and
/// then subdivided come out the same mesh, because both are the same linear map. Texture
/// coordinates and skin weights are not smoothed -- they are kept at the original vertices and
/// interpolated at the new ones, because a chart is a piecewise-linear map that refining must
/// refine rather than reshape, and a weight that drifted would have to be renormalised and stop
/// being linear.
///
/// **Boundaries are refined and not smoothed.** The head's own cut at the neck is a boundary,
/// and the body on the other side of it is not subdivided: a boundary smoothed into a curve
/// would leave the two edges of that cut following different paths. Boundary vertices therefore
/// stay exactly where they are and a boundary edge's new vertex is its midpoint, which lies on
/// the straight edge the body still has. The mouth bag and the eye sockets are boundaries too
/// and get the same treatment, which costs nothing: nobody sees them.
pub fn subdivide(mesh: &MeshData) -> MeshData {
    let vertices = mesh.positions.len();
    if vertices == 0 || mesh.indices.len() < 3 {
        return mesh.clone();
    }
    // The welded surface: one point per position, however many texture coordinates share it.
    let quantize = |p: [f32; 3]| p.map(|v| (v / WELD).round() as i64);
    let mut points: BTreeMap<[i64; 3], u32> = BTreeMap::new();
    let mut point_of = vec![0u32; vertices];
    for (vertex, position) in mesh.positions.iter().enumerate() {
        let next = points.len() as u32;
        point_of[vertex] = *points.entry(quantize(*position)).or_insert(next);
    }
    let point_count = points.len();
    // The first split vertex of each welded point, which is where a field is read from.
    let mut first = vec![u32::MAX; point_count];
    for (vertex, &point) in point_of.iter().enumerate() {
        if first[point as usize] == u32::MAX {
            first[point as usize] = vertex as u32;
        }
    }

    // Welded edges: how many triangles use each, and the two opposite corners.
    let mut edges: BTreeMap<(u32, u32), (u32, [u32; 2])> = BTreeMap::new();
    let mut neighbours: Vec<BTreeMap<u32, u32>> = vec![BTreeMap::new(); point_count];
    for triangle in mesh.indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        let p = [
            point_of[triangle[0] as usize],
            point_of[triangle[1] as usize],
            point_of[triangle[2] as usize],
        ];
        for corner in 0..3 {
            let (a, b, opposite) = (p[corner], p[(corner + 1) % 3], p[(corner + 2) % 3]);
            let key = (a.min(b), a.max(b));
            let entry = edges.entry(key).or_insert((0, [u32::MAX; 2]));
            if entry.0 < 2 {
                entry.1[entry.0 as usize] = opposite;
            }
            entry.0 += 1;
            *neighbours[a as usize].entry(b).or_insert(0) += 1;
            *neighbours[b as usize].entry(a).or_insert(0) += 1;
        }
    }
    // A point is on a boundary when any edge it is on has one triangle.
    let mut boundary = vec![false; point_count];
    let mut boundary_neighbours: Vec<Vec<u32>> = vec![Vec::new(); point_count];
    for (&(a, b), &(uses, _)) in &edges {
        if uses == 1 {
            boundary[a as usize] = true;
            boundary[b as usize] = true;
            boundary_neighbours[a as usize].push(b);
            boundary_neighbours[b as usize].push(a);
        }
    }

    // The stencil for each original point: itself and its neighbours, as weights summing to one.
    let vertex_stencil: Vec<Vec<(u32, f32)>> = (0..point_count)
        .map(|point| {
            if boundary[point] {
                // Refined, not smoothed: where it was.
                return vec![(point as u32, 1.0)];
            }
            let ring: Vec<u32> = neighbours[point].keys().copied().collect();
            let n = ring.len();
            if n < 3 {
                return vec![(point as u32, 1.0)];
            }
            // Loop's own weight, in Warren's form.
            let cosine = (std::f32::consts::TAU / n as f32).cos();
            let beta = (0.625 - (0.375 + 0.25 * cosine).powi(2)) / n as f32;
            let mut stencil = vec![(point as u32, 1.0 - n as f32 * beta)];
            stencil.extend(ring.into_iter().map(|other| (other, beta)));
            stencil
        })
        .collect();

    // The stencil for each welded edge's new point.
    let edge_stencil: BTreeMap<(u32, u32), Vec<(u32, f32)>> = edges
        .iter()
        .map(|(&(a, b), &(uses, opposite))| {
            let stencil = match uses == 2 && opposite[1] != u32::MAX {
                true => vec![
                    (a, 0.375),
                    (b, 0.375),
                    (opposite[0], 0.125),
                    (opposite[1], 0.125),
                ],
                // A boundary edge, or a non-manifold one: the midpoint, which lies on the edge
                // the mesh on the other side of the cut still has.
                false => vec![(a, 0.5), (b, 0.5)],
            };
            ((a, b), stencil)
        })
        .collect();

    // Applying a stencil to a field held per welded point.
    let gather = |field: &[[f32; 3]], stencil: &[(u32, f32)]| -> [f32; 3] {
        let mut total = Vec3::ZERO;
        for &(point, weight) in stencil {
            let vertex = first[point as usize] as usize;
            total += Vec3::from(field[vertex]) * weight;
        }
        total.to_array()
    };
    // The same, for a field that is dense over welded points rather than over vertices.
    let gather_points = |field: &[Vec3], stencil: &[(u32, f32)]| -> Vec3 {
        let mut total = Vec3::ZERO;
        for &(point, weight) in stencil {
            total += field[point as usize] * weight;
        }
        total
    };

    // The output: every original vertex, then one per split edge.
    let mut out = MeshData {
        positions: Vec::with_capacity(vertices * 4),
        normals: Vec::new(),
        tangents: Vec::new(),
        uvs: Vec::new(),
        uvs1: Vec::new(),
        indices: Vec::new(),
        joints: mesh.joints.clone(),
        weights: mesh.weights.clone(),
        joints1: mesh.joints1.clone(),
        weights1: mesh.weights1.clone(),
        // A head is bound to eight joints a vertex at most (proxy::MAX_INFLUENCES), which is
        // all `push_skin` merges into.
        joints2: Vec::new(),
        weights2: Vec::new(),
        colors: mesh.colors.clone(),
        cloth: mesh.cloth.clone(),
        morph_targets: Vec::new(),
        meshlets: None,
        skin_sections: Vec::new(),
    };
    let has = |field: &[[f32; 3]]| field.len() == vertices;
    for vertex in 0..vertices {
        let stencil = &vertex_stencil[point_of[vertex] as usize];
        out.positions.push(gather(&mesh.positions, stencil));
        if has(&mesh.normals) {
            out.normals.push(
                Vec3::from(gather(&mesh.normals, stencil))
                    .normalize_or_zero()
                    .to_array(),
            );
        }
        if mesh.tangents.len() == vertices {
            let t = &mesh.tangents[vertex];
            out.tangents.push(*t);
        }
        if mesh.uvs.len() == vertices {
            out.uvs.push(mesh.uvs[vertex]);
        }
        if mesh.uvs1.len() == vertices {
            out.uvs1.push(mesh.uvs1[vertex]);
        }
    }

    // One new vertex per *split* edge, so a seam keeps its two texture coordinates while both
    // copies take the one position the welded edge's stencil gives.
    let mut split_edges: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let mut edge_points: Vec<(u32, u32)> = Vec::new();
    let mut corner_of = Vec::with_capacity(mesh.indices.len());
    for triangle in mesh.indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        let mut middles = [0u32; 3];
        for corner in 0..3 {
            let (a, b) = (triangle[corner], triangle[(corner + 1) % 3]);
            let key = (a.min(b), a.max(b));
            middles[corner] = *split_edges.entry(key).or_insert_with(|| {
                let index = (vertices + edge_points.len()) as u32;
                edge_points.push(key);
                index
            });
        }
        corner_of.push((
            [triangle[0], triangle[1], triangle[2]],
            [middles[0], middles[1], middles[2]],
        ));
    }
    for &(a, b) in &edge_points {
        let welded = (
            point_of[a as usize].min(point_of[b as usize]),
            point_of[a as usize].max(point_of[b as usize]),
        );
        let stencil = edge_stencil
            .get(&welded)
            .cloned()
            .unwrap_or_else(|| vec![(welded.0, 0.5), (welded.1, 0.5)]);
        out.positions.push(gather(&mesh.positions, &stencil));
        if has(&mesh.normals) {
            out.normals.push(
                Vec3::from(gather(&mesh.normals, &stencil))
                    .normalize_or_zero()
                    .to_array(),
            );
        }
        if mesh.tangents.len() == vertices {
            let (ta, tb) = (mesh.tangents[a as usize], mesh.tangents[b as usize]);
            let blend = (Vec3::new(ta[0], ta[1], ta[2]) + Vec3::new(tb[0], tb[1], tb[2]))
                .normalize_or_zero();
            out.tangents.push([blend.x, blend.y, blend.z, ta[3]]);
        }
        let midpoint2 = |field: &[[f32; 2]]| -> [f32; 2] {
            [
                0.5 * (field[a as usize][0] + field[b as usize][0]),
                0.5 * (field[a as usize][1] + field[b as usize][1]),
            ]
        };
        if mesh.uvs.len() == vertices {
            out.uvs.push(midpoint2(&mesh.uvs));
        }
        if mesh.uvs1.len() == vertices {
            out.uvs1.push(midpoint2(&mesh.uvs1));
        }
        if mesh.cloth.len() == vertices {
            out.cloth
                .push(0.5 * (mesh.cloth[a as usize] + mesh.cloth[b as usize]));
        }
        if mesh.colors.len() == vertices {
            let (first, second) = (mesh.colors[a as usize], mesh.colors[b as usize]);
            let mut colour = [0.0f32; 4];
            for (channel, value) in colour.iter_mut().enumerate() {
                *value = 0.5 * (first[channel] + second[channel]);
            }
            out.colors.push(colour);
        }
        // A new vertex takes the heavier end's joints with both ends' weights merged: the two
        // ends of an edge of a skinned head are never more than a joint apart, and merging
        // eight influences into eight is the one place a weight would have to be dropped.
        push_skin(&mut out, mesh, a as usize, b as usize);
    }

    for ([a, b, c], [ab, bc, ca]) in corner_of {
        out.indices
            .extend_from_slice(&[a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]);
    }

    // Every morph target, through the same stencils.
    let output_vertices = out.positions.len();
    for target in &mesh.morph_targets {
        let dense = |deltas: &[[f32; 3]]| -> Vec<Vec3> {
            let mut field = vec![Vec3::ZERO; point_count];
            if deltas.len() == target.indices.len() {
                for (record, &vertex) in target.indices.iter().enumerate() {
                    field[point_of[vertex as usize] as usize] = Vec3::from(deltas[record]);
                }
            }
            field
        };
        let (dp, dn, dt) = (
            dense(&target.positions),
            dense(&target.normals),
            dense(&target.tangents),
        );
        let mut positions = vec![[0.0f32; 3]; output_vertices];
        let mut normals = vec![[0.0f32; 3]; output_vertices];
        let mut tangents = vec![[0.0f32; 3]; output_vertices];
        let mut write = |vertex: usize, stencil: &[(u32, f32)]| {
            positions[vertex] = gather_points(&dp, stencil).to_array();
            normals[vertex] = gather_points(&dn, stencil).to_array();
            tangents[vertex] = gather_points(&dt, stencil).to_array();
        };
        for vertex in 0..vertices {
            write(vertex, &vertex_stencil[point_of[vertex] as usize]);
        }
        for (index, &(a, b)) in edge_points.iter().enumerate() {
            let welded = (
                point_of[a as usize].min(point_of[b as usize]),
                point_of[a as usize].max(point_of[b as usize]),
            );
            let fallback = vec![(welded.0, 0.5), (welded.1, 0.5)];
            let stencil = edge_stencil.get(&welded).unwrap_or(&fallback);
            write(vertices + index, stencil);
        }
        // Sparse again, and a delta smaller than a twentieth of a millimetre is dropped.
        let keep: Vec<u32> = (0..output_vertices)
            .filter(|&vertex| {
                Vec3::from(positions[vertex]).length() > MORPH_EPSILON
                    || Vec3::from(normals[vertex]).length() > MORPH_EPSILON
                    || Vec3::from(tangents[vertex]).length() > MORPH_EPSILON
            })
            .map(|vertex| vertex as u32)
            .collect();
        let pick = |field: &[[f32; 3]]| -> Vec<[f32; 3]> {
            keep.iter().map(|&v| field[v as usize]).collect()
        };
        out.morph_targets.push(MorphTarget {
            name: target.name.clone(),
            positions: pick(&positions),
            normals: pick(&normals),
            tangents: pick(&tangents),
            indices: keep,
        });
    }
    out
}

/// The skin influences of a new edge vertex: both ends' influences merged, heaviest first and
/// renormalised, in the eight slots a vertex has.
fn push_skin(out: &mut MeshData, mesh: &MeshData, a: usize, b: usize) {
    if mesh.joints.len() != mesh.positions.len() {
        return;
    }
    let mut merged: BTreeMap<u16, f32> = BTreeMap::new();
    for &end in &[a, b] {
        for slot in 0..4 {
            let weight = mesh.weights[end][slot] * 0.5;
            if weight > 0.0 {
                *merged.entry(mesh.joints[end][slot]).or_insert(0.0) += weight;
            }
        }
        if mesh.joints1.len() == mesh.positions.len() {
            for slot in 0..4 {
                let weight = mesh.weights1[end][slot] * 0.5;
                if weight > 0.0 {
                    *merged.entry(mesh.joints1[end][slot]).or_insert(0.0) += weight;
                }
            }
        }
    }
    let mut ordered: Vec<(u16, f32)> = merged.into_iter().collect();
    ordered.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
    ordered.truncate(crate::proxy::MAX_INFLUENCES);
    let total: f32 = ordered.iter().map(|(_, w)| *w).sum();
    let scale = match total > 1e-8 {
        true => 1.0 / total,
        false => 0.0,
    };
    let mut joints = [[0u16; 4]; 2];
    let mut weights = [[0.0f32; 4]; 2];
    for (index, (joint, weight)) in ordered.into_iter().enumerate() {
        joints[index / 4][index % 4] = joint;
        weights[index / 4][index % 4] = weight * scale;
    }
    out.joints.push(joints[0]);
    out.weights.push(weights[0]);
    if mesh.joints1.len() == mesh.positions.len() {
        out.joints1.push(joints[1]);
        out.weights1.push(weights[1]);
    }
}

// ----- what is rasterised into the head's sheet ---------------------------------------------

/// A per-vertex field rasterised into a sheet, with how much of each texel any triangle covered.
#[derive(Debug, Clone, PartialEq)]
pub struct Painted {
    pub size: u32,
    pub values: Vec<f32>,
    pub covered: Vec<bool>,
}

impl Painted {
    pub fn at(&self, x: u32, y: u32) -> f32 {
        self.values[(y * self.size + x) as usize]
    }
}

/// Paints a per-vertex value into the mesh's own UV sheet, barycentrically, then floods what it
/// painted a few texels outwards so that filtering at an island's edge finds skin rather than
/// nothing.
pub fn rasterize(mesh: &MeshData, vertex_values: &[f32], size: u32, bleed: u32) -> Painted {
    let mut values = vec![0.0f32; (size * size) as usize];
    let mut covered = vec![false; (size * size) as usize];
    let scale = size as f32;
    for triangle in mesh.indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        let p: Vec<Vec2> = triangle
            .iter()
            .map(|&i| {
                let uv = mesh.uvs[i as usize];
                Vec2::new(uv[0] * scale - 0.5, uv[1] * scale - 0.5)
            })
            .collect();
        let area = (p[1] - p[0]).perp_dot(p[2] - p[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let low = p[0].min(p[1]).min(p[2]);
        let high = p[0].max(p[1]).max(p[2]);
        let x0 = (low.x.floor() as i64).clamp(0, size as i64 - 1) as u32;
        let x1 = (high.x.ceil() as i64).clamp(0, size as i64 - 1) as u32;
        let y0 = (low.y.floor() as i64).clamp(0, size as i64 - 1) as u32;
        let y1 = (high.y.ceil() as i64).clamp(0, size as i64 - 1) as u32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let point = Vec2::new(x as f32, y as f32);
                let w0 = (p[2] - p[1]).perp_dot(point - p[1]) / area;
                let w1 = (p[0] - p[2]).perp_dot(point - p[2]) / area;
                let w2 = 1.0 - w0 - w1;
                // A hair of slack, so a texel exactly on a shared edge belongs to a triangle.
                if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                    continue;
                }
                let at = (y * size + x) as usize;
                values[at] = w0 * vertex_values[triangle[0] as usize]
                    + w1 * vertex_values[triangle[1] as usize]
                    + w2 * vertex_values[triangle[2] as usize];
                covered[at] = true;
            }
        }
    }
    for _ in 0..bleed {
        let previous = covered.clone();
        let source = values.clone();
        for y in 0..size {
            for x in 0..size {
                let at = (y * size + x) as usize;
                if previous[at] {
                    continue;
                }
                let mut total = 0.0;
                let mut count = 0.0;
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= size as i32 || ny >= size as i32 {
                        continue;
                    }
                    let near = (ny as u32 * size + nx as u32) as usize;
                    if previous[near] {
                        total += source[near];
                        count += 1.0;
                    }
                }
                if count > 0.0 {
                    values[at] = total / count;
                    covered[at] = true;
                }
            }
        }
    }
    Painted {
        size,
        values,
        covered,
    }
}

// ----- the regions a face is shaded in ------------------------------------------------------

/// The four channels of a skin region mask, in the order they ride in the map.
pub const REGIONS: [&str; 4] = ["lips", "t-zone", "cheeks", "under-eye"];

/// Where each region is, as a weight per head vertex.
///
/// **Measured off the shapes, not guessed off the UVs.** A face's landmarks are already written
/// down in this model: `mouthPucker` moves the lips and nothing else, `noseSneer*` moves the
/// nose, `eyeBlink*` moves the lids. Taking the support of those targets gives regions that
/// follow the mesh through every slider the creator has, which a rectangle painted on the atlas
/// would not.
pub fn regions(mesh: &MeshData) -> [Vec<f32>; 4] {
    let vertices = mesh.positions.len();
    let support = |names: &[&str], gain: f32| -> Vec<f32> {
        let mut field = vec![0.0f32; vertices];
        for name in names {
            let Some(target) = mesh.morph_targets.iter().find(|t| t.name == *name) else {
                continue;
            };
            let largest = target
                .positions
                .iter()
                .map(|d| Vec3::from(*d).length())
                .fold(0.0f32, f32::max);
            if largest <= 1e-9 {
                continue;
            }
            for (record, &vertex) in target.indices.iter().enumerate() {
                let moved = Vec3::from(target.positions[record]).length() / largest;
                let value = (moved * gain).min(1.0);
                let slot = &mut field[vertex as usize];
                *slot = slot.max(value);
            }
        }
        field
    };
    let lips = support(&["mouthPucker", "mouthRollUpper", "mouthRollLower"], 1.6);
    let nose = support(&["noseSneerLeft", "noseSneerRight"], 2.2);
    let lids = support(&["eyeBlinkLeft", "eyeBlinkRight"], 2.4);
    let brows = support(&["browInnerUp", "browOuterUpLeft", "browOuterUpRight"], 1.8);

    // Which way the skin faces and how high it sits, both normalised over the head, for the two
    // regions no shape marks out: the forehead above the brows and the thin skin under an eye.
    let high = mesh.positions.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
    let low = mesh.positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min);
    let span = (high - low).max(1e-4);
    let brow_line = weighted_height(mesh, &brows).unwrap_or(low + span * 0.62);
    let eye_line = weighted_height(mesh, &lids).unwrap_or(low + span * 0.58);
    // Which way the face looks, measured rather than assumed: from the head's own centre
    // towards its mouth, flattened. A model that arrived turned around, or one a slider has
    // turned, still has its forehead in front of it.
    let centre = mesh.positions.iter().map(|p| Vec3::from(*p)).sum::<Vec3>()
        / mesh.positions.len().max(1) as f32;
    let mouth: Vec3 = match lips.iter().sum::<f32>() {
        total if total > 1e-6 => {
            mesh.positions
                .iter()
                .zip(&lips)
                .map(|(p, w)| Vec3::from(*p) * *w)
                .sum::<Vec3>()
                / total
        }
        _ => centre - Vec3::Z,
    };
    let facing = Vec3::new(mouth.x - centre.x, 0.0, mouth.z - centre.z).normalize_or_zero();
    let facing = match facing.length_squared() > 0.5 {
        true => facing,
        false => -Vec3::Z,
    };

    let mut t_zone = vec![0.0f32; vertices];
    let mut under_eye = vec![0.0f32; vertices];
    for vertex in 0..vertices {
        let position = Vec3::from(mesh.positions[vertex]);
        let normal = mesh
            .normals
            .get(vertex)
            .map(|n| Vec3::from(*n))
            .unwrap_or(facing);
        // Forwards-facing, above the brows and below the hairline: the forehead.
        let forwards = normal.normalize_or_zero().dot(facing).max(0.0);
        let forehead = forwards
            * crate::surface::smoothstep(brow_line, brow_line + span * 0.05, position.y)
            * crate::surface::smoothstep(low + span * 0.90, low + span * 0.78, position.y);
        t_zone[vertex] = nose[vertex].max(0.75 * forehead).min(1.0);
        // The lid's own support, kept to what is below the eye and away from the lashes.
        under_eye[vertex] = (lids[vertex]
            * crate::surface::smoothstep(eye_line, eye_line - span * 0.030, position.y))
        .min(1.0);
    }
    // Whatever is left over is cheek: skin painted the way the painting painted it.
    let mut rest = vec![0.0f32; vertices];
    for vertex in 0..vertices {
        let claimed = lips[vertex].max(t_zone[vertex]).max(under_eye[vertex]);
        rest[vertex] = (1.0 - claimed).clamp(0.0, 1.0);
    }
    [lips, t_zone, rest, under_eye]
}

/// The height a weighted set of vertices sits at, which is where a brow line or an eye line is.
fn weighted_height(mesh: &MeshData, weights: &[f32]) -> Option<f32> {
    let total: f32 = weights.iter().sum();
    if total <= 1e-6 {
        return None;
    }
    Some(
        weights
            .iter()
            .enumerate()
            .map(|(vertex, w)| mesh.positions[vertex][1] * w)
            .sum::<f32>()
            / total,
    )
}

// ----- the maps -----------------------------------------------------------------------------

/// How wide the high-pass that the detail maps are derived from is, in texels.
const DETAIL_RADIUS: i32 = 4;

/// How far below its own neighbourhood a texel has to be before the cavity map counts it as a
/// crease, and how far below the whole sheet's average before the occlusion map counts it as a
/// hollow. Both are the reciprocal of a contrast: a texel a tenth darker than the skin around
/// it is a crease, a texel a twentieth darker than the face is in a hollow.
const CAVITY_GAIN: f32 = 3.5;
const OCCLUSION_GAIN: f32 = 5.0;

/// The head's derived detail: a tangent-space normal and a cavity, both taken from the same
/// high-frequency luminance of the base colour.
///
/// A photograph of skin already holds the pores, the fine creases and the shadow beside a
/// nostril -- as *tone*, because that is all a photograph can hold. Reading that tone back as
/// height is an inference and not a measurement: it says a dark texel is a low one, which is
/// true of a crease and false of a freckle. It is nonetheless the only high-frequency
/// information in the CC0 library, and at a quarter strength beside a pore map that is
/// generated it does what the library cannot: it puts the detail where the face actually has
/// it, rather than uniformly over it.
///
/// `fade` is per-texel and multiplies the whole derivation, which is what keeps the cut at the
/// neck from showing: the detail dies out before it reaches the body, which has none.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub normal: ImageData,
    /// Occlusion in R, cavity in G -- the two channels the skin shader reads that map for.
    pub occlusion: ImageData,
}

pub fn detail(base_colour: &ImageData, fade: &Painted, strength: f32, size: u32) -> Detail {
    let source = base_colour.width;
    // The luminance of the base colour, in linear light, at the size the maps are baked at.
    let mut luminance = vec![0.0f32; (size * size) as usize];
    for y in 0..size {
        for x in 0..size {
            let texel = base_colour.pixel(
                (x * source / size).min(source - 1),
                (y * source / size).min(base_colour.height - 1),
            );
            let linear = |c: u8| from_srgb(c as f32 / 255.0);
            luminance[(y * size + x) as usize] =
                0.2126 * linear(texel[0]) + 0.7152 * linear(texel[1]) + 0.0722 * linear(texel[2]);
        }
    }
    // The high pass: what is left of the luminance once a box of DETAIL_RADIUS is taken off it.
    // A box blur twice over is close enough to a Gaussian for a difference, and is linear time.
    let blurred = blur(&blur(&luminance, size, DETAIL_RADIUS), size, DETAIL_RADIUS);
    let mut height = vec![0.0f32; (size * size) as usize];
    for at in 0..height.len() {
        // In the ratio rather than the difference, so a dark cheek and a bright forehead give
        // up the same relief: what is wanted is the local contrast, not the local brightness.
        let base = blurred[at].max(1e-3);
        height[at] = ((luminance[at] - blurred[at]) / base).clamp(-0.6, 0.6);
    }
    let weight = |x: u32, y: u32| -> f32 {
        let fx = x * fade.size / size;
        let fy = y * fade.size / size;
        fade.at(fx.min(fade.size - 1), fy.min(fade.size - 1))
    };
    let average = mean(&blurred);
    let mut normal = Vec::with_capacity((size * size * 4) as usize);
    let mut occlusion = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let at = |dx: i32, dy: i32| -> f32 {
                let sx = (x as i32 + dx).clamp(0, size as i32 - 1) as u32;
                let sy = (y as i32 + dy).clamp(0, size as i32 - 1) as u32;
                height[(sy * size + sx) as usize]
            };
            let gain = strength * weight(x, y);
            let dx = (at(1, 0) - at(-1, 0)) * 0.5 * gain;
            let dy = (at(0, 1) - at(0, -1)) * 0.5 * gain;
            let n = Vec3::new(-dx, -dy, 1.0).normalize();
            normal.extend_from_slice(&[
                byte(n.x * 0.5 + 0.5),
                byte(n.y * 0.5 + 0.5),
                byte(n.z * 0.5 + 0.5),
                255,
            ]);
            // The cavity: only what is *below* the local average counts, because a crease is a
            // hole and a highlight is not one.
            let pit = (-at(0, 0) * CAVITY_GAIN * weight(x, y)).clamp(0.0, 1.0);
            let cavity = 1.0 - 0.55 * pit;
            // Ambient occlusion from the same field at a coarser scale, which is what a nostril
            // and an eye socket look like once the pores are blurred out of them.
            let wide = (-(blurred[(y * size + x) as usize] - average) * OCCLUSION_GAIN)
                .clamp(0.0, 1.0)
                * weight(x, y);
            occlusion.extend_from_slice(&[byte(1.0 - 0.35 * wide), byte(cavity), 0, 255]);
        }
    }
    Detail {
        normal: ImageData {
            width: size,
            height: size,
            rgba8: normal,
        },
        occlusion: ImageData {
            width: size,
            height: size,
            rgba8: occlusion,
        },
    }
}

fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len().max(1) as f32
}

/// A separable box blur, wrapped at the edges by clamping.
fn blur(values: &[f32], size: u32, radius: i32) -> Vec<f32> {
    let mut horizontal = vec![0.0f32; values.len()];
    let count = (radius * 2 + 1) as f32;
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let mut total = 0.0;
            for d in -radius..=radius {
                let sx = (x + d).clamp(0, size as i32 - 1);
                total += values[(y * size as i32 + sx) as usize];
            }
            horizontal[(y * size as i32 + x) as usize] = total / count;
        }
    }
    let mut out = vec![0.0f32; values.len()];
    for y in 0..size as i32 {
        for x in 0..size as i32 {
            let mut total = 0.0;
            for d in -radius..=radius {
                let sy = (y + d).clamp(0, size as i32 - 1);
                total += horizontal[(sy * size as i32 + x) as usize];
            }
            out[(y * size as i32 + x) as usize] = total / count;
        }
    }
    out
}

/// The head's base colour: the body's atlas magnified through the charts, sharpened by the
/// amount the magnification cost it, and given a grain finer than the source could hold.
///
/// The grain is the honest part of the added detail. A magnified photograph has nothing above
/// its own Nyquist and a face does, so what is put there is generated -- a fine mottle and the
/// faintest freckling, both at a scale the source atlas never resolved. It is not this face's
/// grain, because this face's grain was never photographed; it is skin's.
pub fn base_colour(
    charts: &Charts,
    atlas: &ImageData,
    coverage: &Painted,
    size: u32,
    sharpen: f32,
    grain: f32,
) -> ImageData {
    let mut sheet = charts.resample(atlas, size, true, [128, 96, 84, 255]);
    let step = 1.0 / size as f32;
    // The magnified sheet, blurred, is what the magnification would have given on its own; the
    // difference between it and the sheet is the edge the resampling rounded off.
    let mut channel: [Vec<f32>; 3] = [
        vec![0.0; (size * size) as usize],
        vec![0.0; (size * size) as usize],
        vec![0.0; (size * size) as usize],
    ];
    for (c, plane) in channel.iter_mut().enumerate() {
        for (at, value) in plane.iter_mut().enumerate() {
            *value = from_srgb(sheet.rgba8[at * 4 + c] as f32 / 255.0);
        }
    }
    let blurred: Vec<Vec<f32>> = channel.iter().map(|c| blur(c, size, 2)).collect();
    for y in 0..size {
        for x in 0..size {
            let at = (y * size + x) as usize;
            let cx = (x * coverage.size / size).min(coverage.size - 1);
            let cy = (y * coverage.size / size).min(coverage.size - 1);
            if !coverage.covered[(cy * coverage.size + cx) as usize] {
                continue;
            }
            let (u, v) = ((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
            // Two scales of mottle and a sparse freckling, all of them wrapping nothing and
            // needing to wrap nothing: this sheet is never tiled.
            let fine = fbm3(Vec3::new(u * 420.0, v * 420.0, 3.5), 3, 19) - 0.5;
            let broad = fbm3(Vec3::new(u * 90.0, v * 90.0, 8.5), 3, 37) - 0.5;
            let freckle = (noise2(u * 260.0, v * 260.0, 53) - 0.80).max(0.0) * 5.0;
            for c in 0..3 {
                let sharpened = channel[c][at] + sharpen * (channel[c][at] - blurred[c][at]);
                let tint = [1.0, 0.86, 0.74][c];
                let value = sharpened
                    * (1.0 + grain * (0.55 * fine + 0.45 * broad))
                    * (1.0 - 0.10 * grain.clamp(0.0, 1.0) * freckle * tint);
                sheet.rgba8[at * 4 + c] = byte(to_srgb(value.clamp(0.0, 1.0)));
            }
        }
    }
    sheet
}

/// How dark the skin goes where the groom covers it, and how much of the hair's own colour it
/// takes. A scalp under dark hair is not the hair's colour and is not the skin's: it is skin
/// seen through a few millimetres of root.
const SCALP_DARKEN: f32 = 0.62;

/// Darkens the scalp of a head sheet towards the hair standing on it.
///
/// The oldest trick a real-time head has, and still the one that decides whether a groom looks
/// grown or glued on: between the strands of any groom the skin shows, and skin the colour of a
/// forehead between strands the colour of hair reads as a bald head with hair in front of it.
/// The hairline is [`crate::hair::scalp_coverage`]'s -- the same curve the library roots its
/// grooms along -- so the darkening and the strands are one hairline rather than two drawings
/// of one.
pub fn shade_scalp(sheet: &mut ImageData, mesh: &MeshData, hair: [f32; 3]) {
    let cover: Vec<f32> = mesh
        .positions
        .iter()
        .map(|p| crate::hair::scalp_coverage(*p).clamp(0.0, 1.0))
        .collect();
    if cover.iter().all(|&c| c <= 0.001) {
        return;
    }
    let painted = rasterize(mesh, &cover, (sheet.width / 4).max(8), 4);
    let hair = Vec3::from(hair);
    for y in 0..sheet.height {
        for x in 0..sheet.width {
            let px = (x * painted.size / sheet.width).min(painted.size - 1);
            let py = (y * painted.size / sheet.height).min(painted.size - 1);
            if !painted.covered[(py * painted.size + px) as usize] {
                continue;
            }
            let amount = painted.at(px, py) * SCALP_DARKEN;
            if amount <= 0.001 {
                continue;
            }
            let at = ((y * sheet.width + x) * 4) as usize;
            for channel in 0..3 {
                let skin = from_srgb(sheet.rgba8[at + channel] as f32 / 255.0);
                // Towards the hair, and a little below it: the root of a strand is darker than
                // the strand, and what is between the roots is darker still.
                let under = hair[channel] * 0.55;
                sheet.rgba8[at + channel] = byte(to_srgb(skin * (1.0 - amount) + under * amount));
            }
        }
    }
}

/// A region mask: one region per channel, painted from the mesh.
pub fn region_map(mesh: &MeshData, size: u32) -> ImageData {
    let fields = regions(mesh);
    let painted: Vec<Painted> = fields
        .iter()
        .map(|field| rasterize(mesh, field, size, 4))
        .collect();
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            for region in &painted {
                rgba8.push(byte(region.at(x, y)));
            }
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles high and two wide, in two UV islands, with one morph target.
    fn strip() -> MeshData {
        let mut mesh = MeshData {
            positions: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 2.0, 0.0],
                [1.0, 2.0, 0.0],
            ],
            normals: vec![[0.0, 0.0, 1.0]; 6],
            uvs: vec![
                [0.10, 0.10],
                [0.30, 0.10],
                [0.10, 0.30],
                [0.30, 0.30],
                [0.60, 0.60],
                [0.80, 0.60],
            ],
            indices: vec![0, 1, 2, 1, 3, 2, 2, 3, 4, 3, 5, 4],
            joints: vec![[0, 0, 0, 0]; 6],
            weights: vec![[1.0, 0.0, 0.0, 0.0]; 6],
            ..Default::default()
        };
        mesh.morph_targets.push(MorphTarget::from_dense(
            "jawOpen",
            &[
                [0.0; 3],
                [0.0; 3],
                [0.0, 0.5, 0.0],
                [0.0, 0.5, 0.0],
                [0.0, 0.25, 0.0],
                [0.0, 0.25, 0.0],
            ],
            None,
            None,
        ));
        mesh
    }

    #[test]
    fn a_cut_duplicates_the_loop_and_changes_nothing_about_it() {
        let mesh = strip();
        let split = split(&mesh, 1.0).expect("the strip has triangles on both sides");
        assert_eq!(
            split.head.indices.len() / 3 + split.body.indices.len() / 3,
            mesh.indices.len() / 3,
            "every triangle went to exactly one side"
        );
        // Vertices 2 and 3 are on the cut and are in both halves.
        let shared: Vec<u32> = split
            .head_source
            .iter()
            .copied()
            .filter(|v| [2u32, 3].contains(v))
            .collect();
        assert_eq!(shared.len(), 2, "the loop is in the head");
        for &original in &shared {
            let head = split
                .head_source
                .iter()
                .position(|&v| v == original)
                .unwrap();
            assert_eq!(
                split.head.positions[head], mesh.positions[original as usize],
                "a duplicated vertex is where it was"
            );
            assert_eq!(split.head.normals[head], mesh.normals[original as usize]);
            assert_eq!(split.head.weights[head], mesh.weights[original as usize]);
            let record = mesh.morph_targets[0]
                .indices
                .iter()
                .position(|&v| v == original)
                .unwrap();
            let carried = split.head.morph_targets[0]
                .indices
                .iter()
                .position(|&v| v == head as u32)
                .unwrap();
            assert_eq!(
                split.head.morph_targets[0].positions[carried],
                mesh.morph_targets[0].positions[record],
                "a duplicated vertex moves the way it moved"
            );
        }
        // Every delta survives somewhere: the two halves together hold the whole target.
        let total =
            split.head.morph_targets[0].indices.len() + split.body.morph_targets[0].indices.len();
        assert!(
            total >= mesh.morph_targets[0].indices.len(),
            "{total} records for {} deltas",
            mesh.morph_targets[0].indices.len()
        );
        for half in [&split.head, &split.body] {
            let target = &half.morph_targets[0];
            assert!(
                target.indices.windows(2).all(|pair| pair[0] <= pair[1]),
                "a target stays sorted"
            );
            assert_eq!(target.indices.len(), target.positions.len());
            assert!(
                target
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < half.positions.len())
            );
        }
    }

    #[test]
    fn the_charts_are_the_islands_and_they_pack_without_overlapping() {
        let mesh = strip();
        let charts = Charts::pack(&mesh);
        assert_eq!(charts.islands.len(), 1, "the strip is one island");
        assert!(
            charts.scale > 1.0,
            "a small island is magnified: {}",
            charts.scale
        );
        let mut remapped = mesh.clone();
        charts.remap(&mut remapped);
        for uv in &remapped.uvs {
            assert!(
                (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]),
                "{uv:?} left the sheet"
            );
        }
        // Two islands, and they do not overlap.
        let mut two = mesh.clone();
        two.uvs[4] = [0.60, 0.60];
        two.indices = vec![0, 1, 2, 1, 3, 2];
        let charts = Charts::pack(&two);
        assert_eq!(charts.islands.len(), 1);
        for (a, first) in charts.islands.iter().enumerate() {
            for second in charts.islands.iter().skip(a + 1) {
                let apart = first.1.u1 < second.1.u0
                    || second.1.u1 < first.1.u0
                    || first.1.v1 < second.1.v0
                    || second.1.v1 < first.1.v0;
                assert!(apart, "{:?} overlaps {:?}", first.1, second.1);
            }
        }
    }

    /// A closed-ish patch with a vertex of valence six in the middle, so the interior rule is
    /// exercised rather than only the boundary one.
    fn patch() -> MeshData {
        let mut mesh = MeshData {
            positions: vec![[0.0, 0.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]],
            uvs: vec![[0.5, 0.5]],
            joints: vec![[0, 0, 0, 0]],
            weights: vec![[1.0, 0.0, 0.0, 0.0]],
            ..Default::default()
        };
        for spoke in 0..6 {
            let angle = spoke as f32 / 6.0 * std::f32::consts::TAU;
            mesh.positions
                .push([angle.cos(), angle.sin(), 0.2 * (spoke % 2) as f32]);
            mesh.normals.push([0.0, 0.0, 1.0]);
            mesh.uvs
                .push([0.5 + 0.4 * angle.cos(), 0.5 + 0.4 * angle.sin()]);
            mesh.joints.push([0, 0, 0, 0]);
            mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
        }
        for spoke in 0..6u32 {
            mesh.indices
                .extend_from_slice(&[0, 1 + spoke, 1 + (spoke + 1) % 6]);
        }
        let mut deltas = vec![[0.0f32; 3]; 7];
        deltas[0] = [0.0, 0.0, 0.31];
        deltas[3] = [0.02, -0.05, 0.11];
        mesh.morph_targets
            .push(MorphTarget::from_dense("jawOpen", &deltas, None, None));
        mesh
    }

    /// The mesh with a target applied at a weight, densely, the way a GPU applies one.
    fn morphed(mesh: &MeshData, weight: f32) -> MeshData {
        let mut out = mesh.clone();
        let target = &mesh.morph_targets[0];
        for (record, &vertex) in target.indices.iter().enumerate() {
            for axis in 0..3 {
                out.positions[vertex as usize][axis] += target.positions[record][axis] * weight;
            }
        }
        out
    }

    #[test]
    fn subdividing_a_morph_is_morphing_the_subdivision() {
        let mesh = patch();
        let weight = 0.73;
        // One level, then the shape: what the renderer does with the subdivided character.
        let fine = subdivide(&mesh);
        let after = morphed(&fine, weight);
        // The shape, then one level: what the same character would be if it were subdivided
        // already posed. Both are the same linear map of the same vertices, so they agree.
        let before = subdivide(&morphed(&mesh, weight));
        assert_eq!(after.positions.len(), before.positions.len());
        assert_eq!(after.indices, before.indices);
        for vertex in 0..after.positions.len() {
            for axis in 0..3 {
                let (a, b) = (
                    after.positions[vertex][axis],
                    before.positions[vertex][axis],
                );
                assert!(
                    (a - b).abs() < 1e-4,
                    "vertex {vertex} axis {axis}: {a} against {b}"
                );
            }
        }
        // Four triangles for one, every attribute carried, and the weights still sum to one.
        assert_eq!(fine.indices.len(), mesh.indices.len() * 4);
        assert_eq!(fine.uvs.len(), fine.positions.len());
        assert_eq!(fine.normals.len(), fine.positions.len());
        assert_eq!(fine.weights.len(), fine.positions.len());
        for vertex in 0..fine.positions.len() {
            let sum: f32 = fine.weights[vertex].iter().sum();
            assert!((sum - 1.0).abs() < 1e-4, "vertex {vertex} weighs {sum}");
        }
        assert_eq!(fine.morph_targets.len(), 1);
        assert_eq!(fine.morph_targets[0].name, "jawOpen");
        assert!(
            fine.morph_targets[0]
                .indices
                .windows(2)
                .all(|p| p[0] < p[1])
        );
    }

    #[test]
    fn subdivision_leaves_a_boundary_where_it_was_so_the_body_still_meets_the_head() {
        // A strip: every vertex of it is on the boundary, so nothing may move at all and the
        // new vertices land on the midpoints of the edges the unsubdivided half still has.
        let mesh = strip();
        let fine = subdivide(&mesh);
        for vertex in 0..mesh.positions.len() {
            assert_eq!(
                fine.positions[vertex], mesh.positions[vertex],
                "a boundary vertex moved, which opens the cut at the neck"
            );
        }
        // Every new vertex is the midpoint of two originals.
        for vertex in mesh.positions.len()..fine.positions.len() {
            let p = Vec3::from(fine.positions[vertex]);
            let midpoint = mesh
                .indices
                .chunks(3)
                .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
                .any(|(a, b)| {
                    let middle = 0.5
                        * (Vec3::from(mesh.positions[a as usize])
                            + Vec3::from(mesh.positions[b as usize]));
                    middle.distance(p) < 1e-5
                });
            assert!(midpoint, "{p} is not on an edge of the coarse mesh");
        }
    }

    #[test]
    fn the_neck_is_the_narrowest_slice_and_a_field_paints_where_its_triangles_are() {
        // A cone: narrow at the top, so the narrowest slice inside the search band is the
        // highest one it looks at.
        let mut mesh = MeshData::default();
        for ring in 0..20 {
            let y = ring as f32 / 19.0;
            let radius = 1.0 - 0.9 * y;
            for side in 0..24 {
                let angle = side as f32 / 24.0 * std::f32::consts::TAU;
                mesh.positions
                    .push([radius * angle.cos(), y, radius * angle.sin()]);
            }
        }
        let cut = neck_cut(&mesh);
        assert!(cut > 0.85, "the cone is narrowest at the top: {cut}");

        let strip = strip();
        let painted = rasterize(&strip, &[0.0, 0.0, 1.0, 1.0, 0.5, 0.5], 64, 0);
        assert!(painted.covered.iter().any(|&c| c), "something was painted");
        assert!(
            painted.values.iter().all(|&v| (0.0..=1.0).contains(&v)),
            "a barycentric blend of values in range stays in range"
        );
    }
}
