// DLSS Ray Reconstruction's guides (ray_reconstruction.rs): one compute pass after the
// pre-pass and the trace that turns what they wrote into the four textures DLSS reads beside
// the colour, at the render size and on its texel grid.
//
// - The diffuse albedo, as the pre-pass's `RR_GUIDES` draws wrote it.
// - The specular albedo, `rr_specular_albedo` of the reflectance at normal incidence those
//   draws wrote, the pre-pass roughness and the angle the camera sees the pixel at.
// - The reflection ray's hit distance, from the traced radiance's alpha: world metres where a
//   ray hit something, `SKY_HIT_DISTANCE` where it missed or no ray was traced.
// - The specular motion: how the image in the pixel's reflection moved, where a ray was traced
//   (the trace's own motion target, which TAA reads too), and the surface's motion where none
//   was -- what shows there is the probes' or the sky's reflection, which Ray Reconstruction
//   would otherwise take to be standing still on the screen. Both are the pre-pass's
//   convention: NDC, current minus previous, without the jitter; DLSS scales them alike.
//
// The sky takes the values NVIDIA's guide gives it. A pixel a later pass drew over -- a
// meshlet, virtual geometry, terrain, foliage, hair -- no longer holds the depth the albedo
// draws wrote beside their albedos, and takes a neutral surface instead: the sky's grey diffuse
// albedo and a dielectric's reflectance, with its own normal and roughness from the pre-pass.

import package::common::depth::unpack_depth;
import package::common::octahedral::octahedral_decode;
import package::common::rr_specular_albedo::rr_specular_albedo;

struct GuideParams {
    // The camera's inverse view-projection without the jitter, for a pixel's world position.
    inverse_view_proj: mat4x4<f32>,
    // xyz: the camera's position; w: how far a reflection ray travels.
    camera: vec4<f32>,
    // xy: the render size; zw: unused.
    size: vec4<f32>,
};

// `ackee_upscale::dlss::SKY_HIT_DISTANCE`: f16's largest value, for a miss and the sky.
const SKY_HIT_DISTANCE: f32 = 65504.0;
// `ackee_upscale::dlss::SKY_DIFFUSE_ALBEDO`, which is also what a surface with no albedo of its
// own in the guide takes.
const NEUTRAL_DIFFUSE_ALBEDO: vec3<f32> = vec3<f32>(0.5);
// The reflectance of a dielectric of index 1.5, for the same surfaces.
const NEUTRAL_F0: vec3<f32> = vec3<f32>(0.04);

@group(0) @binding(0) var<uniform> guide: GuideParams;
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
@group(0) @binding(2) var scene_normals: texture_2d<f32>;
@group(0) @binding(3) var drawn_diffuse: texture_2d<f32>;
@group(0) @binding(4) var drawn_f0: texture_2d<f32>;
@group(0) @binding(5) var drawn_depth: texture_2d<f32>;
// rgb: the radiance the pixel's ray found; a: how far it went (0 where none was traced).
@group(0) @binding(6) var traced: texture_2d<f32>;
@group(0) @binding(7) var diffuse_albedo: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(8) var specular_albedo: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(9) var hit_distance: texture_storage_2d<r32float, write>;
// rg: the image's motion in the pixel's reflection; b: 1 where a ray was traced.
@group(0) @binding(10) var reflection_motion: texture_2d<f32>;
// rg: the surface's motion, from the pre-pass.
@group(0) @binding(11) var scene_velocity: texture_2d<f32>;
// `Rg32Float` rather than NVIDIA's usual `Rg16Float`, which is not a storage format WebGPU
// guarantees; DLSS reads either.
@group(0) @binding(12) var specular_motion: texture_storage_2d<rg32float, write>;

@compute @workgroup_size(8, 8)
fn cs_guides(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = vec2<u32>(guide.size.xy);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    let depth_texel = textureLoad(scene_depth, texel, 0);
    let depth = unpack_depth(depth_texel);
    if depth >= 1.0 {
        textureStore(diffuse_albedo, texel, vec4<f32>(NEUTRAL_DIFFUSE_ALBEDO, 1.0));
        textureStore(specular_albedo, texel, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        textureStore(hit_distance, texel, vec4<f32>(SKY_HIT_DISTANCE, 0.0, 0.0, 0.0));
        textureStore(specular_motion, texel, vec4<f32>(0.0));
        return;
    }

    // The albedos the draws wrote, where the surface they wrote them for is the one that won.
    var diffuse = NEUTRAL_DIFFUSE_ALBEDO;
    var f0 = NEUTRAL_F0;
    if textureLoad(drawn_depth, texel, 0).r == depth_texel.r {
        diffuse = textureLoad(drawn_diffuse, texel, 0).rgb;
        f0 = textureLoad(drawn_f0, texel, 0).rgb;
    }
    let packed = textureLoad(scene_normals, texel, 0);
    let n = octahedral_decode(packed.rg);
    let roughness = packed.b;
    let uv = (vec2<f32>(id.xy) + vec2<f32>(0.5)) / guide.size.xy;
    let ndc = vec3<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, depth);
    let world = guide.inverse_view_proj * vec4<f32>(ndc, 1.0);
    let v = normalize(guide.camera.xyz - world.xyz / world.w);
    let specular = rr_specular_albedo(f0, roughness, dot(n, v));
    textureStore(diffuse_albedo, texel, vec4<f32>(diffuse, 1.0));
    textureStore(specular_albedo, texel, vec4<f32>(specular, 1.0));

    // The trace writes the ray's full length where it met nothing, which the half-float target
    // rounds, so a miss is anything within a hair of it.
    let travelled = textureLoad(traced, texel, 0).a;
    var distance = SKY_HIT_DISTANCE;
    if travelled > 0.0 && travelled < guide.camera.w * 0.999 {
        distance = travelled;
    }
    textureStore(hit_distance, texel, vec4<f32>(distance, 0.0, 0.0, 0.0));

    // A miss has motion too -- the sky's image, as far behind the glass as the ray went -- so
    // it is every traced pixel whose image was in front of the camera both frames.
    let image = textureLoad(reflection_motion, texel, 0);
    var motion = textureLoad(scene_velocity, texel, 0).xy;
    if image.b > 0.0 {
        motion = image.xy;
    }
    textureStore(specular_motion, texel, vec4<f32>(motion, 0.0, 0.0));
}
