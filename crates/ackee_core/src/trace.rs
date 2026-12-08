//! Traces (Phase 85a, ADR 0106): the profiler's frames with memory, asset loads and network
//! messages filed under them, kept for the last seconds and written in one compact binary
//! format.
//!
//! - **Recording.** [`set_recording`] turns the profiler on and keeps every frame it finishes
//!   for [`set_window`] seconds (10 by default). A frame is taken when it is
//!   [`SINK_LAG`](crate::profile::SINK_LAG) frames old, so its GPU passes are in it. Asset loads
//!   ([`asset_load`]) and network messages ([`net_message`]) wait for the next frame taken;
//!   while recording is off each costs one atomic load. Memory tags whose live bytes changed are
//!   sampled once a frame from the ledger ([`crate::memory`]) while it counts.
//! - **Hitches.** [`set_hitch_budget`] saves what the window holds when a frame takes longer
//!   than the budget, on a thread of its own ([`saved_hitches`]).
//! - **Files.** [`Capture::encode`] and [`Capture::decode`] (`ACKTRACE`, version 1; the format
//!   is in ADR 0106), and [`chrome_trace_json`] for `chrome://tracing` and Perfetto.
//! - **Reading.** [`scope_stats`], [`compare`], [`search`] and [`FrameTimes`], which the
//!   editor's timeline, `ackee trace` and `ackee perf` use.
//!
//! Nothing here changes what the engine computes: it reads the profiler's frames and the
//! allocator's counters.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::profile::{self, FrameRecord, GPU_THREAD, ScopeRecord};

/// The file's first bytes.
pub const MAGIC: &[u8; 8] = b"ACKTRACE";
/// The format version this build writes and the highest it reads. Version 2 added counters
/// (Phase 100A22); a version 1 file reads as one without any.
pub const VERSION: u16 = 2;
/// The extension trace files use.
pub const EXTENSION: &str = "ackt";

/// The track network messages are drawn on in a Chrome trace.
pub const NET_THREAD: u64 = 1_000_001;

/// A memory tag's figures when they changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySample {
    pub tag: String,
    pub live_bytes: i64,
    pub live_allocations: i64,
    /// Allocations counted under it since the run began.
    pub allocations: u64,
}

/// A number the engine follows over a run that is not a scope or a memory tag (Phase 100A22):
/// the device's heat, Low Power Mode, battery and memory footprint. Each is a whole number in
/// the unit its name ends with (`device.footprint_bytes`, `device.battery_permille`), taken
/// when it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CounterSample {
    pub name: String,
    pub value: i64,
}

/// One file read through the VFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetLoad {
    pub path: String,
    pub thread: u64,
    /// On the profiler's clock.
    pub start: Duration,
    pub duration: Duration,
    pub bytes: u64,
    pub ok: bool,
}

/// Which way a network message went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sent,
    Received,
}

/// One message sent or received on a connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetMessage {
    pub direction: Direction,
    /// The connection's peer: a client id on a server, the server (0) on a client.
    pub peer: u64,
    pub channel: u8,
    /// On the profiler's clock.
    pub time: Duration,
    pub bytes: u32,
}

/// A frame and what happened during it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceFrame {
    /// CPU scopes on every thread and the GPU's passes (on [`GPU_THREAD`]).
    pub frame: FrameRecord,
    pub memory: Vec<MemorySample>,
    pub loads: Vec<AssetLoad>,
    pub net: Vec<NetMessage>,
    /// Counters that changed since the frame before (version 2).
    pub counters: Vec<CounterSample>,
}

impl TraceFrame {
    /// A frame with nothing else in it.
    pub fn new(frame: FrameRecord) -> Self {
        Self {
            frame,
            memory: Vec::new(),
            loads: Vec::new(),
            net: Vec::new(),
            counters: Vec::new(),
        }
    }
}

/// A trace: frames, oldest first, and the names of the threads in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capture {
    pub threads: Vec<(u64, String)>,
    pub frames: Vec<TraceFrame>,
}

/// Why a file is not a trace this build reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(pub String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a trace this build reads: {}", self.0)
    }
}

impl std::error::Error for DecodeError {}

mod tag {
    pub const END: u8 = 0x00;
    pub const STRING: u8 = 0x01;
    pub const THREAD: u8 = 0x02;
    pub const FRAME: u8 = 0x10;
    pub const SCOPE: u8 = 0x11;
    pub const GPU: u8 = 0x12;
    pub const MEMORY: u8 = 0x13;
    pub const LOAD: u8 = 0x14;
    pub const NET: u8 = 0x15;
    pub const COUNTER: u8 = 0x16;
}

fn nanos(duration: Duration) -> i64 {
    i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX)
}

fn from_nanos(nanos: i64) -> Result<Duration, DecodeError> {
    u64::try_from(nanos)
        .map(Duration::from_nanos)
        .map_err(|_| DecodeError(format!("a time before the epoch ({nanos} ns)")))
}

struct Writer {
    out: Vec<u8>,
    strings: HashMap<String, u64>,
}

impl Writer {
    fn byte(&mut self, byte: u8) {
        self.out.push(byte);
    }

