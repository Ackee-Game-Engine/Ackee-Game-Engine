//! `ackee perf` and `ackee trace` (Phase 85a and 85d, ADR 0106).
//!
//! `ackee perf` builds the project's module for release, runs its scene headless in the player
//! on a replay or a sequence with `--perf-report`, prints the frame-time percentiles as ms and
//! fps with the longest CPU scopes and GPU passes, and writes the report as JSON. Given a
//! `--baseline`, it holds the run against it and exits with status 3 when anything regressed
//! by more than `--threshold` percent: what a lab runner needs. `ackee perf --compare a b`
//! compares two stored reports without running anything.
//!
//! `ackee trace` reads `.ackt` traces: `info` describes one, `export` writes Chrome trace JSON
//! (`chrome://tracing`, Perfetto), and `compare` lists every scope's change between two.

use std::path::{Path, PathBuf};

use ackee_engine::core::trace::{self, Capture};
use ackee_engine::perf_run::{self, PerfReport, Threshold};
use ackee_project::Project;

/// The exit status of a run that regressed.
pub const REGRESSED: i32 = 3;

fn threshold(parsed: &crate::Parsed) -> Result<Threshold, String> {
    let mut threshold = Threshold::default();
    if let Some(text) = parsed.value("--threshold") {
        threshold.percent = text
            .trim_end_matches('%')
            .parse()
            .ok()
            .filter(|p: &f64| *p >= 0.0 && p.is_finite())
            .ok_or_else(|| format!("--threshold takes a percentage, not `{text}`"))?;
    }
    if let Some(text) = parsed.value("--floor-ms") {
        threshold.floor_ms = text
            .parse()
            .ok()
            .filter(|f: &f64| *f >= 0.0 && f.is_finite())
            .ok_or_else(|| format!("--floor-ms takes milliseconds, not `{text}`"))?;
    }
    Ok(threshold)
}

