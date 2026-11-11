import package::common::wind_volume::{wind_volume_present, wind_volume_sample};

// Hair physics on the GPU: extended position-based dynamics over the guide strands.
//
// The same solver `ackee_anim::xpbd::StrandSim` runs on the CPU, written against the same
// paper (Macklin, Mueller and Chentanez, "XPBD: Position-Based Simulation of Compliant
// Constrained Dynamics", 2016): compliance rather than stiffness, so a strand behaves the same
// whatever the substep count, with a distance constraint on every segment, a second one across
// every other point that stops a strand folding onto itself, a pull back towards the shape it
// was groomed in, and capsule collision with friction.
//
// One invocation is one strand. Strands do not touch each other, so a thread owning a whole
// strand solves its constraints in exactly the order the CPU loop does -- which is what keeps
// the two simulations in the same place rather than merely both stable. What it does not give
// is bit-for-bit agreement: a GPU is free to fuse a multiply and an add where the CPU did not.
// The path that has to repeat exactly is the CPU one, and the engine hands its points in.

struct HairSim {
    root: mat4x4<f32>,
    // xyz: gravity. w: the step this call advances by, in seconds.
    gravity: vec4<f32>,
    // xyz: the wind, in metres a second. w: how hard it pulls.
    wind: vec4<f32>,
    // what a point keeps of its speed per second, the substeps, the iterations, the shape pull.
    step: vec4<f32>,
    // the collision margin, the friction, the guides, how many capsules are in the list.
    solve: vec4<f32>,
    // the seed the gust is drawn from, the time it has run for, and two spare.
    gust: vec4<f32>,
    // Capsules, two entries each: (a.xyz, radius) then (b.xyz, unused).
    capsules: array<vec4<f32>, 16>,
    // The wind volume's window (common/wind_volume.wgsl, Phase 53d): zero for none.
    wind_volume: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sim: HairSim;
@group(0) @binding(1) var<storage, read> rest: array<vec4<f32>>;
@group(0) @binding(2) var<storage, read_write> positions: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> previous: array<vec4<f32>>;
// The wind round the camera (Phase 53d): with one, each point feels the wind where it is.
@group(0) @binding(4) var wind_volume: texture_3d<f32>;

const HAIR_POINTS: u32 = 8u;

// The same direction-preserving wobble the CPU simulation uses, so a gust does the same thing
// on both paths rather than one blowing while the other is still.
fn hair_gust(position: vec3<f32>) -> f32 {
    let phase = position.x * 1.7 + position.y * 0.9 + position.z * 1.3;
    let offset = (sim.gust.x % 1024.0) * 0.37;
    let time = sim.gust.y;
    return 0.75 + 0.25 * sin(phase * 2.1 + time * 1.9 + offset) * cos(time * 0.7 + offset);
}

// Moves `point` out to a capsule's surface if it is inside, and says which way it went.
fn hair_push_out(point: ptr<function, vec3<f32>>, capsule: u32, margin: f32) -> vec4<f32> {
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
    let distance = length(offset);
    let radius = a.w + margin;
    if distance >= radius {
        return vec4<f32>(0.0);
    }
    var normal = vec3<f32>(0.0, 1.0, 0.0);
    if distance > 1e-6 {
        normal = offset / distance;
    }
    *point = closest + normal * radius;
    return vec4<f32>(normal, 1.0);
}

@compute @workgroup_size(64)
fn cs_simulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let guides = u32(sim.solve.z);
    if id.x >= guides {
        return;
    }
    let first = id.x * HAIR_POINTS;
    var p: array<vec3<f32>, 8>;
    var q: array<vec3<f32>, 8>;
    var groomed: array<vec3<f32>, 8>;
    for (var i = 0u; i < HAIR_POINTS; i += 1u) {
        p[i] = positions[first + i].xyz;
        q[i] = previous[first + i].xyz;
        groomed[i] = (sim.root * vec4<f32>(rest[first + i].xyz, 1.0)).xyz;
    }
    // The rest lengths come from the groom rather than from a table, which is the same thing
    // and one fewer buffer: the root transform is rigid, so it does not change a length.
    var segment: array<f32, 8>;
    var across: array<f32, 8>;
    for (var i = 0u; i + 1u < HAIR_POINTS; i += 1u) {
        segment[i] = distance(rest[first + i].xyz, rest[first + i + 1u].xyz);
    }
    for (var i = 0u; i + 2u < HAIR_POINTS; i += 1u) {
        across[i] = distance(rest[first + i].xyz, rest[first + i + 2u].xyz);
    }

