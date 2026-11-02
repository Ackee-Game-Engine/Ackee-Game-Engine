// Drawing the Full tier's precipitation (precipitation.rs): the drops the compute pass placed,
// and the splashes where they landed.
//
// Both are instanced quads with no vertex buffer -- the instance index is the drop or the
// splash slot, and the six corners come from the vertex index -- so nothing is uploaded a
// frame. A drop that is under a roof, or behind something the camera can see, has a radius of
// zero and collapses behind the near plane; so does a splash slot that is empty or whose
// splash has faded. That keeps the draw one call whatever the weather is doing.
//
// Drops are stretched along their own velocity: a rain streak is as long as
// `PrecipitationField.fall.z` seconds of travel, and a flake is as long as it is wide, which
// makes it the soft disc it should be. Both are lit by the frame's main light and the sky,
// because rain lit by nothing is a grey smear over the image and rain lit by the sun is
// weather.
//
// **Three things bound how much of the frame the rain can cover**, which is what keeps a
// settled storm -- 22 m/s of wind over a fall of 9 -- from closing over the image as a flat
// grey sheet:
//   - the streak's length is capped, in metres (`streak.x`) and in pixels (`streak.y`);
//   - a drop fades out over the far half of the box (`streak.z` to `streak.w`), because a
//     pixel's cone holds more drops the further along it one looks;
//   - a drop's opacity falls with its speed, down to `SPEED_FADE_FLOOR`, because a streak is
//     one drop's light spread over a longer smear.
// All three are per drop, in the vertex stage, and none of them touches snow, which neither
// stretches nor blows hard enough to pile up. The Downlevel tier draws the same field as soft
// dots down the particle path, where there is no stretch to bound.

import package::common::lighting::{fog_at, has_atmosphere, sh_irradiance, sky_ambient};
import package::common::precipitation::{
    PRECIPITATION_HAIL, PrecipitationDrop, PrecipitationField, PrecipitationHit
};
import package::common::frame::frame;

@group(1) @binding(0) var<uniform> field: PrecipitationField;
@group(1) @binding(1) var<storage, read> drops: array<PrecipitationDrop>;
@group(1) @binding(2) var<storage, read> hits: array<PrecipitationHit>;

// How much of the light that reaches a drop comes back out of it. Water is nearly clear, so
// what is seen is mostly what it reflects and refracts forward, not a colour of its own.
const DROP_ALBEDO: vec3<f32> = vec3<f32>(0.62, 0.66, 0.72);
// A flake is frozen and scatters almost everything.
const FLAKE_ALBEDO: vec3<f32> = vec3<f32>(0.95, 0.96, 1.0);
// How opaque a drop is at its middle. A drop the size of a drop covers a fraction of a pixel
// at any distance worth drawing it at, so what carries the look is how many there are.
const DROP_OPACITY: f32 = 0.35;
const FLAKE_OPACITY: f32 = 0.85;
// How opaque the brightest ring of a splash is.
const SPLASH_OPACITY: f32 = 0.5;
// How high above the surface a splash sits, in metres, so it does not fight the ground's own
// depth.
const SPLASH_LIFT: f32 = 0.01;

// Sleet: water and ice, between a drop and a flake. Hail: clear ice gone white with trapped
// air. Dust: the colour of the sand it was lifted from, thin. Ash: grey, and nearly opaque.
const SLEET_ALBEDO: vec3<f32> = vec3<f32>(0.80, 0.84, 0.90);
const SLEET_OPACITY: f32 = 0.55;
const HAIL_ALBEDO: vec3<f32> = vec3<f32>(0.92, 0.94, 0.97);
const HAIL_OPACITY: f32 = 0.95;
const DUST_ALBEDO: vec3<f32> = vec3<f32>(0.66, 0.53, 0.37);
const DUST_OPACITY: f32 = 0.30;
const ASH_ALBEDO: vec3<f32> = vec3<f32>(0.30, 0.29, 0.28);
const ASH_OPACITY: f32 = 0.80;

// What one of the kind looks like, before light: rgb its albedo, a its opacity at its middle.
// `PrecipitationKind::look` is the Downlevel tier's copy.
fn precipitation_look(kind: u32) -> vec4<f32> {
    switch kind {
        case 0u: { return vec4<f32>(DROP_ALBEDO, DROP_OPACITY); }
        case 2u: { return vec4<f32>(SLEET_ALBEDO, SLEET_OPACITY); }
        case 3u: { return vec4<f32>(HAIL_ALBEDO, HAIL_OPACITY); }
        case 4u: { return vec4<f32>(DUST_ALBEDO, DUST_OPACITY); }
        case 5u: { return vec4<f32>(ASH_ALBEDO, ASH_OPACITY); }
        default: { return vec4<f32>(FLAKE_ALBEDO, FLAKE_OPACITY); }
    }
}

