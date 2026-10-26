// The precipitation field (precipitation.rs), shared by the compute pass that steps it, the
// pass that draws it and the debug view that shows its occlusion map: the uniform all three
// read, and the closed form that places one drop.
//
// The field is a lattice. `extent` metres of world space are tiled in all three axes with one
// drop per cell, and what a frame draws is the tile around the camera: a drop's place is its
// untimed base plus how far the wind and gravity have carried it, wrapped into that tile. So
// nothing is spawned or respawned, a thousand metres of camera movement leaves every drop
// inside the box, and the same tick puts every drop back where it was -- the position is a
// function of the drop's index, the seed and the clock, and of nothing that happened before.
//
// The clock reaches the shader already wrapped (`drift`), because the offset a drop has fallen
// after an hour of rain is 32 km and an f32 cannot hold that to the millimetre. How many whole
// boxes have gone by is carried beside it as an integer (`falls`), which is what tells one
// fall from the next without ever forming the large number.

struct PrecipitationField {
    // xyz: the box's minimum corner in world space, w: the seconds on the field's clock
    origin: vec4<f32>,
    // xyz: how wide, tall and deep the box is, in metres, w: the seconds one frame ago
    extent: vec4<f32>,
    // xyz: the wind, in metres a second, w: the gust, 0 to 1
    wind: vec4<f32>,
    // x: how fast a drop falls, in metres a second, y: its radius in metres, z: how many
    // seconds of travel a rain streak is drawn as long as, w: how far a flake flutters
    fall: vec4<f32>,
    // xyz: how far the wind and gravity have carried the field, wrapped into one box, w: the
    // clock the flutter is sampled at (wrapped too, so its phase keeps its precision)
    drift: vec4<f32>,
    // The same, one frame ago: what a crossing is measured against.
    previous: vec4<f32>,
    // xyz: the camera, w: how long a splash lives, in seconds
    camera: vec4<f32>,
    // x: 1 where the scene depth can be read, y and z: its size in texels, w: the occlusion
    // map's size in texels
    depth: vec4<f32>,
    // x: how far below its eye the occlusion map reaches, in metres, y: the eye's height
    occlusion: vec4<f32>,
    // x: drops simulated and drawn, y: unused, z: the kind (0 rain, 1 snow, 2 sleet, 3 hail,
    // 4 dust, 5 ash), w: splash slots
    counts: vec4<u32>,
    // x: the field's seed
    seed: vec4<u32>,
    // x: whole boxes the field has fallen through, y: the same one frame ago
    falls: vec4<i32>,
    // What bounds a rain streak and what fades it: x half its greatest length in metres,
    // y half its greatest length in pixels, z where the distance fade starts and w where it
    // has taken everything, both in metres from the camera
    streak: vec4<f32>,
    // World space into the occlusion map's clip space.
    occlusion_view_proj: mat4x4<f32>,
    // World space into the camera's clip space (what the depth test projects by).
    view_proj: mat4x4<f32>,
    // The wind volume's window (common/wind_volume.wgsl, Phase 53d): zero for none.
    wind_volume: vec4<f32>,
};

// What the compute pass writes per drop and the draw reads back.
struct PrecipitationDrop {
    // xyz: where it is now, w: its radius in metres, 0 when it is under something and not drawn
    position_radius: vec4<f32>,
    // xyz: how fast it is going, in metres a second, w: how far down its fall it is, 0 to 1
    velocity_fall: vec4<f32>,
};

// A place precipitation landed: one splash slot, which the splash draw reads and the surface
// state will.
struct PrecipitationHit {
    // xyz: where it landed, w: the second of the field's clock it landed on
    position_time: vec4<f32>,
    // xyz: the surface's up, w: 0 for an empty slot, else the kind's code plus one
    normal_kind: vec4<f32>,
};

const PRECIPITATION_RAIN: u32 = 0u;
const PRECIPITATION_SNOW: u32 = 1u;
const PRECIPITATION_SLEET: u32 = 2u;
const PRECIPITATION_HAIL: u32 = 3u;
const PRECIPITATION_DUST: u32 = 4u;
const PRECIPITATION_ASH: u32 = 5u;
// HAIL_RESTITUTION and HAIL_GRAVITY in precipitation.rs.
const PRECIPITATION_HAIL_RESTITUTION: f32 = 0.35;
const PRECIPITATION_HAIL_GRAVITY: f32 = 9.81;