    let substeps = max(u32(sim.step.y), 1u);
    let iterations = max(u32(sim.step.z), 1u);
    let delta = sim.gravity.w / f32(substeps);
    if delta <= 0.0 {
        return;
    }
    let keep = pow(clamp(sim.step.x, 0.0, 1.0), delta);
    // The shape pull is given per tick at sixty hertz and applied once per iteration, so it is
    // spread over them: a groom is as stiff whatever the iteration count.
    let pull = 1.0 - pow(1.0 - clamp(sim.step.w, 0.0, 1.0), delta * 60.0 / f32(iterations));
    let margin = sim.solve.x;
    let friction = clamp(sim.solve.y, 0.0, 1.0);
    let capsules = u32(sim.solve.w);
    // Every other point is held by a little compliance rather than rigidly: a strand that
    // cannot bend at all is a wire.
    let bend_alpha = 1e-5 / (delta * delta);

    for (var s = 0u; s < substeps; s += 1u) {
        // The root is where the scalp is, and has no say in the matter.
        p[0] = groomed[0];
        q[0] = groomed[0];
        for (var i = 1u; i < HAIR_POINTS; i += 1u) {
            let velocity = (p[i] - q[i]) / delta;
            // A fibre has no face to catch the wind with, so what it feels is drag towards the
            // wind's own speed rather than a push along it.
            var wind = sim.wind.xyz;
            if wind_volume_present(sim.wind_volume) {
                wind = wind_volume_sample(wind_volume, sim.wind_volume, p[i]).xyz;
            }
            let drag = (wind * hair_gust(p[i]) - velocity) * (sim.wind.w * 2.0);
            let moved = velocity * keep + (sim.gravity.xyz + drag) * delta;
            q[i] = p[i];
            p[i] = p[i] + moved * delta;
        }
        for (var it = 0u; it < iterations; it += 1u) {
            for (var i = 0u; i + 1u < HAIR_POINTS; i += 1u) {
                // The root's inverse mass is zero, so the whole correction goes to the point
                // below it.
                let wa = select(1.0, 0.0, i == 0u);
                let delta_p = p[i + 1u] - p[i];
                let len = length(delta_p);
                if len > 1e-9 {
                    let lambda = (len - segment[i]) / (wa + 1.0);
                    let correction = delta_p / len * lambda;
                    p[i] = p[i] + correction * wa;
                    p[i + 1u] = p[i + 1u] - correction;
                }
            }
            for (var i = 0u; i + 2u < HAIR_POINTS; i += 1u) {
                let wa = select(1.0, 0.0, i == 0u);
                let delta_p = p[i + 2u] - p[i];
                let len = length(delta_p);
                if len > 1e-9 {
                    let lambda = (len - across[i]) / (wa + 1.0 + bend_alpha);
                    let correction = delta_p / len * lambda;
                    p[i] = p[i] + correction * wa;
                    p[i + 2u] = p[i + 2u] - correction;
                }
            }
            for (var i = 1u; i < HAIR_POINTS; i += 1u) {
                var point = p[i] + (groomed[i] - p[i]) * pull;
                for (var c = 0u; c < capsules; c += 1u) {
                    let hit = hair_push_out(&point, c, margin);
                    if hit.w > 0.5 {
                        // Friction: take some of this substep's sliding out of the speed by
                        // moving where the point came from rather than where it is.
                        let motion = point - q[i];
                        let sliding = motion - hit.xyz * dot(motion, hit.xyz);
                        q[i] = q[i] + sliding * friction;
                    }
                }
                p[i] = point;
            }
        }
    }
    for (var i = 0u; i < HAIR_POINTS; i += 1u) {
        // A capsule that has swallowed a strand, or a step nobody bounded, would otherwise
        // write an infinity that every later frame reads back. It holds its groomed shape
        // instead, which is a stiff strand rather than a strand across the screen.
        let finite = all(p[i] == p[i]) && all(abs(p[i]) < vec3<f32>(1e6));
        positions[first + i] = vec4<f32>(select(groomed[i], p[i], finite), 0.0);
        previous[first + i] = vec4<f32>(select(groomed[i], q[i], finite), 0.0);
    }
}
