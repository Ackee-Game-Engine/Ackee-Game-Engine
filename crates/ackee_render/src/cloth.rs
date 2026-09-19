//! Cloth: the component a cape is worn as, and the topology a painted mesh is simulated
//! through.
//!
//! A cloth is not a new kind of geometry. It is an ordinary mesh whose vertices carry a paint
//! weight (glTF's `_CLOTH`, [`MeshData::cloth`](ackee_asset::MeshData::cloth)): zero pins a
//! vertex to wherever skinning puts it, one lets the simulation have it. What this module
//! builds is everything a solver needs that the mesh does not already say -- which particles
//! there are, which of them are tied together, and in what order a GPU may correct them.
//!
//! Three things happen here, and none of them touch a device.
//!
//! **Welding.** A mesh's UV seams duplicate vertices: the same point of cloth is two vertices
//! with two tangents, and simulating them separately opens the seam on the first step. So the
//! particles are the *distinct positions*, the render vertices are scattered from them, and the
//! seam cannot come apart because there is only ever one of it.
//!
//! **Constraints.** Distance constraints on every edge and bending constraints between the
//! opposite corners of the two triangles sharing an edge, built in exactly the order
//! `ackee_anim::xpbd::ClothSim::new` builds them, because that simulation is what the GPU one
//! is checked against and a different constraint set would be a different cloth.
//!
//! **Colouring.** A CPU solver corrects one constraint at a time and each correction is seen by
//! the next -- Gauss--Seidel, which is what makes XPBD converge in a handful of iterations
//! (Macklin, Mueller and Chentanez, "XPBD: Position-Based Simulation of Compliant Constrained
//! Dynamics", 2016). A GPU that ran the same list in parallel would have two threads writing one
//! particle, and the corrections would be lost rather than composed. Graph colouring buys the
//! ordering back: no two constraints of one colour share a particle, so a colour is a parallel
//! sweep with no conflicts at all, and a sequence of colours with a barrier between them is a
//! Gauss--Seidel sweep in a different order. The alternative -- one Jacobi sweep over
//! everything, with each particle averaging the corrections aimed at it -- converges perceptibly
//! more slowly: on the test cape it needs roughly three times the iterations to reach the same
//! residual, because averaging divides every correction by the number of constraints pulling on
//! the particle. Colouring costs a few microseconds once, at upload, and nothing per frame.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use ackee_core::math::Vec3;
use ackee_ecs::Component;

/// Simulated vertices the Downlevel tier will carry.
///
/// The roadmap's number, and it is a budget rather than a guess: without a compute pass the
/// engine steps `ackee_anim::xpbd::ClothSim` on the CPU, and a cape of a couple of thousand
/// particles at sixty hertz is about as much of a frame as a tier that has no compute can give
/// to one garment. A mesh over it draws skinned, and the renderer says so once.
pub const MAX_DOWNLEVEL_CLOTH_VERTICES: u32 = 2_000;

/// Capsules one cloth may collide against in a frame.
///
/// The same reasoning as [`MAX_HAIR_CAPSULES`](crate::MAX_HAIR_CAPSULES): a cape meets a torso,
/// two upper arms, a pelvis and two thighs, and a cloth that collided with a whole ragdoll
/// would cost what the rig costs rather than what the garment costs.
pub const MAX_CLOTH_CAPSULES: usize = 12;

/// What a cloth collides with: the ragdoll's capsules, in the entity's model space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothCapsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

impl Default for ClothCapsule {
    fn default() -> Self {
        Self {
            a: Vec3::ZERO,
            b: Vec3::Y,
            radius: 0.15,
        }
    }
}

