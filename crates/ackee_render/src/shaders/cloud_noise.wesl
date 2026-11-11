// The cloud shape and detail volumes, generated once at startup (clouds.rs).
//
// Two 3D textures, written a slice at a time by a fragment pass: the same trick the aerial
// perspective table uses, and the reason it is a fragment pass rather than a compute one is
// that the Downlevel tier draws a cloud layer too and has no compute pass to build it with.
// One code path, built once, on both tiers.
//
// **Shape** (`fs_shape`, RGBA8):
//   - R: Perlin-Worley. Perlin noise remapped by an inverted Worley, which is the one trick
//     that makes a cloud look like a cloud: Perlin alone is a smooth blob field and Worley
//     alone is a mass of bubbles, and a Perlin dilated towards the Worley's cells is billows.
//   - G, B, A: inverted Worley at three rising frequencies, which the march folds into an
//     fbm and erodes the Perlin-Worley with.
//
// **Detail** (`fs_detail`, RGBA8, RGB used):
//   - R, G, B: inverted Worley at three rising frequencies, for the wisps at a cloud's edge.
//
// **Everything here tiles.** A cell lattice is taken modulo the frequency, so the volume
// repeats seamlessly in all three axes and the march can scroll through it for ever. A volume
// that did not tile would show its seams as a wall of cloud crossing the sky.
//
// **And everything here is a function of its texel and nothing else** --- no clock, no seed
// from the frame, no dependence on what ran before. Two runs of a scene generate the same two
// volumes, so the clouds in a replay are the clouds that were recorded. What a scene's seed
// moves is the weather map's scroll (`common/clouds.wgsl`), not the noise the billows are cut
// from: a volume rebuilt per scene would be eight megabytes of GPU work at every load for a
// difference no player could name.

struct NoiseParams {
    // x: which slice of the volume this pass is filling, y: how many slices there are,
    // z: the volume's width and height in texels, w: unused
    slice: vec4<f32>,
};

@group(0) @binding(0) var<uniform> noise: NoiseParams;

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

