//! V-Sync and the frame rate limit in a real window (ADR 0058): the V-Sync mode changes while
//! the window runs and every frame after it is still drawn and presented, and a limit holds the
//! frame rate it asks for.
//!
//! It opens a window, which a test harness cannot do off the main thread, so it is its own
//! program (`harness = false`) and, like the windowed player tests, runs only when asked:
//! `cargo test -p ackee_engine --test window_pacing -- --ignored` on a machine with a display.
//! It skips (passes with a message) where no renderer can be made, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use ackee_engine::App;
use ackee_engine::platform::WindowConfig;
use ackee_engine::render::{Renderer, VsyncMode};

/// A stretch of frames with one V-Sync mode and one limit.
struct Phase {
    frames: usize,
    mode: VsyncMode,
    limit: f32,
}

const PHASES: [Phase; 7] = [
    // Warm-up: pipelines and the first frames.
    Phase {
        frames: 30,
        mode: VsyncMode::Off,
        limit: 0.0,
    },
    Phase {
        frames: 90,
        mode: VsyncMode::Off,
        limit: 60.0,
    },
    Phase {
        frames: 60,
        mode: VsyncMode::On,
        limit: 0.0,
    },
    Phase {
        frames: 40,
        mode: VsyncMode::Adaptive,
        limit: 0.0,
    },
    Phase {
        frames: 60,
        mode: VsyncMode::Tearing,
        limit: 144.0,
    },
    Phase {
        frames: 60,
        mode: VsyncMode::Off,
        limit: 0.0,
    },
    // Below any refresh rate: the limiter governs with V-Sync on.
    Phase {
        frames: 45,
        mode: VsyncMode::On,
        limit: 30.0,
    },
];

/// What the window did in one phase.
#[derive(Debug, Default, Clone)]
struct Seen {
    /// When each frame's schedule started.
    starts: Vec<Instant>,
    presented_before: u64,
    presented_after: u64,
    present_mode: Option<String>,
}

fn main() {
    let asked = std::env::args().any(|arg| arg == "--ignored" || arg == "--include-ignored");
    // Listed as libtest lists an ignored test (`--list --format terse`), which is how
    // cargo-nextest asks a target what it holds: nothing among the tests it runs by default,
    // and `window_pacing` among the ignored ones.
    if std::env::args().any(|arg| arg == "--list") {
        if asked {
            println!("window_pacing: test");
        }
        return;
    }
    if !asked {
        println!(
            "window_pacing: ignored (opens a window); run it with \
             `cargo test -p ackee_engine --test window_pacing -- --ignored`"
        );
        return;
    }
    let total: usize = PHASES.iter().map(|phase| phase.frames).sum();
    let seen = Arc::new(Mutex::new(vec![Seen::default(); PHASES.len()]));
    let refresh = Arc::new(Mutex::new((0.0f32, String::new())));

    let mut app = App::new();
    app.set_window(WindowConfig {
        title: "Ackee window pacing test".into(),
        width: 320,
        height: 240,
        vsync: false,
        ..Default::default()
    })
    .set_frame_limit(Some(total as u64));
    let (record, display) = (Arc::clone(&seen), Arc::clone(&refresh));
    let mut frame = 0usize;
    // The system reaches the renderer, which an app guards: it says so.
    app.add_system_to(
        ackee_engine::schedule::Stage::Update,
        ackee_engine::schedule::system(move |world: &mut ackee_engine::ecs::World| {
            let now = Instant::now();
            let Some(renderer) = world.resource_mut::<Renderer>() else {
                return;
            };
            // The phase this frame is in, and whether it is its first.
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
            let mut seen = record.lock().unwrap();
            if frame == first {
                if phase > 0 {
                    seen[phase - 1].presented_after = renderer.presented_frames();
                }
                renderer.set_vsync_mode(PHASES[phase].mode);
                renderer.set_frame_rate_limit(PHASES[phase].limit);
                seen[phase].presented_before = renderer.presented_frames();
                seen[phase].present_mode = renderer.present_mode().map(|mode| format!("{mode:?}"));
                *display.lock().unwrap() = (
                    renderer.display_refresh_rate(),
                    format!("{:?}", renderer.supported_present_modes()),
                );
            }
            seen[phase].starts.push(now);
            if frame + 1 == total {
                seen[phase].presented_after = renderer.presented_frames() + 1;
            }
            frame += 1;
        })
        .resource_mut::<Renderer>(),
    );

    if let Err(error) = app.run() {
        let text = error.to_string();
        let no_gpu =
            text.contains("adapter") || text.contains("surface") || text.contains("window");
        if no_gpu && std::env::var_os("ACKEE_REQUIRE_GPU").is_none() {
            println!("window_pacing: skipping, no window or renderer: {text}");
            return;
        }
        panic!("the window failed: {text}");
    }

    let (hz, offered) = refresh.lock().unwrap().clone();
    println!("display {hz} Hz, present modes {offered}");
    let seen = seen.lock().unwrap();
    let mut failures = Vec::new();
    for (index, (phase, seen)) in PHASES.iter().zip(seen.iter()).enumerate() {
        // The first frames of a phase settle into it; the gaps after them are measured.
        let gaps: Vec<f64> = seen
            .starts
            .windows(2)
            .skip(5)
            .map(|pair| (pair[1] - pair[0]).as_secs_f64() * 1000.0)
            .collect();
        let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;
        let presented = seen.presented_after.saturating_sub(seen.presented_before);
        println!(
            "phase {index}: {:?} ({}), limit {}: {} frames, {presented} presented, mean frame \
             {mean:.3} ms ({:.1} fps)",
            phase.mode,
            seen.present_mode.as_deref().unwrap_or("no surface"),
            phase.limit,
            seen.starts.len(),
            1000.0 / mean,
        );
        if seen.starts.len() != phase.frames {
            failures.push(format!("phase {index} ran {} frames", seen.starts.len()));
        }
        // Rendering goes on through every change of mode: all but a frame or two, which a
        // surface being reconfigured may skip, are presented.
        if presented + 2 < phase.frames as u64 {
            failures.push(format!(
                "phase {index} presented {presented} of {} frames",
                phase.frames
            ));
        }
        // A limit the limiter governs holds its rate. 0.5 ms either way on the mean: the
        // limiter itself is far closer (its unit tests), and this allows for a busy desktop.
        let governs = phase.limit > 0.0
            && !(matches!(phase.mode, VsyncMode::On | VsyncMode::Adaptive)
                && hz > 0.0
                && phase.limit >= hz * 0.995);
        if governs {
            let want = 1000.0 / f64::from(phase.limit);
            let mut off: Vec<f64> = gaps.iter().map(|gap| (gap - want).abs()).collect();
            off.sort_by(f64::total_cmp);
            println!(
                "    each frame within {:.3} ms of {want:.3} ms (median), {:.3} ms (99th percentile), {:.3} ms (worst)",
                off[off.len() / 2],
                off[(off.len() - 1) * 99 / 100],
                off[off.len() - 1],
            );
            if (mean - want).abs() > 0.5 {
                failures.push(format!(
                    "phase {index}: a limit of {} gave a mean frame of {mean:.3} ms, not {want:.3}",
                    phase.limit
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    println!("window_pacing: ok");
}
