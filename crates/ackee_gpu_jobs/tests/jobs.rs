//! Phase 57a: one framework for GPU tool jobs. These run on a software adapter too
//! (`GpuJobs::for_tests`), and are skipped with a message where there is no device, unless
//! `ACKEE_REQUIRE_GPU=1`, which makes a missing device a failure.

use ackee_gpu_jobs::*;

fn device() -> Option<GpuJobs> {
    GpuJobs::for_tests()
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

fn cpu_hash(i: u32) -> u32 {
    let mut x = i.wrapping_mul(747796405).wrapping_add(2891336453);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277803737);
    (x >> 22) ^ x
}

fn cpu_hashes(count: u32) -> Vec<u8> {
    (0..count).flat_map(|i| cpu_hash(i).to_le_bytes()).collect()
}

fn hash_task() -> Task<'static, Vec<u8>> {
    Task {
        name: "hashes",
        equivalence: Equivalence::Identical,
        compare: &|a: &Vec<u8>, b: &Vec<u8>| identical(a, b),
    }
}

#[test]
fn a_job_split_across_many_dispatches_equals_one_dispatch() {
    let Some(mut jobs) = device() else { return };
    let count = 10_000;
    jobs.split_finely(MAX_DISPATCH_ITEMS);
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
    assert!(jobs.last_job().unwrap().dispatches >= count.div_ceil(97));
    assert_eq!(one, many);
    // And both are the CPU's, to the byte.
    assert_eq!(one[0], cpu_hashes(count));
}

/// More items than one dispatch may have workgroups for (65,535 a dimension): the job is
/// split rather than failing validation, and is still the CPU's to the byte.
#[test]
fn a_job_larger_than_one_dispatch_can_hold_is_split() {
    let Some(mut jobs) = device() else { return };
    let count = MAX_DISPATCH_ITEMS + 4321;
    let out = jobs
        .run_kernel(
            "hashes",
            &hashes(),
            count,
            &[Binding::Output(u64::from(count) * 4)],
        )
        .unwrap();
    let stats = jobs.last_job().unwrap();
    assert!(stats.dispatches >= 2, "{stats:?}");
    assert!(
        stats
            .dispatch_items
            .iter()
            .all(|&items| items <= MAX_DISPATCH_ITEMS)
    );
    let words: &[u32] = bytemuck::cast_slice(&out[0]);
    for i in [0, 1, MAX_DISPATCH_ITEMS - 1, MAX_DISPATCH_ITEMS, count - 1] {
        assert_eq!(words[i as usize], cpu_hash(i), "item {i}");
    }
}

/// The device is destroyed while the job's work is in flight -- after a dispatch has been
/// submitted, before it is waited for and its result mapped -- and the task finishes on the
/// CPU with the reason.
#[test]
fn a_device_lost_mid_job_falls_back_to_the_cpu_and_finishes() {
    for (dispatches, lose_after) in [(1u32, 1u64), (16, 3)] {
        let Some(mut jobs) = device() else { return };
        let count = 1024;
        jobs.split_finely(count / dispatches);
        jobs.lose_device_mid_job_for_test(lose_after);
        let (bytes, ran) = run_on(
            &mut jobs,
            false,
            &hash_task(),
            |jobs| {
                jobs.run_kernel(
                    "hashes",
                    &hashes(),
                    count,
                    &[Binding::Output(u64::from(count) * 4)],
                )
                .map(|mut out| out.remove(0))
            },
            || cpu_hashes(count),
        )
        .unwrap();
        assert_eq!(bytes, cpu_hashes(count), "the CPU finished it");
        match ran {
            Ran::Cpu {
                reason: Some(reason),
            } => assert!(reason.contains("lost"), "{reason}"),
            other => panic!("{other:?}"),
        }
        assert!(jobs.is_lost());
        // The next job on the lost device goes straight to the CPU too.
        let (_, ran) = run_on(
            &mut jobs,
            false,
            &hash_task(),
            |jobs| {
                jobs.run_kernel("hashes", &hashes(), 4, &[Binding::Output(16)])
                    .map(|mut out| out.remove(0))
            },
            || cpu_hashes(4),
        )
        .unwrap();
        assert!(matches!(ran, Ran::Cpu { reason: Some(ref r) } if r.contains("lost")));
    }
}

