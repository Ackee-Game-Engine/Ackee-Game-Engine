//! A stand-in for an engine's `ackee`, for the launcher's tests.
//!
//! The launcher never links an engine; it runs each engine's `ackee`. Its tests need an
//! `ackee` that is there at once, does what is asked without building anything, and says how
//! it was called. Copied into a folder as `ackee`, this is one. It is told what to be by files
//! beside it, since a test cannot change the environment of a program the launcher starts:
//!
//! - every call is appended to `stand_in.log` beside it, one line: its arguments, separated by
//!   tabs;
//! - a `version` file beside it holds the version it claims (default `0.1.0`);
//! - `--version --json`, `new --templates --json`, `samples --json` and `doctor --json` give
//!   small fixed answers;
//! - `new <name> --lang <l> --dir <d>` makes `<d>/<name>/ackee.toml` and puts the project on
//!   the lists in `ACKEE_USER_DIR`, as `ackee new` does;
//! - `samples copy <name> ... --dir <d> --as <f>` makes `<d>/<f>/<name>_rust` the same way;
//! - `edit` and `run` print two lines; with a `fail` file beside it they fail the way a build
//!   does, on the error stream.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn beside(name: &str) -> PathBuf {
    std::env::current_exe()
        .expect("a program knows where it is")
        .with_file_name(name)
}

/// Makes a project that is only its manifest, and lists it as `ackee new` does.
fn make_project(project: &Path, name: &str, language: &str, version: &str) {
    std::fs::create_dir_all(project).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"{language}\"\ntitle = \"{name}\"\n\
             description = \"\"\nengine = \"{version}\"\n"
        ),
    )
    .unwrap();
    if let Some(user) = std::env::var_os("ACKEE_USER_DIR") {
        let registry = ackee_launcher_core::Registry::at(user);
        let path = ackee_launcher_core::stored_path(project);
        let _ = registry.update_projects(|list| list.record(&path, ackee_launcher_core::now()));
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The log is the tests' only evidence of a call, so a moment when something else has the
    // file (another call writing it, a virus scanner reading it) is waited out, not skipped.
    let line = format!("{}\n", args.join("\t"));
    for _ in 0..200 {
        let written = std::fs::File::options()
            .create(true)
            .append(true)
            .open(beside("stand_in.log"))
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if written.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let version = std::fs::read_to_string(beside("version"))
        .map(|text| text.trim().to_owned())
        .unwrap_or_else(|_| "0.1.0".into());
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    match args.first().map(String::as_str) {
        Some("--version") if has("--json") => {
            println!(
                "{{\"version\":\"{version}\",\"abi\":{{\"major\":1,\"minor\":51}},\
                 \"commit\":\"0123456789ab\",\"profile\":\"debug\",\"rustc\":\"1.98.1\",\
                 \"rust_version\":\"1.97.1\",\"engine_root\":null,\"programs\":{{}}}}"
            );
        }
        Some("--version") => println!("ackee {version}"),
        Some("new") if has("--templates") => {
            println!(
                "{{\"templates\":[\
                 {{\"name\":\"\",\"title\":\"Blank project\",\"description\":\"The smallest project.\",\
                 \"languages\":[\"cpp\",\"rust\",\"graph\"],\"book_page\":\"first-component.md\",\"preview\":null}},\
                 {{\"name\":\"fps\",\"title\":\"First-person shooter\",\"description\":\"A firing range.\",\
                 \"languages\":[\"cpp\",\"rust\",\"graph\"],\"book_page\":\"first-game/fps.md\",\"preview\":null}}],                 \"graphics\":{{\"switches\":[                 {{\"name\":\"anti_aliasing\",\"title\":\"Anti-aliasing\",\"description\":\"How edges are smoothed.\",                 \"choices\":[\"off\",\"fxaa\",\"taa\"]}},                 {{\"name\":\"ambient_occlusion\",\"title\":\"Ambient occlusion\",\"description\":\"Darker creases.\",\"choices\":[]}},                 {{\"name\":\"reflections\",\"title\":\"Reflections\",\"description\":\"On smooth surfaces.\",\"choices\":[]}}],                 \"presets\":[                 {{\"name\":\"performance\",\"title\":\"Performance\",\"description\":\"The fastest frame.\",\"values\":[1,0,0]}},                 {{\"name\":\"balanced\",\"title\":\"Balanced\",\"description\":\"The usual choice.\",\"values\":[2,1,1]}}]}}}}"
            );
        }
        Some("new") => {
            let (Some(name), Some(dir)) = (args.get(1), value("--dir")) else {
                eprintln!("error: `ackee new` needs a project name");
                return ExitCode::FAILURE;
            };
            let project = Path::new(&dir).join(name);
            if project.exists() {
                eprintln!("error: `{}` already exists", project.display());
                return ExitCode::FAILURE;
            }
            let language = value("--lang").unwrap_or_else(|| "cpp".into());
            make_project(&project, name, &language, &version);
            println!(
                "created {language} project `{name}` in {}",
                project.display()
            );
        }
        Some("samples") if has("--json") => {
            println!(
                "{{\"samples\":[{{\"name\":\"blaster\",\"title\":\"Ackee Blaster\",\"description\":\"\",\
                 \"languages\":[{{\"language\":\"rust\",\"dir\":\"samples/blaster_rust\"}}],\"picture\":null}}]}}"
            );
        }
        Some("samples") if args.get(1).map(String::as_str) == Some("copy") => {
            let (Some(name), Some(dir), Some(folder)) =
                (args.get(2), value("--dir"), value("--as"))
            else {
                eprintln!("error: `ackee samples copy` needs a sample, --dir and --as");
                return ExitCode::FAILURE;
            };
            let project_name = format!("{name}_rust");
            let project = Path::new(&dir).join(folder).join(&project_name);
            make_project(&project, &project_name, "rust", &version);
            println!("copied {name} to {}", project.display());
        }
        Some("doctor") => {
            println!(
                "{{\"ok\":false,\"findings\":[\
                 {{\"id\":\"rust\",\"title\":\"Rust\",\"status\":\"ok\",\"detail\":\"1.98.1\"}},\
                 {{\"id\":\"cmake\",\"title\":\"CMake\",\"status\":\"missing\",\"detail\":\"not found\",\
                 \"fix\":\"install CMake 3.28\"}}]}}"
            );
            return ExitCode::FAILURE;
        }
        Some("edit" | "run") => {
            if beside("fail").is_file() {
                println!("   Compiling my_game v0.1.0");
                eprintln!("error[E0425]: cannot find value `speed` in this scope");
                eprintln!("error: could not compile `my_game` (lib) due to 1 previous error");
                return ExitCode::FAILURE;
            }
            println!("built my_game");
            println!("the editor ran and was closed");
        }
        _ => {
            eprintln!("error: the stand-in does not know `{}`", args.join(" "));
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
