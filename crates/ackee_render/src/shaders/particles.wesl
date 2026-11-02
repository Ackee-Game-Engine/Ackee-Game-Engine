import package::common::depth::unpack_depth;
import package::common::wind_volume::{wind_volume_present, wind_volume_sample};

// Particle simulation (Full tier): places, sizes and fades every live particle into the
// instance buffer the billboard pipeline draws. A particle's position follows from its birth
// state and its age, the same way `ParticleEmitter::motion` computes it on the CPU for the
// Downlevel tier. A particle that has gone behind the frame's depth is recorded as a hit, which
// the CPU reads back and bounces, sticks or kills the particle by (Phase 41c).

struct ParticleState {
    // xyz: where the particle was born, w: its age in seconds
    position_age: vec4<f32>,
    // xyz: the speed it left with, w: its lifetime in seconds
    velocity_lifetime: vec4<f32>,
    // xyz: the velocity the wind gives it, read when it was born and carried for the whole of
    // its life (ParticlesDesc::wind is already folded into it); w: its turn at birth, radians
    wind: vec4<f32>,
    // x: which emitter it belongs to; y: 1 when position_age.xyz is already where it is (a
    // particle stepped on the CPU, Phase 41a); z: its number in its emitter (Phase 41c)
    emitter: vec4<u32>,
};

// A particle that met the depth (`ParticleDepthHit` once read back): where on the surface, its
// number, the surface's normal facing the camera, its age then, and its emitter.
struct DepthHit {
    point: vec3<f32>,
    id: u32,
    normal: vec3<f32>,
    age: f32,
    emitter: u32,
    pad0: u32,
    pad1: u32,
    pad2: u32,
};

struct DepthHits {
    count: atomic<u32>,
    capacity: u32,
    pad0: u32,
    pad1: u32,
    records: array<DepthHit>,
};

struct EmitterParams {
    // xyz: gravity, w: drag
    gravity_drag: vec4<f32>,
    // x: size at birth, y: size at death
    size: vec4<f32>,
    color_start: vec4<f32>,
    color_end: vec4<f32>,
    // x: where its baked curves start in `curves`, or NO_CURVES
    curves: vec4<u32>,
    // x: the sheet's columns * 256 + rows, y: frames (negative when looping), z: frames a
    // second, w: 1 to crossfade; all 0 without a flipbook (Phase 41b)
    flipbook: vec4<f32>,
    // x: the soft fade's depth in metres; y, z: the depth collision's response and bounce
    // (Phase 41c); w: seconds of velocity a billboard stretches along (Phase 41d)
    look: vec4<f32>,
};

struct Instance {
    center: vec3<f32>,
    size: f32,
    color: vec4<f32>,
    // radians
    rotation: f32,
    // whole part the frame, fraction the crossfade to the next
    frame: f32,
    sheet: vec2<f32>,
    soft: f32,
    // metres behind the particle its billboard stretches (Phase 41d), as three floats: a
    // vec3<f32> is aligned to 16 bytes, which would put it at byte 64 and make an instance 80
    // bytes, where `ParticleInstance` and the billboard pipeline have it at byte 52 of 64
    stretch: array<f32, 3>,
};

const NO_CURVES: u32 = 0xffffffffu;
const CURVE_SAMPLES: u32 = 64u;

@group(0) @binding(0) var<storage, read> states: array<ParticleState>;
@group(0) @binding(1) var<storage, read> emitters: array<EmitterParams>;
@group(0) @binding(2) var<storage, read_write> instances: array<Instance>;
// x: live particles
@group(0) @binding(3) var<uniform> counts: vec4<u32>;
// The emitters' baked curves (Phase 41a): per emitter, 64 colour samples and then 64 samples of
// (size, degrees of turn added since birth). Read as `particles.rs`'s `sample_table` reads them.
@group(0) @binding(4) var<storage, read> curves: array<vec4<f32>>;
// The pre-pass's depth and the camera, for depth collision (Phase 41c).
@group(0) @binding(5) var scene_depth: texture_2d<f32>;

