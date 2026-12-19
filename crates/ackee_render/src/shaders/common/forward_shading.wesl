// Surface shading shared by meshes (forward.wgsl) and foliage (foliage.wgsl): the vertex
// stage's output, lit metallic-roughness shading with glTF texture maps, and the fragment
// entry points per material template. Include after common/material.wgsl and
// common/lighting.wgsl.

import package::common::appearance::{apply_appearance, coverage_keeps};
@if(MATERIAL_GRAPH) import package::common::material_graph_prelude::gm_context;
@if(MATERIAL_GRAPH) import package::generated::material_graph;
@if(DEFERRED) import package::common::gbuffer::{
    GB_CURVATURE_RANGE, GB_FLAG_BACK_FACE, GB_FLAG_VIEW_MODEL, GSurface, MODEL_EYE, MODEL_SKIN,
    MODEL_STANDARD, MODEL_TOON, MODEL_UNLIT, gb_pack_0, gb_pack_1, gb_pack_2, gb_pack_3, gb_pack_4,
    gb_specular_kernel
};
import package::common::frame::{
    cluster_light, cluster_of, cluster_range, frame, local_light, screen_occlusion
};
@if(!TIER_FULL) import package::common::frame::{environment_sampler, environment_specular};
@if(TIER_FULL) import package::common::frame::scene_colour;
@if(FOLIAGE) import package::common::foliage::{foliage, leaf_light};
@if(FOLIAGE) import package::common::lighting::leaf_light_shadow;
@if(RAY_QUERY) import package::common::frame::traced_reflections;
import package::common::lighting::{
    LayeredSurface, PI, aerial_haze, ambient_specular, cascade_index, dynamic_ambient,
    environment_light, filter_roughness, fog_at, has_atmosphere, iridescent_f0,
    layered_light_contribution, layered_local_light_contribution, light_contribution,
    local_light_contribution, luminance, main_light_shadow, probe_ambient, toon_direct,
    toon_facet_lean, toon_main_light_shadow, toon_on, toon_rim
};
@if(TIER_FULL) import package::common::lighting::apply_decals;
@if(TIER_FULL) import package::common::thermal::{THERMAL_VIEW, thermal_heat, thermal_surface};
@if(!TIER_FULL) import package::common::lighting::env_dir;
@if(RAY_QUERY) import package::common::lighting::traced_radiance;
import package::common::material::{
    SURFACE_EYE, SURFACE_EYE_OCCLUSION, SURFACE_SKIN, SURFACE_STANDARD, SURFACE_TEARLINE, material,
    material_anisotropy, material_clearcoat, material_emissive_factor, material_f0,
    material_iridescence, material_is_view_model, material_layers, material_porosity,
    material_scatters, material_screen_gradients, material_sheen, material_thickness,
    material_thickness_scale, material_transmission, material_transmission_tint, surface_kind
};
@if(!MATERIAL_GRAPH) import package::common::material::{
    CORNEA_ROUGHNESS, MAP_EMISSIVE, MAP_METALLIC_ROUGHNESS, MAP_NORMAL, MAP_OCCLUSION,
    SURFACE_TEETH, apply_detail_normal, clearcoat_texture, emissive_texture, eye_iris_coverage,
    eye_iris_uv, eye_pupil_warp, material_albedo, material_detail_strength, material_layer_map,
    material_map, material_roughness_factor, material_sampler, material_uv_ddx, material_uv_ddy,
    metallic_roughness_texture, normal_texture, occlusion_texture, parallax_uv, skin_micro_normal,
    skin_region_roughness, skin_specular_occlusion, skin_wrinkle_normal
};
@if(TIER_FULL) import package::common::material::{
    material_scatter_albedo, material_subsurface_code_at
};
@if(TEXTURE_FEEDBACK) import package::common::material::texture_feedback_maps;
@if(!MATERIAL_GRAPH) import package::common::parameters::material_bias_gradient;
import package::common::surface_state::{
    snow_wrap, surface_exposure_debug, surface_wetness_debug, weather_surface, weathered_f0
};

struct VertexOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) world_tangent: vec4<f32>,
    @location(4) uv1: vec2<f32>,
    // Which meshlet of the geometry arena this triangle came from, for the Meshlets debug
    // view. `MESHLET_NONE` from every path that does not draw meshlets, which is all of them
    // but meshlet_draw.wgsl.
    @location(5) @interpolate(flat) meshlet: u32,
    // How much of this draw's dither survives (common/object.wgsl): 1 for everything but a
    // model crossing between two levels of detail.
    @location(6) @interpolate(flat) fade: f32,
    // The draw's appearance override (common/appearance.wgsl): rgb one minus its tint, w how
    // much of the base colour the tint replaces; and its coverage, x one minus its opacity,
    // y the dither's offset. Zero for no override, which is what a vertex stage that never
    // sets them leaves.
    @location(7) @interpolate(flat) appearance: vec4<f32>,
    @location(8) @interpolate(flat) coverage: vec2<f32>,
};

// What `VertexOut.meshlet` holds on a triangle that did not come from a meshlet.
const MESHLET_NONE: u32 = 0xffffffffu;

// Debug views (DebugView in renderer.rs): what a surface is made of or how the renderer handles
// it, instead of its lit color.
fn debug_color(in: VertexOut, albedo: vec3<f32>, n: vec3<f32>) -> vec3<f32> {
    switch frame.debug.x {
        case 2u: {
            return n * 0.5 + 0.5;
        }
        case 3u: {
            // Point and spot lights in the fragment's cluster: blue for none, through green, to
            // red at 16, white beyond.
            var lights = 0.0;
            if frame.light_counts.y > 0u {
                lights = f32(cluster_range(cluster_of(in.clip_position, in.world_position)).y);
            }
            let t = lights / 16.0;
            if t > 1.0 {
                return vec3<f32>(1.0);
            }
            let cold = vec3<f32>(0.0, 0.05, 0.3);
            let warm = mix(vec3<f32>(0.0, 0.8, 0.1), vec3<f32>(1.0, 0.1, 0.0), max(t * 2.0 - 1.0, 0.0));
            return mix(cold, warm, min(t * 2.0, 1.0));
        }
        case 4u: {
            // The main light's cascade, over the surface's brightness: red, green, blue, yellow,
            // grey past the last.
            let depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
            var tints = array<vec3<f32>, 5>(
                vec3<f32>(1.0, 0.25, 0.25), vec3<f32>(0.25, 1.0, 0.25), vec3<f32>(0.3, 0.45, 1.0),
                vec3<f32>(1.0, 0.9, 0.2), vec3<f32>(0.5, 0.5, 0.5),
            );
            let cascade = min(cascade_index(depth), 4u);
            let shade = 0.35 + 0.65 * luminance(albedo);
            return tints[cascade] * shade;
        }
        case 18u: {
            // The fog's own in-scattered light, with nothing of the surface in it: the shafts
            // and the glow, on their own.
            let depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
            return fog_at(in.clip_position, in.world_position, depth).rgb;
        }
        case 19u: {
            // How much the fog has taken out of what is behind it: black where it has taken
            // everything, white where there is none. This is the froxel volume's fourth
            // channel, which is where its grid and its jitter show.
            let depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
            return vec3<f32>(1.0 - fog_at(in.clip_position, in.world_position, depth).a);
        }
        @if(RAY_QUERY)
        case 8u: {
            // The denoised reflections on their own, black where nothing was traced.
            return traced_radiance(in.clip_position).rgb;
        }
        @if(RAY_QUERY)
        case 9u: {
            // How far each ray went: white at the surface, black at the ray distance, and
            // black again where nothing was traced (which the Reflections view tells apart).
            let texel = vec2<i32>(in.clip_position.xy * frame.reflections.yz
                * vec2<f32>(textureDimensions(traced_reflections, 0)));
            let traced = textureLoad(traced_reflections, texel, 0);
            if traced.a <= 0.0 {
                return vec3<f32>(0.0);
            }
            return vec3<f32>(clamp(1.0 - traced.a / max(frame.reflections.w, 1e-3), 0.0, 1.0));
        }
        case 10u: {
            // A colour per meshlet, so the clusters the GPU culls are visible as clusters.
            // Triangles that came some other way (foliage, terrain, anything on the vertex
            // path) keep their albedo, which is what makes the two tell apart on screen.
            if in.meshlet == MESHLET_NONE {
                return albedo;
            }
            let hash = in.meshlet * 2654435761u;
            let rgb = vec3<f32>(
                f32((hash >> 16u) & 0xffu),
                f32((hash >> 8u) & 0xffu),
                f32(hash & 0xffu),
            ) / 255.0;
            // Away from full saturation, and shaded a little by the surface, so the shape of
            // a cluster is readable rather than a flat sticker.
            return mix(vec3<f32>(0.15), rgb, 0.85) * (0.4 + 0.6 * luminance(albedo));
        }
        case 11u: {
            // What the depth pyramid culled. In this view the meshlet path draws only the
            // clusters it found hidden, so anything that came through it is work the occlusion
            // test saved: red over the surface's own brightness. Everything else — terrain,
            // foliage, whatever is still on the vertex path — is dimmed, as the backdrop.
            if in.meshlet == MESHLET_NONE {
                return albedo * 0.2;
            }
            return vec3<f32>(1.0, 0.15, 0.1) * (0.4 + 0.6 * luminance(albedo));
        }
        case 21u: {
            return surface_exposure_debug(in.world_position);
        }
        case 22u: {
            return surface_wetness_debug(in.world_position);
        }
        @if(TIER_FULL)
        case THERMAL_VIEW: {
            // A surface that takes no light: unlit, and so with nothing but its colour known.
            let heat = thermal_heat(in.appearance.w);
            return thermal_surface(
                in.clip_position, in.world_position, n, albedo, 0.0, heat, in.appearance.x
            );
        }
        default: {
            return albedo;
        }
    }
}

