//! `SOFT_F32` against the CPU's `f32`, bit for bit: every operation on every pair of a list of
//! awkward values (zeros, subnormals, the largest finite, infinities, values a rounding apart)
//! and on half a million pairs of random bits and of random everyday values. Skipped with a
//! message where there is no device, unless `ACKEE_REQUIRE_GPU=1`.

use ackee_gpu_jobs::*;

/// What the kernel computes for each pair, in this order.
const OPERATIONS: [&str; 18] = [
    "add", "sub", "mul", "div", "floor", "ceil", "to_i32", "to_u32", "from_i32", "from_u32", "lt",
    "le", "eq", "min", "max_num", "dot", "sqrt", "round",
];

fn kernel() -> String {
    format!(
        "{KERNEL_PRELUDE}{SOFT_F32}
@group(0) @binding(1) var<storage, read> pairs: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> out: array<u32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let i = slice.offset + id.x;
    if (i >= slice.count) {{ return; }}
    let a = pairs[i].x;
    let b = pairs[i].y;
    let o = 18u * i;
    out[o] = sf_add(a, b);
    out[o + 1u] = sf_sub(a, b);
    out[o + 2u] = sf_mul(a, b);
    out[o + 3u] = sf_div(a, b);
    out[o + 4u] = sf_floor(a);
    out[o + 5u] = sf_ceil(a);
    out[o + 6u] = bitcast<u32>(sf_to_i32(a));
    out[o + 7u] = sf_to_u32(a);
    out[o + 8u] = sf_from_i32(bitcast<i32>(a));
    out[o + 9u] = sf_from_u32(a);
    out[o + 10u] = select(0u, 1u, sf_lt(a, b));
    out[o + 11u] = select(0u, 1u, sf_le(a, b));
    out[o + 12u] = select(0u, 1u, sf_eq(a, b));
    out[o + 13u] = sf_min(a, b);
    out[o + 14u] = sf_max_num(a, b);
    out[o + 15u] = sv_dot(vec3<u32>(a, b, a), vec3<u32>(b, a, 0x3f800000u));
    out[o + 16u] = sf_sqrt(a);
    out[o + 17u] = sf_round(a);
}}"
    )
}

/// The CPU's answers, in the kernel's order.
fn cpu(a: u32, b: u32) -> [u32; 18] {
    let (x, y) = (f32::from_bits(a), f32::from_bits(b));
    let glam_min = if x < y { x } else { y };
    let dot = glam::Vec3::new(x, y, x).dot(glam::Vec3::new(y, x, 1.0));
    [
        (x + y).to_bits(),
        (x - y).to_bits(),
        (x * y).to_bits(),
        (x / y).to_bits(),
        x.floor().to_bits(),
        x.ceil().to_bits(),
        (x as i32) as u32,
        x as u32,
        (a as i32 as f32).to_bits(),
        (a as f32).to_bits(),
        u32::from(x < y),
        u32::from(x <= y),
        u32::from(x == y),
        glam_min.to_bits(),
        x.max(y).to_bits(),
        dot.to_bits(),
        x.sqrt().to_bits(),
        x.round().to_bits(),
    ]
}

/// Whether the GPU's answer is the CPU's: the same bits, or both NaN (a NaN's payload is not
/// promised), or -- for `max_num` of two zeros, which Rust leaves to the platform -- a zero.
fn agrees(operation: usize, gpu: u32, cpu: u32) -> bool {
    let float_result = !matches!(operation, 6 | 7 | 10 | 11 | 12);
    if gpu == cpu {
        return true;
    }
    if float_result && f32::from_bits(gpu).is_nan() && f32::from_bits(cpu).is_nan() {
        return true;
    }
    OPERATIONS[operation] == "max_num" && (gpu | cpu) & 0x7fff_ffff == 0
}

