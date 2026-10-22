//! Fracture: a closed mesh broken into pieces by a seeded pattern, with the faces the breaks
//! make, the connections between pieces that touch, and the strain each holds.
//!
//! Three patterns:
//! - [`Pattern::Voronoi`] scatters sites inside the mesh, and each piece is the part of the mesh
//!   nearer its site than any other;
//! - [`Pattern::Clustered`] does that twice, so that pieces come in clusters that break apart
//!   from each other before they break up themselves;
//! - [`Pattern::Slices`] cuts the mesh with planes at random angles: planks and shards.
//!
//! Everything is computed in `f64` from a [`crate::math::Rng`] seeded by the settings, so a seed
//! gives the same pieces, to the bit, on every run and machine. The pieces' volumes sum to the
//! mesh's: every cut caps both sides.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::clip::{self, Plane, Tri, Vert};
use crate::math::{self, Fnv, Rng, V3, add, cross, dot, length, normalize, scale, sub};

/// How a mesh breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Pattern {
    /// About this many pieces, each the part of the mesh nearest a scattered site.
    Voronoi { pieces: u32 },
    /// Clusters of pieces: `clusters` Voronoi cells, each broken into `pieces` more.
    Clustered { clusters: u32, pieces: u32 },
    /// The mesh cut by this many planes at random angles.
    Slices { cuts: u32 },
}

impl Default for Pattern {
    fn default() -> Self {
        Pattern::Voronoi { pieces: 16 }
    }
}

/// A fracture's settings, as a `*.fracture.ron` asset gives them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FractureSettings {
    pub pattern: Pattern,
    pub seed: u64,
    /// Damage a square metre of a break withstands.
    pub strength: f32,
    /// How many times stronger a break inside a cluster is than one between clusters.
    pub cluster_strength: f32,
    /// Texture repeats per metre on the faces the breaks make.
    pub interior_uv_scale: f32,
}

impl Default for FractureSettings {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            seed: 1,
            strength: 100.0,
            cluster_strength: 3.0,
            interior_uv_scale: 1.0,
        }
    }
}

/// The mesh to break: closed, its triangles counter-clockwise from outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MeshInput {
    pub positions: Vec<[f32; 3]>,
    /// Per vertex; face normals when empty.
    pub normals: Vec<[f32; 3]>,
    /// Per vertex; zero when empty.
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

impl MeshInput {
    /// The mesh with vertices that lie within a micrometre of each other moved onto the first
    /// of them, so that a model whose seams were split for its texture or computed twice
    /// around a sphere reads as closed.
    pub fn welded(mut self) -> Self {
        let mut first: std::collections::HashMap<[i64; 3], [f32; 3]> =
            std::collections::HashMap::new();
        for p in &mut self.positions {
            let key = p.map(|x| (f64::from(x) * 1e6).round() as i64);
            let snapped = *first.entry(key).or_insert(*p);
            *p = snapped;
        }
        self
    }
}

/// One piece of a broken mesh, in the mesh's own space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// The mesh's own surface first, then from `interior_start` the faces breaks made.
    pub indices: Vec<u32>,
    pub interior_start: u32,
    /// Cubic metres.
    pub volume: f32,
    /// The centre of its volume.
    pub centre: [f32; 3],
    /// The cluster it belongs to (0 without clusters).
    pub cluster: u32,
}

/// Two pieces that touch, and what it takes to part them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub a: u32,
    pub b: u32,
    /// Square metres of the face they share.
    pub area: f32,
    /// Where that face is.
    pub point: [f32; 3],
    /// The damage that breaks it.
    pub strain_limit: f32,
    /// Both pieces are in one cluster.
    pub within_cluster: bool,
}

/// A mesh broken into pieces: what the cook writes and the run time breaks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeometryCollection {
    pub settings: FractureSettings,
    pub pieces: Vec<Piece>,
    pub connections: Vec<Connection>,
    pub clusters: u32,
    /// The unbroken mesh's volume.
    pub source_volume: f32,
    /// A hash of every piece and connection, to the bit.
    pub hash: u64,
}

