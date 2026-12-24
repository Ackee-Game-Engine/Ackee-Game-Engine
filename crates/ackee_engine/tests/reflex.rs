//! NVIDIA Reflex on the real driver, behind a real window
//! ([ADR 0126](../../../docs/adr/0126-nvidia-reflex.md)): the mode is set and, where the driver
//! can be asked, read back; the driver's sleep paces the frames to the limit it was handed
//! while the engine's own limiter stands aside; every marker is accepted, a click's flash and a
//! generated frame's present among them; and after some presented frames the driver's latency
//! report holds whole frames whose times are in order.
//!
//! The backend is the window's: run it once with `WGPU_BACKEND=vulkan` (the
//! `VK_NV_low_latency2` path) and once with `WGPU_BACKEND=dx12` (NVAPI).
//!
//! **The window is never shown** (`App::hide_window`): it is made, the renderer and its
//! swapchain are made on it, and frames are drawn and presented to it, with nobody's desk
//! disturbed and nothing taking the keyboard. Presents to a window that is not on the screen
//! reach the driver all the same, on both backends: its report times them, and it reads the
//! mode back. Their pace is another matter. A desktop busy with something else may hold a
//! window that is not on the screen to thirty-odd frames a second (it did, on the machine this
//! was written on, while a video played), so behind a hidden window a limit is held from below
//! only: the frames come no faster than the limit, which they would by a factor of hundreds if
//! the driver's sleep did not wait. On Vulkan the sleep is a semaphore of the driver's and
//! needs no present, so there it is also timed by itself. Windows 11 may give a program with no
//! window on the screen a timer of 15.6 ms, so that too is held from below only.
//!
//! **`--visible` puts the window on the screen** and holds the frames to the limit from both
//! sides, in both modes; it wants a desk nobody is working at, and the window in front:
//! `cargo test -p ackee_engine --test reflex -- --ignored --visible`.
//!
//! A window's event loop wants the main thread, so this is its own program
//! (`harness = false`), and it runs only when asked:
//! `cargo test -p ackee_engine --test reflex -- --ignored`. Where the window has no Reflex (not
//! an NVIDIA GPU, a driver without it, no display) it says why and passes, unless
//! `ACKEE_REQUIRE_REFLEX=1` is set, which makes that a failure.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ackee_engine::App;
use ackee_engine::platform::WindowConfig;
use ackee_engine::render::low_latency::{DriverStatus, FrameTimings, SleepSettings};
use ackee_engine::render::{LatencyMarker, LowLatency, LowLatencyMode, Renderer, VsyncMode};

fn required() -> bool {
    std::env::var_os("ACKEE_REQUIRE_REFLEX").is_some_and(|value| !value.is_empty())
}

/// What the driver is told for a mode and a frame rate limit: the limit is its to keep only
/// while it paces.
fn told(mode: LowLatencyMode, limit: f32) -> SleepSettings {
    SleepSettings {
        mode,
        minimum_interval_us: match mode != LowLatencyMode::Off && limit > 0.0 {
            true => (1_000_000.0 / f64::from(limit)) as u32,
            false => 0,
        },
    }
}

/// Runs the app, and says whether it ran: `false` (with a message) where no window or renderer
/// could be made and Reflex is not required.
fn ran(app: App) -> bool {
    match app.run() {
        Ok(()) => true,
        Err(error) => {
            let text = error.to_string();
            let no_gpu =
                text.contains("adapter") || text.contains("surface") || text.contains("window");
            assert!(no_gpu && !required(), "the window failed: {text}");
            println!("reflex: skipping, no window or renderer: {text}");
            false
        }
    }
}

