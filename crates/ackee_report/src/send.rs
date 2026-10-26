//! Sending reports (Phase 29c): through the Sentry protocol, on the next start, with consent.
//!
//! A report is never sent from the run that wrote it — a crashing process is no place for a
//! network request, and a player who has just crashed should not wait on one. On a later start,
//! once the game has a DSN (`[crash] dsn` in `ackee.toml`) and the player has agreed to crash
//! reports, a background thread sends each report an earlier run left: the event, with the
//! minidump, the report and the log as attachments, posted as one Sentry envelope. sentry.io, a
//! self-hosted Sentry and GlitchTip all take it. A report the service accepts is deleted; one it
//! refuses stays for the next start; one older than 30 days is deleted unsent.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use crate::report::{REPORT_FILE, Report, ReportKind};

/// What the player agreed to share. Kept by the game in its player settings
/// ([`CRASH_CONSENT_SETTING`]), where the engine reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Consent {
    /// Not asked yet: nothing is sent.
    #[default]
    Unset,
    Granted,
    Refused,
}

impl Consent {
    /// The consent a player setting holds: 1 granted, 0 refused, no value not asked.
    pub fn from_setting(value: Option<f64>) -> Self {
        match value {
            None => Self::Unset,
            Some(value) if value >= 0.5 => Self::Granted,
            Some(_) => Self::Refused,
        }
    }

    /// The value a player setting keeps for it, or `None` to remove the setting.
    pub fn to_setting(self) -> Option<f64> {
        match self {
            Self::Unset => None,
            Self::Granted => Some(1.0),
            Self::Refused => Some(0.0),
        }
    }
}

/// The player setting crash-report consent is kept under.
pub const CRASH_CONSENT_SETTING: &str = "privacy.crash_reports";

/// Reports older than this are deleted unsent.
const EXPIRES_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// A minidump larger than this is left out of the envelope (the report still goes).
const MAX_MINIDUMP: u64 = 64 << 20;

/// What a DSN names: where to send and the key to send with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dsn {
    scheme: String,
    public_key: String,
    host: String,
    path: String,
    project: String,
    text: String,
}

impl Dsn {
    /// Parses `scheme://public_key[:secret]@host[:port][/path]/project`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = || format!("`{text}` is not a DSN (`https://<key>@<host>/<project>`)");
        let (scheme, rest) = text.split_once("://").ok_or_else(bad)?;
        if scheme != "https" && scheme != "http" {
            return Err(bad());
        }
        let (key, rest) = rest.split_once('@').ok_or_else(bad)?;
        let public_key = key.split(':').next().unwrap_or_default();
        let (host, path) = rest.split_once('/').ok_or_else(bad)?;
        let path = path.trim_end_matches('/');
        let (prefix, project) = match path.rsplit_once('/') {
            Some((prefix, project)) => (format!("/{prefix}"), project),
            None => (String::new(), path),
        };
        if public_key.is_empty() || host.is_empty() || project.is_empty() {
            return Err(bad());
        }
        Ok(Self {
            scheme: scheme.to_owned(),
            public_key: public_key.to_owned(),
            host: host.to_owned(),
            path: prefix,
            project: project.to_owned(),
            text: text.to_owned(),
        })
    }

    /// Where envelopes are posted.
    pub fn envelope_url(&self) -> String {
        format!(
            "{}://{}{}/api/{}/envelope/",
            self.scheme, self.host, self.path, self.project
        )
    }

    fn auth_header(&self) -> String {
        format!(
            "Sentry sentry_version=7, sentry_key={}, sentry_client=ackee/{}",
            self.public_key,
            crate::ENGINE_VERSION
        )
    }
}

struct Sending {
    dsn: Option<Dsn>,
    consent: Consent,
    /// When this process started: only reports from before it are sent.
    since: SystemTime,
}

static SENDING: Mutex<Sending> = Mutex::new(Sending {
    dsn: None,
    consent: Consent::Unset,
    since: SystemTime::UNIX_EPOCH,
});
static STARTED: AtomicBool = AtomicBool::new(false);
/// Held while reports are being sent, so two sends never post the same report.
static SENDING_NOW: Mutex<()> = Mutex::new(());