impl GeometryCollection {
    pub fn to_ron(&self) -> String {
        ron::ser::to_string(self).expect("a collection is plain data")
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("not a geometry collection: {e}"))
    }

    /// The pieces' volumes added up.
    pub fn pieces_volume(&self) -> f32 {
        self.pieces.iter().map(|p| p.volume).sum()
    }

    fn compute_hash(&self) -> u64 {
        let mut h = Fnv::default();
        h.word(self.pieces.len() as u64);
        for piece in &self.pieces {
            for p in &piece.positions {
                p.iter().for_each(|x| h.f32(*x));
            }
            for n in &piece.normals {
                n.iter().for_each(|x| h.f32(*x));
            }
            for uv in &piece.uvs {
                uv.iter().for_each(|x| h.f32(*x));
            }
            for i in &piece.indices {
                h.word(u64::from(*i));
            }
            h.word(u64::from(piece.interior_start));
            h.f32(piece.volume);
            h.word(u64::from(piece.cluster));
        }
        for c in &self.connections {
            h.word(u64::from(c.a));
            h.word(u64::from(c.b));
            h.f32(c.area);
            h.f32(c.strain_limit);
        }
        h.0
    }
}

fn soup(mesh: &MeshInput) -> Result<Vec<Tri>, String> {
    if !mesh.indices.len().is_multiple_of(3) || mesh.indices.is_empty() {
        return Err("the mesh has no triangles".into());
    }
    let count = mesh.positions.len();
    if mesh.indices.iter().any(|&i| i as usize >= count) {
        return Err("an index is past the mesh's vertices".into());
    }
    let mut tris = Vec::with_capacity(mesh.indices.len() / 3);
    for t in mesh.indices.as_chunks::<3>().0 {
        let p = |i: u32| math::to_f64(mesh.positions[i as usize]);
        let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
        let face = normalize(cross(sub(b, a), sub(c, a)));
        let vert = |i: u32, pos: V3| Vert {
            p: pos,
            n: mesh
                .normals
                .get(i as usize)
                .map_or(face, |n| math::to_f64(*n)),
            uv: mesh
                .uvs
                .get(i as usize)
                .map_or([0.0, 0.0], |uv| [f64::from(uv[0]), f64::from(uv[1])]),
        };
        tris.push(Tri {
            v: [vert(t[0], a), vert(t[1], b), vert(t[2], c)],
            interior: false,
        });
    }
    Ok(tris)
}

fn bounds(tris: &[Tri]) -> (V3, V3) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for v in tris.iter().flat_map(|t| t.v.iter()) {
        for k in 0..3 {
            lo[k] = lo[k].min(v.p[k]);
            hi[k] = hi[k].max(v.p[k]);
        }
    }
    (lo, hi)
}

/// Whether `p` is inside the closed soup: its generalized winding number is more than a half.
fn inside(tris: &[Tri], p: V3) -> bool {
    let mut w = 0.0;
    for t in tris {
        let (a, b, c) = (sub(t.v[0].p, p), sub(t.v[1].p, p), sub(t.v[2].p, p));
        let (la, lb, lc) = (length(a), length(b), length(c));
        let numerator = dot(a, cross(b, c));
        let denominator = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
        w += 2.0 * numerator.atan2(denominator);
    }
    w / (4.0 * std::f64::consts::PI) > 0.5
}

/// How many edges have no matching edge running the other way, if any: a closed mesh has
/// none.
fn open_edges(tris: &[Tri]) -> Option<usize> {
    let key = |p: V3| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
    let mut count: BTreeMap<([u64; 3], [u64; 3]), i64> = BTreeMap::new();
    for t in tris {
        for i in 0..3 {
            let (a, b) = (key(t.v[i].p), key(t.v[(i + 1) % 3].p));
            // Directed edges cancel their reverse.
            if a < b {
                *count.entry((a, b)).or_default() += 1;
            } else {
                *count.entry((b, a)).or_default() -= 1;
            }
        }
    }
    let open = count.values().filter(|c| **c != 0).count();
    (open > 0).then_some(open)
}