// Light that went into a thin part and came out the other side.
//
// A leaf held up to the sun, an ear against a window, a hand over a torch: the light is
// behind the surface, so `n . l` is negative and the direct term is zero, and yet the surface
// glows. The term is a lobe about `-l` -- what is straight behind is brightest -- falling off
// through the thickness the material's map gives.
fn translucency(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
    thickness: f32,
) -> vec3<f32> {
    // Looking towards the light through the surface is the bright direction.
    let back = pow(clamp(dot(v, -l), 0.0, 1.0), 4.0) + 0.25;
    // How much survives the trip: thicker is dimmer, exponentially.
    let through = exp(-max(thickness, 0.0) * 4.0);
    return material_transmission_tint() * radiance * back * through;
}

// Wrap lighting: the terminator softened and reddened, which is what a diffusion profile does
// seen from one pixel rather than across a neighbourhood.
//
// The Downlevel tier has no second pass to spend on a screen-space blur, so it does this
// instead. It is the same idea -- light arriving from just past the terminator still lights
// this pixel, in the colour that survived the trip -- done locally.
fn wrap_diffuse(n_dot_l: f32, radiance: vec3<f32>, albedo: vec3<f32>) -> vec3<f32> {
    let wrap = 0.5;
    let wrapped = clamp((n_dot_l + wrap) / ((1.0 + wrap) * (1.0 + wrap)), 0.0, 1.0);
    // The colour that survives is the profile's, weighted towards where the wrap is doing the
    // work: at the terminator, where `n . l` is near zero.
    let tint = mix(vec3<f32>(1.0), material_transmission_tint(), clamp(1.0 - n_dot_l * 2.0, 0.0, 1.0));
    return albedo * radiance * wrapped * tint / PI;
}

// What a transmissive surface shows through itself.
//
// The view direction is bent by the index of refraction, and where the bent ray leaves the
// surface is where the frame is read. Roughness widens the read into a disk of taps rather
// than a mip level: the copy has one level, and a handful of taps is what glass wants anyway
// -- smooth glass takes one.
fn scene_behind(
    clip_position: vec4<f32>,
    n: vec3<f32>,
    v: vec3<f32>,
    roughness: f32,
    thickness: f32,
) -> vec3<f32> {
    // Snell, with the index the material's own: the ray bends towards the normal on the way
    // in, and how far it has travelled by the time it leaves is the thickness.
    let ior = max(material.sheen.w, 1e-4);
    let eta = 1.0 / (1.0 + sqrt(ior) / (1.0 - sqrt(ior) + 1e-4));
    let refracted = refract(-v, n, clamp(eta, 0.3, 1.0));
    let exit = refracted * max(thickness, 0.0);
    @if(TIER_FULL)
    let size = vec2<f32>(textureDimensions(scene_colour));
    @if(TIER_FULL)
    let uv = clip_position.xy / size;
    // The exit point, projected: where the bent ray comes out, in screen space.
    @if(TIER_FULL)
    let offset = (frame.view_proj * vec4<f32>(exit, 0.0)).xy * vec2<f32>(0.5, -0.5);
    @if(TIER_FULL)
    let base = clamp(uv + offset, vec2<f32>(0.0), vec2<f32>(1.0));
    @if(TIER_FULL)
    let spread = roughness * roughness * 24.0;
    @if(TIER_FULL)
    if spread < 0.5 {
        return textureLoad(scene_colour, vec2<i32>(base * size), 0).rgb;
    }
    // Eight taps on a ring, which is enough for frosted glass and cheap enough for a pane.
    @if(TIER_FULL)
    var sum = textureLoad(scene_colour, vec2<i32>(base * size), 0).rgb;
    @if(TIER_FULL)
    for (var i = 0; i < 8; i++) {
        let angle = f32(i) * 0.7853981634;
        let tap = base + vec2<f32>(cos(angle), sin(angle)) * spread / size;
        sum += textureLoad(
            scene_colour,
            clamp(vec2<i32>(tap * size), vec2<i32>(0), vec2<i32>(size) - 1),
            0,
        ).rgb;
    }
    @if(TIER_FULL)
    return sum / 9.0;
    // No copy of the frame on this tier: the environment in the refracted direction, which is
    // right for a sky behind glass and wrong for a wall behind it.
    @if(!TIER_FULL)
    let mip = roughness * frame.environment.y;
    @if(!TIER_FULL)
    return textureSampleLevel(environment_specular, environment_sampler, env_dir(refracted), mip).rgb
        * frame.environment_tint.rgb * frame.environment.x;
}

// Texture streaming's feedback for this pixel (Phase 28i, common/material.wgsl). Built only
// into a renderer that streams textures, and written only by the main camera's view: every
// other frame uniform leaves `debug.z` at zero.
fn texture_feedback(pixel: vec2<f32>) {
    @if(TEXTURE_FEEDBACK)
    texture_feedback_maps(pixel, frame.debug.z);
}

