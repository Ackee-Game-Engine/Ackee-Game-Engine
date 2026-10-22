//! Gameplay maths (Phase 37c): the engine's copy of the set both SDKs carry as `ackee::mathf`,
//! and what the graph's newer math nodes compute.
//!
//! Most functions are made only of additions, subtractions, multiplications, divisions,
//! square roots and `floor`, which IEEE 754 rounds the same way in every language, so the
//! Rust SDK, the C++ SDK and the graph VM give byte-identical results for the same input;
//! [`fingerprint`] hashes them and both SDKs' tests compare it. That includes [`exp`], written
//! here from those operations so that [`interp_to`] (and everything frame-rate independent
//! built on it) agrees across languages too.
//!
//! [`log`], [`log2`], [`angle`], [`rotate_around`], [`quat_from_euler`] and [`quat_to_euler`]
//! need logarithms, inverse cosines, sines or arctangents, which each language's maths library
//! rounds its own way. They are here so every caller uses the same formula, but the fingerprint
//! leaves them out: across languages they agree to within a few units in the last place, not
//! bit for bit.
//!
//! The graph's `FindLookAt` is not here at all: it is the VM's own look-at rotation (glam's,
//! with +Y up), the rotation the SDKs build from `look_at`-style helpers of their own, so it
//! too is outside the fingerprint and agrees with them to rounding, not to the bit.
//!
//! The operations are written one at a time, in the order the SDKs write them, so that no
//! compiler is tempted to fuse a multiply and an add. Vectors and rotations are arrays
//! (`[x, y, z]`, `[x, y, z, w]`), as the graph VM holds them.

