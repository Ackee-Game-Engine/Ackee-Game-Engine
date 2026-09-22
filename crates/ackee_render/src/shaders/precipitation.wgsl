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

#include "common/lighting.wgsl"
#include "common/precipitation.wgsl"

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

struct DropOut {
    @builtin(position) clip_position: vec4<f32>,
    // Where on the quad this pixel is, from -1 to 1: x across the drop, y along it.
    @location(0) corner: vec2<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) world_position: vec3<f32>,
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
    var half_length = radius;
    if field.counts.z == PRECIPITATION_RAIN {
        half_length = max(radius, speed * field.fall.z * 0.5);
    }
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
    if field.counts.z == PRECIPITATION_SNOW {
        falloff = clamp(1.0 - length(in.corner), 0.0, 1.0);
    }
    if falloff <= 0.001 {
        discard;
    }
    let rain = field.counts.z == PRECIPITATION_RAIN;
    let albedo = select(FLAKE_ALBEDO, DROP_ALBEDO, rain);
    let opacity = select(FLAKE_OPACITY, DROP_OPACITY, rain);
    let n = normalize(in.normal);
    let l = normalize(-frame.light_direction.xyz);
    // Half the light a drop shows is the sun going through it rather than off it, so the
    // wrapped term keeps the far side lit instead of black.
    let sun = frame.light_color.rgb * (0.3 + 0.7 * max(dot(n, l), 0.0));
    let colour = (sun + sky_light(n)) * albedo;
    let view_depth = dot(in.world_position - frame.camera_position.xyz, frame.camera_forward.xyz);
    let fog = fog_at(in.clip_position, in.world_position, view_depth);
    return vec4<f32>(colour * fog.a + fog.rgb, falloff * falloff * opacity);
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
    // Rain splashes. A flake landing makes a hit for the surface state and nothing to look at.
    if hit.normal_kind.w < 0.5 || hit.normal_kind.w > 1.5 || age < 0.0 || age >= lifetime {
        out.clip_position = nowhere();
        return out;
    }
    let t = age / lifetime;
    // The ring widens quickly and then slows, the way a ring on water does.
    let radius = field.fall.y * 2.0 + sqrt(t) * field.fall.y * 14.0;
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
