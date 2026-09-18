//! Locating the engine and the player.

use std::path::{Path, PathBuf};

/// The engine checkout: `ACKEE_ENGINE_ROOT`, or the tree this CLI was built from.
pub fn engine_root() -> Result<PathBuf, String> {
    let root = std::env::var_os("ACKEE_ENGINE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let root = normalize(&root).map_err(|e| format!("engine root `{}`: {e}", root.display()))?;
    if !root.join("sdk/rust/ackee/Cargo.toml").is_file()
        || !root.join("sdk/cpp/ackeeConfig.cmake").is_file()
    {
        return Err(format!(
            "`{}` does not look like an Ackee engine checkout; set ACKEE_ENGINE_ROOT",
            root.display()
        ));
    }
    Ok(root)
}

/// The player to run and package: `ACKEE_PLAYER`, or `ackee_player` next to this executable.
pub fn player_executable() -> Result<PathBuf, String> {
    match std::env::var_os("ACKEE_PLAYER") {
        Some(path) => Ok(PathBuf::from(path)),
        None => sibling_executable("ackee_player"),
    }
}

/// The dedicated server to run and package: `ACKEE_SERVER`, or `ackee_server` next to this
/// executable.
pub fn server_executable() -> Result<PathBuf, String> {
    match std::env::var_os("ACKEE_SERVER") {
        Some(path) => Ok(PathBuf::from(path)),
        None => sibling_executable("ackee_server"),
    }
}

/// The OrchestrateLang compiler: `ACKEE_ORCHESTRATE`, or `orchestrate` on the `PATH`.
pub fn orchestrate_executable() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("ACKEE_ORCHESTRATE") {
        return Ok(PathBuf::from(path));
    }
    let name = format!("orchestrate{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH")
        .and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|dir| dir.join(&name))
                .find(|path| path.is_file())
        })
        .ok_or_else(|| {
            "the OrchestrateLang compiler `orchestrate` is not on the PATH; install it \
             (`cargo install --path <OrchestrateLang checkout>`) or set ACKEE_ORCHESTRATE"
                .into()
        })
}

/// An Ackee executable (`ackee_player`, `ackee_editor`) next to this one.
pub fn sibling_executable(name: &str) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let sibling = exe.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    if sibling.is_file() {
        Ok(sibling)
    } else {
        Err(format!(
            "`{}` not found; build it with `cargo build -p {name}`",
            sibling.display()
        ))
    }
}

/// The two libraries a packaged game needs for ray tracing on D3D12, if this installation has
/// them: `dxcompiler.dll` and `dxil.dll`, from `ACKEE_DXC_DIR` or beside this executable.
///
/// Ray queries are Shader Model 6.5, and wgpu compiles HLSL with FXC — which stops at 5.1 —
/// unless DXC is beside the binary to be found. A game without them still runs; its
/// reflections take the screen-space path on D3D12, and the player says so at startup.
///
/// Both or neither: `dxcompiler.dll` alone compiles the shader but cannot sign it, and D3D12
/// refuses unsigned shaders on any machine without Windows Developer Mode — which is every
/// machine a game ships to.
pub fn dxc_libraries() -> Option<[PathBuf; 2]> {
    if !cfg!(windows) {
        return None;
    }
    let dir = match std::env::var_os("ACKEE_DXC_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe().ok()?.parent()?.to_path_buf(),
    };
    let compiler = dir.join("dxcompiler.dll");
    let signer = dir.join("dxil.dll");
    (compiler.is_file() && signer.is_file()).then_some([compiler, signer])
}

pub use ackee_project::normalize;

/// Path with forward slashes, for embedding in TOML and CMake files.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