/// -1, 0 or 1 (0 for NaN as well as for zeros).
pub fn sign(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// -1, 0 or 1.
pub fn sign_i32(x: i32) -> i32 {
    x.signum()
}

/// The part after the point, toward negative infinity: `frac(-0.25)` is 0.75.
pub fn frac(x: f32) -> f32 {
    x - x.floor()
}

/// `x` wrapped into `[min, max)`; `min` when the range is empty or reversed.
pub fn wrap(x: f32, min: f32, max: f32) -> f32 {
    let range = max - min;
    if range.is_nan() || range <= 0.0 {
        return min;
    }
    let offset = x - min;
    let turns = (offset / range).floor();
    let back = turns * range;
    let inside = offset - back;
    // Rounding can land exactly on `range`; that is `min` again.
    if inside >= range { min } else { min + inside }
}

/// Where `value` sits between `in_a` and `in_b`, carried to the same place between `out_a`
/// and `out_b`. An empty input range gives `out_a`.
pub fn map_range(value: f32, in_a: f32, in_b: f32, out_a: f32, out_b: f32) -> f32 {
    let span = in_b - in_a;
    if span == 0.0 {
        return out_a;
    }
    let t = (value - in_a) / span;
    let out_span = out_b - out_a;
    let scaled = out_span * t;
    out_a + scaled
}

/// [`map_range`] with the position held between the two ends.
pub fn map_range_clamped(value: f32, in_a: f32, in_b: f32, out_a: f32, out_b: f32) -> f32 {
    let span = in_b - in_a;
    if span == 0.0 {
        return out_a;
    }
    let t = clamp01((value - in_a) / span);
    let out_span = out_b - out_a;
    let scaled = out_span * t;
    out_a + scaled
}

/// Whether `value` lies between `min` and `max`, each end included or not.
pub fn in_range(value: f32, min: f32, max: f32, inclusive_min: bool, inclusive_max: bool) -> bool {
    let above = if inclusive_min {
        value >= min
    } else {
        value > min
    };
    let below = if inclusive_max {
        value <= max
    } else {
        value < max
    };
    above && below
}

/// Whether `a` and `b` are within `tolerance` of each other.
pub fn nearly_equal(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

fn clamp01(t: f32) -> f32 {
    if t > 0.0 {
        if t < 1.0 { t } else { 1.0 }
    } else {
        0.0
    }
}

/// 0 below `edge0`, 1 above `edge1`, and the smoothstep curve between. Equal edges give a
/// step at the edge.
pub fn smooth_step(edge0: f32, edge1: f32, x: f32) -> f32 {
    let span = edge1 - edge0;
    if span == 0.0 {
        return step(edge0, x);
    }
    let t = clamp01((x - edge0) / span);
    let twice = 2.0 * t;
    let rest = 3.0 - twice;
    let square = t * t;
    square * rest
}

/// 0 when `x` is below `edge`, 1 otherwise.
pub fn step(edge: f32, x: f32) -> f32 {
    if x < edge { 0.0 } else { 1.0 }
}

/// The logarithm of `x` to `base` (the platform's natural logarithm, so not fingerprinted).
pub fn log(x: f32, base: f32) -> f32 {
    x.ln() / base.ln()
}

/// The base-2 logarithm (the platform's, so not fingerprinted).
pub fn log2(x: f32) -> f32 {
    x.log2()
}

const LOG2_E: f32 = std::f32::consts::LOG2_E;
// ln 2 in two parts, so `k * LN2_HI` is exact for the `k` that occur.
const LN2_HI: f32 = 0.693_145_75;
const LN2_LO: f32 = 1.428_606_8e-6;

/// `e` to the power `x`, from additions and multiplications only (Cody-Waite range reduction
/// and a degree-7 polynomial), so it is the same in every language. Within 2 units in the last
/// place of the true value; 0 below -103, infinity above 88.7.
pub fn exp(x: f32) -> f32 {
    if x.is_nan() {
        return x;
    }
    if x > 88.72 {
        return f32::INFINITY;
    }
    if x < -103.0 {
        return 0.0;
    }
    let scaled = x * LOG2_E;
    let k = (scaled + 0.5).floor();
    let hi = k * LN2_HI;
    let lo = k * LN2_LO;
    let r = x - hi;
    let r = r - lo;
    // exp(r) for |r| <= ln(2)/2, by Horner from the 1/7! term down.
    let mut p = 1.0 / 5040.0;
    p *= r;
    p += 1.0 / 720.0;
    p *= r;
    p += 1.0 / 120.0;
    p *= r;
    p += 1.0 / 24.0;
    p *= r;
    p += 1.0 / 6.0;
    p *= r;
    p += 0.5;
    p *= r;
    p += 1.0;
    p *= r;
    p += 1.0;
    scale_by_power_of_two(p, k as i32)
}

/// `value * 2^k`, exact while the result is a normal number.
fn scale_by_power_of_two(value: f32, k: i32) -> f32 {
    let mut value = value;
    let mut k = k;
    while k > 127 {
        value *= f32::from_bits(254 << 23);
        k -= 127;
    }
    while k < -126 {
        value *= f32::from_bits(1 << 23);
        k += 126;
    }
    value * f32::from_bits(((k + 127) as u32) << 23)
}

/// How far toward its target a value moving at `speed` gets in `dt` seconds,
/// `1 - e^(-speed·dt)`. Ten steps of 0.1 s cover the same distance as one of 1 s, which is what makes
/// [`interp_to`] independent of the frame rate. A speed of 0 or less snaps (1); a step of 0 or
/// less stays (0).
pub fn interp_alpha(dt: f32, speed: f32) -> f32 {
    if speed.is_nan() || speed <= 0.0 {
        return 1.0;
    }
    if dt.is_nan() || dt <= 0.0 {
        return 0.0;
    }
    let rate = speed * dt;
    1.0 - exp(-rate)
}

/// `current` moved toward `target` for `dt` seconds at `speed`, independently of the frame
/// rate.
pub fn interp_to(current: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let alpha = interp_alpha(dt, speed);
    let gap = target - current;
    let step = gap * alpha;
    current + step
}

/// [`interp_to`] for a 2D vector, component by component.
pub fn interp_to_vec2(current: [f32; 2], target: [f32; 2], dt: f32, speed: f32) -> [f32; 2] {
    let alpha = interp_alpha(dt, speed);
    std::array::from_fn(|i| {
        let gap = target[i] - current[i];
        let step = gap * alpha;
        current[i] + step
    })
}

/// [`interp_to`] for a 3D vector, component by component.
pub fn interp_to_vec3(current: [f32; 3], target: [f32; 3], dt: f32, speed: f32) -> [f32; 3] {
    let alpha = interp_alpha(dt, speed);
    std::array::from_fn(|i| {
        let gap = target[i] - current[i];
        let step = gap * alpha;
        current[i] + step
    })
}

/// A rotation turned toward `target` for `dt` seconds at `speed`, independently of the frame
/// rate, along the shorter way round: a normalized blend of the two (nlerp), which needs no
/// inverse cosine and so agrees across languages.
pub fn interp_to_quat(current: [f32; 4], target: [f32; 4], dt: f32, speed: f32) -> [f32; 4] {
    let alpha = interp_alpha(dt, speed);
    let d = dot4(current, target);
    let target = if d < 0.0 { target.map(|c| -c) } else { target };
    let keep = 1.0 - alpha;
    let blended: [f32; 4] = std::array::from_fn(|i| {
        let a = current[i] * keep;
        let b = target[i] * alpha;
        a + b
    });
    normalize4(blended)
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let x = a[0] * b[0];
    let y = a[1] * b[1];
    let z = a[2] * b[2];
    x + y + z
}

fn dot4(a: [f32; 4], b: [f32; 4]) -> f32 {
    let x = a[0] * b[0];
    let y = a[1] * b[1];
    let z = a[2] * b[2];
    let w = a[3] * b[3];
    x + y + z + w
}

fn normalize4(q: [f32; 4]) -> [f32; 4] {
    let length = dot4(q, q).sqrt();
    if length.is_nan() || length <= 0.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / length;
    q.map(|c| c * inv)
}

fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    v.map(|c| c * s)
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `v` bounced off a surface with unit normal `normal`.
pub fn reflect(v: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let d = dot3(v, normal);
    let twice = 2.0 * d;
    sub3(v, scale3(normal, twice))
}

/// The part of `v` along `onto`; zero when `onto` is zero.
pub fn project(v: [f32; 3], onto: [f32; 3]) -> [f32; 3] {
    let length_squared = dot3(onto, onto);
    if length_squared.is_nan() || length_squared <= 0.0 {
        return [0.0; 3];
    }
    let d = dot3(v, onto);
    let t = d / length_squared;
    scale3(onto, t)
}

/// The part of `v` across the plane with normal `normal` (`v` minus its [`project`]ion).
pub fn project_on_plane(v: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    sub3(v, project(v, normal))
}

/// The angle between two vectors in radians, 0 when either is zero (the platform's inverse
/// cosine, so not fingerprinted).
pub fn angle(a: [f32; 3], b: [f32; 3]) -> f32 {
    let lengths = dot3(a, a) * dot3(b, b);
    if lengths.is_nan() || lengths <= 0.0 {
        return 0.0;
    }
    let cos = dot3(a, b) / lengths.sqrt();
    cos.clamp(-1.0, 1.0).acos()
}

/// `v` shortened to `max` when it is longer.
pub fn clamp_length3(v: [f32; 3], max: f32) -> [f32; 3] {
    let length = dot3(v, v).sqrt();
    if length > max && length > 0.0 {
        let s = max / length;
        scale3(v, s)
    } else {
        v
    }
}

/// `v` shortened to `max` when it is longer.
pub fn clamp_length2(v: [f32; 2], max: f32) -> [f32; 2] {
    let x = v[0] * v[0];
    let y = v[1] * v[1];
    let length = (x + y).sqrt();
    if length > max && length > 0.0 {
        let s = max / length;
        [v[0] * s, v[1] * s]
    } else {
        v
    }
}

/// `q` turning `v`, as the SDKs' `Quat::rotate` writes it.
pub fn rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let axis = [q[0], q[1], q[2]];
    let t = scale3(cross3(axis, v), 2.0);
    let along = scale3(t, q[3]);
    let turned = add3(v, along);
    add3(turned, cross3(axis, t))
}

/// The rotation of `angle` radians about `axis` (identity for a zero axis).
fn axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let length = dot3(axis, axis).sqrt();
    if length.is_nan() || length <= 0.0 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let inv = 1.0 / length;
    let half = angle * 0.5;
    let s = half.sin();
    [
        axis[0] * inv * s,
        axis[1] * inv * s,
        axis[2] * inv * s,
        half.cos(),
    ]
}

