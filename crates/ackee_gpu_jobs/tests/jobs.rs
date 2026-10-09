//! Phase 57a: one framework for GPU tool jobs. These run on a software adapter too
//! (`GpuJobs::new_allowing_software`), and are skipped with a message where there is no device.

use ackee_gpu_jobs::*;

fn device() -> Option<GpuJobs> {
    match GpuJobs::new_allowing_software() {
        Ok(jobs) => Some(jobs),
        Err(error) => {
            eprintln!("skipping: {error}");
            None
        }
    }
}

/// A kernel that writes a hash of each item's index: integer, so any split gives the same
/// bytes.
fn hashes() -> String {
    format!(
        "{KERNEL_PRELUDE}
@group(0) @binding(1) var<storage, read_write> out: array<u32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let i = slice.offset + id.x;
    if (i >= slice.count) {{ return; }}
    var x = i * 747796405u + 2891336453u;
    x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    out[i] = (x >> 22u) ^ x;
}}"
    )
}

fn cpu_hashes(count: u32) -> Vec<u8> {
    (0..count)
        .flat_map(|i| {
            let mut x = i.wrapping_mul(747796405).wrapping_add(2891336453);
            x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277803737);
            ((x >> 22) ^ x).to_le_bytes()
        })
        .collect()
}

#[test]
fn a_job_split_across_many_dispatches_equals_one_dispatch() {
    let Some(mut jobs) = device() else { return };
    let count = 10_000;
    let one = jobs
        .run_kernel(
            "hashes",
            &hashes(),
            count,
            &[Binding::Output(u64::from(count) * 4)],
        )
        .unwrap();
    jobs.split_finely(97);
    let many = jobs
        .run_kernel(
            "hashes",
            &hashes(),
            count,
            &[Binding::Output(u64::from(count) * 4)],
        )
        .unwrap();
    assert_eq!(one, many);
    // And both are the CPU's, to the byte.
    assert_eq!(one[0], cpu_hashes(count));
}

#[test]
fn a_device_lost_mid_job_falls_back_to_the_cpu_and_finishes() {
    let Some(mut jobs) = device() else { return };
    let task = Task {
        name: "hashes",
        equivalence: Equivalence::Identical,
        compare: &|a: &Vec<u8>, b: &Vec<u8>| identical(a, b),
    };
    jobs.lose_device_for_test();
    let (bytes, ran) = run_on(
        &mut jobs,
        false,
        &task,
        |jobs| {
            jobs.run_kernel("hashes", &hashes(), 256, &[Binding::Output(1024)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(256),
    )
    .unwrap();
    assert_eq!(bytes, cpu_hashes(256), "the CPU finished it");
    match ran {
        Ran::Cpu {
            reason: Some(reason),
        } => assert!(reason.contains("lost"), "{reason}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn verify_fails_on_a_deliberately_broken_shader() {
    let Some(mut jobs) = device() else { return };
    let task = Task {
        name: "hashes",
        equivalence: Equivalence::Identical,
        compare: &|a: &Vec<u8>, b: &Vec<u8>| identical(a, b),
    };
    // Off by one in every item: it builds, runs and is wrong.
    let broken = hashes().replace(
        "out[i] = (x >> 22u) ^ x;",
        "out[i] = ((x >> 22u) ^ x) + 1u;",
    );
    let result = run_on(
        &mut jobs,
        true,
        &task,
        |jobs| {
            jobs.run_kernel("broken", &broken, 256, &[Binding::Output(1024)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(256),
    );
    let error = result.unwrap_err();
    assert!(
        error.contains("not the CPU's") && error.contains("byte 0"),
        "{error}"
    );
    // And the right one passes.
    let (bytes, ran) = run_on(
        &mut jobs,
        true,
        &task,
        |jobs| {
            jobs.run_kernel("hashes", &hashes(), 256, &[Binding::Output(1024)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(256),
    )
    .unwrap();
    assert!(ran.on_gpu());
    assert_eq!(bytes, cpu_hashes(256));
    // A shader that does not build is the CPU's job, with why.
    let (_, ran) = run_on(
        &mut jobs,
        false,
        &task,
        |jobs| {
            jobs.run_kernel("nonsense", "fn main( {", 4, &[Binding::Output(16)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(4),
    )
    .unwrap();
    assert!(matches!(ran, Ran::Cpu { reason: Some(ref r) } if r.contains("does not build")));
}

#[test]
fn tool_devices_parse() {
    assert_eq!(ToolDevice::parse("gpu"), Ok(ToolDevice::Gpu));
    assert_eq!(ToolDevice::default(), ToolDevice::Auto);
    assert!(ToolDevice::parse("tpu").is_err());
}
