//! `ackee cook` and `ackee package`: shipping a scene-based game.
//!
//! A packaged game is a directory:
//!
//! ```text
//! dist/blaster_rust/
//!   blaster_rust(.exe)     the player, renamed after the project, with the project's
//!                          `[package] icon` written into it on Windows (see [`crate::icon`])
//!   blaster_rust.dll       the gameplay module, built in release mode
//!   blaster_rust.ackpak    the cooked assets
//!   graphs/<name>/         each graph module's `*.graph.ron` files, if the project has any
//!   game.toml              how the player starts the game
//!   THIRD-PARTY-NOTICES.txt
//!                          the licences of what the game contains that is not Ackee's own
//!                          (see [`NOTICES`])
//!   dxcompiler.dll         Windows only, when this installation has them: the shader
//!   dxil.dll               compiler D3D12 needs to trace rays (see [`dxc`])
//!   D3D12/D3D12Core.dll    Windows only, when this installation has it: the Agility SDK's
//!   D3D12/AGILITY-LICENSE.txt  D3D12 runtime and its licence (see [`agility`])
//!   ackee_ngx.dll          Windows only, when this installation has them: the DLSS shim
//!   nvngx_dlss.dll         and NVIDIA's Super Resolution and DLAA library, with
//!   nvngx_dlssd.dll        Ray Reconstruction's and
//!   nvngx_dlssg.dll        Frame Generation's when they are there too, and
//!   DLSS-LICENSE.txt       the DLSS SDK's licence, and
//!   DLSS-NOTICES.txt       the notices NVIDIA's libraries carry (see [`dlss`])
//!   ackee_steam.dll        only for a game with `[platform] steam_app_id`, when this
//!   steam_api64.dll        installation has them: the Steam shim and Valve's library (on
//!                          Linux libackee_steam.so and libsteam_api.so; see [`steam`])
//! ```
//!
//! **In layers** (Phase 44a). With `--chunk` the cooked content is split by the project's
//! `[[package.chunk]]` rules into the base pack and `<name>_<chunk>.ackpak` beside it, which
//! `game.toml` lists as `packs` to mount over the base. With `--patch <old>`, where `<old>` is
//! an earlier package of the game, the package also gets `patch/`: a pack of only what changed
//! since `<old>` (with removals for what is gone) and a `game.toml` that mounts it over `<old>`'s
//! packs. Shipping `patch/`'s two files, with this build's executable and module, over the old
//! install makes it this version.
//!
//! With `--static` the module is linked into the executable instead (see
//! [`crate::static_player`]), and there is no module library. With `--server` the directory
//! also holds the dedicated server, `<name>_server(.exe)`, and its `server.toml`: the same
//! game, listening on the project's `[net]` port on every interface.

use std::path::{Path, PathBuf};

use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
use ackee_project::game_file::{
    GAME_FILE, GameFile, GameFileGame, GameFilePhysics, GameFileServer, GameFileWindow, SERVER_FILE,
};
use ackee_project::{Project, normalize, relative_to};

use crate::builder::{self, Profile};

pub fn default_dist(project: &Project) -> PathBuf {
    project.dir.join("dist")
}

/// Where `ackee cook` keeps built virtual geometry between runs, keyed by content hash.
///
/// Under `target/`, which a project's `.gitignore` already covers and which `cargo clean`
/// already empties — the cache is derived data and should go wherever the rest of the derived
/// data goes. Building a gallery's DAGs takes minutes; a cook of a changed scene should not.
pub fn cook_cache(project: &Project) -> PathBuf {
    project.dir.join("target").join("ackee-cook-cache")
}

pub fn pack_file_name(project: &Project) -> String {
    format!("{}.ackpak", project.manifest.project.name)
}

/// The asset directory (the startup scene's directory), the scene and the input map.
pub(crate) struct GameFiles {
    pub(crate) root: PathBuf,
    scene: PathBuf,
    input: Option<PathBuf>,
}

/// The project's asset directory: the startup scene's.
pub fn asset_root(project: &Project) -> Result<PathBuf, String> {
    game_files(project).map(|files| files.root)
}

/// The asset names of the project's `[game]` files (its scene and input map), which "find
/// unused" counts as used whatever refers to them.
pub fn game_file_names(project: &Project) -> Result<Vec<String>, String> {
    let files = game_files(project)?;
    Ok([Some(files.scene), files.input]
        .into_iter()
        .flatten()
        .filter_map(|file| relative_to(&file, &files.root))
        .collect())
}

