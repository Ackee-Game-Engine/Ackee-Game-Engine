//! `ackee parity`: runs every sample in `samples/parity.toml` in both languages and checks
//! that screenshots and reports are byte-identical, for dynamic and packaged builds.
//!
//! A row with `graphics` hands them to every run it makes in `ACKEE_GRAPHICS`, and a row
//! without has the variable taken away, so a value left in the shell cannot leak into the
//! scenes' own rows.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_project::Project;
use ackee_project::parity::{GRAPH, GRAPHICS_ENV, ParitySample, ParityTable};

/// Gives a run the row's graphics settings, or makes sure it has none; and the pipeline the
/// table is run in (`--pipeline`, ADR 0069), or none, which is the project's.
fn graphics(command: &mut Command, sample: &ParitySample, pipeline: Option<&str>) {
    match sample.graphics_env() {
        Some(settings) => command.env(GRAPHICS_ENV, settings),
        None => command.env_remove(GRAPHICS_ENV),
    };
    let variable = ackee_engine::render::deferred::PIPELINE_ENV;
    match pipeline {
        Some(name) => command.env(variable, name),
        None => command.env_remove(variable),
    };
}

pub struct Options {
    pub samples: PathBuf,
    pub out: PathBuf,
    /// Only these samples (all when empty).
    pub only: Vec<String>,
    /// The pipeline every run draws with (`--pipeline`): `None` for each project's own.
    pub pipeline: Option<String>,
    /// `--device[=<name or UDID>]` (Phases 100A2, 100A27): each sample's projects run on an
    /// iPhone, an iPad or the Simulator and on this machine, within the tier's tolerance.
    pub device: Option<DeviceParity>,
}

/// Where `ackee parity --device` draws, and as whom it signs.
#[derive(Debug, Clone, Default)]
pub struct DeviceParity {
    /// `--device=<name or UDID>`; `None` for the one connected device or booted simulator.
    pub device: Option<String>,
    pub team: Option<String>,
}

/// How far a frame drawn on another GPU may be from this machine's and still be the same
/// frame: the mean error over every channel, in levels of 255, and the share of pixels more
/// than [`TOLERANCE_LEVELS`] levels off in any channel. Two GPUs round a blend, a filtered
/// fetch or a transcendental a level apart here and there; a missing pass or a wrong texture
/// is tens of levels over thousands of pixels.
pub const TOLERANCE_MEAN: f64 = 0.5;
pub const TOLERANCE_LEVELS: u8 = 3;
pub const TOLERANCE_SHARE: f64 = 0.005;

/// How a frame drawn on a device compares with this machine's: the mean error, in levels,
/// and how many pixels are more than [`TOLERANCE_LEVELS`] off.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameDifference {
    pub mean: f64,
    pub off: usize,
    pub pixels: usize,
}

impl FrameDifference {
    pub fn of(
        device: &ackee_engine::asset::ImageData,
        host: &ackee_engine::asset::ImageData,
    ) -> Self {
        let off = device
            .rgba8
            .chunks(4)
            .zip(host.rgba8.chunks(4))
            .filter(|(a, b)| {
                a[..3]
                    .iter()
                    .zip(&b[..3])
                    .any(|(x, y)| x.abs_diff(*y) > TOLERANCE_LEVELS)
            })
            .count();
        Self {
            mean: ackee_engine::render::testing::mean_error(device, host),
            off,
            pixels: device.rgba8.len() / 4,
        }
    }

    pub fn within_tolerance(&self) -> bool {
        self.mean <= TOLERANCE_MEAN && self.off as f64 <= self.pixels as f64 * TOLERANCE_SHARE
    }

    pub fn describe(&self) -> String {
        format!(
            "mean error {:.3} levels, {} of {} pixels more than {TOLERANCE_LEVELS} off ({:.3}%)",
            self.mean,
            self.off,
            self.pixels,
            self.off as f64 * 100.0 / self.pixels.max(1) as f64
        )
    }
}