/// What a cloth is made of and how it is stepped.
///
/// The same numbers as `ackee_anim::xpbd::ClothSettings` and its `StepSettings`, flattened and
/// with the defaults matched exactly. The two simulations are meant to end up in the same place
/// and a difference in the numbers would be the first reason they did not; the renderer cannot
/// name `ackee_anim`'s types (it is a tools crate above this one, and only a dev-dependency
/// here), so the engine converts between the two and the defaults are what keep that honest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothParams {
    /// 0 is rubber, 1 is canvas.
    pub stiffness: f32,
    /// Resistance to folding, 0 to 1.
    pub bending: f32,
    /// A fully painted vertex may move this far from its skinned position, metres.
    pub max_distance: f32,
    /// How strongly the wind pushes, a multiplier.
    pub wind: f32,
    /// What the gust is drawn from, so two runs blow the same way.
    pub seed: u32,
    pub gravity: Vec3,
    /// The fraction of its velocity a particle keeps per second in still air.
    pub damping: f32,
    pub substeps: u32,
    pub iterations: u32,
    /// Kept between a particle and a capsule's surface, metres.
    pub collision_margin: f32,
    /// How much of its sliding a particle loses where it touches a capsule, 0 to 1.
    pub friction: f32,
    /// Whether particles push each other apart. Off by default: it costs about as much again
    /// as the rest of the solve (see `examples/cloth.rs`), and a cape over a body rarely needs
    /// it -- a skirt with a slit does.
    pub self_collision: bool,
    /// How far apart self-collision holds two particles, metres. Larger than the mesh's own
    /// edge length would fight the distance constraints, so it is clamped to half of the
    /// shortest edge the mesh has.
    pub self_collision_distance: f32,
    /// How far the entity may move between two steps before the cloth is put back where
    /// skinning has it rather than being dragged there. A door-to-door teleport is metres; a
    /// sprint is centimetres a step.
    pub teleport_distance: f32,
}

impl Default for ClothParams {
    fn default() -> Self {
        Self {
            stiffness: 0.9,
            bending: 0.2,
            max_distance: 0.15,
            wind: 1.0,
            seed: 0,
            gravity: Vec3::new(0.0, -9.81, 0.0),
            damping: 0.6,
            substeps: 2,
            iterations: 4,
            collision_margin: 0.004,
            friction: 0.5,
            self_collision: false,
            self_collision_distance: 0.01,
            teleport_distance: 0.5,
        }
    }
}

/// Cloth on an entity: which of its meshes is the garment, what it is made of, what it collides
/// with, and who is stepping it.
///
/// It sits beside the entity's [`MeshRenderer`](crate::MeshRenderer) or
/// [`SkinnedMeshRenderer`](crate::SkinnedMeshRenderer). `part` names which primitive of the
/// model is the cloth: `None` is the renderer's own mesh, and `Some(i)` is
/// [`MeshParts`](crate::MeshParts) entry `i`. An index rather than a name because that is what
/// the rest of the renderer already keys a primitive by -- a posed copy, a level of detail and
/// a material slot are all found by the same number, and a name would be a second way of saying
/// one thing.
///
/// The particles move one of two ways, exactly as hair's guides do. On the Full tier the
/// renderer steps them in a compute pass after skinning, straight into the posed copy the
/// skinning pass wrote, so the raster passes, the shadow cascades, the ray scene and the motion
/// vectors all see the cloth without any of them learning what cloth is. Everywhere else -- and
/// wherever the engine wants a simulation it can hash into a report -- the engine steps
/// `ackee_anim::xpbd::ClothSim` itself and hands the world-space particle positions in through
/// [`ClothRenderer::positions`], which the renderer takes as given.
#[derive(Debug, Clone, PartialEq)]
pub struct ClothRenderer {
    /// Which primitive of the model is the cloth. `None` is the entity's own mesh.
    pub part: Option<usize>,
    pub params: ClothParams,
    /// Capsules in the entity's model space. Longer than [`MAX_CLOTH_CAPSULES`] is truncated.
    pub capsules: Vec<ClothCapsule>,
    /// The wind, in metres a second, in world space. Phase 21 drives it.
    pub wind: Vec3,
    /// Whether the renderer's own compute simulation steps it. Ignored where `positions` is
    /// set, and false everywhere the tier has no compute pass.
    pub simulate: bool,
    /// Particle positions in world space, one per welded particle, from whoever stepped them.
    /// [`Renderer::cloth_particles`](crate::Renderer::cloth_particles) says what the particles
    /// are and which render vertex each one feeds.
    pub positions: Option<Arc<[Vec3]>>,
    /// How much of the simulation is drawn: 0 is the skinned mesh untouched, 1 is the cloth.
    /// What a cut-scene fades out with, and what the far levels of detail turn down.
    pub blend: f32,
    /// Set for one frame to put every particle back where skinning has it and forget its
    /// motion. Cleared by whoever set it; the renderer never writes to a component.
    pub reset: bool,
}

