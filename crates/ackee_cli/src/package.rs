//! `ackee cook` and `ackee package`: shipping a scene-based game.
//!
//! A packaged game is a directory:
//!
//! ```text
//! dist/blaster_rust/
//!   blaster_rust(.exe)     the player, renamed after the project
//!   blaster_rust.dll       the gameplay module, built in release mode
//!   blaster_rust.ackpak    the cooked assets
//!   graphs/<name>/         each graph module's `*.graph.ron` files, if the project has any
//!   game.toml              how the player starts the game
//! ```
//!
//! With `--static` the module is linked into the executable instead (see
//! [`crate::static_player`]), and there is no module library. With `--server` the directory
//! also holds the dedicated server, `<name>_server(.exe)`, and its `server.toml`: the same
//! game, listening on the project's `[net]` port on every interface.

use std::path::{Path, PathBuf};

use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
use ackee_project::launcher::{
    LAUNCHER_FILE, LauncherConfig, LauncherGame, LauncherPhysics, LauncherServer, LauncherWindow,
    SERVER_LAUNCHER_FILE,
};
use ackee_project::{Project, normalize, relative_to};

use crate::builder::{self, Profile};

pub fn default_dist(project: &Project) -> PathBuf {
    project.dir.join("dist")
}

pub fn pack_file_name(project: &Project) -> String {
    format!("{}.ackpak", project.manifest.project.name)
}

/// The asset directory (the startup scene's directory), the scene and the input map.
struct GameFiles {
    root: PathBuf,
    scene: PathBuf,
    input: Option<PathBuf>,
}

fn game_files(project: &Project) -> Result<GameFiles, String> {
    let scene = project.scene_path().ok_or_else(|| {
        format!(
            "`{}` has no [game] scene; only scene-based games can be cooked and packaged",
            project.manifest_path().display()
        )
    })?;
    let scene = normalize(&scene).map_err(|e| format!("scene `{}`: {e}", scene.display()))?;
    let root = scene
        .parent()
        .ok_or("the scene has no parent directory")?
        .to_owned();
    let input = project
        .input_path()
        .map(|input| normalize(&input).map_err(|e| format!("input map `{}`: {e}", input.display())))
        .transpose()?;
    Ok(GameFiles { root, scene, input })
}

/// Cooks the project's assets into `out`.
pub fn cook(project: &Project, out: &Path) -> Result<CookReport, String> {
    let files = game_files(project)?;
    cook_to_file(
        &CookOptions {
            root: files.root,
            scene: Some(files.scene),
            input: files.input,
            compress_textures: project.manifest.cook.compress_textures,
        },
        out,
    )
}

#[derive(Debug)]
pub struct Packaged {
    pub dir: PathBuf,
    pub executable: PathBuf,
    pub pack: PathBuf,
    pub report: CookReport,
}

