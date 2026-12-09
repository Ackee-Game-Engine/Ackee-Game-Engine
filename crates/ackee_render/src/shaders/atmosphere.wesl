// A physically based sky, built each frame into three small tables (atmosphere.rs).
//
// This is the same model as `ackee_asset::atmosphere`, transliterated: the same constants, the
// same integral, the same step rule. Where the two differ it is because this one reads a table
// the other computes directly, and the tables are fine enough that the difference stays inside
// a percent. If you change one, change the other, and the tests will tell you if you did not.
//
// Four passes build it:
//   - `fs_transmittance` -- how much light survives the trip out of the air, per altitude and
//     per direction. Everything else reads it, so it comes first.
//   - `fs_multiple_scattering` -- the light that has bounced more than once, as a factor.
//   - `fs_sky_view` -- the sky itself, as a lat-long image the background and the shading both
//     sample. Its mips are the blurred sky, which is what the ambient light reads.
//   - `fs_aerial` -- one slice of the froxel table: what the air between the camera and a
//     point adds and takes away, which is why a distant hill is blue.
//
// A fifth, `fs_background`, draws the sky behind the scene with the sun and moon in it.

import package::common::clouds::{
    CLOUD_COLUMN_FILL, cloud_coverage, cloud_field, cloud_phase, cloud_slab_hit,
    cloud_sun_transmittance, cloud_thickness, has_clouds
};

struct AtmosphereParams {
    inverse_view_proj: mat4x4<f32>,
    // xyz: how strongly air scatters, per km at sea level; w: the height it thins by e over
    rayleigh: vec4<f32>,
    // x: aerosol scattering, y: aerosol absorption, z: their scale height, w: how forward
    // they scatter
    mie: vec4<f32>,
    // xyz: how strongly ozone absorbs at its peak, w: the altitude of that peak
    ozone: vec4<f32>,
    // xyz: what the ground reflects, w: how far the ozone layer reaches either side
    ground: vec4<f32>,
    // x: the planet's radius, y: the top of the air, z: the camera's altitude in km,
    // w: how far the aerial perspective table reaches, in km
    planet: vec4<f32>,
    // xyz: the direction towards the sun, w: how wide it looks, in radians
    sun: vec4<f32>,
    // rgb: the sun's colour times its intensity, w: how much its limb darkens
    sun_colour: vec4<f32>,
    // xyz: the direction towards the moon, w: how wide it looks, in radians
    moon: vec4<f32>,
    // rgb: the moon's colour times its intensity, w: unused
    moon_colour: vec4<f32>,
    // xyz: the camera in world space, w: which slice of the aerial table this pass is filling
    camera: vec4<f32>,
    // xy: one over the frame's width and height, z: 1 when there is fog to look through
    fog: vec4<f32>,
    // The cloud deck (clouds.rs), as `common/clouds.wgsl` unpacks it.
    cloud_slab: vec4<f32>,
    cloud_weather: vec4<f32>,
    cloud_detail: vec4<f32>,
    // x: which of the two cloud targets this frame's march wrote, y: 1 when there is a deck to
    // composite over the sky, z: how bright the stars are, w: the seconds they twinkle at
    cloud_view: vec4<f32>,
    // x: how much of an image sky drawn under the background shows through it (Phase 50d)
    image: vec4<f32>,
    // The night (Phase 50e): x 1 when a catalogue's stars replace the hashed field, y how bright
    // the Milky Way is, z 1 when the moon is drawn lit for its phase, w how bright earthshine is
    night: vec4<f32>,
    // The rows of the turn from the world to the night sky's equatorial frame.
    night_x: vec4<f32>,
    night_y: vec4<f32>,
    night_z: vec4<f32>,
    // xyz: the direction the moon is lit from, for the date's phase; w: how much of it is lit
    moon_phase: vec4<f32>,
    // Where the camera sees what the background draws, 0 to 1 across the frame: the camera's
    // is this view's times xy plus zw. (1, 1, 0, 0) for the camera; a scope's lens (scope.rs)
    // reads the camera's cloud deck and fog through it.
    remap: vec4<f32>,
};


