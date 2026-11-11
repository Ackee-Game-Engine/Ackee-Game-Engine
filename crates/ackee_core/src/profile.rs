//! A lightweight frame profiler.
//!
//! Code marks timed regions with [`scope`] (or the [`profile_scope!`](crate::profile_scope)
//! macro); the app brackets each frame with [`begin_frame`] and [`end_frame`]. When profiling
//! is off (the default) a scope costs one atomic load. Recorded frames are kept in a ring
//! buffer for in-app display (the editor's profiler panel) and can be written as a Chrome
//! trace (`chrome://tracing`, <https://ui.perfetto.dev>).
//!
//! The renderer adds GPU timings to frames once the GPU has reported them (a frame or two
//! later) with [`record_gpu_scopes`]; they sit on their own [`GPU_THREAD`] track.
//!
//! ```
//! use ackee_core::profile;
//!
//! profile::set_enabled(true);
//! profile::begin_frame(1);
//! {
//!     let _physics = profile::scope("physics");
//! }
//! profile::end_frame();
//! assert_eq!(profile::last_frame().unwrap().scopes[0].name, "physics");
//! # profile::set_enabled(false);
//! ```

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use web_time::Instant;

/// Times the rest of the enclosing block.
///
/// ```
/// fn step() {
///     ackee_core::profile_scope!("step");
///     // ...
/// }
/// ```
#[macro_export]
macro_rules! profile_scope {
    ($name:expr) => {
        let _profile_scope = $crate::profile::scope($name);
    };
}

/// The thread id GPU scopes are recorded under, so traces show them as their own track.
pub const GPU_THREAD: u64 = 1_000_000;

/// One timed region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRecord {
    pub name: Cow<'static, str>,
    /// Small id of the thread that ran it (the main thread is usually 1).
    pub thread: u64,
    /// Start, relative to the profiler's epoch.
    pub start: Duration,
    pub duration: Duration,
    /// Nesting depth on its thread (0 = outermost).
    pub depth: u32,
}

/// Everything recorded between [`begin_frame`] and [`end_frame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameRecord {
    pub index: u64,
    pub start: Duration,
    pub duration: Duration,
    /// In the order they finished.
    pub scopes: Vec<ScopeRecord>,
}

impl FrameRecord {
    /// Total time per scope name, largest first.
    pub fn totals(&self) -> Vec<(Cow<'static, str>, Duration, u32)> {
        let mut totals: Vec<(Cow<'static, str>, Duration, u32)> = Vec::new();
        for scope in &self.scopes {
            match totals.iter_mut().find(|(name, _, _)| *name == scope.name) {
                Some((_, total, count)) => {
                    *total += scope.duration;
                    *count += 1;
                }
                None => totals.push((scope.name.clone(), scope.duration, 1)),
            }
        }
        totals.sort_by_key(|total| std::cmp::Reverse(total.1));
        totals
    }
}

struct InProgress {
    index: u64,
    start: Instant,
    scopes: Vec<ScopeRecord>,
}

struct State {
    frames: VecDeque<FrameRecord>,
    capacity: usize,
    current: Option<InProgress>,
    /// Names given to threads with [`name_thread`], by thread id.
    thread_names: BTreeMap<u64, Cow<'static, str>>,
    /// Where finished frames are sent as well ([`set_frame_sink`]), and how many frames were
    /// stored and sent since it was set.
    sink: Option<Sender<FrameRecord>>,
    stored: u64,
    sent: u64,
    /// How many stored frames the trace recorder has been given (Phase 85a).
    traced: u64,
}

/// How many frames a frame is held back before [`set_frame_sink`]'s receiver gets it: the
/// GPU reports a frame's timings a frame or two after it ends, and a frame sent sooner would
/// go without them.
pub const SINK_LAG: u64 = 3;

static ENABLED: AtomicBool = AtomicBool::new(false);
static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static THREAD_ID: u64 = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
    static DEPTH: Cell<u32> = const { Cell::new(0) };
    /// Scopes opened with [`begin`] and not yet closed with [`end`].
    static MANUAL: RefCell<Vec<Scope>> = const { RefCell::new(Vec::new()) };
    /// The frame this thread's scopes are filed under, where it is not the frame in progress
    /// ([`file_thread_under`]).
    static FILED_UNDER: Cell<Option<u64>> = const { Cell::new(None) };
}