fn sending() -> MutexGuard<'static, Sending> {
    SENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Names where crash reports go. Called once as the game starts; sending begins when the
/// player's consent is known to be granted.
pub fn configure_sending(dsn: &str) -> Result<(), String> {
    let dsn = Dsn::parse(dsn)?;
    {
        let mut sending = sending();
        sending.dsn = Some(dsn);
        if sending.since == SystemTime::UNIX_EPOCH {
            sending.since = SystemTime::now();
        }
    }
    start_if_ready();
    Ok(())
}

/// The player's consent to crash reports, as the game's settings hold it now. Granting it
/// starts sending the reports earlier runs left, once per run.
pub fn set_crash_consent(consent: Consent) {
    {
        let mut sending = sending();
        sending.consent = consent;
        if sending.since == SystemTime::UNIX_EPOCH {
            sending.since = SystemTime::now();
        }
    }
    start_if_ready();
}

/// The player's consent to crash reports, as last set.
pub fn crash_consent() -> Consent {
    sending().consent
}

/// Whether the game names somewhere to send crash reports, so asking for consent means
/// something.
pub fn sending_configured() -> bool {
    sending().dsn.is_some()
}

/// How many reports earlier runs left that have not been sent: what a game's prompt can
/// mention ("the game closed unexpectedly last time").
pub fn pending_reports() -> u32 {
    let since = {
        let sending = sending();
        if sending.since == SystemTime::UNIX_EPOCH {
            SystemTime::now()
        } else {
            sending.since
        }
    };
    let Some(root) = crate::hook::settings().map(|settings| settings.dir.clone()) else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let count = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|dir| !crate::hook::written_this_run(dir))
        .filter(|dir| {
            std::fs::metadata(dir.join(REPORT_FILE))
                .and_then(|meta| meta.modified())
                .is_ok_and(|written| written < since)
        })
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn start_if_ready() {
    let ready = {
        let sending = sending();
        sending.consent == Consent::Granted && sending.dsn.is_some()
    };
    if ready && crate::installed() && !STARTED.swap(true, Ordering::SeqCst) {
        let spawned = std::thread::Builder::new()
            .name("crash reports".to_owned())
            .spawn(|| {
                let sent = send_pending();
                if sent.sent + sent.failed + sent.expired > 0 {
                    ackee_core::log::info!(
                        sent = sent.sent,
                        failed = sent.failed,
                        expired = sent.expired,
                        "crash reports from earlier runs"
                    );
                }
            });
        if spawned.is_err() {
            STARTED.store(false, Ordering::SeqCst);
        }
    }
}

/// What [`send_pending`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sent {
    pub sent: usize,
    pub failed: usize,
    pub expired: usize,
}

/// Sends every report an earlier run left, now, on this thread; deletes those accepted and
/// those expired. Without a DSN, consent or an installed crash directory it sends nothing.
/// Stops at the first failure, to try again on the next start rather than keep knocking.
pub fn send_pending() -> Sent {
    let _one_at_a_time = SENDING_NOW
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut summary = Sent::default();
    let (dsn, since) = {
        let sending = sending();
        if sending.consent != Consent::Granted {
            return summary;
        }
        match &sending.dsn {
            Some(dsn) => (dsn.clone(), sending.since),
            None => return summary,
        }
    };
    let Some(root) = crate::hook::settings().map(|settings| settings.dir.clone()) else {
        return summary;
    };
    let Ok(entries) = std::fs::read_dir(&root) else {
        return summary;
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|dir| dir.join(REPORT_FILE).is_file())
        .collect();
    dirs.sort();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent(format!("ackee/{}", crate::ENGINE_VERSION))
        .build()
        .into();
    let now = SystemTime::now();
    for dir in dirs {
        let written = std::fs::metadata(dir.join(REPORT_FILE))
            .and_then(|meta| meta.modified())
            .unwrap_or(now);
        // This run's own reports wait for the next start: the ones this process wrote, and
        // any another process (the crash monitor) wrote after sending began.
        if crate::hook::written_this_run(&dir) || written >= since {
            continue;
        }
        if now.duration_since(written).unwrap_or_default() > EXPIRES_AFTER {
            let _ = std::fs::remove_dir_all(&dir);
            summary.expired += 1;
            continue;
        }
        match send_one(&agent, &dsn, &dir) {
            Ok(()) => {
                let _ = std::fs::remove_dir_all(&dir);
                summary.sent += 1;
            }
            Err(error) => {
                ackee_core::log::warn!(%error, "a crash report could not be sent; it is kept for the next start");
                summary.failed += 1;
                break;
            }
        }
    }
    summary
}

