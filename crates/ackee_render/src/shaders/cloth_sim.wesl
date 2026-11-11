import package::common::wind_volume::{wind_volume_present, wind_volume_sample};

// Cloth on the GPU: extended position-based dynamics over a painted mesh, straight into the
// posed copy the skinning pass just wrote.
//
// The same solver `ackee_anim::xpbd::ClothSim` runs on the CPU, written against the same paper
// (Macklin, Mueller and Chentanez, "XPBD: Position-Based Simulation of Compliant Constrained
// Dynamics", 2016): compliance rather than stiffness, so a garment behaves the same whatever the
// substep count, with a distance constraint on every edge, a bending constraint across every
// interior edge, a leash back to where skinning puts the vertex, capsule collision with
// friction, and wind as an acceleration per triangle.
//
// One workgroup is one garment. That is the whole design, and it is what makes the constraint
// ordering survive the move to a GPU. XPBD converges because each correction is seen by the next
// -- Gauss--Seidel -- and a thread per constraint would instead have two threads writing one
// particle and losing one of the two corrections. So the constraints are graph-coloured at
// upload (`cloth.rs`): within a colour no two constraints share a particle, so a colour is a
// conflict-free parallel sweep, and a barrier between colours puts the sequence back. A
// workgroup is the only scope a barrier has, which is why the garment is one -- and why the
// gather, the whole solve, the normals and the scatter are a single dispatch rather than the
// seventy-odd a dispatch per sweep would have been.
//
// What this does not give is bit-for-bit agreement with the CPU: a GPU is free to fuse a
// multiply and an add, and the colours sweep the constraints in a different order from the
// index order the CPU takes. The path that has to repeat exactly is the CPU one, and the engine
// hands its positions in.

struct ClothSim {
    // Object space to world and back. The solve is in world space, because gravity, wind and the
    // ragdoll's capsules are; the arena holds object space, because that is what a draw expects.
    model: mat4x4<f32>,
    inverse_model: mat4x4<f32>,
    // xyz: gravity. w: the step this call advances by, in seconds.
    gravity: vec4<f32>,
    // xyz: the wind, in metres a second. w: how hard it pushes.
    wind: vec4<f32>,
    // what a particle keeps of its speed per second, the substeps, the iterations, the blend.
    step: vec4<f32>,
    // the collision margin, the friction, the particles, how many capsules are in the list.
    solve: vec4<f32>,
    // the stretch compliance, the bending compliance, the leash in metres, the model's scale.
    material: vec4<f32>,
    // the seed the gust is drawn from, the time it has run for, the self-collision distance and
    // the spatial hash's cell size.
    gust: vec4<f32>,
    // the render vertices, the triangles, the colours, and the flags below.
    counts: vec4<u32>,
    // where `weld`, `particle_vertex`, `colour_offsets` and `incident_offsets` start.
    offsets: vec4<u32>,
    // where `incident`, `triangles` and `paint` start, and the copy's first vertex in the arena.
    offsets2: vec4<u32>,
    // the hash's buckets, the copy's first vertex in the kept-positions buffer, and two spare.
    hash: vec4<u32>,
    // Capsules, two entries each: (a.xyz, radius) then (b.xyz, unused).
    capsules: array<vec4<f32>, 24>,
    // The wind volume's window (common/wind_volume.wgsl, Phase 53d): zero for none.
    wind_volume: vec4<f32>,
};

// Put every particle where skinning has it and forget its motion: the first frame, a teleport.
const FLAG_RESET: u32 = 1u;
const FLAG_SELF_COLLISION: u32 = 2u;

@group(0) @binding(0) var<uniform> sim: ClothSim;
// The wind round the camera (Phase 53d): with one, each triangle feels the wind where it is
// rather than the one wind at the garment's middle.
@group(0) @binding(9) var wind_volume: texture_3d<f32>;
// The geometry arena. Read for the skinned positions the solve is pinned and leashed to, and
// written at the end with the simulated ones.
@group(0) @binding(1) var<storage, read_write> vertices: array<f32>;
// The weld map, the particle table, the colour offsets, the triangle adjacency, the triangles
// and the paint, one after another at the offsets above. One buffer rather than six because a
// compute stage is promised eight storage bindings and this pass wanted nine.
@group(0) @binding(2) var<storage, read> topology: array<u32>;
// Four words a constraint: the two particles, the rest length, and whether it bends.
@group(0) @binding(3) var<storage, read> constraints: array<u32>;
@group(0) @binding(4) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> previous: array<vec4<f32>>;
// Twice used and never at once: the wind's acceleration per particle while the solve runs, and
// the rebuilt normals once it has finished.
@group(0) @binding(6) var<storage, read_write> scratch: array<vec4<f32>>;
// This frame's posed positions on their own, which is where a character's motion vectors come
// from. Cloth overwrites its own vertices there, or a fluttering cape would be smeared by the
// motion of the body it hangs on and by nothing else.
@group(0) @binding(7) var<storage, read_write> kept: array<f32>;
// The spatial hash coarse self-collision buckets particles into: one count and BUCKET slots per
// bucket. A garment without self-collision binds a single bucket and never touches it, because
// WGSL has no conditional binding and a bind group has to be something.
@group(0) @binding(8) var<storage, read_write> grid: array<atomic<u32>>;

