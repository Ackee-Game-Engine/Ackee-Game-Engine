// Exact IEEE-754 single-precision arithmetic in integer operations (Phase 57): the bits the
// CPU's `f32` gives, on any GPU.
//
// A GPU's own float arithmetic is not the CPU's: drivers fuse a multiply and an add into one
// FMA that Rust keeps apart, WGSL's division is allowed 2.5 ulp of error, and a GPU may flush
// subnormals to zero. A task whose result must be the CPU's to the byte -- a heightfield's
// spans, a map quantized to bytes -- does its arithmetic here instead: floats are carried as
// their bits in `u32`s, and every operation rounds to nearest, ties to even, with subnormals,
// as an x86-64 CPU's SSE does. The algorithms are Berkeley SoftFloat 3e's (BSD-3-Clause, John
// R. Hauser), written again for WGSL's 32-bit integers.
//
// Operations: `sf_add`, `sf_sub`, `sf_mul`, `sf_div`, `sf_sqrt`, `sf_floor`, `sf_ceil`, `sf_round`, `sf_lt`, `sf_le`,
// `sf_gt`, `sf_ge`, `sf_eq`, `sf_neg`, `sf_abs`, `sf_min` and `sf_max` (glam's: `a < b ? a : b`),
// `sf_max_num` and `sf_min_num` (Rust's `f32::max` and `min`, which ignore a NaN),
// `sf_to_i32` and `sf_to_u32` (Rust's saturating `as`), `sf_from_i32`, `sf_from_u32`, and
// `sv_*` for three of them at once in glam's order (`sv_dot`, `sv_cross`, ...). NaN results
// are NaN, though not always with the CPU's payload.

const SF_DEFAULT_NAN: u32 = 0xffc00000u;
const SF_SIGN: u32 = 0x80000000u;

fn sf_exp(a: u32) -> u32 { return (a >> 23u) & 0xffu; }
fn sf_frac(a: u32) -> u32 { return a & 0x7fffffu; }
fn sf_pack(sign: u32, exp: u32, sig: u32) -> u32 { return (sign << 31u) + (exp << 23u) + sig; }
fn sf_is_nan(a: u32) -> bool { return (a & 0x7fffffffu) > 0x7f800000u; }

fn sf_propagate_nan(a: u32, b: u32) -> u32 {
    if (sf_is_nan(a)) { return a | 0x400000u; }
    return b | 0x400000u;
}

// `a >> dist`, with any bit shifted out OR-ed into the lowest bit ("jamming").
fn sf_shift_right_jam(a: u32, dist: u32) -> u32 {
    if (dist == 0u) { return a; }
    if (dist < 31u) {
        return (a >> dist) | select(0u, 1u, (a << (32u - dist)) != 0u);
    }
    return select(0u, 1u, a != 0u);
}

// Rounds and packs a significand whose leading one is at bit 30, with `exp` one less than the
// result's biased exponent: SoftFloat's `softfloat_roundPackToF32`, nearest even.
fn sf_round_pack(sign: u32, exp_in: i32, sig_in: u32) -> u32 {
    var exp = exp_in;
    var sig = sig_in;
    var round_bits = sig & 0x7fu;
    if (bitcast<u32>(exp) >= 0xfdu) {
        if (exp < 0) {
            sig = sf_shift_right_jam(sig, u32(-exp));
            exp = 0;
            round_bits = sig & 0x7fu;
        } else if (exp > 0xfd || sig + 0x40u >= 0x80000000u) {
            return sf_pack(sign, 0xffu, 0u);
        }
    }
    sig = (sig + 0x40u) >> 7u;
    if (round_bits == 0x40u) { sig = sig & ~1u; }
    if (sig == 0u) { exp = 0; }
    return sf_pack(sign, u32(exp), sig);
}

fn sf_norm_round_pack(sign: u32, exp: i32, sig: u32) -> u32 {
    let shift = i32(countLeadingZeros(sig)) - 1;
    let e = exp - shift;
    if (shift >= 7 && bitcast<u32>(e) < 0xfdu) {
        var packed_exp = e;
        if (sig == 0u) { packed_exp = 0; }
        return sf_pack(sign, u32(packed_exp), sig << u32(shift - 7));
    }
    return sf_round_pack(sign, e, sig << u32(shift));
}