@group(0) @binding(0) var<uniform> air: AtmosphereParams;
@group(0) @binding(1) var lut_sampler: sampler;
@if(ATMOSPHERE_TRANSMITTANCE)
@group(0) @binding(2) var transmittance_lut: texture_2d<f32>;
@if(ATMOSPHERE_MULTISCATTER)
@group(0) @binding(3) var multiscatter_lut: texture_2d<f32>;
@if(ATMOSPHERE_SKY_VIEW)
@group(0) @binding(4) var sky_view_lut: texture_2d<f32>;
// The volumetric fog, at the far end of its froxels: the sky is behind all of it.
@if(ATMOSPHERE_SKY_VIEW)
@group(0) @binding(5) var fog_volume: texture_3d<f32>;
// The cloud deck at quarter resolution (clouds.rs): rgb what it scattered towards the eye, a
// what is left of what is behind it. Both targets of the march's ping-pong are bound and
// `air.cloud_view.x` says which one this frame wrote, which saves a bind group a frame.
@if(ATMOSPHERE_SKY_VIEW)
@group(0) @binding(6) var cloud_layer_a: texture_2d<f32>;
@if(ATMOSPHERE_SKY_VIEW)
@group(0) @binding(7) var cloud_layer_b: texture_2d<f32>;
// The night sky's map (Phase 50e): a catalogue's stars in rgb and the Milky Way in alpha, in
// the equatorial frame. 1x1 black where the scene asks for neither.
@if(ATMOSPHERE_SKY_VIEW)
@group(0) @binding(8) var night_sky: texture_cube<f32>;

const PI: f32 = 3.14159265;
// Steps of each integral, matching `ackee_asset::atmosphere`.
const TRANSMITTANCE_STEPS: u32 = 40u;
const SCATTERING_STEPS: u32 = 48u;
const AERIAL_STEPS: u32 = 12u;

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

fn planet_radius() -> f32 { return air.planet.x; }
fn top_radius() -> f32 { return air.planet.y; }

// The density of each component at an altitude, as a fraction of its sea-level value.
fn densities(altitude: f32) -> vec3<f32> {
    let rayleigh = exp(-altitude / air.rayleigh.w);
    let mie = exp(-altitude / air.mie.z);
    let ozone = max(0.0, 1.0 - abs(altitude - air.ozone.w) / air.ground.w);
    return vec3<f32>(rayleigh, mie, ozone);
}

// What a kilometre of air at this altitude takes out of a beam, by scattering or absorbing.
fn extinction(altitude: f32) -> vec3<f32> {
    let d = densities(altitude);
    return air.rayleigh.xyz * d.x
        + vec3<f32>((air.mie.x + air.mie.y) * d.y)
        + air.ozone.xyz * d.z;
}

// What it scatters rather than absorbs: air in rgb, aerosols in the fourth.
fn scattering(altitude: f32) -> vec4<f32> {
    let d = densities(altitude);
    return vec4<f32>(air.rayleigh.xyz * d.x, air.mie.x * d.y);
}

fn hits_ground(r: f32, mu: f32) -> bool {
    return mu < 0.0 && r * r * (mu * mu - 1.0) + planet_radius() * planet_radius() >= 0.0;
}

fn distance_to_top(r: f32, mu: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + top_radius() * top_radius();
    return max(0.0, -r * mu + sqrt(max(discriminant, 0.0)));
}

fn distance_to_ground(r: f32, mu: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + planet_radius() * planet_radius();
    return max(0.0, -r * mu - sqrt(max(discriminant, 0.0)));
}

fn radius_at(r: f32, mu: f32, t: f32) -> f32 {
    return sqrt(max(t * t + 2.0 * r * mu * t + r * r, 0.0));
}

// The analytic integral of in-scattering across one step: the light scattered in is itself
// attenuated on the way across, and over a step of kilometres that shows.
fn integrate_step(in_scatter: vec3<f32>, ext: vec3<f32>, segment: vec3<f32>) -> vec3<f32> {
    let safe = max(ext, vec3<f32>(1e-9));
    return in_scatter * (vec3<f32>(1.0) - segment) / safe;
}

// The sky-view table is a lat-long image with the horizon stretched: most of what an eye
// notices in a sky happens within a few degrees of it, and a linear elevation would spend its
// rows on the empty blue overhead.
fn sky_view_direction(uv: vec2<f32>) -> vec3<f32> {
    let azimuth = (uv.x - 0.5) * 2.0 * PI;
    let l = uv.y * 2.0 - 1.0;
    let elevation = sign(l) * l * l * (PI * 0.5);
    let cos_e = cos(elevation);
    return vec3<f32>(cos_e * sin(azimuth), sin(elevation), -cos_e * cos(azimuth));
}

fn sky_view_uv(direction: vec3<f32>) -> vec2<f32> {
    let elevation = asin(clamp(direction.y, -1.0, 1.0));
    let azimuth = atan2(direction.x, -direction.z);
    let l = elevation / (PI * 0.5);
    return vec2<f32>(azimuth / (2.0 * PI) + 0.5, sqrt(abs(l)) * sign(l) * 0.5 + 0.5);
}

fn rayleigh_phase(cos_theta: f32) -> f32 {
    return 3.0 / (16.0 * PI) * (1.0 + cos_theta * cos_theta);
}

