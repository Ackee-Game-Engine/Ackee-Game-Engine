//! Soft bodies: jelly, cushions, tyres and fruit, as tetrahedra simulated with XPBD (the same
//! method cloth uses, `ackee_anim::xpbd`), each tetrahedron keeping its volume and each edge
//! its length as far as its compliance lets it.
//!
//! The body is a cage: a grid of cells over the mesh's bounds, each cell inside the mesh cut into
//! six tetrahedra, sharing corners. The mesh is drawn from the cage: each of its vertices
//! follows the tetrahedron it lies in, by its barycentric coordinates there. The world pushes
//! back through [`Collide`], which the engine answers from the physics colliders.
//!
//! Stepping is sequential, constraint by constraint in index order, in `f32`: the same inputs
//! give the same particles to the bit.

use serde::{Deserialize, Serialize};

use crate::fracture::MeshInput;

pub type V = [f32; 3];

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, s: f32) -> V {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: V) -> f32 {
    dot(a, a).sqrt()
}

/// How a soft body is built and how it moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoftSettings {
    /// Cells across the mesh's longest side.
    pub resolution: u32,
    /// Kilograms.
    pub mass: f32,
    /// How much edges give (0 is rigid, as XPBD's compliance: metres per newton). It is
    /// divided by the substep squared, so small numbers go a long way: 1e-4 is firm rubber,
    /// 1e-2 jelly.
    pub edge_compliance: f32,
    /// How much tetrahedra give their volume, on the same terms but far smaller still: keep it
    /// at 0 (incompressible) or under 1e-7, or the body loses its volume under its own weight.
    pub volume_compliance: f32,
    /// Substeps per fixed step.
    pub substeps: u32,
    /// The share of velocity lost each second.
    pub damping: f32,
    /// The share of a contact's sliding taken away.
    pub friction: f32,
}

impl Default for SoftSettings {
    fn default() -> Self {
        Self {
            resolution: 4,
            mass: 4.0,
            edge_compliance: 1e-4,
            volume_compliance: 0.0,
            substeps: 8,
            damping: 0.5,
            friction: 0.5,
        }
    }
}

/// A mesh's cage of tetrahedra, at rest, in the mesh's space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TetMesh {
    pub particles: Vec<V>,
    pub tets: Vec<[u32; 4]>,
    pub edges: Vec<[u32; 2]>,
    /// For each of the mesh's vertices: the tetrahedron it follows and its weights there.
    pub embedding: Vec<(u32, [f32; 4])>,
}

fn tet_volume(a: V, b: V, c: V, d: V) -> f32 {
    dot(cross(sub(b, a), sub(c, a)), sub(d, a)) / 6.0
}

/// Barycentric weights of `p` in the tetrahedron.
fn barycentric(p: V, t: [V; 4]) -> [f32; 4] {
    let total = tet_volume(t[0], t[1], t[2], t[3]);
    if total.abs() < 1e-20 {
        return [0.25; 4];
    }
    let w1 = tet_volume(t[0], p, t[2], t[3]) / total;
    let w2 = tet_volume(t[0], t[1], p, t[3]) / total;
    let w3 = tet_volume(t[0], t[1], t[2], p) / total;
    [1.0 - w1 - w2 - w3, w1, w2, w3]
}

