// Foliage instances (foliage.rs), shared by the foliage forward, shadow and motion shaders: the
// layer's wind (group 2) and where an instance's vertices land.

@if(TIER_FULL) import package::common::wind_volume::{wind_volume_present, wind_volume_sample};

struct FoliageLayer {
    // x: sway in meters per meter of height -- the layer's own strength, already scaled by how
    // hard the frame's wind is blowing and how it is gusting (foliage.rs) -- y: sways per
    // second, z: this frame's time and w: last frame's time, in seconds
    wind: vec4<f32>,
    // xz: the direction the wind blows (unit length), which is the frame's wind
    direction: vec4<f32>,
    // x: the distance the layer's last level of detail starts fading out at, y: where it has
    // gone and the impostor (impostor.rs) is whole; both zero for a layer without an impostor
    fade: vec4<f32>,
    // xyz: the camera the frame is drawn from
    camera: vec4<f32>,
    // The wind volume's window (common/wind_volume.wgsl, Phase 53d): zero where there is none,
    // which is every frame on the Downlevel tier.
    volume: vec4<f32>,
    // How its leaves take the light (FoliageLeaf in foliage.rs): x: how much of the sun behind a
    // leaf comes through it, y: how much the second UV set's x -- the share of the sky a vertex
    // sees -- counts, z: how far plants differ in brightness and hue, w: how much a plant takes
    // of the ground map's colour
    leaf: vec4<f32>,
    // The ground map's window (terrain.rs): xy its corner in the world, zw one over its size,
    // zeros for none
    ground: vec4<f32>,
};

@group(2) @binding(0) var<uniform> foliage: FoliageLayer;
@if(TIER_FULL)
@group(2) @binding(1) var foliage_wind_volume: texture_3d<f32>;
@if(TIER_FULL)
@group(2) @binding(2) var foliage_ground: texture_2d<f32>;

struct FoliageVertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    // xyz: tangent, w: bitangent sign
    @location(5) tangent: vec4<f32>,
    @location(6) uv1: vec2<f32>,
    // xyz: the instance's base in world space, w: its scale
    @location(7) placement: vec4<f32>,
    // The instance's rotation, a unit quaternion (xyz, w)
    @location(8) rotation: vec4<f32>,
};

