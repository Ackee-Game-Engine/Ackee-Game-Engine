// The material graph library (Phase 74, ackee_material): the fixed interfaces a generated
// material graph fills, and the helpers its nodes call. Every module a graph is compiled into
// starts with this file, then the generated code.
//
// The pass that runs a graph provides the rest -- its prelude -- before this file:
//   material_sampler and the material's ten slot textures (base_color_texture, normal_texture,
//   metallic_roughness_texture, occlusion_texture, emissive_texture, clearcoat_texture,
//   sheen_texture, and on the Full tier layer_texture, height_texture, detail_normal_texture);
//   gm_sample(t, map, uv, uv1)   a map sampled as a template samples it (its UV set, its
//                                texture transform, the mesh UV's derivatives);
//   gm_sample_at(t, uv)          a texture at a coordinate of the graph's own;
//   gm_param(i), gm_global(i)    the material's parameters and Phase 19's globals;
//   gm_scene_color(c, offset), gm_depth_fade(c, distance), gm_wetness(c).
// The renderer's prelude is in common/material_graph_prelude.wgsl; the tests' is
// ackee_material's harness.

// What the point being shaded is.
struct GraphContext {
    uv: vec2<f32>,
    uv1: vec2<f32>,
    world_position: vec3<f32>,
    // The geometry's normal in world space, facing the eye on a back face.
    geometry_normal: vec3<f32>,
    // Unit direction from the point to the camera.
    to_eye: vec3<f32>,
    // `to_eye` in the surface's tangent frame (x along the tangent, z along the normal).
    view_tangent: vec3<f32>,
    camera_position: vec3<f32>,
    // 0 to 1 from the top left.
    screen_uv: vec2<f32>,
    // Metres in front of the camera.
    view_depth: f32,
    // The game's time in seconds.
    time: f32,
    vertex_color: vec4<f32>,
    // Mesh paint's blend weights (Phase 78), zero where nothing was painted.
    paint: vec4<f32>,
    clip_position: vec4<f32>,
};

// The surface interface (74a): what a surface graph says the surface is at a point. The engine
// lights it -- `shade_lit` in forward, the G-buffer in deferred -- and nothing in it is a
// lighting model of its own.
struct SurfaceInputs {
    base_color: vec3<f32>,
    metallic: f32,
    roughness: f32,
    // Tangent space: x along the tangent, y the bitangent, z the geometry normal.
    normal: vec3<f32>,
    occlusion: f32,
    emissive: vec3<f32>,
    opacity: f32,
    opacity_mask: f32,
    subsurface_color: vec3<f32>,
    clear_coat: f32,
    clear_coat_roughness: f32,
    anisotropy: f32,
    // Metres in world space, at most MAX_WORLD_OFFSET long.
    world_position_offset: vec3<f32>,
};

// A decal graph's: what it paints onto the surface in its box, before the surface is lit.
struct DecalInputs {
    base_color: vec3<f32>,
    opacity: f32,
    normal: vec3<f32>,
    roughness: f32,
    metallic: f32,
    emissive: vec3<f32>,
};

fn gm_lerp1(a: f32, b: f32, t: f32) -> f32 {
    return a + (b - a) * t;
}

// A hash of an integer lattice point in 0 to 1: integer arithmetic, so every GPU and the CPU
// agree on it to the bit.
fn gm_hash(p: vec3<i32>) -> f32 {
    var h = (bitcast<u32>(p.x) * 73856093u) ^ (bitcast<u32>(p.y) * 19349663u) ^ (bitcast<u32>(p.z) * 83492791u);
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 0xffffffu) / 16777215.0;
}

