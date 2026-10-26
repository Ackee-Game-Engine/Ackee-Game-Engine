//! `ackee package --steam` (Phase 69d): SteamPipe's build scripts for a packaged game.
//!
//! Beside the package `dist/<game>/`, `dist/<game>_steampipe/` holds:
//!
//! ```text
//! app_build_<app id>.vdf      the app build: the app, the build's description (the game and
//!                             the build id stamped into its game.toml), the branch it is set
//!                             live on, where the content is, and its depot
//! depot_build_<depot id>.vdf  the depot: every file of the package, recursively, without
//!                             debug symbols or a steam_appid.txt
//! output/                     SteamPipe's build cache and logs, outside the content
//! ```
//!
//! `steamcmd +login <builder account> +run_app_build <dir>/app_build_<app id>.vdf +quit` then
//! uploads the build. Nothing here signs in or uploads: that stays with the developer and their
//! Steam builder account. `--steam-preview` writes a preview build, which steamcmd checks and
//! reports on without uploading anything.
//!
//! The scripts are Valve's KeyValues text ([`Vdf`]), which [`parse`] reads back, so a test can
//! check what was written without steamcmd.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ackee_project::Project;

/// A KeyValues node: a value, or a block of keyed nodes in order (keys may repeat, as
/// `FileExclusion` does).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Vdf {
    Value(String),
    Block(Vec<(String, Vdf)>),
}

impl Vdf {
    /// The first child named `key` (case-insensitive, as SteamPipe reads them).
    pub fn get(&self, key: &str) -> Option<&Vdf> {
        match self {
            Vdf::Block(children) => children
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            Vdf::Value(_) => None,
        }
    }

    /// Every child named `key`.
    pub fn all(&self, key: &str) -> Vec<&Vdf> {
        match self {
            Vdf::Block(children) => children
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
                .collect(),
            Vdf::Value(_) => Vec::new(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Vdf::Value(v) => Some(v),
            Vdf::Block(_) => None,
        }
    }

    /// The text of the node at a path of keys.
    pub fn text(&self, path: &[&str]) -> Option<&str> {
        path.iter()
            .try_fold(self, |node, key| node.get(key))?
            .as_str()
    }
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Writes `nodes` as KeyValues text, tab-indented as Valve's examples are.
fn write_nodes(out: &mut String, nodes: &[(String, Vdf)], depth: usize) {
    for (key, node) in nodes {
        let indent = "\t".repeat(depth);
        match node {
            Vdf::Value(value) => {
                let _ = writeln!(out, "{indent}{} {}", quote(key), quote(value));
            }
            Vdf::Block(children) => {
                let _ = writeln!(out, "{indent}{}", quote(key));
                let _ = writeln!(out, "{indent}{{");
                write_nodes(out, children, depth + 1);
                let _ = writeln!(out, "{indent}}}");
            }
        }
    }
}

/// A document of one top-level block, as KeyValues text.
pub fn to_text(key: &str, block: &Vdf) -> String {
    let mut out = String::new();
    write_nodes(&mut out, &[(key.to_owned(), block.clone())], 0);
    out
}

/// Reads KeyValues text: quoted or bare tokens, `{` blocks `}`, `//` comments, `\"` and `\\` in
/// quotes. The document's top-level keys in a block.
pub fn parse(text: &str) -> Result<Vdf, String> {
    let mut tokens = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut line = 1;
    while let Some((_, c)) = chars.next() {
        match c {
            '\n' => line += 1,
            c if c.is_whitespace() => {}
            '/' if chars.peek().map(|(_, c)| *c) == Some('/') => {
                for (_, c) in chars.by_ref() {
                    if c == '\n' {
                        line += 1;
                        break;
                    }
                }
            }
            '{' | '}' => tokens.push((line, c.to_string(), false)),
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => match chars.next() {
                            Some((_, 'n')) => value.push('\n'),
                            Some((_, 't')) => value.push('\t'),
                            Some((_, c)) => value.push(c),
                            None => return Err(format!("line {line}: a quote never closed")),
                        },
                        Some((_, '\n')) => {
                            line += 1;
                            value.push('\n');
                        }
                        Some((_, c)) => value.push(c),
                        None => return Err(format!("line {line}: a quote never closed")),
                    }
                }
                tokens.push((line, value, true));
            }
            c => {
                let mut value = c.to_string();
                while let Some(&(_, c)) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    value.push(c);
                    chars.next();
                }
                tokens.push((line, value, true));
            }
        }
    }
    let mut at = 0;
    let block = parse_block(&tokens, &mut at, true)?;
    Ok(block)
}