    fn varint(&mut self, mut value: u64) {
        loop {
            let low = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                self.out.push(low);
                return;
            }
            self.out.push(low | 0x80);
        }
    }

    fn signed(&mut self, value: i64) {
        self.varint(((value << 1) ^ (value >> 63)) as u64);
    }

    /// The id of `text`, written first if it is new.
    fn string(&mut self, text: &str) -> u64 {
        if let Some(id) = self.strings.get(text) {
            return *id;
        }
        let id = self.strings.len() as u64;
        self.byte(tag::STRING);
        self.varint(id);
        self.varint(text.len() as u64);
        self.out.extend_from_slice(text.as_bytes());
        self.strings.insert(text.to_owned(), id);
        id
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    strings: Vec<String>,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, DecodeError> {
        let byte = *self
            .bytes
            .get(self.at)
            .ok_or_else(|| DecodeError("it ends early".into()))?;
        self.at += 1;
        Ok(byte)
    }

    fn varint(&mut self) -> Result<u64, DecodeError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(DecodeError("a number is too long".into()))
    }

    fn signed(&mut self) -> Result<i64, DecodeError> {
        let value = self.varint()?;
        Ok(((value >> 1) as i64) ^ -((value & 1) as i64))
    }

    fn small(&mut self) -> Result<u32, DecodeError> {
        u32::try_from(self.varint()?).map_err(|_| DecodeError("a count is too large".into()))
    }

    fn string_ref(&mut self) -> Result<String, DecodeError> {
        let id = self.varint()?;
        self.strings
            .get(id as usize)
            .cloned()
            .ok_or_else(|| DecodeError(format!("string {id} is used before it is given")))
    }
}

impl Capture {
    /// The capture in the `ACKTRACE` format.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer {
            out: Vec::with_capacity(64 + self.frames.len() * 256),
            strings: HashMap::new(),
        };
        w.out.extend_from_slice(MAGIC);
        w.out.extend_from_slice(&VERSION.to_le_bytes());
        w.out.extend_from_slice(&0u16.to_le_bytes());
        for (thread, name) in &self.threads {
            let name = w.string(name);
            w.byte(tag::THREAD);
            w.varint(*thread);
            w.varint(name);
        }
        let mut previous = 0i64;
        for frame in &self.frames {
            let start = nanos(frame.frame.start);
            w.byte(tag::FRAME);
            w.varint(frame.frame.index);
            w.signed(start - previous);
            w.varint(nanos(frame.frame.duration) as u64);
            previous = start;
            for scope in &frame.frame.scopes {
                let name = w.string(&scope.name);
                let relative = nanos(scope.start) - start;
                if scope.thread == GPU_THREAD && scope.depth == 0 {
                    w.byte(tag::GPU);
                    w.varint(name);
                    w.signed(relative);
                    w.varint(nanos(scope.duration) as u64);
                } else {
                    w.byte(tag::SCOPE);
                    w.varint(scope.thread);
                    w.varint(name);
                    w.signed(relative);
                    w.varint(nanos(scope.duration) as u64);
                    w.varint(u64::from(scope.depth));
                }
            }
            for sample in &frame.memory {
                let name = w.string(&sample.tag);
                w.byte(tag::MEMORY);
                w.varint(name);
                w.signed(sample.live_bytes);
                w.signed(sample.live_allocations);
                w.varint(sample.allocations);
            }
            for load in &frame.loads {
                let path = w.string(&load.path);
                w.byte(tag::LOAD);
                w.varint(path);
                w.varint(load.thread);
                w.signed(nanos(load.start) - start);
                w.varint(nanos(load.duration) as u64);
                w.varint(load.bytes);
                w.byte(u8::from(load.ok));
            }
            for message in &frame.net {
                w.byte(tag::NET);
                w.byte(match message.direction {
                    Direction::Sent => 0,
                    Direction::Received => 1,
                });
                w.varint(message.peer);
                w.byte(message.channel);
                w.signed(nanos(message.time) - start);
                w.varint(u64::from(message.bytes));
            }
            for counter in &frame.counters {
                let name = w.string(&counter.name);
                w.byte(tag::COUNTER);
                w.varint(name);
                w.signed(counter.value);
            }
        }
        w.byte(tag::END);
        w.out
    }

    /// A capture from the `ACKTRACE` format.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < 12 || &bytes[..8] != MAGIC {
            return Err(DecodeError("it does not start with ACKTRACE".into()));
        }
        let version = u16::from_le_bytes([bytes[8], bytes[9]]);
        if version > VERSION {
            return Err(DecodeError(format!(
                "it is version {version}, and this build reads up to {VERSION}"
            )));
        }
        let mut r = Reader {
            bytes,
            at: 12,
            strings: Vec::new(),
        };
        let mut capture = Capture::default();
        let mut start = 0i64;
        loop {
            let record = r.byte()?;
            let frame = capture.frames.last_mut();
            match record {
                tag::END => return Ok(capture),
                tag::STRING => {
                    let id = r.varint()?;
                    if id != r.strings.len() as u64 {
                        return Err(DecodeError(format!("string {id} is out of order")));
                    }
                    let len = r.varint()? as usize;
                    let end =
                        r.at.checked_add(len)
                            .filter(|end| *end <= bytes.len())
                            .ok_or_else(|| DecodeError("a string runs past the end".into()))?;
                    let text = std::str::from_utf8(&bytes[r.at..end])
                        .map_err(|_| DecodeError("a string is not UTF-8".into()))?;
                    r.strings.push(text.to_owned());
                    r.at = end;
                }
                tag::THREAD => {
                    let thread = r.varint()?;
                    let name = r.string_ref()?;
                    capture.threads.push((thread, name));
                }
                tag::FRAME => {
                    let index = r.varint()?;
                    start += r.signed()?;
                    let duration = Duration::from_nanos(r.varint()?);
                    capture.frames.push(TraceFrame::new(FrameRecord {
                        index,
                        start: from_nanos(start)?,
                        duration,
                        scopes: Vec::new(),
                    }));
                }
                tag::SCOPE | tag::GPU | tag::MEMORY | tag::LOAD | tag::NET | tag::COUNTER => {
                    let frame =
                        frame.ok_or_else(|| DecodeError("a record before any frame".into()))?;
                    match record {
                        tag::SCOPE => {
                            let thread = r.varint()?;
                            let name = r.string_ref()?;
                            let at = from_nanos(start + r.signed()?)?;
                            let duration = Duration::from_nanos(r.varint()?);
                            let depth = r.small()?;
                            frame.frame.scopes.push(ScopeRecord {
                                name: Cow::Owned(name),
                                thread,
                                start: at,
                                duration,
                                depth,
                            });
                        }
                        tag::GPU => {
                            let name = r.string_ref()?;
                            let at = from_nanos(start + r.signed()?)?;
                            let duration = Duration::from_nanos(r.varint()?);
                            frame.frame.scopes.push(ScopeRecord {
                                name: Cow::Owned(name),
                                thread: GPU_THREAD,
                                start: at,
                                duration,
                                depth: 0,
                            });
                        }
                        tag::MEMORY => {
                            let name = r.string_ref()?;
                            frame.memory.push(MemorySample {
                                tag: name,
                                live_bytes: r.signed()?,
                                live_allocations: r.signed()?,
                                allocations: r.varint()?,
                            });
                        }
                        tag::LOAD => {
                            let path = r.string_ref()?;
                            let thread = r.varint()?;
                            let at = from_nanos(start + r.signed()?)?;
                            let duration = Duration::from_nanos(r.varint()?);
                            let bytes = r.varint()?;
                            let ok = r.byte()? != 0;
                            frame.loads.push(AssetLoad {
                                path,
                                thread,
                                start: at,
                                duration,
                                bytes,
                                ok,
                            });
                        }
                        tag::COUNTER => {
                            let name = r.string_ref()?;
                            let value = r.signed()?;
                            frame.counters.push(CounterSample { name, value });
                        }
                        _ => {
                            let direction = match r.byte()? {
                                0 => Direction::Sent,
                                1 => Direction::Received,
                                other => {
                                    return Err(DecodeError(format!("{other} is not a direction")));
                                }
                            };
                            let peer = r.varint()?;
                            let channel = r.byte()?;
                            let time = from_nanos(start + r.signed()?)?;
                            let bytes = r.small()?;
                            frame.net.push(NetMessage {
                                direction,
                                peer,
                                channel,
                                time,
                                bytes,
                            });
                        }
                    }
                }
                other => {
                    return Err(DecodeError(format!(
                        "record {other:#04x} at byte {} is not one version {VERSION} has",
                        r.at - 1
                    )));
                }
            }
        }
    }

    /// Writes the capture to `path`.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.encode())
    }

    /// Reads a capture from `path`.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::decode(&bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
    }

    /// The frames' durations, oldest first.
    pub fn frame_durations(&self) -> Vec<Duration> {
        self.frames.iter().map(|f| f.frame.duration).collect()
    }

    /// The time the capture spans, from its first frame's start to its last frame's end.
    pub fn span(&self) -> (Duration, Duration) {
        match (self.frames.first(), self.frames.last()) {
            (Some(first), Some(last)) => {
                (first.frame.start, last.frame.start + last.frame.duration)
            }
            _ => (Duration::ZERO, Duration::ZERO),
        }
    }
}