/// `point` turned `angle` radians about `axis` through `pivot` (the platform's sine and
/// cosine, so not fingerprinted).
pub fn rotate_around(point: [f32; 3], pivot: [f32; 3], axis: [f32; 3], angle: f32) -> [f32; 3] {
    let q = axis_angle(axis, angle);
    add3(pivot, rotate(q, sub3(point, pivot)))
}

/// Which way -Z (the engine's forward) points after `q`.
pub fn forward(q: [f32; 4]) -> [f32; 3] {
    rotate(q, [0.0, 0.0, -1.0])
}

/// Which way +X points after `q`.
pub fn right(q: [f32; 4]) -> [f32; 3] {
    rotate(q, [1.0, 0.0, 0.0])
}

/// Which way +Y points after `q`.
pub fn up(q: [f32; 4]) -> [f32; 3] {
    rotate(q, [0.0, 1.0, 0.0])
}

fn mul_quat(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}

/// The rotation from `[pitch, yaw, roll]` in radians: roll about Z, then pitch about X, then
/// yaw about Y (glam's `EulerRot::YXZ`), the order a camera or a character turns in.
pub fn quat_from_euler(euler: [f32; 3]) -> [f32; 4] {
    let [pitch, yaw, roll] = euler;
    let yaw_q = axis_angle([0.0, 1.0, 0.0], yaw);
    let pitch_q = axis_angle([1.0, 0.0, 0.0], pitch);
    let roll_q = axis_angle([0.0, 0.0, 1.0], roll);
    mul_quat(mul_quat(yaw_q, pitch_q), roll_q)
}