/// Builds the cage for `mesh` at `resolution` cells across its longest side.
pub fn tetrahedralize(mesh: &MeshInput, resolution: u32) -> Result<TetMesh, String> {
    if mesh.positions.is_empty() {
        return Err("the mesh has no vertices".into());
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in &mesh.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let size = sub(hi, lo);
    let longest = size[0].max(size[1]).max(size[2]);
    if longest <= 0.0 {
        return Err("the mesh is a point".into());
    }
    let cell = longest / resolution.max(1) as f32;
    let counts: [u32; 3] = std::array::from_fn(|k| ((size[k] / cell).ceil() as u32).max(1));
    let step: V = std::array::from_fn(|k| size[k] / counts[k] as f32);
    // Cells whose centre is inside the mesh (every cell, for a box).
    let tris = crate::fracture::soup_for_soft(mesh)?;
    let mut keep = Vec::new();
    for z in 0..counts[2] {
        for y in 0..counts[1] {
            for x in 0..counts[0] {
                let centre = [
                    lo[0] + (x as f32 + 0.5) * step[0],
                    lo[1] + (y as f32 + 0.5) * step[1],
                    lo[2] + (z as f32 + 0.5) * step[2],
                ];
                if crate::fracture::inside_soup(&tris, centre) {
                    keep.push([x, y, z]);
                }
            }
        }
    }
    if keep.is_empty() {
        return Err("no cell of the cage is inside the mesh".into());
    }
    let corner_index = |c: [u32; 3]| (c[2] * (counts[1] + 1) + c[1]) * (counts[0] + 1) + c[0];
    let mut particle_of = std::collections::BTreeMap::<u32, u32>::new();
    let mut particles = Vec::new();
    let mut tets = Vec::new();
    // The six tetrahedra of a cube around its 0-7 diagonal (Kuhn), all positively oriented.
    const KUHN: [[usize; 4]; 6] = [
        [0, 1, 3, 7],
        [0, 1, 7, 5],
        [0, 2, 7, 3],
        [0, 2, 6, 7],
        [0, 4, 5, 7],
        [0, 4, 7, 6],
    ];
    for c in &keep {
        let corners: [u32; 8] = std::array::from_fn(|i| {
            let o = [(i & 1) as u32, ((i >> 1) & 1) as u32, ((i >> 2) & 1) as u32];
            let key = corner_index([c[0] + o[0], c[1] + o[1], c[2] + o[2]]);
            *particle_of.entry(key).or_insert_with(|| {
                particles.push([
                    lo[0] + (c[0] + o[0]) as f32 * step[0],
                    lo[1] + (c[1] + o[1]) as f32 * step[1],
                    lo[2] + (c[2] + o[2]) as f32 * step[2],
                ]);
                (particles.len() - 1) as u32
            })
        });
        for t in KUHN {
            let mut tet = [corners[t[0]], corners[t[1]], corners[t[2]], corners[t[3]]];
            let p = |i: u32| particles[i as usize];
            if tet_volume(p(tet[0]), p(tet[1]), p(tet[2]), p(tet[3])) < 0.0 {
                tet.swap(2, 3);
            }
            tets.push(tet);
        }
    }
    let mut edges = std::collections::BTreeSet::new();
    for t in &tets {
        for i in 0..4 {
            for j in i + 1..4 {
                edges.insert([t[i].min(t[j]), t[i].max(t[j])]);
            }
        }
    }
    // Each vertex follows the tetrahedron it is in, or failing that the nearest one.
    let centres: Vec<V> = tets
        .iter()
        .map(|t| {
            let s = t
                .iter()
                .fold([0.0; 3], |a, &i| add(a, particles[i as usize]));
            mul(s, 0.25)
        })
        .collect();
    let embedding = mesh
        .positions
        .iter()
        .map(|&p| {
            let mut best = (0usize, f32::INFINITY, [0.25; 4]);
            for (i, t) in tets.iter().enumerate() {
                let corners = t.map(|k| particles[k as usize]);
                let w = barycentric(p, corners);
                // How far outside: the most negative weight.
                let outside = -w.iter().copied().fold(f32::INFINITY, f32::min);
                let score = if outside <= 1e-5 {
                    // Inside: prefer it outright.
                    -1.0
                } else {
                    outside + len(sub(p, centres[i])) * 1e-3
                };
                if score < best.1 {
                    best = (i, score, w);
                    if score < 0.0 {
                        break;
                    }
                }
            }
            (best.0 as u32, best.2)
        })
        .collect();
    Ok(TetMesh {
        particles,
        tets,
        edges: edges.into_iter().collect(),
        embedding,
    })
}

/// Where the world pushes back: a particle inside something is moved to its surface.
pub trait Collide {
    /// `None` if `p` is free; otherwise the nearest free point and the surface's normal there.
    fn push_out(&self, p: V) -> Option<(V, V)>;
}

/// The ground at `y = height`, and nothing else.
#[derive(Debug, Clone, Copy)]
pub struct Ground(pub f32);

impl Collide for Ground {
    fn push_out(&self, p: V) -> Option<(V, V)> {
        (p[1] < self.0).then(|| ([p[0], self.0, p[2]], [0.0, 1.0, 0.0]))
    }
}

/// A soft body in motion, in world space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoftBody {
    pub x: Vec<V>,
    pub v: Vec<V>,
    pub inv_mass: Vec<f32>,
    pub tets: Vec<[u32; 4]>,
    pub rest_volumes: Vec<f32>,
    pub edges: Vec<[u32; 2]>,
    pub rest_lengths: Vec<f32>,
    pub settings: SoftSettings,
    /// Forces for the next step only, per particle.
    #[serde(skip)]
    pending: Vec<V>,
}

