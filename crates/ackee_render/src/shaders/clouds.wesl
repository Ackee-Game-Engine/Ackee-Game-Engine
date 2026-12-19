// The cloud deck as a picture: the Full tier's ray march and the Downlevel tier's flat layer
// (clouds.rs).
//
// Both write the same target -- a quarter-resolution `Rgba16Float` where rgb is the light the
// deck scattered towards the eye and a is what is left of whatever is behind it -- and the
// sky's background pass composites it the same way on both tiers (`atmosphere.wgsl`):
//
//     colour = colour * cloud.a + cloud.rgb
//
// which is also, and for free, what hides the sun behind a cloud: the disc is added to the
// sky before that line runs, so a deck that lets a hundredth of the light through leaves a
// hundredth of the disc. The composite happens *before* the fog in front of the sky is
// applied, so a cloud a kilometre up has the frame's aerial perspective over it exactly as
// the sky behind it does.
//
// **The march** (`fs_march`, Full):
//   - a ray per quarter-resolution pixel through the slab, at most `MARCH_STEPS` of them,
//     taking `EMPTY_STRIDE`-sized strides while the weather map says there is no cloud and
//     stepping back to the fine step as soon as there is. The long steps are where the budget
//     comes from: most of a ray through a broken sky is air.
//   - lit by the sun through `LIGHT_STEPS` steps up the sun ray, with Hillaire's
//     multiple-scattering approximation over it: `OCTAVES` terms whose attenuation,
//     contribution and eccentricity each fall geometrically, which is a cheap stand-in for
//     the light that has bounced inside the cloud and is what keeps the shaded side of a
//     cumulus from being black.
//   - ambient from the sky-view table, at the sample's own up and down, so a deck under a
//     sunset is lit from underneath by the sunset.
//   - and lit from inside by a lightning flash, which is the one light in the scene that is
//     *in* the cloud rather than outside it.
//
// **The layer** (`fs_layer`, Downlevel): one crossing of the slab's middle, shaded from the
// same weather map and the same shape volume with a lit-and-shadowed gradient taken from the
// map's own slope. No march, no history, no detail volume -- and the same weather, so the two
// tiers' clouds are in the same places and only their billows differ.
//
// **Repeating.** Everything either shader reads is a function of the tick: the jitter is
// hashed from it and the scroll is `seconds * wind`. The one thing that is not is the history
// buffer, and `clouds.rs` answers that by not marching at all when the tick and the camera
// have not moved -- the target from last time is already the right answer, and reusing it is
// both exactly repeatable and free.
//
// Nor is the history reprojected when only the tick has moved: with the camera where it was,
// a pixel's history is the texel under it, read as it is. Reprojecting would be the identity
// worked out the long way, unprojecting through the jittered matrix and projecting through
// last frame's, and the long way does not come back bit for bit the same from one run to the
// next on every GPU -- which a history blended in half floats every frame keeps and spreads.
// `fog.wgsl` does the same, for the same reason.

import package::common::clouds::{
    CloudField, cloud_coverage, cloud_field, cloud_hash, cloud_phase, cloud_remap, cloud_slab_hit,
    cloud_thickness, has_clouds
};

struct CloudUniform {
    inverse_view_proj: mat4x4<f32>,
    // Last frame's, for the reprojection.
    previous_view_proj: mat4x4<f32>,
    // x: the deck's bottom in metres, y: its top, z: how dense it is, w: 1 while there is a
    // deck at all
    slab: vec4<f32>,
    // xy: how far the weather map has scrolled, in metres, z: how wide a cloud feature is,
    // w: how much of the sky is covered
    weather: vec4<f32>,
    // x: one over the shape volume's wavelength in metres, y: the same for the detail volume,
    // z: how hard it is raining, w: the seconds on the weather's clock
    detail: vec4<f32>,
    // xyz: where a lightning flash is, w: how hard it is flashing (0: none)
    flash: vec4<f32>,
    // xyz: the direction towards the sun, w: 1 when the camera has not moved since last frame,
    // so the history is read in place
    sun: vec4<f32>,
    // rgb: the sun's colour times its intensity
    sun_colour: vec4<f32>,
    // xyz: the camera, w: this frame's jitter, 0 to 1, hashed from the tick
    camera: vec4<f32>,
    // xy: the quarter-resolution target's size in pixels, z: 1 when the history may be read,
    // w: how much of it to keep
    resolution: vec4<f32>,
    // rgb: the flash's colour times its strength, w: how deep the billows cut
    // (CloudSettings::billow in clouds.rs)
    flash_colour: vec4<f32>,
};