fn rotate_by(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// A vertex's world position at `seconds`: scaled, turned and moved onto its instance, with
// everything above the base swaying along the wind, more the higher it is. Each instance's
// phase comes from where it stands, so neighbours don't sway in lockstep.
fn foliage_world(v: FoliageVertex, seconds: f32) -> vec3<f32> {
    let scale = v.placement.w;
    let local = rotate_by(v.rotation, v.position * scale);
    let height = max(v.position.y * scale, 0.0);
    let phase = dot(v.placement.xz, vec2<f32>(0.37, 0.23));
    var direction = vec2<f32>(foliage.direction.x, foliage.direction.z);
    var amplitude = foliage.wind.x;
    // The wind where this plant stands (Phase 53d): its direction, and its strength as a share
    // of the frame's, so a plant in a vortex leans round it and one behind a wall is still.
    @if(TIER_FULL)
    if wind_volume_present(foliage.volume) {
        let local = wind_volume_sample(foliage_wind_volume, foliage.volume, v.placement.xyz).xyz;
        let speed = length(local.xz);
        if speed > 1.0e-3 {
            direction = local.xz / speed;
        }
        amplitude *= clamp(speed / max(foliage.direction.w, 0.5), 0.0, 3.0);
    }
    // A tree that lies on the ground does not sway: all of it up to sixty degrees of lean,
    // none of it past seventy-five.
    let up = 1.0 - 2.0 * (v.rotation.x * v.rotation.x + v.rotation.z * v.rotation.z);
    amplitude *= clamp((up - 0.25) * 4.0, 0.0, 1.0);
    let sway = sin(seconds * foliage.wind.y * 6.2831855 + phase) * amplitude * height;
    return v.placement.xyz + local + vec3<f32>(direction.x, 0.0, direction.y) * sway;
}

// What a plant standing at `base` multiplies its colour by: its own share of brightness and hue,
// from where it stands, and the ground map's colour under it. Exactly one for a layer that asks
// for neither.
fn foliage_tint(base: vec3<f32>) -> vec3<f32> {
    var tint = vec3<f32>(1.0);
    if foliage.leaf.z > 0.0 {
        let cell = bitcast<vec2<u32>>(vec2<i32>(floor(base.xz * 4.0)));
        var h = (cell.x * 0x8da6b343u) ^ (cell.y * 0xd8163841u);
        h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
        h = h ^ (h >> 12u);
        let bright = f32(h & 0xffu) / 127.5 - 1.0;
        let warm = f32((h >> 8u) & 0xffu) / 127.5 - 1.0;
        tint += foliage.leaf.z * (vec3<f32>(bright) * 0.8 + warm * vec3<f32>(0.6, 0.15, -0.5));
    }
    // The vertex stage of the Downlevel tier cannot sample.
    @if(TIER_FULL)
    if foliage.leaf.w > 0.0 && foliage.ground.z > 0.0 {
        let size = vec2<f32>(textureDimensions(foliage_ground));
        let uv = (base.xz - foliage.ground.xy) * foliage.ground.zw;
        let at = clamp(vec2<i32>(uv * size), vec2<i32>(0), vec2<i32>(size) - vec2<i32>(1));
        let ground = textureLoad(foliage_ground, at, 0).rgb * 2.0;
        tint *= mix(vec3<f32>(1.0), ground, foliage.leaf.w);
    }
    return max(tint, vec3<f32>(0.0));
}

// The sun coming through a leaf with the normal `n`, towards the eye `v`, for the sun towards `l`:
// what a plain surface leaves black. Some of it scatters past the terminator, some comes through
// from behind, and looking up at the sun through a crown is the brightest of all. Light through a
// leaf is yellower than light off it: the red and the blue are what the leaf eats, the blue most.
// In the units `light_contribution` returns, before the shadow.
fn leaf_light(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
    albedo: vec3<f32>,
    translucency: f32,
) -> vec3<f32> {
    let n_dot_l = dot(n, l);
    let wrapped = clamp((n_dot_l + 0.6) / 1.6, 0.0, 1.0) - clamp(n_dot_l, 0.0, 1.0);
    let behind = clamp(-n_dot_l, 0.0, 1.0);
    let towards = pow(clamp(dot(v, -l), 0.0, 1.0), 5.0);
    let through = albedo * vec3<f32>(1.05, 1.12, 0.66);
    return through * radiance * (translucency * (max(wrapped, 0.0) + 0.45 * behind + 0.7 * towards) / 3.14159265);
}

// How much of an instance standing at `base` its mesh draws: one nearer than the layer's fade,
// none past it, linearly between. One for a layer without an impostor.
fn foliage_mesh_fade(base: vec3<f32>) -> f32 {
    if foliage.fade.y <= 0.0 {
        return 1.0;
    }
    let band = max(foliage.fade.y - foliage.fade.x, 1e-3);
    return clamp((foliage.fade.y - distance(foliage.camera.xyz, base)) / band, 0.0, 1.0);
}

// A 4x4 ordered dither, the same table as `dither_threshold` in common/forward_shading.wgsl, so
// a mesh fading out there and an impostor fading in here share their cells.
fn foliage_dither(pixel: vec2<f32>) -> f32 {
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

// Whether a pixel survives a fade, as `coverage_keeps` in common/appearance.wgsl decides it for
// a fade alone: a positive fade keeps the cells below it, a negative one the cells the matching
// positive fade leaves, so a mesh at `f` and its impostor at `f - 1` cover each pixel once.
fn foliage_keeps(pixel: vec2<f32>, fade: f32) -> bool {
    if fade >= 1.0 {
        return true;
    }
    let threshold = foliage_dither(pixel);
    if fade > 0.0 {
        return threshold < fade;
    }
    return threshold >= 1.0 + fade;
}
