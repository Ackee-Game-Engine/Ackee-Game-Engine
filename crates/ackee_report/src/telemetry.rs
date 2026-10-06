//! Telemetry (Phase 29d): how the game runs on players' machines, with their agreement only.
//!
//! **Opt-in.** Nothing is recorded until the player agrees ([`TELEMETRY_CONSENT_SETTING`] is 1),
//! asked separately from crash reports. Withdrawing it deletes what is queued and the install
//! id.
//!
//! **What.** A random install id (a new one if consent is withdrawn and given again), and three
//! events: a session's start (the machine, the GPU, the game and engine versions), each scene
//! load (its path in the assets and how long it took), and a session's end (its length, the
//! frame time at the 50th, 95th and 99th percentiles in ms with the fps they mean, the frames
//! over 50 ms, and the panics caught and devices lost). Nothing personal; nothing the game's
//! simulation ever reads.
//!
//! **How.** Events are appended to `telemetry/queue.jsonl` beside the logs and posted as one
//! JSON batch to the game's endpoint (`[telemetry] endpoint`) on the next start, on a
//! background thread, like crash reports; a batch the endpoint accepts is removed. Never on in
//! headless, parity, replay or test runs: the player turns it on for a player's windowed run.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use serde_json::json;

use crate::send::Consent;

/// The player setting telemetry consent is kept under.
pub const TELEMETRY_CONSENT_SETTING: &str = "privacy.telemetry";

/// The batch format's version.
pub const TELEMETRY_SCHEMA: u32 = 1;

/// Frame times are counted in buckets of this many microseconds...
const BUCKET_US: u64 = 100;
/// ...up to this many buckets (2 s); longer frames go in the last.
const BUCKETS: usize = 20_000;
/// A frame longer than this is a hitch.
const HITCH: Duration = Duration::from_millis(50);

struct Telemetry {
    /// The run may collect at all (a player's windowed run).
    enabled: bool,
    consent: Consent,
    endpoint: Option<String>,
    /// Where the queue and the install id live.
    dir: Option<PathBuf>,
    session: String,
    started: Option<Instant>,
    started_at: Option<SystemTime>,
    /// The session's start was queued.
    begun: bool,
    last_frame: Option<Instant>,
    frames: Vec<u32>,
    frame_count: u64,
    hitches: u64,
    device_losses: u64,
}

static TELEMETRY: Mutex<Telemetry> = Mutex::new(Telemetry {
    enabled: false,
    consent: Consent::Unset,
    endpoint: None,
    dir: None,
    session: String::new(),
    started: None,
    started_at: None,
    begun: false,
    last_frame: None,
    frames: Vec::new(),
    frame_count: 0,
    hitches: 0,
    device_losses: 0,
});
/// Frames are recorded only while this is set: the check every frame makes.
static COLLECTING: AtomicBool = AtomicBool::new(false);
static SENDING_STARTED: AtomicBool = AtomicBool::new(false);

fn telemetry() -> MutexGuard<'static, Telemetry> {
    TELEMETRY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Lets this run collect, keeping its queue and install id in `dir` (beside the logs) and
/// sending to `endpoint` if there is one. The player calls it for a player's windowed run
/// only; everything else stays off whatever the consent says.
pub fn enable_telemetry(dir: &Path, endpoint: Option<&str>) {
    {
        let mut t = telemetry();
        t.enabled = true;
        t.dir = Some(dir.to_owned());
        t.endpoint = endpoint.map(str::to_owned);
        t.session = crate::send::random_id();
        t.started = Some(Instant::now());
        t.started_at = Some(SystemTime::now());
    }
    update();
}

/// The player's consent to telemetry, as the game's settings hold it now.
pub fn set_telemetry_consent(consent: Consent) {
    let withdrawn = {
        let mut t = telemetry();
        let withdrawn = t.consent == Consent::Granted && consent != Consent::Granted;
        t.consent = consent;
        withdrawn
    };
    if withdrawn || consent == Consent::Refused {
        forget();
    }
    update();
}

/// The player's consent to telemetry, as last set.
pub fn telemetry_consent() -> Consent {
    telemetry().consent
}

