// Hair: what every hair pass shares -- the frame, the groom being drawn, the ribbon expansion,
// and the scattering model a fibre is shaded with.
//
// The shading is Marschner's (Marschner, Jensen, Cammarano, Worley and Hanrahan, "Light
// Scattering from Human Hair Fibers", SIGGRAPH 2003). A hair is a dielectric cylinder with a
// tilted cuticle, and light leaves it three ways: straight off the surface (R), through and out
// the far side (TT), and through, off the back and out again (TRT). Each path has a
// longitudinal term -- a Gaussian in the half angle, shifted by the cuticle tilt, which is what
// puts the primary and secondary highlights in different places along the strand -- and an
// azimuthal term for how it spreads round the fibre. The azimuthal terms here are the practical
// real-time forms of the paper's own integrals; Karis's SIGGRAPH 2016 course notes
// ("Physically Based Hair Shading in Unreal") describe the same fits, and these are written
// from the published formulas rather than from anyone's code.
//
// On top of the three lobes there is a local stand-in for multiple scattering -- the dual
// scattering idea of Zinke, Yuksel, Weber and Keyser (SIGGRAPH 2008) reduced to one term: a
// wrapped diffuse lobe tinted by the hair colour raised to a path length. Without it a blonde
// groom is a dark groom with highlights on it, because most of what a light head of hair is
// doing is light that has been through several fibres.

struct HairFrame {
    // What the ribbons are rasterized with, jittered where the temporal filter asks for it.
    view_proj: mat4x4<f32>,
    // The same view without the jitter, and last frame's: a motion vector has to be the
    // surface's own motion rather than the filter's sub-pixel wobble.
    motion_view_proj: mat4x4<f32>,
    previous_view_proj: mat4x4<f32>,
    // The main light's orthographic view, for the deep opacity maps.
    light_view_proj: mat4x4<f32>,
    // xyz: the camera. w: world units one pixel covers a metre away, which is what a strand's
    // width is clamped against.
    camera: vec4<f32>,
    // xyz: the direction towards the main light. w: 1 where the opacity maps were built.
    light: vec4<f32>,
    // rgb: the light's colour and intensity. w: how thick one opacity layer is, in metres.
    light_colour: vec4<f32>,
    // rgb: the ambient the hair sits in. w: how much world one texel of the opacity map
    // covers, which is what a strand's width is clamped against when it is drawn from the
    // light rather than from the camera.
    ambient: vec4<f32>,
    // width, height, 1 / width, 1 / height.
    viewport: vec4<f32>,
    // the frame counter (the dither follows it), the opacity layers, and the near and far
    // planes of the light's orthographic box, which is what turns a depth in the opacity map
    // back into metres.
    params: vec4<f32>,
};

struct HairInstance {
    root: mat4x4<f32>,
    previous_root: mat4x4<f32>,
    // rgb at the root, w: how strongly the specular lobes count.
    root_colour: vec4<f32>,
    // rgb at the tip, w: how strongly the scattering term counts.
    tip_colour: vec4<f32>,
    // the cuticle tilt and the longitudinal roughness, both in radians; the azimuthal
    // roughness; the index of refraction.
    shading: vec4<f32>,
    // the root and tip widths in metres, the card width in metres, the scattering path length.
    widths: vec4<f32>,
    // strands, guides, how opaque the groom is to its own shadow, and how much of this draw
    // survives the level crossover.
    counts: vec4<f32>,
    // How wide one clump is and how much of it is hair: what a guide stands for when the
    // opacity maps are drawn from the guides alone.
    opacity: vec4<f32>,
};

@group(0) @binding(0) var<uniform> hair_frame: HairFrame;
// The front-most hair from the light, and the opacity accumulated behind it in four layers.
@group(0) @binding(1) var hair_opacity_front: texture_2d<f32>;
@group(0) @binding(2) var hair_opacity_layers: texture_2d<f32>;
@group(0) @binding(3) var hair_sampler: sampler;
// Coverage across a card: a few strands' worth of alpha, generated at start-up.
@group(0) @binding(4) var hair_strand_alpha: texture_2d<f32>;

@group(1) @binding(0) var<uniform> hair_instance: HairInstance;

const HAIR_POINTS: u32 = 8u;
const HAIR_SEGMENTS: u32 = 7u;
const HAIR_LAYERS: f32 = 4.0;
const HAIR_PI: f32 = 3.14159265;

