// trace_rays: rays traced against the ray scene the last frame built, through the very
// functions every traced pass uses -- `ray_trace` for the hit (reflections, the dynamic probes'
// rays and the shadow rays at their hits all go through it) and `ray_hit_surface` for what was
// hit. `Renderer::trace_rays` runs it, for the tests and tools that ask what a ray meets.

// Counts the candidate hits each ray gave the shader, into `candidates`.
#define RAY_COUNT_CANDIDATES
#include "common/lighting.wgsl"
#include "common/ray_scene.wgsl"

// Must match `mega_geometry::Ray`.
struct TraceRay {
    origin: vec3<f32>,
    tmin: f32,
    direction: vec3<f32>,
    tmax: f32,
};

// Must match `mega_geometry::TracedHit`.
struct TracedHit {
    t: f32,
    object: u32,
    primitive: u32,
    geometry: u32,
    position: vec3<f32>,
    // The candidate hits the trace gave the shader (`ray_candidates`).
    candidates: u32,
    normal: vec3<f32>,
    pad1: f32,
};

@group(2) @binding(0) var<storage, read> trace_rays_in: array<TraceRay>;
@group(2) @binding(1) var<storage, read_write> trace_hits: array<TracedHit>;

@compute @workgroup_size(64)
fn cs_trace(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= arrayLength(&trace_rays_in) {
        return;
    }
    let ray = trace_rays_in[id.x];
    ray_candidates = 0u;
    let hit = ray_trace(ray.origin, ray.direction, ray.tmin, ray.tmax);
    var out: TracedHit;
    out.t = -1.0;
    out.object = 0xffffffffu;
    out.primitive = 0xffffffffu;
    out.geometry = 0xffffffffu;
    if hit.hit {
        let surface = ray_hit_surface(hit, ray.direction, 0.0);
        out.t = hit.t;
        out.object = hit.object;
        out.primitive = hit.primitive;
#ifdef MEGA_GEOMETRY
        out.geometry = hit.geometry;
#endif
        out.position = surface.position;
        out.normal = surface.geometric_normal;
    }
    out.candidates = ray_candidates;
    trace_hits[id.x] = out;
}