/// Frame-time percentiles, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameTimes {
    pub frames: usize,
    pub mean_ms: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub worst_ms: f64,
}

/// Frames a second for a frame time in milliseconds (0 for none).
pub fn fps(ms: f64) -> f64 {
    if ms > 0.0 { 1000.0 / ms } else { 0.0 }
}

impl FrameTimes {
    /// The percentiles of `durations` (nearest rank), or `None` for none.
    pub fn of(durations: &[Duration]) -> Option<Self> {
        if durations.is_empty() {
            return None;
        }
        let mut ms: Vec<f64> = durations.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
        ms.sort_by(f64::total_cmp);
        let at = |p: f64| ms[((ms.len() - 1) as f64 * p).round() as usize];
        Some(Self {
            frames: ms.len(),
            mean_ms: ms.iter().sum::<f64>() / ms.len() as f64,
            median_ms: at(0.5),
            p95_ms: at(0.95),
            p99_ms: at(0.99),
            worst_ms: *ms.last().expect("not empty"),
        })
    }

    /// `mean 16.67 ms (60.0 fps), median ..., 99th ..., worst ...`.
    pub fn summary(&self) -> String {
        format!(
            "mean {:.2} ms ({:.1} fps), median {:.2} ms ({:.1} fps), 99th percentile {:.2} ms \
             ({:.1} fps), worst {:.2} ms ({:.1} fps)",
            self.mean_ms,
            fps(self.mean_ms),
            self.median_ms,
            fps(self.median_ms),
            self.p99_ms,
            fps(self.p99_ms),
            self.worst_ms,
            fps(self.worst_ms)
        )
    }
}

/// A scope's (or a GPU pass's) time per frame over a capture.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopeStat {
    pub name: String,
    /// A GPU pass rather than a CPU scope.
    pub gpu: bool,
    /// Its total a frame, averaged over the frames it appeared in.
    pub mean_ms: f64,
    /// The largest total in one frame.
    pub max_ms: f64,
    /// How many frames it appeared in.
    pub frames: usize,
}