@group(0) @binding(0) var<uniform> clouds: CloudUniform;
// Linear and repeating: the shape and detail volumes tile, and the march scrolls through them.
@group(0) @binding(1) var noise_sampler: sampler;
// Linear and clamped, for the sky-view table and the history.
@group(0) @binding(2) var clamp_sampler: sampler;
@group(0) @binding(3) var shape_volume: texture_3d<f32>;
@group(0) @binding(4) var detail_volume: texture_3d<f32>;
@group(0) @binding(5) var sky_view_table: texture_2d<f32>;
@group(0) @binding(6) var history: texture_2d<f32>;

const PI: f32 = 3.14159265;

// Steps through the slab at most, and how many of them a stride through clear air is worth.
const MARCH_STEPS: u32 = 40u;
const EMPTY_STRIDE: f32 = 2.0;
// Steps up the sun ray from a lit sample.
const LIGHT_STEPS: u32 = 6u;
// Terms of the multiple-scattering approximation, and how fast each of the three quantities
// falls off between them (Hillaire 2016: attenuation a, contribution b, eccentricity c).
//
// Four terms and a slow attenuation, which is more than the paper's example and is what an
// *overcast* sky needs. The first term is single scattering and is worth almost nothing under
// a kilometre of stratus; what a player sees looking up at one is light that has bounced a
// dozen times, and the last term -- a twentieth of the attenuation, scattering almost
// isotropically -- is the one that carries it. Without it a solid deck comes out darker than
// the blue sky it replaced, which is the opposite of what an overcast day looks like.
const OCTAVES: u32 = 4u;
const OCTAVE_ATTENUATION: f32 = 0.3;
const OCTAVE_CONTRIBUTION: f32 = 0.7;
const OCTAVE_ECCENTRICITY: f32 = 0.5;
// How forward a cloud scatters at the first octave, and how much of a backward lobe is mixed
// in with it. An eye looking at a cloud with the sun behind it sees light that bounced inside
// the cloud a dozen times and came back out; one forward lobe says that is black and a real
// cloud says it is white, and the backward lobe is the cheapest honest way to say so.
const CLOUD_ANISOTROPY: f32 = 0.8;
const CLOUD_BACK_LOBE: f32 = 0.4;
// How much of the light a cloud's water keeps rather than absorbing: nearly all of it, which
// is why a cloud is white and a thick one is grey only because the light cannot get through.
const CLOUD_ALBEDO: f32 = 0.92;
// How far a lightning flash reaches through the deck, in metres.
const FLASH_REACH: f32 = 2500.0;
// Past this many metres a ray stops: a slab is infinite and a march is not, and 60 km along a
// ray that is nearly level is a ray that has left the frame anyway.
const MAX_DISTANCE: f32 = 60000.0;
// And how much of the slab one ray marches, in metres from where it entered. A ray a few
// degrees above the horizon crosses tens of kilometres of deck, and spreading 48 steps over
// that would make each one a kilometre long; eight kilometres of cloud is opaque already, so
// the rest of the crossing is a step count spent on nothing.
const MAX_SPAN: f32 = 8000.0;
// And no single step longer than this, in metres. A step is a point sample of a volume whose
// finest feature is a few hundred metres across, so a step longer than that samples past its
// own detail and the deck comes out in slabs. Where the cap bites -- a ray a few degrees above
// the horizon -- the march runs out of steps before it runs out of slab, which is exactly the
// part of the ray that was opaque before it got there.
const MAX_STEP: f32 = 150.0;
// Below this much of the light left, the march stops -- and what is left is rescaled by this
// same number at the end, so that a deck the march gave up on is a deck nothing shows through.
// See the rescale in `fs_march` for why it has to be an exact zero.
const MIN_TRANSMITTANCE: f32 = 0.02;
// And below this, a sample stops asking the sun. Its own contribution is already lost in what
// is in front of it, and the sun march is six of the eight texture fetches a step costs.
const LIT_TRANSMITTANCE: f32 = 0.06;
// How far above the horizon the deck has faded in, as the sine of the elevation.
//
// A flat slab seen nearly edge-on is tens of kilometres of cloud along one ray, all of it in
// the thin bottom of the deck where there is barely any cloud to find: forty steps cannot
// resolve that, and what they draw instead is a band of blocks. A curved deck would have put
// most of it below the horizon; this says the same thing in one line, and what shows there is
// the sky the atmosphere's own table has already drawn.
const HORIZON_FADE: f32 = 0.06;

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

