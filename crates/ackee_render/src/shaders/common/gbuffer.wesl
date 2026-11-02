// The deferred pipeline's G-buffer (Phase 72, ADR 0069): five R32Uint targets and an emissive
// one, 24 bytes a pixel. Packing and unpacking only, so the G-buffer pass, the surface pass and
// the lighting pass agree about every bit; `deferred.rs` decodes the same words on the CPU for
// the debug views' tests.
//
//   GB0  base colour, sRGB-encoded 8:8:8 (bits 0-23); material occlusion 8 (24-31)
//   GB1  shading normal, octahedral 12:12 (0-23); roughness 8 (24-31)
//   GB2  geometry normal, octahedral 10:10 (0-19); p2 6 (20-25); the specular anti-aliasing
//        kernel 6 (26-31), which the lighting pass widens the roughness by as forward does
//   GB3  metallic 8 (0-7); specular 8, the dielectric F0 over GB_SPECULAR_RANGE (8-15);
//        p0 8 (16-23); p1 8 (24-31)
//   GB4  shading model 4 (0-3); flags 4 (4-7); snow cover 8 (8-15); material slot 16 (16-31)
//   E    emissive, Rg11b10Ufloat, already times the material's emissive strength

import package::common::octahedral::{octahedral_decode, octahedral_encode};

// The shading models. Zero is no deferred surface: the background, or a pixel a forward draw
// covers after the lighting.
const MODEL_NONE: u32 = 0u;
const MODEL_STANDARD: u32 = 1u;
const MODEL_TOON: u32 = 2u;
const MODEL_SKIN: u32 = 3u;
const MODEL_EYE: u32 = 4u;
const MODEL_UNLIT: u32 = 5u;

// GB4's flags.
const GB_FLAG_VIEW_MODEL: u32 = 1u;
const GB_FLAG_WEATHERED: u32 = 2u;
const GB_FLAG_BACK_FACE: u32 = 4u;

// The dielectric F0 GB3's specular byte covers: an index of 2.33, past every real dielectric
// a game draws but diamond.
const GB_SPECULAR_RANGE: f32 = 0.16;
// The rim's curvature GB3's p1 covers for a toon surface: twice where `toon_rim` saturates.
const GB_CURVATURE_RANGE: f32 = 0.016;
// The specular anti-aliasing kernel GB2 carries: `filter_roughness` never takes more.
const GB_KERNEL_RANGE: f32 = 0.18;

struct GSurface {
    albedo: vec3<f32>,
    occlusion: f32,
    normal: vec3<f32>,
    // The material's roughness, before specular anti-aliasing: the ambient light is shaded with
    // it, and the direct light with it widened by `kernel`, as the forward shader does.
    roughness: f32,
    kernel: f32,
    geometry_normal: vec3<f32>,
    metallic: f32,
    // The dielectric F0, before the specular colour from the material table tints it.
    specular: f32,
    p0: f32,
    p1: f32,
    p2: f32,
    model: u32,
    flags: u32,
    snow: f32,
    slot: u32,
};

fn gb_unorm(value: f32, bits: u32) -> u32 {
    let top = f32((1u << bits) - 1u);
    return u32(clamp(value, 0.0, 1.0) * top + 0.5);
}

fn gb_unpack_unorm(word: u32, shift: u32, bits: u32) -> f32 {
    let mask = (1u << bits) - 1u;
    return f32((word >> shift) & mask) / f32(mask);
}

// sRGB's curve, so eight bits a channel of base colour band no more than an 8-bit texture did.
fn gb_srgb_encode(linear: f32) -> f32 {
    let c = clamp(linear, 0.0, 1.0);
    if c <= 0.0031308 {
        return c * 12.92;
    }
    return 1.055 * pow(c, 1.0 / 2.4) - 0.055;
}

fn gb_srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        return encoded / 12.92;
    }
    return pow((encoded + 0.055) / 1.055, 2.4);
}

fn gb_pack_normal(n: vec3<f32>, bits: u32) -> u32 {
    let e = octahedral_encode(n);
    return gb_unorm(e.x, bits) | (gb_unorm(e.y, bits) << bits);
}

