//! Small things the launcher does to the world outside its lists: show a folder, open a page,
//! build an engine, set a new project's title.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ackee_project::MANIFEST_FILE;

/// Starts `command` and does not wait for it or read it: a file manager, a browser.
fn start(mut command: Command) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn().map(drop).map_err(|e| {
        format!(
            "cannot start `{}`: {e}",
            command.get_program().to_string_lossy()
        )
    })
}

/// The command that shows `path` in the system's file manager, selected where it can be.
pub fn reveal_command(path: &Path) -> Command {
    if cfg!(windows) {
        let mut command = Command::new("explorer");
        // Explorer takes the path after `/select,` with back slashes only.
        command.arg(format!(
            "/select,{}",
            path.to_string_lossy().replace('/', "\\")
        ));
        command
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg("-R").arg(path);
        command
    } else {
        // No common way to select a file: open the folder it is in.
        let mut command = Command::new("xdg-open");
        command.arg(if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        });
        command
    }
}

/// Shows `path` in the system's file manager.
pub fn reveal(path: &Path) -> Result<(), String> {
    start(reveal_command(path))
}

/// The command that opens `target` (a web address or a file) with whatever the system opens it
/// with.
pub fn open_command(target: &str) -> Command {
    if cfg!(windows) {
        // `start` is the shell's; the empty first argument is the window title it expects
        // before a quoted target.
        let mut command = Command::new("cmd");
        command.args(["/C", "start", "", target]);
        crate::probe::hide_console(&mut command);
        command
    } else if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(target);
        command
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(target);
        command
    }
}

/// Opens a web address or a file with whatever the system opens it with.
pub fn open(target: &str) -> Result<(), String> {
    start(open_command(target))
}

/// A page of the engine's book: the copy built beside the engine where there is one
/// (`docs/book/book`, made by `mdbook build`), and its source on the engine's repository
/// otherwise. `page` is relative to the book's `src`, as `first-game/fps.md`.
pub fn book_page(engine_root: Option<&Path>, page: &str) -> String {
    const PUBLISHED: &str =
        "https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/book/src";
    let built = engine_root.map(|root| {
        root.join("docs/book/book")
            .join(page)
            .with_extension("html")
    });
    match built {
        Some(path) if path.is_file() => path.to_string_lossy().into_owned(),
        _ => format!("{PUBLISHED}/{page}"),
    }
}

/// Where an engine's programs are after [`build_command`] with the same choices:
/// `<target>/release` or `<target>/debug`, where `<target>` is `target_dir` or `target` in the
/// checkout.
pub fn built_bin_dir(root: &Path, release: bool, target_dir: Option<&Path>) -> PathBuf {
    target_dir
        .map_or_else(|| root.join("target"), Path::to_path_buf)
        .join(if release { "release" } else { "debug" })
}

/// The command that builds an engine's programs in its checkout: `ackee`, the player, the
/// editor and, where the checkout has one, the launcher. `CARGO` names the cargo to use.
pub fn build_command(root: &Path, release: bool, target_dir: Option<&Path>) -> Command {
    let cargo = std::env::var_os("CARGO")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cargo".into());
    let mut command = Command::new(cargo);
    command.current_dir(root).arg("build");
    if release {
        command.arg("--release");
    }
    command.args([
        "-p",
        "ackee_cli",
        "-p",
        "ackee_player",
        "-p",
        "ackee_editor",
    ]);
    // An engine from before Phase 93 has no launcher to build.
    if root.join("crates/ackee_launcher/Cargo.toml").is_file() {
        command.args(["-p", "ackee_launcher"]);
    }
    if let Some(target_dir) = target_dir {
        command.env("CARGO_TARGET_DIR", target_dir);
    }
    if let Some(path) = crate::tool_path::tool_path() {
        command.env("PATH", path);
    }
    command
}

/// Sets `[project] title` of the project in `dir`, leaving the rest of its `ackee.toml` as it
/// is. `ackee new` writes the project's name there; this is how New Project gives it the title
/// the developer typed.
pub fn set_project_title(dir: &Path, title: &str) -> Result<(), String> {
    let path = dir.join(MANIFEST_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("invalid `{}`: {e}", path.display()))?;
    let project = document
        .get_mut("project")
        .and_then(|project| project.as_table_like_mut())
        .ok_or_else(|| format!("`{}` has no `[project]` section", path.display()))?;
    match project
        .get_mut("title")
        .and_then(|item| item.as_value_mut())
    {
        Some(value) => {
            let decor = value.decor().clone();
            *value = toml_edit::Value::from(title);
            *value.decor_mut() = decor;
        }
        None => {
            project.insert("title", toml_edit::value(title));
        }
    }
    std::fs::write(&path, document.to_string())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

/// Where New Project starts the first time: `Documents/Ackee Projects` in the user's home
/// where there is a `Documents`, and the home folder otherwise.
pub fn default_projects_dir() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;
    let documents = home.join("Documents");
    Some(if documents.is_dir() {
        documents.join("Ackee Projects")
    } else {
        home.join("Ackee Projects")
    })
}

/// A project name from a title, as New Project suggests one: lower case, with every run of
/// other characters as one `_`, and never starting with a digit. `My First Game!` is
/// `my_first_game`.
pub fn name_from_title(title: &str) -> String {
    let mut name = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('_') {
            name.push('_');
        }
    }
    let name = name.trim_end_matches('_');
    match name.chars().next() {
        None => String::new(),
        Some(first) if first.is_ascii_digit() => format!("game_{name}"),
        Some(_) => name.to_owned(),
    }
}