// A subnormal's significand normalized (its leading one at bit 23) and its exponent.
fn sf_norm_subnormal(sig: u32) -> vec2<i32> {
    let shift = i32(countLeadingZeros(sig)) - 8;
    return vec2<i32>(1 - shift, bitcast<i32>(sig << u32(shift)));
}

fn sf_add_mags(a: u32, b: u32) -> u32 {
    let exp_a = i32(sf_exp(a));
    let exp_b = i32(sf_exp(b));
    var sig_a = sf_frac(a);
    var sig_b = sf_frac(b);
    let diff = exp_a - exp_b;
    let sign = a >> 31u;
    var exp_z: i32;
    var sig_z: u32;
    if (diff == 0) {
        if (exp_a == 0) { return a + sig_b; }
        if (exp_a == 0xff) {
            if ((sig_a | sig_b) != 0u) { return sf_propagate_nan(a, b); }
            return a;
        }
        exp_z = exp_a;
        sig_z = 0x01000000u + sig_a + sig_b;
        if ((sig_z & 1u) == 0u && exp_z < 0xfe) {
            return sf_pack(sign, u32(exp_z), sig_z >> 1u);
        }
        sig_z = sig_z << 6u;
    } else {
        sig_a = sig_a << 6u;
        sig_b = sig_b << 6u;
        if (diff < 0) {
            if (exp_b == 0xff) {
                if (sig_b != 0u) { return sf_propagate_nan(a, b); }
                return sf_pack(sign, 0xffu, 0u);
            }
            exp_z = exp_b;
            sig_a = sig_a + select(sig_a, 0x20000000u, exp_a != 0);
            sig_a = sf_shift_right_jam(sig_a, u32(-diff));
        } else {
            if (exp_a == 0xff) {
                if (sig_a != 0u) { return sf_propagate_nan(a, b); }
                return a;
            }
            exp_z = exp_a;
            sig_b = sig_b + select(sig_b, 0x20000000u, exp_b != 0);
            sig_b = sf_shift_right_jam(sig_b, u32(diff));
        }
        sig_z = 0x20000000u + sig_a + sig_b;
        if (sig_z < 0x40000000u) {
            exp_z = exp_z - 1;
            sig_z = sig_z << 1u;
        }
    }
    return sf_round_pack(sign, exp_z, sig_z);
}

fn sf_sub_mags(a: u32, b: u32) -> u32 {
    let exp_a = i32(sf_exp(a));
    let exp_b = i32(sf_exp(b));
    var diff = exp_a - exp_b;
    var sign = a >> 31u;
    if (diff == 0) {
        if (exp_a == 0xff) {
            if ((sf_frac(a) | sf_frac(b)) != 0u) { return sf_propagate_nan(a, b); }
            return SF_DEFAULT_NAN;
        }
        var sig_diff = i32(sf_frac(a)) - i32(sf_frac(b));
        if (sig_diff == 0) { return 0u; }
        var e = exp_a;
        if (e != 0) { e = e - 1; }
        if (sig_diff < 0) {
            sign = sign ^ 1u;
            sig_diff = -sig_diff;
        }
        let magnitude = u32(sig_diff);
        var shift = i32(countLeadingZeros(magnitude)) - 8;
        var exp_z = e - shift;
        if (exp_z < 0) {
            shift = e;
            exp_z = 0;
        }
        return sf_pack(sign, u32(exp_z), magnitude << u32(shift));
    }
    let sig_a = sf_frac(a) << 7u;
    let sig_b = sf_frac(b) << 7u;
    var exp_z: i32;
    var sig_x: u32;
    var sig_y: u32;
    if (diff < 0) {
        sign = sign ^ 1u;
        if (exp_b == 0xff) {
            if (sig_b != 0u) { return sf_propagate_nan(a, b); }
            return sf_pack(sign, 0xffu, 0u);
        }
        exp_z = exp_b - 1;
        sig_x = sig_b | 0x40000000u;
        sig_y = sig_a + select(sig_a, 0x40000000u, exp_a != 0);
        diff = -diff;
    } else {
        if (exp_a == 0xff) {
            if (sig_a != 0u) { return sf_propagate_nan(a, b); }
            return a;
        }
        exp_z = exp_a - 1;
        sig_x = sig_a | 0x40000000u;
        sig_y = sig_b + select(sig_b, 0x40000000u, exp_b != 0);
    }
    return sf_norm_round_pack(sign, exp_z, sig_x - sf_shift_right_jam(sig_y, u32(diff)));
}

