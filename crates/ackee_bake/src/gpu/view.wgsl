
// ---- The reference view (Phase 48b) ---------------------------------------------------------
//
// The same paths through the same scene, from a camera instead of a probe: one invocation a
// pixel traces one path through a jittered point of the pixel and adds what it brings back to
// the pixel's sum. Calling it again adds another sample a pixel, so the image converges as long
// as nothing moves. Its random numbers are its own, not the CPU's: what it is compared with is
// the converged answer, not a path-for-path copy.

struct View {
    origin: vec3<f32>,
    width: u32,
    // Scaled by the half-extent of the image plane at distance one, so a pixel's direction is
    // forward + right * x + up * y for x and y in -1..1.
    right: vec3<f32>,
    height: u32,
    up: vec3<f32>,
    frame: u32,
    forward: vec3<f32>,
    seed: u32,
}

@group(1) @binding(0) var<uniform> view: View;
// Per pixel: the radiance summed over its samples, and how many in w.
@group(1) @binding(1) var<storage, read_write> accum: array<vec4<f32>>;

@compute @workgroup_size(64)
fn view_pass(
    @builtin(global_invocation_id) id: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let pixel = id.x + id.y * groups.x * 64u;
    if pixel >= view.width * view.height {
        return;
    }
    let x = pixel % view.width;
    let y = pixel / view.width;
    var rng = Rng(vec2<u32>(pixel * 0x9e3779b9u ^ view.seed, view.frame * 0x85ebca6bu + 1u), 0u);
    let jx = next_f32(&rng);
    let jy = next_f32(&rng);
    let px = (f32(x) + jx) / f32(view.width) * 2.0 - 1.0;
    let py = 1.0 - (f32(y) + jy) / f32(view.height) * 2.0;
    var direction = normalize(view.forward + view.right * px + view.up * py);
    var origin = view.origin;
    var radiance = vec3<f32>(0.0);
    var throughput = vec3<f32>(1.0);
    for (var depth = 0u; depth <= params.bounces; depth = depth + 1u) {
        let hit = closest(origin, direction);
        if hit.triangle == NONE {
            radiance = radiance + throughput * sky_radiance(direction);
            break;
        }
        let t = triangles[hit.triangle];
        let m = material(t.material);
        var normal = t.normal;
        let front = dot3(normal, direction) < 0.0;
        if !front {
            if !m.double_sided {
                break;
            }
            normal = -normal;
        }
        let position = origin + direction * hit.distance + normal * SURFACE_OFFSET;
        radiance = radiance + throughput * m.emissive;
        if all(m.albedo == vec3<f32>(0.0)) {
            break;
        }
        radiance = radiance + throughput * m.albedo * direct_light(position, normal) / PI;
        if depth == params.bounces {
            break;
        }
        throughput = throughput * m.albedo;
        origin = position;
        let a = next_f32(&rng);
        let b = next_f32(&rng);
        direction = cosine_hemisphere(normal, a, b);
    }
    accum[pixel] = accum[pixel] + vec4<f32>(radiance, 1.0);
}