// What a ribbon hands its fragment shader, strand or card alike, so the two are shaded by the
// same code and agree where the level of detail crosses over.
struct HairSurface {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) tangent: vec3<f32>,
    // How far along the strand, 0 at the root and 1 at the tip.
    @location(2) along: f32,
    // How much of the pixel this fibre covers, before anything is shaded.
    @location(3) coverage: f32,
    // Across the ribbon, -1 to 1: where a card reads its alpha.
    @location(4) across: f32,
    // This strand's own number, for the variation a groom of identical fibres has none of.
    @location(5) @interpolate(flat) seed: f32,
    // Clip space this frame and last, for the motion vector.
    @location(6) current: vec4<f32>,
    @location(7) previous: vec4<f32>,
};

// Two unit vectors across `along`, continuous as `along` turns (Duff et al., JCGT 2017).
fn hair_basis(along: vec3<f32>) -> mat2x3<f32> {
    let s = select(-1.0, 1.0, along.z >= 0.0);
    let a = -1.0 / (s + along.z);
    let b = along.x * along.y * a;
    return mat2x3<f32>(
        vec3<f32>(1.0 + s * along.x * along.x * a, s * b, -s * along.x),
        vec3<f32>(b, s + along.y * along.y * a, -along.y),
    );
}

// One vertex of a camera-facing ribbon.
//
// The width is clamped to a pixel: a fibre eighty microns across is a fraction of a pixel at
// any sensible distance, and a triangle thinner than a pixel is a triangle the rasterizer
// mostly misses -- hair that sparkles as the camera moves and vanishes as it recedes. So the
// ribbon is widened to one pixel and its coverage is lowered by exactly what it was widened by,
// which is the same amount of hair over more of the pixel. The alpha is a smooth function of
// distance, so nothing about it flickers under the temporal filter.
fn hair_ribbon_from(
    view_proj: mat4x4<f32>,
    towards_eye: vec3<f32>,
    pixel_world: f32,
    world: vec3<f32>,
    previous_world: vec3<f32>,
    tangent: vec3<f32>,
    width: f32,
    side: f32,
    along: f32,
    seed: f32,
) -> HairSurface {
    var across = cross(tangent, towards_eye);
    let span = length(across);
    // A fibre pointing straight at the eye has no across; any perpendicular will do, and it
    // is a fibre one pixel long either way.
    if span < 1e-5 {
        across = hair_basis(tangent)[0];
    } else {
        across = across / span;
    }
    let drawn = max(width, pixel_world);
    var out: HairSurface;
    let offset = across * (side * drawn * 0.5);
    let position = world + offset;
    out.world = position;
    out.tangent = tangent;
    out.along = along;
    out.coverage = clamp(width / drawn, 0.0, 1.0) * hair_instance.counts.w;
    out.across = side;
    out.seed = seed;
    out.clip_position = view_proj * vec4<f32>(position, 1.0);
    out.current = hair_frame.motion_view_proj * vec4<f32>(position, 1.0);
    out.previous = hair_frame.previous_view_proj * vec4<f32>(previous_world + offset, 1.0);
    return out;
}

// The ribbon as the camera sees it.
fn hair_ribbon(
    world: vec3<f32>,
    previous_world: vec3<f32>,
    tangent: vec3<f32>,
    width: f32,
    side: f32,
    along: f32,
    seed: f32,
) -> HairSurface {
    let to_camera = hair_frame.camera.xyz - world;
    let distance = max(length(to_camera), 1e-4);
    return hair_ribbon_from(
        hair_frame.view_proj,
        to_camera / distance,
        distance * hair_frame.camera.w,
        world,
        previous_world,
        tangent,
        width,
        side,
        along,
        seed,
    );
}

// The same ribbon as the main light sees it, for the deep opacity maps.
//
// The light's view is orthographic, so there is no eye to face and no distance to scale by:
// every fibre faces the light direction and is clamped against one texel of the map rather
// than one pixel of the screen. Coverage still falls with the widening, so the opacity a map
// records is the hair that is there rather than the hair the rasterizer could hit.
fn hair_ribbon_light(
    world: vec3<f32>,
    tangent: vec3<f32>,
    width: f32,
    side: f32,
    along: f32,
    seed: f32,
) -> HairSurface {
    return hair_ribbon_from(
        hair_frame.light_view_proj,
        hair_frame.light.xyz,
        hair_frame.ambient.w,
        world,
        world,
        tangent,
        width,
        side,
        along,
        seed,
    );
}

// The colour of a fibre at `along`, root to tip.
fn hair_colour(along: f32, seed: f32) -> vec3<f32> {
    let base = mix(hair_instance.root_colour.rgb, hair_instance.tip_colour.rgb, along);
    // A twentieth either way, so a clump is not one strand drawn a hundred times.
    return max(base * (0.95 + 0.1 * fract(seed)), vec3<f32>(0.0));
}