pub(crate) fn game_files(project: &Project) -> Result<GameFiles, String> {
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

/// Whether the pack at `out` is newer than everything a cook of `project` reads: every file
/// under its asset directory (but the saves, which the cook leaves out and a game writes as it
/// plays), its manifest, and the cook itself. What `ackee cook --if-changed` and
/// `ackee run --pack` check before they cook at all: an incremental cook of a large project
/// that changed nothing still reads its cache and writes the pack again, which takes minutes.
pub fn pack_is_current(project: &Project, out: &Path) -> bool {
    fn newer(dir: &Path, root: &Path, than: std::time::SystemTime) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return true;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                return true;
            };
            if kind.is_dir() {
                if dir == root && entry.file_name() == "saves" {
                    continue;
                }
                if newer(&path, root, than) {
                    return true;
                }
            } else if entry
                .metadata()
                .and_then(|m| m.modified())
                .map_or(true, |modified| modified > than)
            {
                return true;
            }
        }
        false
    }
    let modified = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let Some(pack) = modified(out) else {
        return false;
    };
    let Ok(files) = game_files(project) else {
        return false;
    };
    let tools = [Some(project.manifest_path()), std::env::current_exe().ok()];
    tools
        .iter()
        .flatten()
        .all(|file| modified(file).is_some_and(|m| m <= pack))
        && !newer(&files.root, &files.root, pack)
}

/// `[tools] device`, as the cook takes it.
pub fn tool_device(project: &Project) -> ackee_gpu_jobs::ToolDevice {
    match project.manifest.tools.device {
        ackee_project::ToolDeviceSetting::Auto => ackee_gpu_jobs::ToolDevice::Auto,
        ackee_project::ToolDeviceSetting::Gpu => ackee_gpu_jobs::ToolDevice::Gpu,
        ackee_project::ToolDeviceSetting::Cpu => ackee_gpu_jobs::ToolDevice::Cpu,
    }
}

/// Cooks the project's assets into `out`.
pub fn cook(project: &Project, out: &Path) -> Result<CookReport, String> {
    let files = game_files(project)?;
    cook_to_file(&cook_options(project, &files), out)
}

/// The derived-data cache the incremental cook keeps (Phase 73d): `ddc` beside the virtual
/// geometry cache under `target/`, and `[cook] shared_cache` (relative to the project, or a
/// network path) behind it. `None` with `[cook] incremental = false`.
pub fn derived_data(project: &Project) -> Option<ackee_engine::assetdb::DerivedDataCache> {
    let cook = &project.manifest.cook;
    cook.incremental.then(|| {
        ackee_engine::assetdb::DerivedDataCache::new(
            cook_cache(project).join("ddc"),
            cook.shared_cache
                .as_deref()
                .filter(|dir| !dir.trim().is_empty())
                .map(|dir| project.dir.join(dir)),
        )
    })
}

/// How the project's `ackee.toml` says to cook it.
fn cook_options(project: &Project, files: &GameFiles) -> CookOptions {
    CookOptions {
        root: files.root.clone(),
        scene: Some(files.scene.clone()),
        input: files.input.clone(),
        compress_textures: project.manifest.cook.compress_textures,
        small_textures: project.manifest.cook.small_textures,
        textures_for_phones: false,
        quantize_meshes: project.manifest.cook.quantize_meshes,
        compress_animations: project.manifest.cook.compress_animations,
        cache: Some(cook_cache(project)),
        stream_textures: project.manifest.cook.stream_textures,
        stream_min_size: project.manifest.cook.stream_min_size,
        tool_device: tool_device(project),
        verify_gpu: project.manifest.tools.verify,
        derived_data: derived_data(project),
        registry_index: Some(ackee_engine::assetdb::index_path(&project.dir)),
        validation: project.manifest.assets.clone(),
        audio_encode: audio_encode(&project.manifest.audio),
    }
}

/// What `[audio.cook]` asks the cook to encode sounds to (Phase 83b): `None` without it, or
/// with `encode = "none"`.
pub fn audio_encode(
    audio: &ackee_project::AudioSection,
) -> Option<ackee_engine::audio::encode::EncodeSettings> {
    let cook = audio.cook.as_ref()?;
    (cook.encode == "vorbis").then_some(ackee_engine::audio::encode::EncodeSettings {
        quality: cook.quality,
        target_lufs: cook.target_lufs,
        ceiling_db: cook.ceiling_db,
    })
}

#[derive(Debug)]
pub struct Packaged {
    pub dir: PathBuf,
    pub executable: PathBuf,
    pub pack: PathBuf,
    pub report: CookReport,
    /// The DXC libraries copied in beside the player, if any (see [`dxc`]).
    pub dxc: Vec<PathBuf>,
    /// The DLSS libraries copied in beside the player, if any (see [`dlss`]).
    pub dlss: Vec<PathBuf>,
    /// The Steam shim and Valve's library copied in beside the player, if any (see [`steam`]).
    pub steam: Vec<PathBuf>,
    /// Why a game with a Steam app id was packaged without them.
    pub steam_missing: Option<String>,
    /// The Agility SDK's runtime and licence copied into `D3D12\`, if any (see [`agility`]).
    pub agility: Vec<PathBuf>,
    /// Where this build's debug symbols were kept, outside the package (see [`keep_symbols`]).
    pub symbols: Option<PathBuf>,
    /// The chunk packs `--chunk` split off, beside the base (Phase 44a).
    pub chunks: Vec<PathBuf>,
    /// What `--patch` wrote.
    pub patch: Option<PatchWritten>,
    /// The `[package] icon` written into the executable (Windows only).
    pub icon: Option<PathBuf>,
}

