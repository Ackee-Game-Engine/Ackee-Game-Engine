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
    };
    let ackee = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut lines = Vec::new();
    let mut failed = false;
    for sample in table
        .samples
        .iter()
        .filter(|s| options.only.is_empty() || options.only.contains(&s.name))
    {
        for (check, result) in check_sample(&ackee, options, sample) {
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
            let game = format!("{}_{language}", sample.project_name());
            let executable = match cfg!(target_os = "macos") {
                // On macOS the package is an app bundle.
                true => dist.join(format!("{game}.app/Contents/MacOS/{game}")),
                false => dist.join(format!("{game}{}", std::env::consts::EXE_SUFFIX)),
            };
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