fn henyey_greenstein(cos_theta: f32, g_in: f32) -> f32 {
    let g = clamp(g_in, -0.99, 0.99);
    let denominator = 1.0 + g * g - 2.0 * g * cos_theta;
    return (1.0 - g * g) / (4.0 * PI * pow(max(denominator, 1e-4), 1.5));
}

// ---------------------------------------------------------------------------------------
// The transmittance table: u is the cosine with straight up, v is the altitude.

fn transmittance_uv(r: f32, mu: f32) -> vec2<f32> {
    let altitude = clamp(r - planet_radius(), 0.0, top_radius() - planet_radius());
    return vec2<f32>(mu * 0.5 + 0.5, altitude / (top_radius() - planet_radius()));
}

fn compute_transmittance(r: f32, mu: f32) -> vec3<f32> {
    if hits_ground(r, mu) {
        return vec3<f32>(0.0);
    }
    let distance = distance_to_top(r, mu);
    let step = distance / f32(TRANSMITTANCE_STEPS);
    var optical_depth = vec3<f32>(0.0);
    for (var i = 0u; i < TRANSMITTANCE_STEPS; i++) {
        let t = (f32(i) + 0.5) * step;
        let altitude = max(radius_at(r, mu, t) - planet_radius(), 0.0);
        optical_depth += extinction(altitude) * step;
    }
    return exp(-optical_depth);
}

@fragment
fn fs_transmittance(in: FullscreenOut) -> @location(0) vec4<f32> {
    let mu = in.uv.x * 2.0 - 1.0;
    let r = planet_radius() + in.uv.y * (top_radius() - planet_radius());
    return vec4<f32>(compute_transmittance(r, mu), 1.0);
}

@if(ATMOSPHERE_TRANSMITTANCE)
fn sample_transmittance(r: f32, mu: f32) -> vec3<f32> {
    if hits_ground(r, mu) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(r, mu), 0.0).rgb;
}

// ---------------------------------------------------------------------------------------
// The multiple-scattering table: the light that has already bounced, which no longer
// remembers which way it came and so depends only on where the sun is and how high you are.

@if(ATMOSPHERE_TRANSMITTANCE)
const MULTI_DIRECTIONS: u32 = 32u;
@if(ATMOSPHERE_TRANSMITTANCE)
const MULTI_STEPS: u32 = 20u;

@if(ATMOSPHERE_TRANSMITTANCE)
fn multiscatter_uv(r: f32, mu_sun: f32) -> vec2<f32> {
    let altitude = clamp(r - planet_radius(), 0.0, top_radius() - planet_radius());
    return vec2<f32>(mu_sun * 0.5 + 0.5, altitude / (top_radius() - planet_radius()));
}

@if(ATMOSPHERE_TRANSMITTANCE)
fn compute_multiscatter(r: f32, mu_sun: f32) -> vec3<f32> {
    let sun = vec3<f32>(sqrt(max(1.0 - mu_sun * mu_sun, 0.0)), mu_sun, 0.0);
    var scattered = vec3<f32>(0.0);
    var transferred = vec3<f32>(0.0);
    for (var i = 0u; i < MULTI_DIRECTIONS; i++) {
        // A Fibonacci sphere: even directions with no table and no clumping at the poles.
        let t = (f32(i) + 0.5) / f32(MULTI_DIRECTIONS);
        let cos_theta = 1.0 - 2.0 * t;
        let sin_theta = sqrt(max(1.0 - cos_theta * cos_theta, 0.0));
        let phi = f32(i) * PI * (3.0 - sqrt(5.0));
        let direction = vec3<f32>(sin_theta * cos(phi), cos_theta, sin_theta * sin(phi));

        let mu = direction.y;
        let ground = hits_ground(r, mu);
        var distance = distance_to_top(r, mu);
        if ground {
            distance = distance_to_ground(r, mu);
        }
        let step = distance / f32(MULTI_STEPS);
        var path = vec3<f32>(1.0);
        var luminance = vec3<f32>(0.0);
        var transfer = vec3<f32>(0.0);
        for (var j = 0u; j < MULTI_STEPS; j++) {
            let s = (f32(j) + 0.5) * step;
            let radius = radius_at(r, mu, s);
            let altitude = max(radius - planet_radius(), 0.0);
            let ext = extinction(altitude);
            let scatter4 = scattering(altitude);
            let scatter = scatter4.xyz + vec3<f32>(scatter4.w);
            let segment = exp(-ext * step);
            let up = (vec3<f32>(0.0, r, 0.0) + direction * s) / radius;
            let mu_s = dot(up, sun);
            let sun_t = sample_transmittance(radius, mu_s);
            // Isotropic: a bounce has forgotten the direction it came from.
            let phase = 1.0 / (4.0 * PI);
            luminance += path * integrate_step(scatter * sun_t * phase, ext, segment);
            transfer += path * integrate_step(scatter * phase, ext, segment);
            path *= segment;
        }
        if ground {
            let radius = radius_at(r, mu, distance);
            let up = (vec3<f32>(0.0, r, 0.0) + direction * distance) / radius;
            let mu_s = dot(up, sun);
            if mu_s > 0.0 {
                let albedo = air.ground.xyz / PI;
                luminance += path * albedo * mu_s * sample_transmittance(radius, mu_s);
            }
        }
        scattered += luminance;
        transferred += transfer;
    }
    let uniform_weight = 1.0 / f32(MULTI_DIRECTIONS);
    let total = scattered * uniform_weight;
    let passed = min(transferred * uniform_weight, vec3<f32>(0.98));
    // The geometric sum of every later bounce, assuming each looks like the one before.
    return total / (vec3<f32>(1.0) - passed);
}