// The two triangles of a quad, as the corner a vertex index stands for.
fn quad_corner(index: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    return corners[index];
}

// Behind the near plane, where the clipper throws it away: what an instance with nothing to
// draw returns.
fn nowhere() -> vec4<f32> {
    return vec4<f32>(0.0, 0.0, -1.0, 1.0);
}

// The least of its opacity a drop keeps, however fast the wind is driving it.
//
// A streak is one drop smeared over the shutter, so the faster it goes the thinner the smear
// has to be for the light it deposits to stay the light of one drop. Taken all the way that
// rule would make a gale invisible, which is the opposite mistake; the floor is where the two
// meet, and a storm at 22 m/s lands just above it.
const SPEED_FADE_FLOOR: f32 = 0.35;

struct DropOut {
    @builtin(position) clip_position: vec4<f32>,
    // Where on the quad this pixel is, from -1 to 1: x across the drop, y along it.
    @location(0) corner: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) world_position: vec3<f32>,
    // How much of its opacity this drop keeps: the distance fade times the speed fade.
    @location(3) fade: f32,
};

@vertex
fn vs_drop(
    @builtin(vertex_index) corner_index: u32,
    @builtin(instance_index) index: u32,
) -> DropOut {
    var out: DropOut;
    let drop = drops[index];
    let radius = drop.position_radius.w;
    if radius <= 0.0 {
        out.clip_position = nowhere();
        return out;
    }
    let centre = drop.position_radius.xyz;
    let speed = max(length(drop.velocity_fall.xyz), 1.0e-4);
    let along = drop.velocity_fall.xyz / speed;
    let to_camera = normalize(frame.camera_position.xyz - centre);
    // Across the drop and across the view: a streak seen end-on has no width to show, and
    // `normalize_or` on a zero cross product would be a NaN through the whole quad.
    var across = cross(along, to_camera);
    if length(across) < 1.0e-4 {
        // Seen exactly end-on: any axis across the streak will do, and one that is not the
        // streak itself is what a cross product with the least of its components gives.
        var helper = vec3<f32>(1.0, 0.0, 0.0);
        if abs(along.x) > 0.9 {
            helper = vec3<f32>(0.0, 1.0, 0.0);
        }
        across = normalize(cross(along, helper));
    } else {
        across = normalize(across);
    }
    // A rain streak is as long as the drop travels in `fall.z` seconds; a flake is round.
    //
    // With two caps over it, because at a settled storm's 22 m/s the shutter alone draws a
    // metre-long streak and a hundred thousand of those are a grey sheet rather than rain:
    // never longer than `streak.x` metres, and never longer than `streak.y` pixels on the
    // screen. The second is the one that matters near the lens, where a drop that is short in
    // metres still crosses the frame.
    var half_length = radius;
    // Rain and sleet streak (`fall.z` is their shutter); snow, hail, dust and ash are round.
    if field.fall.z > 0.0 {
        half_length = clamp(speed * field.fall.z * 0.5, radius, field.streak.x);
        let middle = field.view_proj * vec4<f32>(centre, 1.0);
        let end = field.view_proj * vec4<f32>(centre + along * half_length, 1.0);
        if middle.w > 1.0e-4 && end.w > 1.0e-4 {
            // Clip to normalised device coordinates to pixels: the frame's size is one over
            // `frame.screen.xy`, and the ndc span of the whole frame is two.
            let across_screen = (end.xy / end.w - middle.xy / middle.w) * 0.5 / frame.screen.xy;
            let pixels = length(across_screen);
            if pixels > field.streak.y {
                half_length *= field.streak.y / pixels;
            }
        }
    }
    // What is left of the drop's opacity once the far half of the box has thinned out and the
    // wind has spread the drop over a longer streak. Both are per drop rather than per pixel,
    // so they cost the fragment stage nothing.
    let distance_to_camera = length(frame.camera_position.xyz - centre);
    let far_fade = 1.0 - smoothstep(field.streak.z, field.streak.w, distance_to_camera);
    let speed_fade = clamp(field.fall.x / speed, SPEED_FADE_FLOOR, 1.0);
    out.fade = select(far_fade, far_fade * speed_fade, field.fall.z > 0.0);
    let corner = quad_corner(corner_index);
    let world = centre + along * (corner.y * half_length) + across * (corner.x * radius);
    out.clip_position = field.view_proj * vec4<f32>(world, 1.0);
    out.corner = corner;
    // The quad shades like a cylinder lying along its velocity: the normal leans out across
    // the streak and never along it.
    out.normal = normalize(across * corner.x + cross(across, along) * sqrt(max(1.0 - corner.x * corner.x, 0.0)));
    out.world_position = world;
    return out;
}