// Lit shading. Back faces (of double-sided materials) shade with the normal flipped.
// `screen_ao` darkens ambient light (screen-space ambient occlusion; 1 for none).
// The surface a template material resolves to at a fragment, before the decals (72b): every
// map sampled, the parallax, the normal and detail maps, skin's pores and wrinkles, the eye's
// iris and the teeth. What both pipelines start from: `shade_lit` lights it here, and the
// deferred pipeline's G-buffer pass (`surface_inputs` below, under `DEFERRED`) packs it.
// Phase 74's material graphs are to fill the same struct.
struct MaterialSurface {
    uv: vec2<f32>,
    geometry_normal: vec3<f32>,
    base_tangent: vec3<f32>,
    base_bitangent: vec3<f32>,
    to_eye: vec3<f32>,
    albedo: vec4<f32>,
    metallic: f32,
    roughness: f32,
    // The occlusion map's red, before its strength.
    occlusion_map: f32,
    normal: vec3<f32>,
    tangent: vec3<f32>,
    bitangent: vec3<f32>,
    emissive_map: vec3<f32>,
    coat: vec2<f32>,
    sheen: vec4<f32>,
    layer_map: vec4<f32>,
    kind: u32,
    cavity: f32,
    ambient_occlusion: f32,
    scatter: f32,
};


// A graph material's point as the graph reads it (Phase 74): what every lit pass's vertex stage
// hands the fragment stage, the geometry normal facing the eye, and the eye in the surface's
// tangent frame, worked out as `material_surface` below works them out for a template.
@if(MATERIAL_GRAPH)
fn graph_context(in: VertexOut, front_facing: bool) -> GraphContext {
    let geometry_normal = normalize(select(-in.world_normal, in.world_normal, front_facing));
    let base_tangent = normalize(in.world_tangent.xyz - geometry_normal * dot(geometry_normal, in.world_tangent.xyz));
    let base_bitangent = cross(geometry_normal, base_tangent) * in.world_tangent.w;
    let to_eye = normalize(frame.camera_position.xyz - in.world_position);
    let view_tangent = vec3<f32>(
        dot(to_eye, base_tangent),
        dot(to_eye, base_bitangent),
        dot(to_eye, geometry_normal),
    );
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    return gm_context(
        in.clip_position,
        in.world_position,
        geometry_normal,
        in.uv,
        in.uv1,
        to_eye,
        view_tangent,
        frame.camera_position.xyz,
        view_depth,
        vec2<f32>(1.0) / frame.screen.xy,
    );
}

// A graph material's surface (Phase 74, ADR 0117): the graph's `SurfaceInputs` made into the
// `MaterialSurface` a template resolves to, so `shade_lit` lights it in forward and the
// G-buffer pass packs it in deferred, exactly as either does a template's. The normal leaves
// tangent space as a template's normal map does, and an unwired normal is the geometry's own,
// untouched; the roughness keeps the template's floor.
@if(MATERIAL_GRAPH)
fn material_surface(in: VertexOut, front_facing: bool) -> MaterialSurface {
    texture_feedback(in.clip_position.xy);
    let c = graph_context(in, front_facing);
    let s = graph_surface(c);
    let geometry_normal = c.geometry_normal;
    let base_tangent = normalize(in.world_tangent.xyz - geometry_normal * dot(geometry_normal, in.world_tangent.xyz));
    let base_bitangent = cross(geometry_normal, base_tangent) * in.world_tangent.w;
    var n = geometry_normal;
    var tangent = base_tangent;
    var bitangent = base_bitangent;
    if GRAPH_HAS_NORMAL {
        let t = tangent;
        let b = bitangent;
        let scaled = s.normal;
        n = normalize(t * scaled.x + b * scaled.y + n * scaled.z);
        tangent = normalize(t - n * dot(n, t));
        bitangent = cross(n, tangent) * in.world_tangent.w;
    }
    // The layers a graph wires are its own; the rest read as a template without them does.
    var coat = material_clearcoat(in.uv, in.uv1);
    if GRAPH_HAS_CLEAR_COAT {
        coat = vec2<f32>(clamp(s.clear_coat, 0.0, 1.0), clamp(s.clear_coat_roughness, 0.0, 1.0));
    }
    var layer_map = vec4<f32>(1.0);
    if GRAPH_HAS_ANISOTROPY {
        layer_map.a = s.anisotropy;
    }
    var out: MaterialSurface;
    out.uv = in.uv;
    out.geometry_normal = geometry_normal;
    out.base_tangent = base_tangent;
    out.base_bitangent = base_bitangent;
    out.to_eye = c.to_eye;
    out.albedo = vec4<f32>(s.base_color, select(s.opacity, s.opacity_mask, GRAPH_MASKED));
    out.metallic = s.metallic;
    out.roughness = max(s.roughness, 0.04);
    out.occlusion_map = s.occlusion;
    out.normal = n;
    out.tangent = tangent;
    out.bitangent = bitangent;
    out.emissive_map = s.emissive;
    out.coat = coat;
    out.sheen = material_sheen(in.uv, in.uv1);
    out.layer_map = layer_map;
    out.kind = surface_kind();
    out.cavity = 1.0;
    out.ambient_occlusion = 1.0;
    out.scatter = 1.0;
    return out;
}

// An unlit graph's colour and emissive, where a template's are its base colour and emissive maps.
@if(MATERIAL_GRAPH)
struct GraphUnlit {
    albedo: vec4<f32>,
    emissive: vec3<f32>,
};

