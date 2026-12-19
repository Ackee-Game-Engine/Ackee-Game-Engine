// Drawing octahedral impostors (impostor.rs), shared by the forward and motion shaders: a
// billboard per instance facing the camera, the three atlas frames its view falls between, and
// the surface they give at a pixel. Include after common/foliage.wgsl (the layer's camera and
// fade, group 2) and common/impostor.wgsl.

import package::common::foliage::{foliage, foliage_mesh_fade, foliage_tint, rotate_by};
import package::common::impostor::{
    Impostor, impostor_frame_uv, impostor_frames, impostor_right, impostor_up
};

@group(1) @binding(0) var<uniform> impostor: Impostor;
@group(1) @binding(1) var impostor_albedo: texture_2d<f32>;
@group(1) @binding(2) var impostor_normal_depth: texture_2d<f32>;
@group(1) @binding(3) var impostor_sampler: sampler;

struct ImpostorInstance {
    // xyz: the instance's base in world space, w: its scale
    @location(7) placement: vec4<f32>,
    // The instance's rotation, a unit quaternion (xyz, w)
    @location(8) rotation: vec4<f32>,
};

// Packed into ten locations, so the pre-pass's four more still fit the Downlevel tier's
// inter-stage limit.
struct ImpostorOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    // The pixel in the first two frames' views (xy, zw) and in the third's (xy), with the
    // green of the plant's tint (z).
    @location(1) uv01: vec4<f32>,
    @location(2) uv2: vec3<f32>,
    // xyz: the three frames' weights, w: the fade the impostor draws with (the complement of
    // its mesh's).
    @location(3) @interpolate(flat) weights: vec4<f32>,
    @location(4) @interpolate(flat) rotation: vec4<f32>,
    // xyz: from the instance's centre towards the camera, w: its radius in the world
    @location(5) @interpolate(flat) toward: vec4<f32>,
    // The first two frames' cells (xy, zw), and the third's (xy), with the plant's tint over its
    // green (`foliage_tint`: red and blue, zw).
    @location(6) @interpolate(flat) cells: vec4<f32>,
    @location(7) @interpolate(flat) third: vec4<f32>,
    // The quad's point in clip space, and how far a metre towards the camera moves it there:
    // a surface `o` metres in front of the quad is at `clip_base + o * clip_toward`, which is
    // how the fragment stage finds its depth without the view's matrix (a pre-pass's view
    // uniform is the vertex stage's alone).
    @location(8) clip_base: vec4<f32>,
    @location(9) @interpolate(flat) clip_toward: vec4<f32>,
};

// Where an instance's baked sphere is centred, in the world.
fn impostor_center(instance: ImpostorInstance) -> vec3<f32> {
    return instance.placement.xyz + rotate_by(instance.rotation, impostor.center.xyz * instance.placement.w);
}

// One corner of an instance's billboard, facing the camera: two triangles a quad, six vertices.
fn impostor_vertex(index: u32, instance: ImpostorInstance, view_proj: mat4x4<f32>) -> ImpostorOut {
    let toward = normalize(foliage.camera.xyz - impostor_center(instance));
    return impostor_vertex_seen(index, instance, view_proj, toward);
}

// The same, facing `toward` (unit length, from the instance towards whoever looks): the camera
// for the views, the light for a shadow map.
fn impostor_vertex_seen(index: u32, instance: ImpostorInstance, view_proj: mat4x4<f32>, toward: vec3<f32>) -> ImpostorOut {
    let scale = instance.placement.w;
    let rotation = instance.rotation;
    let center = impostor_center(instance);
    let radius = impostor.info.z * abs(scale);
    let right = impostor_right(toward);
    let up = impostor_up(toward, right);
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let corner = corners[index % 6u];
    let world = center + (right * corner.x + up * corner.y) * radius;
    // Into the mesh's own space, unscaled, to pick and project onto its frames.
    let inverse = vec4<f32>(-rotation.xyz, rotation.w);
    let frames = impostor.info.x;
    let hemisphere = impostor.info.y > 0.5;
    var seen = rotate_by(inverse, toward);
    var local = rotate_by(inverse, world - center) / max(abs(scale), 1e-6);
    // A felled tree seen from its roots' end is seen from under itself, which a hemisphere of
    // views has no picture of. It is shown end for end instead: as long, as wide, and lying
    // where it lies, its crown where its foot is.
    let standing = 1.0 - 2.0 * (rotation.x * rotation.x + rotation.z * rotation.z);
    if hemisphere && standing < 0.5 && seen.y < -0.35 {
        seen.y = -seen.y;
        local.y = -local.y;
    }
    let picked = impostor_frames(seen, frames, hemisphere);
    var out: ImpostorOut;
    out.clip_position = view_proj * vec4<f32>(world, 1.0);
    out.world_position = world;
    out.uv01 = vec4<f32>(
        impostor_frame_uv(local, picked.cells.xy, frames, impostor.info.z, hemisphere),
        impostor_frame_uv(local, picked.cells.zw, frames, impostor.info.z, hemisphere),
    );
    let tint = foliage_tint(instance.placement.xyz);
    out.uv2 = vec3<f32>(
        impostor_frame_uv(local, picked.third, frames, impostor.info.z, hemisphere),
        tint.g,
    );
    out.weights = vec4<f32>(picked.weights, foliage_mesh_fade(instance.placement.xyz) - 1.0);
    out.rotation = rotation;
    out.toward = vec4<f32>(toward, radius);
    out.cells = picked.cells;
    out.third = vec4<f32>(picked.third, tint.r, tint.b);
    out.clip_base = out.clip_position;
    out.clip_toward = view_proj * vec4<f32>(toward, 0.0);
    return out;
}