/// `[pitch, yaw, roll]` in radians for a rotation, inverting [`quat_from_euler`] (pitch in
/// `[-pi/2, pi/2]`).
pub fn quat_to_euler(q: [f32; 4]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let sin_pitch = 2.0 * (w * x - y * z);
    let pitch = sin_pitch.clamp(-1.0, 1.0).asin();
    let yaw = (2.0 * (w * y + x * z)).atan2(1.0 - 2.0 * (x * x + y * y));
    let roll = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (x * x + z * z));
    [pitch, yaw, roll]
}

/// A random stream a caller owns: SplitMix64 over a 64-bit state, so a graph's or component's
/// draws never shift anyone else's, and the same seed gives the same draws in every language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Stream {
    pub state: u64,
}

impl Stream {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// In `[0, 1)`, with 24 bits.
    pub fn unit(&mut self) -> f32 {
        let bits = (self.next_u64() >> 40) as u32;
        bits as f32 * (1.0 / 16_777_216.0)
    }

    /// In `[min, max]`, either order. (The remainder of a 64-bit draw: biased by less than
    /// 2^-32 for any range an `i32` holds.)
    pub fn int_in_range(&mut self, min: i32, max: i32) -> i32 {
        let (low, high) = if min <= max { (min, max) } else { (max, min) };
        let span = (i64::from(high) - i64::from(low) + 1) as u64;
        let offset = self.next_u64() % span;
        (i64::from(low) + offset as i64) as i32
    }

    /// In `[min, max)`.
    pub fn float_in_range(&mut self, min: f32, max: f32) -> f32 {
        let t = self.unit();
        let span = max - min;
        let step = span * t;
        min + step
    }

    pub fn bool(&mut self) -> bool {
        self.next_u64() >> 63 == 1
    }

    /// A direction spread evenly over the sphere: points drawn in the cube until one falls
    /// inside the ball, then normalized.
    pub fn unit_vector(&mut self) -> [f32; 3] {
        loop {
            let p: [f32; 3] = std::array::from_fn(|_| self.float_in_range(-1.0, 1.0));
            let length_squared = dot3(p, p);
            if length_squared > 1.0e-6 && length_squared <= 1.0 {
                let inv = 1.0 / length_squared.sqrt();
                return scale3(p, inv);
            }
        }
    }

    /// A point in the box between two corners.
    pub fn point_in_box(&mut self, min: [f32; 3], max: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.float_in_range(min[i], max[i]))
    }
}