fn gb_unpack_normal(word: u32, bits: u32) -> vec3<f32> {
    return octahedral_decode(vec2<f32>(gb_unpack_unorm(word, 0u, bits), gb_unpack_unorm(word, bits, bits)));
}

// The specular anti-aliasing kernel of a normal across its pixel (`filter_roughness`'s), for
// a fragment stage, which has the derivatives.
fn gb_specular_kernel(normal: vec3<f32>) -> f32 {
    let dx = dpdx(normal);
    let dy = dpdy(normal);
    let variance = 0.25 * (dot(dx, dx) + dot(dy, dy));
    return min(2.0 * max(variance, 0.0), GB_KERNEL_RANGE);
}

// `filter_roughness` with the kernel the G-buffer carried.
fn gb_filtered_roughness(roughness: f32, kernel: f32) -> f32 {
    if kernel <= 0.0 {
        return roughness;
    }
    let a = roughness * roughness;
    return clamp(sqrt(sqrt(a * a + kernel)), roughness, 1.0);
}

fn gb_pack_0(s: GSurface) -> u32 {
    return gb_unorm(gb_srgb_encode(s.albedo.r), 8u)
        | (gb_unorm(gb_srgb_encode(s.albedo.g), 8u) << 8u)
        | (gb_unorm(gb_srgb_encode(s.albedo.b), 8u) << 16u)
        | (gb_unorm(s.occlusion, 8u) << 24u);
}

fn gb_pack_1(s: GSurface) -> u32 {
    return gb_pack_normal(s.normal, 12u) | (gb_unorm(s.roughness, 8u) << 24u);
}

fn gb_pack_2(s: GSurface) -> u32 {
    return gb_pack_normal(s.geometry_normal, 10u)
        | (gb_unorm(s.p2, 6u) << 20u)
        | (gb_unorm(s.kernel / GB_KERNEL_RANGE, 6u) << 26u);
}

fn gb_pack_3(s: GSurface) -> u32 {
    return gb_unorm(s.metallic, 8u)
        | (gb_unorm(s.specular / GB_SPECULAR_RANGE, 8u) << 8u)
        | (gb_unorm(s.p0, 8u) << 16u)
        | (gb_unorm(s.p1, 8u) << 24u);
}

fn gb_pack_4(s: GSurface) -> u32 {
    return (s.model & 15u)
        | ((s.flags & 15u) << 4u)
        | (gb_unorm(s.snow, 8u) << 8u)
        | ((s.slot & 0xffffu) << 16u);
}

fn gb_unpack(w0: u32, w1: u32, w2: u32, w3: u32, w4: u32) -> GSurface {
    var s: GSurface;
    s.albedo = vec3<f32>(
        gb_srgb_decode(gb_unpack_unorm(w0, 0u, 8u)),
        gb_srgb_decode(gb_unpack_unorm(w0, 8u, 8u)),
        gb_srgb_decode(gb_unpack_unorm(w0, 16u, 8u)),
    );
    s.occlusion = gb_unpack_unorm(w0, 24u, 8u);
    s.normal = gb_unpack_normal(w1, 12u);
    s.roughness = gb_unpack_unorm(w1, 24u, 8u);
    s.geometry_normal = gb_unpack_normal(w2 & 0xfffffu, 10u);
    s.p2 = gb_unpack_unorm(w2, 20u, 6u);
    s.kernel = gb_unpack_unorm(w2, 26u, 6u) * GB_KERNEL_RANGE;
    s.metallic = gb_unpack_unorm(w3, 0u, 8u);
    s.specular = gb_unpack_unorm(w3, 8u, 8u) * GB_SPECULAR_RANGE;
    s.p0 = gb_unpack_unorm(w3, 16u, 8u);
    s.p1 = gb_unpack_unorm(w3, 24u, 8u);
    s.model = w4 & 15u;
    s.flags = (w4 >> 4u) & 15u;
    s.snow = gb_unpack_unorm(w4, 8u, 8u);
    s.slot = w4 >> 16u;
    return s;
}