fn awkward() -> Vec<u32> {
    let mut values = vec![
        0.0f32.to_bits(),
        (-0.0f32).to_bits(),
        1.0f32.to_bits(),
        (-1.0f32).to_bits(),
        0.5f32.to_bits(),
        1.5f32.to_bits(),
        (-1.5f32).to_bits(),
        2.5f32.to_bits(),
        (-2.5f32).to_bits(),
        3.0f32.to_bits(),
        0.1f32.to_bits(),
        1e-3f32.to_bits(),
        (1.0f32 / 3.0).to_bits(),
        f32::MIN_POSITIVE.to_bits(),
        (-f32::MIN_POSITIVE).to_bits(),
        1,
        2,
        0x007f_ffff,
        0x8000_0001,
        0x0040_0000,
        f32::MAX.to_bits(),
        f32::MIN.to_bits(),
        f32::INFINITY.to_bits(),
        f32::NEG_INFINITY.to_bits(),
        f32::NAN.to_bits(),
        16_777_216.0f32.to_bits(),
        16_777_217.0f32.to_bits(),
        8_388_607.5f32.to_bits(),
        2_147_483_648.0f32.to_bits(),
        (-2_147_483_648.0f32).to_bits(),
        4_294_967_296.0f32.to_bits(),
        4_294_967_040.0f32.to_bits(),
        1e30f32.to_bits(),
        1e-30f32.to_bits(),
        0xffff_ffff,
        0x7fff_ffff,
        0x8000_0000 | 12345,
        123_456_789,
    ];
    // A rounding either side of some of them.
    for v in values.clone() {
        if !f32::from_bits(v).is_nan() && v & 0x7fff_ffff != 0x7f80_0000 {
            values.push(v.wrapping_add(1));
            values.push(v.wrapping_sub(1));
        }
    }
    values
}

#[test]
fn every_operation_is_the_cpus_to_the_bit() {
    let Some(mut jobs) = GpuJobs::for_tests() else {
        return;
    };
    let awkward = awkward();
    let mut pairs: Vec<[u32; 2]> = Vec::new();
    for &a in &awkward {
        for &b in &awkward {
            pairs.push([a, b]);
        }
    }
    // Random bits, and random everyday values: a few metres to a few kilometres, of both
    // signs, and values close to each other, where subtraction cancels.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..250_000 {
        let r = next();
        pairs.push([r as u32, (r >> 32) as u32]);
    }
    for _ in 0..250_000 {
        let r = next();
        let a = ((r & 0xffff_ffff) as f32 / 4_294_967_296.0 - 0.5) * 4000.0;
        let b = match (r >> 62) & 3 {
            0 => a + ((r >> 32) as u16 as f32 - 32768.0) * 1e-4,
            1 => (((r >> 32) as u32) as f32 / 4_294_967_296.0) * 0.3 + 1e-3,
            _ => (((r >> 32) as u32) as f32 / 4_294_967_296.0 - 0.5) * 4000.0,
        };
        pairs.push([a.to_bits(), b.to_bits()]);
    }
    let count = pairs.len() as u32;
    let out = jobs
        .run_kernel(
            "soft f32",
            &kernel(),
            count,
            &[
                Binding::Read(bytemuck::cast_slice(&pairs)),
                Binding::Output(u64::from(count) * 18 * 4),
            ],
        )
        .unwrap();
    let gpu: &[u32] = bytemuck::cast_slice(&out[0]);
    let mut failures = Vec::new();
    for (i, &[a, b]) in pairs.iter().enumerate() {
        let expected = cpu(a, b);
        for (operation, &want) in expected.iter().enumerate() {
            let got = gpu[18 * i + operation];
            if !agrees(operation, got, want) {
                failures.push(format!(
                    "{}({:e} [{a:#010x}], {:e} [{b:#010x}]): GPU {got:#010x}, CPU {want:#010x}",
                    OPERATIONS[operation],
                    f32::from_bits(a),
                    f32::from_bits(b)
                ));
            }
        }
    }
    eprintln!(
        "{} pairs, {} operations each, on {}: {} differ",
        pairs.len(),
        OPERATIONS.len(),
        jobs.adapter_name(),
        failures.len()
    );
    assert!(
        failures.is_empty(),
        "{} differ, the first: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}