struct Camera {
    view_proj: mat4x4<f32>,
    inverse_view_proj: mat4x4<f32>,
    // x, y: the depth's size in texels; z: 1 when it is bound this frame
    depth: vec4<f32>,
    // The wind volume's window (common/wind_volume.wgsl, Phase 53d): zero for none.
    wind_volume: vec4<f32>,
};
@group(0) @binding(6) var<uniform> camera: Camera;
// The frame's depth hits (Phase 41c), read back by the CPU.
@group(0) @binding(7) var<storage, read_write> hits: DepthHits;
// The wind round the camera (Phase 53d).
@group(0) @binding(8) var wind_volume: texture_3d<f32>;
// How long a particle takes to answer a change in the wind, seconds: what bounds how far a
// change since its birth moves it.
const WIND_RESPONSE_SECONDS: f32 = 1.5;

// The world point at the centre of texel `pixel` of the scene depth, which holds `depth`.
fn world_at(pixel: vec2<i32>, depth: f32) -> vec3<f32> {
    let uv = (vec2<f32>(pixel) + 0.5) / camera.depth.xy;
    let ndc = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth, 1.0);
    let world = camera.inverse_view_proj * ndc;
    return world.xyz / world.w;
}

fn depth_at(pixel: vec2<i32>) -> f32 {
    let size = vec2<i32>(camera.depth.xy);
    let clamped = clamp(pixel, vec2<i32>(0), size - vec2<i32>(1));
    return unpack_depth(textureLoad(scene_depth, clamped, 0));
}

// What the frame's depth makes of a particle (Phase 41c): where it is drawn (xyz, alpha in w),
// and where it met a surface and the surface's normal when it did.
struct DepthCollision {
    drawn: vec4<f32>,
    hit: bool,
    surface: vec3<f32>,
    normal: vec3<f32>,
};

// Where a particle at `position` is drawn once the frame's depth has had its say (Phase 41c):
// in front of the surface it is as it was; behind it, by less than a metre, it is bounced back
// off it (mode 1), stuck to it (2) or hidden (3, alpha 0 in `w`), and recorded as a hit. The
// CPU reads the hits back and does the same to the particle itself, a frame or two later; until
// then the drawing does it.
fn collide_with_depth(position: vec3<f32>, mode: f32, bounce: f32) -> DepthCollision {
    var out: DepthCollision;
    out.drawn = vec4<f32>(position, 1.0);
    out.hit = false;
    if mode < 0.5 || camera.depth.z < 0.5 {
        return out;
    }
    let clip = camera.view_proj * vec4<f32>(position, 1.0);
    if clip.w <= 0.0 {
        return out;
    }
    let ndc = clip.xyz / clip.w;
    if any(abs(ndc.xy) > vec2<f32>(1.0)) {
        return out;
    }
    let pixel = vec2<i32>((vec2<f32>(ndc.x, -ndc.y) * 0.5 + 0.5) * camera.depth.xy);
    let depth = depth_at(pixel);
    if depth >= 1.0 || ndc.z <= depth {
        return out;
    }
    let surface = world_at(pixel, depth);
    if distance(surface, position) > 1.0 {
        return out;
    }
    // The surface's normal from its neighbours, turned to face the camera.
    let right = world_at(pixel + vec2<i32>(1, 0), depth_at(pixel + vec2<i32>(1, 0)));
    let down = world_at(pixel + vec2<i32>(0, 1), depth_at(pixel + vec2<i32>(0, 1)));
    var normal = normalize(cross(right - surface, down - surface));
    let eye = camera.inverse_view_proj * vec4<f32>(ndc.xy, 0.0, 1.0);
    if dot(normal, eye.xyz / eye.w - surface) < 0.0 {
        normal = -normal;
    }
    out.hit = true;
    out.surface = surface;
    out.normal = normal;
    if mode < 1.5 {
        let depth_in = dot(position - surface, normal);
        out.drawn = vec4<f32>(position - normal * depth_in * (1.0 + bounce), 1.0);
    } else if mode < 2.5 {
        out.drawn = vec4<f32>(surface + normal * 0.01, 1.0);
    } else {
        out.drawn = vec4<f32>(position, 0.0);
    }
    return out;
}

fn sample_curve(first: u32, t: f32) -> vec4<f32> {
    let x = clamp(t, 0.0, 1.0) * f32(CURVE_SAMPLES - 1u);
    let i = min(u32(floor(x)), CURVE_SAMPLES - 2u);
    let f = x - f32(i);
    let a = curves[first + i];
    let b = curves[first + i + 1u];
    return a + (b - a) * f;
}