fn send_one(agent: &ureq::Agent, dsn: &Dsn, dir: &Path) -> Result<(), String> {
    let json = std::fs::read(dir.join(REPORT_FILE)).map_err(|e| e.to_string())?;
    let report: Report = serde_json::from_slice(&json).map_err(|e| e.to_string())?;
    let minidump = dir.join(crate::MINIDUMP_FILE);
    let minidump = std::fs::metadata(&minidump)
        .ok()
        .filter(|meta| meta.len() <= MAX_MINIDUMP)
        .and_then(|_| std::fs::read(&minidump).ok());
    let body = envelope(dsn, &report, &json, minidump.as_deref())?;
    agent
        .post(dsn.envelope_url())
        .header("X-Sentry-Auth", dsn.auth_header())
        .header("Content-Type", "application/x-sentry-envelope")
        .send(&body[..])
        .map(|_| ())
        .map_err(|error| format!("{}: {error}", dsn.envelope_url()))
}

/// A random id: 32 hexadecimal digits from the standard library's per-process random hash keys
/// and the clock. Event ids, and telemetry's install and session ids.
pub(crate) fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut id = String::with_capacity(32);
    for salt in 0..2u8 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u8(salt);
        hasher.write_u128(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        id.push_str(&format!("{:016x}", hasher.finish()));
    }
    id
}

/// The Sentry event a report becomes: what Sentry groups, searches and shows. A native crash's
/// stack comes from its minidump, which Sentry reads itself.
fn event(report: &Report, id: &str) -> serde_json::Value {
    let (kind, value, mechanism) = match report.kind {
        ReportKind::Panic => (
            "panic",
            report
                .panic
                .as_ref()
                .map_or_else(String::new, |panic| panic.message.clone()),
            "panic",
        ),
        ReportKind::Native => (
            "native crash",
            report.detail.clone().unwrap_or_default(),
            "minidump",
        ),
        ReportKind::DeviceLost => (
            "GPU device lost",
            report.detail.clone().unwrap_or_default(),
            "device_lost",
        ),
    };
    let release = match &report.game.version {
        Some(version) => format!("{}@{version}", report.game.name),
        None => format!("{}@engine-{}", report.game.name, report.engine.commit),
    };
    let gpu = report.gpu.as_ref();
    serde_json::json!({
        "event_id": id,
        "timestamp": report.time,
        "platform": "native",
        "level": "fatal",
        "logger": "ackee",
        "release": release,
        // Sentry's distribution: the build within the release, which `ackee package` stamps
        // (Phase 69d) and the symbols uploaded for it share.
        "dist": report.game.build,
        "tags": {
            "kind": kind,
            "build": report.game.build,
            "engine.version": report.engine.version,
            "engine.commit": report.engine.commit,
            "scene": report.run.scene,
            "gpu.backend": gpu.map(|gpu| gpu.backend.clone()),
            "gpu.tier": gpu.map(|gpu| gpu.tier.clone()),
        },
        "contexts": {
            "os": {
                "name": report.system.os,
                "version": report.system.os_version,
            },
            "device": {
                "arch": report.system.arch,
                "processor_count": report.system.logical_cores,
                "cpu_description": report.system.cpu,
                "memory_size": report.system.memory_mib * (1 << 20),
            },
            "gpu": gpu.map(|gpu| serde_json::json!({
                "name": gpu.adapter,
                "version": gpu.driver_info,
                "driver": gpu.driver,
                "api_type": gpu.backend,
            })),
        },
        "exception": {
            "values": [{
                "type": kind,
                "value": value,
                "mechanism": { "type": mechanism, "handled": false },
            }],
        },
        "extra": {
            "frame": report.run.frame,
            "uptime_secs": report.run.uptime_secs,
            "modules": report.run.modules,
            "caught_panics": report.run.caught_panics,
            "recent_panics": report.run.recent_panics,
            "abi_minor": report.engine.abi_minor,
            "panic_location": report.panic.as_ref().and_then(|panic| panic.location.clone()),
            "panic_thread": report.panic.as_ref().map(|panic| panic.thread.clone()),
        },
    })
}

