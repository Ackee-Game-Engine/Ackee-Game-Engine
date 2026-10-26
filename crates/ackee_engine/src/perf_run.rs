//! Performance runs (Phase 85d, ADR 0106): what `ackee perf` writes and how it decides a run
//! regressed.
//!
//! The player, given `--perf-report`, runs a replay or a sequence headless with the profiler
//! on and writes a [`PerfReport`]: frame-time percentiles in milliseconds and frames a second
//! (mean, median, 95th, 99th, worst), and every CPU scope's and GPU pass's mean time a frame.
//! [`compare`] holds a report against a stored baseline: anything slower by more than the
//! threshold (a percentage) and by at least a floor in milliseconds is a [`Regression`]. The
//! JSON and the exit status are all a lab runner needs.

use std::time::Duration;

use ackee_core::profile::FrameRecord;
use ackee_core::trace::{self, FrameTimes, TraceFrame};
use serde::{Deserialize, Serialize};

/// The report's version.
pub const SCHEMA: u32 = 1;

/// Frame-time percentiles in one unit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Percentiles {
    pub mean: f64,
    pub median: f64,
    pub p95: f64,
    pub p99: f64,
    pub worst: f64,
}

/// One scope's or pass's time a frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopeTime {
    pub name: String,
    /// Its mean total a frame over the frames it ran in, in milliseconds.
    pub mean_ms: f64,
    pub max_ms: f64,
    /// The frames it ran in.
    pub frames: usize,
}

/// What a performance run measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfReport {
    pub schema: u32,
    /// What ran: the scene, and the replay or sequence.
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Frames timed, after `warmup` frames that were not.
    pub frames: usize,
    pub warmup: u64,
    /// The GPU and backend it ran on, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<String>,
    /// Frame times in milliseconds, the GPU waited for each frame.
    pub frame_ms: Percentiles,
    /// The same as frames a second (the worst frame is the lowest rate).
    pub fps: Percentiles,
    pub cpu_scopes: Vec<ScopeTime>,
    pub gpu_passes: Vec<ScopeTime>,
}

