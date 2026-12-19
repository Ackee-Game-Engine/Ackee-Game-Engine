// deferred_surface: the decals and then the weather over the G-buffer, in place (Phase 72 D3,
// ADR 0069). One compute pass after the G-buffer pass, in the order the forward shader applies
// them: decals walked from the same per-cluster lists in their original order, so they blend
// as the forward loop does, then `weather_surface` (ADR 0046) with the material's porosity read
// through the slot. No material shader walks a decal in the deferred pipeline, and a decal
// costs only the pixels of its clusters.
//
// The G-buffer keeps no tangent, so a decal's normal map goes in a frame built from its
// projector's axes against the stored normal. Water's Fresnel is folded into the dielectric
// specular (exact for a dielectric, within the tolerance on wet metal), and the snow cover is
// stored for the lighting pass's `snow_wrap` and sparkle.

import package::common::material::{Material, material, material_porosity};
import package::common::lighting::{Decalled, decal_albedo, decal_at, decal_normal};
import package::common::gbuffer::{
    GB_FLAG_VIEW_MODEL, GB_FLAG_WEATHERED, MODEL_NONE, MODEL_UNLIT, gb_pack_0, gb_pack_1,
    gb_pack_3, gb_pack_4, gb_unpack
};
import package::common::frame::{
    DECALS_PER_CLUSTER, DECAL_LISTS, cluster_indices, cluster_of, cluster_ranges,
    environment_sampler, frame
};
import package::common::surface_state::{WATER_F0, surface_state_present, weather_surface};

struct DeferredFrame {
    inverse_view_proj: mat4x4<f32>,
    size: vec4<f32>,
    clear: vec4<f32>,
    mode: vec4<u32>,
};

@group(2) @binding(0) var<uniform> deferred: DeferredFrame;
@group(2) @binding(1) var gbuffer_0: texture_storage_2d<r32uint, read_write>;
@group(2) @binding(2) var gbuffer_1: texture_storage_2d<r32uint, read_write>;
@group(2) @binding(3) var gbuffer_2: texture_2d<u32>;
@group(2) @binding(4) var gbuffer_3: texture_storage_2d<r32uint, read_write>;
@group(2) @binding(5) var gbuffer_4: texture_storage_2d<r32uint, read_write>;
@group(2) @binding(6) var scene_depth_buffer: texture_depth_2d;
@group(2) @binding(7) var<storage, read> material_table: array<Material>;

const DEFERRED_VIEW_MODEL_DEPTH: f32 = 0.1;

fn deferred_world_position(pixel: vec2<f32>, depth: f32) -> vec3<f32> {
    let ndc = vec2<f32>(pixel.x * deferred.size.z * 2.0 - 1.0, 1.0 - pixel.y * deferred.size.w * 2.0);
    let world = deferred.inverse_view_proj * vec4<f32>(ndc, depth, 1.0);
    return world.xyz / world.w;
}

// `apply_decals` (common/lighting.wgsl) over a G-buffer surface: the same lists, the same order
// and the same blend, with each decal's normal map in a frame of its own projector's axes.
fn apply_decals_deferred(
    frag_coord: vec4<f32>,
    world_position: vec3<f32>,
    geometry_normal: vec3<f32>,
    albedo_in: vec3<f32>,
    roughness_in: f32,
    metallic_in: f32,
    normal_in: vec3<f32>,
) -> Decalled {
    var out: Decalled;
    out.albedo = vec4<f32>(albedo_in, 1.0);
    out.roughness = roughness_in;
    out.metallic = metallic_in;
    out.normal = normal_in;
    let clustered = (frame.light_counts.w & 1u) != 0u;
    var count = frame.light_counts.z;
    var list = 0u;
    if clustered {
        let cluster = cluster_of(frag_coord, world_position);
        count = cluster_ranges[cluster].z;
        list = DECAL_LISTS + cluster * DECALS_PER_CLUSTER;
    }
    for (var k = 0u; k < count; k++) {
        var i = k;
        if clustered {
            i = cluster_indices[list + k];
        }
        let decal = decal_at(i);
        let local = (decal.world_to_local * vec4<f32>(world_position, 1.0)).xyz;
        if any(abs(local) > vec3<f32>(1.0)) {
            continue;
        }
        let towards = normalize(vec3<f32>(
            decal.world_to_local[0].z,
            decal.world_to_local[1].z,
            decal.world_to_local[2].z,
        ));
        let facing = dot(geometry_normal, towards);
        if facing < decal.blend.z {
            continue;
        }
        let angle_fade = smoothstep(decal.blend.z, min(decal.blend.z + 0.3, 1.0), facing);
        let inset = decal.blend.w;
        let edge = min(
            min(1.0 - smoothstep(1.0 - inset, 1.0, abs(local.x)),
                1.0 - smoothstep(1.0 - inset, 1.0, abs(local.y))),
            1.0 - smoothstep(1.0 - inset, 1.0, abs(local.z)),
        );
        let uv = local.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
        var colour = decal.colour;
        var mapped_normal = vec3<f32>(0.0, 0.0, 1.0);
        let layer = i32(decal.surface.w + 0.5) - 1;
        if layer >= 0 {
            colour *= textureSampleLevel(decal_albedo, environment_sampler, uv, layer, 0.0);
            mapped_normal = normalize(
                textureSampleLevel(decal_normal, environment_sampler, uv, layer, 0.0).xyz * 2.0 - 1.0,
            );
        }
        let coverage = clamp(colour.a * angle_fade * edge, 0.0, 1.0);
        if coverage <= 0.0 {
            continue;
        }
        out.albedo = vec4<f32>(mix(out.albedo.rgb, colour.rgb, coverage * decal.blend.x), 1.0);
        out.roughness = mix(out.roughness, decal.surface.x, coverage * decal.blend.y);
        out.metallic = mix(out.metallic, decal.surface.y, coverage * decal.blend.y);
        if decal.surface.z > 0.0 && layer >= 0 {
            // The projector's own axes, against the stored normal: its x is the image's u, and
            // its -y the image's v.
            let axis_x = vec3<f32>(decal.world_to_local[0].x, decal.world_to_local[1].x, decal.world_to_local[2].x);
            let axis_y = vec3<f32>(decal.world_to_local[0].y, decal.world_to_local[1].y, decal.world_to_local[2].y);
            var tangent = axis_x - out.normal * dot(out.normal, axis_x);
            tangent = normalize(select(axis_y, tangent, dot(tangent, tangent) > 1e-8));
            var bitangent = cross(out.normal, tangent);
            bitangent = select(-bitangent, bitangent, dot(bitangent, -axis_y) >= 0.0);
            let world_normal = normalize(
                tangent * mapped_normal.x + bitangent * mapped_normal.y + out.normal * mapped_normal.z,
            );
            out.normal = normalize(mix(out.normal, world_normal, coverage * decal.surface.z));
        }
    }
    return out;
}