// How far a particle born with `velocity` has travelled after `age` seconds. `wind` is the
// constant velocity the wind gives it, which neither gravity nor drag bends: a straight drift
// downwind of `wind * age` on top of the rest.
fn offset(velocity: vec3<f32>, gravity: vec3<f32>, drag: f32, wind: vec3<f32>, age: f32)
    -> vec3<f32> {
    let drift = wind * age;
    if drag <= 1e-4 {
        return velocity * age + gravity * (0.5 * age * age) + drift;
    }
    let terminal = gravity / drag;
    let decay = exp(-drag * age);
    return terminal * age + (velocity - terminal) * ((1.0 - decay) / drag) + drift;
}

// How fast a particle born with `velocity` is going after `age` seconds: what `offset` is the
// distance of, as `ParticleEmitter::motion` has it.
fn velocity_at(velocity: vec3<f32>, gravity: vec3<f32>, drag: f32, wind: vec3<f32>, age: f32)
    -> vec3<f32> {
    if drag <= 1e-4 {
        return velocity + gravity * age + wind;
    }
    let terminal = gravity / drag;
    return terminal + (velocity - terminal) * exp(-drag * age) + wind;
}

@compute @workgroup_size(64)
fn cs_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    let index = id.x;
    if index >= counts.x {
        return;
    }
    let state = states[index];
    let emitter = emitters[state.emitter.x];
    let age = state.position_age.w;
    let lifetime = state.velocity_lifetime.w;
    let t = clamp(age / lifetime, 0.0, 1.0);
    var position = state.position_age.xyz;
    var velocity = state.velocity_lifetime.xyz;
    if state.emitter.y == 0u {
        velocity = velocity_at(
            state.velocity_lifetime.xyz,
            emitter.gravity_drag.xyz,
            emitter.gravity_drag.w,
            state.wind.xyz,
            age,
        );
        position += offset(
            state.velocity_lifetime.xyz,
            emitter.gravity_drag.xyz,
            emitter.gravity_drag.w,
            state.wind.xyz,
            age,
        );
        // The wind where it is now rather than only where it was born (Phase 53d): what the
        // air there does that the air at its birth did not, for as long as it takes a
        // particle to answer, times how much this emitter's particles follow the wind.
        if wind_volume_present(camera.wind_volume) && emitter.size.z > 0.0 {
            let here = wind_volume_sample(wind_volume, camera.wind_volume, position).xyz;
            let born = wind_volume_sample(wind_volume, camera.wind_volume, state.position_age.xyz).xyz;
            let change = (here - born) * emitter.size.z;
            position += change * min(age, WIND_RESPONSE_SECONDS);
            velocity += change;
        }
    }
    let collision = collide_with_depth(position, emitter.look.y, emitter.look.z);
    let collided = collision.drawn;
    if collision.hit {
        let slot = atomicAdd(&hits.count, 1u);
        if slot < hits.capacity {
            hits.records[slot] = DepthHit(
                collision.surface,
                state.emitter.z,
                collision.normal,
                age,
                state.emitter.x,
                0u,
                0u,
                0u,
            );
        }
    }
    var instance: Instance;
    instance.center = collided.xyz;
    if emitter.curves.x == NO_CURVES {
        instance.size = mix(emitter.size.x, emitter.size.y, t);
        instance.color = mix(emitter.color_start, emitter.color_end, t);
        instance.rotation = state.wind.w;
    } else {
        let size_turn = sample_curve(emitter.curves.x + CURVE_SAMPLES, t);
        instance.size = size_turn.x;
        instance.color = sample_curve(emitter.curves.x, t);
        instance.rotation = state.wind.w + radians(size_turn.y);
    }
    // The flipbook's frame, as `FlipbookDesc::frame` works it out.
    instance.frame = 0.0;
    instance.sheet = vec2<f32>(0.0);
    if emitter.flipbook.x > 0.0 {
        let n = abs(emitter.flipbook.y);
        var frame: f32;
        if emitter.flipbook.z > 0.0 {
            let x = age * emitter.flipbook.z;
            frame = x - n * floor(x / n);
        } else {
            frame = min(t * n, n - 1.0);
        }
        if emitter.flipbook.w == 0.0 {
            frame = floor(frame);
        }
        instance.frame = frame;
        instance.sheet = emitter.flipbook.xy;
    }
    instance.soft = emitter.look.x;
    instance.color.a *= collided.w;
    let stretch = velocity * emitter.look.w;
    instance.stretch = array<f32, 3>(stretch.x, stretch.y, stretch.z);
    instances[index] = instance;
}