/// Runs the table and returns a line per check; fails if any check failed.
pub fn run(options: &Options) -> Result<Vec<String>, String> {
    let table = ParityTable::load(&options.samples.join("parity.toml"))?;
    let unknown: Vec<&String> = options
        .only
        .iter()
        .filter(|name| !table.samples.iter().any(|s| &&s.name == name))
        .collect();
    if !unknown.is_empty() {
        return Err(format!("no parity sample named {unknown:?}"));
    }
    std::fs::create_dir_all(&options.out)
        .map_err(|e| format!("cannot create `{}`: {e}", options.out.display()))?;
    // Packaged games run from their own directory, so every path they get is absolute.
    let options = &Options {
        samples: ackee_project::normalize(&options.samples)
            .map_err(|e| format!("`{}`: {e}", options.samples.display()))?,
        out: ackee_project::normalize(&options.out)
            .map_err(|e| format!("`{}`: {e}", options.out.display()))?,
        only: options.only.clone(),
        pipeline: options.pipeline.clone(),
        device: options.device.clone(),
    };
    let ackee = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    let mut failed = false;
    for sample in table
        .samples
        .iter()
        .filter(|s| options.only.is_empty() || options.only.contains(&s.name))
    {
        let checks = match &options.device {
            Some(device) => check_on_device(&ackee, options, sample, device),
            None => check_sample(&ackee, options, sample),
        };
        for (check, result) in checks {
            failed |= result.is_err();
            lines.push(match result {
                Ok(()) => format!("ok    {}: {check}", sample.name),
                Err(error) => format!("FAIL  {}: {check}: {error}", sample.name),
            });
        }
    }
    if failed {
        Err(format!("parity failed:\n{}", lines.join("\n")))
    } else {
        Ok(lines)
    }
}

type Check = (String, Result<(), String>);

fn check_sample(ackee: &Path, options: &Options, sample: &ParitySample) -> Vec<Check> {
    let mut checks = Vec::new();
    let out = &options.out;
    let file = |language: &str, suffix: &str, extension: &str| {
        out.join(format!("{}_{language}{suffix}.{extension}", sample.name))
    };
    let replay = sample.replay_path(&options.samples);

    // Dynamic runs through `ackee run`.
    let languages = sample.languages();
    let mut has_report = false;
    for &language in &languages {
        let dir = sample.project_dir(&options.samples, language);
        has_report = Project::load(&dir).is_ok_and(|p| p.manifest.game.is_some());
        let mut command = Command::new(ackee);
        command
            .arg("run")
            .arg(&dir)
            .args(["--mute", "--no-hot-reload", "--frames"])
            .arg(sample.frames.to_string())
            .arg("--screenshot")
            .arg(file(language, "", "png"));
        if let Some(replay) = &replay {
            command.arg("--replay").arg(replay);
        }
        if has_report {
            command.arg("--report").arg(file(language, "", "json"));
        }
        graphics(&mut command, sample, options.pipeline.as_deref());
        checks.push((format!("run {language}"), status(&mut command)));
    }
    let compare = |checks: &mut Vec<Check>, what: &str, a: PathBuf, b: PathBuf| {
        checks.push((what.to_owned(), identical(&a, &b)));
    };
    // Every language matches the first.
    let reference = languages[0];
    for &language in &languages[1..] {
        let versus = if languages.len() > 2 {
            format!(" ({language} vs {reference})")
        } else {
            String::new()
        };
        compare(
            &mut checks,
            &format!("screenshots match{versus}"),
            file(reference, "", "png"),
            file(language, "", "png"),
        );
        if has_report {
            compare(
                &mut checks,
                &format!("reports match{versus}"),
                file(reference, "", "json"),
                file(language, "", "json"),
            );
        }
    }

    // Packaged runs (the stock player with the module library, or a player with the module
    // linked in) match the dynamic ones.
    let kinds = [("", sample.package), ("static", sample.static_link)];
    for (kind, wanted) in kinds {
        if !wanted {
            continue;
        }
        let suffix = if kind.is_empty() {
            "_packaged".to_owned()
        } else {
            format!("_{kind}")
        };
        let label = if kind.is_empty() { "packaged" } else { kind };
        // Graphs are never linked into a player.
        for &language in languages
            .iter()
            .filter(|&&language| kind.is_empty() || language != GRAPH)
        {
            let dir = sample.project_dir(&options.samples, language);
            let dist = out.join("dist").join(format!(
                "{}_{language}{}",
                sample.name,
                suffix.replace("_packaged", "")
            ));
            let _ = std::fs::remove_dir_all(&dist);
            let mut package = Command::new(ackee);
            package.arg("package").arg(&dir).arg("--out").arg(&dist);
            if !kind.is_empty() {
                package.arg("--static");
            }
            let packaged = status(&mut package);
            let action = if kind.is_empty() {
                "package"
            } else {
                "package static"
            };
            checks.push((format!("{action} {language}"), packaged.clone()));
            if packaged.is_err() {
                continue;
            }
            // The player is named after the project, which a row with `sample` shares with
            // another row; the directory it is packaged into is the row's own.
            let executable = dist.join(format!(
                "{}_{language}{}",
                sample.project_name(),
                std::env::consts::EXE_SUFFIX
            ));
            let mut command = Command::new(&executable);
            command
                .current_dir(&dist)
                .args(["--mute", "--frames"])
                .arg(sample.frames.to_string())
                .args(["--save-dir", "saves", "--screenshot"])
                .arg(file(language, &suffix, "png"));
            if let Some(replay) = &replay {
                command.arg("--replay").arg(replay);
            }
            if has_report {
                command.arg("--report").arg(file(language, &suffix, "json"));
            }
            graphics(&mut command, sample, options.pipeline.as_deref());
            checks.push((format!("run {label} {language}"), status(&mut command)));
            compare(
                &mut checks,
                &format!("{label} {language} screenshot matches"),
                file(language, &suffix, "png"),
                file(language, "", "png"),
            );
            if has_report {
                compare(
                    &mut checks,
                    &format!("{label} {language} report matches"),
                    file(language, &suffix, "json"),
                    file(language, "", "json"),
                );
            }
        }
    }
    checks
}