// How high a hailstone is above what it struck, `below` metres of fall after striking it: it
// leaves at a third of its speed and comes back down. Negative once it has landed again, where
// it lies with the rest and is drawn no more. `hail_bounce` in precipitation.rs is the same arc.
fn precipitation_hail_bounce(below: f32, fall_speed: f32) -> f32 {
    let speed = max(fall_speed, 0.1);
    let t = max(below, 0.0) / speed;
    let up = speed * PRECIPITATION_HAIL_RESTITUTION;
    let flight = 2.0 * up / PRECIPITATION_HAIL_GRAVITY;
    if t >= flight {
        return -1.0;
    }
    return up * t - 0.5 * PRECIPITATION_HAIL_GRAVITY * t * t;
}
// Streams of the per-drop hash. Eight of them, which is what the index is multiplied by, so
// two drops never draw from the same word.
const PRECIPITATION_STREAMS: u32 = 8u;

// A well-spread word from a drop's index and the field's seed: the integer finalizer the
// engine's SplitMix64 uses, narrowed to 32 bits.
fn precipitation_hash(index: u32, seed: u32) -> u32 {
    var x = index ^ (seed * 0x9e3779b9u);
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

// One of a drop's random numbers, 0 to 1.
fn precipitation_random(index: u32, stream: u32, seed: u32) -> f32 {
    return f32(precipitation_hash(index * PRECIPITATION_STREAMS + stream, seed) >> 8u)
        / 16777216.0;
}

// How far a flake has fluttered from where the wind alone would have put it. Rain does not
// flutter: a drop at terminal speed goes where it is pushed.
fn precipitation_flutter(field: PrecipitationField, index: u32, clock: f32) -> vec3<f32> {
    if field.fall.w <= 0.0 {
        return vec3<f32>(0.0);
    }
    let seed = field.seed.x;
    let phase = precipitation_random(index, 3u, seed) * 6.2831853;
    let rate = 0.7 + precipitation_random(index, 4u, seed);
    return vec3<f32>(
        sin(clock * rate + phase),
        0.0,
        cos(clock * rate * 0.83 + phase * 1.7),
    ) * field.fall.w;
}

// Where drop `index` is, in the box's own coordinates and before the wrap: the base it was
// hashed to, plus the drift, plus its flutter. Between -extent and 2 * extent, which is what
// makes the wrap below one subtraction rather than a loop.
fn precipitation_offset(
    field: PrecipitationField,
    index: u32,
    drift: vec3<f32>,
    clock: f32,
) -> vec3<f32> {
    let seed = field.seed.x;
    let base = vec3<f32>(
        precipitation_random(index, 0u, seed),
        precipitation_random(index, 1u, seed),
        precipitation_random(index, 2u, seed),
    ) * field.extent.xyz;
    return base + drift + precipitation_flutter(field, index, clock);
}

// The lattice copy an offset falls in, along one axis: 0 inside the box, -1 below it.
fn precipitation_copy(offset: f32, extent: f32) -> i32 {
    return i32(floor(offset / extent));
}

// The offset wrapped back into the box.
fn precipitation_wrap(field: PrecipitationField, offset: vec3<f32>) -> vec3<f32> {
    let extent = field.extent.xyz;
    return offset - extent * floor(offset / extent);
}

// How fast a drop is going: gravity and the wind, which are the same for every drop, plus the
// flutter's own rate, which is not.
fn precipitation_velocity(field: PrecipitationField, index: u32, clock: f32) -> vec3<f32> {
    var velocity = vec3<f32>(field.wind.x, field.wind.y - field.fall.x, field.wind.z);
    if field.fall.w > 0.0 {
        let seed = field.seed.x;
        let phase = precipitation_random(index, 3u, seed) * 6.2831853;
        let rate = 0.7 + precipitation_random(index, 4u, seed);
        velocity += vec3<f32>(
            rate * cos(clock * rate + phase),
            0.0,
            -rate * 0.83 * sin(clock * rate * 0.83 + phase * 1.7),
        ) * field.fall.w;
    }
    return velocity;
}
