//! Extended position-based dynamics for the things a character wears: cloth and strands of
//! hair.
//!
//! Both are particles held together by distance constraints, solved the XPBD way (Macklin,
//! Mueller and Chentanez, 2016): compliance instead of stiffness, so the material behaves
//! the same whatever the step and the iteration count. They collide with capsules -- the
//! ragdoll's, which is what a body is to a cape -- and feel gravity, drag and wind.
//!
//! This is the CPU path: what the Downlevel tier runs, and what the compute shaders of the
//! Full tier are checked against. Every loop runs in index order with fixed substeps and
//! iteration counts, and nothing reads a clock or a thread count, so a run repeats bit for
//! bit; the simulation report hashes the particles to prove it.

use glam::Vec3;

/// A capsule in world space: what cloth and hair collide with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

impl Capsule {
    /// Moves `point` out to the surface (plus `margin`) if it is inside, and returns the
    /// surface normal there if it was.
    fn push_out(&self, point: &mut Vec3, margin: f32) -> Option<Vec3> {
        let axis = self.b - self.a;
        let length_squared = axis.length_squared();
        let t = if length_squared > 0.0 {
            ((*point - self.a).dot(axis) / length_squared).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let closest = self.a + axis * t;
        let offset = *point - closest;
        let distance = offset.length();
        let radius = self.radius + margin;
        if distance >= radius {
            return None;
        }
        let normal = if distance > 1e-6 {
            offset / distance
        } else {
            Vec3::Y
        };
        *point = closest + normal * radius;
        Some(normal)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Distance {
    a: u32,
    b: u32,
    rest: f32,
    compliance: f32,
}

/// What the two simulations share: particles, distance constraints, the step.
#[derive(Debug, Clone, PartialEq)]
struct Particles {
    positions: Vec<Vec3>,
    previous: Vec<Vec3>,
    /// Zero for a particle that does not move on its own (a root, a pinned vertex).
    inverse_mass: Vec<f32>,
    constraints: Vec<Distance>,
}

/// How a simulation steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepSettings {
    pub gravity: Vec3,
    /// The fraction of its velocity a particle keeps per second in still air.
    pub damping: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Kept between a particle and a capsule's surface, metres.
    pub collision_margin: f32,
    /// How much of its sliding a particle loses where it touches a capsule, 0 to 1: what
    /// keeps a cape on a shoulder instead of pouring off it.
    pub friction: f32,
}

impl Default for StepSettings {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            damping: 0.6,
            substeps: 2,
            iterations: 4,
            collision_margin: 0.004,
            friction: 0.5,
        }
    }
}

impl Particles {
    fn solve(&mut self, step: f32) {
        for constraint in &self.constraints {
            let (a, b) = (constraint.a as usize, constraint.b as usize);
            let (wa, wb) = (self.inverse_mass[a], self.inverse_mass[b]);
            if wa + wb == 0.0 {
                continue;
            }
            let delta = self.positions[b] - self.positions[a];
            let length = delta.length();
            if length < 1e-9 {
                continue;
            }
            let alpha = constraint.compliance / (step * step);
            let lambda = (length - constraint.rest) / (wa + wb + alpha);
            let correction = delta / length * lambda;
            self.positions[a] += correction * wa;
            self.positions[b] -= correction * wb;
        }
    }

    /// One substep: integrate, then alternate constraints, `limit` (the caller's own
    /// constraint, run per particle) and collisions.
    fn substep(
        &mut self,
        settings: &StepSettings,
        step: f32,
        capsules: &[Capsule],
        acceleration: impl Fn(usize, Vec3) -> Vec3,
        mut limit: impl FnMut(usize, &mut Vec3),
    ) {
        let keep = settings.damping.clamp(0.0, 1.0).powf(step);
        for i in 0..self.positions.len() {
            if self.inverse_mass[i] == 0.0 {
                continue;
            }
            let velocity = (self.positions[i] - self.previous[i]) / step;
            let velocity = velocity * keep + (settings.gravity + acceleration(i, velocity)) * step;
            self.previous[i] = self.positions[i];
            self.positions[i] += velocity * step;
        }
        for _ in 0..settings.iterations.max(1) {
            self.solve(step);
            for i in 0..self.positions.len() {
                if self.inverse_mass[i] == 0.0 {
                    continue;
                }
                let mut position = self.positions[i];
                limit(i, &mut position);
                for capsule in capsules {
                    if let Some(normal) = capsule.push_out(&mut position, settings.collision_margin)
                    {
                        // Friction: take some of this substep's sliding out of the velocity.
                        let motion = position - self.previous[i];
                        let sliding = motion - normal * motion.dot(normal);
                        self.previous[i] += sliding * settings.friction.clamp(0.0, 1.0);
                    }
                }
                self.positions[i] = position;
            }
        }
    }
}

