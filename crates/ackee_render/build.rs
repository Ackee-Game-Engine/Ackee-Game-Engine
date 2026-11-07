//! Compiles the built-in WESL shaders when the crate is built (ADR 0124), so that a renderer
//! starting up reads their WGSL rather than running `wesl` for every shader.
//!
//! For each shader in `src/shaders` this works out which features its WGSL can depend on (the
//! names the `@if` conditions of every module it can reach name), and compiles it with
//! `src/shader/modules.rs`, the run-time compiler itself, at every feature set the renderer can
//! ask for (`src/shader/features.rs`) as seen through those names. What it writes to `OUT_DIR`
//! is each compile taken apart: the module texts it wrote (each once, however many compiles
//! wrote it), and per compile the hoisted directives, the files read and which texts follow in
//! what order. `src/shader/precompiled.rs` puts a compile back together from them; the result is
//! the `Compiled` the run-time compiler gives, byte for byte, which `tests/wesl.rs` checks for
//! every shader and feature set.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

// The run-time compiler and the feature lists, as they are; this file supplies what
// `modules.rs` names as `super::ShaderError`.
#[allow(dead_code)]
#[path = "src/shader/modules.rs"]
mod modules;

#[allow(dead_code)]
#[path = "src/shader/features.rs"]
mod features;

/// See `ackee_render::shader::ShaderError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderError {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, out);
        } else {
            out.push(path);
        }
    }
}

/// One module's text as a compile wrote it, with the 1-based line in the file of each line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Segment {
    file: usize,
    text: String,
    numbers: Vec<u32>,
}