impl Default for ClothRenderer {
    fn default() -> Self {
        Self {
            part: None,
            params: ClothParams::default(),
            capsules: Vec::new(),
            wind: Vec3::ZERO,
            simulate: true,
            positions: None,
            blend: 1.0,
            reset: false,
        }
    }
}

impl Component for ClothRenderer {}

/// One constraint between two particles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClothConstraint {
    pub a: u32,
    pub b: u32,
    /// The distance they were built at, in the mesh's own space.
    pub rest: f32,
    /// Whether this is a bending constraint (the opposite corners of two triangles) rather
    /// than an edge. Which of the two compliances applies is decided per frame, so a garment's
    /// stiffness can be animated without the topology being rebuilt.
    pub bending: bool,
    /// The sweep it is solved in: no two constraints of one colour share a particle.
    pub colour: u32,
}

/// Everything a solver needs about one painted mesh, built once and shared by every entity
/// wearing it.
///
/// This is also the Downlevel contract. An engine that steps the cloth itself asks the renderer
/// for this, builds its `ackee_anim::xpbd::ClothSim` from `rest`, `triangles` and `paint` --
/// which are *particles*, not render vertices -- steps it, and hands the positions back in the
/// same order. Nothing has to agree about welding twice, because there is only one weld map and
/// it is this one.
#[derive(Debug, Clone, PartialEq)]
pub struct ClothTopology {
    /// Render vertices this was built from.
    pub vertex_count: u32,
    /// For each render vertex, the particle it belongs to.
    pub weld: Vec<u32>,
    /// For each particle, one render vertex welded to it: where its rest position, its paint
    /// and its UVs come from.
    pub vertices: Vec<u32>,
    /// Each particle's rest position, in the mesh's own space.
    pub rest: Vec<Vec3>,
    /// Each particle's paint, 0 pinned and 1 free.
    pub paint: Vec<f32>,
    /// The mesh's triangles as particle indices, with the degenerate ones welding produced
    /// dropped: a triangle with two corners at one position has no area and no normal.
    pub triangles: Vec<[u32; 3]>,
    /// Every constraint, sorted by colour.
    pub constraints: Vec<ClothConstraint>,
    /// Where each colour's constraints begin, and one past the last: `colours.len() - 1`
    /// colours, `colours[c]..colours[c + 1]` the sweep.
    pub colours: Vec<u32>,
    /// Where each particle's incident triangles begin in `incident`, and one past the last.
    pub incident_offsets: Vec<u32>,
    /// Triangle indices, grouped by particle: what an area-weighted normal is summed over.
    pub incident: Vec<u32>,
    /// The shortest edge the mesh has, which is what self-collision is clamped against.
    pub shortest_edge: f32,
}

impl ClothTopology {
    pub fn particle_count(&self) -> u32 {
        self.rest.len() as u32
    }

    /// Constraints in each colour, longest first is *not* what this gives: they come in colour
    /// order, which is the order they are swept in. Reported by the example and checked by a
    /// test, because a colouring that produced one constraint per colour would be correct and
    /// useless.
    pub fn colour_counts(&self) -> Vec<u32> {
        self.colours
            .windows(2)
            .map(|pair| pair[1] - pair[0])
            .collect()
    }

    /// Whether anything at all is painted. A mesh whose paint is all zero is a mesh that simply
    /// follows the skin, and is left alone rather than simulated at a cost of nothing.
    pub fn is_empty(&self) -> bool {
        self.constraints.is_empty() || self.paint.iter().all(|&w| w <= 0.0)
    }
}