/// One Sentry envelope: a header, the event, and the attachments.
fn envelope(
    dsn: &Dsn,
    report: &Report,
    report_json: &[u8],
    minidump: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let id = random_id();
    let mut body = Vec::new();
    let mut item = |header: serde_json::Value, payload: &[u8]| -> Result<(), String> {
        serde_json::to_writer(&mut body, &header).map_err(|e| e.to_string())?;
        body.push(b'\n');
        body.extend_from_slice(payload);
        body.push(b'\n');
        Ok(())
    };
    let header = serde_json::json!({
        "event_id": id,
        "dsn": dsn.text,
        "sent_at": ackee_core::log::rfc3339(SystemTime::now()),
    });
    let mut first = serde_json::to_vec(&header).map_err(|e| e.to_string())?;
    first.push(b'\n');
    let event = serde_json::to_vec(&event(report, &id)).map_err(|e| e.to_string())?;
    item(
        serde_json::json!({ "type": "event", "length": event.len() }),
        &event,
    )?;
    item(
        serde_json::json!({
            "type": "attachment",
            "length": report_json.len(),
            "filename": REPORT_FILE,
            "content_type": "application/json",
        }),
        report_json,
    )?;
    let log = report.log_tail.join("\n");
    item(
        serde_json::json!({
            "type": "attachment",
            "length": log.len(),
            "filename": "log.txt",
            "content_type": "text/plain",
        }),
        log.as_bytes(),
    )?;
    if let Some(panic) = &report.panic {
        item(
            serde_json::json!({
                "type": "attachment",
                "length": panic.backtrace.len(),
                "filename": "backtrace.txt",
                "content_type": "text/plain",
            }),
            panic.backtrace.as_bytes(),
        )?;
    }
    if let Some(minidump) = minidump {
        item(
            serde_json::json!({
                "type": "attachment",
                "length": minidump.len(),
                "filename": crate::MINIDUMP_FILE,
                "attachment_type": "event.minidump",
            }),
            minidump,
        )?;
    }
    first.extend_from_slice(&body);
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsns_parse_and_name_the_envelope_endpoint() {
        let dsn = Dsn::parse("https://abc123@o42.ingest.sentry.io/7").unwrap();
        assert_eq!(
            dsn.envelope_url(),
            "https://o42.ingest.sentry.io/api/7/envelope/"
        );
        assert!(dsn.auth_header().contains("sentry_key=abc123"));
        // A self-hosted Sentry under a path, with a port and an old secret key.
        let dsn = Dsn::parse("http://key:secret@crash.example:9000/sentry/12").unwrap();
        assert_eq!(
            dsn.envelope_url(),
            "http://crash.example:9000/sentry/api/12/envelope/"
        );
        for bad in ["", "abc", "ftp://k@h/1", "https://h/1", "https://k@h/"] {
            assert!(Dsn::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn consent_is_a_setting() {
        assert_eq!(Consent::from_setting(None), Consent::Unset);
        assert_eq!(Consent::from_setting(Some(1.0)), Consent::Granted);
        assert_eq!(Consent::from_setting(Some(0.0)), Consent::Refused);
        for consent in [Consent::Unset, Consent::Granted, Consent::Refused] {
            assert_eq!(Consent::from_setting(consent.to_setting()), consent);
        }
    }

    #[test]
    fn random_ids_are_32_hex_digits_and_differ() {
        let (a, b) = (random_id(), random_id());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