/// How [`package_layered`] lays the content out (Phase 44a).
#[derive(Debug, Clone, Default)]
pub struct Layering {
    /// Split the content by the project's `[[package.chunk]]` rules.
    pub chunk: bool,
    /// An earlier package of the game to write a patch against.
    pub patch: Option<PathBuf>,
    /// The build id stamped into `game.toml` for crash reports (Phase 69d); `ackee package`
    /// makes one for every package.
    pub build_id: Option<String>,
}

/// A patch `--patch` wrote.
#[derive(Debug, Clone)]
pub struct PatchWritten {
    /// `patch/` in the package: the patch pack and the `game.toml` that mounts it.
    pub dir: PathBuf,
    pub pack: PathBuf,
    /// Files new or changed, and files gone.
    pub changed: usize,
    pub removed: usize,
}

/// Where the packaged executable comes from.
#[derive(Debug, Clone)]
pub enum Player {
    /// The stock player, which loads the module library next to it.
    Stock(PathBuf),
    /// A player built with the module linked in.
    Static,
}

/// Builds, cooks and assembles the game in `out`, which must be empty or a previous package.
/// [`Layering`] puts the content in chunks or writes a patch against an earlier package (Phase
/// 44a).
pub fn package_layered(
    project: &Project,
    player: &Player,
    out: &Path,
    layering: &Layering,
) -> Result<Packaged, String> {
    if matches!(player, Player::Static)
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
    let splash = splash_in_pack(project, &files)?;

    prepare_output(out)?;
    // Cook first: broken assets fail in seconds, before the release build.
    let pack = out.join(pack_file_name(project));
    let report = cook_to_file(&cook_options(project, &files), &pack)?;
    let chunks = match layering.chunk {
        true => chunk_pack(project, &pack)?,
        false => Vec::new(),
    };

    let executable = out.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    // What was built for the game, whose symbols a crash report needs.
    let mut binaries = Vec::new();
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
                    binaries.push(module);
                    vec![module_file]
                }
                // A graph project's gameplay is its graphs, copied below.
                None => Vec::new(),
            };
            copy(player, &executable)?;
            binaries.push(player.clone());
            (modules, Vec::new())
        }
        Player::Static => {
            let built = crate::static_player::build(project)?;
            copy(&built, &executable)?;
            binaries.push(built);
            (Vec::new(), vec![name.clone()])
        }
    };
    let symbols = keep_symbols(project, &binaries)?;
    let icon = embed_icon(project, &executable)?;

    let dxc = dxc(out)?;
    let agility = agility(out)?;
    let dlss = dlss(out)?;
    let (steam, steam_missing) = steam(project, out)?;
    let graphs = copy_graph_modules(project, out)?;
    let notices = out.join(NOTICES_FILE);
    std::fs::write(&notices, NOTICES)
        .map_err(|e| format!("cannot write `{}`: {e}", notices.display()))?;

    let packs = chunks
        .iter()
        .map(|chunk| {
            chunk
                .file_name()
                .expect("a file")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    let config = game_file(
        project,
        GameParts {
            modules,
            linked,
            graphs,
            packs,
            scene: scene_name,
            input: input_name,
            splash,
            build_id: layering.build_id.clone(),
        },
    );
    let config_path = out.join(GAME_FILE);
    std::fs::write(&config_path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", config_path.display()))?;
    let patch = layering
        .patch
        .as_deref()
        .map(|old| write_patch(project, &config, out, old))
        .transpose()?;

    Ok(Packaged {
        dir: out.to_owned(),
        executable,
        pack,
        report,
        dxc,
        dlss,
        steam,
        steam_missing,
        agility,
        symbols,
        chunks,
        patch,
        icon,
    })
}

/// Prepares `out` and cooks the project's content into it (Phase 88b's Linux server shares
/// this with [`package_layered`]): the pack, and the scene's and input map's names in it.
pub(crate) fn prepare_and_cook(
    project: &Project,
    out: &Path,
) -> Result<(PathBuf, String, Option<String>), String> {
    let files = game_files(project)?;
    let scene = relative_to(&files.scene, &files.root).expect("the scene is in its directory");
    let input = files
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
    let pack = out.join(pack_file_name(project));
    cook_to_file(&cook_options(project, &files), &pack)?;
    Ok((pack, scene, input))
}

/// The game an iOS app carries (Phase 100A5): the pack, the notices and a game file that names
/// the module linked into the player, in `out`. Returns the cook's summary.
pub(crate) fn package_ios_game(
    project: &Project,
    out: &Path,
    build_id: &str,
) -> Result<String, String> {
    let files = game_files(project)?;
    let splash = splash_in_pack(project, &files)?;
    let scene = relative_to(&files.scene, &files.root).expect("the scene is in its directory");
    let input = files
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
    let pack = out.join(pack_file_name(project));
    // iPhones and iPads read ASTC, not the desktop's BC (Phase 100A11).
    let options = CookOptions {
        textures_for_phones: true,
        ..cook_options(project, &files)
    };
    let report = summary(&cook_to_file(&options, &pack)?, &pack);
    write_notices(out)?;
    let graphs = copy_graph_modules(project, out)?;
    let config = game_file(
        project,
        GameParts {
            modules: Vec::new(),
            linked: vec![project.manifest.project.name.clone()],
            graphs,
            packs: Vec::new(),
            scene,
            input,
            splash,
            build_id: Some(build_id.to_owned()),
        },
    );
    let config_path = out.join(GAME_FILE);
    std::fs::write(&config_path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", config_path.display()))?;
    Ok(report)
}

/// Writes the licences of what a package contains that is not Ackee's own.
pub(crate) fn write_notices(out: &Path) -> Result<(), String> {
    let notices = out.join(NOTICES_FILE);
    std::fs::write(&notices, NOTICES)
        .map_err(|e| format!("cannot write `{}`: {e}", notices.display()))
}

/// What a package's game file says about its own files.
pub(crate) struct GameParts {
    pub(crate) modules: Vec<String>,
    pub(crate) linked: Vec<String>,
    pub(crate) graphs: Vec<ackee_project::GraphModuleSection>,
    pub(crate) packs: Vec<String>,
    pub(crate) scene: String,
    pub(crate) input: Option<String>,
    /// `[window.splash]` with its image named inside the pack ([`splash_in_pack`]).
    pub(crate) splash: Option<ackee_project::SplashSection>,
    pub(crate) build_id: Option<String>,
}

/// The project's `[window.splash]` as a packaged game reads it: its image and its font, which
/// must be in the scene's directory, named inside the pack.
fn splash_in_pack(
    project: &Project,
    files: &GameFiles,
) -> Result<Option<ackee_project::SplashSection>, String> {
    let Some(splash) = &project.manifest.window.splash else {
        return Ok(None);
    };
    let in_pack = |what: &str, file: &str| -> Result<String, String> {
        let path = project.dir.join(file);
        if !path.is_file() {
            return Err(format!(
                "[window.splash] {what} `{}` not found (it is relative to ackee.toml)",
                path.display()
            ));
        }
        let path = normalize(&path).map_err(|e| format!("splash `{}`: {e}", path.display()))?;
        relative_to(&path, &files.root).ok_or_else(|| {
            format!(
                "the splash {what} `{}` must be in the scene's directory `{}` to be packaged",
                path.display(),
                files.root.display()
            )
        })
    };
    let mut splash = splash.clone();
    splash.image = splash
        .image
        .map(|image| in_pack("image", &image))
        .transpose()?;
    splash.font = splash.font.map(|font| in_pack("font", &font)).transpose()?;
    Ok(Some(splash))
}

/// `game.toml` for a package of `project` holding `parts`.
pub(crate) fn game_file(project: &Project, parts: GameParts) -> GameFile {
    let name = &project.manifest.project.name;
    let window = &project.manifest.window;
    GameFile {
        game: GameFileGame {
            name: name.clone(),
            modules: parts.modules,
            linked: parts.linked,
            graphs: parts.graphs,
            pack: Some(pack_file_name(project)),
            packs: parts.packs,
            scene: parts.scene,
            input: parts.input,
            dlss_project_id: project.manifest.project.dlss_project_id.clone(),
            crash_dsn: project.manifest.crash.dsn.clone(),
            build_id: parts.build_id,
            telemetry_endpoint: project.manifest.telemetry.endpoint.clone(),
            game_asks_consent: project.manifest.privacy.prompt
                == ackee_project::PrivacyPrompt::Game,
            save_version: project
                .manifest
                .game
                .as_ref()
                .map_or(0, |game| game.save_version),
            stream_over_kb: project.manifest.audio.stream_over_kb,
            audio: project.manifest.audio.clone(),
        },
        window: GameFileWindow {
            title: project.window_title(),
            width: window.width,
            height: window.height,
            vsync: window.vsync,
            hdr: window.hdr.wanted(),
            close_on_escape: window.close_on_escape,
            frame_generation: window.frame_generation,
            dynamic_resolution: window.dynamic_resolution,
            pipelined_rendering: window.pipelined_rendering,
            low_latency: window.low_latency,
            backend: window.backend,
            mode: window.mode,
            monitor: window.monitor,
            splash: parts.splash,
        },
        physics: GameFilePhysics {
            layers: project.manifest.physics.layers.clone(),
        },
        net: project.manifest.net.clone(),
        ui: project.manifest.ui.clone(),
        debug: project.manifest.debug.clone(),
        render: project.manifest.render,
        server: None,
        platform: project.manifest.platform.clone(),
        cvars: project.manifest.cvars.clone(),
        texture_groups: project.manifest.texture_groups.clone(),
        graphics: project.manifest.graphics.clone(),
    }
}

/// Writes the project's `[package] icon` into the executable on Windows (see
/// [`crate::icon`]). The icon written, if any.
fn embed_icon(project: &Project, executable: &Path) -> Result<Option<PathBuf>, String> {
    let Some(icon) = &project.manifest.package.icon else {
        return Ok(None);
    };
    let path = project.dir.join(icon);
    if !path.is_file() {
        return Err(format!(
            "[package] icon `{}` not found (it is relative to ackee.toml)",
            path.display()
        ));
    }
    if !cfg!(windows) {
        return Ok(None);
    }
    crate::icon::embed(executable, &path)?;
    Ok(Some(path))
}

/// Splits the cooked pack by the project's chunk rules: the base keeps what no rule takes and
/// each chunk with files becomes `<name>_<chunk>.ackpak` beside it. The chunks' paths, in rule
/// order.
fn chunk_pack(project: &Project, pack: &Path) -> Result<Vec<PathBuf>, String> {
    let rules: Vec<(String, Vec<String>)> = project
        .manifest
        .package
        .chunk
        .iter()
        .map(|rule| (rule.name.clone(), rule.files.clone()))
        .collect();
    if rules.is_empty() {
        return Err(format!(
            "--chunk needs [[package.chunk]] rules in `{}`",
            project.manifest_path().display()
        ));
    }
    for (name, _) in &rules {
        if !ackee_project::is_identifier(name) {
            return Err(format!("chunk name `{name}` must be a plain identifier"));
        }
    }
    let whole =
        ackee_engine::vfs::Pack::open(pack).map_err(|e| format!("`{}`: {e}", pack.display()))?;
    let (base, split) = ackee_engine::vfs::layers::split(&whole, &rules)
        .map_err(|e| format!("`{}`: {e}", pack.display()))?;
    drop(whole);
    let write = |writer: &ackee_engine::vfs::PackWriter, path: &Path| {
        writer
            .write(path)
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    };
    write(&base, pack)?;
    let name = &project.manifest.project.name;
    let mut chunks = Vec::new();
    for ((chunk, _), writer) in rules.iter().zip(split) {
        if writer.is_empty() {
            continue;
        }
        let path = pack.with_file_name(format!("{name}_{chunk}.ackpak"));
        write(&writer, &path)?;
        chunks.push(path);
    }
    Ok(chunks)
}

/// The packs a package's `game.toml` mounts, opened in order.
fn game_packs(dir: &Path, config: &GameFile) -> Result<Vec<ackee_engine::vfs::Pack>, String> {
    let layers = ackee_project::layers::content_layers(dir, &config.game, None)?;
    layers
        .layers
        .iter()
        .filter(|layer| layer.kind == ackee_project::layers::LayerKind::Game)
        .map(|layer| {
            ackee_engine::vfs::Pack::open(&layer.path)
                .map_err(|e| format!("cannot open `{}`: {e}", layer.path.display()))
        })
        .collect()
}

/// Writes `out/patch/`: the pack that takes the content of the package in `old` to this one's,
/// and a `game.toml` that mounts `old`'s packs and then it.
fn write_patch(
    project: &Project,
    config: &GameFile,
    out: &Path,
    old: &Path,
) -> Result<PatchWritten, String> {
    let old_config = GameFile::load(&old.join(GAME_FILE))?;
    if old_config.game.name != config.game.name {
        return Err(format!(
            "`{}` is a package of `{}`, not of `{}`",
            old.display(),
            old_config.game.name,
            config.game.name
        ));
    }
    let before = game_packs(old, &old_config)?;
    let after = game_packs(out, config)?;
    let patch = ackee_engine::vfs::layers::patch(&before, &after).map_err(|e| e.to_string())?;
    let name = &project.manifest.project.name;
    let mut number = 1;
    let file = loop {
        let file = format!("{name}_patch{number}.ackpak");
        if !old_config.game.packs.contains(&file) && old_config.game.pack.as_ref() != Some(&file) {
            break file;
        }
        number += 1;
    };
    let dir = out.join("patch");
    let _ = std::fs::remove_dir_all(&dir);
    let pack = dir.join(&file);
    patch
        .writer
        .write(&pack)
        .map_err(|e| format!("cannot write `{}`: {e}", pack.display()))?;
    let mut patched = config.clone();
    patched.game.pack.clone_from(&old_config.game.pack);
    patched.game.packs = old_config.game.packs.clone();
    patched.game.packs.push(file);
    let config_path = dir.join(GAME_FILE);
    std::fs::write(&config_path, patched.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", config_path.display()))?;
    Ok(PatchWritten {
        dir,
        pack,
        changed: patch.changed.len(),
        removed: patch.removed.len(),
    })
}

/// Keeps the debug symbols of what was packaged, outside the package (Phase 29b): a native
/// crash's minidump names code by address, and only the symbols turn the addresses back into
/// functions and lines, so they are uploaded to the crash service (`sentry-cli debug-files
/// upload`) rather than shipped. Each packaging gets its own
/// `target/symbols/<game>/<time>/`, since a build's symbols match only its own binaries;
/// the binaries are kept beside them, which unwinding a minidump also reads.
fn keep_symbols(project: &Project, binaries: &[PathBuf]) -> Result<Option<PathBuf>, String> {
    let found: Vec<(&PathBuf, PathBuf)> = binaries
        .iter()
        .map(|binary| (binary, binary.with_extension("pdb")))
        .filter(|(_, pdb)| pdb.is_file())
        .collect();
    if found.is_empty() {
        return Ok(None);
    }
    let root = project
        .dir
        .join("target")
        .join("symbols")
        .join(&project.manifest.project.name);
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("cannot create `{}`: {e}", root.display()))?;
    // The time names a packaging to the second, so two in the same second (a script packaging
    // twice, tests side by side) would share a directory and copy over each other's files.
    // `create_dir` claims a name atomically: the first free of `<time>`, `<time>-1`, ...
    let stamp = ackee_engine::core::log::file_stamp(std::time::SystemTime::now());
    let mut dir = root.join(&stamp);
    let mut n = 1;
    loop {
        match std::fs::create_dir(&dir) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                dir = root.join(format!("{stamp}-{n}"));
                n += 1;
            }
            Err(e) => return Err(format!("cannot create `{}`: {e}", dir.display())),
        }
    }
    for (binary, pdb) in found {
        for file in [binary, &pdb] {
            let name = file.file_name().ok_or("a binary path has no file name")?;
            copy(file, &dir.join(name))?;
        }
    }
    Ok(Some(dir))
}

/// The licences of everything a packaged game contains that is not Ackee's own: the fonts and
/// ported code in the engine's source, and every Rust crate compiled into the player, the server
/// and the SDK. Generated by `scripts/third_party_notices.py`, which CI checks is up to date
/// with `Cargo.lock`. Most of those licences (MIT, BSD, Apache, the fonts') are only met by
/// their text travelling with the binary, so it goes into every package; NVIDIA's and
/// Microsoft's libraries bring their own notices beside them (see [`dlss`] and [`dxc`]).
const NOTICES: &str = include_str!("../../../licenses/game-notices.txt");

/// What [`NOTICES`] is called in a package.
const NOTICES_FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// The notice `scripts/fetch-dxc.ps1` writes beside the DXC libraries, naming the terms they
/// are redistributed under.
const DXC_NOTICE: &str = "DXC-LICENSE.txt";

/// Whether the game's startup scene asks for reflections, which is what makes a missing DXC
/// worth mentioning. An unreadable scene answers `false`: this decides a note, not a build,
/// and cooking has already reported anything really wrong with it.
pub fn wants_reflections(project: &Project) -> bool {
    let Ok(files) = game_files(project) else {
        return false;
    };
    ackee_engine::scene::format::SceneFile::load(&files.scene)
        .is_ok_and(|scene| scene.environment.reflections.is_some())
}

/// Copies `dxcompiler.dll` and `dxil.dll` into a package, so the game traces rays on D3D12
/// rather than falling back to the screen-space reflections.
///
/// `scripts/fetch-dxc.ps1` puts them beside `ackee_player`: DXC 1.9 from Microsoft's
/// redistributable NuGet package by default, or the Windows SDK's DXC 1.8, with the terms of
/// whichever it took in [`DXC_NOTICE`].
/// An installation without them packages a game without them: the player then says at startup
/// why it is not tracing, and everything else is the same.
fn dxc(out: &Path) -> Result<Vec<PathBuf>, String> {
    let Some(libraries) = crate::paths::dxc_libraries() else {
        return Ok(Vec::new());
    };
    let mut copied = Vec::new();
    for library in &libraries {
        let name = library
            .file_name()
            .ok_or("the DXC library path has no file name")?;
        let to = out.join(name);
        copy(library, &to)?;
        copied.push(to);
    }
    // The notice travels with them: displaying it is one of the SDK licence's conditions for
    // redistributing these files, and the game is what reaches a player, not this checkout.
    let notice = libraries[0].with_file_name(DXC_NOTICE);
    if notice.is_file() {
        let to = out.join(DXC_NOTICE);
        copy(&notice, &to)?;
        copied.push(to);
    }
    Ok(copied)
}

/// The licence `scripts/fetch-agility.ps1` copies beside the Agility SDK's runtime, from the
/// NuGet package it came out of.
const AGILITY_NOTICE: &str = "AGILITY-LICENSE.txt";

/// Copies the Agility SDK's `D3D12Core.dll` into the package's `D3D12\`, with its licence, so
/// the game runs on that D3D12 runtime rather than the system's where Windows allows it
/// (Phase 28b).
///
/// It comes from the `Microsoft.Direct3D.D3D12` NuGet package, whose licence (the "Microsoft
/// Software License Terms for Microsoft DirectX") lets the files on its distributable list ship
/// inside an application of significant functionality of its own, on the conditions the
/// roadmap's "Before a public release" lists. The debug layer beside it on a developer's
/// machine is not on that list and is never copied. An installation without it packages a
/// game without it, which runs on the system runtime.
fn agility(out: &Path) -> Result<Vec<PathBuf>, String> {
    let Some(runtime) = crate::paths::agility_runtime() else {
        return Ok(Vec::new());
    };
    let dir = out.join("D3D12");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create `{}`: {e}", dir.display()))?;
    let to = dir.join("D3D12Core.dll");
    copy(&runtime, &to)?;
    let mut copied = vec![to];
    let notice = runtime.with_file_name(AGILITY_NOTICE);
    if notice.is_file() {
        let to = dir.join(AGILITY_NOTICE);
        copy(&notice, &to)?;
        copied.push(to);
    }
    Ok(copied)
}

/// The notice `scripts/fetch-dlss.ps1` copies beside the DLSS libraries: the licence of the
/// NVIDIA DLSS SDK they come from.
const DLSS_NOTICE: &str = "DLSS-LICENSE.txt";

/// The notices `scripts/fetch-dlss.ps1` extracts from the SDK's programming guide beside the
/// DLSS libraries: NVIDIA's own (section 9.5) and those of the third-party code built into
/// `nvngx_dlss.dll` (section 9.6), which the guide (section 4.2.3) asks a game's public
/// documentation to include in full.
pub const DLSS_NOTICES: &str = "DLSS-NOTICES.txt";

/// Whether what [`dlss`] carried includes [`DLSS_NOTICES`].
pub fn has_dlss_notices(copied: &[PathBuf]) -> bool {
    copied
        .iter()
        .any(|path| path.file_name().is_some_and(|name| name == DLSS_NOTICES))
}

/// Copies the DLSS shim and NVIDIA's DLSS libraries into a package, so the game can upscale
/// with DLSS on an NVIDIA RTX GPU rather than with FSR.
///
/// NVIDIA's libraries come from the DLSS SDK (`scripts/fetch-dlss.ps1` puts the production
/// ones beside `ackee_player`), whose licence lets them be distributed in object code as part
/// of an application; the shim is built from `crates/ackee_ngx`. An installation without them
/// packages a game without them: the game upscales with FSR, and everything else is the same.
fn dlss(out: &Path) -> Result<Vec<PathBuf>, String> {
    let Some(libraries) = crate::paths::dlss_libraries() else {
        return Ok(Vec::new());
    };
    let mut copied = Vec::new();
    for library in &libraries {
        let name = library
            .file_name()
            .ok_or("the DLSS library path has no file name")?;
        let to = out.join(name);
        copy(library, &to)?;
        copied.push(to);
    }
    // The licence and the notices travel with them: the SDK's terms go to whoever the game
    // reaches, the guide asks for the notices in the game's documentation, and the game is
    // what reaches a player, not this checkout.
    for notice in [DLSS_NOTICE, DLSS_NOTICES] {
        let from = libraries[0].with_file_name(notice);
        if from.is_file() {
            let to = out.join(notice);
            copy(&from, &to)?;
            copied.push(to);
        }
    }
    Ok(copied)
}

/// What [`dlss`] carried, for `ackee package` to say: the file names, NVIDIA's optional
/// libraries marked with what they add ("ackee_ngx.dll, nvngx_dlss.dll, nvngx_dlssd.dll (Ray
/// Reconstruction), DLSS-LICENSE.txt").
pub fn dlss_summary(copied: &[PathBuf]) -> String {
    let names: Vec<String> = copied
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| {
            let name = name.to_string_lossy();
            match name.as_ref() {
                "nvngx_dlssd.dll" => format!("{name} (Ray Reconstruction)"),
                "nvngx_dlssg.dll" => format!("{name} (Frame Generation)"),
                _ => name.into_owned(),
            }
        })
        .collect();
    names.join(", ")
}