/// A sample's frame drawn on a device and on this machine (Phase 100A2), with the same tier:
/// the Simulator draws the Downlevel tier, so this machine does too for it; a device draws
/// Full where its GPU can, as this machine does. The device's replay, if the row has one, goes
/// to its Documents first. In each language, and with the game's report of the run, which is
/// this machine's byte for byte (100A27).
fn check_on_device(
    ackee: &Path,
    options: &Options,
    sample: &ParitySample,
    device: &DeviceParity,
) -> Vec<Check> {
    let picked = crate::device_run::list().and_then(|(devices, _)| {
        crate::device_run::pick(&devices, device.device.as_deref()).cloned()
    });
    let picked = match picked {
        Ok(picked) => picked,
        Err(error) => return vec![("find the device".into(), Err(error))],
    };
    sample
        .languages()
        .into_iter()
        // A graph game has no module to link into an iOS build.
        .filter(|&language| language != GRAPH)
        .flat_map(|language| check_language(ackee, options, sample, device, &picked, language))
        .collect()
}

/// [`check_on_device`] for one language's project.
fn check_language(
    ackee: &Path,
    options: &Options,
    sample: &ParitySample,
    device: &DeviceParity,
    picked: &crate::device_run::AppleDevice,
    language: &str,
) -> Vec<Check> {
    let mut checks = Vec::new();
    let dir = sample.project_dir(&options.samples, language);
    let tier = match picked.kind {
        crate::device_run::Kind::Simulator => Some("downlevel"),
        crate::device_run::Kind::Device => None,
    };
    let named = |suffix: &str| format!("{}_{language}_{suffix}", sample.name);
    let (shot, report) = (named("device.png"), named("device.json"));
    let host_shot = options.out.join(named("host.png"));
    let host_report = options.out.join(named("host.json"));
    let has_report = Project::load(&dir).is_ok_and(|p| p.manifest.game.is_some());
    let replay = sample.replay_path(&options.samples);
    let tiered = |command: &mut Command| {
        graphics(command, sample, options.pipeline.as_deref());
        match tier {
            Some(tier) => command.env("ACKEE_RENDER_TIER", tier),
            None => command.env_remove("ACKEE_RENDER_TIER"),
        };
    };

    let mut host = Command::new(ackee);
    host.arg("run")
        .arg(&dir)
        .args(["--mute", "--no-hot-reload", "--frames"])
        .arg(sample.frames.to_string())
        .arg("--screenshot")
        .arg(&host_shot);
    if let Some(replay) = &replay {
        host.arg("--replay").arg(replay);
    }
    if has_report {
        host.arg("--report").arg(&host_report);
    }
    tiered(&mut host);
    // With the on-screen controls and the fog a phone draws.
    host.env("ACKEE_TOUCH_DEVICE", "on")
        .env("ACKEE_COARSE_FOG", "on");
    checks.push((format!("run {language} here"), status(&mut host)));

    let mut on_device = Command::new(ackee);
    on_device
        .arg("run")
        .arg(&dir)
        .arg(format!("--device={}", picked.udid))
        .args(["--pull", &shot]);
    if has_report {
        on_device.args(["--pull", &report]);
    }
    if let Some(team) = &device.team {
        on_device.args(["--team", team]);
    }
    if let Some(replay) = &replay {
        on_device.arg("--push").arg(replay);
    }
    on_device
        .args(["--", "--mute", "--frames"])
        .arg(sample.frames.to_string())
        .args(["--screenshot", &shot]);
    if let Some(name) = replay.as_ref().and_then(|replay| replay.file_name()) {
        on_device.arg("--replay").arg(name);
    }
    if has_report {
        on_device.args(["--report", &report]);
    }
    tiered(&mut on_device);
    let ran = status(&mut on_device);
    let ran_ok = ran.is_ok();
    checks.push((format!("run {language} on {}", picked.name), ran));
    if !ran_ok {
        return checks;
    }

    let pulled = Project::load(&dir).map(|project| {
        crate::package::default_dist(&project)
            .join(format!("{}-ios", project.manifest.project.name))
            .join("pulled")
    });
    // What the game wrote there, kept beside this machine's.
    let keep = |file: &str| -> Result<PathBuf, String> {
        let pulled = pulled.clone()?.join(file);
        let kept = options.out.join(file);
        std::fs::copy(&pulled, &kept)
            .map_err(|e| format!("cannot copy `{}`: {e}", pulled.display()))?;
        Ok(kept)
    };
    let compared = keep(&shot).and_then(|kept| {
        let load = |path: &Path| {
            ackee_engine::asset::load_image(path).map_err(|e| format!("`{}`: {e}", path.display()))
        };
        let (on_device, here) = (load(&kept)?, load(&host_shot)?);
        if (on_device.width, on_device.height) != (here.width, here.height) {
            return Err(format!(
                "the device drew {}x{} and this machine {}x{}",
                on_device.width, on_device.height, here.width, here.height
            ));
        }
        let difference = FrameDifference::of(&on_device, &here);
        println!("{}: {}", sample.name, difference.describe());
        if difference.within_tolerance() {
            Ok(())
        } else {
            Err(format!("outside the tolerance: {}", difference.describe()))
        }
    });
    checks.push((
        format!(
            "the {language} frame matches this machine's{}",
            tier.map_or(String::new(), |tier| format!(" ({tier} tier)"))
        ),
        compared,
    ));
    if has_report {
        checks.push((
            format!("the {language} report matches this machine's"),
            keep(&report).and_then(|kept| identical(&kept, &host_report)),
        ));
    }
    checks
}

