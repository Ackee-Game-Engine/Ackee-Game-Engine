// The cloud deck as a *field*: the weather map, the slab it lives in and the sun's way
// through it (clouds.rs).
//
// Everything here is a pure function of a handful of numbers and of where you are standing.
// Nothing in this file samples a texture, and that is deliberate: five shaders need to agree
// about where the clouds are --- the ray march, the top-down shadow map, the Downlevel tier's
// flat layer, the sky-view table and the forward pass's sun term --- and three of those have
// no spare binding to read a texture with. A field they all *evaluate* cannot disagree with
// itself, and the two tiers' shadow maps come out of the same arithmetic rather than out of
// two models that were meant to match.
//
// The shape and detail volumes (`cloud_noise.wgsl`) are the other half, and they are the half
// that only the ray march and the flat layer read: they carve the billows out of a column the
// weather map has already said is cloudy. What the shadow map and the shading see is the
// column, which is the part a shadow on the ground is made of.
//
// The caller passes its own uniform's vec4s in. Each of the shaders that includes this
// declares a uniform of its own with different things beside the cloud numbers, so a shared
// struct here would mean a shared uniform, which is exactly what they do not have.

// A cloud deck, unpacked from the three vec4s every shader that has clouds carries.
struct CloudField {
    // The deck's bottom and top, in metres above the world's origin.
    bottom: f32,
    top: f32,
    // How much a metre of solid cloud takes out of the light passing through it.
    density: f32,
    // How much of the sky is covered, 0 to 1. Zero is a clear sky and no cloud anywhere.
    coverage: f32,
    // How far the weather map has been carried by the wind, in metres.
    scroll: vec2<f32>,
    // How wide a cloud *feature* is, in metres: the wavelength of the weather map's lowest
    // octave, so a bigger number is a bigger weather system rather than a blurrier one.
    feature: f32,
    // How hard it is raining through the deck, 0 to 1. A raining cloud is darker underneath
    // and taller, which is the one thing the "type" of a cloud has to say here.
    precipitation: f32,
};

fn cloud_field(slab: vec4<f32>, weather: vec4<f32>, detail: vec4<f32>) -> CloudField {
    var field: CloudField;
    field.bottom = slab.x;
    field.top = max(slab.y, slab.x + 1.0);
    field.density = slab.z;
    field.coverage = clamp(weather.w, 0.0, 1.0);
    field.scroll = weather.xy;
    field.feature = max(weather.z, 1.0);
    field.precipitation = clamp(detail.z, 0.0, 1.0);
    return field;
}

// Whether there is a deck at all. `slab.w` is the switch: zero takes every cloud term in
// every shader out, which is what makes a scene with no `volumetric_clouds` section --- and a
// scene whose coverage has faded to nothing --- render the frame it rendered before there
// were clouds, byte for byte.
fn has_clouds(slab: vec4<f32>) -> bool {
    return slab.w > 0.5;
}

// A well-spread word from a lattice point. The integer finalizer the engine's SplitMix64 uses,
// narrowed to 32 bits, which is the same hash `common/precipitation.wgsl` places drops with ---
// one hash in the engine, so two things seeded alike look alike.
fn cloud_hash_word(cell: vec2<i32>) -> u32 {
    var x = (u32(cell.x) * 0x9e3779b9u) ^ (u32(cell.y) * 0x85ebca6bu);
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

// The same, as a number in 0 to 1. The ray march's jitter reads it per pixel.
fn cloud_hash(cell: vec2<i32>) -> f32 {
    return f32(cloud_hash_word(cell)) * (1.0 / 4294967296.0);
}

// A unit gradient at a lattice point, for the noise below: an angle out of the hash, which is
// two transcendentals a corner and is the honest way to get an even spread of directions.
fn cloud_gradient(cell: vec2<i32>) -> vec2<f32> {
    let angle = f32(cloud_hash_word(cell) & 0xffffu) * (6.28318531 / 65536.0);
    return vec2<f32>(cos(angle), sin(angle));
}

// Perlin gradient noise on that lattice, in 0 to 1, with the quintic interpolant.
//
// Gradient noise and not value noise, which is what this was first. Value noise is a hashed
// number per lattice point smoothed between them, so every cell has a plateau in the middle of
// it and the plateaus are square; three octaves of that over a sky comes out as *boxes*, which
// is exactly what it looked like. Gradient noise is zero at every lattice point and its
// extremes are inside the cells, so it has no plateaus to show.
fn cloud_gradient_noise(p: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(p));
    let f = p - floor(p);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = dot(cloud_gradient(cell), f);
    let b = dot(cloud_gradient(cell + vec2<i32>(1, 0)), f - vec2<f32>(1.0, 0.0));
    let c = dot(cloud_gradient(cell + vec2<i32>(0, 1)), f - vec2<f32>(0.0, 1.0));
    let d = dot(cloud_gradient(cell + vec2<i32>(1, 1)), f - vec2<f32>(1.0, 1.0));
    return clamp(mix(mix(a, b, w.x), mix(c, d, w.x), w.y) * 0.75 + 0.5, 0.0, 1.0);
}