impl PerfReport {
    /// A report from the frames' wall times (`times`, warm-up included) and the profiler's
    /// frames for the same run (warm-up included; matched to `times` by order).
    pub fn new(
        name: impl Into<String>,
        (width, height): (u32, u32),
        times: &[Duration],
        warmup: u64,
        profiled: &[FrameRecord],
    ) -> Option<Self> {
        let timed = times.get(warmup as usize..).filter(|t| !t.is_empty())?;
        let ms = FrameTimes::of(timed)?;
        let first = profiled.first().map_or(0, |f| f.index);
        let frames: Vec<TraceFrame> = profiled
            .iter()
            .filter(|f| f.index >= first + warmup)
            .cloned()
            .map(TraceFrame::new)
            .collect();
        let (gpu, cpu): (Vec<_>, Vec<_>) =
            trace::scope_stats(&frames).into_iter().partition(|s| s.gpu);
        let times = |stats: Vec<trace::ScopeStat>| {
            stats
                .into_iter()
                .map(|s| ScopeTime {
                    name: s.name,
                    mean_ms: s.mean_ms,
                    max_ms: s.max_ms,
                    frames: s.frames,
                })
                .collect()
        };
        Some(Self {
            schema: SCHEMA,
            name: name.into(),
            width,
            height,
            frames: ms.frames,
            warmup,
            adapter: None,
            frame_ms: Percentiles {
                mean: ms.mean_ms,
                median: ms.median_ms,
                p95: ms.p95_ms,
                p99: ms.p99_ms,
                worst: ms.worst_ms,
            },
            fps: Percentiles {
                mean: trace::fps(ms.mean_ms),
                median: trace::fps(ms.median_ms),
                p95: trace::fps(ms.p95_ms),
                p99: trace::fps(ms.p99_ms),
                worst: trace::fps(ms.worst_ms),
            },
            cpu_scopes: times(cpu),
            gpu_passes: times(gpu),
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a report serializes") + "\n"
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let report: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if report.schema > SCHEMA {
            return Err(format!(
                "the report is schema {}, and this build reads up to {SCHEMA}",
                report.schema
            ));
        }
        Ok(report)
    }

    /// Lines for a terminal: the percentiles as ms and fps, then the longest scopes and passes.
    pub fn summary(&self) -> Vec<String> {
        let mut lines = vec![
            format!(
                "{}: {}x{}, {} frames after {} warm-up{}",
                self.name,
                self.width,
                self.height,
                self.frames,
                self.warmup,
                self.adapter
                    .as_deref()
                    .map(|a| format!(", on {a}"))
                    .unwrap_or_default()
            ),
            format!(
                "mean {:.2} ms ({:.1} fps), median {:.2} ms ({:.1} fps), 99th percentile {:.2} \
                 ms ({:.1} fps), worst {:.2} ms ({:.1} fps)",
                self.frame_ms.mean,
                self.fps.mean,
                self.frame_ms.median,
                self.fps.median,
                self.frame_ms.p99,
                self.fps.p99,
                self.frame_ms.worst,
                self.fps.worst
            ),
        ];
        for (label, list) in [("CPU", &self.cpu_scopes), ("GPU", &self.gpu_passes)] {
            let top: Vec<String> = list
                .iter()
                .take(6)
                .map(|s| format!("{} {:.2} ms", s.name, s.mean_ms))
                .collect();
            if !top.is_empty() {
                lines.push(format!("{label}: {}", top.join(", ")));
            }
        }
        lines
    }
}

/// Something slower than its baseline by more than the threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Regression {
    /// `frame median`, `frame p99`, `cpu physics`, `gpu GPU shadows`.
    pub what: String,
    pub baseline_ms: f64,
    pub now_ms: f64,
}

impl Regression {
    pub fn percent(&self) -> f64 {
        (self.now_ms - self.baseline_ms) / self.baseline_ms * 100.0
    }

    pub fn line(&self) -> String {
        format!(
            "{}: {:.2} ms ({:.1} fps) -> {:.2} ms ({:.1} fps), {:+.1}%",
            self.what,
            self.baseline_ms,
            trace::fps(self.baseline_ms),
            self.now_ms,
            trace::fps(self.now_ms),
            self.percent()
        )
    }
}

/// What counts as a regression.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Threshold {
    /// Slower by more than this share, in percent.
    pub percent: f64,
    /// And by at least this much, so a 0.01 ms scope that doubles is noise, not a regression.
    pub floor_ms: f64,
}

impl Default for Threshold {
    fn default() -> Self {
        Self {
            percent: 10.0,
            floor_ms: 0.1,
        }
    }
}