@if(MATERIAL_GRAPH)
fn graph_unlit(in: VertexOut) -> GraphUnlit {
    let s = graph_surface(graph_context(in, true));
    var out: GraphUnlit;
    out.albedo = vec4<f32>(s.base_color, select(s.opacity, s.opacity_mask, GRAPH_MASKED));
    out.emissive = s.emissive;
    return out;
}
@if(!MATERIAL_GRAPH)
fn material_surface(in: VertexOut, front_facing: bool) -> MaterialSurface {
    texture_feedback(in.clip_position.xy);
    // The surface's own frame, before any map has touched it. Parallax needs it to know which
    // way the eye is going across the relief, and it has to happen before anything is sampled
    // because it decides where.
    let geometry_normal = normalize(select(-in.world_normal, in.world_normal, front_facing));
    let base_tangent = normalize(in.world_tangent.xyz - geometry_normal * dot(geometry_normal, in.world_tangent.xyz));
    let base_bitangent = cross(geometry_normal, base_tangent) * in.world_tangent.w;
    let to_eye = normalize(frame.camera_position.xyz - in.world_position);
    let view_tangent = vec3<f32>(
        dot(to_eye, base_tangent),
        dot(to_eye, base_bitangent),
        dot(to_eye, geometry_normal),
    );
    let uv = parallax_uv(in.uv, view_tangent);

    // Every map is sampled up front: implicit-derivative sampling can't sit in a branch.
    var albedo = material_albedo(uv, in.uv1);
    let normal_xy = material_map(normal_texture, MAP_NORMAL, uv, in.uv1).xy * 2.0 - 1.0;
    let metallic_roughness = material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, uv, in.uv1);
    let occlusion_sample = material_map(occlusion_texture, MAP_OCCLUSION, uv, in.uv1);
    let occlusion_map = occlusion_sample.r;
    // Skin's cavity rides in the green of the same map: the pores and the small creases,
    // which darken the highlight where ambient occlusion darkens the ambient.
    let occlusion_map_g = occlusion_sample.g;
    // The whole sample, not just the rgb: on a face this slot is the region mask or the iris,
    // and both want the fourth channel.
    let emissive_sample = material_map(emissive_texture, MAP_EMISSIVE, uv, in.uv1);
    let emissive_map = emissive_sample.rgb;
    // The layers, sampled here for the same reason: implicit-derivative sampling cannot sit
    // in a branch, and a material with no layers reads white maps and ignores them.
    let coat = material_clearcoat(uv, in.uv1);
    let sheen = material_sheen(uv, in.uv1);
    let layer_map = material_layer_map(uv, in.uv1);

    var metallic = material.params.x * metallic_roughness.b;
    var roughness = max(material_roughness_factor() * metallic_roughness.g, 0.04);

    var n = geometry_normal;
    // The tangent frame, which the normal map and the anisotropic lobe both need.
    var tangent = base_tangent;
    var bitangent = base_bitangent;
    if material.maps.x != 0u || material_detail_strength() > 0.0 {
        // Gram-Schmidt the interpolated tangent against the normal, then leave tangent space.
        let t = tangent;
        let b = bitangent;
        // Z from the unit length, before scaling (glTF scales X and Y only).
        let normal_z = sqrt(max(1.0 - dot(normal_xy, normal_xy), 0.0));
        var scaled = vec3<f32>(normal_xy * material.params.z, normal_z);
        if material.maps.x == 0u {
            scaled = vec3<f32>(0.0, 0.0, 1.0);
        }
        // The grain over it, in the same tangent space, before either leaves it.
        scaled = apply_detail_normal(scaled, uv);
        n = normalize(t * scaled.x + b * scaled.y + n * scaled.z);
        tangent = normalize(t - n * dot(n, t));
        bitangent = cross(n, tangent) * in.world_tangent.w;
    }
    // A face. Skin, an eye and a tooth are not surfaces light bounces off, and this is where
    // each of them stops being shaded as one. Everything below is skipped entirely for a
    // material that is none of them, which is every material written before this existed.
    let kind = surface_kind();
    // How much of the specular a crease can see, and how much of the environment. Both start
    // at one, which is what a surface with nothing to occlude it gets.
    var cavity = 1.0;
    var ambient_occlusion = 1.0;
    // How much of this fragment scatters. One everywhere but under an eye's cornea, which is a
    // clear dome over a chamber of fluid and carries no light sideways at all; the pre-pass
    // withholds the diffusion profile over exactly the same footprint, so the blur and the
    // shading agree about where the white of the eye stops.
    var scatter = 1.0;
    let view_depth_here = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    if kind == SURFACE_SKIN {
        metallic = 0.0;
        roughness = max(skin_region_roughness(roughness, emissive_sample), 0.04);
        // The pores, and then the creases the expression is making, both on the tangent-space
        // normal before it leaves tangent space.
        let t = base_tangent;
        let b = base_bitangent;
        var local = vec3<f32>(0.0, 0.0, 1.0);
        if material.maps.x != 0u {
            let z = sqrt(max(1.0 - dot(normal_xy, normal_xy), 0.0));
            local = normalize(vec3<f32>(normal_xy * material.params.z, z));
        }
        local = skin_micro_normal(local, uv, view_depth_here);
        local = skin_wrinkle_normal(local, uv);
        n = normalize(t * local.x + b * local.y + geometry_normal * local.z);
        tangent = normalize(t - n * dot(n, t));
        bitangent = cross(n, tangent) * in.world_tangent.w;
        // Cavity is the small stuff -- a pore, the line beside the nose -- and it darkens the
        // highlight rather than the ambient, which is the difference between it and occlusion.
        cavity = mix(1.0, occlusion_map_g, material.skin_detail.x);
        ambient_occlusion = mix(
            1.0,
            skin_specular_occlusion(max(dot(n, to_eye), 1e-4), occlusion_map, roughness),
            material.skin_detail.y,
        );
    } else if kind == SURFACE_EYE {
        // The cornea refracts the view onto the iris behind it, the pupil dilates, the limbus
        // darkens the iris where the tissue is thickest, and the sclera has veins in it.
        let centre = material.eye_pupil.xy;
        let radius = max(material.eye_iris.z, 1e-4);
        let iris_uv = eye_iris_uv(in.uv, view_tangent);
        let offset = iris_uv - centre;
        let distance_from_centre = length(offset);
        let r = distance_from_centre / radius;
        let warped = eye_pupil_warp(r);
        let sample_uv = centre + offset * (warped * radius / max(distance_from_centre, 1e-5));
        let iris = textureSampleGrad(
            emissive_texture,
            material_sampler,
            sample_uv,
            material_bias_gradient(material_uv_ddx),
            material_bias_gradient(material_uv_ddy),
        );
        // How much of this texel is cornea rather than sclera, with the limbus as the band
        // between them, and where it sits on the surface. Both are asked of the mesh's own uv
        // and not of the refracted one: the limbus is a ring on the eyeball, and the iris
        // slides under it rather than carrying it along. `eye_iris_coverage` is the same
        // function the pre-pass keeps the subsurface blur off the cornea with.
        let limbus = max(material.eye_iris.w, 1e-5);
        let on_surface = length(in.uv - centre);
        let iris_mask = eye_iris_coverage(in.uv);
        // The limbus itself: a soft dark ring where the cornea meets the sclera and the
        // tissue is at its thickest, which reads as a dark rim however light the eye is.
        let limbus_dark = 1.0 - 0.85 * smoothstep(radius - limbus * 2.0, radius, on_surface);
        // The pupil is a hole into a dark chamber, wherever the dilation has put it.
        let pupil = clamp(material.eye_pupil.z, 1e-3, 0.95);
        let pupil_open = smoothstep(pupil * 0.9, pupil * 1.1, r);
        // The caustic: light entering the cornea is focused onto the far side of the iris from
        // where it came in, which is the bright crescent every eye has and no flat iris texture
        // does. Following the cheap form Jimenez and von der Pahlen give in "Next Generation
        // Character Rendering" (GDC 2013): the refracted light direction across the iris, and
        // nothing inside the pupil, which is a hole and cannot be lit.
        let light_tangent = normalize(vec2<f32>(
            dot(-frame.light_direction.xyz, base_tangent),
            dot(-frame.light_direction.xyz, base_bitangent),
        ) + vec2<f32>(1e-6, 0.0));
        let towards = offset / max(distance_from_centre, 1e-5);
        let caustic = material.eye_pupil.w
            * clamp(dot(towards, -light_tangent), 0.0, 1.0)
            * pupil_open
            * iris_mask;
        var iris_colour = iris.rgb * limbus_dark * pupil_open;
        iris_colour += iris_colour * caustic;
        // The sclera: the base colour, with the veins the clearcoat slot carries.
        let vein = textureSampleGrad(
            clearcoat_texture,
            material_sampler,
            uv,
            material_bias_gradient(material_uv_ddx),
            material_bias_gradient(material_uv_ddy),
        ).r;
        let veined = albedo.rgb * mix(
            vec3<f32>(1.0),
            vec3<f32>(0.72, 0.22, 0.2),
            clamp(vein * material.character.z, 0.0, 1.0),
        );
        albedo = vec4<f32>(mix(veined, iris_colour, iris_mask), albedo.a);
        metallic = 0.0;
        // The cornea is wet glass over the iris, whatever roughness the white of the eye was
        // given: the one small hard highlight it holds is most of what makes an eye look alive,
        // and a sclera's roughness spreads that highlight across the whole iris.
        roughness = mix(roughness, min(roughness, CORNEA_ROUGHNESS), iris_mask);
        // And it scatters nothing: the pre-pass keeps the blur off this footprint, and this
        // keeps the terminator wrap and the translucency off it too, so both tiers agree.
        scatter = 1.0 - iris_mask;
    } else if kind == SURFACE_TEETH {
        // A tooth scatters, and a molar behind a closed lip scatters light that is not there.
        // Without this the back of the mouth glows, which is the one thing that gives a
        // digital head away at any distance.
        let back = smoothstep(material.character_extra.x, material.character_extra.y, in.uv.y);
        albedo = vec4<f32>(albedo.rgb * (1.0 - material.character.w * back), albedo.a);
        metallic = 0.0;
    } else if kind == SURFACE_TEARLINE {
        // The wet strip where the lid meets the eye: a specular highlight and nothing else, so
        // it has no albedo to contribute and is as smooth as water is.
        albedo = vec4<f32>(vec3<f32>(0.0), albedo.a);
        metallic = 0.0;
        roughness = 0.03;
    }
    var out: MaterialSurface;
    out.uv = uv;
    out.geometry_normal = geometry_normal;
    out.base_tangent = base_tangent;
    out.base_bitangent = base_bitangent;
    out.to_eye = to_eye;
    out.albedo = albedo;
    out.metallic = metallic;
    out.roughness = roughness;
    out.occlusion_map = occlusion_map;
    out.normal = n;
    out.tangent = tangent;
    out.bitangent = bitangent;
    out.emissive_map = emissive_map;
    out.coat = coat;
    out.sheen = sheen;
    out.layer_map = layer_map;
    out.kind = kind;
    out.cavity = cavity;
    out.ambient_occlusion = ambient_occlusion;
    out.scatter = scatter;
    return out;
}

