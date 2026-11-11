// deferred_lighting: the deferred pipeline's lighting pass (Phase 72 D4, ADR 0069). A compute
// pass in 8x8 tiles over the G-buffer, writing the HDR target forward's opaque pass would have.
//
// It is the second half of `shade_lit` (common/forward_shading.wgsl), from the lights on, over
// a surface read back from the G-buffer instead of resolved from the material: the same cluster
// lists the light cull wrote (`cluster_of`, `cluster_range`, `cluster_light`), the same light
// functions, toon's banded walk, the ambient chain, the translucency, the snow, the haze, the
// fog and the subsurface scatter split. Each pixel's material is made `material` from the
// frame's material table by its slot, so every `material_*` function answers as it does in the
// forward pass. The world position is reconstructed from the pre-pass's depth.

import package::common::material::{
    LAYER_CLEARCOAT, LAYER_SHEEN, Material, SCATTER_ALBEDO_FLOOR, material, material_has,
    material_layers, material_scatters, material_transmission_tint
};
import package::common::lighting::{
    LayeredSurface, PI, aerial_haze, ambient_specular, dynamic_ambient, environment_light, fog_at,
    has_atmosphere, layered_light_contribution, layered_local_light_contribution,
    light_contribution, local_light_contribution, main_light_shadow, probe_ambient, toon_direct,
    toon_main_light_shadow, toon_rim
};
import package::common::gbuffer::{
    GB_CURVATURE_RANGE, GB_FLAG_VIEW_MODEL, GB_SPECULAR_RANGE, GSurface, MODEL_EYE, MODEL_NONE,
    MODEL_SKIN, MODEL_STANDARD, MODEL_TOON, MODEL_UNLIT, gb_filtered_roughness, gb_unpack
};
import package::common::frame::{
    cluster_light, cluster_of, cluster_range, frame, local_light, screen_occlusion
};
import package::common::surface_state::{snow_sparkle, snow_wrap};

struct DeferredFrame {
    // Clip space back to the world, with the frame's jitter in it: the matrix the pre-pass drew
    // the depth with, inverted.
    inverse_view_proj: mat4x4<f32>,
    // xy: the render size in pixels, zw: one over it
    size: vec4<f32>,
    // What a pixel no deferred surface covers is cleared to: the frame's clear colour.
    clear: vec4<f32>,
    // x: what the pass writes, 0 the lit frame and otherwise a G-buffer debug view
    // (GBufferView in deferred.rs); y: 1 where the subsurface blur runs after this and the
    // scatter split is made; z: 1 for the light functions' and lighting channels' table (72c)
    mode: vec4<u32>,
};

@group(2) @binding(0) var<uniform> deferred: DeferredFrame;
@group(2) @binding(1) var gbuffer_0: texture_2d<u32>;
@group(2) @binding(2) var gbuffer_1: texture_2d<u32>;
@group(2) @binding(3) var gbuffer_2: texture_2d<u32>;
@group(2) @binding(4) var gbuffer_3: texture_2d<u32>;
@group(2) @binding(5) var gbuffer_4: texture_2d<u32>;
@group(2) @binding(6) var gbuffer_emissive: texture_2d<f32>;
@group(2) @binding(7) var scene_depth_buffer: texture_depth_2d;
// The pre-pass's normal target (its alpha is the diffusion profile's code) and its scatter
// albedo, which the scatter split divides by exactly as the forward shader does.
@group(2) @binding(8) var prepass_normals: texture_2d<f32>;
@group(2) @binding(9) var prepass_scatter: texture_2d<f32>;
@group(2) @binding(10) var hdr_out: texture_storage_2d<rgba16float, write>;
@group(2) @binding(11) var<storage, read> material_table: array<Material>;

// The view models' depth is squeezed into the first tenth of the range (common/object.wgsl's
// VIEW_MODEL_DEPTH); undone here so their position is where they are drawn.
const DEFERRED_VIEW_MODEL_DEPTH: f32 = 0.1;

fn deferred_world_position(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(pixel.x * deferred.size.z * 2.0 - 1.0, 1.0 - pixel.y * deferred.size.w * 2.0);
    let world = deferred.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
    return world.xyz / world.w;
}

// `translucency` (forward_shading.wgsl), with the transmittance the G-buffer pass worked out of
// the thickness.
fn deferred_translucency(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, radiance: vec3<f32>, through: f32) -> vec3<f32> {
    let back = pow(clamp(dot(v, -l), 0.0, 1.0), 4.0) + 0.25;
    return material_transmission_tint() * radiance * back * through;
}