/// The frame percentiles (mean, median, 99th) and every scope and pass both reports have, held
/// against the baseline: the ones slower by more than the threshold, the worst first. The
/// worst frame alone is not compared, being one frame.
pub fn compare(baseline: &PerfReport, now: &PerfReport, threshold: Threshold) -> Vec<Regression> {
    let mut found = Vec::new();
    let mut check = |what: String, base: f64, now: f64| {
        if base > 0.0
            && now - base >= threshold.floor_ms
            && (now - base) / base * 100.0 > threshold.percent
        {
            found.push(Regression {
                what,
                baseline_ms: base,
                now_ms: now,
            });
        }
    };
    check(
        "frame mean".into(),
        baseline.frame_ms.mean,
        now.frame_ms.mean,
    );
    check(
        "frame median".into(),
        baseline.frame_ms.median,
        now.frame_ms.median,
    );
    check("frame p99".into(), baseline.frame_ms.p99, now.frame_ms.p99);
    for (label, base, current) in [
        ("cpu", &baseline.cpu_scopes, &now.cpu_scopes),
        ("gpu", &baseline.gpu_passes, &now.gpu_passes),
    ] {
        for scope in current {
            if let Some(old) = base.iter().find(|s| s.name == scope.name) {
                check(
                    format!("{label} {}", scope.name),
                    old.mean_ms,
                    scope.mean_ms,
                );
            }
        }
    }
    found.sort_by(|a, b| b.percent().total_cmp(&a.percent()));
    found
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use ackee_core::profile::{GPU_THREAD, ScopeRecord};

    use super::*;

    fn frames(physics_us: u64, count: u64) -> (Vec<Duration>, Vec<FrameRecord>) {
        let times = (0..count)
            .map(|i| Duration::from_micros(16_000 + i * 10))
            .collect();
        let records = (0..count)
            .map(|index| FrameRecord {
                index: 100 + index,
                start: Duration::from_millis(index * 16),
                duration: Duration::from_millis(16),
                scopes: vec![
                    ScopeRecord {
                        name: Cow::Borrowed("physics"),
                        thread: 1,
                        start: Duration::ZERO,
                        duration: Duration::from_micros(physics_us),
                        depth: 0,
                    },
                    ScopeRecord {
                        name: Cow::Borrowed("GPU forward"),
                        thread: GPU_THREAD,
                        start: Duration::ZERO,
                        duration: Duration::from_micros(5_000),
                        depth: 0,
                    },
                ],
            })
            .collect();
        (times, records)
    }

    #[test]
    fn a_report_has_percentiles_as_ms_and_fps_and_skips_the_warm_up() {
        let (times, records) = frames(2_000, 110);
        let report = PerfReport::new("demo", (1920, 1080), &times, 10, &records).unwrap();
        assert_eq!(report.frames, 100);
        assert!(
            (report.frame_ms.median - 16.6).abs() < 1e-9,
            "{:?}",
            report.frame_ms
        );
        assert!((report.frame_ms.worst - 17.09).abs() < 1e-9);
        assert!((report.fps.worst - 1000.0 / 17.09).abs() < 1e-9);
        assert_eq!(report.cpu_scopes[0].name, "physics");
        assert_eq!(
            report.cpu_scopes[0].frames, 100,
            "the warm-up's scopes are left out"
        );
        assert_eq!(report.gpu_passes[0].name, "GPU forward");
        let back = PerfReport::from_json(&report.to_json()).unwrap();
        assert_eq!(back, report);
        assert!(report.summary()[1].contains("fps"));
        assert!(PerfReport::new("none", (1, 1), &times[..5], 10, &records).is_none());
    }

    /// A run made slower on purpose is flagged; the same run is not.
    #[test]
    fn a_regression_is_flagged_on_purpose() {
        let (times, records) = frames(2_000, 60);
        let baseline = PerfReport::new("demo", (1920, 1080), &times, 0, &records).unwrap();
        assert!(compare(&baseline, &baseline, Threshold::default()).is_empty());

        let (times, slow) = frames(3_000, 60);
        let slower: Vec<Duration> = times
            .iter()
            .map(|t| *t + Duration::from_millis(3))
            .collect();
        let now = PerfReport::new("demo", (1920, 1080), &slower, 0, &slow).unwrap();
        let found = compare(&baseline, &now, Threshold::default());
        let what: Vec<&str> = found.iter().map(|r| r.what.as_str()).collect();
        assert_eq!(what[0], "cpu physics", "the largest change first: {what:?}");
        assert!(what.contains(&"frame median") && what.contains(&"frame p99"));
        assert!(
            !what.iter().any(|w| w.starts_with("gpu")),
            "the GPU did not change"
        );
        assert!((found[0].percent() - 50.0).abs() < 1e-9);
        assert!(found[0].line().contains("fps"));

        // A looser threshold lets the frame times through.
        let loose = Threshold {
            percent: 60.0,
            floor_ms: 0.1,
        };
        assert!(compare(&baseline, &now, loose).is_empty());
    }
}