impl SoftBody {
    /// The cage placed in the world by `place` (the entity's transform).
    pub fn new(cage: &TetMesh, settings: SoftSettings, place: impl Fn(V) -> V) -> Self {
        let x: Vec<V> = cage.particles.iter().map(|p| place(*p)).collect();
        let rest_volumes: Vec<f32> = cage
            .tets
            .iter()
            .map(|t| {
                tet_volume(
                    x[t[0] as usize],
                    x[t[1] as usize],
                    x[t[2] as usize],
                    x[t[3] as usize],
                )
            })
            .collect();
        // Each tetrahedron's share of the mass goes to its corners.
        let total: f32 = rest_volumes.iter().sum::<f32>().max(1e-12);
        let density = settings.mass.max(1e-6) / total;
        let mut mass = vec![0.0f32; x.len()];
        for (t, v) in cage.tets.iter().zip(&rest_volumes) {
            for &i in t {
                mass[i as usize] += density * v / 4.0;
            }
        }
        let rest_lengths = cage
            .edges
            .iter()
            .map(|e| len(sub(x[e[0] as usize], x[e[1] as usize])))
            .collect();
        Self {
            v: vec![[0.0; 3]; x.len()],
            pending: vec![[0.0; 3]; x.len()],
            inv_mass: mass
                .iter()
                .map(|m| if *m > 0.0 { 1.0 / m } else { 0.0 })
                .collect(),
            x,
            tets: cage.tets.clone(),
            rest_volumes,
            edges: cage.edges.clone(),
            rest_lengths,
            settings,
        }
    }

    /// The volume now.
    pub fn volume(&self) -> f32 {
        self.tets
            .iter()
            .map(|t| {
                tet_volume(
                    self.x[t[0] as usize],
                    self.x[t[1] as usize],
                    self.x[t[2] as usize],
                    self.x[t[3] as usize],
                )
            })
            .sum()
    }

    pub fn rest_volume(&self) -> f32 {
        self.rest_volumes.iter().sum()
    }

    /// The centre of the particles.
    pub fn centre(&self) -> V {
        let s = self.x.iter().fold([0.0; 3], |a, p| add(a, *p));
        mul(s, 1.0 / self.x.len().max(1) as f32)
    }

    /// Pushes the particles within `radius` of `point` by `impulse` (newton-seconds), shared
    /// among them.
    pub fn apply_impulse(&mut self, point: V, radius: f32, impulse: V) {
        let near: Vec<usize> = (0..self.x.len())
            .filter(|&i| len(sub(self.x[i], point)) <= radius)
            .collect();
        let chosen = if near.is_empty() {
            // The nearest particle takes it all.
            (0..self.x.len())
                .min_by(|&a, &b| len(sub(self.x[a], point)).total_cmp(&len(sub(self.x[b], point))))
                .into_iter()
                .collect()
        } else {
            near
        };
        let share = mul(impulse, 1.0 / chosen.len().max(1) as f32);
        for i in chosen {
            self.v[i] = add(self.v[i], mul(share, self.inv_mass[i]));
        }
    }

    /// Adds a force to every particle for the next step only (newtons each).
    pub fn add_force(&mut self, particle: usize, force: V) {
        if self.pending.len() != self.x.len() {
            self.pending = vec![[0.0; 3]; self.x.len()];
        }
        if let Some(f) = self.pending.get_mut(particle) {
            *f = add(*f, force);
        }
    }