fn shade_lit(in: VertexOut, front_facing: bool, screen_ao: f32) -> vec4<f32> {
    let surface_in = material_surface(in, front_facing);
    let kind = surface_in.kind;
    if kind == SURFACE_EYE_OCCLUSION {
        // A shell over the eye that only darkens. It writes no colour at all and an alpha that
        // is how much of the eye behind it to take away, so ordinary alpha blending leaves
        // `dst * (1 - a)`: a multiply, from a pass that has no multiply blend in it. The lid's
        // contact shadow is a soft thing that a shadow map at this scale never resolves, and
        // this is what stands in for it.
        return vec4<f32>(0.0, 0.0, 0.0, clamp(material.character.w * (1.0 - surface_in.occlusion_map) * surface_in.albedo.a, 0.0, 1.0));
    }
    let uv = surface_in.uv;
    let geometry_normal = surface_in.geometry_normal;
    let to_eye = surface_in.to_eye;
    var albedo = surface_in.albedo;
    var metallic = surface_in.metallic;
    var roughness = surface_in.roughness;
    // Written so a white occlusion map gives exactly 1.
    @if(!FOLIAGE)
    let occlusion = (1.0 + (surface_in.occlusion_map - 1.0) * material.params.w) * screen_ao;
    // How much of the sky this part of the plant sees, which its mesh says.
    @if(FOLIAGE)
    let open = mix(1.0, clamp(in.uv1.x, 0.0, 1.0), foliage.leaf.y);
    @if(FOLIAGE)
    let occlusion = (1.0 + (surface_in.occlusion_map - 1.0) * material.params.w) * screen_ao * open;
    var n = surface_in.normal;
    let tangent = surface_in.tangent;
    let bitangent = surface_in.bitangent;
    let emissive_map = surface_in.emissive_map;
    let coat = surface_in.coat;
    let sheen = surface_in.sheen;
    let layer_map = surface_in.layer_map;
    let cavity = surface_in.cavity;
    let ambient_occlusion = surface_in.ambient_occlusion;
    let scatter = surface_in.scatter;

    // The decals whose box holds this fragment, painted onto it before anything is lit: a
    // decal is a change to the surface, not a layer of paint over the light on it. A view
    // model takes none: it is wherever the eye is, which is often inside the wall the decal
    // was painted on.
    @if(TIER_FULL && !LEAN)
    if frame.light_counts.z > 0u && !material_is_view_model() {
        let painted = apply_decals(
            in.clip_position,
            in.world_position,
            geometry_normal,
            tangent,
            bitangent,
            albedo,
            roughness,
            metallic,
            n,
        );
        albedo = painted.albedo;
        roughness = painted.roughness;
        metallic = painted.metallic;
        n = painted.normal;
    }
    // The weather on the surface: how wet it is here, what has pooled in it, and what snow is
    // lying on it (`common/surface_state.wgsl`). After the decals, because a decal is a change
    // to the surface and the weather is on top of whatever the surface has become; before the
    // debug views, so that Albedo and Normals show what is really being shaded.
    //
    // A material opts out with `weather: false`, and skin, eyes, teeth and hair never take it.
    // A scene with no surface state gets a function that returns its arguments.
    // The ground's wetness is the ground's: a plant standing by the water is as wet as the rain
    // makes it.
    @if(!FOLIAGE)
    let soaked = 1.0;
    @if(FOLIAGE)
    let soaked = clamp(frame.surface_weather.y, 0.0, 1.0);
    let weather = weather_surface(
        in.world_position,
        geometry_normal,
        n,
        albedo.rgb,
        roughness,
        metallic,
        to_eye,
        normalize(-frame.light_direction.xyz),
        material_porosity(),
        soaked,
    );
    albedo = vec4<f32>(weather.albedo, albedo.a);
    // What a thermal imager sees: the surface by how warm it is, with the entity's heat where a
    // tint would be.
    @if(TIER_FULL && !LEAN)
    if frame.debug.x == THERMAL_VIEW {
        let seen = thermal_surface(
            in.clip_position,
            in.world_position,
            weather.normal,
            albedo.rgb,
            weather.metallic,
            thermal_heat(in.appearance.w),
            in.appearance.x,
        );
        return vec4<f32>(seen, albedo.a);
    }
    // The appearance override's tint, on the surface as the weather left it.
    albedo = vec4<f32>(apply_appearance(albedo.rgb, in.appearance), albedo.a);
    roughness = weather.roughness;
    metallic = weather.metallic;
    n = weather.normal;
    // Lighting Only (24) and Detail Lighting (25): the light on plain grey surfaces, the
    // first with the mesh's own normals, the second with the normal maps.
    @if(!LEAN)
    let lighting_view = frame.debug.x == 24u || frame.debug.x == 25u;
    @if(!LEAN)
    if lighting_view {
        albedo = vec4<f32>(vec3<f32>(0.5), albedo.a);
        metallic = 0.0;
        if frame.debug.x == 24u {
            n = geometry_normal;
        }
    }
    @if(!LEAN)
    if frame.debug.x != 0u && !lighting_view {
        return vec4<f32>(debug_color(in, albedo.rgb, n), albedo.a);
    }
    let v = normalize(frame.camera_position.xyz - in.world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);

    // The reflectance of the base slab: the index of refraction and KHR_materials_specular
    // where the material said so, tinted by a thin film where it has one. The defaults are
    // the 0.04 this line used to hard-code.
    // The cavity darkens the reflection rather than the light: a pore is a hole the highlight
    // does not reach into, and dimming F0 is how that is said.
    var f0 = material_f0(albedo.rgb, metallic) * cavity;
    // Water's Fresnel over the material's, where the weather put water on it.
    f0 = weathered_f0(f0, weather);
    let film = material_iridescence(layer_map);
    if film.x > 0.0 {
        let n_dot_v_film = max(dot(n, v), 1e-4);
        f0 = mix(f0, iridescent_f0(f0, n_dot_v_film, material.iridescence.y, film.y), film.x);
    }
    // A surface whose normal varies quickly across a pixel is, to that pixel, a rougher one:
    // filtering the roughness by that variation is what stops a specular edge shimmering.
    let shading_roughness = filter_roughness(n, roughness);

    let anisotropy = material_anisotropy(layer_map);
    var surface: LayeredSurface;
    surface.normal = n;
    surface.albedo = albedo.rgb;
    surface.metallic = metallic;
    surface.roughness = shading_roughness;
    surface.f0 = f0;
    // The anisotropy's own direction, turned within the tangent plane.
    surface.tangent = normalize(tangent * anisotropy.x + bitangent * anisotropy.y);
    surface.bitangent = cross(n, surface.tangent);
    surface.anisotropy = anisotropy.z;
    surface.clearcoat = coat.x;
    surface.clearcoat_roughness = coat.y;
    // A coat follows the geometry, not the base slab's normal map: lacquer is smooth over the
    // bumps under it, which is most of why a coated surface reads as coated.
    surface.clearcoat_normal = geometry_normal;
    surface.sheen_color = sheen.rgb;
    surface.sheen_roughness = sheen.a;
    surface.lobe_ratio = material.skin_lobes.x;
    surface.fuzz_bias = select(0.0, material.skin_detail.w, kind == SURFACE_SKIN);
    @if(TIER_FULL)
    surface.lobe_mix = select(0.0, material.skin_lobes.y, kind == SURFACE_SKIN);
    // One lobe on a tier that counts its instructions, at the roughness the two would have
    // averaged to. The highlight is in the right place and the skirt around it is not there.
    @if(!TIER_FULL)
    surface.lobe_mix = 0.0;
    @if(!TIER_FULL)
    if kind == SURFACE_SKIN {
        surface.roughness = mix(
            surface.roughness,
            surface.roughness * material.skin_lobes.x,
            material.skin_lobes.y,
        );
    }

    let layered = material_layers() != 0u;
    // Toon shading, where the scene has it: a standard surface that has not opted out takes
    // the banded light instead of the lobes, every light at once (`toon_direct`). Skin, eyes
    // and teeth stay what they are.
    let toon = toon_on() && kind == SURFACE_STANDARD && material.character_extra.w < 0.5;
    var toon_visibility = 1.0;
    // The main light's shadow, looked up in one place for everything below that wants it. Each
    // look-up is inlined whole, soft filter and all, and four of them cost an Apple GPU a
    // seventh of the pass in registers whichever one ran (docs/perf.md, *The forward pass on
    // the iPhone*).
    var sun = vec3<f32>(1.0);
    if !toon || weather.snow > 0.0 || material_scatters() {
        @if(!FOLIAGE)
        sun = main_light_shadow(in.clip_position, in.world_position, geometry_normal, n_dot_l, view_depth);
        @if(FOLIAGE)
        sun = leaf_light_shadow(in.clip_position, in.world_position, geometry_normal, n_dot_l, view_depth, foliage.leaf.x);
    }
    var direct: vec3<f32>;
    if toon {
        // Looked up a little further out along the normal than the physical shading does
        // (`toon_main_light_shadow`), and believed as far as the triangle under the pixel is
        // sure to face the light (`toon_shadow_trust`).
        let lean = toon_facet_lean(in.world_position, geometry_normal);
        let main_shadow = toon_main_light_shadow(
            in.clip_position,
            in.world_position,
            geometry_normal,
            n_dot_l,
            view_depth,
        );
        toon_visibility = max(main_shadow.r, max(main_shadow.g, main_shadow.b));
        direct = toon_direct(
            in.clip_position,
            in.world_position,
            n,
            v,
            albedo.rgb,
            metallic,
            shading_roughness,
            main_shadow,
            geometry_normal,
            lean,
        );
    } else if layered {
        direct = layered_light_contribution(surface, v, l, frame.light_color.rgb)
            * sun;
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += layered_light_contribution(surface, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb);
        }
    } else {
        direct = light_contribution(n, v, l, frame.light_color.rgb, albedo.rgb, metallic, shading_roughness, f0)
            * sun;
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo.rgb, metallic, shading_roughness, f0);
        }
        // The sun through the leaf, and what is deep in a crown seeing less of either.
        @if(FOLIAGE)
        if foliage.leaf.x > 0.0 {
            direct += leaf_light(n, v, l, frame.light_color.rgb, albedo.rgb, foliage.leaf.x) * sun;
        }
        @if(FOLIAGE)
        direct *= mix(1.0, open, 0.5);
    }
    @if(!BARE)
    if frame.light_counts.y > 0u && !toon {
        let range = cluster_range(cluster_of(in.clip_position, in.world_position));
        // The same branch the directional lights took: a lamp or a panel has to see the
        // layers too, or a portrait lit by a softbox is shaded as though it had none.
        //
        // Taken once, outside the loop, rather than once a light. Inside it, both paths shared
        // one loop body and the layered surface stayed live across every light of every plain
        // material: the forward pass of `many_lights`, which has no layered material, was
        // 0.17 ms dearer at 1080p for it (docs/perf.md, *Many lights at 1080p*).
        if layered {
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                direct += layered_local_light_contribution(surface, light, in.world_position, v);
            }
        } else {
            for (var i = 0u; i < range.y; i++) {
                let light = local_light(cluster_light(range.x + i));
                direct += local_light_contribution(light, in.world_position, n, v, albedo.rgb, metallic, shading_roughness, f0);
            }
        }
    }

    // The environment's light, or without one a hemisphere ambient: brighter from above, dimmer
    // from below. Occlusion only darkens this.
    // The reflection is the same one whichever answers, so it is looked up once, as the sun is.
    let reflected = ambient_specular(in.clip_position, in.world_position, n, v, roughness, f0);
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient_with(reflected, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 || has_atmosphere() {
        ambient = environment_light_with(reflected, n, v, albedo.rgb, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
            + reflected;
    }
    // The dynamic probes, where they reach, over whichever of those answered.
    // Skin's specular occlusion applies here rather than to the reflection alone, because a
    // forward pass has one ambient term and not two: what a crease cannot see, it cannot see.
    ambient = dynamic_ambient(ambient, in.clip_position, in.world_position, n, v, albedo.rgb, metallic, shading_roughness, f0)
        * occlusion
        * ambient_occlusion;

    // A surface light goes into rather than off: what came through the thin parts, and --
    // where there is no screen-space blur to do it across a neighbourhood -- the terminator
    // softened and reddened in place.
    if material_scatters() && scatter > 0.0 {
        let thickness = material_thickness(layer_map) * material_thickness_scale();
        var scattered = translucency(n, v, l, frame.light_color.rgb, thickness);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            scattered += translucency(
                n,
                v,
                normalize(-frame.extra_directions[i].xyz),
                frame.extra_colors[i].rgb,
                thickness,
            );
        }
        @if(!TIER_FULL)
        scattered += wrap_diffuse(dot(n, l), frame.light_color.rgb, albedo.rgb)
            * sun;
        direct += scattered * scatter;
    }

    var color = direct * PI + ambient + material_emissive_factor() * emissive_map;
    if toon {
        // The rim, only where the geometry curves away: how fast its normal turns across a
        // pixel is what tells a silhouette from a floor seen edge on.
        let curvature = length(dpdx(geometry_normal)) + length(dpdy(geometry_normal));
        color += toon_rim(n, v, curvature, toon_visibility, albedo.rgb);
    }
    // Snow on top: the light that went into the crystals and came back out around the
    // terminator, and the facets catching the sun. Both are light the surface adds rather than
    // reflects, so they go on the colour and not into the lobes.
    if weather.snow > 0.0 {
        color += snow_wrap(n, l, frame.light_color.rgb, weather.snow)
            * sun;
        color += frame.light_color.rgb * weather.sparkle;
    }
    var alpha = albedo.a;

    // Transmission: what is behind the surface, refracted, dimmed by Beer-Lambert over the
    // distance it travelled through the volume, and tinted by the base colour. It replaces
    // the diffuse rather than adding to it, because the light that goes through is the light
    // that did not scatter back.
    let transmission = material_transmission(layer_map);
    if transmission > 0.0 {
        let thickness = material_thickness(layer_map);
        let behind = scene_behind(in.clip_position, n, v, shading_roughness, thickness);
        var through = behind * albedo.rgb;
        if material.volume.w > 0.5 {
            // Beer-Lambert over the path through the volume. A thin surface -- a window pane
            // -- has no thickness and so nothing to absorb in.
            through *= exp(-material.volume.rgb * max(thickness, 0.0));
        }
        color = mix(color, through + material_emissive_factor() * emissive_map, transmission);
        // A transmissive surface is opaque to the blend: what is behind it is already in the
        // colour, so letting the target show through as well would count it twice.
        alpha = mix(alpha, 1.0, transmission);
    }
    // The air between here and the camera: what it scattered in, and what is left of what
    // started here. A hill ten kilometres off is blue because of this and nothing else.
    let haze = aerial_haze(in.clip_position, view_depth);
    color = color * haze.a + haze.rgb;
    // And the fog nearer than that: the two are the same idea at two scales, and a scene can
    // have both -- mist in the valley under a hazy sky.
    let fog = fog_at(in.clip_position, in.world_position, view_depth);
    color = color * fog.a + fog.rgb;
    if kind == SURFACE_TEARLINE {
        // Specular only: the strip is as opaque as it is bright, so where there is no highlight
        // there is no strip. A wet edge is a highlight and nothing else, and a tearline that
        // showed itself where the light is not would be a grey line along the lid.
        alpha = clamp(luminance(color) * albedo.a, 0.0, 1.0);
    }
    // The scatter split: what this pixel is worth before the blur moves it about.
    //
    // The blur runs across the lit frame, so without this it carries the albedo with it and a
    // painted edge -- a lip against a cheek -- is dragged millimetres sideways along with the
    // light. Dividing by the root of the albedo here and multiplying by it again once the blur
    // is done leaves a pixel that scattered nowhere exactly as it was and tints one that moved
    // half by where the light went in and half by where it came out, so what crosses the edge
    // is the root of the contrast rather than all of it. `material_subsurface_code_at` is the
    // same test the pre-pass marks the pixel with, so the two undo each other exactly; on the
    // Downlevel tier there is no blur to undo and this does not happen at all.
    @if(TIER_FULL)
    if material_subsurface_code_at(in.uv) > 0.0 {
        color /= material_scatter_albedo(uv, in.uv1);
    }
    return vec4<f32>(color, alpha);
}

