//! The trace recorder (Phase 85a) fed by the profiler: frames with their loads, messages and
//! memory, a window that forgets old frames, hitch capture on an over-budget frame, and what
//! recording costs a scope.
//!
//! The profiler and the recorder are process-wide, so the tests here take turns.
//!
//! Not under Miri: every test here either writes its capture to a file, which Miri's isolation
//! refuses, or holds real frames to wall-clock budgets, which mean nothing in an interpreter.
//! The recorder's own logic runs under Miri in `ackee_core::trace`'s unit tests.
#![cfg(not(miri))]

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use ackee_core::profile;
use ackee_core::trace::{self, Capture, Direction};

fn exclusive() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("ackee_trace_recorder").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs a frame that takes at least `at_least`.
fn frame(index: u64, at_least: Duration) {
    profile::begin_frame(index);
    {
        let _update = profile::scope("update");
        let start = Instant::now();
        while start.elapsed() < at_least {
            std::hint::spin_loop();
        }
    }
    profile::end_frame();
}

#[test]
fn frames_are_filed_with_their_loads_and_messages_and_a_save_round_trips() {
    let _lock = exclusive();
    trace::reset();
    trace::set_recording(true);
    profile::name_thread("main");
    for index in 0..10 {
        if index == 4 {
            let start = trace::now();
            trace::asset_load(Path::new("textures\\rock.png"), start, 4096, true);
            trace::net_message(Direction::Sent, 2, 1, 300);
        }
        frame(index, Duration::from_micros(200));
    }
    let dir = scratch("save");
    let path = dir.join("run.ackt");
    trace::save(&path).unwrap();
    trace::set_recording(false);
    let capture = Capture::load(&path).unwrap();
    assert_eq!(
        capture,
        trace::capture(),
        "the file is what the recorder held"
    );
    let indices: Vec<u64> = capture.frames.iter().map(|f| f.frame.index).collect();
    assert_eq!(
        indices,
        (0..10).collect::<Vec<_>>(),
        "the held-back frames flushed"
    );
    let filed = capture
        .frames
        .iter()
        .find(|f| !f.loads.is_empty())
        .expect("the load is filed");
    assert_eq!(filed.loads[0].path, "textures/rock.png");
    assert_eq!(filed.net[0].bytes, 300);
    assert!(capture.threads.iter().any(|(_, name)| name == "main"));
    assert!(
        capture
            .frames
            .iter()
            .all(|f| f.frame.scopes.iter().any(|s| s.name == "update"))
    );
    trace::reset();
}

#[test]
fn the_window_forgets_frames_older_than_it() {
    let _lock = exclusive();
    trace::reset();
    trace::set_recording(true);
    trace::set_window(Duration::from_millis(30));
    for index in 0..40 {
        frame(index, Duration::from_millis(2));
    }
    profile::flush_frame_sink();
    let capture = trace::capture();
    trace::reset();
    let (start, end) = capture.span();
    assert!(
        capture.frames.len() < 30,
        "{} frames kept",
        capture.frames.len()
    );
    assert!(
        end - start <= Duration::from_millis(35),
        "{:?}",
        end - start
    );
}

/// A frame over the budget saves what the window holds, once for a burst of slow frames.
#[test]
fn hitch_capture_triggers_on_an_over_budget_frame() {
    let _lock = exclusive();
    trace::reset();
    let dir = scratch("hitch");
    trace::set_recording(true);
    trace::set_hitch_budget(Some(Duration::from_millis(20)), dir.clone());
    for index in 0..20 {
        frame(index, Duration::from_millis(1));
    }
    assert!(
        trace::saved_hitches().is_empty(),
        "no frame was over budget"
    );
    frame(20, Duration::from_millis(30));
    frame(21, Duration::from_millis(30));
    for index in 22..30 {
        frame(index, Duration::from_millis(1));
    }
    trace::wait_for_writes();
    let saved = trace::saved_hitches();
    trace::reset();
    assert_eq!(saved, [dir.join("hitch-20.ackt")], "one file for the burst");
    let capture = Capture::load(&saved[0]).unwrap();
    let last = capture.frames.last().unwrap();
    assert_eq!(last.frame.index, 20, "it ends at the hitch");
    assert!(last.frame.duration > Duration::from_millis(20));
    assert!(
        capture.frames.len() > 10,
        "the seconds before it: {}",
        capture.frames.len()
    );
}

/// What a scope costs with the recorder on, against the profiler alone and against the
/// profiler off: the figure `docs/perf.md` quotes. The bound is loose, since the machine may
/// be busy; the measured numbers are printed.
#[test]
fn recording_costs_a_scope_less_than_a_stated_bound() {
    let _lock = exclusive();
    trace::reset();
    const FRAMES: u64 = 200;
    const SCOPES: u64 = 500;
    let run = || {
        let start = Instant::now();
        for index in 0..FRAMES {
            profile::begin_frame(index);
            for _ in 0..SCOPES {
                let _scope = profile::scope("work");
            }
            profile::end_frame();
        }
        start.elapsed().as_secs_f64() / FRAMES as f64 * 1000.0
    };
    profile::set_enabled(false);
    let off = run();
    profile::set_enabled(true);
    profile::clear();
    let profiled = run();
    trace::set_recording(true);
    let recorded = run();
    trace::reset();
    profile::set_enabled(false);
    profile::clear();
    println!(
        "a frame of {SCOPES} scopes: {off:.4} ms off, {profiled:.4} ms profiled, \
         {recorded:.4} ms recorded"
    );
    // The recorder adds a copy of each frame: under 0.5 ms a frame of 500 scopes, which is
    // 3% of a 60 fps frame, and far over what it measures (docs/perf.md).
    assert!(
        recorded - profiled < 0.5,
        "recording added {:.3} ms a frame",
        recorded - profiled
    );
}