/// The mesh as triangles, for the soft body's cage.
pub(crate) fn soup_for_soft(mesh: &MeshInput) -> Result<Vec<Tri>, String> {
    soup(mesh)
}

/// Whether a point (in `f32`) is inside the soup.
pub(crate) fn inside_soup(tris: &[Tri], p: [f32; 3]) -> bool {
    inside(tris, math::to_f64(p))
}

/// `count` sites inside the soup, scattered by `rng`.
fn sites_inside(tris: &[Tri], count: u32, rng: &mut Rng) -> Vec<V3> {
    let (lo, hi) = bounds(tris);
    let mut sites = Vec::with_capacity(count as usize);
    let mut attempts = 0;
    while sites.len() < count as usize && attempts < count as usize * 64 + 64 {
        attempts += 1;
        let p = [
            rng.range(lo[0], hi[0]),
            rng.range(lo[1], hi[1]),
            rng.range(lo[2], hi[2]),
        ];
        if inside(tris, p) {
            sites.push(p);
        }
    }
    sites
}

/// The part of `tris` nearer `sites[i]` than any other site.
fn voronoi_cell(tris: &[Tri], sites: &[V3], i: usize, uv_scale: f64) -> Vec<Tri> {
    let si = sites[i];
    let mut order: Vec<usize> = (0..sites.len()).filter(|&j| j != i).collect();
    order.sort_by(|&a, &b| {
        let da = dot(sub(sites[a], si), sub(sites[a], si));
        let db = dot(sub(sites[b], si), sub(sites[b], si));
        da.total_cmp(&db).then(a.cmp(&b))
    });
    let mut cell = tris.to_vec();
    for j in order {
        if cell.is_empty() {
            break;
        }
        let sj = sites[j];
        let gap = length(sub(sj, si)) / 2.0;
        // A cell no wider than half the distance to `sj` cannot reach the bisector.
        let reach = cell
            .iter()
            .flat_map(|t| t.v.iter())
            .map(|v| length(sub(v.p, si)))
            .fold(0.0, f64::max);
        if reach < gap {
            continue;
        }
        let n = normalize(sub(sj, si));
        let plane = Plane {
            n,
            d: dot(n, scale(add(si, sj), 0.5)),
        };
        let plane = clip::settle(&cell, plane);
        cell = clip::cut(&cell, plane, uv_scale).tris;
    }
    cell
}