fn sf_add(a: u32, b: u32) -> u32 {
    if (((a ^ b) >> 31u) == 0u) { return sf_add_mags(a, b); }
    return sf_sub_mags(a, b);
}

fn sf_sub(a: u32, b: u32) -> u32 {
    if (((a ^ b) >> 31u) == 0u) { return sf_sub_mags(a, b); }
    return sf_add_mags(a, b);
}

// The 64-bit product of two 32-bit numbers: (high word, low word).
fn sf_mul_wide(a: u32, b: u32) -> vec2<u32> {
    let a0 = a & 0xffffu;
    let a1 = a >> 16u;
    let b0 = b & 0xffffu;
    let b1 = b >> 16u;
    let p00 = a0 * b0;
    let p01 = a0 * b1;
    let p10 = a1 * b0;
    let p11 = a1 * b1;
    let mid = (p00 >> 16u) + (p01 & 0xffffu) + (p10 & 0xffffu);
    let low = (p00 & 0xffffu) | (mid << 16u);
    let high = p11 + (p01 >> 16u) + (p10 >> 16u) + (mid >> 16u);
    return vec2<u32>(high, low);
}

fn sf_mul(a: u32, b: u32) -> u32 {
    var exp_a = i32(sf_exp(a));
    var exp_b = i32(sf_exp(b));
    var sig_a = sf_frac(a);
    var sig_b = sf_frac(b);
    let sign = (a ^ b) >> 31u;
    if (exp_a == 0xff) {
        if (sig_a != 0u || (exp_b == 0xff && sig_b != 0u)) { return sf_propagate_nan(a, b); }
        if ((u32(exp_b) | sig_b) == 0u) { return SF_DEFAULT_NAN; }
        return sf_pack(sign, 0xffu, 0u);
    }
    if (exp_b == 0xff) {
        if (sig_b != 0u) { return sf_propagate_nan(a, b); }
        if ((u32(exp_a) | sig_a) == 0u) { return SF_DEFAULT_NAN; }
        return sf_pack(sign, 0xffu, 0u);
    }
    if (exp_a == 0) {
        if (sig_a == 0u) { return sf_pack(sign, 0u, 0u); }
        let n = sf_norm_subnormal(sig_a);
        exp_a = n.x;
        sig_a = bitcast<u32>(n.y);
    }
    if (exp_b == 0) {
        if (sig_b == 0u) { return sf_pack(sign, 0u, 0u); }
        let n = sf_norm_subnormal(sig_b);
        exp_b = n.x;
        sig_b = bitcast<u32>(n.y);
    }
    var exp_z = exp_a + exp_b - 0x7f;
    let wide = sf_mul_wide((sig_a | 0x00800000u) << 7u, (sig_b | 0x00800000u) << 8u);
    var sig_z = wide.x | select(0u, 1u, wide.y != 0u);
    if (sig_z < 0x40000000u) {
        exp_z = exp_z - 1;
        sig_z = sig_z << 1u;
    }
    return sf_round_pack(sign, exp_z, sig_z);
}