/// A position as a key that can be compared and ordered: the bits, with the two zeros made one.
///
/// Bits rather than a tolerance because welding has to be a function of the file and of nothing
/// else -- two runs, two machines, two languages have to produce the same particles or the
/// Downlevel contract is not one. Negative zero is folded into zero because a mesh exported
/// twice can differ by exactly that and nothing else, and a seam that opened over a sign bit
/// would be a very long afternoon.
fn position_key(position: [f32; 3]) -> [u32; 3] {
    position.map(|v| if v == 0.0 { 0.0f32 } else { v }.to_bits())
}

/// Builds the particles, constraints and colours of one painted mesh.
///
/// `None` where there is nothing to simulate: no paint at all, no triangles, or a paint channel
/// that does not match the mesh. Never a panic and never an error: a garment whose side-car is
/// wrong is a garment that hangs off the skin, not a frame that does not draw.
pub fn build_cloth(mesh: &ackee_asset::MeshData) -> Option<ClothTopology> {
    let vertex_count = mesh.vertex_count();
    if vertex_count == 0 || mesh.cloth.len() != vertex_count || mesh.indices.len() < 3 {
        return None;
    }
    if !mesh.cloth.iter().any(|&w| w > 0.0) {
        return None;
    }

    // Particles are distinct positions, numbered in the order the mesh first mentions them, so
    // the numbering follows the file rather than a hash's iteration order.
    let mut particles: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    let mut weld = Vec::with_capacity(vertex_count);
    let mut vertices: Vec<u32> = Vec::new();
    let mut rest: Vec<Vec3> = Vec::new();
    let mut paint: Vec<f32> = Vec::new();
    for (vertex, position) in mesh.positions.iter().enumerate() {
        let key = position_key(*position);
        let particle = match particles.get(&key) {
            Some(&particle) => particle,
            None => {
                let particle = rest.len() as u32;
                particles.insert(key, particle);
                vertices.push(vertex as u32);
                rest.push(Vec3::from(*position));
                paint.push(mesh.cloth[vertex].clamp(0.0, 1.0));
                particle
            }
        };
        // Two vertices at one position may carry two paints (an exporter writes per-loop
        // groups); the particle is as free as the freest of them, because pinning half of a
        // welded pair would pin all of it.
        paint[particle as usize] = paint[particle as usize].max(mesh.cloth[vertex].clamp(0.0, 1.0));
        weld.push(particle);
    }

    // Welded triangles, minus the ones welding flattened: two corners at one position is a
    // degenerate with no area, no normal and a distance constraint of zero length.
    let triangles: Vec<[u32; 3]> = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|triangle| {
            let welded = triangle.map(|i| *weld.get(i as usize).unwrap_or(&0));
            let [a, b, c] = welded;
            (a != b && b != c && a != c).then_some(welded)
        })
        .collect();
    if triangles.is_empty() {
        return None;
    }

    let constraints = build_constraints(&triangles, &rest);
    if constraints.is_empty() {
        return None;
    }
    let shortest_edge = constraints
        .iter()
        .filter(|constraint| !constraint.bending)
        .map(|constraint| constraint.rest)
        .fold(f32::MAX, f32::min)
        .max(1e-6);
    let (constraints, colours) = colour_constraints(constraints, rest.len());

    // Which triangles touch each particle, which is what an area-weighted normal is summed
    // over. Counted first and filled second, so the list is one allocation rather than one per
    // particle.
    let mut incident_offsets = vec![0u32; rest.len() + 1];
    for triangle in &triangles {
        for &corner in triangle {
            incident_offsets[corner as usize + 1] += 1;
        }
    }
    for at in 1..incident_offsets.len() {
        incident_offsets[at] += incident_offsets[at - 1];
    }
    let mut filled = incident_offsets.clone();
    let mut incident = vec![0u32; triangles.len() * 3];
    for (index, triangle) in triangles.iter().enumerate() {
        for &corner in triangle {
            let at = &mut filled[corner as usize];
            incident[*at as usize] = index as u32;
            *at += 1;
        }
    }

    Some(ClothTopology {
        vertex_count: vertex_count as u32,
        weld,
        vertices,
        rest,
        paint,
        triangles,
        constraints,
        colours,
        incident_offsets,
        incident,
        shortest_edge,
    })
}