    /// One fixed step of `dt` seconds under `gravity`, colliding with `world`.
    pub fn step(&mut self, dt: f32, gravity: V, world: &dyn Collide) {
        if dt.is_nan() || dt <= 0.0 {
            return;
        }
        if self.pending.len() != self.x.len() {
            self.pending = vec![[0.0; 3]; self.x.len()];
        }
        let substeps = self.settings.substeps.max(1);
        let h = dt / substeps as f32;
        let damping = (1.0 - self.settings.damping.clamp(0.0, 1.0) * h).max(0.0);
        let mut prev = self.x.clone();
        for _ in 0..substeps {
            for i in 0..self.x.len() {
                if self.inv_mass[i] == 0.0 {
                    continue;
                }
                let accel = add(gravity, mul(self.pending[i], self.inv_mass[i]));
                self.v[i] = mul(add(self.v[i], mul(accel, h)), damping);
                prev[i] = self.x[i];
                self.x[i] = add(self.x[i], mul(self.v[i], h));
            }
            self.solve_edges(h);
            self.solve_volumes(h);
            self.collide(&prev, world);
            for i in 0..self.x.len() {
                self.v[i] = mul(sub(self.x[i], prev[i]), 1.0 / h);
            }
        }
        self.pending.iter_mut().for_each(|f| *f = [0.0; 3]);
    }

    fn solve_edges(&mut self, h: f32) {
        let alpha = self.settings.edge_compliance.max(0.0) / (h * h);
        for (e, rest) in self.edges.iter().zip(&self.rest_lengths) {
            let (a, b) = (e[0] as usize, e[1] as usize);
            let w = self.inv_mass[a] + self.inv_mass[b];
            if w == 0.0 {
                continue;
            }
            let d = sub(self.x[a], self.x[b]);
            let l = len(d);
            if l == 0.0 {
                continue;
            }
            let c = l - rest;
            let s = -c / (w + alpha);
            let n = mul(d, 1.0 / l);
            self.x[a] = add(self.x[a], mul(n, s * self.inv_mass[a]));
            self.x[b] = sub(self.x[b], mul(n, s * self.inv_mass[b]));
        }
    }

    fn solve_volumes(&mut self, h: f32) {
        let alpha = self.settings.volume_compliance.max(0.0) / (h * h);
        // The faces opposite each corner, ordered so their cross product points out.
        const OPPOSITE: [[usize; 3]; 4] = [[1, 3, 2], [0, 2, 3], [0, 3, 1], [0, 1, 2]];
        for (t, rest) in self.tets.iter().zip(&self.rest_volumes) {
            let idx = t.map(|i| i as usize);
            let mut grads = [[0.0f32; 3]; 4];
            let mut w = 0.0;
            for (j, face) in OPPOSITE.iter().enumerate() {
                let (p0, p1, p2) = (
                    self.x[idx[face[0]]],
                    self.x[idx[face[1]]],
                    self.x[idx[face[2]]],
                );
                grads[j] = mul(cross(sub(p1, p0), sub(p2, p0)), 1.0 / 6.0);
                w += self.inv_mass[idx[j]] * dot(grads[j], grads[j]);
            }
            if w == 0.0 {
                continue;
            }
            let volume = tet_volume(
                self.x[idx[0]],
                self.x[idx[1]],
                self.x[idx[2]],
                self.x[idx[3]],
            );
            let c = volume - rest;
            let s = -c / (w + alpha);
            for j in 0..4 {
                self.x[idx[j]] = add(self.x[idx[j]], mul(grads[j], s * self.inv_mass[idx[j]]));
            }
        }
    }

    fn collide(&mut self, prev: &[V], world: &dyn Collide) {
        let friction = self.settings.friction.clamp(0.0, 1.0);
        for i in 0..self.x.len() {
            if self.inv_mass[i] == 0.0 {
                continue;
            }
            if let Some((free, n)) = world.push_out(self.x[i]) {
                self.x[i] = free;
                // Take away a share of the sliding along the surface this substep.
                let moved = sub(self.x[i], prev[i]);
                let tangent = sub(moved, mul(n, dot(moved, n)));
                self.x[i] = sub(self.x[i], mul(tangent, friction));
            }
        }
    }