fn sf_div(a: u32, b: u32) -> u32 {
    var exp_a = i32(sf_exp(a));
    var exp_b = i32(sf_exp(b));
    var sig_a = sf_frac(a);
    var sig_b = sf_frac(b);
    let sign = (a ^ b) >> 31u;
    if (exp_a == 0xff) {
        if (sig_a != 0u) { return sf_propagate_nan(a, b); }
        if (exp_b == 0xff) {
            if (sig_b != 0u) { return sf_propagate_nan(a, b); }
            return SF_DEFAULT_NAN;
        }
        return sf_pack(sign, 0xffu, 0u);
    }
    if (exp_b == 0xff) {
        if (sig_b != 0u) { return sf_propagate_nan(a, b); }
        return sf_pack(sign, 0u, 0u);
    }
    if (exp_b == 0) {
        if (sig_b == 0u) {
            if ((u32(exp_a) | sig_a) == 0u) { return SF_DEFAULT_NAN; }
            return sf_pack(sign, 0xffu, 0u);
        }
        let n = sf_norm_subnormal(sig_b);
        exp_b = n.x;
        sig_b = bitcast<u32>(n.y);
    }
    if (exp_a == 0) {
        if (sig_a == 0u) { return sf_pack(sign, 0u, 0u); }
        let n = sf_norm_subnormal(sig_a);
        exp_a = n.x;
        sig_a = bitcast<u32>(n.y);
    }
    var exp_z = exp_a - exp_b + 0x7e;
    sig_a = sig_a | 0x00800000u;
    sig_b = sig_b | 0x00800000u;
    var shift = 30u;
    if (sig_a < sig_b) {
        exp_z = exp_z - 1;
        shift = 31u;
    }
    // floor(sig_a * 2^shift / sig_b) and whether it is exact, by long division eight bits at
    // a time: the remainder is below sig_b < 2^24, so shifted eight bits it still fits.
    var quotient = sig_a / sig_b;
    var remainder = sig_a % sig_b;
    for (var step = 0u; step < 3u; step++) {
        quotient = (quotient << 8u) | ((remainder << 8u) / sig_b);
        remainder = (remainder << 8u) % sig_b;
    }
    let last = shift - 24u;
    quotient = (quotient << last) | ((remainder << last) / sig_b);
    remainder = (remainder << last) % sig_b;
    if (remainder != 0u) { quotient = quotient | 1u; }
    return sf_round_pack(sign, exp_z, quotient);
}

fn sf_floor(a: u32) -> u32 {
    let e = sf_exp(a);
    if (e >= 150u) { return a; }
    if (e < 127u) {
        if ((a & 0x7fffffffu) == 0u) { return a; }
        if ((a >> 31u) != 0u) { return 0xbf800000u; }
        return 0u;
    }
    let mask = (1u << (150u - e)) - 1u;
    if ((a & mask) == 0u) { return a; }
    if ((a >> 31u) != 0u) { return (a + mask + 1u) & ~mask; }
    return a & ~mask;
}

// Rust's `f32::round`: to the nearest integer, halves away from zero.
fn sf_round(a: u32) -> u32 {
    let e = sf_exp(a);
    if (e >= 150u) { return a; }
    let sign = a & SF_SIGN;
    if (e < 126u) { return sign; }
    if (e == 126u) { return sign | 0x3f800000u; }
    let frac_bits = 150u - e;
    let mask = (1u << frac_bits) - 1u;
    return (a + (1u << (frac_bits - 1u))) & ~mask;
}

// A 64-bit number as (high word, low word), for the square root's digits.
fn sf_shl2_or(x: vec2<u32>, bits: u32) -> vec2<u32> {
    return vec2<u32>((x.x << 2u) | (x.y >> 30u), (x.y << 2u) | bits);
}

fn sf_ge64(x: vec2<u32>, y: vec2<u32>) -> bool {
    return x.x > y.x || (x.x == y.x && x.y >= y.y);
}

fn sf_sub64(x: vec2<u32>, y: vec2<u32>) -> vec2<u32> {
    let low = x.y - y.y;
    return vec2<u32>(x.x - y.x - select(0u, 1u, x.y < y.y), low);
}