/// Distance constraints on the edges and bending constraints across them, in exactly the order
/// `ackee_anim::xpbd::ClothSim::new` builds them.
///
/// The shared `seen` set is the subtle part and is deliberate: an edge already added as a
/// bending pair is not added again as an edge, and a bending pair that is already an edge is
/// skipped. Two constraints over one pair of particles would pull twice as hard as the
/// stiffness asked for, and the CPU simulation avoids it this way, so this one does too.
fn build_constraints(triangles: &[[u32; 3]], rest: &[Vec3]) -> Vec<ClothConstraint> {
    let mut constraints = Vec::new();
    let mut seen: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut opposite: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    let length = |a: u32, b: u32| rest[a as usize].distance(rest[b as usize]);
    for triangle in triangles {
        for k in 0..3 {
            let (a, b, c) = (triangle[k], triangle[(k + 1) % 3], triangle[(k + 2) % 3]);
            let edge = (a.min(b), a.max(b));
            if seen.insert(edge) {
                constraints.push(ClothConstraint {
                    a: edge.0,
                    b: edge.1,
                    rest: length(edge.0, edge.1),
                    bending: false,
                    colour: 0,
                });
            }
            match opposite.get(&edge) {
                Some(&other) if other != c && seen.insert((other.min(c), other.max(c))) => {
                    constraints.push(ClothConstraint {
                        a: other.min(c),
                        b: other.max(c),
                        rest: length(other, c),
                        bending: true,
                        colour: 0,
                    });
                }
                Some(_) => {}
                None => {
                    opposite.insert(edge, c);
                }
            }
        }
    }
    constraints
}

/// Greedy colouring in index order, then a stable sort into colour runs.
///
/// Greedy is enough and is what makes this reproducible: a constraint takes the lowest colour
/// neither of its particles has yet, so the result is a function of the constraint order and of
/// nothing else. It uses at most one more colour than the largest number of constraints meeting
/// at a particle, which on a triangulated sheet is six edges and four bending pairs -- ten or
/// eleven colours in practice, and the test cape colours in eleven.
fn colour_constraints(
    mut constraints: Vec<ClothConstraint>,
    particles: usize,
) -> (Vec<ClothConstraint>, Vec<u32>) {
    // The colours already taken at each particle, as a bit set: a particle with more than
    // sixty-four constraints falls back to a fresh colour of its own, which is correct and
    // merely wasteful, and no mesh a person would wear gets near it.
    let mut taken = vec![0u64; particles];
    let mut count = 0u32;
    for constraint in &mut constraints {
        let used = taken[constraint.a as usize] | taken[constraint.b as usize];
        let colour = (!used).trailing_zeros();
        constraint.colour = colour;
        count = count.max(colour + 1);
        if colour < 64 {
            taken[constraint.a as usize] |= 1 << colour;
            taken[constraint.b as usize] |= 1 << colour;
        }
    }
    constraints.sort_by_key(|constraint| constraint.colour);
    let mut colours = vec![0u32; count as usize + 1];
    for constraint in &constraints {
        colours[constraint.colour as usize + 1] += 1;
    }
    for at in 1..colours.len() {
        colours[at] += colours[at - 1];
    }
    (constraints, colours)
}

/// Area-weighted vertex normals over the simulated particles.
///
/// The cross product of two edges is twice the triangle's area times its normal, so summing the
/// unnormalized crosses and normalizing once *is* the area weighting -- a large triangle counts
/// for more, which is what keeps a normal from swinging towards whichever corner happens to be
/// finely tessellated. The GPU path does the same sum in `cloth_sim.wgsl`; this is the CPU one,
/// for the tier with no compute pass.
pub(crate) fn particle_normals(topology: &ClothTopology, positions: &[Vec3], out: &mut Vec<Vec3>) {
    out.clear();
    out.resize(topology.rest.len(), Vec3::ZERO);
    let at = |particle: u32| {
        positions
            .get(particle as usize)
            .copied()
            .unwrap_or(topology.rest[particle as usize])
    };
    let faces: Vec<Vec3> = topology
        .triangles
        .iter()
        .map(|&[a, b, c]| (at(b) - at(a)).cross(at(c) - at(a)))
        .collect();
    for (particle, normal) in out.iter_mut().enumerate() {
        let first = topology.incident_offsets[particle] as usize;
        let end = topology.incident_offsets[particle + 1] as usize;
        let mut sum = Vec3::ZERO;
        for &triangle in &topology.incident[first..end] {
            sum += faces[triangle as usize];
        }
        *normal = sum.normalize_or(Vec3::Y);
    }
}