/// Whether this run collects telemetry with consent and has somewhere to send it, so asking
/// for consent means something.
pub fn telemetry_configured() -> bool {
    let t = telemetry();
    t.enabled && t.endpoint.is_some()
}

/// Starts or stops collecting to match the consent, and on first agreement queues the
/// session's start and sends what earlier sessions queued.
fn update() {
    let (collect, begin) = {
        let mut t = telemetry();
        let collect = t.enabled && t.consent == Consent::Granted;
        let begin = collect && !t.begun;
        if begin {
            t.begun = true;
            t.frames = vec![0; BUCKETS];
        }
        (collect, begin)
    };
    COLLECTING.store(collect, Ordering::Relaxed);
    if begin {
        queue(session_start());
        start_sending();
    }
}

/// Deletes the queue and the install id: what withdrawing consent promises.
fn forget() {
    let dir = telemetry().dir.clone();
    if let Some(dir) = dir {
        let _ = std::fs::remove_file(queue_path(&dir));
        let _ = std::fs::remove_file(dir.join("install_id"));
    }
}

fn queue_path(dir: &Path) -> PathBuf {
    dir.join("queue.jsonl")
}

/// This installation's random id, made on first use and kept beside the queue.
fn install_id(dir: &Path) -> String {
    let path = dir.join("install_id");
    if let Ok(id) = std::fs::read_to_string(&path) {
        let id = id.trim();
        if id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()) {
            return id.to_owned();
        }
    }
    let id = crate::send::random_id();
    let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, &id));
    id
}

/// Appends an event to the queue, stamped with the install, the session and the time.
fn queue(mut event: serde_json::Value) {
    let (dir, session) = {
        let t = telemetry();
        if !(t.enabled && t.consent == Consent::Granted) {
            return;
        }
        match &t.dir {
            Some(dir) => (dir.clone(), t.session.clone()),
            None => return,
        }
    };
    event["install_id"] = json!(install_id(&dir));
    event["session_id"] = json!(session);
    event["time"] = json!(ackee_core::log::rfc3339(SystemTime::now()));
    let line = match serde_json::to_string(&event) {
        Ok(line) => line,
        Err(_) => return,
    };
    let appended = std::fs::create_dir_all(&dir).and_then(|()| {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(queue_path(&dir))?;
        writeln!(file, "{line}")
    });
    if let Err(error) = appended {
        ackee_core::log::debug!(%error, "telemetry was not queued");
    }
}

fn session_start() -> serde_json::Value {
    let run = crate::context::snapshot();
    let system = crate::system::SystemInfo::current();
    json!({
        "event": "session_start",
        "game": { "name": run.game, "version": run.game_version },
        "engine": {
            "version": crate::ENGINE_VERSION,
            "commit": crate::ENGINE_COMMIT,
            "abi_minor": run.abi_minor,
        },
        "system": system,
        "gpu": run.gpu,
    })
}

/// Records a frame: the time since the last call. The engine calls it once a frame; it costs
/// an atomic load when telemetry is off.
pub fn telemetry_frame() {
    if !COLLECTING.load(Ordering::Relaxed) {
        return;
    }
    let now = Instant::now();
    let mut t = telemetry();
    if let Some(last) = t.last_frame.replace(now) {
        let took = now - last;
        let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        let bucket =
            usize::try_from(micros / BUCKET_US).map_or(BUCKETS - 1, |b| b.min(BUCKETS - 1));
        if let Some(count) = t.frames.get_mut(bucket) {
            *count = count.saturating_add(1);
        }
        t.frame_count += 1;
        if took > HITCH {
            t.hitches += 1;
        }
    }
}

/// Records a scene load: its path in the assets and how long it took.
pub fn telemetry_scene_loaded(scene: &str, took: Duration) {
    if !COLLECTING.load(Ordering::Relaxed) {
        return;
    }
    queue(json!({
        "event": "scene_load",
        "scene": scene,
        "load_ms": round(took.as_secs_f64() * 1000.0),
    }));
}

/// Records that the GPU device was lost, for the session's end.
pub(crate) fn telemetry_device_lost() {
    telemetry().device_losses += 1;
}