// ARENA_VERTEX_FLOATS in geometry.rs.
const FLOATS: u32 = 14u;
const THREADS: u32 = 256u;
// Particles one bucket of the spatial hash holds. Past it the newest are dropped, which is a
// missed contact rather than a wrong one.
const BUCKET: u32 = 8u;
const BUCKET_WORDS: u32 = BUCKET + 1u;

fn paint_of(particle: u32) -> f32 {
    return bitcast<f32>(topology[sim.offsets2.z + particle]);
}

// Where skinning put this particle, in world space.
//
// Read out of the arena rather than staged into a buffer of its own: the arena still holds the
// skinned pose until the scatter at the very end, and a binding is worth more than the handful
// of multiplies this costs.
fn skinned_at(particle: u32) -> vec3<f32> {
    let vertex = topology[sim.offsets.y + particle];
    let base = (sim.offsets2.w + vertex) * FLOATS;
    let local = vec3<f32>(vertices[base], vertices[base + 1u], vertices[base + 2u]);
    return (sim.model * vec4<f32>(local, 1.0)).xyz;
}

// The same direction-preserving wobble the CPU simulation uses, so a gust does the same thing on
// both paths rather than one blowing while the other is still.
fn cloth_gust(position: vec3<f32>) -> f32 {
    let phase = position.x * 1.7 + position.y * 0.9 + position.z * 1.3;
    let offset = (sim.gust.x % 1024.0) * 0.37;
    let time = sim.gust.y;
    return 0.75 + 0.25 * sin(phase * 2.1 + time * 1.9 + offset) * cos(time * 0.7 + offset);
}

// Moves `point` out to a capsule's surface if it is inside, and says which way it went.
fn push_out(point: ptr<function, vec3<f32>>, capsule: u32, margin: f32) -> vec4<f32> {
    let a = sim.capsules[capsule * 2u];
    let b = sim.capsules[capsule * 2u + 1u];
    let axis = b.xyz - a.xyz;
    let squared = dot(axis, axis);
    var t = 0.0;
    if squared > 0.0 {
        t = clamp(dot(*point - a.xyz, axis) / squared, 0.0, 1.0);
    }
    let closest = a.xyz + axis * t;
    let offset = *point - closest;
    let away = length(offset);
    let radius = a.w + margin;
    if away >= radius {
        return vec4<f32>(0.0);
    }
    var normal = vec3<f32>(0.0, 1.0, 0.0);
    if away > 1e-6 {
        normal = offset / away;
    }
    *point = closest + normal * radius;
    return vec4<f32>(normal, 1.0);
}

// The optimized spatial hash of Teschner et al. ("Optimized Spatial Hashing for Collision
// Detection of Deformable Objects", VMV 2003): three large primes, one exclusive-or, no grid
// bounds to keep and nothing to resize when a cape blows off the end of one.
fn cell_hash(cell: vec3<i32>) -> u32 {
    let mixed = (u32(cell.x) * 73856093u) ^ (u32(cell.y) * 19349663u) ^ (u32(cell.z) * 83492791u);
    return mixed & (sim.hash.x - 1u);
}