fn field() -> CloudField {
    return cloud_field(clouds.slab, clouds.weather, clouds.detail);
}

// The direction the pixel at `uv` looks in.
fn view_direction(uv: vec2<f32>) -> vec3<f32> {
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let far = clouds.inverse_view_proj * vec4<f32>(ndc, 1.0, 1.0);
    return normalize(far.xyz / far.w - clouds.camera.xyz);
}

// The sky-view table in a direction, which is what the deck's ambient light is.
fn sky_radiance(direction: vec3<f32>) -> vec3<f32> {
    let elevation = asin(clamp(direction.y, -1.0, 1.0));
    let azimuth = atan2(direction.x, -direction.z);
    let l = elevation / (PI * 0.5);
    let uv = vec2<f32>(azimuth / (2.0 * PI) + 0.5, sqrt(abs(l)) * sign(l) * 0.5 + 0.5);
    // A middling mip: the deck wants the sky averaged over a lobe, not one direction of it,
    // and this is cheaper than the eight taps the surface shading spends on the same idea.
    return textureSampleLevel(sky_view_table, clamp_sampler, uv, 3.0).rgb;
}

// How dense the cloud is at a point, from the weather map, the shape volume and --- where the
// caller can afford it --- the detail volume. Schneider's recipe, in his order.
fn cloud_density(f: CloudField, p: vec3<f32>, coverage: f32, fine: bool) -> f32 {
    if coverage <= 0.0 {
        return 0.0;
    }
    let thickness = f.top - f.bottom;
    let height = clamp((p.y - f.bottom) / thickness, 0.0, 1.0);
    // The vertical profile: narrow at the base, widest a third of the way up, gone by the top
    // the weather map has given this column.
    let top = cloud_thickness(f, coverage);
    if height > top {
        return 0.0;
    }
    let relative = height / max(top, 1.0e-3);
    let profile = clamp(cloud_remap(relative, 0.0, 0.12, 0.0, 1.0), 0.0, 1.0)
        * clamp(cloud_remap(relative, 0.55, 1.0, 1.0, 0.0), 0.0, 1.0);
    if profile <= 0.0 {
        return 0.0;
    }
    // The shape volume, scrolled with the weather map so that a cloud's billows travel with
    // the cloud rather than standing still inside it.
    let scrolled = vec3<f32>(p.x + f.scroll.x, p.y, p.z + f.scroll.y) * clouds.detail.x;
    let shape = textureSampleLevel(shape_volume, noise_sampler, scrolled, 0.0);
    let worley = shape.g * 0.625 + shape.b * 0.25 + shape.a * 0.125;
    var base = clamp(cloud_remap(shape.r, worley - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0) * profile;
    var density = clamp(cloud_remap(base, 1.0 - coverage, 1.0, 0.0, 1.0), 0.0, 1.0) * coverage;
    if fine && density > 0.0 {
        // The detail volume erodes the edges. Wispy at the bottom and billowed at the top,
        // which is the curl a cloud's own convection puts there.
        let fine_p = vec3<f32>(p.x + f.scroll.x * 1.4, p.y, p.z + f.scroll.y * 1.4) * clouds.detail.y;
        let d = textureSampleLevel(detail_volume, noise_sampler, fine_p, 0.0).rgb;
        let fbm = d.r * 0.625 + d.g * 0.25 + d.b * 0.125;
        let modifier = mix(1.0 - fbm, fbm, clamp(relative * 5.0, 0.0, 1.0));
        density = clamp(cloud_remap(density, modifier * mix(0.25, 0.75, clouds.flash_colour.w), 1.0, 0.0, 1.0), 0.0, 1.0);
    }
    // A raining column is a dark one: the drops are bigger and there is more water in the way.
    return density * f.density * mix(1.0, 1.6, f.precipitation);
}

// What the sun leaves of itself by the time it has come down to a sample, and the light it
// puts back in there.
//
// The optical depth is measured once, up the sun ray, and then read `OCTAVES` times at
// geometrically weaker attenuations: that is the multiple-scattering approximation, and it is
// the difference between a cloud with a lit rim and a dark body and a cloud that glows the way
// a real one does.
fn sun_light(f: CloudField, p: vec3<f32>, cos_theta: f32) -> vec3<f32> {
    let to_sun = clouds.sun.xyz;
    if to_sun.y <= 0.0 {
        return vec3<f32>(0.0);
    }
    let thickness = f.top - f.bottom;
    let step = thickness / (f32(LIGHT_STEPS) * max(to_sun.y, 0.25));
    var optical = 0.0;
    for (var i = 0u; i < LIGHT_STEPS; i++) {
        let at = p + to_sun * (f32(i) + 0.5) * step;
        let coverage = cloud_coverage(f, at.xz);
        optical += cloud_density(f, at, coverage, false) * step;
    }
    var attenuation = 1.0;
    var contribution = 1.0;
    var eccentricity = CLOUD_ANISOTROPY;
    var total = 0.0;
    for (var octave = 0u; octave < OCTAVES; octave++) {
        total += exp(-optical * attenuation) * dual_phase(cos_theta, eccentricity) * contribution;
        attenuation *= OCTAVE_ATTENUATION;
        contribution *= OCTAVE_CONTRIBUTION;
        eccentricity *= OCTAVE_ECCENTRICITY;
    }
    return clouds.sun_colour.rgb * total;
}

// A forward lobe with a backward one mixed into it (see `CLOUD_BACK_LOBE`).
fn dual_phase(cos_theta: f32, g: f32) -> f32 {
    return mix(
        cloud_phase(cos_theta, g),
        cloud_phase(cos_theta, -g * 0.4),
        CLOUD_BACK_LOBE,
    );
}

// What a lightning flash puts into a sample. A point of light inside the deck, falling off
// with distance and with nothing in the way: a bolt lights the cloud it came out of, and
// working out what the cloud between them left of it would cost a second march for a light
// that is on for a fifth of a second.
fn flash_light(p: vec3<f32>) -> vec3<f32> {
    if clouds.flash.w <= 0.0 {
        return vec3<f32>(0.0);
    }
    let offset = clouds.flash.xyz - p;
    let d = length(offset);
    let falloff = clamp(1.0 - d / FLASH_REACH, 0.0, 1.0);
    return clouds.flash_colour.rgb * (falloff * falloff);
}

// Where the ray reaches the middle of the deck, which is the point the reprojection uses.
//
// A cloud is kilometres away and the parallax across the deck's own thickness is far smaller
// than a quarter-resolution pixel, so one depth for the whole deck reprojects as well as a
// per-pixel one would and costs nothing to carry.
fn reprojection_uv(origin: vec3<f32>, direction: vec3<f32>, hit: vec2<f32>) -> vec2<f32> {
    let f = field();
    let middle = (f.bottom + f.top) * 0.5;
    var distance = clamp((middle - origin.y) / direction.y, hit.x, min(hit.y, MAX_DISTANCE));
    if abs(direction.y) < 1.0e-5 {
        distance = clamp(hit.x, 0.0, MAX_DISTANCE);
    }
    let world = origin + direction * distance;
    let clip = clouds.previous_view_proj * vec4<f32>(world, 1.0);
    if clip.w <= 1.0e-4 {
        return vec2<f32>(-1.0);
    }
    let ndc = clip.xy / clip.w;
    return vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
}

// Blends this pixel's march with what the same point in the world looked like last frame.
fn reproject(current: vec4<f32>, uv: vec2<f32>) -> vec4<f32> {
    if clouds.resolution.z <= 0.0 || uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 {
        return current;
    }
    let previous = textureSampleLevel(history, clamp_sampler, uv, 0.0);
    return mix(current, previous, clouds.resolution.w);
}

// The same for a camera that has not moved: the history is the texel under the pixel.
fn keep(current: vec4<f32>, pixel: vec2<i32>) -> vec4<f32> {
    if clouds.resolution.z <= 0.0 {
        return current;
    }
    return mix(current, textureLoad(history, pixel, 0), clouds.resolution.w);
}

@fragment
fn fs_march(in: FullscreenOut) -> @location(0) vec4<f32> {
    let f = field();
    let clear = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if !has_clouds(clouds.slab) || f.coverage <= 0.0 {
        return clear;
    }
    let origin = clouds.camera.xyz;
    let direction = view_direction(in.uv);
    let hit = cloud_slab_hit(f, origin, direction);
    let enter = hit.x;
    if enter >= hit.y || enter >= MAX_DISTANCE {
        return clear;
    }
    let exit = min(min(hit.y, MAX_DISTANCE), enter + MAX_SPAN);
    let cos_theta = dot(direction, clouds.sun.xyz);
    let span = exit - enter;
    let step = min(span / f32(MARCH_STEPS), MAX_STEP);
    // The jitter: a per-pixel offset hashed from the pixel and this frame's tick, so the
    // banding a fixed step would show is spread into noise the reprojection then averages
    // away -- and so that the same tick jitters the same way.
    let pixel = vec2<i32>(in.position.xy);
    let jitter = fract(cloud_hash(pixel) + clouds.camera.w);
    // The sky the deck sits in. It is the same above and below every sample on this ray, so
    // it is a pair of taps a pixel rather than a pair a step.
    //
    // Times pi, because the table holds radiance and what a cloud takes from the sky is the
    // *irradiance* over the hemisphere around it. Without that factor the base of a cumulus
    // comes out black, and the base of a real cumulus is grey: what lights it is the sky and
    // the light that has bounced a dozen times inside the cloud above it, and neither of those
    // is the sun the light ray is marching towards.
    let ambient = (sky_radiance(vec3<f32>(0.0, 1.0, 0.0)) * 0.6
        + sky_radiance(vec3<f32>(0.0, -1.0, 0.0)) * 0.4)
        * PI;

    var luminance = vec3<f32>(0.0);
    var transmittance = 1.0;
    var travelled = jitter * step;
    var taken = 0u;
    while travelled < span && taken < MARCH_STEPS && transmittance > MIN_TRANSMITTANCE {
        let p = origin + direction * (enter + travelled);
        let coverage = cloud_coverage(f, p.xz);
        // Clear air: stride. The weather map is the cheap test -- it says whether this column
        // holds any cloud at all without touching the shape volume.
        if coverage <= 0.0 {
            travelled += step * EMPTY_STRIDE;
            continue;
        }
        let density = cloud_density(f, p, coverage, true);
        if density <= 0.0 {
            travelled += step;
            taken += 1u;
            continue;
        }
        // The ambient falls off towards the base of the deck, which is where the sky has the
        // most cloud between it and the sample.
        let depth = clamp((p.y - f.bottom) / (f.top - f.bottom), 0.0, 1.0);
        // Less of it, and less still towards the base, the deeper the billows cut: the sky lights
        // every side of a cloud alike, and it is the sun that gives one its shape.
        let fill = mix(0.45, 1.0, depth) * mix(1.0, 0.25 + 0.3 * depth, clouds.flash_colour.w);
        var scatter = ambient * fill + flash_light(p);
        if transmittance > LIT_TRANSMITTANCE {
            scatter += sun_light(f, p, cos_theta);
        }
        // The analytic integral of a segment of constant density, which is exact for the
        // segment and far better behaved than multiplying by the step: a thick step stops
        // adding light it has already absorbed, so the march conserves energy whatever the
        // step length works out to be.
        let extinction = max(density, 1.0e-6);
        let segment = exp(-extinction * step);
        luminance += transmittance * scatter * CLOUD_ALBEDO * (1.0 - segment);
        transmittance *= segment;
        travelled += step;
        taken += 1u;
    }
    // The deck fades out into the sky over the last few degrees above the horizon.
    let horizon = smoothstep(0.0, HORIZON_FADE, direction.y);
    let current = vec4<f32>(luminance * horizon, mix(1.0, clamp(transmittance, 0.0, 1.0), horizon));
    var blended = keep(current, pixel);
    if clouds.sun.w <= 0.0 {
        blended = reproject(current, reprojection_uv(origin, direction, hit));
    }
    // And what is left of the sky behind it, rescaled so that the march's own cut-off is an
    // exact zero rather than a fiftieth.
    //
    // The sun's disc is the reason. Its radiance is its irradiance spread over the solid angle
    // it subtends, which for a half-degree disc is fourteen thousand times the sun's own
    // number -- so a deck that has taken forty-nine fiftieths of the light still leaves a disc
    // that blows out the frame. A real deck's transmittance there is a millionth, which is far
    // more steps than a quarter-resolution march can spend to find out; rescaling by the
    // cut-off says the same thing in one line, and it is continuous, so the deck's thin edges
    // still fade rather than stepping.
    //
    // *After* the reprojection, not before. A blend of forty zeroes and one fiftieth is a
    // thousandth, and a thousandth of the sun's disc is still a white dot -- which is exactly
    // what the deck had a hole in it for, until the rescale moved to this side of the blend.
    let left = max(blended.a - MIN_TRANSMITTANCE, 0.0) / (1.0 - MIN_TRANSMITTANCE);
    return vec4<f32>(blended.rgb, clamp(left, 0.0, 1.0));
}

// The Downlevel tier's deck: one crossing of the slab, shaded from the same weather map.
//
// There is no march here and no history: a WebGL2-class device has no compute pass, half the
// bandwidth and a fragment budget the forward pass has already spent. What it has is the same
// weather map, so the clouds are in the same places, the same shape volume for the billows
// inside them, and the same shadow map on the ground -- which is the part of a cloud a player
// standing under it actually sees.
@fragment
fn fs_layer(in: FullscreenOut) -> @location(0) vec4<f32> {
    let f = field();
    let clear = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if !has_clouds(clouds.slab) || f.coverage <= 0.0 {
        return clear;
    }
    let origin = clouds.camera.xyz;
    let direction = view_direction(in.uv);
    if direction.y <= 0.005 {
        return clear;
    }
    let middle = (f.bottom + f.top) * 0.5;
    let distance = (middle - origin.y) / direction.y;
    if distance <= 0.0 || distance > MAX_DISTANCE {
        return clear;
    }
    let p = origin + direction * distance;
    let coverage = cloud_coverage(f, p.xz);
    if coverage <= 0.0 {
        return clear;
    }
    // The same fade the march has, for the same reason: a flat layer seen edge-on is a smear.
    let horizon = smoothstep(0.0, HORIZON_FADE, direction.y);
    // The billows, from the same volume the march reads, at the deck's middle height.
    let scrolled = vec3<f32>(p.x + f.scroll.x, middle, p.z + f.scroll.y) * clouds.detail.x;
    let shape = textureSampleLevel(shape_volume, noise_sampler, scrolled, 0.0);
    let worley = shape.g * 0.625 + shape.b * 0.25 + shape.a * 0.125;
    let base = clamp(cloud_remap(shape.r, worley - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0);
    // How solid the layer is here. The column's own cloudiness decides most of it and the
    // billows only mottle it, which is what makes a covered sky covered: an overcast layer
    // that let a seventh of the light through would leave the sun's disc blazing through it,
    // because a half-degree disc is fourteen thousand times as bright as the sun's own number.
    let cover_term = clamp(cloud_remap(coverage, 0.05, 0.55, 0.0, 1.0), 0.0, 1.0);
    let opacity = clamp(cover_term * (0.7 + 0.6 * base), 0.0, 1.0);
    if opacity <= 0.0 {
        return clear;
    }
    // The fake lit-and-shadowed gradient: the weather map a little way towards the sun is how
    // much cloud is between this point and the sun, which is a one-tap stand-in for the
    // march's six-step light ray and reads, from the ground, as the same thing.
    let towards_sun = p + clouds.sun.xyz * (f.top - f.bottom) * 1.5;
    let shadowing = cloud_coverage(f, towards_sun.xz);
    let lit = mix(1.0, 0.35, clamp(shadowing * 1.2, 0.0, 1.0));
    let cos_theta = dot(direction, clouds.sun.xyz);
    // A forward-biased term rather than the march's phase octaves, sitting in the band the
    // march comes out in: half the sun's irradiance away from it, rising to twice that along
    // the sun's own direction, which is the silver lining.
    let sun = clouds.sun_colour.rgb * lit * (0.5 + 1.5 * pow(clamp(cos_theta, 0.0, 1.0), 4.0));
    let ambient = (sky_radiance(vec3<f32>(0.0, 1.0, 0.0)) * 0.6
        + sky_radiance(vec3<f32>(0.0, -1.0, 0.0)) * 0.4)
        * PI;
    let colour = (sun + ambient + flash_light(p)) * CLOUD_ALBEDO;
    let visible = opacity * horizon;
    return vec4<f32>(colour * visible, 1.0 - visible);
}