// `f32::sqrt`, correctly rounded: the significand's square root digit by digit, two bits of
// the radicand at a time, and whether a remainder is left for the rounding.
fn sf_sqrt(a: u32) -> u32 {
    var e = i32(sf_exp(a));
    var m = sf_frac(a);
    if (sf_is_nan(a)) { return a | 0x400000u; }
    if ((a & 0x7fffffffu) == 0u) { return a; }
    if ((a >> 31u) != 0u) { return SF_DEFAULT_NAN; }
    if (e == 0xff) { return a; }
    if (e == 0) {
        let n = sf_norm_subnormal(m);
        e = n.x;
        m = bitcast<u32>(n.y);
    }
    m = m | 0x800000u;
    // The value is m · 2^(e - 150); make that power even.
    var power = e - 150;
    if ((power & 1) != 0) {
        m = m << 1u;
        power = power - 1;
    }
    // r = floor(sqrt(m · 2^36)), between 2^29.5 and 2^30.5.
    let radicand = vec2<u32>(m << 4u, 0u);
    var remainder = vec2<u32>(0u, 0u);
    var root = 0u;
    for (var pair = 31; pair >= 0; pair--) {
        let shift = u32(pair) * 2u;
        var bits: u32;
        if (shift >= 32u) {
            bits = (radicand.x >> (shift - 32u)) & 3u;
        } else {
            bits = (radicand.y >> shift) & 3u;
        }
        remainder = sf_shl2_or(remainder, bits);
        // The trial is (root << 2) | 1, up to 33 bits.
        let trial = vec2<u32>(root >> 30u, (root << 2u) | 1u);
        if (sf_ge64(remainder, trial)) {
            remainder = sf_sub64(remainder, trial);
            root = (root << 1u) | 1u;
        } else {
            root = root << 1u;
        }
    }
    if (remainder.x != 0u || remainder.y != 0u) { root = root | 1u; }
    // root · 2^(power / 2 - 18), with `sf_norm_round_pack` taking sig · 2^(exp - 156).
    return sf_norm_round_pack(0u, power / 2 - 18 + 156, root);
}

fn sf_ceil(a: u32) -> u32 {
    let e = sf_exp(a);
    if (e >= 150u) { return a; }
    if (e < 127u) {
        if ((a & 0x7fffffffu) == 0u) { return a; }
        if ((a >> 31u) != 0u) { return 0x80000000u; }
        return 0x3f800000u;
    }
    let mask = (1u << (150u - e)) - 1u;
    if ((a & mask) == 0u) { return a; }
    if ((a >> 31u) != 0u) { return a & ~mask; }
    return (a + mask + 1u) & ~mask;
}

fn sf_lt(a: u32, b: u32) -> bool {
    if (sf_is_nan(a) || sf_is_nan(b)) { return false; }
    let sa = (a >> 31u) != 0u;
    let sb = (b >> 31u) != 0u;
    if (sa != sb) { return sa && ((a | b) & 0x7fffffffu) != 0u; }
    return a != b && (sa != (a < b));
}

fn sf_le(a: u32, b: u32) -> bool {
    if (sf_is_nan(a) || sf_is_nan(b)) { return false; }
    let sa = (a >> 31u) != 0u;
    let sb = (b >> 31u) != 0u;
    if (sa != sb) { return sa || ((a | b) & 0x7fffffffu) == 0u; }
    return a == b || (sa != (a < b));
}

fn sf_gt(a: u32, b: u32) -> bool { return sf_lt(b, a); }
fn sf_ge(a: u32, b: u32) -> bool { return sf_le(b, a); }

fn sf_eq(a: u32, b: u32) -> bool {
    if (sf_is_nan(a) || sf_is_nan(b)) { return false; }
    return a == b || ((a | b) & 0x7fffffffu) == 0u;
}

fn sf_neg(a: u32) -> u32 { return a ^ SF_SIGN; }
fn sf_abs(a: u32) -> u32 { return a & 0x7fffffffu; }

// glam's `min` and `max`: `if a < b { a } else { b }`, and the same with `>`.
fn sf_min(a: u32, b: u32) -> u32 { return select(b, a, sf_lt(a, b)); }
fn sf_max(a: u32, b: u32) -> u32 { return select(b, a, sf_gt(a, b)); }