/// FNV-1a over the bits of every fingerprinted function at a spread of inputs: what the SDKs'
/// tests and the graph VM compare across languages.
pub fn fingerprint() -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    let mut feed = |value: f32| {
        for byte in value.to_bits().to_le_bytes() {
            hash ^= u32::from(byte);
            hash = hash.wrapping_mul(0x0100_0193);
        }
    };
    const XS: [f32; 9] = [-7.25, -1.0, -0.333_333_34, 0.0, 0.1, 0.5, 1.0, 2.75, 100.0];
    for &x in &XS {
        feed(sign(x));
        feed(sign_i32(x as i32) as f32);
        feed(frac(x));
        feed(wrap(x, -1.5, 2.25));
        feed(map_range(x, -2.0, 3.0, 10.0, -10.0));
        feed(map_range_clamped(x, -2.0, 3.0, 10.0, -10.0));
        feed(f32::from(u8::from(in_range(x, -1.0, 1.0, true, false))));
        feed(f32::from(u8::from(nearly_equal(x, 0.1, 1.0e-3))));
        feed(smooth_step(-1.0, 2.0, x));
        feed(step(0.5, x));
        feed(exp(x));
        feed(interp_alpha(x, 3.0));
        feed(interp_to(x, 4.0, 1.0 / 60.0, 5.0));
        let v = [x, 1.0 - x, 0.5 * x];
        let n = [0.0, 1.0, 0.0];
        for c in interp_to_vec2([v[0], v[1]], [3.0, -2.0], 0.1, 2.0) {
            feed(c);
        }
        for c in interp_to_vec3(v, [3.0, -2.0, 1.0], 0.1, 2.0) {
            feed(c);
        }
        for c in reflect(v, n)
            .into_iter()
            .chain(project(v, [1.0, 2.0, 2.0]))
            .chain(project_on_plane(v, [1.0, 2.0, 2.0]))
            .chain(clamp_length3(v, 1.5))
            .chain(clamp_length2([v[0], v[1]], 1.5))
        {
            feed(c);
        }
        let q = normalize4([x, 0.25, -0.5, 1.0]);
        for c in interp_to_quat([0.0, 0.0, 0.0, 1.0], q, 0.05, 4.0)
            .into_iter()
            .chain(forward(q))
            .chain(right(q))
            .chain(up(q))
        {
            feed(c);
        }
    }
    for x in [-200.0, -103.5, -87.5, -20.0, 20.0, 88.0, 89.0] {
        feed(exp(x));
    }
    let mut stream = Stream::new(0xACE);
    for _ in 0..16 {
        feed(stream.int_in_range(-5, 12) as f32);
        feed(stream.float_in_range(-2.0, 3.0));
        feed(f32::from(u8::from(stream.bool())));
        for c in stream
            .unit_vector()
            .into_iter()
            .chain(stream.point_in_box([-1.0, 0.0, 2.0], [1.0, 4.0, 3.0]))
        {
            feed(c);
        }
    }
    hash
}