fn nearest(sites: &[V3], p: V3) -> usize {
    let mut best = 0;
    let mut best_d = f64::INFINITY;
    for (i, s) in sites.iter().enumerate() {
        let d = dot(sub(*s, p), sub(*s, p));
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    best
}

/// How a fracture says which piece a point inside the mesh belongs to.
enum Owners {
    Voronoi(Vec<V3>),
    /// Cluster sites, then each cluster's piece sites with the index of its first piece.
    Clustered(Vec<V3>, Vec<(Vec<V3>, usize)>),
    /// The planes, and each piece's side of every plane.
    Slices(Vec<Plane>, Vec<u64>),
}

impl Owners {
    fn owner(&self, p: V3) -> Option<usize> {
        match self {
            Owners::Voronoi(sites) => Some(nearest(sites, p)),
            Owners::Clustered(clusters, pieces) => {
                let (sites, first) = &pieces[nearest(clusters, p)];
                (!sites.is_empty()).then(|| first + nearest(sites, p))
            }
            Owners::Slices(planes, sides) => {
                let mut bits = 0u64;
                for (k, plane) in planes.iter().enumerate() {
                    if plane.distance(p) > 0.0 {
                        bits |= 1 << k;
                    }
                }
                sides.iter().position(|&s| s == bits)
            }
        }
    }
}

/// Breaks `mesh` as `settings` say.
pub fn fracture(
    mesh: &MeshInput,
    settings: &FractureSettings,
) -> Result<GeometryCollection, String> {
    let tris = soup(mesh)?;
    if let Some(open) = open_edges(&tris) {
        return Err(format!(
            "the mesh is not closed: {open} edges have no triangle on their other side"
        ));
    }
    let source_volume = clip::volume(&tris);
    if source_volume <= 0.0 {
        return Err("the mesh encloses no volume: it is open, or its triangles face in".into());
    }
    let uv_scale = f64::from(settings.interior_uv_scale);
    let mut rng = Rng::new(settings.seed);
    // Each piece's triangles and cluster.
    let mut cells: Vec<(Vec<Tri>, u32)> = Vec::new();
    let (owners, clusters) = match settings.pattern {
        Pattern::Voronoi { pieces } => {
            let sites = sites_inside(&tris, pieces.max(1), &mut rng);
            for i in 0..sites.len() {
                cells.push((voronoi_cell(&tris, &sites, i, uv_scale), 0));
            }
            (Owners::Voronoi(sites), 1)
        }
        Pattern::Clustered { clusters, pieces } => {
            let cluster_sites = sites_inside(&tris, clusters.max(1), &mut rng);
            let mut groups = Vec::new();
            for (c, _) in cluster_sites.iter().enumerate() {
                let region = voronoi_cell(&tris, &cluster_sites, c, uv_scale);
                let sites = if region.is_empty() {
                    Vec::new()
                } else {
                    sites_inside(&region, pieces.max(1), &mut rng)
                };
                let first = cells.len();
                for i in 0..sites.len() {
                    cells.push((voronoi_cell(&region, &sites, i, uv_scale), c as u32));
                }
                groups.push((sites, first));
            }
            let count = cluster_sites.len() as u32;
            (Owners::Clustered(cluster_sites, groups), count)
        }
        Pattern::Slices { cuts } => {
            let cuts = cuts.min(32);
            let (lo, hi) = bounds(&tris);
            let mut pieces: Vec<(Vec<Tri>, u64)> = vec![(tris.clone(), 0)];
            let mut planes = Vec::new();
            for k in 0..cuts {
                let n = rng.direction();
                let through = [
                    rng.range(lo[0] * 0.8 + hi[0] * 0.2, lo[0] * 0.2 + hi[0] * 0.8),
                    rng.range(lo[1] * 0.8 + hi[1] * 0.2, lo[1] * 0.2 + hi[1] * 0.8),
                    rng.range(lo[2] * 0.8 + hi[2] * 0.2, lo[2] * 0.2 + hi[2] * 0.8),
                ];
                let plane = Plane {
                    n,
                    d: dot(n, through),
                };
                let mut next = Vec::new();
                for (piece, side) in pieces {
                    let settled = clip::settle(&piece, plane);
                    let below = clip::cut(&piece, settled, uv_scale).tris;
                    let above = clip::cut(&piece, settled.flipped(), uv_scale).tris;
                    if !below.is_empty() {
                        next.push((below, side));
                    }
                    if !above.is_empty() {
                        next.push((above, side | (1 << k)));
                    }
                }
                pieces = next;
                planes.push(plane);
            }
            let sides = pieces.iter().map(|(_, s)| *s).collect();
            cells = pieces.into_iter().map(|(t, _)| (t, 0)).collect();
            (Owners::Slices(planes, sides), 1)
        }
    };

    // The connections: whoever is just beyond each face a break made.
    let (lo, hi) = bounds(&tris);
    let probe = length(sub(hi, lo)) * 1e-5;
    let mut shared: BTreeMap<(usize, usize), (f64, V3)> = BTreeMap::new();
    for (i, (cell, _)) in cells.iter().enumerate() {
        for tri in cell.iter().filter(|t| t.interior) {
            let n = tri.face_normal();
            let c = tri.centroid();
            let quarter = tri.area() / 4.0;
            let samples = [
                c,
                scale(add(c, tri.v[0].p), 0.5),
                scale(add(c, tri.v[1].p), 0.5),
                scale(add(c, tri.v[2].p), 0.5),
            ];
            for s in samples {
                let Some(j) = owners.owner(add(s, scale(n, probe))) else {
                    continue;
                };
                if j == i || j >= cells.len() {
                    continue;
                }
                let key = (i.min(j), i.max(j));
                let entry = shared.entry(key).or_insert((0.0, [0.0; 3]));
                entry.0 += quarter;
                entry.1 = add(entry.1, scale(s, quarter));
            }
        }
    }

    let mut pieces: Vec<Piece> = cells
        .iter()
        .map(|(cell, cluster)| weld(cell, *cluster))
        .collect();
    // Pieces a cut left empty are dropped, and the connections follow the renumbering.
    let mut renumber = vec![u32::MAX; pieces.len()];
    let mut kept = Vec::new();
    for (i, piece) in pieces.drain(..).enumerate() {
        if !piece.indices.is_empty() {
            renumber[i] = kept.len() as u32;
            kept.push(piece);
        }
    }
    let clustered = matches!(settings.pattern, Pattern::Clustered { .. });
    let connections = shared
        .into_iter()
        .filter_map(|((a, b), (area, weighted))| {
            let (ra, rb) = (renumber[a], renumber[b]);
            if ra == u32::MAX || rb == u32::MAX || area <= 0.0 {
                return None;
            }
            // Each side counted the face once.
            let area = area / 2.0;
            let within = kept[ra as usize].cluster == kept[rb as usize].cluster;
            let factor = if clustered && within {
                settings.cluster_strength.max(0.0)
            } else {
                1.0
            };
            Some(Connection {
                a: ra,
                b: rb,
                area: area as f32,
                point: math::to_f32(scale(weighted, 0.5 / area)),
                strain_limit: settings.strength.max(0.0) * area as f32 * factor,
                within_cluster: within,
            })
        })
        .collect();
    let mut collection = GeometryCollection {
        settings: settings.clone(),
        pieces: kept,
        connections,
        clusters,
        source_volume: source_volume as f32,
        hash: 0,
    };
    collection.hash = collection.compute_hash();
    Ok(collection)
}

/// A piece's triangles welded into an indexed mesh, the surface's first.
fn weld(cell: &[Tri], cluster: u32) -> Piece {
    let mut piece = Piece {
        positions: Vec::new(),
        normals: Vec::new(),
        uvs: Vec::new(),
        indices: Vec::new(),
        interior_start: 0,
        volume: clip::volume(cell) as f32,
        centre: math::to_f32(clip::centroid(cell)),
        cluster,
    };
    let mut seen: BTreeMap<[u32; 8], u32> = BTreeMap::new();
    for interior in [false, true] {
        if interior {
            piece.interior_start = piece.indices.len() as u32;
        }
        for tri in cell.iter().filter(|t| t.interior == interior) {
            if tri.area() <= 1e-14 {
                continue;
            }
            for v in &tri.v {
                let (p, n) = (math::to_f32(v.p), math::to_f32(v.n));
                let uv = [v.uv[0] as f32, v.uv[1] as f32];
                let key = [
                    p[0].to_bits(),
                    p[1].to_bits(),
                    p[2].to_bits(),
                    n[0].to_bits(),
                    n[1].to_bits(),
                    n[2].to_bits(),
                    uv[0].to_bits(),
                    uv[1].to_bits(),
                ];
                let index = *seen.entry(key).or_insert_with(|| {
                    piece.positions.push(p);
                    piece.normals.push(n);
                    piece.uvs.push(uv);
                    (piece.positions.len() - 1) as u32
                });
                piece.indices.push(index);
            }
        }
    }
    piece
}

/// A closed box of half-extents `half` around the origin: for tests and for a crate or a wall
/// that has no mesh of its own.
pub fn cuboid(half: [f32; 3]) -> MeshInput {
    let [x, y, z] = half;
    let mut mesh = MeshInput::default();
    let faces: [([[f32; 3]; 4], [f32; 3]); 6] = [
        (
            [[x, -y, -z], [x, y, -z], [x, y, z], [x, -y, z]],
            [1., 0., 0.],
        ),
        (
            [[-x, -y, z], [-x, y, z], [-x, y, -z], [-x, -y, -z]],
            [-1., 0., 0.],
        ),
        (
            [[-x, y, -z], [-x, y, z], [x, y, z], [x, y, -z]],
            [0., 1., 0.],
        ),
        (
            [[-x, -y, z], [-x, -y, -z], [x, -y, -z], [x, -y, z]],
            [0., -1., 0.],
        ),
        (
            [[-x, -y, z], [x, -y, z], [x, y, z], [-x, y, z]],
            [0., 0., 1.],
        ),
        (
            [[x, -y, -z], [-x, -y, -z], [-x, y, -z], [x, y, -z]],
            [0., 0., -1.],
        ),
    ];
    for (quad, n) in faces {
        let base = mesh.positions.len() as u32;
        for (k, p) in quad.iter().enumerate() {
            mesh.positions.push(*p);
            mesh.normals.push(n);
            mesh.uvs
                .push([(k == 1 || k == 2) as u8 as f32, (k >= 2) as u8 as f32]);
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall() -> MeshInput {
        cuboid([2.0, 1.5, 0.15])
    }

    fn check(collection: &GeometryCollection) {
        let total = collection.pieces_volume();
        assert!(
            (total - collection.source_volume).abs() < collection.source_volume * 1e-4,
            "{total} against {}",
            collection.source_volume
        );
        assert!(collection.pieces.iter().all(|p| p.volume > 0.0));
        assert!(
            collection
                .pieces
                .iter()
                .all(|p| (p.interior_start as usize) < p.indices.len()),
            "every piece has faces a break made"
        );
        // Every piece is connected to another.
        for i in 0..collection.pieces.len() as u32 {
            assert!(
                collection.connections.iter().any(|c| c.a == i || c.b == i),
                "piece {i} touches nothing"
            );
        }
    }

    #[test]
    fn a_seed_gives_the_same_pieces_and_their_volumes_sum_to_the_mesh() {
        let settings = FractureSettings {
            pattern: Pattern::Voronoi { pieces: 12 },
            seed: 7,
            ..Default::default()
        };
        let a = fracture(&wall(), &settings).unwrap();
        let b = fracture(&wall(), &settings).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.hash, b.hash);
        assert_eq!(a.pieces.len(), 12);
        check(&a);
        let other = fracture(
            &wall(),
            &FractureSettings {
                seed: 8,
                ..settings.clone()
            },
        )
        .unwrap();
        assert_ne!(other.hash, a.hash, "another seed, other pieces");
        // And it survives the file.
        let back = GeometryCollection::from_ron(&a.to_ron()).unwrap();
        assert_eq!(back, a);
    }

    #[test]
    fn clusters_hold_together_harder_inside() {
        let settings = FractureSettings {
            pattern: Pattern::Clustered {
                clusters: 3,
                pieces: 4,
            },
            seed: 3,
            ..Default::default()
        };
        let c = fracture(&wall(), &settings).unwrap();
        check(&c);
        assert_eq!(c.clusters, 3);
        assert_eq!(c.pieces.len(), 12);
        let inside = c.connections.iter().find(|k| k.within_cluster).unwrap();
        let between = c.connections.iter().find(|k| !k.within_cluster).unwrap();
        assert!(
            (inside.strain_limit / inside.area - 300.0).abs() < 1e-2
                && (between.strain_limit / between.area - 100.0).abs() < 1e-2
        );
    }

    #[test]
    fn slices_cut_planks() {
        let settings = FractureSettings {
            pattern: Pattern::Slices { cuts: 4 },
            seed: 11,
            ..Default::default()
        };
        let c = fracture(&cuboid([1.0, 1.0, 1.0]), &settings).unwrap();
        check(&c);
        assert!(c.pieces.len() >= 5, "{}", c.pieces.len());
    }

    #[test]
    fn an_open_mesh_is_refused() {
        let mut open = cuboid([1.0, 1.0, 1.0]);
        open.indices.truncate(30);
        assert!(fracture(&open, &FractureSettings::default()).is_err());
    }
}