// Schlick's approximation of the Fresnel reflectance of a dielectric.
fn hair_fresnel(ior: f32, cos_theta: f32) -> f32 {
    let r = (ior - 1.0) / (ior + 1.0);
    let f0 = r * r;
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

// A unit-area Gaussian of width `beta` at `x`, which is the paper's longitudinal term.
fn hair_gaussian(beta: f32, x: f32) -> f32 {
    let b = max(beta, 1e-3);
    return exp(-0.5 * (x * x) / (b * b)) / (2.5066283 * b);
}

// How much of the light reaches a point inside the hair, from the deep opacity maps.
//
// Yuksel and Keyser, "Deep Opacity Maps" (Eurographics 2008): the map is a depth of the
// front-most hair from the light, and behind it a fixed number of layers each holding the
// coverage accumulated in front of it. A point's own depth says which layer it is in, the two
// either side are interpolated, and what comes out is how much hair the light came through.
// Unlike an opacity shadow map the layers follow the hair's own surface, so a head needs four
// of them rather than a hundred flat slices.
fn hair_deep_opacity(world: vec3<f32>) -> f32 {
    if hair_frame.light.w < 0.5 {
        return 1.0;
    }
    let clip = hair_frame.light_view_proj * vec4<f32>(world, 1.0);
    if clip.w <= 0.0 {
        return 1.0;
    }
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) {
        return 1.0;
    }
    let front = textureSampleLevel(hair_opacity_front, hair_sampler, uv, 0.0).r;
    let layers = textureSampleLevel(hair_opacity_layers, hair_sampler, uv, 0.0);
    // Where this point sits in the stack of layers, in layers.
    let thickness = max(hair_frame.light_colour.w, 1e-4);
    let depth = (ndc.z - front) * (hair_frame.params.w - hair_frame.params.z);
    let at = clamp(depth / thickness, 0.0, HAIR_LAYERS);
    let index = floor(at);
    let fraction = at - index;
    // Layer -1 is the light itself, where nothing has been passed through yet.
    var before = 0.0;
    var after = layers.x;
    if index >= 3.0 {
        before = layers.z;
        after = layers.w;
    } else if index >= 2.0 {
        before = layers.y;
        after = layers.z;
    } else if index >= 1.0 {
        before = layers.x;
        after = layers.y;
    }
    let accumulated = mix(before, after, fraction);
    return exp(-hair_instance.counts.z * accumulated);
}