// Rust's `f32::max` and `f32::min`: a NaN gives the other.
fn sf_max_num(a: u32, b: u32) -> u32 {
    if (sf_is_nan(a)) { return b; }
    if (sf_is_nan(b)) { return a; }
    return select(b, a, sf_gt(a, b));
}

fn sf_min_num(a: u32, b: u32) -> u32 {
    if (sf_is_nan(a)) { return b; }
    if (sf_is_nan(b)) { return a; }
    return select(b, a, sf_lt(a, b));
}

// Rust's `as i32`: towards zero, saturating, NaN to zero.
fn sf_to_i32(a: u32) -> i32 {
    if (sf_is_nan(a)) { return 0; }
    let e = sf_exp(a);
    let negative = (a >> 31u) != 0u;
    if (e < 127u) { return 0; }
    if (e >= 158u) {
        if (negative) { return bitcast<i32>(0x80000000u); }
        return 2147483647;
    }
    let m = sf_frac(a) | 0x800000u;
    var v: u32;
    if (e >= 150u) { v = m << (e - 150u); } else { v = m >> (150u - e); }
    if (negative) { return -bitcast<i32>(v); }
    return bitcast<i32>(v);
}

// Rust's `as u32`: towards zero, saturating, negatives and NaN to zero.
fn sf_to_u32(a: u32) -> u32 {
    if (sf_is_nan(a) || (a >> 31u) != 0u) { return 0u; }
    let e = sf_exp(a);
    if (e < 127u) { return 0u; }
    if (e >= 159u) { return 0xffffffffu; }
    let m = sf_frac(a) | 0x800000u;
    if (e >= 150u) { return m << (e - 150u); }
    return m >> (150u - e);
}

fn sf_from_i32(i: i32) -> u32 {
    let bits = bitcast<u32>(i);
    let sign = bits >> 31u;
    if ((bits & 0x7fffffffu) == 0u) { return select(0u, 0xcf000000u, sign == 1u); }
    var magnitude = bits;
    if (sign == 1u) { magnitude = 0u - bits; }
    return sf_norm_round_pack(sign, 0x9c, magnitude);
}

fn sf_from_u32(u: u32) -> u32 {
    if (u == 0u) { return 0u; }
    if ((u & 0x80000000u) != 0u) { return sf_round_pack(0u, 0x9d, (u >> 1u) | (u & 1u)); }
    return sf_norm_round_pack(0u, 0x9c, u);
}

// Three at once, in glam's order.
fn sv_add(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(sf_add(a.x, b.x), sf_add(a.y, b.y), sf_add(a.z, b.z));
}

fn sv_sub(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(sf_sub(a.x, b.x), sf_sub(a.y, b.y), sf_sub(a.z, b.z));
}

fn sv_mul(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(sf_mul(a.x, b.x), sf_mul(a.y, b.y), sf_mul(a.z, b.z));
}

fn sv_scale(a: vec3<u32>, s: u32) -> vec3<u32> {
    return vec3<u32>(sf_mul(a.x, s), sf_mul(a.y, s), sf_mul(a.z, s));
}

fn sv_min(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(sf_min(a.x, b.x), sf_min(a.y, b.y), sf_min(a.z, b.z));
}

fn sv_max(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(sf_max(a.x, b.x), sf_max(a.y, b.y), sf_max(a.z, b.z));
}

// glam's `dot`: (x * x') + (y * y') + (z * z'), left to right.
fn sv_dot(a: vec3<u32>, b: vec3<u32>) -> u32 {
    return sf_add(sf_add(sf_mul(a.x, b.x), sf_mul(a.y, b.y)), sf_mul(a.z, b.z));
}

// glam's `cross`.
fn sv_cross(a: vec3<u32>, b: vec3<u32>) -> vec3<u32> {
    return vec3<u32>(
        sf_sub(sf_mul(a.y, b.z), sf_mul(b.y, a.z)),
        sf_sub(sf_mul(a.z, b.x), sf_mul(b.z, a.x)),
        sf_sub(sf_mul(a.x, b.y), sf_mul(b.x, a.y)),
    );
}