// A 4x4 ordered dither: the threshold a pixel has to beat to be kept. Ordered rather than
// random because a replay has to repeat, and the temporal filter resolves a fixed pattern as
// readily as a moving one whenever the camera is moving at all.
fn dither_threshold(pixel: vec2<f32>) -> f32 {
    let x = u32(pixel.x) & 3u;
    let y = u32(pixel.y) & 3u;
    var bayer = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    return (bayer[y * 4u + x] + 0.5) / 16.0;
}

// Whether a fading draw keeps this pixel. A model crossing between two levels of detail draws
// both, one keeping `fade` of the pixels and the other the rest, so between them they cover
// the silhouette exactly once; an appearance override's opacity keeps its share of the cells
// first (common/appearance.wgsl), turned by the frame's dither phase (`frame.debug.y`).
//
// Every entry point asks before it shades and discards after, where it always did. Asked
// after the shading, an Apple M2's Metal compiler (Phase 100A2) answered as if the draw were
// not fading at all, some builds and not others: the finer level of a crossover drew whole
// and the coarser one not at all, in the forward pass and over the pre-pass's depth alike.
fn lod_keeps(in: VertexOut) -> bool {
    if in.fade >= 1.0 && in.coverage.x <= 0.0 {
        return true;
    }
    return coverage_keeps(
        dither_threshold(in.clip_position.xy),
        in.fade,
        in.coverage,
        f32(frame.debug.y),
    );
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let colour = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if !keeps {
        discard;
    }
    return colour;
}

