//! `ackee assets`: the asset database from the command line (Phase 73) -- searching the
//! registry, what an asset uses and what uses it, the size map, unused assets, the validation
//! rules, moving assets with redirects, fixing redirects and writing ids down.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_engine::assetdb::{self, Query, Registry, SizeNode, ops, validate};
use ackee_project::Project;
use serde_json::json;

use crate::package;

pub const USAGE: &str = "\
ackee assets <action> [project-dir] ...
    find [--text words] [--type T] [--tag T] [--licence L] [--folder F] [--json]
        Search the registry: every word in the path, any of the types (`Texture`,
        `Material`, ...), every tag, any of the licences (`none` for none).
    references --asset A [--json]      What A names, hard and soft.
    dependents --asset A [--all] [--json]
        What names A; --all follows those back to the scenes.
    size --asset A [--depth N] [--json]
        The size map under A: cooked bytes and video memory, measured by the last cook or
        estimated from the sources, for it and everything it brings in.
    unused [--json]
        Assets nothing reaches from a scene, the [game] files, a graph, the project's code
        or a redirect.
    validate [--json]
        The reference checks and the [assets] rules; exits non-zero on an error.
    move --asset A --to B
        Move or rename an asset or folder: its side-cars go with it, every reference is
        rewritten, its id is written down and a redirect is left at the old path.
    fix-redirects
        Rewrite every reference to a redirected path (the project's code too) and remove the
        redirects.
    assign-ids
        Write every asset's id and every RON file's reference ids where they are kept.
        Cooked packs do not change.";

/// `ackee assets <action> ...`.
pub fn cmd_assets(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    let parsed = crate::parse(
        rest,
        &["--json", "--all"],
        &[
            "--asset",
            "--to",
            "--text",
            "--type",
            "--tag",
            "--licence",
            "--folder",
            "--depth",
        ],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let root = package::asset_root(&project)?;
    let index = assetdb::index_path(&project.dir);
    let mut registry = Registry::open(&root, Some(&index))?;
    let json = parsed.has("--json");
    let asset = || -> Result<String, String> {
        let asset = parsed
            .value("--asset")
            .ok_or_else(|| format!("`{action}` needs --asset <path>"))?;
        let name = assetdb::refs::normalize(asset).unwrap_or_default();
        if registry.get(&name).is_none() && !root.join(&name).is_dir() {
            return Err(format!(
                "`{asset}` is not an asset under `{}`",
                root.display()
            ));
        }
        Ok(name)
    };
    match action.as_str() {
        "find" => {
            let query = Query {
                text: parsed.value("--text").unwrap_or_default().to_owned(),
                kinds: list(parsed.value("--type")),
                tags: list(parsed.value("--tag")),
                licences: list(parsed.value("--licence")),
                folder: parsed.value("--folder").map(str::to_owned),
            };
            let found = registry.find(&query);
            if json {
                let rows: Vec<_> = found.iter().map(|r| record_json(r)).collect();
                println!("{}", serde_json::to_string_pretty(&rows).unwrap());
            } else {
                for record in &found {
                    println!(
                        "{}  {}{}{}",
                        record.path,
                        record.kind,
                        if record.tags.is_empty() {
                            String::new()
                        } else {
                            format!("  [{}]", record.tags.join(", "))
                        },
                        record
                            .licence
                            .as_deref()
                            .map(|l| format!("  {l}"))
                            .unwrap_or_default()
                    );
                }
                println!("{} asset{}", found.len(), plural(found.len()));
            }
        }
        "references" | "dependents" => {
            let name = asset()?;
            let rows: Vec<(String, bool)> = match action.as_str() {
                "references" => registry.references(&name),
                _ if parsed.has("--all") => registry
                    .dependents_closure(&name)
                    .into_iter()
                    .map(|p| (p, true))
                    .collect(),
                _ => registry.dependents(&name),
            };
            if json {
                let rows: Vec<_> = rows
                    .iter()
                    .map(|(path, hard)| json!({ "path": path, "hard": hard }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows).unwrap());
            } else {
                for (path, hard) in &rows {
                    println!("{path}{}", if *hard { "" } else { "  (soft)" });
                }
            }
        }
        "size" => {
            let name = asset()?;
            let map = registry
                .size_map(&name)
                .ok_or_else(|| format!("`{name}` is not an asset"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&map).unwrap());
            } else {
                let depth = parsed
                    .value("--depth")
                    .and_then(|d| d.parse().ok())
                    .unwrap_or(3);
                print_size(&map, 0, depth);
            }
        }
        "unused" => {
            let roots = roots(&project, &root)?;
            let unused = registry.unused(&roots);
            if json {
                println!("{}", serde_json::to_string_pretty(&unused).unwrap());
            } else {
                for path in &unused {
                    println!("{path}");
                }
                println!("{} unused asset{}", unused.len(), plural(unused.len()));
            }
        }
        "validate" => {
            let mut problems = validate::check_references(&registry);
            problems.extend(validate::validate(&registry, &project.manifest.assets));
            if json {
                println!("{}", serde_json::to_string_pretty(&problems).unwrap());
            } else {
                for problem in &problems {
                    let level = if problem.error { "error" } else { "warning" };
                    println!("{level}: {}", problem.to_text());
                }
                println!("{} problem{}", problems.len(), plural(problems.len()));
            }
            let errors = problems.iter().filter(|p| p.error).count();
            if errors > 0 {
                return Err(format!("{errors} error{}", plural(errors)));
            }
        }
        "move" => {
            let from = asset()?;
            let to = parsed.value("--to").ok_or("`move` needs --to <path>")?;
            let plan = ops::plan_move(&registry, &from, to, &[])?;
            ops::apply(&root, &plan)?;
            let updated = plan.updated();
            println!(
                "moved {} file{}, rewrote {} file{}, left {} redirect{}",
                plan.moves.len(),
                plural(plan.moves.len()),
                updated.len(),
                plural(updated.len()),
                plan.renamed.len(),
                plural(plan.renamed.len())
            );
            for file in updated {
                println!("  {file}");
            }
            registry.refresh()?;
        }
        "fix-redirects" => {
            let plan = ops::plan_fix_redirects(&registry, Some(&project.dir));
            ops::apply_fix(&root, &plan)?;
            let rewritten = plan.changes.iter().filter(|c| c.after.is_some()).count();
            println!(
                "rewrote {rewritten} asset{} and {} code file{}, removed {} redirect{}",
                plural(rewritten),
                plan.code.len(),
                plural(plan.code.len()),
                plan.removed.len(),
                plural(plan.removed.len())
            );
            for (path, why) in &plan.kept {
                println!("kept {path}: {why}");
            }
            registry.refresh()?;
        }
        "assign-ids" => {
            let changes = ops::plan_assign_ids(&registry);
            for change in &changes {
                ops::write_change(&root, change)?;
            }
            println!(
                "wrote {} file{} (headers and side-cars)",
                changes.len(),
                plural(changes.len())
            );
            registry.refresh()?;
        }
        other => return Err(format!("unknown assets action `{other}`\n\n{USAGE}")),
    }
    registry.save(&index)?;
    Ok(())
}

fn list(value: Option<&str>) -> Vec<String> {
    value
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// What "find unused" counts as used whatever refers to it: the `[game]` files and every path
/// the project's code names.
pub fn roots(project: &Project, root: &Path) -> Result<BTreeSet<String>, String> {
    let mut roots: BTreeSet<String> = package::game_file_names(project)?.into_iter().collect();
    let code: PathBuf = project.dir.clone();
    roots.extend(ops::code_references(&code));
    // Paths the code writes relative to the asset root may also be written from the project.
    if let Some(prefix) = ackee_project::relative_to(root, &project.dir) {
        let prefix = format!("{prefix}/");
        let stripped: Vec<String> = roots
            .iter()
            .filter_map(|r| r.strip_prefix(&prefix).map(str::to_owned))
            .collect();
        roots.extend(stripped);
    }
    Ok(roots)
}

fn record_json(record: &assetdb::AssetRecord) -> serde_json::Value {
    json!({
        "path": record.path,
        "id": record.id.to_hex(),
        "idStored": record.id_stored,
        "kind": record.kind,
        "tags": record.tags,
        "licence": record.licence,
        "bytes": record.disk_size,
        "hard": record.hard,
        "soft": record.soft,
    })
}

fn print_size(node: &SizeNode, depth: usize, max: usize) {
    println!(
        "{:indent$}{}  {} cooked, {} video memory{}",
        "",
        node.path,
        mib(node.total_cooked_bytes),
        mib(node.total_video_memory),
        if node.measured { "" } else { " (estimated)" },
        indent = depth * 2
    );
    if depth + 1 < max {
        for child in &node.children {
            print_size(child, depth + 1, max);
        }
    } else if !node.children.is_empty() {
        println!(
            "{:indent$}... {} more",
            "",
            node.children.len(),
            indent = (depth + 1) * 2
        );
    }
}

fn mib(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    }
}
