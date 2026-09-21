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
};

@group(0) @binding(0) var<uniform> air: AtmosphereParams;
@group(0) @binding(1) var lut_sampler: sampler;
#ifdef ATMOSPHERE_TRANSMITTANCE
@group(0) @binding(2) var transmittance_lut: texture_2d<f32>;
#endif
#ifdef ATMOSPHERE_MULTISCATTER
@group(0) @binding(3) var multiscatter_lut: texture_2d<f32>;
#endif
#ifdef ATMOSPHERE_SKY_VIEW
@group(0) @binding(4) var sky_view_lut: texture_2d<f32>;
// The volumetric fog, at the far end of its froxels: the sky is behind all of it.
@group(0) @binding(5) var fog_volume: texture_3d<f32>;
#endif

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

// The nearer root of the ray against the planet, as the product of the two over the farther.
//
// The obvious form, `-r mu - sqrt(discriminant)`, subtracts two numbers near `r` to get one
// near the camera's height, and a camera at sea level has no height: what was left was the
// rounding of forty million, a metre either way and the sign of it a matter of chance. The
// farther root is a sum and loses nothing, and the product of the roots is `r^2 - R^2`, which
// written as a difference of radii is exact where it matters: on the ground it is zero.
fn distance_to_ground(r: f32, mu: f32) -> f32 {
    let discriminant = r * r * (mu * mu - 1.0) + planet_radius() * planet_radius();
    let farther = -r * mu + sqrt(max(discriminant, 0.0));
    let product = max(r - planet_radius(), 0.0) * (r + planet_radius());
    return product / max(farther, 1e-6);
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

#ifdef ATMOSPHERE_TRANSMITTANCE
fn sample_transmittance(r: f32, mu: f32) -> vec3<f32> {
    if hits_ground(r, mu) {
        return vec3<f32>(0.0);
    }
    return textureSampleLevel(transmittance_lut, lut_sampler, transmittance_uv(r, mu), 0.0).rgb;
}
#endif

// ---------------------------------------------------------------------------------------
// The multiple-scattering table: the light that has already bounced, which no longer
// remembers which way it came and so depends only on where the sun is and how high you are.

#ifdef ATMOSPHERE_TRANSMITTANCE
const MULTI_DIRECTIONS: u32 = 32u;
const MULTI_STEPS: u32 = 20u;

fn multiscatter_uv(r: f32, mu_sun: f32) -> vec2<f32> {
    let altitude = clamp(r - planet_radius(), 0.0, top_radius() - planet_radius());
    return vec2<f32>(mu_sun * 0.5 + 0.5, altitude / (top_radius() - planet_radius()));
}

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

@fragment
fn fs_multiple_scattering(in: FullscreenOut) -> @location(0) vec4<f32> {
    let mu_sun = in.uv.x * 2.0 - 1.0;
    let r = planet_radius() + in.uv.y * (top_radius() - planet_radius());
    return vec4<f32>(compute_multiscatter(r, mu_sun), 1.0);
}
#endif

// ---------------------------------------------------------------------------------------
// The sky itself.

#ifdef ATMOSPHERE_MULTISCATTER
fn sample_multiscatter(r: f32, mu_sun: f32) -> vec3<f32> {
    return textureSampleLevel(multiscatter_lut, lut_sampler, multiscatter_uv(r, mu_sun), 0.0).rgb;
}

// The radiance arriving along `view` from a camera at radius `r`, for a sun of unit
// irradiance: the same march `Atmosphere::radiance` takes.
//
// `to_planet` says what ends the ray. The sky ends at the model's own planet, a smooth ball,
// and takes the light that ball reflects. The air in front of a surface does not: the scene's
// geometry ends that ray, and it has already been shaded, shadows and all. Letting the ball
// end it as well put the ball's sunlit ground into the froxels as though the air had
// scattered it -- unshadowed, so it lit the floor of a closed room -- and did so at random,
// because a camera at sea level stands *on* the ball. There the distance to the ground along
// any downward ray is zero, computed as the difference of two numbers near forty million
// whose rounding is worth a metre either way: a froxel whose rounding came out positive hit
// the ground within its slice and took the whole term, and its neighbour took nothing.
fn sky_radiance(r: f32, view: vec3<f32>, sun: vec3<f32>, steps: u32, max_distance: f32, to_planet: bool) -> vec4<f32> {
    let mu = view.y;
    let ground = to_planet && hits_ground(r, mu);
    var distance = distance_to_top(r, mu);
    if ground {
        distance = distance_to_ground(r, mu);
    }
    distance = min(distance, max_distance);
    // No air to look through. A ray that ends on the ground still ends on it, though: standing
    // at sea level and looking down, the distance is zero and what is seen is the ground, not
    // nothing.
    if distance <= 0.0 && !ground {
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

@fragment
fn fs_sky_view(in: FullscreenOut) -> @location(0) vec4<f32> {
    let r = planet_radius() + max(air.planet.z, 0.0);
    let view = sky_view_direction(in.uv);
    let sky = sky_radiance(r, view, air.sun.xyz, SCATTERING_STEPS, 1e9, true);
    return vec4<f32>(sky.rgb * air.sun_colour.rgb, 1.0);
}

// One slice of the aerial-perspective table: what the air between the camera and a point that
// far away adds to it and takes from it. The slices are square in distance, so the near ones
// -- where a metre of air matters most -- are close together.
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
#endif

// ---------------------------------------------------------------------------------------
// The sky behind the scene, with the sun and the moon in it.

#ifdef ATMOSPHERE_SKY_VIEW
// A disc of angular radius `radius` around `centre`, with its edge darkened: a star is a ball
// of gas, and its limb is seen through more of itself, so it is dimmer than its middle. The
// moon gets the same treatment with no darkening, which makes it a flat disc, which is what a
// reflecting body looks like.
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
@vertex
fn vs_sky_background(@builtin(vertex_index) index: u32) -> FullscreenOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: FullscreenOut;
    out.position = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 1.0, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_background(in: FullscreenOut) -> @location(0) vec4<f32> {
    let ndc = vec2<f32>(in.uv.x * 2.0 - 1.0, 1.0 - in.uv.y * 2.0);
    let far = air.inverse_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    let view = normalize(far.xyz / far.w - air.camera.xyz);
    var colour = textureSampleLevel(sky_view_lut, lut_sampler, sky_view_uv(view), 0.0).rgb;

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
        colour += air.moon_colour.rgb * through * moon_disc / solid_angle;
    }
    // And the fog in front of all of it, which is where a shaft of light is seen.
    if air.fog.z > 0.0 {
        let screen = in.position.xy * air.fog.xy;
        let fog = textureSampleLevel(fog_volume, lut_sampler, vec3<f32>(screen, 1.0), 0.0);
        colour = colour * fog.a + fog.rgb;
    }
    return vec4<f32>(colour, 1.0);
}

// A box filter down one mip of the sky-view table. Its high mips are the blurred sky, which is
// what a rough surface reflects and what the ambient light reads.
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
#endif
