//! `ackee shaders check`: every engine shader compiled and validated by naga at every feature
//! set the renderer builds it with (Phase 92c), each mistake reported at the file, line and
//! column that holds it.

use std::path::PathBuf;

use ackee_engine::render::shader::{ShaderSources, checked_feature_sets, shader_names};

pub fn cmd_shaders(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        return Err("expected `ackee shaders check`".into());
    };
    if action != "check" {
        return Err(format!("unknown shaders command `{action}`"));
    }
    let parsed = crate::parse(rest, &[], &["--dir", "--features"])?;
    let sources = match parsed.value("--dir") {
        Some(dir) => ShaderSources::Directory(PathBuf::from(dir)),
        None => ShaderSources::development_dir()
            .map_or(ShaderSources::Builtin, ShaderSources::Directory),
    };
    let features: Option<Vec<String>> = parsed.value("--features").map(|list| {
        let mut features: Vec<String> = list
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(str::to_owned)
            .collect();
        if !features
            .iter()
            .any(|f| f == "TIER_FULL" || f == "TIER_DOWNLEVEL")
        {
            features.push("TIER_FULL".into());
        }
        features
    });
    let names: Vec<String> = match parsed.positional.is_empty() {
        true => shader_names(),
        false => parsed
            .positional
            .iter()
            .map(|n| match n.strip_suffix(".wesl") {
                Some(stem) => format!("{stem}.wgsl"),
                None if n.ends_with(".wgsl") => n.clone(),
                None => format!("{n}.wgsl"),
            })
            .collect(),
    };
    let report = check(&sources, &names, features.as_deref());
    for line in &report.errors {
        println!("{line}");
    }
    println!(
        "{} builds of {} shaders checked, {} with errors",
        report.builds,
        names.len(),
        report.errors.len()
    );
    match report.errors.is_empty() {
        true => Ok(()),
        false => Err(format!("{} shader builds have errors", report.errors.len())),
    }
}

pub struct Report {
    pub builds: usize,
    /// `file:line:column: message (shader [features])`, one a failing build.
    pub errors: Vec<String>,
}

/// Checks each shader at `features`, or at every set the renderer builds it with.
pub fn check(sources: &ShaderSources, names: &[String], features: Option<&[String]>) -> Report {
    let mut report = Report {
        builds: 0,
        errors: Vec::new(),
    };
    for name in names {
        let sets: Vec<Vec<&str>> = match features {
            Some(features) => vec![features.iter().map(String::as_str).collect()],
            None => checked_feature_sets(name)
                .into_iter()
                .map(|set| set.to_vec())
                .collect(),
        };
        for set in sets {
            report.builds += 1;
            if let Err(error) = sources.check(name, &set, &[]) {
                report.errors.push(format!("{error} ({name} {set:?})"));
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A type error in a module two imports deep is reported at that module's line.
    #[test]
    fn a_type_error_two_imports_deep_is_reported_at_its_modules_line() {
        let dir = std::env::temp_dir().join(format!("ackee-cli-shaders-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(
            dir.join("lib/deep.wesl"),
            "// Two imports down.\nfn deep() -> f32 {\n    let x: f32 = 1u;\n    return x;\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("lib/mid.wesl"),
            "import package::lib::deep::deep;\nfn mid() -> f32 { return deep(); }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("top.wesl"),
            "import package::lib::mid::mid;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(mid()); }\n",
        )
        .unwrap();
        let sources = ShaderSources::Directory(dir.clone());
        let report = check(&sources, &["top.wgsl".into()], Some(&["TIER_FULL".into()]));
        assert_eq!(report.builds, 1);
        assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
        assert!(
            report.errors[0].starts_with("lib/deep.wesl:3:"),
            "{:?}",
            report.errors
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