/// Every scope's and pass's time per frame, longest first. CPU scopes count only at their
/// outermost (a scope nested in one of the same name is not counted twice).
pub fn scope_stats(frames: &[TraceFrame]) -> Vec<ScopeStat> {
    let mut totals: BTreeMap<(bool, String), (f64, f64, usize)> = BTreeMap::new();
    for frame in frames {
        let mut this: BTreeMap<(bool, &str), f64> = BTreeMap::new();
        for scope in &frame.frame.scopes {
            let gpu = scope.thread == GPU_THREAD;
            *this.entry((gpu, scope.name.as_ref())).or_default() +=
                scope.duration.as_secs_f64() * 1000.0;
        }
        for ((gpu, name), ms) in this {
            let entry = totals.entry((gpu, name.to_owned())).or_default();
            entry.0 += ms;
            entry.1 = entry.1.max(ms);
            entry.2 += 1;
        }
    }
    let mut stats: Vec<ScopeStat> = totals
        .into_iter()
        .map(|((gpu, name), (sum, max, count))| ScopeStat {
            name,
            gpu,
            mean_ms: sum / count as f64,
            max_ms: max,
            frames: count,
        })
        .collect();
    stats.sort_by(|a, b| b.mean_ms.total_cmp(&a.mean_ms).then(a.name.cmp(&b.name)));
    stats
}

/// One scope in two captures.
#[derive(Debug, Clone, PartialEq)]
pub struct Comparison {
    pub name: String,
    pub gpu: bool,
    /// Its mean a frame in the first capture; 0 when it is not there.
    pub a_ms: f64,
    pub b_ms: f64,
}

impl Comparison {
    pub fn delta_ms(&self) -> f64 {
        self.b_ms - self.a_ms
    }

    /// The change as a share of the first capture's time; `None` when it was not there.
    pub fn delta_percent(&self) -> Option<f64> {
        (self.a_ms > 0.0).then(|| self.delta_ms() / self.a_ms * 100.0)
    }
}

/// Every scope and pass in either capture, with its mean a frame in each, the largest change
/// first. Means are over all of each capture's frames, so a scope that appears in half the
/// frames counts half.
pub fn compare(a: &Capture, b: &Capture) -> Vec<Comparison> {
    let per_frame = |capture: &Capture| {
        let frames = capture.frames.len().max(1) as f64;
        scope_stats(&capture.frames)
            .into_iter()
            .map(|s| ((s.gpu, s.name), s.mean_ms * s.frames as f64 / frames))
            .collect::<BTreeMap<_, _>>()
    };
    let (a, b) = (per_frame(a), per_frame(b));
    let mut keys: Vec<&(bool, String)> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut rows: Vec<Comparison> = keys
        .into_iter()
        .map(|key| Comparison {
            name: key.1.clone(),
            gpu: key.0,
            a_ms: a.get(key).copied().unwrap_or(0.0),
            b_ms: b.get(key).copied().unwrap_or(0.0),
        })
        .collect();
    rows.sort_by(|x, y| {
        y.delta_ms()
            .abs()
            .total_cmp(&x.delta_ms().abs())
            .then(x.name.cmp(&y.name))
    });
    rows
}

/// A scope found by [`search`]: its frame's place in the capture and its place in the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub frame: usize,
    pub scope: usize,
}

/// The scopes whose names contain `text`, ignoring case, in the order they appear.
pub fn search(capture: &Capture, text: &str) -> Vec<Hit> {
    let wanted = text.to_lowercase();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    for (f, frame) in capture.frames.iter().enumerate() {
        for (s, scope) in frame.frame.scopes.iter().enumerate() {
            if scope.name.to_lowercase().contains(&wanted) {
                hits.push(Hit { frame: f, scope: s });
            }
        }
    }
    hits
}

/// What part of a timeline is in view: the editor's zoom and pan, kept here so they are
/// tested without a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineView {
    /// The time at the left edge, on the profiler's clock, in seconds.
    pub start: f64,
    /// The time the view spans, in seconds.
    pub span: f64,
}

impl TimelineView {
    /// The shortest span a view zooms to: one microsecond.
    pub const MIN_SPAN: f64 = 1e-6;

    /// A view of the whole of `capture`.
    pub fn whole(capture: &Capture) -> Self {
        let (start, end) = capture.span();
        Self {
            start: start.as_secs_f64(),
            span: (end - start).as_secs_f64().max(Self::MIN_SPAN),
        }
    }

    /// Zooms by `factor` (above 1 zooms in) keeping the time at `at` (0 the left edge, 1 the
    /// right) where it is.
    pub fn zoom(&mut self, factor: f64, at: f64) {
        let at = at.clamp(0.0, 1.0);
        let pivot = self.start + self.span * at;
        self.span = (self.span / factor.max(1e-9)).max(Self::MIN_SPAN);
        self.start = pivot - self.span * at;
    }

    /// Moves the view by `fraction` of its span (negative is earlier).
    pub fn pan(&mut self, fraction: f64) {
        self.start += self.span * fraction;
    }

    /// Where a time falls across the view: 0 the left edge, 1 the right.
    pub fn x_of(&self, seconds: f64) -> f64 {
        (seconds - self.start) / self.span
    }

    /// Centres the view on `[start, start + duration]`, a little wider than it.
    pub fn frame(&mut self, start: f64, duration: f64) {
        self.span = (duration * 1.2).max(Self::MIN_SPAN);
        self.start = start - duration * 0.1;
    }
}

// The recorder.

static RECORDING: AtomicBool = AtomicBool::new(false);

struct Hitch {
    budget: Duration,
    dir: PathBuf,
}

struct Recorder {
    frames: VecDeque<TraceFrame>,
    window: Duration,
    loads: Vec<AssetLoad>,
    net: Vec<NetMessage>,
    /// The last figures each memory tag was sampled at.
    memory: HashMap<&'static str, (i64, i64, u64)>,
    /// Counters that changed since the last frame taken, and each one's last value.
    counters: Vec<CounterSample>,
    counter_values: HashMap<String, i64>,
    hitch: Option<Hitch>,
    /// Hitches end their window here: a later one before it is in the same file.
    hitch_until: Duration,
    saved: Vec<PathBuf>,
    writers: Vec<JoinHandle<()>>,
}