// Three octaves of it, which is the weather map's own shape: a system, the cells inside it,
// and the ragged edge of those. More octaves would be detail the shadow map cannot resolve
// and the deck gets from its shape volume anyway.
//
// Each octave is *turned* as well as scaled. Two lattices square on each other line their
// features up along the same two axes and the sky gets a grain that runs north-south; a turn
// of about thirty-seven degrees between them has no such alignment to find.
fn cloud_fbm(p: vec2<f32>) -> f32 {
    let turn = mat2x2<f32>(0.8, 0.6, -0.6, 0.8);
    var q = p;
    var value = cloud_gradient_noise(q) * 0.533;
    q = turn * q * 2.13 + vec2<f32>(37.1, 11.7);
    value += cloud_gradient_noise(q) * 0.300;
    q = turn * q * 2.09 + vec2<f32>(-19.3, 71.9);
    value += cloud_gradient_noise(q) * 0.167;
    return value;
}

// The weather map at a point on the ground: how much of the sky is cloud over it, 0 to 1.
//
// The global coverage is a *threshold* on the noise rather than a multiplier of it, which is
// what makes a half-covered sky a sky with holes in it instead of a uniformly thin haze. At
// coverage 0 nothing clears the threshold and the field is exactly zero everywhere, which the
// byte-identical test rests on; at coverage 1 nearly everything does.
fn cloud_coverage(field: CloudField, xz: vec2<f32>) -> f32 {
    if field.coverage <= 0.0 {
        return 0.0;
    }
    let p = (xz + field.scroll) / field.feature;
    let noise = cloud_fbm(p);
    let low = mix(1.0, -0.2, field.coverage);
    let high = mix(1.05, 0.15, field.coverage);
    return clamp((noise - low) / max(high - low, 1.0e-3), 0.0, 1.0);
}

// How thick the deck is over a point, as a fraction of the slab: a raining sky is a tall sky,
// and a broken one is made of clouds that do not reach the top.
fn cloud_thickness(field: CloudField, coverage: f32) -> f32 {
    return coverage * mix(0.55, 1.0, max(coverage, field.precipitation));
}

// Where a ray enters and leaves the slab, as distances along it. `x >= y` is a miss: the ray
// never reaches the deck, or it is going away from it.
//
// The deck is a flat slab and not a shell around the planet. A shell is the right model at
// the horizon and is wrong everywhere a game is played: a slab's clouds go on for ever in
// every direction, which is what a player standing on an island sees, and the atmosphere's
// own table is what puts the air's curve back in behind them.
fn cloud_slab_hit(field: CloudField, origin: vec3<f32>, direction: vec3<f32>) -> vec2<f32> {
    let dy = direction.y;
    if abs(dy) < 1.0e-5 {
        // Level with the deck: inside it for ever, or outside it for ever.
        if origin.y >= field.bottom && origin.y <= field.top {
            return vec2<f32>(0.0, 1.0e6);
        }
        return vec2<f32>(1.0, 0.0);
    }
    let a = (field.bottom - origin.y) / dy;
    let b = (field.top - origin.y) / dy;
    return vec2<f32>(max(min(a, b), 0.0), max(a, b));
}