fn load_report(path: &Path) -> Result<PerfReport, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    PerfReport::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Prints the comparison and exits with [`REGRESSED`] when anything regressed.
fn judge(baseline: &PerfReport, now: &PerfReport, threshold: Threshold, json: bool) {
    let found = perf_run::compare(baseline, now, threshold);
    if json {
        let value = serde_json::json!({
            "threshold_percent": threshold.percent,
            "floor_ms": threshold.floor_ms,
            "regressions": found,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    } else if found.is_empty() {
        println!(
            "no regression over {:.1}% against {} (frame median {:.2} ms ({:.1} fps) -> {:.2} \
             ms ({:.1} fps))",
            threshold.percent,
            baseline.name,
            baseline.frame_ms.median,
            baseline.fps.median,
            now.frame_ms.median,
            now.fps.median
        );
    } else {
        println!(
            "{} regressions over {:.1}%:",
            found.len(),
            threshold.percent
        );
        for regression in &found {
            println!("  {}", regression.line());
        }
    }
    if !found.is_empty() {
        std::process::exit(REGRESSED);
    }
}

pub fn cmd_perf(args: &[String]) -> Result<(), String> {
    let parsed = crate::parse(
        args,
        &["--compare", "--json", "--debug"],
        &[
            "--replay",
            "--sequence",
            "--frames",
            "--warmup",
            "--size",
            "--out",
            "--baseline",
            "--threshold",
            "--floor-ms",
            "--cvar",
        ],
    )?;
    let threshold = threshold(&parsed)?;
    if parsed.has("--compare") {
        let [baseline, now] = parsed.positional.as_slice() else {
            return Err(
                "ackee perf --compare takes two reports: the baseline, then the run".into(),
            );
        };
        let (baseline, now) = (
            load_report(Path::new(baseline))?,
            load_report(Path::new(now))?,
        );
        judge(&baseline, &now, threshold, parsed.has("--json"));
        return Ok(());
    }
    if parsed.value("--replay").is_some() == parsed.value("--sequence").is_some() {
        return Err("ackee perf plays a replay (--replay) or a fly-through (--sequence)".into());
    }
    let project = Project::load(&parsed.project_dir()?)?;
    let game = project
        .manifest
        .game
        .as_ref()
        .ok_or("ackee perf needs a project with a [game] scene")?;
    // Release, as `ackee render` does: a measurement wants the module as it ships.
    let profile = match parsed.has("--debug") {
        true => crate::builder::Profile::Debug,
        false => crate::builder::Profile::Release,
    };
    let module = crate::builder::build_profile(&project, profile)?;
    let player = crate::paths::player_executable()?;
    let out = parsed
        .value("--out")
        .map(PathBuf::from)
        .unwrap_or_else(|| project.dir.join("perf").join("report.json"));
    let screenshot = out.with_extension("png");
    let mut command = std::process::Command::new(&player);
    if let Some(module) = &module {
        command.arg("--module").arg(module);
    }
    crate::graph_arguments(&mut command, &project);
    command.args(["--no-hot-reload", "--mute"]);
    command.arg("--project").arg(project.manifest_path());
    command.arg("--scene").arg(project.dir.join(&game.scene));
    if let Some(replay) = parsed.value("--replay") {
        command.arg("--replay").arg(replay);
    }
    if let Some(sequence) = parsed.value("--sequence") {
        command.args(["--sequence", sequence]);
    }
    let warmup = parsed.value("--warmup").unwrap_or("60");
    command.args([
        "--headless-size",
        parsed.value("--size").unwrap_or("1920x1080"),
        "--frames",
        parsed.value("--frames").unwrap_or("600"),
        "--frame-times",
        warmup,
    ]);
    for (name, value) in &parsed.options {
        if name == "--cvar"
            && let Some(value) = value
        {
            command.args(["--cvar", value]);
        }
    }
    command.arg("--screenshot").arg(&screenshot);
    command.arg("--perf-report").arg(&out);
    let output = command
        .output()
        .map_err(|e| format!("failed to start {}: {e}", player.display()))?;
    if !output.status.success() {
        return Err(format!(
            "the player exited with {}:\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let report = load_report(&out)?;
    if parsed.has("--json") && parsed.value("--baseline").is_none() {
        print!("{}", report.to_json());
    } else {
        for line in report.summary() {
            println!("{line}");
        }
        println!("wrote {}", out.display());
    }
    if let Some(baseline) = parsed.value("--baseline") {
        judge(
            &load_report(Path::new(baseline))?,
            &report,
            threshold,
            parsed.has("--json"),
        );
    }
    Ok(())
}

pub fn cmd_trace(args: &[String]) -> Result<(), String> {
    let (verb, rest) = args
        .split_first()
        .ok_or("ackee trace info|export|compare <file.ackt>...")?;
    let parsed = crate::parse(rest, &[], &["--out", "--top"])?;
    let load =
        |path: &str| Capture::load(Path::new(path)).map_err(|e| format!("cannot read {path}: {e}"));
    match (verb.as_str(), parsed.positional.as_slice()) {
        ("info", [path]) => {
            let capture = load(path)?;
            println!("{path}: {}", trace::describe(&capture));
            // The device's heat, battery and memory, where the trace has them (Phase 100A22).
            for (name, range) in trace::counter_ranges(&capture) {
                println!("  {}", trace::describe_counter(&name, range));
            }
            let top: usize = parsed
                .value("--top")
                .map_or(Ok(10), str::parse)
                .map_err(|_| "--top takes a number")?;
            for stat in trace::scope_stats(&capture.frames).into_iter().take(top) {
                println!(
                    "  {}{} {:.3} ms a frame (worst {:.3} ms, in {} frames)",
                    if stat.gpu { "[gpu] " } else { "" },
                    stat.name,
                    stat.mean_ms,
                    stat.max_ms,
                    stat.frames
                );
            }
            Ok(())
        }
        ("export", [path]) => {
            let capture = load(path)?;
            let out = parsed
                .value("--out")
                .map(PathBuf::from)
                .unwrap_or_else(|| Path::new(path).with_extension("json"));
            std::fs::write(&out, trace::chrome_trace_json(&capture))
                .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
            println!(
                "wrote {} (open it in chrome://tracing or ui.perfetto.dev)",
                out.display()
            );
            Ok(())
        }
        ("compare", [a, b]) => {
            let (first, second) = (load(a)?, load(b)?);
            println!("{a}: {}", trace::describe(&first));
            println!("{b}: {}", trace::describe(&second));
            let top: usize = parsed
                .value("--top")
                .map_or(Ok(20), str::parse)
                .map_err(|_| "--top takes a number")?;
            for row in trace::compare(&first, &second).into_iter().take(top) {
                let percent = row
                    .delta_percent()
                    .map_or("new".to_owned(), |p| format!("{p:+.1}%"));
                println!(
                    "  {}{} {:.3} -> {:.3} ms a frame ({:+.3} ms, {percent})",
                    if row.gpu { "[gpu] " } else { "" },
                    row.name,
                    row.a_ms,
                    row.b_ms,
                    row.delta_ms()
                );
            }
            Ok(())
        }
        _ => Err(
            "usage: ackee trace info <file.ackt> [--top N] | export <file.ackt> [--out f.json] \
             | compare <a.ackt> <b.ackt> [--top N]"
                .into(),
        ),
    }
}