// The G-buffer debug views (72e): each channel as the lighting pass reads it.
fn gbuffer_view(view: u32, s: GSurface, emissive: vec3<f32>) -> vec3<f32> {
    switch view {
        case 1u: {
            return s.albedo;
        }
        case 2u: {
            return s.normal * 0.5 + 0.5;
        }
        case 3u: {
            return s.geometry_normal * 0.5 + 0.5;
        }
        case 4u: {
            return vec3<f32>(s.roughness);
        }
        case 5u: {
            return vec3<f32>(s.metallic);
        }
        case 6u: {
            return vec3<f32>(s.specular / GB_SPECULAR_RANGE);
        }
        case 7u: {
            // A colour per shading model: grey none, white Standard, orange Toon, pink Skin,
            // blue Eye, green Unlit.
            var colours = array<vec3<f32>, 6>(
                vec3<f32>(0.1), vec3<f32>(0.9), vec3<f32>(1.0, 0.55, 0.1),
                vec3<f32>(1.0, 0.6, 0.65), vec3<f32>(0.2, 0.45, 1.0), vec3<f32>(0.2, 0.9, 0.3),
            );
            return colours[min(s.model, 5u)];
        }
        case 8u: {
            let hash = (s.slot + 1u) * 2654435761u;
            return vec3<f32>(
                f32((hash >> 16u) & 0xffu),
                f32((hash >> 8u) & 0xffu),
                f32(hash & 0xffu),
            ) / 255.0;
        }
        case 9u: {
            return emissive;
        }
        case 10u: {
            return vec3<f32>(s.occlusion);
        }
        default: {
            return vec3<f32>(0.0);
        }
    }
}

// Lights a G-buffer surface. `frag` is the pixel as a fragment's position would give it, which
// is all the screen-space reads (`cluster_of`, the contact shadows, the haze, the fog) take.
fn shade_deferred(frag: vec4<f32>, world_position: vec3<f32>, s: GSurface, emissive: vec3<f32>) -> vec3<f32> {
    let n = s.normal;
    let geometry_normal = s.geometry_normal;
    let albedo = s.albedo;
    let metallic = s.metallic;
    // The direct light's roughness, widened by specular anti-aliasing; the ambient's as it is.
    let shading_roughness = gb_filtered_roughness(s.roughness, s.kernel);
    let roughness = s.roughness;
    let v = normalize(frame.camera_position.xyz - world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let kind = s.model;
    let occlusion = s.occlusion * screen_occlusion(frag);
    var ambient_occlusion = 1.0;
    var scatter = 1.0;
    if kind == MODEL_SKIN {
        ambient_occlusion = s.p0;
    } else if kind == MODEL_EYE {
        scatter = s.p1;
    }

    // `material_f0`, with the dielectric part the G-buffer carried (cavity and the weather's
    // water folded in) and the specular colour from the table.
    var f0 = mix(vec3<f32>(s.specular) * material.specular.rgb, albedo, metallic);
    // Iridescence is forward-only (deferred.rs `non_deferrable_reason`), so no film here.

    var surface: LayeredSurface;
    surface.normal = n;
    surface.albedo = albedo;
    surface.metallic = metallic;
    surface.roughness = shading_roughness;
    surface.f0 = f0;
    // Anisotropy is forward-only: any frame orthogonal to the normal will do.
    let helper = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), abs(n.x) > 0.9);
    surface.tangent = normalize(cross(helper, n));
    surface.bitangent = cross(n, surface.tangent);
    surface.anisotropy = 0.0;
    var coat = vec2<f32>(0.0);
    if kind == MODEL_STANDARD && material_has(LAYER_CLEARCOAT) {
        coat = vec2<f32>(s.p0, s.p1);
    }
    surface.clearcoat = coat.x;
    surface.clearcoat_roughness = coat.y;
    surface.clearcoat_normal = geometry_normal;
    // A sheen map is forward-only, so the sheen is the material's own colour and roughness.
    if material_has(LAYER_SHEEN) {
        surface.sheen_color = material.sheen.rgb;
        surface.sheen_roughness = clamp(material.layers.z, 0.0, 1.0);
    } else {
        surface.sheen_color = vec3<f32>(0.0);
        surface.sheen_roughness = 0.0;
    }
    surface.lobe_ratio = material.skin_lobes.x;
    surface.fuzz_bias = select(0.0, material.skin_detail.w, kind == MODEL_SKIN);
    surface.lobe_mix = select(0.0, material.skin_lobes.y, kind == MODEL_SKIN);

    let layered = material_layers() != 0u;
    let toon = kind == MODEL_TOON;
    var toon_visibility = 1.0;
    var direct: vec3<f32>;
    if toon {
        let lean = s.p0;
        let main_shadow = toon_main_light_shadow(frag, world_position, geometry_normal, n_dot_l, view_depth);
        toon_visibility = max(main_shadow.r, max(main_shadow.g, main_shadow.b));
        direct = toon_direct(frag, world_position, n, v, albedo, metallic, shading_roughness, main_shadow, geometry_normal, lean);
    } else if layered {
        direct = layered_light_contribution(surface, v, l, frame.light_color.rgb)
            * main_light_shadow(frag, world_position, geometry_normal, n_dot_l, view_depth);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += layered_light_contribution(surface, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb);
        }
    } else {
        direct = light_contribution(n, v, l, frame.light_color.rgb, albedo, metallic, shading_roughness, f0)
            * main_light_shadow(frag, world_position, geometry_normal, n_dot_l, view_depth);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo, metallic, shading_roughness, f0);
        }
    }
    if frame.light_counts.y > 0u && !toon {
        let range = cluster_range(cluster_of(frag, world_position));
        if layered {
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                direct += layered_local_light_contribution(surface, light, world_position, v);
            }
        } else {
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                direct += local_light_contribution(light, world_position, n, v, albedo, metallic, shading_roughness, f0);
            }
        }
    }

    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(frag, world_position, n, v, albedo, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 || has_atmosphere() {
        ambient = environment_light(frag, world_position, n, v, albedo, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo * (1.0 - 0.5 * metallic)
            + ambient_specular(frag, world_position, n, v, roughness, f0);
    }
    ambient = dynamic_ambient(ambient, frag, world_position, n, v, albedo, metallic, shading_roughness, f0)
        * occlusion
        * ambient_occlusion;

    if material_scatters() && scatter > 0.0 {
        let through = s.p2;
        var scattered = deferred_translucency(n, v, l, frame.light_color.rgb, through);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            scattered += deferred_translucency(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, through);
        }
        direct += scattered * scatter;
    }

    var color = direct * PI + ambient + emissive;
    if toon {
        let curvature = s.p1 * GB_CURVATURE_RANGE;
        color += toon_rim(n, v, curvature, toon_visibility, albedo);
    }
    if s.snow > 0.0 {
        color += snow_wrap(n, l, frame.light_color.rgb, s.snow)
            * main_light_shadow(frag, world_position, geometry_normal, n_dot_l, view_depth);
        color += frame.light_color.rgb * snow_sparkle(world_position, v, l) * s.snow;
    }
    let haze = aerial_haze(frag, view_depth);
    color = color * haze.a + haze.rgb;
    let fog = fog_at(frag, world_position, view_depth);
    color = color * fog.a + fog.rgb;
    return color;
}