/// [`fingerprint`]'s value, pinned: the SDKs check theirs against it.
pub const MATHF_FINGERPRINT: u32 = 0x6ab8_bbaf;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_is_pinned() {
        assert_eq!(fingerprint(), MATHF_FINGERPRINT, "{:#010x}", fingerprint());
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "Miri gives the platform's exp a deliberate error, so there is no exact value to compare"
    )]
    fn exp_is_within_two_ulps_of_the_platforms() {
        let mut x = -100.0f32;
        while x < 88.0 {
            let ours = exp(x);
            let theirs = x.exp();
            let ulps = (ours.to_bits() as i64 - theirs.to_bits() as i64).abs();
            assert!(ulps <= 2, "exp({x}) = {ours}, not {theirs} ({ulps} ulps)");
            x += 0.173;
        }
        assert_eq!(exp(0.0), 1.0);
        assert_eq!(exp(f32::NEG_INFINITY), 0.0);
        assert!(exp(f32::NAN).is_nan());
    }

    #[test]
    fn interpolation_does_not_depend_on_the_frame_rate() {
        let mut at_10 = 0.0;
        for _ in 0..10 {
            at_10 = interp_to(at_10, 1.0, 0.1, 2.0);
        }
        let at_1 = interp_to(0.0, 1.0, 1.0, 2.0);
        assert!((at_10 - at_1).abs() < 1.0e-5, "{at_10} vs {at_1}");
        assert_eq!(interp_to(0.0, 5.0, 0.1, 0.0), 5.0, "no speed snaps");
        assert_eq!(interp_to(2.0, 5.0, 0.0, 3.0), 2.0, "no time stays");
    }

    #[test]
    fn scalars_vectors_and_rotations() {
        assert_eq!(frac(-0.25), 0.75);
        assert_eq!(wrap(370.0, 0.0, 360.0), 10.0);
        assert_eq!(wrap(-10.0, 0.0, 360.0), 350.0);
        assert_eq!(wrap(5.0, 1.0, 1.0), 1.0);
        assert_eq!(map_range(5.0, 0.0, 10.0, 100.0, 200.0), 150.0);
        assert_eq!(map_range_clamped(20.0, 0.0, 10.0, 100.0, 200.0), 200.0);
        assert!(in_range(1.0, 0.0, 1.0, true, true) && !in_range(1.0, 0.0, 1.0, true, false));
        assert_eq!(smooth_step(0.0, 1.0, 0.5), 0.5);
        assert_eq!(reflect([1.0, -1.0, 0.0], [0.0, 1.0, 0.0]), [1.0, 1.0, 0.0]);
        assert_eq!(project([3.0, 4.0, 0.0], [2.0, 0.0, 0.0]), [3.0, 0.0, 0.0]);
        assert_eq!(
            project_on_plane([3.0, 4.0, 0.0], [0.0, 1.0, 0.0]),
            [3.0, 0.0, 0.0]
        );
        assert_eq!(clamp_length3([3.0, 4.0, 0.0], 1.0), [0.6, 0.8, 0.0]);
        assert!(
            (angle([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]) - std::f32::consts::FRAC_PI_2).abs() < 1e-6
        );
        let turned = rotate_around(
            [2.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            std::f32::consts::PI,
        );
        assert!(
            (turned[0] - 0.0).abs() < 1e-6 && turned[2].abs() < 1e-6,
            "{turned:?}"
        );

        // Euler angles match glam's YXZ, and come back out.
        let euler = [0.3, -1.1, 0.7];
        let ours = quat_from_euler(euler);
        let glam = glam::Quat::from_euler(glam::EulerRot::YXZ, euler[1], euler[0], euler[2]);
        for (a, b) in ours.iter().zip(glam.to_array()) {
            assert!((a - b).abs() < 1e-6, "{ours:?} vs {glam:?}");
        }
        for (a, b) in quat_to_euler(ours).iter().zip(euler) {
            assert!((a - b).abs() < 1e-5);
        }
        let q = glam::Quat::from_rotation_y(0.8);
        let f = forward(q.to_array());
        let expected = q * glam::Vec3::NEG_Z;
        assert!((glam::Vec3::from_array(f) - expected).length() < 1e-6);
    }

    #[test]
    fn streams_follow_their_seed() {
        let mut a = Stream::new(9);
        let mut b = Stream::new(9);
        let draws: Vec<i32> = (0..100).map(|_| a.int_in_range(3, -3)).collect();
        assert!(draws.iter().all(|d| (-3..=3).contains(d)));
        assert!(draws.contains(&-3) && draws.contains(&3));
        assert_eq!(
            draws,
            (0..100).map(|_| b.int_in_range(-3, 3)).collect::<Vec<_>>()
        );
        let v = a.unit_vector();
        assert!((dot3(v, v) - 1.0).abs() < 1e-6);
        let p = a.point_in_box([0.0, 1.0, 2.0], [1.0, 2.0, 3.0]);
        assert!(
            p.iter()
                .zip([0.0, 1.0, 2.0])
                .all(|(c, lo)| *c >= lo && *c < lo + 1.0)
        );
        // The whole range of an i32 doesn't overflow.
        let mut wide = Stream::new(1);
        let _ = (0..100)
            .map(|_| wide.int_in_range(i32::MIN, i32::MAX))
            .count();
        assert_eq!(Stream::new(4).int_in_range(7, 7), 7);
    }
}