/// Copies the Steam shim and Valve's library into the package of a game with `[platform]
/// steam_app_id` (Phase 44b), so the player finds Steam beside itself; a game without an app id
/// gets neither, whatever this installation has. Returns what was copied, or for a game with an
/// app id why nothing was (see [`crate::paths::steam_libraries`]): such a game still runs, on
/// the null backend, and its log says why.
///
/// Valve's library is the only file of the Steamworks SDK a game carries, from its
/// `redistributable_bin`, which the Steamworks SDK Access Agreement lets a developer
/// distribute with their game; it asks for no notice beside it. No `steam_appid.txt` is
/// written: the shim names the app to Steamworks itself, and Valve asks that the file not ship.
fn steam(project: &Project, out: &Path) -> Result<(Vec<PathBuf>, Option<String>), String> {
    if project.manifest.platform.steam_app_id.is_none() {
        return Ok((Vec::new(), None));
    }
    let libraries = match crate::paths::steam_libraries() {
        Ok(libraries) => libraries,
        Err(reason) => return Ok((Vec::new(), Some(reason))),
    };
    let mut copied = Vec::new();
    for library in &libraries {
        let name = library
            .file_name()
            .ok_or("the Steam library path has no file name")?;
        let to = out.join(name);
        copy(library, &to)?;
        copied.push(to);
    }
    Ok((copied, None))
}