// What is left of the sun after it has come down through the deck to `p`: 1 in clear air,
// towards 0 under a thick cloud.
//
// Six steps up the sun ray through the slab, sampling the weather map where each step lands.
// It is the *column* that is integrated, not the billows: a shadow on the ground half a
// kilometre below a cloud has had its edges carried away by the distance, so the detail the
// ray march spends a 3D texture on would not survive the trip. Which is also why this is
// cheap enough for a forward pass to call per pixel on a tier with no binding left to read a
// shadow map with.
//
// A sun at or below the horizon returns 1: there is no sun to shade, and the terms that
// multiply this are already dark.
fn cloud_sun_transmittance(field: CloudField, p: vec3<f32>, to_sun: vec3<f32>) -> f32 {
    if field.coverage <= 0.0 || to_sun.y <= 0.02 {
        return 1.0;
    }
    let thickness = field.top - field.bottom;
    // How steeply the sun comes down, with a floor on it: the true `1 / sin` at sunrise is a
    // path a hundred kilometres long through a slab that is two kilometres thick, which is
    // the flat-slab model being asked a question a flat slab cannot answer. Six and a half
    // times the thickness is where it stops.
    let slope = max(to_sun.y, 0.15);
    let step = thickness / (6.0 * slope);
    // Start at the bottom of the deck rather than at `p`: a surface on the ground and a froxel
    // fifty metres over it are under the same cloud, and stepping from each of them would make
    // the air under a cloud brighter than the ground it shades.
    let entry = p + to_sun * max((field.bottom - p.y) / slope, 0.0);
    var optical = 0.0;
    // A broken sky's columns are mostly air between the heaps; an overcast one is a solid stratus
    // deck that lets only a sixth or so of the sun through, as diffuse light: the fill goes from the cumulus figure
    // towards solid as the whole sky closes, so overcast light is shadowless and broken light is
    // patchy, as they are.
    let fill = mix(CLOUD_COLUMN_FILL, 0.2, smoothstep(0.7, 0.95, field.coverage));
    for (var i = 0.0; i < 6.0; i += 1.0) {
        let at = entry + to_sun * (i + 0.5) * step;
        let coverage = cloud_coverage(field, at.xz);
        let height = clamp((at.y - field.bottom) / thickness, 0.0, 1.0);
        if height <= cloud_thickness(field, coverage) {
            // The column's cloudiness raised to three halves rather than taken flat: the
            // weather map's coverage is how much of a column is cloud, and a column that is a
            // third cloud is not a third as opaque as one that is solid -- it is far less,
            // because what is in it is spread over the whole height rather than packed.
            optical += pow(coverage, 1.5) * field.density * fill * step;
        }
    }
    return exp(-optical);
}

// How much of a cloudy *column* is actually cloud.
//
// The two ways the deck is measured are not the same measurement. The ray march samples the
// density where it is standing, which inside a cumulus is nearly solid water; the column forms
// -- the shadow map and the sky-view table's cheap term -- have only the weather map, which
// says how much of a column is cloud and not how it is packed. This is the factor between
// them, and it is what makes a shadow under a broken sky a soft grey rather than a black hole.
const CLOUD_COLUMN_FILL: f32 = 0.04;

// The Henyey-Greenstein phase function: how much of the light coming from `cos_theta` away
// carries on towards the eye. Clouds scatter hard forwards, which is what makes the rim of a
// cloud in front of the sun brighter than the sun's own sky around it.
fn cloud_phase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denominator = 1.0 + g2 - 2.0 * g * cos_theta;
    return (1.0 - g2) / (12.566371 * pow(max(denominator, 1.0e-4), 1.5));
}

// Remaps `x` from one range to another, unclamped. The shape functions below are written in
// these because that is how Schneider's are written, and a reader with the paper open should
// find the same sentences.
fn cloud_remap(x: f32, from_low: f32, from_high: f32, to_low: f32, to_high: f32) -> f32 {
    return to_low + (x - from_low) / max(from_high - from_low, 1.0e-5) * (to_high - to_low);
}