// A well-spread word from a lattice point, in whichever of the two hashes below wants one.
fn hash3(cell: vec3<i32>, salt: u32) -> u32 {
    var x = (u32(cell.x) * 0x9e3779b9u)
        ^ (u32(cell.y) * 0x85ebca6bu)
        ^ (u32(cell.z) * 0xc2b2ae35u)
        ^ (salt * 0x27d4eb2fu);
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

fn hash3_unit(cell: vec3<i32>, salt: u32) -> f32 {
    return f32(hash3(cell, salt)) * (1.0 / 4294967296.0);
}

// The feature point inside a Worley cell: somewhere in the unit cube, hashed from the cell.
fn worley_point(cell: vec3<i32>, salt: u32) -> vec3<f32> {
    return vec3<f32>(
        hash3_unit(cell, salt),
        hash3_unit(cell, salt + 7u),
        hash3_unit(cell, salt + 13u),
    );
}

// Worley (cellular) noise on a lattice `frequency` cells across, wrapped so the volume tiles.
// Returns the distance to the nearest feature point, scaled so that it runs roughly 0 to 1.
fn worley(p: vec3<f32>, frequency: f32, salt: u32) -> f32 {
    let scaled = p * frequency;
    let base = vec3<i32>(floor(scaled));
    let cells = i32(frequency);
    var nearest = 1.0e9;
    for (var z = -1; z <= 1; z++) {
        for (var y = -1; y <= 1; y++) {
            for (var x = -1; x <= 1; x++) {
                let offset = vec3<i32>(x, y, z);
                let cell = base + offset;
                // The wrap: a cell past the edge is the cell on the other side, which is what
                // makes the volume tileable rather than merely periodic in the hash.
                let wrapped = ((cell % cells) + cells) % cells;
                let point = vec3<f32>(cell) + worley_point(wrapped, salt);
                nearest = min(nearest, distance(scaled, point));
            }
        }
    }
    return clamp(nearest, 0.0, 1.0);
}

// Inverted, so that 1 is the middle of a cell and 0 is the wall between two: the shape of a
// billow rather than of the gap between billows.
fn worley_inverted(p: vec3<f32>, frequency: f32, salt: u32) -> f32 {
    return 1.0 - worley(p, frequency, salt);
}

// Three octaves of it, each one twice as fine and half as loud.
fn worley_fbm(p: vec3<f32>, frequency: f32, salt: u32) -> f32 {
    return worley_inverted(p, frequency, salt) * 0.625
        + worley_inverted(p, frequency * 2.0, salt + 101u) * 0.25
        + worley_inverted(p, frequency * 4.0, salt + 211u) * 0.125;
}

// A unit gradient from a lattice point, for the Perlin below: one of sixteen directions,
// which is Perlin's own table and is enough to hide the lattice.
fn gradient(cell: vec3<i32>, salt: u32) -> vec3<f32> {
    let word = hash3(cell, salt);
    let theta = f32(word & 0xffffu) * (6.28318531 / 65536.0);
    let z = f32((word >> 16u) & 0xffffu) * (2.0 / 65536.0) - 1.0;
    let r = sqrt(max(1.0 - z * z, 0.0));
    return vec3<f32>(cos(theta) * r, sin(theta) * r, z);
}

// Perlin gradient noise, wrapped like the Worley above, in 0 to 1.
fn perlin(p: vec3<f32>, frequency: f32, salt: u32) -> f32 {
    let scaled = p * frequency;
    let base = vec3<i32>(floor(scaled));
    let f = scaled - vec3<f32>(base);
    let w = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let cells = i32(frequency);
    var corners: array<f32, 8>;
    for (var i = 0; i < 8; i++) {
        let offset = vec3<i32>(i & 1, (i >> 1) & 1, (i >> 2) & 1);
        let cell = base + offset;
        let wrapped = ((cell % cells) + cells) % cells;
        corners[i] = dot(gradient(wrapped, salt), f - vec3<f32>(offset));
    }
    let x00 = mix(corners[0], corners[1], w.x);
    let x10 = mix(corners[2], corners[3], w.x);
    let x01 = mix(corners[4], corners[5], w.x);
    let x11 = mix(corners[6], corners[7], w.x);
    let y0 = mix(x00, x10, w.y);
    let y1 = mix(x01, x11, w.y);
    return clamp(mix(y0, y1, w.z) * 0.85 + 0.5, 0.0, 1.0);
}

// Three octaves of Perlin, as the Perlin-Worley's first half.
fn perlin_fbm(p: vec3<f32>, frequency: f32, salt: u32) -> f32 {
    return perlin(p, frequency, salt) * 0.533
        + perlin(p, frequency * 2.0, salt + 17u) * 0.300
        + perlin(p, frequency * 4.0, salt + 29u) * 0.167;
}

// Where in the volume this fragment is, in 0 to 1 on each axis, at the *centre* of its texel.
fn volume_point(uv: vec2<f32>) -> vec3<f32> {
    let slices = max(noise.slice.y, 1.0);
    // `uv` is already the fragment's centre in texels over the size, so x and y need nothing;
    // the slice is an integer and does.
    return vec3<f32>(uv.x, uv.y, (noise.slice.x + 0.5) / slices);
}

@fragment
fn fs_shape(in: FullscreenOut) -> @location(0) vec4<f32> {
    let p = volume_point(in.uv);
    // Perlin dilated towards the Worley: the Perlin's low end is pulled up to wherever the
    // inverted Worley says a billow is, so the smooth field grows the cauliflower edge a
    // cloud has and the Worley's bubbles stop being bubbles.
    let low_worley = worley_inverted(p, 4.0, 1u);
    let perlin_low = perlin_fbm(p, 4.0, 2u);
    let perlin_worley = clamp(cloud_remap_local(perlin_low, low_worley - 1.0, 1.0, 0.0, 1.0), 0.0, 1.0);
    return vec4<f32>(
        perlin_worley,
        worley_inverted(p, 8.0, 3u),
        worley_inverted(p, 16.0, 4u),
        worley_inverted(p, 32.0, 5u),
    );
}

@fragment
fn fs_detail(in: FullscreenOut) -> @location(0) vec4<f32> {
    let p = volume_point(in.uv);
    return vec4<f32>(
        worley_inverted(p, 4.0, 11u),
        worley_inverted(p, 8.0, 12u),
        worley_inverted(p, 16.0, 13u),
        1.0,
    );
}

// The same remap the march uses. Written out here rather than included, because this shader
// has no cloud field to include `common/clouds.wgsl` for and one small function is cheaper
// than one more dependency.
fn cloud_remap_local(x: f32, from_low: f32, from_high: f32, to_low: f32, to_high: f32) -> f32 {
    return to_low + (x - from_low) / max(from_high - from_low, 1.0e-5) * (to_high - to_low);
}