/// The file names [`steam`] copied, for `ackee package` to say.
pub fn steam_summary(copied: &[PathBuf]) -> String {
    copied
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Adds the dedicated server to a package: `server` renamed after the game, and `server.toml`
/// from the package's `game.toml` with a `[server]` section and no window. Returns the
/// server's path.
pub fn add_server(
    project: &Project,
    packaged: &Packaged,
    server: &Path,
) -> Result<PathBuf, String> {
    let game = GameFile::load(&packaged.dir.join(GAME_FILE))?;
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
    let config = GameFile {
        window: GameFileWindow::default(),
        server: Some(GameFileServer {
            listen: format!("0.0.0.0:{}", project.manifest.net.port),
            status: None,
            fleet: None,
        }),
        ..game
    };
    let path = packaged.dir.join(SERVER_FILE);
    std::fs::write(&path, config.to_toml())
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    Ok(executable)
}

/// Copies each graph module's `*.graph.ron` files (keeping subdirectories) to
/// `out/graphs/<name>` and returns the game file's entries.
pub(crate) fn copy_graph_modules(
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
        if out.join(GAME_FILE).is_file() || out.join(SERVER_FILE).is_file() {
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

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| {
        format!(
            "cannot copy `{}` to `{}`: {e}",
            from.display(),
            to.display()
        )
    })
}

/// "24 files (1 model, 5 textures, 4 sounds; 312 meshlets, 37k triangles;
/// 18k clusters 9 deep in 44 pages): 1.2 MB -> 0.9 MB in `<pack>`"
///
/// The meshlet counts are what the GPU-driven path will have to cull and the cluster counts
/// what the virtual geometry path will have to traverse. Both are only here when there are
/// any: a pack of nothing but skinned models has no meshlets, most packs have no virtual
/// geometry at all, and saying "0 meshlets" would read as a fault rather than as a fact about
/// the assets.
pub fn summary(report: &CookReport, pack: &Path) -> String {
    let packed = std::fs::metadata(pack).map_or(0, |m| m.len());
    let count = |kind, singular: &str| {
        let n = report.count(kind);
        format!("{n} {singular}{}", if n == 1 { "" } else { "s" })
    };
    let (meshlets, triangles) = report.meshlets();
    let meshlets = if meshlets > 0 {
        format!("; {meshlets} meshlets, {} triangles", thousands(triangles))
    } else {
        String::new()
    };
    let (clusters, levels) = report.clusters();
    let clusters = if clusters > 0 {
        format!(
            "; {} clusters {levels} deep in {} pages",
            thousands(clusters),
            report.geometry_pages()
        )
    } else {
        String::new()
    };
    // Characters are named only where there are any, so a pack without them reads as it did.
    let characters = match report.count(CookKind::Character) {
        0 => String::new(),
        n => format!(", {n} character{}", if n == 1 { "" } else { "s" }),
    };
    // Likewise the baked sky exposure: a pack with no terrain never mentions it, and one with
    // terrain should say that the slowest thing in its cook happened.
    let exposure = match report.count(CookKind::SkyExposure) {
        0 => String::new(),
        n => format!(", {n} sky-exposure map{}", if n == 1 { "" } else { "s" }),
    };
    // And baked navigation, named only for a game that has any.
    let navigation = match report.count(CookKind::Navigation) {
        0 => String::new(),
        n => format!(", {n} navigation mesh{}", if n == 1 { "" } else { "es" }),
    };
    format!(
        "{} files ({}, {}, {}{characters}{exposure}{navigation}{meshlets}{clusters}): {} -> {} in {}",
        report.files.len(),
        count(CookKind::Model, "model"),
        count(CookKind::Texture, "texture"),
        count(CookKind::Sound, "sound"),
        megabytes(report.source_bytes()),
        megabytes(packed),
        pack.display()
    )
}

/// A count in thousands past ten thousand, which is where the exact number stops being read.
fn thousands(count: u32) -> String {
    if count >= 10_000 {
        format!("{}k", count / 1000)
    } else {
        count.to_string()
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
}
