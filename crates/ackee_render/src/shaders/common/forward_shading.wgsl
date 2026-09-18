// Surface shading shared by meshes (forward.wgsl) and foliage (foliage.wgsl): the vertex
// stage's output, lit metallic-roughness shading with glTF texture maps, and the fragment
// entry points per material template. Include after common/material.wgsl and
// common/lighting.wgsl.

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
#ifdef RAY_QUERY
        case 8u: {
            // The denoised reflections on their own, black where nothing was traced.
            return traced_radiance(in.clip_position).rgb;
        }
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
#endif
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
#ifdef TIER_FULL
    let size = vec2<f32>(textureDimensions(scene_colour));
    let uv = clip_position.xy / size;
    // The exit point, projected: where the bent ray comes out, in screen space.
    let offset = (frame.view_proj * vec4<f32>(exit, 0.0)).xy * vec2<f32>(0.5, -0.5);
    let base = clamp(uv + offset, vec2<f32>(0.0), vec2<f32>(1.0));
    let spread = roughness * roughness * 24.0;
    if spread < 0.5 {
        return textureLoad(scene_colour, vec2<i32>(base * size), 0).rgb;
    }
    // Eight taps on a ring, which is enough for frosted glass and cheap enough for a pane.
    var sum = textureLoad(scene_colour, vec2<i32>(base * size), 0).rgb;
    for (var i = 0; i < 8; i++) {
        let angle = f32(i) * 0.7853981634;
        let tap = base + vec2<f32>(cos(angle), sin(angle)) * spread / size;
        sum += textureLoad(
            scene_colour,
            clamp(vec2<i32>(tap * size), vec2<i32>(0), vec2<i32>(size) - 1),
            0,
        ).rgb;
    }
    return sum / 9.0;
#else
    // No copy of the frame on this tier: the environment in the refracted direction, which is
    // right for a sky behind glass and wrong for a wall behind it.
    let mip = roughness * frame.environment.y;
    return textureSampleLevel(environment_specular, environment_sampler, refracted, mip).rgb
        * frame.environment.x;
#endif
}