/// FNV-1a over the particles' bits: what the simulation report records for a named entity,
/// so two runs (or two languages) can be compared without storing every vertex.
pub fn particle_hash(positions: &[Vec3]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for position in positions {
        for component in position.to_array() {
            for byte in component.to_bits().to_le_bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// A small deterministic gust: a direction-preserving wobble of the wind's strength by
/// position and time, from a seed. Not turbulence, but enough that a flag does not hang in
/// a perfectly even breeze.
fn gust(seed: u32, position: Vec3, time: f32) -> f32 {
    let phase = position.x * 1.7 + position.y * 0.9 + position.z * 1.3;
    let offset = (seed % 1024) as f32 * 0.37;
    0.75 + 0.25 * (phase * 2.1 + time * 1.9 + offset).sin() * (time * 0.7 + offset).cos()
}

/// Cloth: a triangle mesh whose painted vertices are simulated.
#[derive(Debug, Clone, PartialEq)]
pub struct ClothSim {
    particles: Particles,
    triangles: Vec<[u32; 3]>,
    /// How far each vertex may stray from where skinning puts it, metres (zero = pinned).
    leash: Vec<f32>,
    time: f32,
}

/// What a cloth is made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothSettings {
    /// 0 is rubber, 1 is canvas.
    pub stiffness: f32,
    /// Resistance to folding, 0 to 1.
    pub bending: f32,
    /// A fully painted vertex may move this far from its skinned position, metres.
    pub max_distance: f32,
    /// How strongly the wind pushes, a multiplier.
    pub wind: f32,
    pub seed: u32,
    pub step: StepSettings,
}

impl Default for ClothSettings {
    fn default() -> Self {
        Self {
            stiffness: 0.9,
            bending: 0.2,
            max_distance: 0.15,
            wind: 1.0,
            seed: 0,
            step: StepSettings::default(),
        }
    }
}

/// Stiffness in `[0, 1]` as a compliance: 1 is rigid, and each step down is ten times
/// softer.
fn compliance(stiffness: f32) -> f32 {
    let stiffness = stiffness.clamp(0.0, 1.0);
    if stiffness >= 1.0 {
        0.0
    } else {
        1e-7 * 10f32.powf((1.0 - stiffness) * 5.0)
    }
}

impl ClothSim {
    /// A cloth over `positions` (world space). `paint` is each vertex's weight: 0 pins it
    /// to the skinned mesh, 1 lets it move `max_distance`. A free-standing cloth (a flag)
    /// paints 0 where it is attached and passes `max_distance` = infinity.
    pub fn new(
        positions: &[Vec3],
        indices: &[u32],
        paint: &[f32],
        settings: &ClothSettings,
    ) -> Self {
        let triangles: Vec<[u32; 3]> = indices.as_chunks::<3>().0.to_vec();
        let mut constraints = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        // Opposite corners of the two triangles on each edge: the bending constraints.
        let mut opposite: std::collections::BTreeMap<(u32, u32), u32> = Default::default();
        let stretch = compliance(settings.stiffness);
        let bend = compliance(settings.bending * 0.5);
        for triangle in &triangles {
            for k in 0..3 {
                let (a, b, c) = (triangle[k], triangle[(k + 1) % 3], triangle[(k + 2) % 3]);
                let edge = (a.min(b), a.max(b));
                if seen.insert(edge) {
                    constraints.push(Distance {
                        a: edge.0,
                        b: edge.1,
                        rest: positions[a as usize].distance(positions[b as usize]),
                        compliance: stretch,
                    });
                }
                match opposite.get(&edge) {
                    Some(&other) if other != c && seen.insert((other.min(c), other.max(c))) => {
                        constraints.push(Distance {
                            a: other.min(c),
                            b: other.max(c),
                            rest: positions[other as usize].distance(positions[c as usize]),
                            compliance: bend,
                        });
                    }
                    Some(_) => {}
                    None => {
                        opposite.insert(edge, c);
                    }
                }
            }
        }
        let weight = |i: usize| paint.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        Self {
            particles: Particles {
                positions: positions.to_vec(),
                previous: positions.to_vec(),
                inverse_mass: (0..positions.len())
                    .map(|i| if weight(i) > 0.0 { 1.0 } else { 0.0 })
                    .collect(),
                constraints,
            },
            triangles,
            // Spelled out because a pinned vertex has no leash even when the cloth's is
            // infinite, and zero times infinity is not zero.
            leash: (0..positions.len())
                .map(|i| match weight(i) {
                    w if w > 0.0 => w * settings.max_distance,
                    _ => 0.0,
                })
                .collect(),
            time: 0.0,
        }
    }

    pub fn positions(&self) -> &[Vec3] {
        &self.particles.positions
    }

    /// Puts every vertex where skinning has it and forgets the motion: after a teleport, or
    /// when the character is first shown.
    pub fn reset(&mut self, skinned: &[Vec3]) {
        self.particles.positions.copy_from_slice(skinned);
        self.particles.previous.copy_from_slice(skinned);
    }

    /// Steps by `delta`. `skinned` is where skinning puts each vertex this tick (world
    /// space): pinned vertices go there, the rest stay within their leash of it.
    pub fn step(
        &mut self,
        skinned: &[Vec3],
        capsules: &[Capsule],
        wind: Vec3,
        settings: &ClothSettings,
        delta: f32,
    ) {
        let substeps = settings.step.substeps.max(1);
        let step = delta / substeps as f32;
        if step <= 0.0 {
            return;
        }
        // Wind pushes each triangle by how squarely it faces it. A vertex's mass grows with
        // the cloth around it just as the push does, so what it feels is an acceleration:
        // the mean over its triangles, three per second of facing wind speed.
        let mut push = vec![Vec3::ZERO; skinned.len()];
        if settings.wind > 0.0 && wind != Vec3::ZERO {
            let mut touching = vec![0u32; skinned.len()];
            for triangle in &self.triangles {
                let [a, b, c] = triangle.map(|i| self.particles.positions[i as usize]);
                let Some(normal) = (b - a).cross(c - a).try_normalize() else {
                    continue;
                };
                let strength = gust(settings.seed, (a + b + c) / 3.0, self.time);
                let acceleration = normal * normal.dot(wind) * (strength * settings.wind * 3.0);
                for &corner in triangle {
                    push[corner as usize] += acceleration;
                    touching[corner as usize] += 1;
                }
            }
            for (push, &count) in push.iter_mut().zip(&touching) {
                *push /= count.max(1) as f32;
            }
        }
        for _ in 0..substeps {
            for (i, &target) in skinned.iter().enumerate() {
                if self.particles.inverse_mass[i] == 0.0 {
                    self.particles.previous[i] = target;
                    self.particles.positions[i] = target;
                }
            }
            let leash = &self.leash;
            self.particles.substep(
                &settings.step,
                step,
                capsules,
                |i, _| push[i],
                |i, position| {
                    let offset = *position - skinned[i];
                    let limit = leash[i];
                    if limit.is_finite() && offset.length_squared() > limit * limit {
                        *position = skinned[i] + offset.normalize_or_zero() * limit;
                    }
                },
            );
        }
        self.time += delta;
    }
}

/// Hair: strands of particles, each rooted on a scalp that moves.
#[derive(Debug, Clone, PartialEq)]
pub struct StrandSim {
    particles: Particles,
    /// The first particle of each strand, and one past the last.
    ranges: Vec<(u32, u32)>,
    /// Each particle's place relative to the root transform at rest: where the roots are
    /// held, and where the rest of the strand is pulled back towards.
    rest: Vec<Vec3>,
    time: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrandSettings {
    /// How strongly a strand returns to its groomed shape, 0 to 1: what keeps a bob a bob.
    pub shape: f32,
    pub wind: f32,
    pub seed: u32,
    pub step: StepSettings,
}

impl Default for StrandSettings {
    fn default() -> Self {
        Self {
            shape: 0.15,
            wind: 1.0,
            seed: 0,
            step: StepSettings {
                damping: 0.4,
                ..Default::default()
            },
        }
    }
}

impl StrandSim {
    /// Strands from groom points in the root's space (the head joint's): `first_point`
    /// holds each strand's first index, as in an `.ackhair` file.
    pub fn new(points: &[Vec3], first_point: &[u32]) -> Self {
        let mut constraints = Vec::new();
        let mut ranges = Vec::new();
        let mut inverse_mass = vec![1.0; points.len()];
        for (strand, &first) in first_point.iter().enumerate() {
            let end = first_point
                .get(strand + 1)
                .copied()
                .unwrap_or(points.len() as u32);
            ranges.push((first, end));
            if let Some(root) = inverse_mass.get_mut(first as usize) {
                *root = 0.0;
            }
            for i in first..end.saturating_sub(1) {
                let rest = points[i as usize].distance(points[i as usize + 1]);
                constraints.push(Distance {
                    a: i,
                    b: i + 1,
                    rest,
                    compliance: 0.0,
                });
                // Every other point: what resists a strand folding on itself.
                if i + 2 < end {
                    constraints.push(Distance {
                        a: i,
                        b: i + 2,
                        rest: points[i as usize].distance(points[i as usize + 2]),
                        compliance: 1e-5,
                    });
                }
            }
        }
        Self {
            particles: Particles {
                positions: points.to_vec(),
                previous: points.to_vec(),
                inverse_mass,
                constraints,
            },
            ranges,
            rest: points.to_vec(),
            time: 0.0,
        }
    }

    /// World-space points, strand after strand.
    pub fn positions(&self) -> &[Vec3] {
        &self.particles.positions
    }

    pub fn strands(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    /// Puts the groom where `root` has it and forgets the motion.
    pub fn reset(&mut self, root: glam::Mat4) {
        for (i, rest) in self.rest.iter().enumerate() {
            self.particles.positions[i] = root.transform_point3(*rest);
        }
        self.particles
            .previous
            .copy_from_slice(&self.particles.positions);
    }

    /// Steps by `delta` with the scalp at `root` (the head joint's world transform).
    pub fn step(
        &mut self,
        root: glam::Mat4,
        capsules: &[Capsule],
        wind: Vec3,
        settings: &StrandSettings,
        delta: f32,
    ) {
        let substeps = settings.step.substeps.max(1);
        let step = delta / substeps as f32;
        if step <= 0.0 {
            return;
        }
        let groomed: Vec<Vec3> = self
            .rest
            .iter()
            .map(|p| root.transform_point3(*p))
            .collect();
        // `shape` is per tick at 60 Hz; the pull below runs once per solver iteration, so it
        // is spread over them and the groom is as stiff whatever the iteration count.
        let applications = settings.step.iterations.max(1) as f32;
        let pull = 1.0 - (1.0 - settings.shape.clamp(0.0, 1.0)).powf(step * 60.0 / applications);
        let (seed, time, strength) = (settings.seed, self.time, settings.wind);
        for _ in 0..substeps {
            for &(first, _) in &self.ranges {
                let root = first as usize;
                self.particles.previous[root] = groomed[root];
                self.particles.positions[root] = groomed[root];
            }
            let positions = self.particles.positions.clone();
            self.particles.substep(
                &settings.step,
                step,
                capsules,
                // Drag towards the wind's speed: a strand has no face to catch it with.
                |i, velocity| (wind * gust(seed, positions[i], time) - velocity) * (strength * 2.0),
                |i, position| *position += (groomed[i] - *position) * pull,
            );
        }
        self.time += delta;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of cloth, `size` metres across, `cells` to a side, lying flat at height `y`
    /// with its centre at the origin.
    fn sheet(cells: u32, size: f32, y: f32) -> (Vec<Vec3>, Vec<u32>) {
        let row = cells + 1;
        let mut positions = Vec::new();
        let mut indices = Vec::new();
        for z in 0..row {
            for x in 0..row {
                let at = |v: u32| (v as f32 / cells as f32 - 0.5) * size;
                positions.push(Vec3::new(at(x), y, at(z)));
            }
        }
        for z in 0..cells {
            for x in 0..cells {
                let a = z * row + x;
                indices.extend_from_slice(&[a, a + 1, a + row, a + 1, a + row + 1, a + row]);
            }
        }
        (positions, indices)
    }

    #[test]
    fn a_cape_settles_on_a_capsule_without_going_through_it() {
        // A metre of cloth held along one edge (the collar) and laid out level over a
        // shoulder-high capsule: it has to fold over the capsule and hang down behind it.
        let (positions, indices) = sheet(12, 1.0, 0.5);
        let settings = ClothSettings {
            max_distance: f32::INFINITY,
            ..Default::default()
        };
        let paint: Vec<f32> = positions
            .iter()
            .map(|p| if p.z < -0.49 { 0.0 } else { 1.0 })
            .collect();
        let mut cloth = ClothSim::new(&positions, &indices, &paint, &settings);
        let capsule = Capsule {
            a: Vec3::new(-2.0, 0.25, -0.2),
            b: Vec3::new(2.0, 0.25, -0.2),
            radius: 0.2,
        };
        let run = |cloth: &mut ClothSim, ticks: usize| {
            for _ in 0..ticks {
                cloth.step(&positions, &[capsule], Vec3::ZERO, &settings, 1.0 / 60.0);
            }
        };
        let mut twin = cloth.clone();
        run(&mut cloth, 600);
        for p in cloth.positions() {
            // Distance to the capsule's axis, which runs along X.
            let from_axis = Vec3::new(0.0, p.y - 0.25, p.z + 0.2).length();
            assert!(
                from_axis > 0.2 - 0.01,
                "a vertex is {from_axis} from the axis"
            );
            assert!(p.is_finite());
        }
        // It draped: the free edge hangs below the capsule, and some of the cloth lies on it.
        let lowest = cloth
            .positions()
            .iter()
            .map(|p| p.y)
            .fold(f32::MAX, f32::min);
        let resting = cloth
            .positions()
            .iter()
            .filter(|p| (Vec3::new(0.0, p.y - 0.25, p.z + 0.2).length() - 0.204).abs() < 0.01)
            .count();
        assert!(
            lowest < 0.0 && resting >= 13,
            "lowest {lowest}, {resting} resting"
        );
        // And it did not stretch into rubber.
        let edge = cloth.positions()[0].distance(cloth.positions()[1]);
        assert!((edge - 1.0 / 12.0).abs() < 0.01, "{edge}");

        run(&mut twin, 600);
        assert_eq!(
            particle_hash(twin.positions()),
            particle_hash(cloth.positions()),
            "bit for bit"
        );
    }

    #[test]
    fn painted_cloth_follows_the_skin_stays_on_its_leash_and_feels_the_wind() {
        let (positions, indices) = sheet(6, 0.6, 1.0);
        // Pinned along one edge, fully free at the far one.
        let paint: Vec<f32> = positions
            .iter()
            .map(|p| ((p.z + 0.3) / 0.6).clamp(0.0, 1.0))
            .collect();
        let settings = ClothSettings {
            max_distance: 0.1,
            ..Default::default()
        };
        let mut cloth = ClothSim::new(&positions, &indices, &paint, &settings);
        let mut windy = cloth.clone();
        let moved: Vec<Vec3> = positions
            .iter()
            .map(|p| *p + Vec3::new(0.5, 0.0, 0.0))
            .collect();
        for _ in 0..120 {
            cloth.step(&moved, &[], Vec3::ZERO, &settings, 1.0 / 60.0);
            windy.step(
                &moved,
                &[],
                Vec3::new(0.0, 0.0, 8.0) + Vec3::Y * 4.0,
                &settings,
                1.0 / 60.0,
            );
        }
        for (i, p) in cloth.positions().iter().enumerate() {
            let strayed = p.distance(moved[i]);
            assert!(
                strayed <= paint[i] * 0.1 + 1e-4,
                "vertex {i} strayed {strayed}"
            );
        }
        assert_eq!(
            cloth.positions()[0],
            moved[0],
            "pinned vertices are where the skin is"
        );
        let free = positions.len() - 1;
        assert!(
            cloth.positions()[free].y < moved[free].y - 0.05,
            "the free edge hangs"
        );
        assert!(
            windy.positions()[free].y > cloth.positions()[free].y + 0.01,
            "the wind lifts it"
        );

        let mut teleported = cloth.clone();
        teleported.reset(&positions);
        assert_eq!(teleported.positions(), &positions[..]);
    }

    #[test]
    fn strands_hang_from_a_moving_head_collide_and_repeat() {
        // A ring of strands around a head-sized capsule, each sticking straight out.
        let mut points = Vec::new();
        let mut first = Vec::new();
        for strand in 0..24 {
            let angle = strand as f32 / 24.0 * std::f32::consts::TAU;
            let out = Vec3::new(angle.cos(), 0.3, angle.sin()).normalize();
            first.push(points.len() as u32);
            for k in 0..8 {
                points.push(out * (0.1 + k as f32 * 0.03));
            }
        }
        let head = |tick: usize| {
            glam::Mat4::from_translation(Vec3::new((tick.min(60) as f32) * 0.02, 1.6, 0.0))
        };
        let skull = |tick: usize| Capsule {
            a: head(tick).transform_point3(Vec3::new(0.0, -0.05, 0.0)),
            b: head(tick).transform_point3(Vec3::new(0.0, 0.02, 0.0)),
            radius: 0.095,
        };
        let settings = StrandSettings::default();
        let run = || {
            let mut hair = StrandSim::new(&points, &first);
            hair.reset(head(0));
            let mut lag = 0.0f32;
            for tick in 0..600 {
                hair.step(
                    head(tick),
                    &[skull(tick)],
                    Vec3::ZERO,
                    &settings,
                    1.0 / 60.0,
                );
                if tick < 30 {
                    // Strand 6 points across the head's travel, so its lag is all in X.
                    let tip = hair.positions()[6 * 8 + 7];
                    lag = lag.max(head(tick).transform_point3(points[6 * 8 + 7]).x - tip.x);
                }
            }
            (hair, lag)
        };
        let (hair, lag) = run();
        assert!(lag > 0.005, "tips trail a moving head: {lag}");
        assert_eq!(hair.strands().len(), 24);
        let centre = head(600).transform_point3(Vec3::ZERO);
        for &(start, end) in hair.strands() {
            let root = hair.positions()[start as usize];
            assert_eq!(
                root,
                head(600).transform_point3(points[start as usize]),
                "roots hold"
            );
            let tip = hair.positions()[end as usize - 1];
            let groomed = head(600).transform_point3(points[end as usize - 1]);
            assert!(
                tip.y < groomed.y - 0.005,
                "it droops from where it was groomed"
            );
            for i in start..end - 1 {
                let (a, b) = (
                    hair.positions()[i as usize],
                    hair.positions()[i as usize + 1],
                );
                assert!(
                    (a.distance(b) - 0.03).abs() < 2e-3,
                    "segments keep their length"
                );
            }
            for i in start + 1..end {
                let p = hair.positions()[i as usize];
                let nearest = Vec3::new(
                    centre.x,
                    p.y.clamp(centre.y - 0.05, centre.y + 0.02),
                    centre.z,
                );
                assert!(p.distance(nearest) > 0.095 - 0.01, "outside the skull");
            }
        }
        assert!(
            hair.positions().iter().all(|p| p.is_finite()),
            "stable for 600 ticks"
        );
        assert_eq!(
            particle_hash(run().0.positions()),
            particle_hash(hair.positions()),
            "bit for bit"
        );
    }
}