    /// The mesh's vertices where the cage has carried them.
    pub fn deform(&self, embedding: &[(u32, [f32; 4])]) -> Vec<V> {
        embedding
            .iter()
            .map(|(t, w)| {
                let tet = self.tets[*t as usize];
                let mut p = [0.0; 3];
                for k in 0..4 {
                    p = add(p, mul(self.x[tet[k] as usize], w[k]));
                }
                p
            })
            .collect()
    }

    /// A hash of the particles, to the bit.
    pub fn hash(&self) -> u64 {
        let mut h = crate::math::Fnv::default();
        for p in self.x.iter().chain(&self.v) {
            p.iter().for_each(|c| h.f32(*c));
        }
        h.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fracture::cuboid;

    fn cube(settings: SoftSettings) -> (TetMesh, SoftBody) {
        let cage = tetrahedralize(&cuboid([0.5, 0.5, 0.5]), settings.resolution).unwrap();
        let body = SoftBody::new(&cage, settings, |p| [p[0], p[1] + 1.0, p[2]]);
        (cage, body)
    }

    #[test]
    fn a_cube_cage_is_the_cube() {
        let (cage, body) = cube(SoftSettings {
            resolution: 3,
            ..Default::default()
        });
        assert_eq!(cage.particles.len(), 64);
        assert_eq!(cage.tets.len(), 27 * 6);
        assert!((body.rest_volume() - 1.0).abs() < 1e-4);
        assert!(body.rest_volumes.iter().all(|v| *v > 0.0));
        // The mesh's corners follow the cage exactly at rest.
        let deformed = body.deform(&cage.embedding);
        assert!((deformed[2][1] - 1.5).abs() < 1e-5, "{:?}", deformed[2]);
    }

    #[test]
    fn a_loaded_cube_keeps_its_volume_and_a_replay_is_identical() {
        let settings = SoftSettings {
            edge_compliance: 1e-3,
            ..Default::default()
        };
        let run = || {
            let (_, mut body) = cube(settings.clone());
            let top: Vec<usize> = (0..body.x.len()).filter(|&i| body.x[i][1] > 1.49).collect();
            for _ in 0..180 {
                // A load on the top face: four times the cube's weight.
                let each = 4.0 * 9.81 * body.settings.mass / top.len() as f32;
                for &i in &top {
                    body.add_force(i, [0.0, -each, 0.0]);
                }
                body.step(1.0 / 60.0, [0.0, -9.81, 0.0], &Ground(0.0));
            }
            body
        };
        let a = run();
        let b = run();
        assert_eq!(a.hash(), b.hash(), "a replay is identical");
        let ratio = a.volume() / a.rest_volume();
        assert!((0.95..=1.05).contains(&ratio), "volume kept: {ratio}");
        // It came to rest on the ground, squashed somewhat by the load.
        assert!(a.x.iter().all(|p| p[1] >= -1e-4));
        let top = a.x.iter().map(|p| p[1]).fold(f32::MIN, f32::max);
        assert!(top < 1.0 && top > 0.5, "{top}");
    }

    #[test]
    fn a_soft_cube_squashes_more_than_a_stiff_one() {
        let squash = |compliance: f32| {
            let (_, mut body) = cube(SoftSettings {
                edge_compliance: compliance,
                volume_compliance: compliance,
                ..Default::default()
            });
            let top: Vec<usize> = (0..body.x.len()).filter(|&i| body.x[i][1] > 1.49).collect();
            for _ in 0..120 {
                for &i in &top {
                    body.add_force(i, [0.0, -40.0, 0.0]);
                }
                body.step(1.0 / 60.0, [0.0, -9.81, 0.0], &Ground(0.0));
            }
            body.x.iter().map(|p| p[1]).fold(f32::MIN, f32::max)
        };
        assert!(squash(1e-2) < squash(1e-5));
    }
}