/// The frame time below which `fraction` of the frames fell, in ms.
fn percentile(frames: &[u32], count: u64, fraction: f64) -> f64 {
    if count == 0 {
        return 0.0;
    }
    let wanted = ((count as f64) * fraction).ceil().max(1.0) as u64;
    let mut seen = 0u64;
    for (bucket, &n) in frames.iter().enumerate() {
        seen += u64::from(n);
        if seen >= wanted {
            // The bucket's middle.
            return (bucket as f64 + 0.5) * BUCKET_US as f64 / 1000.0;
        }
    }
    (BUCKETS as f64) * BUCKET_US as f64 / 1000.0
}

fn round(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn fps(ms: f64) -> f64 {
    if ms > 0.0 { round(1000.0 / ms) } else { 0.0 }
}

/// Queues the session's end. The player calls it as the run finishes; it is sent with the
/// next start's batch.
pub fn end_telemetry_session() {
    if !COLLECTING.load(Ordering::Relaxed) {
        return;
    }
    let event = {
        let t = telemetry();
        let seconds = t
            .started
            .map_or(0.0, |started| started.elapsed().as_secs_f64());
        let p50 = percentile(&t.frames, t.frame_count, 0.50);
        let p95 = percentile(&t.frames, t.frame_count, 0.95);
        let p99 = percentile(&t.frames, t.frame_count, 0.99);
        let (caught, _) = crate::hook::panics();
        json!({
            "event": "session_end",
            "duration_secs": round(seconds),
            "frames": t.frame_count,
            "frame_time_ms": { "p50": round(p50), "p95": round(p95), "p99": round(p99) },
            "fps": { "p50": fps(p50), "p95": fps(p95), "p99": fps(p99) },
            "hitches_over_50ms": t.hitches,
            "module_panics": caught,
            "device_losses": t.device_losses,
        })
    };
    queue(event);
    COLLECTING.store(false, Ordering::Relaxed);
}

fn start_sending() {
    let (endpoint, dir) = {
        let t = telemetry();
        match (&t.endpoint, &t.dir) {
            (Some(endpoint), Some(dir)) => (endpoint.clone(), dir.clone()),
            _ => return,
        }
    };
    if SENDING_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("telemetry".to_owned())
        .spawn(move || {
            if let Err(error) = send_queued(&endpoint, &dir) {
                ackee_core::log::debug!(%error, "telemetry was not sent; it is kept for the next start");
            }
        });
    if spawned.is_err() {
        SENDING_STARTED.store(false, Ordering::SeqCst);
    }
}

/// Posts what earlier sessions queued as one batch, and on acceptance removes those lines
/// (this session's start, queued a moment ago, stays for the next).
pub fn send_queued(endpoint: &str, dir: &Path) -> Result<usize, String> {
    let path = queue_path(dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(0);
    };
    let session = telemetry().session.clone();
    let (earlier, this_session): (Vec<&str>, Vec<&str>) = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .partition(|line| !line.contains(&format!("\"session_id\":\"{session}\"")));
    if earlier.is_empty() {
        return Ok(0);
    }
    let events: Vec<serde_json::Value> = earlier
        .iter()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let body = serde_json::to_vec(&json!({ "schema": TELEMETRY_SCHEMA, "events": events }))
        .map_err(|e| e.to_string())?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent(format!("ackee/{}", crate::ENGINE_VERSION))
        .build()
        .into();
    agent
        .post(endpoint)
        .header("Content-Type", "application/json")
        .send(&body[..])
        .map_err(|error| format!("{endpoint}: {error}"))?;
    let kept: String = this_session
        .iter()
        .map(|line| format!("{line}\n"))
        .collect();
    std::fs::write(&path, kept).map_err(|e| e.to_string())?;
    Ok(events.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_come_from_the_buckets() {
        let mut frames = vec![0u32; BUCKETS];
        // 90 frames of 16.6 ms and 10 of 33.3 ms.
        frames[166] = 90;
        frames[333] = 10;
        assert_eq!(round(percentile(&frames, 100, 0.50)), 16.65);
        assert_eq!(round(percentile(&frames, 100, 0.95)), 33.35);
        assert_eq!(percentile(&frames, 0, 0.5), 0.0);
        assert_eq!(fps(16.65), 60.06);
    }
}