#[test]
fn verify_fails_on_a_deliberately_broken_shader() {
    let Some(mut jobs) = device() else { return };
    let task = hash_task();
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

/// `--verify` whose GPU half never ran compared nothing, and says so as a failure rather
/// than passing: a shader that won't build, a device lost, no device at all.
#[test]
fn verify_fails_when_the_gpu_did_not_run() {
    let task = hash_task();
    // No device at all: the GPU half is an error before it starts.
    let error = run_on_nothing(&task);
    assert!(error.contains("compared nothing"), "{error}");
    let Some(mut jobs) = device() else { return };
    let error = run_on(
        &mut jobs,
        true,
        &task,
        |jobs| {
            jobs.run_kernel("nonsense", "fn main( {", 4, &[Binding::Output(16)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(4),
    )
    .unwrap_err();
    assert!(
        error.contains("compared nothing") && error.contains("does not build"),
        "{error}"
    );
    jobs.lose_device_mid_job_for_test(1);
    let error = run_on(
        &mut jobs,
        true,
        &task,
        |jobs| {
            jobs.run_kernel("hashes", &hashes(), 256, &[Binding::Output(1024)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(256),
    )
    .unwrap_err();
    assert!(
        error.contains("compared nothing") && error.contains("lost"),
        "{error}"
    );
}

fn run_on_nothing(task: &Task<'_, Vec<u8>>) -> String {
    // `run_on`'s fallback path with a GPU half that could not start, as `run` takes it when
    // `GpuJobs::shared` has no device.
    let Some(mut jobs) = device() else {
        return "compared nothing (no device here to stand in)".to_owned();
    };
    run_on(
        &mut jobs,
        true,
        task,
        |_| Err("no GPU of the Full tier".to_owned()),
        || cpu_hashes(4),
    )
    .unwrap_err()
}

/// A job whose buffer is larger than the device can bind is turned away before anything is
/// made -- not a validation panic -- and its task finishes on the CPU with the reason.
#[test]
fn a_job_larger_than_the_device_falls_back_with_the_reason() {
    let Some(mut jobs) = device() else { return };
    let too_large = jobs.largest_storage_buffer() + 4;
    let (bytes, ran) = run_on(
        &mut jobs,
        false,
        &hash_task(),
        |jobs| {
            jobs.run_kernel("hashes", &hashes(), 256, &[Binding::Output(too_large)])
                .map(|mut out| out.remove(0))
        },
        || cpu_hashes(256),
    )
    .unwrap();
    assert_eq!(bytes, cpu_hashes(256));
    match ran {
        Ran::Cpu {
            reason: Some(reason),
        } => assert!(reason.contains("largest"), "{reason}"),
        other => panic!("{other:?}"),
    }
    // The device is still good for the next job.
    assert!(!jobs.is_lost());
    let out = jobs
        .run_kernel("hashes", &hashes(), 256, &[Binding::Output(1024)])
        .unwrap();
    assert_eq!(out[0], cpu_hashes(256));
}

/// A kernel heavy enough per item to take a while: `rounds` of an integer hash.
fn heavy() -> String {
    format!(
        "{KERNEL_PRELUDE}
struct Params {{ rounds: u32, p0: u32, p1: u32, p2: u32 }}
@group(0) @binding(1) var<uniform> p: Params;
@group(0) @binding(2) var<storage, read_write> out: array<u32>;
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {{
    let i = slice.offset + id.x;
    if (i >= slice.count) {{ return; }}
    var x = i;
    for (var r = 0u; r < p.rounds; r++) {{
        x = x * 747796405u + 2891336453u;
        x = ((x >> ((x >> 28u) + 4u)) ^ x) * 277803737u;
    }}
    out[i] = x;
}}"
    )
}

fn cpu_heavy(i: u32, rounds: u32) -> u32 {
    let mut x = i;
    for _ in 0..rounds {
        x = x.wrapping_mul(747796405).wrapping_add(2891336453);
        x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277803737);
    }
    x
}

/// Dispatches are sized by time: each after the first covers what the last one's rate says
/// takes the target time, so a job that would run for seconds in one dispatch runs in many,
/// none near a driver's timeout.
#[test]
fn a_slow_job_is_split_by_time() {
    let Some(mut jobs) = device() else { return };
    let run = |jobs: &mut GpuJobs, count: u32, rounds: u32| {
        let params = [rounds, 0, 0, 0];
        jobs.run_kernel(
            "heavy",
            &heavy(),
            count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Output(u64::from(count) * 4),
            ],
        )
        .unwrap()
    };
    // Calibrate: how fast the kernel runs on this device once it is built and warm, and so
    // how many rounds an item make a job of a million items about a second and a half; then
    // more rounds until it does take that long (other tests may share the GPU meanwhile).
    let count = 1 << 20;
    let probe = 64;
    run(&mut jobs, FIRST_DISPATCH_ITEMS, probe);
    run(&mut jobs, count, probe);
    let ms: f32 = jobs.last_job().unwrap().dispatch_ms.iter().sum();
    let mut rounds = ((1500.0 / ms.max(0.05)) * probe as f32).clamp(probe as f32, 1e6) as u32;
    let (out, stats) = loop {
        // A kernel the device has not timed yet starts small.
        jobs.set_dispatch_target_ms(TARGET_DISPATCH_MS);
        let out = run(&mut jobs, count, rounds);
        let stats = jobs.last_job().unwrap().clone();
        eprintln!(
            "{} items of {} rounds in {} dispatches, the longest {:.1} ms, {:.0} ms in all",
            count, rounds, stats.dispatches, stats.longest_dispatch_ms, stats.total_ms
        );
        if stats.total_ms >= 6.0 * TARGET_DISPATCH_MS || rounds >= 1 << 22 {
            break (out, stats);
        }
        rounds *= 2;
    };
    assert!(
        stats.dispatches >= 4,
        "a job of over half a second at a 100 ms target is split: {stats:?}"
    );
    // Each dispatch after the first is sized from the rate the one before it ran at.
    for d in 1..stats.dispatch_items.len() - 1 {
        let rate = stats.dispatch_items[d - 1] as f32 / stats.dispatch_ms[d - 1].max(0.001);
        let expected = (rate * TARGET_DISPATCH_MS)
            .min(stats.dispatch_items[d - 1] as f32 * DISPATCH_GROWTH as f32)
            .min(MAX_DISPATCH_ITEMS as f32);
        let items = stats.dispatch_items[d] as f32;
        assert!(
            (items - expected).abs() <= expected * 0.01 + WORKGROUP as f32,
            "dispatch {d}: {items} items, {expected} expected"
        );
    }
    assert!(
        stats.longest_dispatch_ms < SLOW_DISPATCH_MS,
        "no dispatch came near a driver reset: {stats:?}"
    );
    let words: &[u32] = bytemuck::cast_slice(&out[0]);
    for i in [0, count / 2, count - 1] {
        assert_eq!(words[i as usize], cpu_heavy(i, rounds));
    }
}

#[test]
fn tool_devices_parse() {
    assert_eq!(ToolDevice::parse("gpu"), Ok(ToolDevice::Gpu));
    assert_eq!(ToolDevice::default(), ToolDevice::Auto);
    assert!(ToolDevice::parse("tpu").is_err());
}