struct Plan {
    module: usize,
    features: Vec<String>,
    directives: Vec<String>,
    files: Vec<usize>,
    hashes: Vec<u64>,
    segments: Vec<usize>,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shaders");
    println!("cargo:rerun-if-changed=src/shader/modules.rs");
    println!("cargo:rerun-if-changed=src/shader/features.rs");

    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let root = manifest.join("src/shaders");
    let mut paths = Vec::new();
    walk(&root, &mut paths);
    // Every WESL module by its name under `src/shaders`, as `BUILTIN_SHADERS` names it.
    let sources: BTreeMap<String, String> = paths
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "wesl"))
        .map(|p| {
            let name = p
                .strip_prefix(&root)
                .expect("under src/shaders")
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(p)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()));
            (name, text)
        })
        .collect();
    let names: Vec<&str> = sources.keys().map(String::as_str).collect();
    let index = |file: &str| {
        names
            .binary_search(&file)
            .unwrap_or_else(|_| panic!("`{file}` is not a built-in module"))
    };
    let load = |file: &str| -> Result<String, String> {
        sources
            .get(file)
            .cloned()
            .ok_or_else(|| format!("no shader named `{file}`"))
    };

    // What each module's conditions name, and the modules it can import.
    let mut outlines: HashMap<&str, (Vec<String>, Vec<String>)> = HashMap::new();
    for (name, text) in &sources {
        let outline = modules::outline(text, &|f| sources.contains_key(f))
            .unwrap_or_else(|e| panic!("{name}:{}: {}", e.line, e.message));
        outlines.insert(name.as_str(), outline);
    }

    let mut relevant: Vec<(usize, Vec<String>)> = Vec::new();
    let mut plans: Vec<Plan> = Vec::new();
    let mut segments: Vec<Segment> = Vec::new();
    let mut segment_index: HashMap<Segment, usize> = HashMap::new();
    for module in &names {
        if module.starts_with("common/") || *module == "clustered/common.wesl" {
            continue;
        }
        let request = format!("{}.wgsl", module.trim_end_matches(".wesl"));
        // The names any module the shader can reach tests.
        let mut reach: Vec<&str> = vec![*module];
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut tested: BTreeSet<String> = BTreeSet::new();
        while let Some(file) = reach.pop() {
            if !seen.insert(file) {
                continue;
            }
            let Some((conditions, imports)) = outlines.get(file) else {
                continue;
            };
            tested.extend(conditions.iter().cloned());
            reach.extend(imports.iter().map(String::as_str));
        }
        relevant.push((index(module), tested.iter().cloned().collect()));

        let fixed: &[&str] = features::SHADER_FEATURES
            .iter()
            .find(|(n, _)| *n == request)
            .map_or(&[], |(_, f)| f);
        let mut keys: BTreeSet<Vec<String>> = BTreeSet::new();
        for mut set in features::requests(&request) {
            set.extend_from_slice(fixed);
            let key: BTreeSet<String> = set
                .iter()
                .filter(|f| tested.contains(**f))
                .map(|f| (*f).to_owned())
                .collect();
            keys.insert(key.into_iter().collect());
        }
        for key in keys {
            let features: Vec<&str> = key.iter().map(String::as_str).collect();
            // A feature set that does not compile is left to the run-time compiler, which
            // reports the error.
            let Ok(compiled) = modules::compile(module, &load, &features) else {
                continue;
            };
            let lines: Vec<&str> = compiled.wgsl.split_inclusive('\n').collect();
            assert_eq!(lines.len(), compiled.lines.len(), "{module} {features:?}");
            let mut directives = Vec::new();
            let mut taken: Vec<usize> = Vec::new();
            let mut current: Option<Segment> = None;
            let mut finish = |segment: Option<Segment>, taken: &mut Vec<usize>| {
                if let Some(segment) = segment {
                    let next = segments.len();
                    let at = *segment_index.entry(segment.clone()).or_insert(next);
                    if at == next {
                        segments.push(segment);
                    }
                    taken.push(at);
                }
            };
            for (line, origin) in lines.iter().zip(&compiled.lines) {
                match origin {
                    None => {
                        assert!(
                            current.is_none() && taken.is_empty(),
                            "{module}: a directive after the code"
                        );
                        directives.push(line.strip_suffix('\n').unwrap_or(line).to_owned());
                    }
                    Some((file, number)) => {
                        let file = index(&compiled.files[*file as usize].0);
                        if current.as_ref().is_some_and(|s| s.file != file) {
                            finish(current.take(), &mut taken);
                        }
                        let segment = current.get_or_insert_with(|| Segment {
                            file,
                            text: String::new(),
                            numbers: Vec::new(),
                        });
                        segment.text.push_str(line);
                        segment.numbers.push(*number);
                    }
                }
            }
            finish(current.take(), &mut taken);
            plans.push(Plan {
                module: index(module),
                features: key.clone(),
                directives,
                files: compiled.files.iter().map(|(f, _)| index(f)).collect(),
                hashes: compiled.files.iter().map(|(_, h)| *h).collect(),
                segments: taken,
            });
        }
    }
    plans.sort_by(|a, b| (a.module, &a.features).cmp(&(b.module, &b.features)));

    // The texts, and the tables that index them.
    let mut text = String::new();
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut table = String::new();
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets it"));
    writeln!(
        table,
        "// Written by build.rs: the built-in WESL shaders, compiled."
    )
    .unwrap();
    writeln!(table, "pub(super) static FILES: &[&str] = &{names:?};").unwrap();
    writeln!(table, "pub(super) static RELEVANT: &[(u16, &[&str])] = &[").unwrap();
    for (module, tested) in &relevant {
        writeln!(table, "    ({module}, &{tested:?}),").unwrap();
    }
    writeln!(table, "];").unwrap();
    writeln!(table, "pub(super) static SEGMENTS: &[Segment] = &[").unwrap();
    for segment in &segments {
        let start = text.len();
        text.push_str(&segment.text);
        let first_run = runs.len();
        for &number in &segment.numbers {
            let follows = runs.len() > first_run
                && runs
                    .last()
                    .is_some_and(|(from, count)| from + count == number);
            match runs.last_mut() {
                Some((_, count)) if follows => *count += 1,
                _ => runs.push((number, 1)),
            }
        }
        writeln!(
            table,
            "    Segment {{ file: {}, text: ({start}, {}), runs: ({first_run}, {}) }},",
            segment.file,
            text.len(),
            runs.len()
        )
        .unwrap();
    }
    writeln!(table, "];").unwrap();
    writeln!(table, "pub(super) static RUNS: &[(u32, u32)] = &{runs:?};").unwrap();
    writeln!(table, "pub(super) static PLANS: &[Plan] = &[").unwrap();
    for plan in &plans {
        writeln!(
            table,
            "    Plan {{ module: {}, features: &{:?}, directives: &{:?}, files: &{:?}, hashes: &{:?}, segments: &{:?} }},",
            plan.module, plan.features, plan.directives, plan.files, plan.hashes, plan.segments
        )
        .unwrap();
    }
    writeln!(table, "];").unwrap();
    writeln!(
        table,
        "pub(super) static TEXT: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/wesl_precompiled.wgsl\"));"
    )
    .unwrap();
    std::fs::write(out.join("wesl_precompiled.wgsl"), text).expect("OUT_DIR is writable");
    std::fs::write(out.join("wesl_precompiled.rs"), table).expect("OUT_DIR is writable");
}