@compute @workgroup_size(256)
fn cs_cloth(@builtin(local_invocation_index) tid: u32) {
    let particles = u32(sim.solve.z);
    let vertex_count = sim.counts.x;
    let triangles = sim.counts.y;
    let colours = sim.counts.z;
    let flags = sim.counts.w;
    let substeps = max(u32(sim.step.y), 1u);
    let iterations = max(u32(sim.step.z), 1u);
    let delta = sim.gravity.w / f32(substeps);

    // A first frame (or a teleport) with no step to take rebuilds nothing: the arena already
    // holds the skinned pose, which is what a cloth of no elapsed time looks like.
    if particles == 0u || (delta <= 0.0 && (flags & FLAG_RESET) != 0u) {
        return;
    }
    // A cloth that has been simulating and is given no time -- a paused game (Phase 32a) --
    // holds the pose it has: nothing is integrated or solved, and the copy is given the
    // simulated positions again rather than left with the skinned ones under them.
    let hold = delta <= 0.0;

    if !hold {
        // The first frame, and every teleport: the cloth is where skinning has it, at rest.
        if (flags & FLAG_RESET) != 0u {
            for (var i = tid; i < particles; i += THREADS) {
                let anchor = vec4<f32>(skinned_at(i), 0.0);
                positions[i] = anchor;
                previous[i] = anchor;
            }
        }
        workgroupBarrier();
        storageBarrier();

        // The wind, once, over the pose the frame began in -- exactly as the CPU simulation does it,
        // so a gust is the same gust on both paths. A triangle is pushed by how squarely it faces the
        // wind; a particle's mass grows with the cloth around it just as the push does, so what it
        // feels is the mean over its own triangles.
        let windy = sim.wind.w > 0.0 && dot(sim.wind.xyz, sim.wind.xyz) > 0.0;
        for (var i = tid; i < particles; i += THREADS) {
            var push = vec3<f32>(0.0);
            if windy {
                let first = topology[sim.offsets.w + i];
                let end = topology[sim.offsets.w + i + 1u];
                var count = 0u;
                for (var at = first; at < end; at += 1u) {
                    let triangle = topology[sim.offsets2.x + at] * 3u;
                    let a = positions[topology[sim.offsets2.y + triangle]].xyz;
                    let b = positions[topology[sim.offsets2.y + triangle + 1u]].xyz;
                    let c = positions[topology[sim.offsets2.y + triangle + 2u]].xyz;
                    let cross_product = cross(b - a, c - a);
                    let area = length(cross_product);
                    count += 1u;
                    if area > 1e-12 {
                        let normal = cross_product / area;
                        let centre = (a + b + c) / 3.0;
                        let strength = cloth_gust(centre);
                        var wind = sim.wind.xyz;
                        if wind_volume_present(sim.wind_volume) {
                            wind = wind_volume_sample(wind_volume, sim.wind_volume, centre).xyz;
                        }
                        push += normal * dot(normal, wind) * (strength * sim.wind.w * 3.0);
                    }
                }
                push /= f32(max(count, 1u));
            }
            scratch[i] = vec4<f32>(push, 0.0);
        }
        workgroupBarrier();
        storageBarrier();

        let keep = pow(clamp(sim.step.x, 0.0, 1.0), delta);
        let margin = sim.solve.x;
        let friction = clamp(sim.solve.y, 0.0, 1.0);
        let capsules = u32(sim.solve.w);
        let stretch_alpha = sim.material.x / (delta * delta);
        let bend_alpha = sim.material.y / (delta * delta);
        let leash = sim.material.z;
        let rest_scale = sim.material.w;
        let separation = sim.gust.z;
        let cell_size = max(sim.gust.w, 1e-4);
        let self_collision = (flags & FLAG_SELF_COLLISION) != 0u && separation > 0.0;

        for (var s = 0u; s < substeps; s += 1u) {
            // Pinned particles are wherever skinning has them and have no say in the matter; the
            // rest integrate.
            for (var i = tid; i < particles; i += THREADS) {
                let anchor = skinned_at(i);
                if paint_of(i) <= 0.0 {
                    positions[i] = vec4<f32>(anchor, 0.0);
                    previous[i] = vec4<f32>(anchor, 0.0);
                    continue;
                }
                let p = positions[i].xyz;
                let q = previous[i].xyz;
                let velocity = (p - q) / delta;
                let moved = velocity * keep + (sim.gravity.xyz + scratch[i].xyz) * delta;
                previous[i] = vec4<f32>(p, 0.0);
                positions[i] = vec4<f32>(p + moved * delta, 0.0);
            }
            workgroupBarrier();
            storageBarrier();

            for (var it = 0u; it < iterations; it += 1u) {
                // One sweep per colour, each conflict-free within itself and separated from the next
                // by a barrier: Gauss--Seidel, reordered.
                for (var colour = 0u; colour < colours; colour += 1u) {
                    let first = topology[sim.offsets.z + colour];
                    let end = topology[sim.offsets.z + colour + 1u];
                    for (var c = first + tid; c < end; c += THREADS) {
                        let at = c * 4u;
                        let a = constraints[at];
                        let b = constraints[at + 1u];
                        let rest = bitcast<f32>(constraints[at + 2u]) * rest_scale;
                        let bending = constraints[at + 3u] != 0u;
                        let wa = select(0.0, 1.0, paint_of(a) > 0.0);
                        let wb = select(0.0, 1.0, paint_of(b) > 0.0);
                        if wa + wb == 0.0 {
                            continue;
                        }
                        let offset = positions[b].xyz - positions[a].xyz;
                        let len = length(offset);
                        if len < 1e-9 {
                            continue;
                        }
                        let alpha = select(stretch_alpha, bend_alpha, bending);
                        let lambda = (len - rest) / (wa + wb + alpha);
                        let correction = offset / len * lambda;
                        positions[a] = vec4<f32>(positions[a].xyz + correction * wa, 0.0);
                        positions[b] = vec4<f32>(positions[b].xyz - correction * wb, 0.0);
                    }
                    workgroupBarrier();
                    storageBarrier();
                }
                // The leash and the capsules, per particle: what keeps a cape on a body rather than
                // pouring off it, and what keeps a painted skirt within reach of the leg it belongs
                // to.
                for (var i = tid; i < particles; i += THREADS) {
                    let weight = paint_of(i);
                    if weight <= 0.0 {
                        continue;
                    }
                    var point = positions[i].xyz;
                    let anchor = skinned_at(i);
                    let limit = weight * leash;
                    if limit < 1e30 {
                        let offset = point - anchor;
                        let strayed = length(offset);
                        if strayed > limit && strayed > 1e-9 {
                            point = anchor + offset / strayed * limit;
                        }
                    }
                    var q = previous[i].xyz;
                    for (var c = 0u; c < capsules; c += 1u) {
                        let hit = push_out(&point, c, margin);
                        if hit.w > 0.5 {
                            // Friction: take some of this substep's sliding out of the speed by
                            // moving where the particle came from rather than where it is.
                            let motion = point - q;
                            let sliding = motion - hit.xyz * dot(motion, hit.xyz);
                            q += sliding * friction;
                        }
                    }
                    previous[i] = vec4<f32>(q, 0.0);
                    positions[i] = vec4<f32>(point, 0.0);
                }
                workgroupBarrier();
                storageBarrier();
            }

            // Coarse self-collision, once a substep rather than once an iteration: it is the
            // expensive half of the solve and a skirt that stops passing through itself does not need
            // it solved to convergence. Off unless the garment asks.
            if self_collision {
                let buckets = sim.hash.x;
                for (var b = tid; b < buckets; b += THREADS) {
                    atomicStore(&grid[b * BUCKET_WORDS], 0u);
                }
                workgroupBarrier();
                storageBarrier();
                for (var i = tid; i < particles; i += THREADS) {
                    let cell = vec3<i32>(floor(positions[i].xyz / cell_size));
                    let bucket = cell_hash(cell) * BUCKET_WORDS;
                    let slot = atomicAdd(&grid[bucket], 1u);
                    if slot < BUCKET {
                        atomicStore(&grid[bucket + 1u + slot], i);
                    }
                }
                workgroupBarrier();
                storageBarrier();
                for (var i = tid; i < particles; i += THREADS) {
                    if paint_of(i) <= 0.0 {
                        continue;
                    }
                    let point = positions[i].xyz;
                    let cell = vec3<i32>(floor(point / cell_size));
                    var correction = vec3<f32>(0.0);
                    for (var dz = -1; dz <= 1; dz += 1) {
                        for (var dy = -1; dy <= 1; dy += 1) {
                            for (var dx = -1; dx <= 1; dx += 1) {
                                let bucket = cell_hash(cell + vec3<i32>(dx, dy, dz)) * BUCKET_WORDS;
                                let held = min(atomicLoad(&grid[bucket]), BUCKET);
                                for (var slot = 0u; slot < held; slot += 1u) {
                                    let other = atomicLoad(&grid[bucket + 1u + slot]);
                                    if other == i || other >= particles {
                                        continue;
                                    }
                                    let offset = point - positions[other].xyz;
                                    let away = length(offset);
                                    if away < separation && away > 1e-6 {
                                        // Each of the pair moves half the overlap, so between them
                                        // they close it.
                                        correction += offset / away * ((separation - away) * 0.5);
                                    }
                                }
                            }
                        }
                    }
                    positions[i] = vec4<f32>(point + correction, 0.0);
                }
                workgroupBarrier();
                storageBarrier();
            }
        }
    }

    // Normals from the simulated positions. The cross product of two edges is twice the
    // triangle's area times its normal, so summing the unnormalized crosses is the area
    // weighting and the normalize at the end is the whole of it.
    for (var i = tid; i < particles; i += THREADS) {
        let first = topology[sim.offsets.w + i];
        let end = topology[sim.offsets.w + i + 1u];
        var sum = vec3<f32>(0.0);
        for (var at = first; at < end; at += 1u) {
            let triangle = topology[sim.offsets2.x + at] * 3u;
            let a = positions[topology[sim.offsets2.y + triangle]].xyz;
            let b = positions[topology[sim.offsets2.y + triangle + 1u]].xyz;
            let c = positions[topology[sim.offsets2.y + triangle + 2u]].xyz;
            sum += cross(b - a, c - a);
        }
        let length_of = length(sum);
        // A particle whose triangles cancel (a fold pinched flat) keeps whatever the skin gave
        // it rather than taking a normal of nothing.
        scratch[i] = vec4<f32>(select(vec3<f32>(0.0), sum / length_of, length_of > 1e-12), 0.0);
    }
    workgroupBarrier();
    storageBarrier();

    // Into the copy. Every render vertex of a welded particle takes the same position and the
    // same normal, which is exactly why the seam cannot open.
    let blend = clamp(sim.step.w, 0.0, 1.0);
    // A normal is carried by the inverse transpose, and the matrix taking world to object is
    // `inverse_model`, whose inverse transpose is the transpose of `model`.
    let normal_matrix = transpose(mat3x3<f32>(
        sim.model[0].xyz,
        sim.model[1].xyz,
        sim.model[2].xyz,
    ));
    for (var v = tid; v < vertex_count; v += THREADS) {
        let particle = topology[sim.offsets.x + v];
        if particle >= particles {
            continue;
        }
        let base = (sim.offsets2.w + v) * FLOATS;
        let skin = vec3<f32>(vertices[base], vertices[base + 1u], vertices[base + 2u]);
        var simulated = positions[particle].xyz;
        // A capsule that has swallowed a garment, or a step nobody bounded, would otherwise
        // write an infinity that every later frame reads back. It draws skinned instead, which
        // is a stiff cape rather than a cape across the screen.
        if !(all(simulated == simulated) && all(abs(simulated) < vec3<f32>(1e6))) {
            simulated = (sim.model * vec4<f32>(skin, 1.0)).xyz;
        }
        let local = (sim.inverse_model * vec4<f32>(simulated, 1.0)).xyz;
        let moved = mix(skin, local, blend);
        vertices[base] = moved.x;
        vertices[base + 1u] = moved.y;
        vertices[base + 2u] = moved.z;

        let simulated_normal = normal_matrix * scratch[particle].xyz;
        if dot(simulated_normal, simulated_normal) > 1e-12 {
            let skinned_normal = vec3<f32>(
                vertices[base + 3u],
                vertices[base + 4u],
                vertices[base + 5u],
            );
            // Kept at the length skinning left it: everything downstream normalizes after
            // interpolating, and a cloth whose normals were a different length from a skin's
            // would be a difference between the two paths for nothing.
            let skin_length = length(skinned_normal);
            var blended = normalize(simulated_normal);
            if skin_length > 1e-12 {
                blended = normalize(mix(skinned_normal / skin_length, blended, blend))
                    * skin_length;
            }
            let normal = blended;
            vertices[base + 3u] = normal.x;
            vertices[base + 4u] = normal.y;
            vertices[base + 5u] = normal.z;
            // The tangent follows the normal rather than being rebuilt: the UVs did not move, so
            // the direction the texture runs in is the one skinning gave it with whatever the
            // new normal took out of it.
            let unit = normalize(normal);
            let tangent = vec3<f32>(
                vertices[base + 8u],
                vertices[base + 9u],
                vertices[base + 10u],
            );
            let flattened = tangent - unit * dot(tangent, unit);
            if dot(flattened, flattened) > 1e-12 {
                vertices[base + 8u] = flattened.x;
                vertices[base + 9u] = flattened.y;
                vertices[base + 10u] = flattened.z;
            }
        }

        // And into the positions the pre-pass reads next frame for the motion vectors.
        let at = (sim.hash.y + v) * 3u;
        kept[at] = moved.x;
        kept[at + 1u] = moved.y;
        kept[at + 2u] = moved.z;
    }
}