@if(ATMOSPHERE_TRANSMITTANCE)
@fragment
fn fs_multiple_scattering(in: FullscreenOut) -> @location(0) vec4<f32> {
    let mu_sun = in.uv.x * 2.0 - 1.0;
    let r = planet_radius() + in.uv.y * (top_radius() - planet_radius());
    return vec4<f32>(compute_multiscatter(r, mu_sun), 1.0);
}

// ---------------------------------------------------------------------------------------
// The sky itself.

@if(ATMOSPHERE_MULTISCATTER)
fn sample_multiscatter(r: f32, mu_sun: f32) -> vec3<f32> {
    return textureSampleLevel(multiscatter_lut, lut_sampler, multiscatter_uv(r, mu_sun), 0.0).rgb;
}

// The radiance arriving along `view` from a camera at radius `r`, for a sun of unit
// irradiance: the same march `Atmosphere::radiance` takes.
//
// `planet` is whether the planet's ground is there to stop the ray and light its end: it is for
// the sky, whose rays below the horizon end on the ground the scene does not draw. It is not for
// the aerial perspective, whose rays end on the scene's own surfaces: the table is the air in
// front of them, and the planet's ground is not in front of anything. A camera at sea level --
// every scene that leaves the altitude at zero -- stands on that ground, so a ray tipped below
// the horizon meets it at a distance that is zero give or take the rounding in
// `distance_to_ground`, a few metres either way from one texel to the next. Stopped there and
// lit by the ground's own albedo, the table put the sunlit planet over half the texels of every
// floor seen from above and nothing over the others: blotches the size of a table texel, which
// show wherever the floor itself is dark (under a roof, in a mine) and hide in open sun.
@if(ATMOSPHERE_MULTISCATTER)
fn sky_radiance(r: f32, view: vec3<f32>, sun: vec3<f32>, steps: u32, max_distance: f32, planet: bool) -> vec4<f32> {
    let mu = view.y;
    let ground = planet && hits_ground(r, mu);
    var distance = distance_to_top(r, mu);
    if ground {
        distance = distance_to_ground(r, mu);
    }
    distance = min(distance, max_distance);
    if distance <= 0.0 {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let cos_sun = dot(view, sun);
    let phase_r = rayleigh_phase(cos_sun);
    let phase_m = henyey_greenstein(cos_sun, air.mie.w);
    let step = distance / f32(steps);
    var path = vec3<f32>(1.0);
    var luminance = vec3<f32>(0.0);
    for (var i = 0u; i < steps; i++) {
        let t = (f32(i) + 0.5) * step;
        let radius = radius_at(r, mu, t);
        let altitude = max(radius - planet_radius(), 0.0);
        let ext = extinction(altitude);
        let scatter4 = scattering(altitude);
        let segment = exp(-ext * step);
        let up = (vec3<f32>(0.0, r, 0.0) + view * t) / radius;
        let mu_s = dot(up, sun);
        let sun_t = sample_transmittance(radius, mu_s);
        let single = (scatter4.xyz * phase_r + vec3<f32>(scatter4.w * phase_m)) * sun_t;
        let multi = (scatter4.xyz + vec3<f32>(scatter4.w)) * sample_multiscatter(radius, mu_s);
        luminance += path * integrate_step(single + multi, ext, segment);
        path *= segment;
    }
    if ground && distance < max_distance {
        let radius = radius_at(r, mu, distance);
        let up = (vec3<f32>(0.0, r, 0.0) + view * distance) / radius;
        let mu_s = dot(up, sun);
        if mu_s > 0.0 {
            let albedo = air.ground.xyz / PI;
            luminance += path * albedo * mu_s * sample_transmittance(radius, mu_s);
        }
    }
    // The fourth channel is what is left of whatever lies beyond, averaged over the three.
    return vec4<f32>(luminance, dot(path, vec3<f32>(1.0 / 3.0)));
}

// How many steps of the cloud deck the sky-view table marches (see `fs_sky_view`).
@if(ATMOSPHERE_MULTISCATTER)
const SKY_CLOUD_STEPS: u32 = 8u;

// The deck as the *table* sees it: a cheap eight-step march of the weather map alone, with no
// shape volume and no light ray.
//
// This is the clouds feeding the image-based lighting, which is what makes an overcast scene
// go flat and grey without anything being told to: the table's mips are the ambient light and
// the rough reflections, so a deck in the table is a deck in every surface in the frame.
//
// The picture gets the real deck over the top of this (`fs_background`), and the two do not
// double-count: the composite multiplies whatever the table held by the marched deck's own
// transmittance, so wherever the real deck is opaque the cheap one is multiplied away, and
// wherever it is clear both are.
//
// Returns the light the deck adds and, in `a`, what is left of the sky behind it.
@if(ATMOSPHERE_MULTISCATTER)
fn sky_cloud_term(origin: vec3<f32>, view: vec3<f32>, sun_light: vec3<f32>) -> vec4<f32> {
    let f = cloud_field(air.cloud_slab, air.cloud_weather, air.cloud_detail);
    let hit = cloud_slab_hit(f, origin, view);
    let enter = hit.x;
    let exit = min(hit.y, enter + 8000.0);
    if enter >= exit {
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let thickness = f.top - f.bottom;
    let step = (exit - enter) / f32(SKY_CLOUD_STEPS);
    // One phase term for the whole ray: a table this size cannot show the difference and the
    // silver lining is the picture's business, not the ambient light's.
    let phase = mix(
        cloud_phase(dot(view, air.sun.xyz), 0.6),
        cloud_phase(dot(view, air.sun.xyz), -0.24),
        0.4,
    );
    var luminance = vec3<f32>(0.0);
    var transmittance = 1.0;
    for (var i = 0u; i < SKY_CLOUD_STEPS; i++) {
        let p = origin + view * (enter + (f32(i) + 0.5) * step);
        let coverage = cloud_coverage(f, p.xz);
        if coverage <= 0.0 {
            continue;
        }
        let height = clamp((p.y - f.bottom) / thickness, 0.0, 1.0);
        if height > cloud_thickness(f, coverage) {
            continue;
        }
        let density = pow(coverage, 1.5) * f.density * CLOUD_COLUMN_FILL;
        let lit = cloud_sun_transmittance(f, p, air.sun.xyz);
        let segment = exp(-density * step);
        luminance += transmittance * sun_light * lit * phase * (1.0 - segment);
        transmittance *= segment;
    }
    return vec4<f32>(luminance, transmittance);
}

@if(ATMOSPHERE_MULTISCATTER)
@fragment
fn fs_sky_view(in: FullscreenOut) -> @location(0) vec4<f32> {
    let r = planet_radius() + max(air.planet.z, 0.0);
    let view = sky_view_direction(in.uv);
    let sky = sky_radiance(r, view, air.sun.xyz, SCATTERING_STEPS, 1e9, true);
    var colour = sky.rgb * air.sun_colour.rgb;
    // The moon's own scattering, so that a night sky is a night sky and not a black one.
    //
    // The same integral at the moon's direction, at half the steps, times what the moon is
    // putting out -- which is the sun's light off a grey ball and is four or five orders of
    // magnitude down, so it shows only once the sun's own term has gone. A scene with no moon
    // light has a zero colour here and the branch costs nothing.
    let moonlight = air.moon_colour.r + air.moon_colour.g + air.moon_colour.b;
    if moonlight > 0.0 {
        let moon = sky_radiance(r, view, air.moon.xyz, SCATTERING_STEPS / 2u, 1e9, true);
        colour += moon.rgb * air.moon_colour.rgb;
    }
    if has_clouds(air.cloud_slab) {
        let deck = sky_cloud_term(air.camera.xyz, view, air.sun_colour.rgb);
        colour = colour * deck.a + deck.rgb;
    }
    return vec4<f32>(colour, 1.0);
}

// One slice of the aerial-perspective table: what the air between the camera and a point that
// far away adds to it and takes from it. The slices are square in distance, so the near ones
// -- where a metre of air matters most -- are close together.
@if(ATMOSPHERE_MULTISCATTER)
@fragment
fn fs_aerial(in: FullscreenOut) -> @location(0) vec4<f32> {
    let slice = (air.camera.w + 0.5) / 32.0;
    let distance = slice * slice * air.planet.w;
    let far = air.inverse_view_proj * vec4<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0, 1.0, 1.0);
    let view = normalize(far.xyz / far.w - air.camera.xyz);
    let r = planet_radius() + max(air.planet.z, 0.0);
    let sky = sky_radiance(r, view, air.sun.xyz, AERIAL_STEPS, distance, false);
    return vec4<f32>(sky.rgb * air.sun_colour.rgb, sky.a);
}

// ---------------------------------------------------------------------------------------
// The sky behind the scene, with the sun and the moon in it.

// A disc of angular radius `radius` around `centre`, with its edge darkened: a star is a ball
// of gas, and its limb is seen through more of itself, so it is dimmer than its middle. The
// moon gets the same treatment with no darkening, which makes it a flat disc, which is what a
// reflecting body looks like.
@if(ATMOSPHERE_SKY_VIEW)
fn disc(view: vec3<f32>, centre: vec3<f32>, radius: f32, darkening: f32) -> f32 {
    let angle = acos(clamp(dot(view, centre), -1.0, 1.0));
    if angle > radius || radius <= 0.0 {
        return 0.0;
    }
    // How far across the disc, from 0 in the middle to 1 at the rim.
    let across = angle / radius;
    let mu = sqrt(max(1.0 - across * across, 0.0));
    // A soft edge over the last of the disc, so the rim is not a staircase.
    let edge = 1.0 - smoothstep(0.98, 1.0, across);
    return edge * (1.0 - darkening * (1.0 - mu));
}

// The background is drawn inside the forward pass, at the far plane, so whatever was drawn
// before it wins the depth test and the sky fills what is left.
@if(ATMOSPHERE_SKY_VIEW)
@vertex
fn vs_sky_background(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    out.uv = uv;
    return out;
}

// How many cells of direction space a star field is cut into on each axis, what fraction of
// them hold a star, and how wide a star is drawn as a fraction of its cell.
//
// A cell is about two thirds of a degree and a star about a fifth of one, which is a dozen
// times a real star's size. Deliberately: a star drawn at its true size is a *sub-pixel* point
// even at 1080p, and a sub-pixel point sampled once a pixel is a point that flickers as the
// camera turns and that no test at any sane resolution can find. A fifth of a degree is three
// pixels at 1080p, which is about what a photograph of a bright star comes out as anyway.
//
// A tenth of the cells holding one puts a few thousand stars in the sky, which is the order a
// dark night shows.
@if(ATMOSPHERE_SKY_VIEW)
const STAR_CELLS: f32 = 80.0;
@if(ATMOSPHERE_SKY_VIEW)
const STAR_FRACTION: f32 = 0.10;
@if(ATMOSPHERE_SKY_VIEW)
const STAR_RADIUS: f32 = 0.3;

// Three well-spread numbers from a cell of that lattice. The same finalizer the rest of the
// engine's seeded work uses, so a star's place is a function of where it is and nothing else:
// the sky is the same sky every run, and a replay records it.
@if(ATMOSPHERE_SKY_VIEW)
fn star_hash(cell: vec3<f32>) -> vec3<f32> {
    var x = (u32(i32(cell.x)) * 0x9e3779b9u)
        ^ (u32(i32(cell.y)) * 0x85ebca6bu)
        ^ (u32(i32(cell.z)) * 0xc2b2ae35u);
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return vec3<f32>(
        f32(x & 0x3ffu) * (1.0 / 1023.0),
        f32((x >> 10u) & 0x3ffu) * (1.0 / 1023.0),
        f32((x >> 20u) & 0x3ffu) * (1.0 / 1023.0),
    );
}

// How bright the star in this direction is, twinkling at `seconds`.
//
// One cell is looked at rather than its neighbours too: a star is drawn well inside its own
// cell, so nothing crosses a boundary and a single hash is the whole field. The twinkle is a
// sine whose rate and phase come out of the same hash, so every star flickers at its own speed
// and the sky repeats tick for tick.
@if(ATMOSPHERE_SKY_VIEW)
fn star_field(direction: vec3<f32>, seconds: f32) -> f32 {
    let p = direction * STAR_CELLS;
    let cell = floor(p);
    let h = star_hash(cell);
    if h.z < 1.0 - STAR_FRACTION {
        return 0.0;
    }
    // Where in the cell it sits, kept away from the walls.
    let centre = vec3<f32>(h.x, h.y, fract(h.x + h.y)) * 0.5 + 0.25;
    let falloff = 1.0 - smoothstep(0.0, STAR_RADIUS, length(p - cell - centre));
    // A magnitude distribution: most stars are faint and a few are not.
    let magnitude = pow(fract(h.z * 41.0), 3.0);
    let twinkle = 0.6 + 0.4 * sin(seconds * (1.5 + h.x * 6.0) + h.y * 6.28318531);
    return falloff * falloff * magnitude * twinkle;
}

// A world direction in the night sky's own frame: equatorial, x towards the vernal equinox and
// z towards the north celestial pole, turned by the latitude and the sidereal time the engine
// works out from the weather's clock (Phase 50e).
@if(ATMOSPHERE_SKY_VIEW)
fn equatorial(view: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(air.night_x.xyz, view), dot(air.night_y.xyz, view), dot(air.night_z.xyz, view));
}