// How far in front of its quad the baked surface is at a pixel, in metres: what moves its
// point and its depth.
fn impostor_offset(in: ImpostorOut, closeness: f32) -> f32 {
    return (closeness * 2.0 - 1.0) * in.toward.w;
}

// The quad's point with the depth of the nearest its baked surface can be: a radius in front, and
// a little over for the atlas's rounding. The surface says its own depth, always behind this, so
// the GPU can drop a quad that something nearer hides before its shader has run
// (`CONSERVATIVE_DEPTH`); where the pixel is does not change.
fn impostor_nearest(v: ImpostorOut) -> vec4<f32> {
    let front = v.clip_base + v.clip_toward * (v.toward.w * 1.05);
    var nearest = 0.0;
    if front.w > 1e-3 {
        nearest = clamp(front.z / front.w, 0.0, 1.0);
    }
    let quad = v.clip_position;
    return vec4<f32>(quad.xy, min(quad.z, nearest * quad.w), quad.w);
}

// How much coverage a pixel of the impostor needs to be drawn. Half, as a cut-out mesh's does,
// but less for a plant that lets light through: the thin top of a conifer is never half of a
// texel, and cut at a half it comes apart into dots.
fn impostor_cut() -> f32 {
    return mix(0.5, 0.3, clamp(foliage.leaf.x * 3.0, 0.0, 1.0));
}

// What the impostor shows at a pixel.
struct ImpostorSurface {
    albedo: vec3<f32>,
    coverage: f32,
    // In the world, unit length.
    normal: vec3<f32>,
    position: vec3<f32>,
    // The position's depth, as a depth buffer holds it.
    depth: f32,
    // How far in front of the quad it is, in metres.
    offset: f32,
};

// One frame's two samples, empty outside the frame's own cell so no neighbour bleeds in.
fn impostor_sample(uv: vec2<f32>, cell: vec2<f32>, frames: f32) -> array<vec4<f32>, 2> {
    let albedo = textureSample(impostor_albedo, impostor_sampler, uv);
    let normal_depth = textureSample(impostor_normal_depth, impostor_sampler, uv);
    let inside = uv * frames - cell;
    let keep = all(inside >= vec2<f32>(0.0)) && all(inside <= vec2<f32>(1.0));
    return array<vec4<f32>, 2>(
        select(vec4<f32>(0.0), albedo, keep),
        select(vec4<f32>(0.0), normal_depth, keep),
    );
}

fn impostor_surface(in: ImpostorOut) -> ImpostorSurface {
    let frames = impostor.info.x;
    let a = impostor_sample(in.uv01.xy, in.cells.xy, frames);
    let b = impostor_sample(in.uv01.zw, in.cells.zw, frames);
    let c = impostor_sample(in.uv2.xy, in.third.xy, frames);
    let w = in.weights.xyz;
    let albedo = a[0] * w.x + b[0] * w.y + c[0] * w.z;
    let normal_depth = a[1] * w.x + b[1] * w.y + c[1] * w.z;
    var out: ImpostorSurface;
    out.coverage = albedo.a;
    let inverse = 1.0 / max(albedo.a, 1e-4);
    out.albedo = albedo.rgb * inverse * vec3<f32>(in.third.z, in.uv2.z, in.third.w);
    let local = normal_depth.rgb * inverse * 2.0 - vec3<f32>(1.0);
    out.normal = normalize(rotate_by(in.rotation, local + vec3<f32>(0.0, 1e-5, 0.0)));
    let offset = impostor_offset(in, normal_depth.a * inverse);
    out.position = in.world_position + in.toward.xyz * offset;
    let clip = in.clip_base + in.clip_toward * offset;
    out.depth = clamp(clip.z / clip.w, 0.0, 1.0);
    out.offset = offset;
    return out;
}