// The light the sky puts on something facing `n`, whichever of the three skies the frame has.
fn sky_light(n: vec3<f32>) -> vec3<f32> {
    if has_atmosphere() {
        return sky_ambient(n);
    }
    if frame.environment.x > 0.0 {
        return max(sh_irradiance(n), vec3<f32>(0.0)) * frame.environment.x;
    }
    return frame.ambient_color.rgb;
}

@fragment
fn fs_drop(in: DropOut) -> @location(0) vec4<f32> {
    // Soft across the drop, and, for a flake, soft along it too: a streak wants hard ends so
    // it reads as a streak, a flake wants a disc.
    var falloff = 1.0 - abs(in.corner.x);
    if field.fall.z <= 0.0 {
        falloff = clamp(1.0 - length(in.corner), 0.0, 1.0);
    }
    if field.counts.z == PRECIPITATION_HAIL {
        // A stone has an edge: harder than a flake's, softer than a disc's.
        falloff = sqrt(falloff);
    }
    // The vertex stage's own fade is kept out of the squaring below, which shapes the drop
    // across its width and has nothing to do with how far away or how fast it is.
    if falloff * in.fade <= 0.001 {
        discard;
    }
    let look = precipitation_look(field.counts.z);
    let albedo = look.rgb;
    let opacity = look.a;
    let n = normalize(in.normal);
    let l = normalize(-frame.light_direction.xyz);
    // Half the light a drop shows is the sun going through it rather than off it, so the
    // wrapped term keeps the far side lit instead of black.
    let sun = frame.light_color.rgb * (0.3 + 0.7 * max(dot(n, l), 0.0));
    let colour = (sun + sky_light(n)) * albedo;
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let fog = fog_at(in.clip_position, in.world_position, view_depth);
    return vec4<f32>(colour * fog.a + fog.rgb, falloff * falloff * opacity * in.fade);
}

struct SplashOut {
    @builtin(position) clip_position: vec4<f32>,
    // Where on the quad this pixel is, from -1 to 1: the ring is drawn at length 1.
    @location(0) corner: vec2<f32>,
    @location(1) fade: f32,
};

@vertex
fn vs_splash(
    @builtin(vertex_index) corner_index: u32,
    @builtin(instance_index) slot: u32,
) -> SplashOut {
    var out: SplashOut;
    let hit = hits[slot];
    let age = field.origin.w - hit.position_time.w;
    let lifetime = field.camera.w;
    // Rain and sleet splash (kinds 1 and 3 in the slot). A flake, a stone, a mote or a flake of
    // ash landing makes a hit for the surface state and nothing to look at: hail's mark is its
    // bounce.
    let splashes = abs(hit.normal_kind.w - 1.0) < 0.5 || abs(hit.normal_kind.w - 3.0) < 0.5;
    if !splashes || age < 0.0 || age >= lifetime {
        out.clip_position = nowhere();
        return out;
    }
    let t = age / lifetime;
    // The ring widens quickly and then slows, the way a ring on water does. A sleet pellet's
    // is smaller for its size: it is half ice and throws less water.
    let spread = select(14.0, 5.0, hit.normal_kind.w > 2.0);
    let radius = field.fall.y * 2.0 + sqrt(t) * field.fall.y * spread;
    let up = normalize(hit.normal_kind.xyz);
    var helper = vec3<f32>(0.0, 1.0, 0.0);
    if abs(up.y) > 0.9 {
        helper = vec3<f32>(1.0, 0.0, 0.0);
    }
    let tangent = normalize(cross(helper, up));
    let bitangent = cross(up, tangent);
    let corner = quad_corner(corner_index);
    let world = hit.position_time.xyz
        + up * SPLASH_LIFT
        + (tangent * corner.x + bitangent * corner.y) * radius;
    out.clip_position = field.view_proj * vec4<f32>(world, 1.0);
    out.corner = corner;
    out.fade = 1.0 - t;
    return out;
}

@fragment
fn fs_splash(in: SplashOut) -> @location(0) vec4<f32> {
    // A ring, not a disc: bright at the edge of the quad and empty in the middle.
    let r = length(in.corner);
    let ring = clamp(1.0 - abs(r - 0.8) * 5.0, 0.0, 1.0);
    if ring <= 0.001 {
        discard;
    }
    let colour = (frame.light_color.rgb * 0.5 + sky_light(vec3<f32>(0.0, 1.0, 0.0))) * DROP_ALBEDO;
    return vec4<f32>(colour, ring * in.fade * SPLASH_OPACITY);
}