fn parse_block(tokens: &[(usize, String, bool)], at: &mut usize, top: bool) -> Result<Vdf, String> {
    let mut children = Vec::new();
    loop {
        let Some((line, token, is_text)) = tokens.get(*at) else {
            return match top {
                true => Ok(Vdf::Block(children)),
                false => Err("a block never closed".into()),
            };
        };
        *at += 1;
        if !is_text {
            if token == "}" && !top {
                return Ok(Vdf::Block(children));
            }
            return Err(format!("line {line}: `{token}` where a key belongs"));
        }
        let key = token.clone();
        match tokens.get(*at) {
            Some((_, open, false)) if open == "{" => {
                *at += 1;
                children.push((key, parse_block(tokens, at, false)?));
            }
            Some((_, value, true)) => {
                *at += 1;
                children.push((key, Vdf::Value(value.clone())));
            }
            _ => return Err(format!("line {line}: `{key}` has no value")),
        }
    }
}

/// What [`write_scripts`] wrote.
#[derive(Debug, Clone)]
pub struct SteamScripts {
    pub dir: PathBuf,
    pub app_script: PathBuf,
    pub depot_script: PathBuf,
    pub app_id: u32,
    pub depot_id: u32,
    pub branch: Option<String>,
}

fn block(children: Vec<(&str, Vdf)>) -> Vdf {
    Vdf::Block(
        children
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

fn value(text: impl Into<String>) -> Vdf {
    Vdf::Value(text.into())
}

/// A path as SteamPipe reads it: absolute, with forward slashes, which steamcmd takes on every
/// platform.
fn steam_path(path: &Path) -> String {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut text = absolute.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = text.strip_prefix("//?/") {
        text = stripped.to_owned();
    }
    if !text.ends_with('/') {
        text.push('/');
    }
    text
}

/// Writes SteamPipe's app and depot build scripts for the package in `package` (see the
/// module's documentation), describing the build as `build_id`. A preview build checks the
/// content and uploads nothing.
pub fn write_scripts(
    project: &Project,
    package: &Path,
    build_id: &str,
    preview: bool,
) -> Result<SteamScripts, String> {
    let app_id =
        project.manifest.platform.steam_app_id.ok_or(
            "--steam needs the game's Steam app id: `[platform] steam_app_id` in ackee.toml",
        )?;
    let steam = &project.manifest.steam;
    let depot_id = steam.depot_id.unwrap_or(app_id + 1);
    if let Some(branch) = &steam.branch
        && (branch.eq_ignore_ascii_case("default") || branch.eq_ignore_ascii_case("public"))
    {
        return Err(format!(
            "`[steam] branch = \"{branch}\"`: SteamPipe will not set the default branch live from a script; set a beta branch, or make the build live on the partner site"
        ));
    }
    let name = &project.manifest.project.name;
    let package_name = package
        .file_name()
        .map_or_else(|| name.clone(), |n| n.to_string_lossy().into_owned());
    let dir = package.with_file_name(format!("{package_name}_steampipe"));
    std::fs::create_dir_all(dir.join("output"))
        .map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
    let depot_name = format!("depot_build_{depot_id}.vdf");
    let mut app = vec![
        ("AppID", value(app_id.to_string())),
        ("Desc", value(format!("{name} {build_id}"))),
        ("Preview", value(if preview { "1" } else { "0" })),
        ("ContentRoot", value(steam_path(package))),
        ("BuildOutput", value(steam_path(&dir.join("output")))),
        ("verbose", value("0")),
    ];
    if let Some(branch) = &steam.branch {
        app.insert(3, ("SetLive", value(branch.clone())));
    }
    app.push((
        "Depots",
        block(vec![(&depot_id.to_string(), value(depot_name.clone()))]),
    ));
    let depot = block(vec![
        ("DepotID", value(depot_id.to_string())),
        (
            "FileMapping",
            block(vec![
                ("LocalPath", value("*")),
                ("DepotPath", value(".")),
                ("Recursive", value("1")),
            ]),
        ),
        // Symbols go to the crash service, not to players; a steam_appid.txt left from a
        // developer's run would stop Steam restarting the game.
        ("FileExclusion", value("*.pdb")),
        ("FileExclusion", value("steam_appid.txt")),
    ]);
    let app_script = dir.join(format!("app_build_{app_id}.vdf"));
    let depot_script = dir.join(&depot_name);
    let header = format!(
        "// Written by `ackee package --steam` for {name}, build {build_id}.\n// Upload with: steamcmd +login <builder account> +run_app_build \"{}\" +quit\n",
        steam_path(&app_script).trim_end_matches('/')
    );
    std::fs::write(
        &app_script,
        header.clone() + &to_text("AppBuild", &block(app)),
    )
    .map_err(|e| format!("cannot write `{}`: {e}", app_script.display()))?;
    std::fs::write(&depot_script, header + &to_text("DepotBuild", &depot))
        .map_err(|e| format!("cannot write `{}`: {e}", depot_script.display()))?;
    let scripts = SteamScripts {
        dir,
        app_script,
        depot_script,
        app_id,
        depot_id,
        branch: steam.branch.clone(),
    };
    check(&scripts)?;
    Ok(scripts)
}

/// Reads the scripts back as SteamPipe would and checks what it needs is there: the app and its
/// depot named alike in both, a content root, and a mapping for the depot's files.
pub fn check(scripts: &SteamScripts) -> Result<(), String> {
    let read = |path: &Path| -> Result<Vdf, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        parse(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    };
    let app = read(&scripts.app_script)?;
    let depot = read(&scripts.depot_script)?;
    let depot_id = scripts.depot_id.to_string();
    let depot_file = scripts
        .depot_script
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let fine = app.text(&["AppBuild", "AppID"]) == Some(scripts.app_id.to_string().as_str())
        && app.text(&["AppBuild", "ContentRoot"]).is_some()
        && app.text(&["AppBuild", "Depots", &depot_id]) == depot_file.as_deref()
        && depot.text(&["DepotBuild", "DepotID"]) == Some(depot_id.as_str())
        && depot
            .get("DepotBuild")
            .is_some_and(|build| !build.all("FileMapping").is_empty())
        && depot
            .get("DepotBuild")
            .and_then(|build| build.get("FileExclusion"))
            .and_then(Vdf::as_str)
            .is_some();
    match fine {
        true => Ok(()),
        false => Err(format!(
            "the SteamPipe scripts in `{}` do not read back as written",
            scripts.dir.display()
        )),
    }
}

/// The build id a package is stamped with when none is given: the game's name and the time to
/// the second.
pub fn new_build_id(project: &Project) -> String {
    format!(
        "{}-{}",
        project.manifest.project.name,
        ackee_engine::core::log::file_stamp(std::time::SystemTime::now())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_project(extra: &str) -> (Project, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "ackee_steampipe_{}_{}",
            std::process::id(),
            extra.len()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dist/blaster")).unwrap();
        std::fs::write(
            dir.join("ackee.toml"),
            format!(
                "[project]\nname = \"blaster\"\nlanguage = \"rust\"\n\n[platform]\nsteam_app_id = 480\n{extra}"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("dist/blaster/blaster.exe"), b"exe").unwrap();
        (Project::load(&dir).unwrap(), dir)
    }

    #[test]
    fn the_scripts_say_what_steampipe_needs_and_parse_back() {
        let (project, dir) = make_project("\n[steam]\ndepot_id = 1001\nbranch = \"beta\"\n");
        let package = dir.join("dist/blaster");
        let scripts = write_scripts(&project, &package, "blaster-20261026T120000", true).unwrap();
        assert_eq!(scripts.dir, dir.join("dist/blaster_steampipe"));
        assert!(scripts.dir.join("output").is_dir());
        let app = parse(&std::fs::read_to_string(&scripts.app_script).unwrap()).unwrap();
        assert_eq!(app.text(&["AppBuild", "AppID"]), Some("480"));
        assert_eq!(
            app.text(&["AppBuild", "Desc"]),
            Some("blaster blaster-20261026T120000")
        );
        assert_eq!(app.text(&["AppBuild", "Preview"]), Some("1"));
        assert_eq!(app.text(&["AppBuild", "SetLive"]), Some("beta"));
        assert_eq!(
            app.text(&["AppBuild", "Depots", "1001"]),
            Some("depot_build_1001.vdf")
        );
        let root = app.text(&["AppBuild", "ContentRoot"]).unwrap();
        assert!(
            root.ends_with("dist/blaster/") && !root.contains('\\'),
            "{root}"
        );
        let output = app.text(&["AppBuild", "BuildOutput"]).unwrap();
        assert!(
            !output.starts_with(root),
            "the build output is outside the content"
        );
        let depot = parse(&std::fs::read_to_string(&scripts.depot_script).unwrap()).unwrap();
        let build = depot.get("DepotBuild").unwrap();
        assert_eq!(build.text(&["DepotID"]), Some("1001"));
        assert_eq!(build.text(&["FileMapping", "LocalPath"]), Some("*"));
        assert_eq!(build.text(&["FileMapping", "Recursive"]), Some("1"));
        let excluded: Vec<&str> = build
            .all("FileExclusion")
            .into_iter()
            .filter_map(Vdf::as_str)
            .collect();
        assert_eq!(excluded, ["*.pdb", "steam_appid.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_depot_defaults_to_the_app_plus_one_and_the_default_branch_is_refused() {
        let (project, dir) = make_project("");
        let scripts = write_scripts(&project, &dir.join("dist/blaster"), "b", false).unwrap();
        assert_eq!(scripts.depot_id, 481);
        let app = parse(&std::fs::read_to_string(&scripts.app_script).unwrap()).unwrap();
        assert_eq!(app.text(&["AppBuild", "Preview"]), Some("0"));
        assert!(app.text(&["AppBuild", "SetLive"]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
        let (project, dir) = make_project("\n[steam]\nbranch = \"default\"\n\n");
        assert!(
            write_scripts(&project, &dir.join("dist/blaster"), "b", false)
                .unwrap_err()
                .contains("default branch")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn valves_own_example_scripts_parse() {
        let text = r#""AppBuild"
{
	"AppID" "1000" // Your AppID
	"Desc" "Your build description here" // internal description
	"ContentRoot" "..\\content\\"
	"Depots"
	{
		"1001" "depot_build_1001.vdf"
	}
}"#;
        let app = parse(text).unwrap();
        assert_eq!(app.text(&["AppBuild", "AppID"]), Some("1000"));
        assert_eq!(
            app.text(&["AppBuild", "ContentRoot"]),
            Some("..\\content\\")
        );
        assert_eq!(
            app.text(&["appbuild", "depots", "1001"]),
            Some("depot_build_1001.vdf")
        );
        for bad in ["\"a\" {", "\"a\"", "}", "\"a\" \"b"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // Quotes and back slashes survive a round trip.
        let tricky = block(vec![("Desc", value(r#"a "quoted" C:\path"#))]);
        assert_eq!(
            parse(&to_text("AppBuild", &tricky)).unwrap(),
            block(vec![("AppBuild", tricky.clone())])
        );
    }

    /// steamcmd checks a preview build without uploading it, but only signed in to a builder
    /// account; this machine has neither steamcmd on the path nor an account to give it, so the
    /// check runs only where `ACKEE_STEAMCMD` names steamcmd and `ACKEE_STEAM_BUILDER` the
    /// account it is already signed in as (steamcmd caches the login).
    #[test]
    fn steamcmd_checks_a_preview_build_where_it_is_set_up() {
        let (Some(steamcmd), Some(account)) = (
            std::env::var_os("ACKEE_STEAMCMD"),
            std::env::var_os("ACKEE_STEAM_BUILDER"),
        ) else {
            eprintln!(
                "skipped: set ACKEE_STEAMCMD and ACKEE_STEAM_BUILDER to check a preview build with steamcmd"
            );
            return;
        };
        let (project, dir) = make_project("");
        let scripts = write_scripts(&project, &dir.join("dist/blaster"), "check", true).unwrap();
        let status = std::process::Command::new(steamcmd)
            .arg("+login")
            .arg(account)
            .arg("+run_app_build")
            .arg(&scripts.app_script)
            .arg("+quit")
            .status()
            .unwrap();
        assert!(status.success());
    }
}