// The three lobes and the scattering term, for one fibre, one light.
//
// `tangent` runs along the fibre, `view` and `light` point away from the surface.
fn hair_scatter(
    tangent: vec3<f32>,
    view: vec3<f32>,
    light: vec3<f32>,
    colour: vec3<f32>,
) -> vec3<f32> {
    let t = normalize(tangent);
    let sin_l = clamp(dot(t, light), -1.0, 1.0);
    let sin_v = clamp(dot(t, view), -1.0, 1.0);
    let theta_l = asin(sin_l);
    let theta_v = asin(sin_v);
    // The half angle, which every longitudinal term is a Gaussian in, and the difference
    // angle, whose cosine squared is the projection the paper divides by.
    let theta_h = (theta_l + theta_v) * 0.5;
    let cos_d = cos((theta_v - theta_l) * 0.5);
    // Azimuthally: the two directions with their along-fibre parts taken out.
    let light_across = light - t * sin_l;
    let view_across = view - t * sin_v;
    let lengths = length(light_across) * length(view_across);
    let cos_phi = select(1.0, clamp(dot(light_across, view_across) / lengths, -1.0, 1.0),
        lengths > 1e-6);
    let phi = acos(cos_phi);

    let shift = hair_instance.shading.x;
    let beta = hair_instance.shading.y;
    let azimuthal = clamp(hair_instance.shading.z, 0.0, 1.0);
    let ior = max(hair_instance.shading.w, 1.05);

    // The three longitudinal lobes, shifted as the measurements have them: the cuticle tilts
    // the surface by alpha, so R leaves at alpha, TT at minus half of it and TRT at minus
    // three halves. That separation is the whole reason a head of hair has two highlights of
    // different colours in different places rather than one.
    let m_r = hair_gaussian(beta, theta_h - shift);
    let m_tt = hair_gaussian(beta * 0.5, theta_h + shift * 0.5);
    let m_trt = hair_gaussian(beta * 2.0, theta_h + shift * 1.5);

    // How much hair the transmitted paths went through, as a tint: the colour raised to the
    // path length, which is the same thing as absorbing by minus its logarithm.
    let tinted = max(colour, vec3<f32>(1e-4));
    let t_tt = pow(tinted, vec3<f32>(0.9));
    let t_trt = pow(tinted, vec3<f32>(1.8));

    // Azimuthal terms. R spreads as the square root of the half-vector's cosine and is
    // Fresnel-weighted; TT is a narrow lobe straight through the fibre, at phi near pi; TRT is
    // a broad forward lobe with the glint the third path gives a light head of hair.
    let cos_half = sqrt(max(0.5 + 0.5 * dot(light, view), 0.0));
    let n_r = 0.25 * sqrt(max(0.5 + 0.5 * cos_phi, 0.0)) * hair_fresnel(ior, cos_half);
    let n_tt = hair_gaussian(mix(0.15, 0.8, azimuthal), HAIR_PI - phi)
        * (1.0 - hair_fresnel(ior, cos_d));
    let n_trt = pow(max(0.5 + 0.5 * cos_phi, 0.0), mix(60.0, 6.0, azimuthal))
        * hair_fresnel(ior, cos_d * 0.5);

    let projection = 1.0 / max(cos_d * cos_d, 1e-3);
    var specular = vec3<f32>(m_r * n_r);
    specular += t_tt * (m_tt * n_tt);
    specular += t_trt * (m_trt * n_trt);
    specular *= projection * hair_instance.root_colour.w;

    // Multiple scattering, as one local term. The cylinder's diffuse falls off with the sine
    // of the angle to the fibre rather than with a surface normal's cosine, and the tint is
    // the colour raised to how many fibres the light is assumed to have crossed.
    let diffuse = sqrt(max(1.0 - sin_l * sin_l, 0.0));
    // Wrapped, because a fibre is lit from behind as well as in front.
    let wrap = clamp((sin_l * 0.5 + 0.7) / 1.2, 0.0, 1.0);
    let multiple = pow(tinted, vec3<f32>(hair_instance.widths.w))
        * (diffuse * wrap * hair_instance.tip_colour.w);
    return max(specular, vec3<f32>(0.0)) + multiple;
}

// The whole of a fibre's colour: the main light through its own shadow, plus the ambient.
fn hair_shade(surface: HairSurface) -> vec3<f32> {
    let colour = hair_colour(surface.along, surface.seed);
    let view = normalize(hair_frame.camera.xyz - surface.world);
    let light = hair_frame.light.xyz;
    let transmittance = hair_deep_opacity(surface.world);
    let direct = hair_scatter(surface.tangent, view, light, colour)
        * hair_frame.light_colour.rgb * transmittance;
    // The ambient is not shadowed by the groom's own opacity: a head of hair in a room is lit
    // from every side and attenuating all of it by the light's own map would make it a
    // silhouette. It is tinted by the colour instead, which is what the rest of the hair did
    // to it on the way in.
    let ambient = hair_frame.ambient.rgb * colour;
    return direct + ambient;
}

// An ordered dither, locked to the temporal filter's own eight-phase jitter.
//
// A card is a cutout and a cutout needs a threshold; a random one would be noise the filter
// cannot resolve because it differs every frame for no reason the reprojection knows about.
// Bayer cells advanced by the jitter index instead give every pixel all eight thresholds over
// the eight phases the filter averages, which resolves to the alpha itself.
fn hair_dither(position: vec2<f32>) -> f32 {
    let x = u32(position.x) & 3u;
    let y = u32(position.y) & 3u;
    let index = (y << 2u) | x;
    // The 4x4 Bayer matrix, as its recurrence gives it.
    var cells = array<f32, 16>(
        0.0, 8.0, 2.0, 10.0,
        12.0, 4.0, 14.0, 6.0,
        3.0, 11.0, 1.0, 9.0,
        15.0, 7.0, 13.0, 5.0,
    );
    let phase = u32(hair_frame.params.x) & 7u;
    return (cells[index] + f32(phase) * 2.0 + 0.5) % 16.0 / 16.0;
}

// Weighted, blended order-independent transparency (McGuire and Bavoil, JCGT 2013): the weight
// falls off with depth so that near fibres win over far ones without anything being sorted.
fn hair_oit_weight(alpha: f32, clip: vec4<f32>) -> f32 {
    let depth = clamp(clip.z / max(clip.w, 1e-6), 0.0, 1.0);
    let by_alpha = pow(min(1.0, alpha * 10.0) + 0.01, 3.0);
    let by_depth = pow(1.0 - depth * 0.9, 3.0);
    return clamp(by_alpha * 1e3 * by_depth, 1e-2, 3e3);
}