// Transparent surfaces aren't in the depth pre-pass, so screen-space occlusion doesn't apply.
@fragment
fn fs_transparent(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let colour = shade_lit(in, front_facing, 1.0);
    if !keeps {
        discard;
    }
    return colour;
}

// Cuts out texels below the alpha cutoff, after shading (so sampling stays in uniform
// control flow).
@fragment
fn fs_masked(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let color = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if color.a < material.alpha.x || !keeps {
        discard;
    }
    return color;
}

// Base color plus emissive, without lighting.
@fragment
fn fs_unlit(in: VertexOut) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    texture_feedback(in.clip_position.xy);
    @if(MATERIAL_GRAPH)
    let unlit = graph_unlit(in);
    @if(MATERIAL_GRAPH)
    let albedo = unlit.albedo;
    @if(MATERIAL_GRAPH)
    let emissive_map = unlit.emissive;
    @if(!MATERIAL_GRAPH)
    let albedo = material_albedo(in.uv, in.uv1);
    @if(!MATERIAL_GRAPH)
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, in.uv, in.uv1).rgb;
    if frame.debug.x == 24u || frame.debug.x == 25u {
        // An unlit surface catches no light: in the lighting views it is plain grey.
        return vec4<f32>(vec3<f32>(0.5), albedo.a);
    }
    if frame.debug.x != 0u {
        if !keeps {
            discard;
        }
        return vec4<f32>(debug_color(in, albedo.rgb, normalize(in.world_normal)), albedo.a);
    }
    if !keeps {
        discard;
    }
    let tinted = apply_appearance(albedo.rgb, in.appearance);
    return vec4<f32>(tinted + material_emissive_factor() * emissive_map, albedo.a);
}

