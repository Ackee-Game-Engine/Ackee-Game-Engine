// Subsurface scattering: the lit frame blurred across the pixels that share a diffusion
// profile, twice -- once across and once down.
//
// The pre-pass marks which pixels scatter and with which profile (the alpha of its normal
// target), so the blur knows where to run without a stencil. It is a separable approximation
// of Burley's normalized diffusion: the profile is not separable, but two passes of it are
// close enough that nobody has been able to point at the difference, and the alternative is
// a gather of hundreds of taps.
//
// The blur is in world millimeters and not in pixels: a cheek fills more of the frame close
// up, and light does not wander further for being looked at from nearer.

struct DiffusionProfile {
    // rgb: the scattering distance in millimeters, w: the radius the blur walks
    distance: vec4<f32>,
    // rgb: the colour that survives, w: the thickness scale
    color: vec4<f32>,
    // rgb: what tints light that goes all the way through
    transmission: vec4<f32>,
};

struct Subsurface {
    // x: 1 / width, y: 1 / height, z: width, w: height
    screen: vec4<f32>,
    // x: near, y: far, z: 1 when the depth target is packed, w: the pass direction
    depth: vec4<f32>,
    // x: pixels a millimeter covers on a surface a meter away, y: taps either side
    settings: vec4<f32>,
    profiles: array<DiffusionProfile, 16>,
};

// How far apart two taps of the walk may fall, in pixels. Two is where a separable blur stops
// resolving the profile it is walking and starts showing the taps themselves.
const MAX_TAP_SPACING: f32 = 2.0;

@group(0) @binding(0) var<uniform> subsurface: Subsurface;
@group(0) @binding(1) var subsurface_sampler: sampler;
@group(0) @binding(2) var scene_texture: texture_2d<f32>;
@group(0) @binding(3) var depth_texture: texture_2d<f32>;
// The pre-pass normal target: octahedral normal in xy, roughness in z, and the profile index
// plus one in w (0: this pixel does not scatter).
@group(0) @binding(4) var normal_texture: texture_2d<f32>;
// The pre-pass scatter target: the root of the albedo each scattering pixel was shaded with.
// The forward shader divided its colour by this, so the last of the two passes multiplies it
// back (`material_scatter_albedo` in common/material.wgsl says why a root).
@group(0) @binding(5) var scatter_texture: texture_2d<f32>;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> VertexOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VertexOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

fn load_depth(texel: vec2<i32>) -> f32 {
    let raw = textureLoad(depth_texture, texel, 0);
    if subsurface.depth.z > 0.5 {
        return dot(raw.rgb, vec3<f32>(1.0, 1.0 / 255.0, 1.0 / 65025.0));
    }
    return raw.r;
}

fn view_distance(depth: f32) -> f32 {
    let near = subsurface.depth.x;
    let far = subsurface.depth.y;
    if depth >= 1.0 {
        return far;
    }
    return near * far / max(far - depth * (far - near), 1e-6);
}

// Burley's normalized diffusion at a distance in millimeters, per channel. The same
// expression `DiffusionProfile::falloff` evaluates on the CPU.
fn burley(profile: DiffusionProfile, distance_mm: f32) -> vec3<f32> {
    let d = max(profile.distance.rgb / 3.0, vec3<f32>(1e-4));
    let r = max(abs(distance_mm), 1e-4);
    let value = (exp(-r / d) + exp(-r / (3.0 * d))) / (8.0 * 3.14159265 * d);
    return value * profile.color.rgb;
}

@fragment
fn fs_diffuse(in: VertexOut) -> @location(0) vec4<f32> {
    let size = vec2<i32>(subsurface.screen.zw);
    let base = clamp(vec2<i32>(in.uv * subsurface.screen.zw), vec2<i32>(0), size - 1);
    let centre = textureLoad(scene_texture, base, 0);
    // The profile the pre-pass marked this pixel with, as index + 1 over 255: the channel is
    // eight bits of unorm and holds nothing above one, so the code is written scaled and read
    // back the same way (`material_subsurface_code` in common/material.wgsl).
    let mark = textureLoad(normal_texture, base, 0).a * 255.0;
    let index = i32(mark + 0.5) - 1;
    if index < 0 {
        // Not a scattering pixel: the frame passes through untouched, which is what makes
        // this safe to run over the whole screen. The forward shader divided nothing here
        // either, so there is nothing to put back.
        return centre;
    }
    // The albedo the shading took out, on the second of the two passes only: the first writes
    // a scratch buffer the second reads, and putting it back twice would square it.
    let last_pass = subsurface.depth.w > 0.5;
    var tint = vec3<f32>(1.0);
    if last_pass {
        tint = textureLoad(scatter_texture, base, 0).rgb;
    }
    let profile = subsurface.profiles[clamp(index, 0, 15)];
    let depth = view_distance(load_depth(base));
    // How many pixels the profile's radius covers here: millimeters at a meter, over the
    // distance to this surface. A surface far away scatters over a pixel or two and the loop
    // does nothing much; one close up scatters over many.
    let pixels_per_mm = subsurface.settings.x / max(depth, 1e-3);
    let taps = i32(subsurface.settings.y);
    // How far the blur walks, and no further than its taps can describe.
    //
    // The walk takes a fixed number of samples whatever the radius is, so a face far away is
    // sampled every fraction of a pixel and a face in a close-up every several. Past about two
    // pixels a tap the samples stop being a blur and start being a handful of copies of the
    // frame slid over each other: the profile is not resolved, and what a close-up showed was a
    // mouth smeared sideways rather than skin with light under it. Clamping the walk to what
    // the taps can carry keeps the kernel the shape it is meant to be at every distance, and
    // costs the same eight samples it always did.
    let reach_px = profile.distance.w * pixels_per_mm;
    let radius_px = min(reach_px, f32(taps) * MAX_TAP_SPACING);
    if radius_px < 0.75 {
        // Too far away for the blur to reach past its own pixel, but the shading still divided
        // by the tint and it still has to come back.
        return vec4<f32>(centre.rgb * tint, centre.a);
    }
    // The millimetres the walk actually covers, once it has been clamped: the weights have to
    // be the profile over the distance being sampled, or a clamped blur would weight its taps
    // as though they were further apart than they are and come out flat.
    let reach_mm = radius_px / max(pixels_per_mm, 1e-6);
    let direction = select(vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), subsurface.depth.w > 0.5);

    var sum = centre.rgb * burley(profile, 0.0);
    var weight = burley(profile, 0.0);
    for (var i = 1; i <= taps; i++) {
        let t = f32(i) / f32(taps);
        let offset = direction * (t * radius_px);
        let distance_mm = t * reach_mm;
        let w = burley(profile, distance_mm);
        for (var side = 0; side < 2; side++) {
            let at = clamp(
                base + vec2<i32>(offset * select(1.0, -1.0, side == 1)),
                vec2<i32>(0),
                size - 1,
            );
            // A tap only counts if it is the same material at about the same depth. Without
            // that, a cheek in front of a wall borrows the wall.
            let tap_mark = textureLoad(normal_texture, at, 0).a * 255.0;
            let tap_depth = view_distance(load_depth(at));
            let same = step(abs(tap_mark - mark), 0.5)
                * step(abs(tap_depth - depth), max(reach_mm * 0.002, 0.02));
            sum += textureLoad(scene_texture, at, 0).rgb * w * same;
            weight += w * same;
        }
    }
    return vec4<f32>(sum / max(weight, vec3<f32>(1e-5)) * tint, centre.a);
}