/// Whether the window has Reflex, said out loud; a window without it is a failure only where
/// Reflex is required.
fn available(availability: &Result<&'static str, String>, backend: &str, window: &str) -> bool {
    match availability {
        Ok(technology) => {
            println!("reflex: {technology} on {backend}, behind {window}");
            true
        }
        Err(why) => {
            assert!(
                !required(),
                "ACKEE_REQUIRE_REFLEX is set, but the window on {backend} has no Reflex: {why}"
            );
            println!("reflex: skipping on {backend}: {why}");
            false
        }
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let asked = arguments
        .iter()
        .any(|arg| arg == "--ignored" || arg == "--include-ignored");
    if arguments.iter().any(|arg| arg == "--list") {
        if asked {
            println!("reflex: test");
        }
        return;
    }
    if !asked {
        println!(
            "reflex: ignored (makes a window, hidden unless --visible); run it with \
             `cargo test -p ackee_engine --test reflex -- --ignored`"
        );
        return;
    }
    // What the windowed player does before it makes its renderer.
    ackee_engine::render::allow_low_latency(true);
    presented(arguments.iter().any(|arg| arg == "--visible"));
    println!("reflex: ok");
}

/// A stretch of frames with one mode and one frame rate limit.
struct Phase {
    frames: usize,
    mode: LowLatencyMode,
    limit: f32,
}

const PHASES: [Phase; 7] = [
    // Warm-up: pipelines and the first frames.
    Phase {
        frames: 40,
        mode: LowLatencyMode::Off,
        limit: 0.0,
    },
    // Off: the engine's limiter keeps the limit, and the driver hears of none.
    Phase {
        frames: 100,
        mode: LowLatencyMode::Off,
        limit: 100.0,
    },
    // On: the driver keeps the limit. Were its sleep not engaged, these frames would run at
    // whatever an empty window allows, thousands a second.
    Phase {
        frames: 100,
        mode: LowLatencyMode::On,
        limit: 100.0,
    },
    Phase {
        frames: 120,
        mode: LowLatencyMode::Boost,
        limit: 200.0,
    },
    // A different limit under the same mode reaches the driver too.
    Phase {
        frames: 60,
        mode: LowLatencyMode::Boost,
        limit: 50.0,
    },
    // On with no limit: the sleep returns and frames go on.
    Phase {
        frames: 150,
        mode: LowLatencyMode::On,
        limit: 0.0,
    },
    Phase {
        frames: 60,
        mode: LowLatencyMode::Off,
        limit: 0.0,
    },
];

/// What the window did in one phase.
#[derive(Debug, Default, Clone)]
struct Seen {
    starts: Vec<Instant>,
    /// What the driver had been told, and said of itself, at the phase's last frame.
    applied: Option<SleepSettings>,
    status: Option<DriverStatus>,
    /// The driver's report at the phase's last frame.
    timings: Vec<FrameTimings>,
    /// The newest frame begun by the phase's last frame.
    last_frame: u64,
}

#[derive(Default)]
struct Shared {
    seen: Vec<Seen>,
    /// The technology, or why there is none.
    availability: Option<Result<&'static str, String>>,
    low_latency: Option<Arc<LowLatency>>,
    /// The figures a game reads, at the last frame: Streamline has none once the window is gone.
    report: ackee_engine::render::LatencyReport,
    backend: String,
    /// The gaps between the driver's sleeps returning, in milliseconds, where it was timed by
    /// itself (Vulkan).
    sleeps: Vec<f64>,
}

/// The least interval the driver's sleep is timed with by itself.
const SLEEP_INTERVAL: Duration = Duration::from_millis(5);

fn presented(visible: bool) {
    let total: usize = PHASES.iter().map(|phase| phase.frames).sum();
    let shared = Arc::new(Mutex::new(Shared {
        seen: vec![Seen::default(); PHASES.len()],
        ..Default::default()
    }));
    let mut app = App::new();
    app.set_window(WindowConfig {
        title: "Ackee Reflex test".into(),
        width: 320,
        height: 240,
        vsync: false,
        ..Default::default()
    })
    .set_frame_limit(Some(total as u64));
    if !visible {
        app.hide_window();
    }
    let record = Arc::clone(&shared);
    let mut frame = 0usize;
    app.add_system_to(
        ackee_engine::schedule::Stage::Update,
        ackee_engine::schedule::system(move |world: &mut ackee_engine::ecs::World| {
            let now = Instant::now();
            let Some(renderer) = world.resource_mut::<Renderer>() else {
                return;
            };
            let mut first = 0;
            let phase = PHASES
                .iter()
                .position(|phase| {
                    let inside = frame < first + phase.frames;
                    if !inside {
                        first += phase.frames;
                    }
                    inside
                })
                .unwrap_or(PHASES.len() - 1);
            let mut shared = record.lock().unwrap();
            let low_latency = Arc::clone(renderer.low_latency());
            if frame == 0 {
                shared.availability = Some(
                    low_latency
                        .availability()
                        .map(|technology| technology.name())
                        .map_err(|why| why.to_string()),
                );
                shared.backend = renderer.info().backend.clone();
                shared.low_latency = Some(Arc::clone(&low_latency));
                // No V-Sync, so that nothing but the limit paces the frames.
                renderer.set_vsync_mode(VsyncMode::Off);
            }
            if frame == first {
                low_latency.set_mode(PHASES[phase].mode);
                renderer.set_frame_rate_limit(PHASES[phase].limit);
            }
            // In the last phase, the markers a plain frame does not send: a click's flash, and
            // a generated frame's present. Nothing is generated here; the driver is only asked
            // whether it takes them.
            if phase == PHASES.len() - 1 {
                let number = low_latency.current_frame();
                low_latency.mark(LatencyMarker::TriggerFlash, number);
                low_latency.mark(LatencyMarker::GeneratedPresentStart, number);
                low_latency.mark(LatencyMarker::GeneratedPresentEnd, number);
            }
            shared.seen[phase].starts.push(now);
            if frame + 1 == first + PHASES[phase].frames {
                let seen = &mut shared.seen[phase];
                seen.applied = low_latency.applied();
                seen.status = low_latency.driver_status();
                seen.timings = low_latency.driver_timings();
                seen.last_frame = low_latency.current_frame();
                low_latency.read_driver_report();
                shared.report = low_latency.report();
            }
            // In the last frame, on Vulkan: the driver's sleep by itself, with nothing drawn or
            // presented between one call and the next, so that their spacing is the driver's
            // pacing and nothing else's. (NVAPI's sleep paces presented frames only.)
            if frame + 1 == total && shared.backend == "Vulkan" && low_latency.available() {
                low_latency.set_mode(LowLatencyMode::On);
                low_latency.set_minimum_interval(Some(SLEEP_INTERVAL));
                let mut last = None;
                for _ in 0..60 {
                    low_latency.sleep();
                    let now = Instant::now();
                    if let Some(last) = last.replace(now) {
                        shared.sleeps.push((now - last).as_secs_f64() * 1000.0);
                    }
                }
                low_latency.set_mode(LowLatencyMode::Off);
                low_latency.set_minimum_interval(None);
            }
            frame += 1;
        })
        .resource_mut::<Renderer>(),
    );
    if !ran(app) {
        return;
    }

    let shared = shared.lock().unwrap();
    let availability = shared
        .availability
        .as_ref()
        .expect("the window drew a frame");
    let window = match visible {
        true => "a window on the screen",
        false => "a window that is never shown",
    };
    if !available(availability, &shared.backend, window) {
        return;
    }

    let mut failures = Vec::new();
    for (index, (phase, seen)) in PHASES.iter().zip(shared.seen.iter()).enumerate() {
        let gaps: Vec<f64> = seen
            .starts
            .windows(2)
            .skip(10)
            .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
            .collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        let mut sorted = gaps.clone();
        sorted.sort_by(f64::total_cmp);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0.0);
        let whole = seen.timings.iter().filter(|frame| frame.complete()).count();
        println!(
            "phase {index}: {} with a limit of {}: mean frame {mean:.3} ms ({:.1} fps), median \
             {median:.3} ms; the driver was told {:?}, says {:?}, and reports {} frames, \
             {whole} of them whole",
            phase.mode.name(),
            phase.limit,
            1000.0 / mean,
            seen.applied,
            seen.status,
            seen.timings.len(),
        );
        if index == 0 {
            continue;
        }
        // The mode set is the mode the driver was told, with the limit only while it paces.
        let paces = phase.mode != LowLatencyMode::Off;
        let wanted = told(phase.mode, phase.limit);
        if seen.applied != Some(wanted) {
            failures.push(format!(
                "phase {index}: the driver was told {:?}, not {wanted:?}",
                seen.applied
            ));
        }
        // Read back, where the driver can be asked (NVAPI): the mode is on in the driver
        // exactly while it was asked for, and the driver sees the engine calling its sleep.
        if let Some(status) = seen.status {
            if status.low_latency != paces {
                failures.push(format!(
                    "phase {index}: {} was asked for and the driver says low latency is {}",
                    phase.mode.name(),
                    status.low_latency
                ));
            }
            if !status.application_sleeps {
                failures.push(format!(
                    "phase {index}: the driver does not see its sleep being called"
                ));
            }
        }
        // The limit is kept in either mode: by the engine while the mode is off, and by the
        // driver's sleep alone while it is on. The median frame is the limit's, and the mean
        // is no shorter (a driver that did not wait would give a fraction of a millisecond);
        // the mean may be longer, since a desktop that hitches for a few frames is not the
        // limiter's doing, and the driver takes a few frames to take up a new interval.
        // Behind a hidden window the median may be longer too: see the top of this file.
        if phase.limit > 0.0 {
            let want = 1000.0 / f64::from(phase.limit);
            let too_long = visible && median > want * 1.05;
            if median < want * 0.95 || mean < want * 0.95 || too_long {
                failures.push(format!(
                    "phase {index}: {} with a limit of {} gave a median frame of {median:.3} ms \
                     and a mean of {mean:.3} ms, not {want:.3}",
                    phase.mode.name(),
                    phase.limit
                ));
            }
        }
    }

    // The driver's sleep by itself (Vulkan): its spacing is the interval it was handed.
    if !shared.sleeps.is_empty() {
        let mut gaps = shared.sleeps[5..].to_vec();
        gaps.sort_by(f64::total_cmp);
        let median = gaps[gaps.len() / 2];
        let want = SLEEP_INTERVAL.as_secs_f64() * 1000.0;
        println!(
            "the driver's sleep by itself, with a least interval of {want:.3} ms: {} sleeps \
             {median:.3} ms apart (median), {:.3} to {:.3} ms",
            gaps.len(),
            gaps[0],
            gaps[gaps.len() - 1],
        );
        // Windows 11 gives a program whose window is not on the screen a coarse timer (15.6 ms),
        // which can lengthen the sleep, so behind a hidden window it is held from below only.
        let too_long = visible && median > want * 1.05;
        if median < want * 0.95 || too_long {
            failures.push(format!(
                "the driver's sleep by itself came {median:.3} ms apart, not {want:.3}"
            ));
        }
    }

    // The latency report after the frames above: whole frames, numbered as the engine
    // numbered them, each with its stages in order.
    let reported = &shared.seen[5];
    let whole: Vec<&FrameTimings> = reported
        .timings
        .iter()
        .filter(|frame| frame.complete())
        .collect();
    if whole.len() < 8 {
        failures.push(format!(
            "the driver's report holds {} whole frames of {} after {} frames: {:?}",
            whole.len(),
            reported.timings.len(),
            reported.last_frame,
            reported.timings.last()
        ));
    }
    for frame in &whole {
        let ordered = frame.simulation_start <= frame.simulation_end
            && frame.simulation_end <= frame.render_submit_end
            && frame.render_submit_start <= frame.render_submit_end
            && frame.render_submit_start <= frame.present_start
            && frame.present_start <= frame.present_end
            && frame.simulation_start <= frame.driver_start
            && frame.driver_start <= frame.driver_end
            && frame.os_render_queue_start <= frame.os_render_queue_end
            && frame.gpu_render_start <= frame.gpu_render_end
            && frame.simulation_start <= frame.gpu_render_end;
        if !ordered || frame.frame == 0 || frame.frame > reported.last_frame {
            failures.push(format!(
                "a frame's times are out of order, or its number is not one the engine gave \
                 (the newest is {}): {frame:?}",
                reported.last_frame
            ));
            break;
        }
    }
    if whole.windows(2).any(|pair| pair[0].frame >= pair[1].frame) {
        failures.push("the report's frames are not in the order they were drawn".to_owned());
    }
    if let Some(newest) = whole.last() {
        let ms = |from: u64, to: u64| to.saturating_sub(from) as f64 / 1000.0;
        println!(
            "the newest whole frame, {}: simulation {:.3} ms, render submit {:.3} ms, present \
             {:.3} ms, driver {:.3} ms, OS render queue {:.3} ms, GPU render {:.3} ms; \
             simulation start to GPU render end {:.3} ms",
            newest.frame,
            ms(newest.simulation_start, newest.simulation_end),
            ms(newest.render_submit_start, newest.render_submit_end),
            ms(newest.present_start, newest.present_end),
            ms(newest.driver_start, newest.driver_end),
            ms(newest.os_render_queue_start, newest.os_render_queue_end),
            ms(newest.gpu_render_start, newest.gpu_render_end),
            ms(newest.simulation_start, newest.gpu_render_end),
        );
    }

    // And the figures a game reads: the engine's own measure, and the driver's.
    let low_latency = shared
        .low_latency
        .as_ref()
        .expect("kept at the first frame");
    let report = shared.report;
    println!("the report a game reads: {report:?}");
    if !(report.input_to_present_ms > 0.0 && report.input_to_present_ms < 1000.0) {
        failures.push(format!(
            "the engine's own latency is {} ms",
            report.input_to_present_ms
        ));
    }
    match report.driver {
        Some(driver) if driver.frames > 0 && driver.total_ms > 0.0 => {}
        other => failures.push(format!("the driver's figures are {other:?}")),
    }
    if !low_latency.rejected_markers().is_empty() {
        failures.push(format!(
            "the driver refused markers: {:?}",
            low_latency.rejected_markers()
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