fn status(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = command
        .output()
        .map_err(|e| format!("cannot run `{program}`: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let tail: Vec<&str> = stderr.lines().rev().take(5).collect();
    Err(format!(
        "`{program}` exited with {}: {}",
        output.status,
        tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}

fn identical(a: &Path, b: &Path) -> Result<(), String> {
    let read = |path: &Path| std::fs::read(path).map_err(|e| format!("`{}`: {e}", path.display()));
    if read(a)? == read(b)? {
        Ok(())
    } else {
        Err(format!("`{}` and `{}` differ", a.display(), b.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::asset::ImageData;

    fn image(pixels: &[[u8; 4]]) -> ImageData {
        ImageData {
            width: pixels.len() as u32,
            height: 1,
            rgba8: pixels.iter().flatten().copied().collect(),
        }
    }

    #[test]
    fn a_device_frame_a_level_off_matches_and_a_missing_pass_does_not() {
        let here = image(&[[100, 100, 100, 255]; 1000]);
        // Rounded a level apart here and there: the same frame.
        let mut close = vec![[100, 100, 100, 255]; 1000];
        for pixel in close.iter_mut().step_by(7) {
            *pixel = [101, 99, 100, 255];
        }
        let difference = FrameDifference::of(&image(&close), &here);
        assert_eq!(difference.off, 0);
        assert!(difference.within_tolerance(), "{}", difference.describe());
        // A pass missing over a tenth of the frame: not the same frame.
        let mut missing = vec![[100, 100, 100, 255]; 1000];
        for pixel in missing.iter_mut().take(100) {
            *pixel = [20, 20, 20, 255];
        }
        let difference = FrameDifference::of(&image(&missing), &here);
        assert_eq!(difference.off, 100);
        assert!(!difference.within_tolerance(), "{}", difference.describe());
    }
}