// Value noise: the lattice's hashes, blended by a smooth curve.
fn gm_value_noise(p: vec3<f32>) -> f32 {
    let cell = floor(p);
    let f = p - cell;
    let u = f * f * (3.0 - 2.0 * f);
    let c = vec3<i32>(cell);
    let x00 = gm_lerp1(gm_hash(c), gm_hash(c + vec3<i32>(1, 0, 0)), u.x);
    let x10 = gm_lerp1(gm_hash(c + vec3<i32>(0, 1, 0)), gm_hash(c + vec3<i32>(1, 1, 0)), u.x);
    let x01 = gm_lerp1(gm_hash(c + vec3<i32>(0, 0, 1)), gm_hash(c + vec3<i32>(1, 0, 1)), u.x);
    let x11 = gm_lerp1(gm_hash(c + vec3<i32>(0, 1, 1)), gm_hash(c + vec3<i32>(1, 1, 1)), u.x);
    return gm_lerp1(gm_lerp1(x00, x10, u.y), gm_lerp1(x01, x11, u.y), u.z);
}

// Octaves of value noise, each twice the frequency and half the weight, in 0 to 1.
fn gm_noise(p: vec3<f32>, octaves: u32) -> f32 {
    var sum = 0.0;
    var weight = 0.5;
    var total = 0.0;
    var frequency = 1.0;
    for (var o = 0u; o < octaves; o++) {
        sum += gm_value_noise(p * frequency) * weight;
        total += weight;
        weight *= 0.5;
        frequency *= 2.0;
    }
    return sum / total;
}

// A texture projected along the three world axes, blended by how much the normal faces each.
fn gm_triplanar(t: texture_2d<f32>, p: vec3<f32>, n: vec3<f32>, scale: f32, sharpness: f32) -> vec4<f32> {
    let raised = pow(abs(n), vec3<f32>(sharpness));
    let w = raised / max(raised.x + raised.y + raised.z, 1e-5);
    let q = p * scale;
    return gm_sample_at(t, q.zy) * w.x + gm_sample_at(t, q.xz) * w.y + gm_sample_at(t, q.xy) * w.z;
}

// A texture projected straight down onto the world's XZ plane.
fn gm_world_aligned(t: texture_2d<f32>, p: vec3<f32>, scale: f32) -> vec4<f32> {
    return gm_sample_at(t, p.xz * scale);
}

// Parallax occlusion mapping over a height map in red: `parallax_uv` (common/material.wgsl)
// with the texture and the depth as arguments, step for step, so a template's parallax turned
// into a graph lands on the same texel.
fn gm_parallax(t: texture_2d<f32>, uv: vec2<f32>, view_tangent: vec3<f32>, scale: f32) -> vec2<f32> {
    if scale <= 0.0 {
        return uv;
    }
    let steepness = clamp(abs(view_tangent.z), 0.05, 1.0);
    let steps = mix(32.0, 8.0, steepness);
    let step_depth = 1.0 / steps;
    let across = view_tangent.xy / max(abs(view_tangent.z), 0.05) * scale;
    let step_uv = across * step_depth;

    var depth = 0.0;
    var current = uv;
    var height = 1.0 - textureSample(t, material_sampler, current).r;
    for (var i = 0; i < 32; i++) {
        if depth >= height || f32(i) >= steps {
            break;
        }
        current -= step_uv;
        height = 1.0 - textureSample(t, material_sampler, current).r;
        depth += step_depth;
    }
    let previous = current + step_uv;
    let after = height - depth;
    let before = (1.0 - textureSample(t, material_sampler, previous).r)
        - (depth - step_depth);
    let blend = after / max(after - before, 1e-5);
    return mix(current, previous, clamp(blend, 0.0, 1.0));
}

// A tiling detail normal over `base`, in tangent space (whiteout): `apply_detail_normal` with
// the texture, its tiling and its strength as arguments.
fn gm_detail_normal(t: texture_2d<f32>, base: vec3<f32>, uv: vec2<f32>, scale: f32, strength: f32) -> vec3<f32> {
    if strength <= 0.0 {
        return base;
    }
    let sampled = textureSample(t, material_sampler, uv * scale).xyz * 2.0 - 1.0;
    let detail = normalize(mix(vec3<f32>(0.0, 0.0, 1.0), sampled, strength));
    return normalize(vec3<f32>(base.xy + detail.xy, base.z * detail.z));
}

// A world-position offset held to its bound.
fn gm_bound_offset(offset: vec3<f32>, bound: f32) -> vec3<f32> {
    let l = length(offset);
    return select(offset, offset * (bound / l), l > bound);
}