/// Builds, cooks and assembles the game in `out`, which must be empty or a previous package.
/// Where the packaged executable comes from.
#[derive(Debug, Clone)]
pub enum Player {
    /// The stock player, which loads the module library next to it.
    Stock(PathBuf),
    /// A player built with the module linked in.
    Static,
    /// The same, built for each of these targets and joined into one universal binary.
    Universal(Vec<&'static str>),
}

pub fn package(project: &Project, player: &Player, out: &Path) -> Result<Packaged, String> {
    if !matches!(player, Player::Stock(_))
        && project.manifest.project.language == ackee_project::Language::Graph
    {
        return Err("a graph project has no module to link in; package it without --static".into());
    }
    let files = game_files(project)?;
    let name = &project.manifest.project.name;
    let scene_name = relative_to(&files.scene, &files.root).expect("the scene is in its directory");
    let input_name = files
        .input
        .as_deref()
        .map(|input| {
            relative_to(input, &files.root).ok_or_else(|| {
                format!(
                    "the input map `{}` must be in the scene's directory `{}` to be packaged",
                    input.display(),
                    files.root.display()
                )
            })
        })
        .transpose()?;

    prepare_output(out)?;
    // Cook first: broken assets fail in seconds, before the release build.
    let pack = out.join(pack_file_name(project));
    let report = cook_to_file(
        &CookOptions {
            root: files.root.clone(),
            scene: Some(files.scene.clone()),
            input: files.input.clone(),
            compress_textures: project.manifest.cook.compress_textures,
        },
        &pack,
    )?;

    let executable = out.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let (modules, linked) = match player {
        Player::Stock(player) => {
            let modules = match builder::build_profile(project, Profile::Release)? {
                Some(module) => {
                    let module_file = module
                        .file_name()
                        .ok_or("the module path has no file name")?
                        .to_string_lossy()
                        .into_owned();
                    copy(&module, &out.join(&module_file))?;
                    vec![module_file]
                }
                // A graph project's gameplay is its graphs, copied below.
                None => Vec::new(),
            };
            copy(player, &executable)?;
            (modules, Vec::new())
        }
        Player::Static => {
            copy(&crate::static_player::build(project)?, &executable)?;
            (Vec::new(), vec![name.clone()])
        }
        Player::Universal(targets) => {
            let mut slices = Vec::new();
            for target in targets {
                slices.push(crate::static_player::build_for(project, Some(target))?);
            }
            crate::macos_app::lipo(&slices, &executable)?;
            (Vec::new(), vec![name.clone()])
        }
    };

    let graphs = copy_graph_modules(project, out)?;

    let window = &project.manifest.window;
    let config = LauncherConfig {
        game: LauncherGame {
            name: name.clone(),
            modules,
            linked,
            graphs,
            pack: Some(pack_file_name(project)),
            scene: scene_name,
            input: input_name,
        },
        window: LauncherWindow {
            title: project.window_title(),
            width: window.width,
            height: window.height,
            vsync: window.vsync,
        },
        physics: LauncherPhysics {
            layers: project.manifest.physics.layers.clone(),
        },
        net: project.manifest.net.clone(),
        server: None,
    };
    let config_path = out.join(LAUNCHER_FILE);
    std::fs::write(&config_path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", config_path.display()))?;

    Ok(Packaged {
        dir: out.to_owned(),
        executable,
        pack,
        report,
    })
}

/// Adds the dedicated server to a package: `server` renamed after the game, and `server.toml`
/// from the package's `game.toml` with a `[server]` section and no window. Returns the
/// server's path.
pub fn add_server(
    project: &Project,
    packaged: &Packaged,
    server: &Path,
) -> Result<PathBuf, String> {
    let game = LauncherConfig::load(&packaged.dir.join(LAUNCHER_FILE))?;
    if !game.game.linked.is_empty() {
        return Err(
            "the dedicated server loads the module as a library; package without --static".into(),
        );
    }
    let name = &project.manifest.project.name;
    let executable = packaged
        .dir
        .join(format!("{name}_server{}", std::env::consts::EXE_SUFFIX));
    copy(server, &executable)?;
    let config = LauncherConfig {
        window: LauncherWindow::default(),
        server: Some(LauncherServer {
            listen: format!("0.0.0.0:{}", project.manifest.net.port),
        }),
        ..game
    };
    let path = packaged.dir.join(SERVER_LAUNCHER_FILE);
    std::fs::write(&path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    Ok(executable)
}

/// Copies each graph module's `*.graph.ron` files (keeping subdirectories) to
/// `out/graphs/<name>` and returns the launcher entries.
fn copy_graph_modules(
    project: &Project,
    out: &Path,
) -> Result<Vec<ackee_project::GraphModuleSection>, String> {
    fn copy_graphs(from: &Path, to: &Path, count: &mut usize) -> Result<(), String> {
        let entries = std::fs::read_dir(from)
            .map_err(|e| format!("cannot read graph directory `{}`: {e}", from.display()))?;
        let mut entries: Vec<_> = entries
            .collect::<Result<_, _>>()
            .map_err(|e| format!("cannot read graph directory `{}`: {e}", from.display()))?;
        entries.sort_by_key(std::fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let file_name = entry.file_name();
            if path.is_dir() {
                copy_graphs(&path, &to.join(&file_name), count)?;
            } else if file_name
                .to_string_lossy()
                .ends_with(ackee_engine::graph::GRAPH_EXTENSION)
            {
                std::fs::create_dir_all(to)
                    .map_err(|e| format!("cannot create `{}`: {e}", to.display()))?;
                copy(&path, &to.join(&file_name))?;
                *count += 1;
            }
        }
        Ok(())
    }

    let mut graphs = Vec::new();
    for (name, dir) in project.graph_modules() {
        let target = format!("graphs/{name}");
        let mut count = 0;
        copy_graphs(&dir, &out.join(&target), &mut count)?;
        if count == 0 {
            return Err(format!(
                "graph module `{name}` has no `*{}` files in `{}`",
                ackee_engine::graph::GRAPH_EXTENSION,
                dir.display()
            ));
        }
        graphs.push(ackee_project::GraphModuleSection { name, dir: target });
    }
    Ok(graphs)
}

/// Creates `out`, clearing it if it holds a previous package. Refuses other non-empty directories.
fn prepare_output(out: &Path) -> Result<(), String> {
    if out.is_dir() {
        let mut entries = std::fs::read_dir(out).map_err(|e| e.to_string())?;
        if holds_a_package(out)? {
            std::fs::remove_dir_all(out)
                .map_err(|e| format!("cannot clear `{}`: {e}", out.display()))?;
        } else if entries.next().is_some() {
            return Err(format!(
                "`{}` is not empty and holds no packaged game; choose another --out",
                out.display()
            ));
        }
    }
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create `{}`: {e}", out.display()))
}

/// Whether `out` holds a package this one may replace: `game.toml` beside the player, or a
/// `.app` bundle with `game.toml` in its resources.
fn holds_a_package(out: &Path) -> Result<bool, String> {
    if out.join(LAUNCHER_FILE).is_file() {
        return Ok(true);
    }
    let entries =
        std::fs::read_dir(out).map_err(|e| format!("cannot read `{}`: {e}", out.display()))?;
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().is_some_and(|e| e == "app")
            && path
                .join("Contents/Resources")
                .join(LAUNCHER_FILE)
                .is_file()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| {
        format!(
            "cannot copy `{}` to `{}`: {e}",
            from.display(),
            to.display()
        )
    })
}

/// "24 files (1 model, 5 textures, 4 sounds): 1.2 MB -> 0.9 MB in <pack>"
pub fn summary(report: &CookReport, pack: &Path) -> String {
    let packed = std::fs::metadata(pack).map_or(0, |m| m.len());
    let count = |kind, singular: &str| {
        let n = report.count(kind);
        format!("{n} {singular}{}", if n == 1 { "" } else { "s" })
    };
    format!(
        "{} files ({}, {}, {}): {} -> {} in {}",
        report.files.len(),
        count(CookKind::Model, "model"),
        count(CookKind::Texture, "texture"),
        count(CookKind::Sound, "sound"),
        megabytes(report.source_bytes()),
        megabytes(packed),
        pack.display()
    )
}

fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
}