@compute @workgroup_size(8, 8, 1)
fn cs_light(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(deferred.size.xy);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    let w4 = textureLoad(gbuffer_4, texel, 0).r;
    let model = w4 & 15u;
    let view = deferred.mode.x;
    if model == MODEL_NONE {
        // Nothing deferred here: the background, which the sky covers next, or a surface the
        // forward pass inside deferred draws after this.
        textureStore(hdr_out, texel, select(deferred.clear, vec4<f32>(0.0, 0.0, 0.0, 1.0), view != 0u));
        return;
    }
    let s = gb_unpack(
        textureLoad(gbuffer_0, texel, 0).r,
        textureLoad(gbuffer_1, texel, 0).r,
        textureLoad(gbuffer_2, texel, 0).r,
        textureLoad(gbuffer_3, texel, 0).r,
        w4,
    );
    let emissive = textureLoad(gbuffer_emissive, texel, 0).rgb;
    if view != 0u {
        textureStore(hdr_out, texel, vec4<f32>(gbuffer_view(view, s, emissive), 1.0));
        return;
    }
    if model == MODEL_UNLIT {
        textureStore(hdr_out, texel, vec4<f32>(s.albedo + emissive, 1.0));
        return;
    }
    material = material_table[s.slot];
    var depth = textureLoad(scene_depth_buffer, texel, 0);
    if (s.flags & GB_FLAG_VIEW_MODEL) != 0u {
        depth = depth / DEFERRED_VIEW_MODEL_DEPTH;
    }
    let pixel = vec2<f32>(id.xy) + vec2<f32>(0.5);
    let frag = vec4<f32>(pixel, depth, 1.0);
    let world_position = deferred_world_position(pixel, depth);
    var color = shade_deferred(frag, world_position, s, emissive);
    // The scatter split, as forward makes it: what the subsurface blur multiplies back.
    if deferred.mode.y != 0u && textureLoad(prepass_normals, texel, 0).a > 0.0 {
        let root = max(textureLoad(prepass_scatter, texel, 0).rgb, vec3<f32>(SCATTER_ALBEDO_FLOOR));
        color /= root;
    }
    textureStore(hdr_out, texel, vec4<f32>(color, 1.0));
}