@compute @workgroup_size(8, 8, 1)
fn cs_surface(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(deferred.size.xy);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    let w4 = textureLoad(gbuffer_4, texel).r;
    let model = w4 & 15u;
    if model == MODEL_NONE || model == MODEL_UNLIT {
        return;
    }
    let w0 = textureLoad(gbuffer_0, texel).r;
    let w1 = textureLoad(gbuffer_1, texel).r;
    let w3 = textureLoad(gbuffer_3, texel).r;
    var s = gb_unpack(w0, w1, textureLoad(gbuffer_2, texel, 0).r, w3, w4);
    material = material_table[s.slot];
    var depth = textureLoad(scene_depth_buffer, texel, 0);
    if (s.flags & GB_FLAG_VIEW_MODEL) != 0u {
        depth = depth / DEFERRED_VIEW_MODEL_DEPTH;
    }
    let pixel = vec2<f32>(id.xy) + vec2<f32>(0.5);
    let frag = vec4<f32>(pixel, depth, 1.0);
    let world_position = deferred_world_position(pixel, depth);
    var changed = false;
    // The decals first, as the forward shader paints them; a view model takes none.
    if frame.light_counts.z > 0u && (s.flags & GB_FLAG_VIEW_MODEL) == 0u {
        let painted = apply_decals_deferred(frag, world_position, s.geometry_normal, s.albedo, s.roughness, s.metallic, s.normal);
        // Written back only where a decal landed: a round trip through the packing is not
        // free, and a pixel no decal touched keeps the bits the G-buffer pass wrote.
        changed = any(painted.albedo.rgb != s.albedo) || painted.roughness != s.roughness
            || painted.metallic != s.metallic || any(painted.normal != s.normal);
        s.albedo = painted.albedo.rgb;
        s.roughness = painted.roughness;
        s.metallic = painted.metallic;
        s.normal = painted.normal;
    }
    // Then the weather on whatever the surface has become.
    let porosity = material_porosity();
    if porosity >= 0.0 && surface_state_present() {
        let v = normalize(frame.camera_position.xyz - world_position);
        let w = weather_surface(
            world_position,
            s.geometry_normal,
            s.normal,
            s.albedo,
            s.roughness,
            s.metallic,
            v,
            normalize(-frame.light_direction.xyz),
            porosity,
            1.0,
        );
        let weathered = any(w.albedo != s.albedo) || w.roughness != s.roughness
            || w.metallic != s.metallic || any(w.normal != s.normal) || w.snow > 0.0
            || w.wet > 0.0 || w.water > 0.0;
        if weathered {
            // `weathered_f0` is linear in the material's F0: k times it plus c. Folded into the
            // dielectric part, which is exact where the surface is not metal.
            let a = clamp(w.wet * (1.0 - w.metallic), 0.0, 1.0);
            let k = (1.0 - a) * (1.0 - w.water) * (1.0 - w.snow);
            let c = (WATER_F0 * a * (1.0 - w.water) + WATER_F0 * w.water) * (1.0 - w.snow) + 0.04 * w.snow;
            s.specular = s.specular * k + c;
            s.albedo = w.albedo;
            s.roughness = w.roughness;
            s.metallic = w.metallic;
            s.normal = w.normal;
            s.snow = w.snow;
            s.flags |= GB_FLAG_WEATHERED;
            changed = true;
        }
    }
    if !changed {
        return;
    }
    textureStore(gbuffer_0, texel, vec4<u32>(gb_pack_0(s), 0u, 0u, 0u));
    textureStore(gbuffer_1, texel, vec4<u32>(gb_pack_1(s), 0u, 0u, 0u));
    textureStore(gbuffer_3, texel, vec4<u32>(gb_pack_3(s), 0u, 0u, 0u));
    textureStore(gbuffer_4, texel, vec4<u32>(gb_pack_4(s), 0u, 0u, 0u));
}
