// Particle simulation (Full tier): places, sizes and fades every live particle into the
// instance buffer the billboard pipeline draws. A particle's position follows from its birth
// state and its age, the same way `ParticleEmitter::motion` computes it on the CPU for the
// Downlevel tier.

struct ParticleState {
    // xyz: where the particle was born, w: its age in seconds
    position_age: vec4<f32>,
    // xyz: the speed it left with, w: its lifetime in seconds
    velocity_lifetime: vec4<f32>,
    // xyz: the velocity the wind gives it, read when it was born and carried for the whole of
    // its life (ParticlesDesc::wind is already folded into it)
    wind: vec4<f32>,
    // x: which emitter it belongs to
    emitter: vec4<u32>,
};

struct EmitterParams {
    // xyz: gravity, w: drag
    gravity_drag: vec4<f32>,
    // x: size at birth, y: size at death
    size: vec4<f32>,
    color_start: vec4<f32>,
    color_end: vec4<f32>,
};

struct Instance {
    center: vec3<f32>,
    size: f32,
    color: vec4<f32>,
};

@group(0) @binding(0) var<storage, read> states: array<ParticleState>;
@group(0) @binding(1) var<storage, read> emitters: array<EmitterParams>;
@group(0) @binding(2) var<storage, read_write> instances: array<Instance>;
// x: live particles
@group(0) @binding(3) var<uniform> counts: vec4<u32>;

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
    let position = state.position_age.xyz
        + offset(
            state.velocity_lifetime.xyz,
            emitter.gravity_drag.xyz,
            emitter.gravity_drag.w,
            state.wind.xyz,
            age,
        );
    var instance: Instance;
    instance.center = position;
    instance.size = mix(emitter.size.x, emitter.size.y, t);
    instance.color = mix(emitter.color_start, emitter.color_end, t);
    instances[index] = instance;
}
