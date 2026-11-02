// voxel_inject: the light every voxel of the clipmap sends back out, a thread per voxel.
//
// A voxel that holds a surface is lit like a Lambertian patch of it: the main light through its
// shadow cascades, every point and spot light whose range reaches it, and the light the surface
// emits. The result is radiance leaving the voxel, which the rays marched through the clipmap
// read; nothing here adds the sky, since a ray that misses everything samples the sky itself.
//
// Specular light is left out on purpose: a voxel stands for a patch of surface seen from every
// direction at once, and the diffuse part is what bounced light is made of.

import package::common::lighting::{PI, local_shadow, shadow_factor};
import package::common::voxel::{
    VOXEL_CASCADES, VOXEL_EMISSIVE, VOXEL_RESOLUTION, VoxelFrame, unpack_voxel_emissive,
    voxel_channel, voxel_index
};
import package::common::frame::{LocalLight, frame, local_light};

@group(1) @binding(0) var<uniform> voxel_frame: VoxelFrame;
@group(1) @binding(1) var<storage, read> voxels: array<u32>;
@group(1) @binding(2) var albedo_texture: texture_3d<f32>;
@group(1) @binding(3) var normal_texture: texture_3d<f32>;
@group(1) @binding(4) var radiance_texture: texture_storage_3d<rgba16float, write>;

// A light's diffuse contribution: its radiance times the cosine at the surface, with no
// specular term (see the note above).
fn diffuse_light(normal: vec3<f32>, to_light: vec3<f32>, radiance: vec3<f32>) -> vec3<f32> {
    return radiance * max(dot(normal, to_light), 0.0);
}

// A point or spot light at a voxel: the same falloff, cone and shadow the forward shader uses.
fn local_light_at(light: LocalLight, position: vec3<f32>, normal: vec3<f32>) -> vec3<f32> {
    let to_light = light.position_range.xyz - position;
    let distance_squared = max(dot(to_light, to_light), 1e-4);
    let range = light.position_range.w;
    if distance_squared > range * range {
        return vec3<f32>(0.0);
    }
    let direction = to_light * inverseSqrt(distance_squared);
    let ratio = distance_squared / (range * range);
    let window = clamp(1.0 - ratio * ratio, 0.0, 1.0);
    var attenuation = window * window / distance_squared * local_shadow(light, position, normal);
    if light.color.w > 0.5 {
        let cone = clamp(dot(-direction, light.direction.xyz) * light.spot.x + light.spot.y, 0.0, 1.0);
        attenuation *= cone * cone;
    }
    return diffuse_light(normal, direction, light.color.rgb * attenuation);
}

@compute @workgroup_size(4, 4, 4)
fn cs_inject(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= VOXEL_RESOLUTION || id.y >= VOXEL_RESOLUTION
        || id.z >= VOXEL_RESOLUTION * VOXEL_CASCADES {
        return;
    }
    let texel = vec3<i32>(id);
    let albedo = textureLoad(albedo_texture, texel, 0);
    if albedo.a < 0.5 {
        textureStore(radiance_texture, texel, vec4<f32>(0.0));
        return;
    }
    let cascade = id.z / VOXEL_RESOLUTION;
    let coord = vec3<u32>(id.x, id.y, id.z % VOXEL_RESOLUTION);
    let placement = voxel_frame.cascades[cascade];
    let normal = textureLoad(normal_texture, texel, 0).xyz;
    // The surface a voxel stands for lies somewhere inside it, so shading from the voxel's
    // middle would often sit just under the ground and shadow itself. Step a voxel out along
    // the normal, which is well inside the shadow maps' own tolerance.
    let position = placement.xyz + (vec3<f32>(coord) + vec3<f32>(0.5)) * placement.w
        + normal * placement.w;

    // The main light. A voxel behind the camera falls outside every shadow cascade and is lit
    // without a shadow; the cascades only reach 80 m ahead in any case.
    let to_sun = -frame.light_direction.xyz;
    let n_dot_l = max(dot(normal, to_sun), 0.0);
    let depth = dot(position - frame.camera_position.xyz, frame.camera_forward.xyz);
    var irradiance = diffuse_light(normal, to_sun, frame.light_color.rgb)
        * shadow_factor(position, normal, n_dot_l, max(depth, 0.0));
    for (var i = 0u; i < frame.light_counts.x; i++) {
        irradiance += diffuse_light(normal, -frame.extra_directions[i].xyz, frame.extra_colors[i].rgb);
    }
    // Every point and spot light of the frame, cheaply rejected by its range. The clusters are
    // no help here: they cover what the camera sees, and a voxel behind it still bounces light.
    for (var i = 0u; i < frame.light_counts.y; i++) {
        irradiance += local_light_at(local_light(i), position, normal);
    }
    let voxel = voxel_index(cascade, coord);
    let emissive = unpack_voxel_emissive(voxels[voxel_channel(VOXEL_EMISSIVE, voxel)]);
    // Radiance leaving a Lambertian surface: what arrives, times how much it reflects, over pi.
    let radiance = irradiance * albedo.rgb / PI + emissive;
    textureStore(radiance_texture, texel, vec4<f32>(radiance, 1.0));
}