/// Why `name` cannot be a project's name, in the words `ackee new` uses; `None` when it can.
pub fn name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        Some("a project needs a name".to_owned())
    } else if ackee_project::is_identifier(name) {
        None
    } else {
        Some(format!(
            "project name `{name}` may only use letters, digits and `_` (it becomes the \
             module name)"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::temp_dir;

    fn arguments(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn an_engines_build_is_three_programs_and_the_launcher_where_there_is_one() {
        let dir = temp_dir("actions_build");
        let command = build_command(&dir, false, None);
        assert_eq!(
            arguments(&command),
            [
                "build",
                "-p",
                "ackee_cli",
                "-p",
                "ackee_player",
                "-p",
                "ackee_editor"
            ]
        );
        assert_eq!(command.get_current_dir(), Some(dir.as_path()));
        assert_eq!(built_bin_dir(&dir, false, None), dir.join("target/debug"));

        std::fs::create_dir_all(dir.join("crates/ackee_launcher")).unwrap();
        std::fs::write(dir.join("crates/ackee_launcher/Cargo.toml"), "").unwrap();
        let target = dir.join("elsewhere");
        let command = build_command(&dir, true, Some(&target));
        let args = arguments(&command);
        assert_eq!(args[..2], ["build", "--release"]);
        assert_eq!(args[args.len() - 2..], ["-p", "ackee_launcher"]);
        assert!(
            command
                .get_envs()
                .any(|(key, value)| key == "CARGO_TARGET_DIR" && value == Some(target.as_os_str()))
        );
        assert_eq!(
            built_bin_dir(&dir, true, Some(&target)),
            target.join("release")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_title_is_set_without_moving_anything_else() {
        let dir = temp_dir("actions_title");
        let manifest = "# Mine.\n[project]\nname = \"my_game\"\nlanguage = \"rust\"\n\
                        title = \"my_game\" # shown in the launcher\n\n[window]\nwidth = 1280\n";
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        set_project_title(&dir, "My \"Best\" Game").unwrap();
        let text = std::fs::read_to_string(dir.join(MANIFEST_FILE)).unwrap();
        assert_eq!(crate::inspect(&dir).title, "My \"Best\" Game");
        assert!(
            text.starts_with("# Mine.\n[project]\nname = \"my_game\""),
            "{text}"
        );
        assert!(text.contains("# shown in the launcher"), "{text}");
        assert!(text.ends_with("[window]\nwidth = 1280\n"), "{text}");

        // A project from before the key gets it.
        std::fs::write(dir.join(MANIFEST_FILE), "[project]\nname = \"old\"\n").unwrap();
        set_project_title(&dir, "Old One").unwrap();
        assert_eq!(crate::inspect(&dir).title, "Old One");
        assert!(set_project_title(&dir.join("nowhere"), "x").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn names_come_from_titles_and_are_checked_as_ackee_new_checks_them() {
        assert_eq!(name_from_title("My First Game!"), "my_first_game");
        assert_eq!(
            name_from_title("  Blaster 2: The   Return "),
            "blaster_2_the_return"
        );
        assert_eq!(name_from_title("2048"), "game_2048");
        assert_eq!(name_from_title("???"), "");
        assert_eq!(
            name_from_title("Żółw"),
            "w",
            "only what a module name may hold"
        );
        for title in ["My First Game!", "2048", "a"] {
            assert_eq!(name_problem(&name_from_title(title)), None, "{title}");
        }
        assert!(name_problem("").unwrap().contains("needs a name"));
        let problem = name_problem("my-game").unwrap();
        assert!(problem.contains("letters, digits and `_`"), "{problem}");
        assert!(name_problem("2fast").is_some());
    }

    #[test]
    fn a_book_page_is_the_built_copy_or_the_published_source() {
        let dir = temp_dir("actions_book");
        let published = book_page(Some(&dir), "first-game/fps.md");
        assert!(published.starts_with("https://"), "{published}");
        assert!(
            published.ends_with("/docs/book/src/first-game/fps.md"),
            "{published}"
        );
        assert_eq!(
            book_page(None, "introduction.md"),
            book_page(Some(&dir), "introduction.md")
        );

        std::fs::create_dir_all(dir.join("docs/book/book/first-game")).unwrap();
        std::fs::write(dir.join("docs/book/book/first-game/fps.html"), "").unwrap();
        let built = book_page(Some(&dir), "first-game/fps.md");
        assert!(
            built.ends_with("fps.html") && !built.starts_with("https://"),
            "{built}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_commands_that_show_and_open_name_their_target() {
        // A folder that is there: where the file manager cannot select (Linux), a path that
        // is not a folder is shown by opening the folder it is in.
        let games = std::env::temp_dir().join(format!("ackee-reveal-{}", std::process::id()));
        let game = games.join("my_game");
        std::fs::create_dir_all(&game).unwrap();
        let reveal = reveal_command(&game);
        let shown = arguments(&reveal).join(" ");
        let _ = std::fs::remove_dir_all(&games);
        assert!(shown.contains("my_game"), "{shown}");
        let open = open_command("https://example.invalid/page");
        assert!(
            arguments(&open).contains(&"https://example.invalid/page".to_owned()),
            "{open:?}"
        );
    }
}