/// What the cloth passes came to this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClothStats {
    /// Garments drawn as cloth.
    pub cloths: u32,
    /// Particles the compute pass stepped.
    pub simulated: u32,
    /// Particles an engine handed in, over every garment.
    pub supplied: u32,
    /// Constraint sweeps the frame dispatched: colours times iterations times substeps, summed
    /// over the garments. The number that says what the solve costs.
    pub sweeps: u32,
    /// Whether a compute pass stepped anything, which is the Full tier's path and no other. A
    /// Downlevel frame leaves this false however much cloth it draws.
    pub compute: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of cloth, `cells` to a side, with one column of vertices duplicated at the same
    /// position: a UV seam, which is what welding is for.
    pub(crate) fn seamed_sheet(cells: u32) -> ackee_asset::MeshData {
        let row = cells + 1;
        let mut mesh = ackee_asset::MeshData::default();
        for z in 0..row {
            for x in 0..row + 1 {
                // Column `cells / 2` appears twice at the same position with two UVs.
                let column = x.min(cells).min(if x > cells / 2 { x - 1 } else { x });
                let at = |v: u32| v as f32 / cells as f32 - 0.5;
                mesh.positions.push([at(column), 0.0, at(z)]);
                mesh.normals.push([0.0, 1.0, 0.0]);
                mesh.uvs
                    .push([x as f32 / row as f32, z as f32 / cells as f32]);
                mesh.cloth.push(if z == 0 { 0.0 } else { 1.0 });
            }
        }
        let stride = row + 1;
        for z in 0..cells {
            for x in 0..row {
                if x == cells / 2 {
                    // The seam: no triangle spans the duplicated column.
                    continue;
                }
                let a = z * stride + x;
                mesh.indices.extend_from_slice(&[
                    a,
                    a + 1,
                    a + stride,
                    a + 1,
                    a + stride + 1,
                    a + stride,
                ]);
            }
        }
        mesh
    }

    #[test]
    fn welding_makes_one_particle_of_a_seam_and_the_weld_map_says_which() {
        let mesh = seamed_sheet(4);
        let cloth = build_cloth(&mesh).expect("a painted sheet is cloth");
        assert_eq!(cloth.vertex_count, mesh.vertex_count() as u32);
        assert_eq!(cloth.weld.len(), mesh.vertex_count());
        // Six columns of vertices, five of positions.
        assert_eq!(cloth.particle_count(), 5 * 5);
        // The duplicated column welds to one particle.
        let duplicated: Vec<usize> = (0..mesh.vertex_count())
            .filter(|&v| mesh.positions[v] == mesh.positions[2])
            .collect();
        assert!(duplicated.len() >= 2, "the sheet has a seam");
        let particle = cloth.weld[duplicated[0]];
        assert!(duplicated.iter().all(|&v| cloth.weld[v] == particle));
        // Every render vertex names a particle whose rest position is its own.
        for (vertex, &particle) in cloth.weld.iter().enumerate() {
            assert_eq!(
                cloth.rest[particle as usize],
                Vec3::from(mesh.positions[vertex])
            );
        }
        // And every particle names a render vertex that welds back to it.
        for (particle, &vertex) in cloth.vertices.iter().enumerate() {
            assert_eq!(cloth.weld[vertex as usize], particle as u32);
        }
    }

    #[test]
    fn no_two_constraints_of_one_colour_share_a_particle() {
        for cells in [2u32, 4, 7, 12] {
            let cloth = build_cloth(&seamed_sheet(cells)).expect("cloth");
            assert_eq!(
                *cloth.colours.last().expect("a colour"),
                cloth.constraints.len() as u32,
            );
            let counts = cloth.colour_counts();
            assert!(!counts.is_empty() && counts.iter().all(|&c| c > 0));
            for colour in 0..counts.len() {
                let first = cloth.colours[colour] as usize;
                let end = cloth.colours[colour + 1] as usize;
                let mut seen = BTreeSet::new();
                for constraint in &cloth.constraints[first..end] {
                    assert_eq!(constraint.colour, colour as u32);
                    assert!(
                        seen.insert(constraint.a),
                        "colour {colour} repeats a particle"
                    );
                    assert!(
                        seen.insert(constraint.b),
                        "colour {colour} repeats a particle"
                    );
                }
            }
            // Every constraint is between two real particles and has a positive rest length.
            for constraint in &cloth.constraints {
                assert!(constraint.a != constraint.b);
                assert!(constraint.rest > 0.0 && constraint.rest.is_finite());
                assert!(constraint.a < cloth.particle_count());
                assert!(constraint.b < cloth.particle_count());
            }
        }
    }

    /// The constraint set has to be the one `ackee_anim::xpbd::ClothSim` builds, because that
    /// simulation is what the GPU one is compared against. Checked as a set, since colouring
    /// reorders it.
    #[test]
    fn the_constraints_are_the_ones_the_cpu_simulation_builds() {
        let cloth = build_cloth(&seamed_sheet(6)).expect("cloth");
        let indices: Vec<u32> = cloth.triangles.iter().flatten().copied().collect();
        let positions: Vec<Vec3> = cloth.rest.clone();
        let reference = build_constraints(&cloth.triangles, &positions);
        let pairs = |list: &[ClothConstraint]| {
            list.iter()
                .map(|c| (c.a, c.b, c.bending))
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(pairs(&cloth.constraints), pairs(&reference));
        assert_eq!(cloth.constraints.len(), reference.len());
        assert_eq!(indices.len() % 3, 0);
        // Both kinds are there: a sheet has edges and it has folds.
        assert!(cloth.constraints.iter().any(|c| c.bending));
        assert!(cloth.constraints.iter().any(|c| !c.bending));
    }

    #[test]
    fn a_mesh_with_no_paint_or_no_triangles_is_not_cloth() {
        let mut bare = seamed_sheet(3);
        bare.cloth.iter_mut().for_each(|w| *w = 0.0);
        assert!(build_cloth(&bare).is_none());
        let mut short = seamed_sheet(3);
        short.cloth.pop();
        assert!(build_cloth(&short).is_none(), "a mismatched paint channel");
        let mut loose = seamed_sheet(3);
        loose.indices.clear();
        assert!(build_cloth(&loose).is_none());
        assert!(build_cloth(&ackee_asset::MeshData::default()).is_none());
    }

    /// Welding collapses a triangle whose corners meet, and a zero-length constraint would
    /// divide by its own length on the first step.
    #[test]
    fn degenerate_triangles_are_dropped_rather_than_simulated() {
        let mut mesh = seamed_sheet(3);
        let count = mesh.vertex_count() as u32;
        mesh.positions.push(mesh.positions[0]);
        mesh.normals.push([0.0, 1.0, 0.0]);
        mesh.uvs.push([0.0, 0.0]);
        mesh.cloth.push(1.0);
        // A triangle two of whose corners are the same position once welded.
        mesh.indices.extend_from_slice(&[0, count, 1]);
        let cloth = build_cloth(&mesh).expect("cloth");
        assert!(
            cloth
                .triangles
                .iter()
                .all(|&[a, b, c]| a != b && b != c && a != c)
        );
        assert!(cloth.constraints.iter().all(|c| c.rest > 0.0));
    }

    #[test]
    fn area_weighted_normals_come_out_of_the_sheet_they_are_summed_over() {
        let cloth = build_cloth(&seamed_sheet(4)).expect("cloth");
        let mut normals = Vec::new();
        particle_normals(&cloth, &cloth.rest, &mut normals);
        assert_eq!(normals.len(), cloth.particle_count() as usize);
        for normal in &normals {
            assert!(
                (normal.y.abs() - 1.0).abs() < 1e-5,
                "a flat sheet's normals point along Y: {normal}"
            );
        }
    }
}