// The same three entry points, with the depth test forced before the shader runs, for the
// pipelines that draw over the pre-pass's depth (`forward_entry` in renderer.rs). Texture
// streaming's feedback writes a storage buffer, and a fragment shader that writes one would
// otherwise have its depth test moved after it and be run for every fragment the pre-pass's
// depth hides. These pipelines write no depth, so testing first changes nothing in the
// picture; the bodies are the entry points' above, word for word.
@if(EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_main_early(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let colour = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if !keeps {
        discard;
    }
    return colour;
}

@if(EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_masked_early(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let color = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if color.a < material.alpha.x || !keeps {
        discard;
    }
    return color;
}

@if(EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_unlit_early(in: VertexOut) -> @location(0) vec4<f32> {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    texture_feedback(in.clip_position.xy);
    @if(MATERIAL_GRAPH)
    let unlit = graph_unlit(in);
    @if(MATERIAL_GRAPH)
    let albedo = unlit.albedo;
    @if(MATERIAL_GRAPH)
    let emissive_map = unlit.emissive;
    @if(!MATERIAL_GRAPH)
    let albedo = material_albedo(in.uv, in.uv1);
    @if(!MATERIAL_GRAPH)
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, in.uv, in.uv1).rgb;
    if frame.debug.x == 24u || frame.debug.x == 25u {
        return vec4<f32>(vec3<f32>(0.5), albedo.a);
    }
    if frame.debug.x != 0u {
        if !keeps {
            discard;
        }
        return vec4<f32>(debug_color(in, albedo.rgb, normalize(in.world_normal)), albedo.a);
    }
    if !keeps {
        discard;
    }
    let tinted = apply_appearance(albedo.rgb, in.appearance);
    return vec4<f32>(tinted + material_emissive_factor() * emissive_map, albedo.a);
}

// The overdraw debug view: every fragment of every surface adds the same small amount, with
// depth testing off, so bright areas are drawn many times over.
@fragment
fn fs_overdraw(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.1, 0.05, 0.02, 1.0);
}

// ----- the deferred pipeline's G-buffer pass (Phase 72, ADR 0069) -----------------------------
//
// Built only into the deferred pipeline's own copy of this shader (`deferred.rs`): the forward
// pipelines never see `DEFERRED`, so nothing here can move a forward pixel.
//
// `surface_inputs` is the first half of `shade_lit`: the material resolved into a surface,
// every map, the parallax, the detail normal, skin's pores and wrinkles and the eye's iris,
// and the derivatives toon needs, stopping where the decals begin. The decals and the weather
// are the surface pass's (deferred_surface.wgsl) and everything after them is the lighting
// pass's (deferred_lighting.wgsl).

@if(DEFERRED)
struct GBufferOut {
    @location(0) gb0: u32,
    @location(1) gb1: u32,
    @location(2) gb2: u32,
    @location(3) gb3: u32,
    @location(4) gb4: u32,
    @location(5) emissive: vec4<f32>,
};

@if(DEFERRED)
struct GBufferInputs {
    surface: GSurface,
    emissive: vec3<f32>,
    alpha: f32,
};

// The material's surface at a fragment, packed for the G-buffer: `material_surface`, which
// `shade_lit` lights in the forward pipeline, with toon's derivatives and the shading model.
@if(DEFERRED)
fn surface_inputs(in: VertexOut, front_facing: bool) -> GBufferInputs {
    let m = material_surface(in, front_facing);
    let kind = m.kind;
    var model = MODEL_STANDARD;
    if kind == SURFACE_SKIN {
        model = MODEL_SKIN;
    } else if kind == SURFACE_EYE {
        model = MODEL_EYE;
    }
    // Toon's two screen-derivative terms, where the derivatives are: the normal's lean against
    // its facet (which gates the shadow) and how fast the geometry normal turns across a pixel
    // (which gates the rim). The lighting pass bands every light with them as forward does.
    let toon = toon_on() && kind == SURFACE_STANDARD && material.character_extra.w < 0.5;
    var lean = 0.0;
    var curvature = 0.0;
    if toon {
        lean = toon_facet_lean(in.world_position, m.geometry_normal);
        curvature = length(dpdx(m.geometry_normal)) + length(dpdy(m.geometry_normal));
        model = MODEL_TOON;
    }
    // The appearance override's tint. Forward lays it over the weathered surface; here it goes
    // on before the surface pass's weather, which only a tinted, weathered surface can tell.
    let albedo = vec4<f32>(apply_appearance(m.albedo.rgb, in.appearance), m.albedo.a);

    var out: GBufferInputs;
    var s: GSurface;
    s.albedo = albedo.rgb;
    // Without the screen's occlusion: the lighting pass multiplies that in, as forward does.
    s.occlusion = 1.0 + (m.occlusion_map - 1.0) * material.params.w;
    s.normal = m.normal;
    // The roughness as the material has it, and specular anti-aliasing's kernel, here where
    // the derivatives are: the lighting pass widens the roughness of the direct light by it and
    // shades the ambient with the roughness as it is, as forward does.
    s.roughness = m.roughness;
    s.kernel = gb_specular_kernel(m.normal);
    s.geometry_normal = m.geometry_normal;
    s.metallic = m.metallic;
    // The dielectric F0 (`material_f0`'s scalar part), with skin's cavity in it: the specular
    // colour comes back from the material table.
    s.specular = material.sheen.w * material.layers.w * m.cavity;
    s.p0 = 0.0;
    s.p1 = 0.0;
    if model == MODEL_STANDARD {
        s.p0 = m.coat.x;
        s.p1 = m.coat.y;
    } else if model == MODEL_TOON {
        s.p0 = lean;
        s.p1 = curvature / GB_CURVATURE_RANGE;
    } else if model == MODEL_SKIN {
        s.p0 = m.ambient_occlusion;
    } else if model == MODEL_EYE {
        s.p1 = m.scatter;
    }
    // Light through the thin parts, as the transmittance forward's `translucency` takes from
    // the thickness.
    s.p2 = exp(-max(material_thickness(m.layer_map) * material_thickness_scale(), 0.0) * 4.0);
    s.model = model;
    s.flags = select(0u, GB_FLAG_VIEW_MODEL, material_is_view_model())
        | select(GB_FLAG_BACK_FACE, 0u, front_facing);
    s.snow = 0.0;
    s.slot = material.maps.z;
    out.surface = s;
    out.emissive = material_emissive_factor() * m.emissive_map;
    out.alpha = albedo.a;
    return out;
}

@if(DEFERRED)
fn gbuffer_out(s: GSurface, emissive: vec3<f32>) -> GBufferOut {
    var out: GBufferOut;
    out.gb0 = gb_pack_0(s);
    out.gb1 = gb_pack_1(s);
    out.gb2 = gb_pack_2(s);
    out.gb3 = gb_pack_3(s);
    out.gb4 = gb_pack_4(s);
    out.emissive = vec4<f32>(emissive, 1.0);
    return out;
}

// An unlit surface: its base colour and emissive, which the lighting pass adds and leaves.
@if(DEFERRED)
fn unlit_inputs(in: VertexOut) -> GBufferOut {
    texture_feedback(in.clip_position.xy);
    @if(MATERIAL_GRAPH)
    let unlit = graph_unlit(in);
    @if(MATERIAL_GRAPH)
    let albedo = unlit.albedo;
    @if(MATERIAL_GRAPH)
    let emissive_map = unlit.emissive;
    @if(!MATERIAL_GRAPH)
    let albedo = material_albedo(in.uv, in.uv1);
    @if(!MATERIAL_GRAPH)
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, in.uv, in.uv1).rgb;
    var s: GSurface;
    s.albedo = apply_appearance(albedo.rgb, in.appearance);
    s.occlusion = 1.0;
    s.normal = normalize(in.world_normal);
    s.roughness = 1.0;
    s.kernel = 0.0;
    s.geometry_normal = s.normal;
    s.metallic = 0.0;
    s.specular = 0.0;
    s.p0 = 0.0;
    s.p1 = 0.0;
    s.p2 = 0.0;
    s.model = MODEL_UNLIT;
    s.flags = 0u;
    s.snow = 0.0;
    s.slot = material.maps.z;
    return gbuffer_out(s, material_emissive_factor() * emissive_map);
}

@if(DEFERRED)
@fragment
fn fs_gbuffer(in: VertexOut, @builtin(front_facing) front_facing: bool) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let inputs = surface_inputs(in, front_facing);
    if !keeps {
        discard;
    }
    return gbuffer_out(inputs.surface, inputs.emissive);
}

@if(DEFERRED)
@fragment
fn fs_gbuffer_masked(in: VertexOut, @builtin(front_facing) front_facing: bool) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let inputs = surface_inputs(in, front_facing);
    if inputs.alpha < material.alpha.x || !keeps {
        discard;
    }
    return gbuffer_out(inputs.surface, inputs.emissive);
}

@if(DEFERRED)
@fragment
fn fs_gbuffer_unlit(in: VertexOut) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let out = unlit_inputs(in);
    if !keeps {
        discard;
    }
    return out;
}

// The same, with the depth test forced first for texture streaming's feedback writes, as the
// forward pass's `_early` entry points are.
@if(DEFERRED && EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_gbuffer_early(in: VertexOut, @builtin(front_facing) front_facing: bool) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let inputs = surface_inputs(in, front_facing);
    if !keeps {
        discard;
    }
    return gbuffer_out(inputs.surface, inputs.emissive);
}

@if(DEFERRED && EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_gbuffer_masked_early(in: VertexOut, @builtin(front_facing) front_facing: bool) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let inputs = surface_inputs(in, front_facing);
    if inputs.alpha < material.alpha.x || !keeps {
        discard;
    }
    return gbuffer_out(inputs.surface, inputs.emissive);
}

@if(DEFERRED && EARLY_FEEDBACK)
@fragment @early_depth_test(force)
fn fs_gbuffer_unlit_early(in: VertexOut) -> GBufferOut {
    let keeps = lod_keeps(in);
    material_screen_gradients(in.uv, in.uv1);
    let out = unlit_inputs(in);
    if !keeps {
        discard;
    }
    return out;
}