// A cheap value noise of a 2D point, for the moon's face: the same finalizer as the stars.
@if(ATMOSPHERE_SKY_VIEW)
fn moon_noise(p: vec2<f32>) -> f32 {
    let cell = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = star_hash(vec3<f32>(cell, 7.0)).x;
    let b = star_hash(vec3<f32>(cell + vec2<f32>(1.0, 0.0), 7.0)).x;
    let c = star_hash(vec3<f32>(cell + vec2<f32>(0.0, 1.0), 7.0)).x;
    let d = star_hash(vec3<f32>(cell + vec2<f32>(1.0, 1.0), 7.0)).x;
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// The moon's albedo across its face, about 1 on average: bright highlands and the darker
// maria, from a few octaves of noise on the face's own coordinates. The moon keeps one face to
// the Earth, so a point of the disc is always the same point of the moon.
@if(ATMOSPHERE_SKY_VIEW)
fn moon_albedo(p: vec2<f32>) -> f32 {
    var total = 0.0;
    var scale = 2.2;
    var weight = 0.55;
    for (var i = 0; i < 4; i++) {
        total += moon_noise(p * scale + vec2<f32>(f32(i) * 3.1, f32(i) * 1.7)) * weight;
        scale *= 2.3;
        weight *= 0.5;
    }
    // The large dark seas, then the small-scale grain over everything.
    let maria = smoothstep(0.52, 0.62, total);
    return 1.15 - 0.45 * maria + 0.12 * (total - 0.5);
}

// What the moon's surface does with the light at a point of its disc (Phase 50e): lit from the
// direction the engine gives for the date's phase, as a sphere, with earthshine on its dark
// side, and textured. The disc's average at full is the flat disc's, so the moonlight it
// stands for is unchanged.
@if(ATMOSPHERE_SKY_VIEW)
fn moon_surface(view: vec3<f32>) -> f32 {
    let m = air.moon.xyz;
    let radius = max(sin(air.moon.w * 0.5), 1e-6);
    var helper = vec3<f32>(0.0, 1.0, 0.0);
    if abs(m.y) > 0.99 {
        helper = vec3<f32>(1.0, 0.0, 0.0);
    }
    let right = normalize(cross(helper, m));
    let up = cross(m, right);
    let x = dot(view, right) / radius;
    let y = dot(view, up) / radius;
    let z = sqrt(max(1.0 - x * x - y * y, 0.0));
    // The face we see points back at us.
    let normal = x * right + y * up - z * m;
    let sunlit = max(dot(normal, air.moon_phase.xyz), 0.0);
    let earthshine = air.night.w * (1.0 - air.moon_phase.w);
    return moon_albedo(vec2<f32>(x, y)) * (1.5 * sunlit + earthshine);
}

// The sky, the stars and the discs, then the cloud deck and the fog over them.
//
// `image` is how much of an image sky drawn under this pass shows through it (Phase 50d): the
// colour is the computed sky's share of the composite with the deck and the fog laid over, and
// the alpha what is left of what was drawn under it, which the pipeline that draws over an
// image multiplies it by. At 0 it is the computed sky alone, exactly as before images could
// be under it.
@if(ATMOSPHERE_SKY_VIEW)
fn background(in: FullscreenOut, image: f32) -> vec4<f32> {
    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let far = air.inverse_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let view = normalize(far.xyz / far.w - air.camera.xyz);
    var colour = textureSampleLevel(sky_view_lut, lut_sampler, sky_view_uv(view), 0.0).rgb;

    // The stars, behind everything else in the sky and before the deck that hides them. Their
    // brightness is faded out by the sun's own elevation on the way in, so this is zero for
    // most of the day and the branch is skipped.
    if air.cloud_view.z > 0.0 && view.y > -0.05 {
        if air.night.x > 0.0 || air.night.y > 0.0 {
            // A catalogue's stars and the Milky Way, from the night sky's map in its own
            // frame. The stars twinkle by the same hash the field's do, region by region.
            let e = equatorial(view);
            let night = textureSampleLevel(night_sky, lut_sampler, e, 0.0);
            let h = star_hash(floor(e * STAR_CELLS));
            let twinkle = 0.75 + 0.25 * sin(air.cloud_view.w * (1.5 + h.x * 6.0) + h.y * 6.28318531);
            colour += night.rgb * air.night.x * twinkle * air.cloud_view.z;
            colour += vec3<f32>(0.78, 0.8, 0.95) * night.a * air.night.y * air.cloud_view.z;
        }
        if air.night.x <= 0.0 {
            let star = star_field(view, air.cloud_view.w);
            colour += vec3<f32>(0.82, 0.88, 1.0) * star * air.cloud_view.z;
        }
    }

    let r = planet_radius() + max(air.planet.z, 0.0);
    // The sun, if it is up and this pixel is on it. Its own light has to come through the air
    // to reach the eye, which is what reddens it at the horizon.
    let sun_disc = disc(view, air.sun.xyz, air.sun.w * 0.5, air.sun_colour.w);
    if sun_disc > 0.0 {
        let through = sample_transmittance(r, air.sun.xyz.y);
        // A disc of this angular size subtends this solid angle, and the sun's irradiance is
        // spread over it: a smaller sun of the same brightness is a brighter disc.
        let solid_angle = max(2.0 * PI * (1.0 - cos(air.sun.w * 0.5)), 1e-9);
        colour += air.sun_colour.rgb * through * sun_disc / solid_angle;
    }
    let moon_disc = disc(view, air.moon.xyz, air.moon.w * 0.5, 0.0);
    if moon_disc > 0.0 {
        let through = sample_transmittance(r, max(air.moon.xyz.y, 0.0));
        let solid_angle = max(2.0 * PI * (1.0 - cos(air.moon.w * 0.5)), 1e-9);
        if air.night.z > 0.0 {
            colour += air.moon_colour.rgb * through * moon_disc / solid_angle * moon_surface(view);
        } else {
            colour += air.moon_colour.rgb * through * moon_disc / solid_angle;
        }
    }
    // An image under the computed sky shows through by its weight.
    var keep = image;
    if image > 0.0 {
        colour *= 1.0 - image;
    }
    // The cloud deck over the sky, the stars and both discs.
    //
    // This is also, and for nothing, what hides the sun behind a cloud: the disc was added a
    // few lines up, so a deck that lets a hundredth of the light through leaves a hundredth of
    // the disc. It goes on *before* the fog below, so a cloud a kilometre up takes the same
    // haze the sky behind it does.
    if air.cloud_view.y > 0.0 {
        let deck_uv = in.uv * air.remap.xy + air.remap.zw;
        var deck = textureSampleLevel(cloud_layer_a, lut_sampler, deck_uv, 0.0);
        if air.cloud_view.x > 0.5 {
            deck = textureSampleLevel(cloud_layer_b, lut_sampler, deck_uv, 0.0);
        }
        colour = colour * deck.a + deck.rgb;
        keep *= deck.a;
    }
    // And the fog in front of all of it, which is where a shaft of light is seen.
    if air.fog.z > 0.0 {
        let screen = in.position.xy * air.fog.xy * air.remap.xy + air.remap.zw;
        let fog = textureSampleLevel(fog_volume, lut_sampler, vec3<f32>(screen, 1.0), 0.0);
        colour = colour * fog.a + fog.rgb;
        keep *= fog.a;
    }
    return vec4<f32>(colour, keep);
}

@if(ATMOSPHERE_SKY_VIEW)
@fragment
fn fs_background(in: FullscreenOut) -> @location(0) vec4<f32> {
    return vec4<f32>(background(in, 0.0).rgb, 1.0);
}

// The same over an image sky the sky pass drew first (Phase 50d): blended as the colour plus
// what was drawn times the alpha, so the image shows by its weight under the deck and the fog.
@if(ATMOSPHERE_SKY_VIEW)
@fragment
fn fs_background_over(in: FullscreenOut) -> @location(0) vec4<f32> {
    return background(in, air.image.x);
}

// A box filter down one mip of the sky-view table. Its high mips are the blurred sky, which is
// what a rough surface reflects and what the ambient light reads.
@if(ATMOSPHERE_SKY_VIEW)
@fragment
fn fs_downsample(in: FullscreenOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(sky_view_lut, 0));
    let texel = 1.0 / size;
    var total = vec4<f32>(0.0);
    for (var y = -1; y <= 0; y++) {
        for (var x = -1; x <= 0; x++) {
            let offset = (vec2<f32>(f32(x), f32(y)) + 0.5) * texel;
            total += textureSampleLevel(sky_view_lut, lut_sampler, in.uv + offset, 0.0);
        }
    }
    return total * 0.25;
}
