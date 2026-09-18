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

// Lit shading. Back faces (of double-sided materials) shade with the normal flipped.
// `screen_ao` darkens ambient light (screen-space ambient occlusion; 1 for none).
fn shade_lit(in: VertexOut, front_facing: bool, screen_ao: f32) -> vec4<f32> {
    // Every map is sampled up front: implicit-derivative sampling can't sit in a branch.
    let albedo = material_albedo(in.uv, in.uv1);
    let normal_xy = material_map(normal_texture, MAP_NORMAL, in.uv, in.uv1).xy * 2.0 - 1.0;
    let metallic_roughness = material_map(metallic_roughness_texture, MAP_METALLIC_ROUGHNESS, in.uv, in.uv1);
    let occlusion_map = material_map(occlusion_texture, MAP_OCCLUSION, in.uv, in.uv1).r;
    let emissive_map = material_map(emissive_texture, MAP_EMISSIVE, in.uv, in.uv1).rgb;

    let metallic = material.params.x * metallic_roughness.b;
    let roughness = max(material_roughness_factor() * metallic_roughness.g, 0.04);
    // Written so a white occlusion map gives exactly 1.
    let occlusion = (1.0 + (occlusion_map - 1.0) * material.params.w) * screen_ao;

    var n = normalize(select(-in.world_normal, in.world_normal, front_facing));
    if material.maps.x != 0u {
        // Gram-Schmidt the interpolated tangent against the normal, then leave tangent space.
        let t = normalize(in.world_tangent.xyz - n * dot(n, in.world_tangent.xyz));
        let b = cross(n, t) * in.world_tangent.w;
        // Z from the unit length, before scaling (glTF scales X and Y only).
        let normal_z = sqrt(max(1.0 - dot(normal_xy, normal_xy), 0.0));
        let scaled = vec3<f32>(normal_xy * material.params.z, normal_z);
        n = normalize(t * scaled.x + b * scaled.y + n * scaled.z);
    }
    if frame.debug.x != 0u {
        return vec4<f32>(debug_color(in, albedo.rgb, n), albedo.a);
    }
    let v = normalize(frame.camera_position.xyz - in.world_position);
    let l = normalize(-frame.light_direction.xyz);
    let n_dot_l = max(dot(n, l), 0.0);
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);

    let f0 = mix(vec3<f32>(0.04), albedo.rgb, metallic);
    var direct = light_contribution(n, v, l, frame.light_color.rgb, albedo.rgb, metallic, roughness, f0)
        * shadow_factor(in.world_position, normalize(in.world_normal), n_dot_l, view_depth);
    for (var i = 0u; i < frame.light_counts.x; i++) {
        direct += light_contribution(n, v, normalize(-frame.extra_directions[i].xyz), frame.extra_colors[i].rgb, albedo.rgb, metallic, roughness, f0);
    }
    if frame.light_counts.y > 0u {
        let range = cluster_range(cluster_of(in.clip_position, in.world_position));
        for (var i = 0u; i < range.y; i++) {
            let light = local_light(cluster_light(range.x + i));
            direct += local_light_contribution(light, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
        }
    }

    // The environment's light, or without one a hemisphere ambient: brighter from above, dimmer
    // from below. Occlusion only darkens this.
    var ambient: vec3<f32>;
    if frame.probe_min.w > 0.0 {
        ambient = probe_ambient(in.clip_position, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
    } else if frame.environment.x > 0.0 {
        ambient = environment_light(in.clip_position, in.world_position, n, v, albedo.rgb, metallic, roughness, f0);
    } else {
        let sky = 0.6 + 0.4 * n.y;
        ambient = frame.ambient_color.rgb * sky * albedo.rgb * (1.0 - 0.5 * metallic)
            + ambient_specular(in.clip_position, in.world_position, n, v, roughness, f0);
    }
    // The dynamic probes, where they reach, over whichever of those answered.
    ambient = dynamic_ambient(ambient, in.clip_position, in.world_position, n, v, albedo.rgb, metallic, roughness, f0) * occlusion;

    let color = direct * PI + ambient + material_emissive_factor() * emissive_map;
    return vec4<f32>(color, albedo.a);
}

@fragment
fn fs_main(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    return shade_lit(in, front_facing, screen_occlusion(in.clip_position));
}

// Transparent surfaces aren't in the depth pre-pass, so screen-space occlusion doesn't apply.
@fragment
fn fs_transparent(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    return shade_lit(in, front_facing, 1.0);
}

// Cuts out texels below the alpha cutoff, after shading (so sampling stays in uniform
// control flow).
@fragment
fn fs_masked(in: VertexOut, @builtin(front_facing) front_facing: bool) -> @location(0) vec4<f32> {
    material_screen_gradients(in.uv, in.uv1);
    let color = shade_lit(in, front_facing, screen_occlusion(in.clip_position));
    if color.a < material.alpha.x {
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
    return vec4<f32>(albedo.rgb + material_emissive_factor() * emissive_map, albedo.a);
}

// The overdraw debug view: every fragment of every surface adds the same small amount, with
// depth testing off, so bright areas are drawn many times over.
@fragment
fn fs_overdraw(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(0.1, 0.05, 0.02, 1.0);
}
