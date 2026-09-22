// The `CloudShadow` debug view (clouds.rs): the cloud shadow map drawn over the finished
// scene, as a map rather than as a shading of one.
//
// North (-Z) is up, east (+X) is to the right and the camera is at the middle, which is how
// the rain occlusion map is drawn and for the same reason: two maps of the same ground that
// disagreed about which way it ran would be worse than either. White is open sun, black is
// under a cloud, and the square is fitted to the shorter side of the frame rather than
// stretched, because a square map drawn as a rectangle lies about the sky.

struct DebugUniform {
    // x: the map's size in texels, y: the frame's width in pixels, z: its height, w: 1 while
    // there is a deck at all
    view: vec4<f32>,
};

@group(0) @binding(0) var<uniform> debug: DebugUniform;
@group(0) @binding(1) var map_sampler: sampler;
@group(0) @binding(2) var cloud_shadow_map: texture_2d<f32>;

struct FullscreenOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_cloud_shadow_debug(in: FullscreenOut) -> @location(0) vec4<f32> {
    let aspect = debug.view.y / max(debug.view.z, 1.0);
    var uv = in.uv;
    uv.x = (uv.x - 0.5) * aspect + 0.5;
    if uv.x < 0.0 || uv.x > 1.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    if debug.view.w <= 0.0 {
        // No deck at all, which is not the same picture as a deck that lets everything
        // through: deep blue says "nothing is known here", as the other map views do.
        return vec4<f32>(0.0, 0.05, 0.2, 1.0);
    }
    let transmittance = textureSampleLevel(cloud_shadow_map, map_sampler, uv, 0.0).r;
    return vec4<f32>(vec3<f32>(transmittance), 1.0);
}