fn epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            Mutex::new(State {
                frames: VecDeque::new(),
                capacity: 300,
                current: None,
                thread_names: BTreeMap::new(),
                sink: None,
                stored: 0,
                sent: 0,
                traced: 0,
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Turns recording on or off. Turning it off discards the frame in progress.
pub fn set_enabled(enabled: bool) {
    epoch();
    ENABLED.store(enabled, Ordering::Relaxed);
    if !enabled {
        state().current = None;
    }
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// How many recent frames to keep (default 300).
pub fn set_capacity(frames: usize) {
    let mut state = state();
    state.capacity = frames.max(1);
    while state.frames.len() > state.capacity {
        state.frames.pop_front();
    }
}

/// Starts recording a frame. Ends the previous one if it was not ended.
pub fn begin_frame(index: u64) {
    if !is_enabled() {
        return;
    }
    let mut state = state();
    let mut traced = Vec::new();
    if let Some(unfinished) = state.current.take() {
        traced = finish(&mut state, unfinished);
    }
    state.current = Some(InProgress {
        index,
        start: Instant::now(),
        scopes: Vec::new(),
    });
    drop(state);
    traced.into_iter().for_each(crate::trace::ingest);
}

/// Finishes the current frame and stores it.
pub fn end_frame() {
    if !is_enabled() {
        return;
    }
    let mut state = state();
    let mut traced = Vec::new();
    if let Some(frame) = state.current.take() {
        traced = finish(&mut state, frame);
    }
    drop(state);
    traced.into_iter().for_each(crate::trace::ingest);
}

/// Stores a finished frame, and returns the frames now old enough for the trace recorder.
fn finish(state: &mut State, frame: InProgress) -> Vec<FrameRecord> {
    let record = FrameRecord {
        index: frame.index,
        start: frame.start.duration_since(epoch()),
        duration: frame.start.elapsed(),
        scopes: frame.scopes,
    };
    if state.frames.len() == state.capacity {
        state.frames.pop_front();
    }
    state.frames.push_back(record);
    state.stored += 1;
    send_to_sink(state, SINK_LAG);
    trace_feed(state, SINK_LAG)
}

/// The stored frames older than `lag` frames the trace recorder has not had, when it records.
fn trace_feed(state: &mut State, lag: u64) -> Vec<FrameRecord> {
    let mut frames = Vec::new();
    if !crate::trace::is_recording() {
        state.traced = state.stored;
        return frames;
    }
    while state.stored - state.traced > lag {
        let behind = (state.stored - state.traced) as usize;
        state.traced += 1;
        if let Some(position) = state.frames.len().checked_sub(behind) {
            frames.push(state.frames[position].clone());
        }
    }
    frames
}

/// Starts the trace recorder's feed at the next frame stored.
pub(crate) fn restart_trace_feed() {
    let mut state = state();
    state.traced = state.stored;
}

/// Gives the trace recorder the frames still held back, at the end of a run or before a save.
pub(crate) fn flush_trace_feed() {
    let frames = trace_feed(&mut state(), 0);
    frames.into_iter().for_each(crate::trace::ingest);
}

/// Sends the receiver every stored frame older than `lag` frames that it has not had.
fn send_to_sink(state: &mut State, lag: u64) {
    let Some(sink) = state.sink.clone() else {
        return;
    };
    while state.stored - state.sent > lag {
        let behind = (state.stored - state.sent) as usize;
        state.sent += 1;
        // A frame the ring no longer holds is gone for the receiver too.
        let Some(position) = state.frames.len().checked_sub(behind) else {
            continue;
        };
        if sink.send(state.frames[position].clone()).is_err() {
            state.sink = None;
            return;
        }
    }
}

/// Sends every finished frame to `sink` as well as storing it, [`SINK_LAG`] frames late (the
/// player's profiler stream, Phase 47d); `None` stops. A receiver that hangs up stops it too.
pub fn set_frame_sink(sink: Option<Sender<FrameRecord>>) {
    let mut state = state();
    state.sink = sink;
    state.sent = state.stored;
}

/// Sends the frames still held back to the sink, at the end of a run.
pub fn flush_frame_sink() {
    send_to_sink(&mut state(), 0);
}

/// Time since the profiler's epoch, the clock scope starts are measured on.
pub fn now() -> Duration {
    Instant::now().duration_since(epoch())
}

/// The index of the frame being recorded, if any.
pub fn current_frame() -> Option<u64> {
    if !is_enabled() {
        return None;
    }
    state().current.as_ref().map(|frame| frame.index)
}

/// Adds GPU timings to frame `index` (the frame in progress or a stored one), each as `(name,
/// start, duration)` with `start` on the profiler's clock. Frames no longer stored are skipped.
pub fn record_gpu_scopes(
    index: u64,
    scopes: impl IntoIterator<Item = (Cow<'static, str>, Duration, Duration)>,
) {
    if !is_enabled() {
        return;
    }
    let mut state = state();
    let frame_scopes = match state.current.as_mut().filter(|f| f.index == index) {
        Some(frame) => &mut frame.scopes,
        None => match state.frames.iter_mut().rev().find(|f| f.index == index) {
            Some(frame) => &mut frame.scopes,
            None => return,
        },
    };
    frame_scopes.extend(
        scopes
            .into_iter()
            .map(|(name, start, duration)| ScopeRecord {
                name,
                thread: GPU_THREAD,
                start,
                duration,
                depth: 0,
            }),
    );
}

/// The id this thread's scopes are recorded under.
///
/// Ids are handed out in the order threads first touch the profiler, so the main thread is
/// usually 1. [`GPU_THREAD`] is reserved for timings the GPU reports.
pub fn thread_id() -> u64 {
    THREAD_ID.with(|id| *id)
}

/// Names the calling thread, so traces and the profiler panel show a track name instead of a
/// bare number. Worker pools name their threads as they start.
pub fn name_thread(name: impl Into<Cow<'static, str>>) {
    let id = thread_id();
    state().thread_names.insert(id, name.into());
}

/// Files the calling thread's scopes under frame `index` rather than the frame in progress, or
/// (`None`) under the frame in progress again.
///
/// For a thread that works on a frame after the main thread has moved on to the next one: the
/// render thread draws frame N while the main thread records N + 1 (Phase 23), so its scopes
/// belong to N, which may already be stored by the time they finish. A scope whose frame is no
/// longer stored is dropped, as a late GPU timing is ([`record_gpu_scopes`]).
pub fn file_thread_under(index: Option<u64>) {
    FILED_UNDER.with(|filed| filed.set(index));
}

/// The frame the calling thread's scopes are filed under ([`file_thread_under`]), or `None`
/// for the frame in progress. A thread handing work to others passes this on, so that what a
/// worker records for it lands in the same frame (the render thread's recording groups).
pub fn filed_under() -> Option<u64> {
    FILED_UNDER.with(Cell::get)
}

/// Thread names given with [`name_thread`], by id, lowest first.
pub fn thread_names() -> Vec<(u64, String)> {
    state()
        .thread_names
        .iter()
        .map(|(id, name)| (*id, name.to_string()))
        .collect()
}

/// A copy of the stored frames, oldest first.
pub fn frames() -> Vec<FrameRecord> {
    state().frames.iter().cloned().collect()
}

pub fn last_frame() -> Option<FrameRecord> {
    state().frames.back().cloned()
}

/// Forgets stored frames.
pub fn clear() {
    state().frames.clear();
}

/// Times a region until the returned guard is dropped.
#[must_use = "the scope ends when this guard is dropped"]
pub fn scope(name: impl Into<Cow<'static, str>>) -> Scope {
    if !is_enabled() {
        return Scope { active: None };
    }
    let depth = DEPTH.with(|d| {
        let depth = d.get();
        d.set(depth + 1);
        depth
    });
    Scope {
        active: Some((name.into(), Instant::now(), depth)),
    }
}

/// Opens a scope that [`end`] closes (for code that can't hold a guard, like C callers).
pub fn begin(name: impl Into<Cow<'static, str>>) {
    let scope = scope(name);
    MANUAL.with(|stack| stack.borrow_mut().push(scope));
}

/// Closes the innermost scope opened with [`begin`] on this thread.
pub fn end() {
    let scope = MANUAL.with(|stack| stack.borrow_mut().pop());
    drop(scope);
}

/// Guard returned by [`scope`].
#[derive(Debug)]
pub struct Scope {
    active: Option<(Cow<'static, str>, Instant, u32)>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        let Some((name, start, depth)) = self.active.take() else {
            return;
        };
        DEPTH.with(|d| d.set(depth));
        let duration = start.elapsed();
        let record = ScopeRecord {
            name,
            thread: THREAD_ID.with(|id| *id),
            start: start.duration_since(epoch()),
            duration,
            depth,
        };
        let mut state = state();
        match FILED_UNDER.with(Cell::get) {
            None => {
                if let Some(frame) = &mut state.current {
                    frame.scopes.push(record);
                }
            }
            Some(index) => {
                let state = &mut *state;
                let scopes = match state.current.as_mut().filter(|f| f.index == index) {
                    Some(frame) => Some(&mut frame.scopes),
                    None => state
                        .frames
                        .iter_mut()
                        .rev()
                        .find(|f| f.index == index)
                        .map(|frame| &mut frame.scopes),
                };
                if let Some(scopes) = scopes {
                    scopes.push(record);
                }
            }
        }
    }
}

/// Frames as Chrome trace JSON: one "Frame N" event per frame plus its scopes, preceded by a
/// `thread_name` metadata event for every thread named with [`name_thread`].
pub fn chrome_trace_json(frames: &[FrameRecord]) -> String {
    chrome_trace_json_with_names(frames, &thread_names())
}

/// [`chrome_trace_json`] with the thread names given explicitly, for a caller that holds its
/// own (a trace read back from a file, or a test).
pub fn chrome_trace_json_with_names(frames: &[FrameRecord], names: &[(u64, String)]) -> String {
    let mut out = String::from("{\"traceEvents\":[\n");
    let mut first = true;
    let gpu_used = frames
        .iter()
        .any(|f| f.scopes.iter().any(|s| s.thread == GPU_THREAD));
    let gpu = gpu_used.then(|| (GPU_THREAD, "gpu".to_owned()));
    for (thread, name) in names.iter().chain(&gpu) {
        if !first {
            out.push_str(",\n");
        }
        first = false;
        let _ = write!(
            out,
            "{{\"name\":\"thread_name\",\"ph\":\"M\",\"pid\":1,\"tid\":{thread},\
             \"args\":{{\"name\":\"{}\"}}}}",
            escape(name)
        );
    }
    let mut event = |out: &mut String,
                     name: &str,
                     thread: u64,
                     start: Duration,
                     duration: Duration| {
        if !first {
            out.push_str(",\n");
        }
        first = false;
        let _ = write!(
            out,
            "{{\"name\":\"{}\",\"cat\":\"ackee\",\"ph\":\"X\",\"pid\":1,\"tid\":{thread},\"ts\":{},\"dur\":{}}}",
            escape(name),
            start.as_micros(),
            duration.as_micros().max(1)
        );
    };
    for frame in frames {
        event(
            &mut out,
            &format!("Frame {}", frame.index),
            0,
            frame.start,
            frame.duration,
        );
        for scope in &frame.scopes {
            event(
                &mut out,
                &scope.name,
                scope.thread,
                scope.start,
                scope.duration,
            );
        }
    }
    out.push_str("\n]}\n");
    out
}

/// Writes the stored frames as a Chrome trace.
pub fn write_chrome_trace(path: &Path) -> std::io::Result<()> {
    std::fs::write(path, chrome_trace_json(&frames()))
}

pub(crate) fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The profiler is global; tests that record must not run at the same time.
    fn exclusive() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn records_nested_scopes_per_frame() {
        let _lock = exclusive();
        set_enabled(true);
        clear();
        begin_frame(7);
        {
            let _outer = scope("update");
            {
                let _inner = scope(String::from("physics"));
                std::thread::sleep(Duration::from_millis(2));
            }
            begin("scripts");
            end();
        }
        end_frame();
        let frame = last_frame().unwrap();
        set_enabled(false);

        assert_eq!(frame.index, 7);
        let names: Vec<&str> = frame.scopes.iter().map(|s| s.name.as_ref()).collect();
        assert_eq!(
            names,
            ["physics", "scripts", "update"],
            "in finishing order"
        );
        assert_eq!(frame.scopes[0].depth, 1);
        assert_eq!(frame.scopes[2].depth, 0);
        assert!(frame.scopes[0].duration >= Duration::from_millis(2));
        assert!(frame.duration >= frame.scopes[2].duration);
        assert_eq!(frame.totals()[0].0, "update");
    }

    #[test]
    fn disabled_profiler_records_nothing_and_capacity_bounds_history() {
        let _lock = exclusive();
        set_enabled(false);
        clear();
        begin_frame(1);
        drop(scope("ignored"));
        end_frame();
        assert!(frames().is_empty());

        set_enabled(true);
        set_capacity(3);
        for index in 0..5 {
            begin_frame(index);
            end_frame();
        }
        let kept: Vec<u64> = frames().iter().map(|f| f.index).collect();
        set_capacity(300);
        set_enabled(false);
        assert_eq!(kept, [2, 3, 4]);
    }

    #[test]
    fn gpu_scopes_join_their_frame_late() {
        let _lock = exclusive();
        set_enabled(true);
        clear();
        begin_frame(10);
        assert_eq!(current_frame(), Some(10));
        let submitted = now();
        end_frame();
        begin_frame(11);
        // The GPU reports frame 10 while frame 11 is recording.
        record_gpu_scopes(
            10,
            [(
                Cow::Borrowed("GPU forward pass"),
                submitted,
                Duration::from_micros(700),
            )],
        );
        record_gpu_scopes(3, [(Cow::Borrowed("forgotten"), submitted, Duration::ZERO)]);
        end_frame();
        let frames = frames();
        set_enabled(false);
        assert_eq!(current_frame(), None);
        let gpu: Vec<&ScopeRecord> = frames[0]
            .scopes
            .iter()
            .filter(|s| s.thread == GPU_THREAD)
            .collect();
        assert_eq!(gpu.len(), 1);
        assert_eq!(gpu[0].name, "GPU forward pass");
        assert!(frames[1].scopes.is_empty());
        let json = chrome_trace_json(&frames);
        assert!(json.contains(&format!("\"tid\":{GPU_THREAD}")));
    }

    #[test]
    fn chrome_trace_is_valid_json_shape() {
        let frames = [FrameRecord {
            index: 3,
            start: Duration::from_micros(1000),
            duration: Duration::from_micros(500),
            scopes: vec![ScopeRecord {
                name: "say \"hi\"".into(),
                thread: 1,
                start: Duration::from_micros(1100),
                duration: Duration::from_micros(200),
                depth: 0,
            }],
        }];
        let json = chrome_trace_json(&frames);
        assert!(json.starts_with("{\"traceEvents\":["));
        assert!(json.contains("\"name\":\"Frame 3\""));
        assert!(json.contains("\"name\":\"say \\\"hi\\\"\""));
        assert!(json.contains("\"ts\":1100,\"dur\":200"));
        assert_eq!(json.matches("\"ph\":\"X\"").count(), 2);
    }

    /// A thread working on a frame the main thread has finished files its scopes under that
    /// frame, on its own track: the render thread drawing frame N while N + 1 is recorded.
    #[test]
    fn a_thread_files_its_scopes_under_the_frame_it_works_on() {
        let _lock = exclusive();
        set_enabled(true);
        clear();
        begin_frame(1);
        let (start, finish) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        let (go, started) = start;
        let (done, finished) = finish;
        let worker = std::thread::spawn(move || {
            name_thread("render");
            file_thread_under(Some(1));
            assert_eq!(
                filed_under(),
                Some(1),
                "what a thread hands on to its workers"
            );
            started.recv().unwrap();
            {
                let _draw = scope("draw");
            }
            file_thread_under(None);
            done.send(thread_id()).unwrap();
        });
        end_frame();
        begin_frame(2);
        {
            let _update = scope("update");
        }
        go.send(()).unwrap();
        let render = finished.recv().unwrap();
        worker.join().unwrap();
        end_frame();
        let frames = frames();
        set_enabled(false);

        let one = frames.iter().find(|f| f.index == 1).unwrap();
        let two = frames.iter().find(|f| f.index == 2).unwrap();
        assert_eq!(
            one.scopes.len(),
            1,
            "the draw is frame 1's, stored before it ended"
        );
        assert_eq!(one.scopes[0].name, "draw");
        assert_eq!(one.scopes[0].thread, render);
        assert_eq!(two.scopes.len(), 1);
        assert_eq!(two.scopes[0].name, "update");
        assert_ne!(two.scopes[0].thread, render);
    }

    #[test]
    fn named_threads_become_trace_tracks() {
        let frames = [FrameRecord {
            index: 1,
            start: Duration::ZERO,
            duration: Duration::from_micros(100),
            scopes: vec![ScopeRecord {
                name: "cull".into(),
                thread: 7,
                start: Duration::ZERO,
                duration: Duration::from_micros(50),
                depth: 0,
            }],
        }];
        let names = [(1, "main".to_owned()), (7, "ackee-worker-2".to_owned())];
        let json = chrome_trace_json_with_names(&frames, &names);
        assert!(json.contains("\"ph\":\"M\",\"pid\":1,\"tid\":1,\"args\":{\"name\":\"main\"}"));
        assert!(json.contains("\"tid\":7,\"args\":{\"name\":\"ackee-worker-2\"}"));
        // No GPU timings in these frames, so no gpu track is announced.
        assert!(!json.contains("\"name\":\"gpu\""));
        assert_eq!(json.matches("\"ph\":\"M\"").count(), 2);
    }
}