// Lit shading. Back faces (of double-sided materials) shade with the normal flipped.
// `screen_ao` darkens ambient light (screen-space ambient occlusion; 1 for none).
fn shade_lit(in: VertexOut, front_facing: bool, screen_ao: f32) -> vec4<f32> {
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
    let occlusion_map = material_map(occlusion_texture, MAP_OCCLUSION, uv, in.uv1).r;
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, uv, in.uv1).rgb;
    // The layers, sampled here for the same reason: implicit-derivative sampling cannot sit
    // in a branch, and a material with no layers reads white maps and ignores them.
    let coat = material_clearcoat(uv, in.uv1);
    let sheen = material_sheen(uv, in.uv1);
    let layer_map = material_layer_map(uv, in.uv1);

    var metallic = material.params.x * metallic_roughness.b;
    var roughness = max(material_roughness_factor() * metallic_roughness.g, 0.04);
    // Written so a white occlusion map gives exactly 1.
    let occlusion = (1.0 + (occlusion_map - 1.0) * material.params.w) * screen_ao;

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
#ifdef TIER_FULL
    // The decals whose box holds this fragment, painted onto it before anything is lit: a
    // decal is a change to the surface, not a layer of paint over the light on it.
    if frame.light_counts.z > 0u {
        let painted = apply_decals(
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
#endif
    if frame.debug.x != 0u {
        return vec4<f32>(debug_color(in, albedo.rgb, n), albedo.a);
    }
    let v = normalize(frame.camera_position.xyz - in.world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);

    // The reflectance of the base slab: the index of refraction and KHR_materials_specular
    // where the material said so, tinted by a thin film where it has one. The defaults are
    // the 0.04 this line used to hard-code.
    var f0 = material_f0(albedo.rgb, metallic);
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

    let layered = material_layers() != 0u;
    var direct: vec3<f32>;
    if layered {
        direct = layered_light_contribution(surface, v, l, frame.light_color.rgb)
            * main_light_shadow(in.clip_position, in.world_position, geometry_normal, n_dot_l, view_depth);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += layered_light_contribution(surface, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb);
        }
    } else {
        direct = light_contribution(n, v, l, frame.light_color.rgb, albedo.rgb, metallic, shading_roughness, f0)
            * main_light_shadow(in.clip_position, in.world_position, geometry_normal, n_dot_l, view_depth);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo.rgb, metallic, shading_roughness, f0);
        }
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, in.world_position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, in.world_position, n, v, albedo.rgb, metallic, shading_roughness, f0);
        }
    }

    // The environment's light, or without one a hemisphere ambient: brighter from above, dimmer
    // from below. Occlusion only darkens this.
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.clip_position, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 || has_atmosphere() {
        ambient = environment_light(in.clip_position, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
            + ambient_specular(in.clip_position, in.world_position, n, v, roughness, f0);
    }
    // The dynamic probes, where they reach, over whichever of those answered.
    ambient = dynamic_ambient(ambient, in.clip_position, in.world_position, n, v, albedo.rgb, metallic, shading_roughness, f0) * occlusion;

    // A surface light goes into rather than off: what came through the thin parts, and --
    // where there is no screen-space blur to do it across a neighbourhood -- the terminator
    // softened and reddened in place.
    if material_scatters() {
        let thickness = material_thickness(layer_map) * material_thickness_scale();
        direct += translucency(n, v, l, frame.light_color.rgb, thickness);
        for (var i = 0u; i < frame.light_counts.x; i++) {
            direct += translucency(
                n,
                v,
                normalize(-frame.extra_directions[i].xyz),
                frame.extra_colors[i].rgb,
                thickness,
            );
        }
#ifndef TIER_FULL
        direct += wrap_diffuse(dot(n, l), frame.light_color.rgb, albedo.rgb)
            * main_light_shadow(in.clip_position, in.world_position, geometry_normal, n_dot_l, view_depth);
#endif
    }

    var color = direct * PI + ambient + material_emissive_factor() * emissive_map;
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
// the silhouette exactly once.
fn lod_keeps(in: VertexOut) -> bool {
    if in.fade >= 1.0 {
        return true;
    }
    let threshold = dither_threshold(in.clip_position.xy);
    // A positive fade keeps the cells below it; a negative one keeps the cells the matching
    // positive fade left, so the two levels of a crossover interleave exactly.
    if in.fade > 0.0 {
        return threshold < in.fade;
    }
    return threshold >= 1.0 + in.fade;
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let colour = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if !lod_keeps(in) {
        discard;
    }
    return colour;
}

// Transparent surfaces aren't in the depth pre-pass, so screen-space occlusion doesn't apply.
@fragment
fn fs_transparent(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let colour = shade_lit(in, front_facing, 1.0);
    if !lod_keeps(in) {
        discard;
    }
    return colour;
}

// Cuts out texels below the alpha cutoff, after shading (so sampling stays in uniform
// control flow).
@fragment
fn fs_masked(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let color = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if color.a < material.alpha.x || !lod_keeps(in) {
        discard;
    }
    return color;
}

// Base color plus emissive, without lighting.
@fragment
fn fs_unlit(in: VertexOut) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let albedo = material_albedo(in.uv, in.uv1);
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, in.uv, in.uv1).rgb;
    if frame.debug.x != 0u {
        return vec4<f32>(debug_color(in, albedo.rgb, normalize(in.world_normal)), albedo.a);
    }
    if !lod_keeps(in) {
        discard;
    }
    return vec4<f32>(albedo.rgb + material_emissive_factor() * emissive_map, albedo.a);
}

// The overdraw debug view: every fragment of every surface adds the same small amount, with
// depth testing off, so bright areas are drawn many times over.
@fragment
fn fs_overdraw(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.1, 0.05, 0.02, 1.0);
}