fn recorder() -> MutexGuard<'static, Recorder> {
    static RECORDER: OnceLock<Mutex<Recorder>> = OnceLock::new();
    RECORDER
        .get_or_init(|| {
            Mutex::new(Recorder {
                frames: VecDeque::new(),
                window: Duration::from_secs(10),
                loads: Vec::new(),
                net: Vec::new(),
                memory: HashMap::new(),
                counters: Vec::new(),
                counter_values: HashMap::new(),
                hitch: None,
                hitch_until: Duration::ZERO,
                saved: Vec::new(),
                writers: Vec::new(),
            })
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Starts or stops keeping frames. Starting turns the profiler on (stopping leaves it as it
/// is, since something else may want it) and forgets what an earlier recording kept.
pub fn set_recording(on: bool) {
    if on {
        let mut recorder = recorder();
        recorder.frames.clear();
        recorder.loads.clear();
        recorder.net.clear();
        recorder.memory.clear();
        recorder.counters.clear();
        recorder.counter_values.clear();
        drop(recorder);
        profile::set_enabled(true);
        profile::restart_trace_feed();
    }
    RECORDING.store(on, Ordering::Relaxed);
}

/// Whether frames are being kept.
pub fn is_recording() -> bool {
    RECORDING.load(Ordering::Relaxed)
}

/// How long the recorder keeps frames for (10 seconds by default).
pub fn set_window(window: Duration) {
    let mut recorder = recorder();
    recorder.window = window.max(Duration::from_millis(1));
    trim(&mut recorder);
}

/// Saves the window into `dir` when a frame takes longer than `budget`; `None` stops.
pub fn set_hitch_budget(budget: Option<Duration>, dir: PathBuf) {
    recorder().hitch = budget.map(|budget| Hitch { budget, dir });
}

/// Time on the profiler's clock, what loads and messages are stamped with.
pub fn now() -> Duration {
    profile::now()
}

/// Records a file read: `start` from [`now`] before it, `bytes` read (0 for a failure).
pub fn asset_load(path: &Path, start: Duration, bytes: u64, ok: bool) {
    if !is_recording() {
        return;
    }
    let load = AssetLoad {
        path: path.to_string_lossy().replace('\\', "/"),
        thread: profile::thread_id(),
        start,
        duration: now().saturating_sub(start),
        bytes,
        ok,
    };
    recorder().loads.push(load);
}

/// Records a counter's value (Phase 100A22), filed under the next frame taken if it changed.
/// While recording is off it costs one atomic load.
pub fn counter(name: &str, value: i64) {
    if !is_recording() {
        return;
    }
    let mut recorder = recorder();
    if recorder.counter_values.get(name) == Some(&value) {
        return;
    }
    recorder.counter_values.insert(name.to_owned(), value);
    recorder.counters.retain(|pending| pending.name != name);
    recorder.counters.push(CounterSample {
        name: name.to_owned(),
        value,
    });
}

/// Records a network message sent or received now.
pub fn net_message(direction: Direction, peer: u64, channel: u8, bytes: usize) {
    if !is_recording() {
        return;
    }
    let message = NetMessage {
        direction,
        peer,
        channel,
        time: now(),
        bytes: u32::try_from(bytes).unwrap_or(u32::MAX),
    };
    recorder().net.push(message);
}

/// Files a finished frame (the profiler calls this when the frame is old enough to have its
/// GPU passes).
pub(crate) fn ingest(frame: FrameRecord) {
    if !is_recording() {
        return;
    }
    let memory = crate::memory::is_enabled().then(crate::memory::report);
    let mut recorder = recorder();
    let mut traced = TraceFrame::new(frame);
    traced.loads = std::mem::take(&mut recorder.loads);
    traced.net = std::mem::take(&mut recorder.net);
    traced.counters = std::mem::take(&mut recorder.counters);
    if let Some(report) = memory {
        for tag in report.tags {
            let figures = (tag.live_bytes, tag.live_allocations, tag.allocations);
            if recorder.memory.insert(tag.name, figures) != Some(figures) {
                traced.memory.push(MemorySample {
                    tag: tag.name.to_owned(),
                    live_bytes: tag.live_bytes,
                    live_allocations: tag.live_allocations,
                    allocations: tag.allocations,
                });
            }
        }
    }
    let end = traced.frame.start + traced.frame.duration;
    let over = recorder
        .hitch
        .as_ref()
        .is_some_and(|hitch| traced.frame.duration > hitch.budget);
    let index = traced.frame.index;
    recorder.frames.push_back(traced);
    trim(&mut recorder);
    if over && end > recorder.hitch_until {
        let window = recorder.window;
        recorder.hitch_until = end + window;
        let capture = Capture {
            threads: profile::thread_names(),
            frames: recorder.frames.iter().cloned().collect(),
        };
        let dir = recorder
            .hitch
            .as_ref()
            .map(|h| h.dir.clone())
            .unwrap_or_default();
        let path = dir.join(format!("hitch-{index}.{EXTENSION}"));
        recorder.saved.push(path.clone());
        recorder.writers.retain(|writer| !writer.is_finished());
        let writer = std::thread::Builder::new()
            .name("ackee-trace-writer".into())
            .spawn(move || match capture.save(&path) {
                Ok(()) => crate::log::info!(path = %path.display(), "saved a hitch's trace"),
                Err(error) => {
                    crate::log::warn!(path = %path.display(), %error, "cannot save a hitch's trace")
                }
            });
        if let Ok(writer) = writer {
            recorder.writers.push(writer);
        }
    }
}

fn trim(recorder: &mut Recorder) {
    let Some(newest) = recorder.frames.back() else {
        return;
    };
    let end = newest.frame.start + newest.frame.duration;
    let window = recorder.window;
    while recorder
        .frames
        .front()
        .is_some_and(|oldest| oldest.frame.start + window < end)
    {
        let Some(dropped) = recorder.frames.pop_front() else {
            break;
        };
        carry_counters(dropped.counters, recorder.frames.front_mut());
    }
}

/// A counter is filed when it changes, so the frame it changed in may leave the window while
/// its value still holds: the oldest frame kept takes the dropped frame's counters it has no
/// newer value of, and a trace of the last seconds still says what each counter was.
fn carry_counters(dropped: Vec<CounterSample>, oldest: Option<&mut TraceFrame>) {
    let Some(oldest) = oldest else {
        return;
    };
    for counter in dropped {
        if !oldest.counters.iter().any(|kept| kept.name == counter.name) {
            oldest.counters.insert(0, counter);
        }
    }
}

/// What the recorder holds now, with the thread names.
pub fn capture() -> Capture {
    let frames = recorder().frames.iter().cloned().collect();
    Capture {
        threads: profile::thread_names(),
        frames,
    }
}

/// Files the frames the profiler still holds back, then saves what the recorder holds.
pub fn save(path: &Path) -> std::io::Result<()> {
    profile::flush_trace_feed();
    capture().save(path)
}

/// The hitch files saved so far (written, or being written, on their own threads).
pub fn saved_hitches() -> Vec<PathBuf> {
    recorder().saved.clone()
}

/// Waits for the hitch files being written.
pub fn wait_for_writes() {
    let writers = std::mem::take(&mut recorder().writers);
    for writer in writers {
        let _ = writer.join();
    }
}

/// Forgets the frames kept and the hitches saved, and stops saving hitches (for tests).
#[doc(hidden)]
pub fn reset() {
    RECORDING.store(false, Ordering::Relaxed);
    wait_for_writes();
    let mut recorder = recorder();
    recorder.frames.clear();
    recorder.loads.clear();
    recorder.net.clear();
    recorder.memory.clear();
    recorder.hitch = None;
    recorder.hitch_until = Duration::ZERO;
    recorder.saved.clear();
    recorder.window = Duration::from_secs(10);
}

/// The capture as Chrome trace JSON (`chrome://tracing`, <https://ui.perfetto.dev>): frames and
/// scopes as complete events, loads on their thread, messages as instants on a `net` track and
/// memory tags as counters.
pub fn chrome_trace_json(capture: &Capture) -> String {
    let frames: Vec<FrameRecord> = capture.frames.iter().map(|f| f.frame.clone()).collect();
    let mut names = capture.threads.clone();
    if capture.frames.iter().any(|f| !f.net.is_empty()) {
        names.push((NET_THREAD, "net".to_owned()));
    }
    let mut out = profile::chrome_trace_json_with_names(&frames, &names);
    // Drop the closing `\n]}\n` and add the rest.
    let closing = "\n]}\n";
    if out.ends_with(closing) {
        out.truncate(out.len() - closing.len());
    }
    let mut first = frames.is_empty() && names.is_empty();
    let mut push = |out: &mut String, event: String| {
        if !first {
            out.push_str(",\n");
        }
        first = false;
        out.push_str(&event);
    };
    for frame in &capture.frames {
        for load in &frame.loads {
            push(
                &mut out,
                format!(
                    "{{\"name\":\"load {}\",\"cat\":\"load\",\"ph\":\"X\",\"pid\":1,\"tid\":{},\
                     \"ts\":{},\"dur\":{},\"args\":{{\"bytes\":{},\"ok\":{}}}}}",
                    profile::escape(&load.path),
                    load.thread,
                    load.start.as_micros(),
                    load.duration.as_micros().max(1),
                    load.bytes,
                    load.ok
                ),
            );
        }
        for message in &frame.net {
            let direction = match message.direction {
                Direction::Sent => "sent",
                Direction::Received => "received",
            };
            push(
                &mut out,
                format!(
                    "{{\"name\":\"{direction}\",\"cat\":\"net\",\"ph\":\"i\",\"s\":\"t\",\"pid\":1,\
                     \"tid\":{NET_THREAD},\"ts\":{},\"args\":{{\"peer\":{},\"channel\":{},\
                     \"bytes\":{}}}}}",
                    message.time.as_micros(),
                    message.peer,
                    message.channel,
                    message.bytes
                ),
            );
        }
        for sample in &frame.memory {
            push(
                &mut out,
                format!(
                    "{{\"name\":\"memory {}\",\"cat\":\"memory\",\"ph\":\"C\",\"pid\":1,\"ts\":{},\
                     \"args\":{{\"live_bytes\":{}}}}}",
                    profile::escape(&sample.tag),
                    frame.frame.start.as_micros(),
                    sample.live_bytes
                ),
            );
        }
        for counter in &frame.counters {
            push(
                &mut out,
                format!(
                    "{{\"name\":\"{}\",\"cat\":\"device\",\"ph\":\"C\",\"pid\":1,\"ts\":{},\
                     \"args\":{{\"value\":{}}}}}",
                    profile::escape(&counter.name),
                    frame.frame.start.as_micros(),
                    counter.value
                ),
            );
        }
    }
    out.push_str(closing);
    out
}

/// A one-line description of a capture: frames, span and frame times.
pub fn describe(capture: &Capture) -> String {
    let (start, end) = capture.span();
    let mut text = format!(
        "{} frames over {:.2} s",
        capture.frames.len(),
        (end - start).as_secs_f64()
    );
    if let Some(times) = FrameTimes::of(&capture.frame_durations()) {
        let _ = write!(text, ": {}", times.summary());
    }
    let loads: usize = capture.frames.iter().map(|f| f.loads.len()).sum();
    let messages: usize = capture.frames.iter().map(|f| f.net.len()).sum();
    let _ = write!(text, "; {loads} asset loads, {messages} network messages");
    text
}

/// A counter's range over a capture in words, in the unit its name ends with: megabytes for
/// `_bytes`, a percentage for `_permille`, Apple's names for `thermal_state`.
pub fn describe_counter(name: &str, (low, high, last): (i64, i64, i64)) -> String {
    let value = |v: i64| -> String {
        if name.ends_with("_bytes") {
            format!("{:.0} MB", v as f64 / f64::from(1u32 << 20))
        } else if name.ends_with("_permille") {
            format!("{:.1}%", v as f64 / 10.0)
        } else if name.ends_with("thermal_state") {
            ["nominal", "fair", "serious", "critical"]
                .get(v as usize)
                .map_or_else(|| v.to_string(), |s| (*s).to_owned())
        } else {
            v.to_string()
        }
    };
    if low == high {
        format!("{name}: {}", value(last))
    } else {
        format!(
            "{name}: {} to {} (last {})",
            value(low),
            value(high),
            value(last)
        )
    }
}

/// Each counter in a capture, by name: its lowest, highest and last value.
pub fn counter_ranges(capture: &Capture) -> BTreeMap<String, (i64, i64, i64)> {
    let mut ranges: BTreeMap<String, (i64, i64, i64)> = BTreeMap::new();
    for counter in capture.frames.iter().flat_map(|frame| &frame.counters) {
        ranges
            .entry(counter.name.clone())
            .and_modify(|(low, high, last)| {
                *low = (*low).min(counter.value);
                *high = (*high).max(counter.value);
                *last = counter.value;
            })
            .or_insert((counter.value, counter.value, counter.value));
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(name: &str, thread: u64, start_us: u64, us: u64, depth: u32) -> ScopeRecord {
        ScopeRecord {
            name: Cow::Owned(name.to_owned()),
            thread,
            start: Duration::from_micros(start_us),
            duration: Duration::from_micros(us),
            depth,
        }
    }

    fn sample() -> Capture {
        let frame = |index: u64, start_us: u64, us: u64, physics_us: u64| {
            let mut traced = TraceFrame::new(FrameRecord {
                index,
                start: Duration::from_micros(start_us),
                duration: Duration::from_micros(us),
                scopes: vec![
                    scope("physics", 1, start_us + 10, physics_us, 1),
                    scope("update", 1, start_us + 5, us - 20, 0),
                    scope("cull", 7, start_us + 30, 400, 0),
                    // The render thread files a scope that started before its frame did.
                    scope("draw", 2, start_us.saturating_sub(50), 900, 0),
                    scope("GPU forward", GPU_THREAD, start_us + 2_000, 4_000, 0),
                ],
            });
            traced.memory.push(MemorySample {
                tag: "physics".into(),
                live_bytes: -12,
                live_allocations: 3,
                allocations: 99,
            });
            traced.loads.push(AssetLoad {
                path: "textures/rock.ktx2".into(),
                thread: 7,
                start: Duration::from_micros(start_us + 100),
                duration: Duration::from_micros(250),
                bytes: 1 << 20,
                ok: true,
            });
            traced.net.push(NetMessage {
                direction: Direction::Received,
                peer: 3,
                channel: 1,
                time: Duration::from_micros(start_us + 1),
                bytes: 1200,
            });
            traced.counters.push(CounterSample {
                name: "device.thermal_state".into(),
                value: (index % 4) as i64,
            });
            traced
        };
        Capture {
            threads: vec![(1, "main".into()), (7, "ackee-worker-1".into())],
            frames: vec![
                frame(10, 1_000, 16_667, 3_000),
                frame(11, 17_667, 16_700, 3_100),
            ],
        }
    }

    #[test]
    fn a_capture_round_trips_through_the_file_format() {
        let capture = sample();
        let bytes = capture.encode();
        assert_eq!(&bytes[..8], MAGIC);
        let back = Capture::decode(&bytes).unwrap();
        assert_eq!(back, capture);
        // Names are sent once: the second frame refers to the first frame's strings.
        let once = bytes.windows(7).filter(|w| w == b"physics").count();
        assert_eq!(once, 1, "a name is written once");
        // The file itself only outside Miri, whose isolation refuses the file system; the
        // bytes above are what it would hold.
        if cfg!(miri) {
            return;
        }
        let dir = std::env::temp_dir().join("ackee_trace_round_trip");
        let path = dir.join("capture.ackt");
        capture.save(&path).unwrap();
        assert_eq!(Capture::load(&path).unwrap(), capture);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_one_file_reads_as_one_without_counters() {
        let mut capture = sample();
        for frame in &mut capture.frames {
            frame.counters.clear();
        }
        let mut bytes = capture.encode();
        bytes[8..10].copy_from_slice(&1u16.to_le_bytes());
        assert_eq!(Capture::decode(&bytes).unwrap(), capture);
        // And a file newer than this build is refused by its version.
        bytes[8..10].copy_from_slice(&(VERSION + 1).to_le_bytes());
        assert!(Capture::decode(&bytes).is_err());
    }

    #[test]
    fn counters_are_kept_when_they_change_and_described() {
        let ranges = counter_ranges(&sample());
        assert_eq!(ranges["device.thermal_state"], (2, 3, 3));
        assert_eq!(
            describe_counter("device.thermal_state", ranges["device.thermal_state"]),
            "device.thermal_state: serious to critical (last critical)"
        );
        assert_eq!(
            describe_counter("device.footprint_bytes", (300 << 20, 512 << 20, 400 << 20)),
            "device.footprint_bytes: 300 MB to 512 MB (last 400 MB)"
        );
        assert_eq!(
            describe_counter("device.battery_permille", (734, 734, 734)),
            "device.battery_permille: 73.4%"
        );
        let json = chrome_trace_json(&sample());
        assert!(json.contains("\"name\":\"device.thermal_state\",\"cat\":\"device\",\"ph\":\"C\""));
    }

    #[test]
    fn a_counter_that_changed_before_the_window_is_still_in_it() {
        let mut capture = sample();
        let dropped = std::mem::take(&mut capture.frames[0].counters);
        let mut kept = capture.frames.remove(1);
        kept.counters.clear();
        kept.counters.push(CounterSample {
            name: "device.footprint_bytes".into(),
            value: 7,
        });
        let mut older = dropped.clone();
        older.push(CounterSample {
            name: "device.footprint_bytes".into(),
            value: 5,
        });
        carry_counters(older, Some(&mut kept));
        // The dropped thermal state is carried; the footprint keeps the newer value.
        assert_eq!(kept.counters[0], dropped[0]);
        assert_eq!(
            kept.counters
                .iter()
                .filter(|c| c.name == "device.footprint_bytes")
                .map(|c| c.value)
                .collect::<Vec<_>>(),
            [7]
        );
    }

    #[test]
    fn a_damaged_file_is_refused_not_misread() {
        let bytes = sample().encode();
        assert!(
            Capture::decode(&bytes[..bytes.len() - 1]).is_err(),
            "cut short"
        );
        assert!(Capture::decode(b"NOTATRACE...").is_err());
        let mut newer = bytes.clone();
        newer[8] = 9;
        assert!(
            Capture::decode(&newer)
                .unwrap_err()
                .to_string()
                .contains("version 9")
        );
        let mut unknown = bytes;
        let end = unknown.len() - 1;
        unknown[end] = 0x7e;
        assert!(Capture::decode(&unknown).is_err(), "an unknown record");
    }

    #[test]
    fn percentiles_and_scope_stats_read_a_capture() {
        let capture = sample();
        let times = FrameTimes::of(&capture.frame_durations()).unwrap();
        assert_eq!(times.frames, 2);
        assert!((times.median_ms - 16.7).abs() < 1e-9, "{times:?}");
        assert!((times.worst_ms - 16.7).abs() < 1e-9);
        assert!((fps(times.worst_ms) - 59.88).abs() < 0.01);
        let stats = scope_stats(&capture.frames);
        assert_eq!(stats[0].name, "update");
        let gpu = stats.iter().find(|s| s.gpu).unwrap();
        assert_eq!((gpu.name.as_str(), gpu.frames), ("GPU forward", 2));
        assert!((gpu.mean_ms - 4.0).abs() < 1e-9);
        let physics = stats.iter().find(|s| s.name == "physics").unwrap();
        assert!((physics.mean_ms - 3.05).abs() < 1e-9);
        assert!((physics.max_ms - 3.1).abs() < 1e-9);
    }

    #[test]
    fn two_captures_compare_scope_by_scope() {
        let a = sample();
        let mut b = sample();
        for frame in &mut b.frames {
            frame.frame.scopes[0].duration += Duration::from_millis(2);
            frame.frame.scopes.retain(|s| s.name != "cull");
            frame
                .frame
                .scopes
                .push(scope("new pass", GPU_THREAD, 0, 500, 0));
        }
        let rows = compare(&a, &b);
        assert_eq!(rows[0].name, "physics", "the largest change first");
        assert!((rows[0].delta_ms() - 2.0).abs() < 1e-9);
        assert!((rows[0].delta_percent().unwrap() - 2.0 / 3.05 * 100.0).abs() < 1e-9);
        let new = rows.iter().find(|r| r.name == "new pass").unwrap();
        assert_eq!((new.a_ms, new.delta_percent()), (0.0, None));
        let gone = rows.iter().find(|r| r.name == "cull").unwrap();
        assert!((gone.b_ms, gone.a_ms) == (0.0, 0.4));
    }

    #[test]
    fn search_finds_scopes_by_name_ignoring_case() {
        let capture = sample();
        let hits = search(&capture, "PHYS");
        assert_eq!(
            hits,
            [Hit { frame: 0, scope: 0 }, Hit { frame: 1, scope: 0 }]
        );
        assert!(search(&capture, "").is_empty());
        assert_eq!(search(&capture, "gpu").len(), 2);
    }

    #[test]
    fn the_timeline_zooms_about_the_cursor_and_pans() {
        let mut view = TimelineView::whole(&sample());
        assert!((view.start - 0.001).abs() < 1e-12);
        assert!((view.span - 0.033367).abs() < 1e-12);
        let pivot = view.start + view.span * 0.25;
        view.zoom(4.0, 0.25);
        assert!((view.span - 0.033367 / 4.0).abs() < 1e-12);
        assert!(
            (view.start + view.span * 0.25 - pivot).abs() < 1e-12,
            "the pivot stays"
        );
        let before = view.start;
        view.pan(-0.5);
        assert!((view.start - (before - view.span * 0.5)).abs() < 1e-12);
        view.zoom(1e12, 0.5);
        assert_eq!(view.span, TimelineView::MIN_SPAN);
        view.frame(2.0, 0.010);
        assert!((view.x_of(2.0) - 0.1 / 1.2).abs() < 1e-9);
    }

    #[test]
    fn the_chrome_export_carries_loads_messages_and_memory() {
        let json = chrome_trace_json(&sample());
        assert!(json.starts_with("{\"traceEvents\":["));
        assert!(json.ends_with("\n]}\n"));
        assert!(json.contains("\"name\":\"load textures/rock.ktx2\""));
        assert!(json.contains(&format!("\"tid\":{NET_THREAD}")));
        assert!(json.contains("\"ph\":\"C\""));
        assert!(json.contains("\"name\":\"net\""), "the net track is named");
        assert!(!json.contains(",,"));
    }
}
