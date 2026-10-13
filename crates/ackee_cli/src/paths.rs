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

/// The Agility SDK's D3D12 runtime a packaged game may carry, if this installation has one:
/// `D3D12Core.dll` in a `D3D12` directory in `ACKEE_AGILITY_DIR` or beside this executable,
/// which is where `scripts/fetch-agility.ps1` puts it (Phase 28b).
///
/// Optional in every sense. The renderer hands it to wgpu's Independent Devices support when it
/// sits in `D3D12\` beside the player, and falls back to the system's runtime where it will not
/// load; a game without it runs on the system's runtime, with whatever Shader Model that has.
/// The debug layer, `D3D12SDKLayers.dll`, is for developers' machines and is never carried.
pub fn agility_runtime() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let dir = match std::env::var_os("ACKEE_AGILITY_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe().ok()?.parent()?.to_path_buf(),
    };
    let runtime = dir.join("D3D12").join("D3D12Core.dll");
    runtime.is_file().then_some(runtime)
}

/// The libraries a packaged game needs for DLSS, if this installation has them, from
/// `ACKEE_DLSS_DIR` or beside this executable: `ackee_ngx.dll` and `nvngx_dlss.dll` first, then
/// whichever of `nvngx_dlssd.dll` (Ray Reconstruction) and `nvngx_dlssg.dll` (Frame
/// Generation) are there too.
///
/// DLSS is optional at run time: `ackee_upscale` loads the shim when it finds one, and a game
/// without it upscales with FSR instead. The shim is built from `crates/ackee_ngx` when the
/// DLSS SDK is present, and `scripts/fetch-dlss.ps1` copies NVIDIA's libraries out of the SDK.
///
/// Both or neither: the shim alone has no model to run, and NVIDIA's library alone has nothing
/// in the engine that calls it. The two extras are only worth carrying beside that pair.
pub fn dlss_libraries() -> Option<Vec<PathBuf>> {
    if !cfg!(windows) {
        return None;
    }
    let dir = match std::env::var_os("ACKEE_DLSS_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe().ok()?.parent()?.to_path_buf(),
    };
    let shim = dir.join("ackee_ngx.dll");
    let super_resolution = dir.join("nvngx_dlss.dll");
    if !(shim.is_file() && super_resolution.is_file()) {
        return None;
    }
    let mut libraries = vec![shim, super_resolution];
    libraries.extend(
        ["nvngx_dlssd.dll", "nvngx_dlssg.dll"]
            .into_iter()
            .map(|name| dir.join(name))
            .filter(|path| path.is_file()),
    );
    Some(libraries)
}

/// What a game with a Steam app id carries for Steam (ADR 0082, ADR 0098): the engine's shim,
/// `ackee_steam`, from `ACKEE_STEAM_DIR` or beside this executable, and Valve's own library
/// (`steam_api64.dll`, `libsteam_api.so`) from the SDK `STEAMWORKS_SDK` names. Why not, when
/// one is missing or the shim is the stub built without the SDK.
///
/// Both or neither, as for DLSS: the shim is useless without Valve's library, and Valve's
/// library has nothing in the game that calls it without the shim.
pub fn steam_libraries() -> Result<[PathBuf; 2], String> {
    let (sdk_dir, valve_name) = match std::env::consts::OS {
        "windows" => ("win64", "steam_api64.dll"),
        "linux" => ("linux64", "libsteam_api.so"),
        other => return Err(format!("the Steam shim is not built for {other}")),
    };
    let sdk = std::env::var_os("STEAMWORKS_SDK")
        .filter(|sdk| !sdk.is_empty())
        .ok_or(
            "STEAMWORKS_SDK is not set, so there is no Steamworks SDK to take Valve's library from",
        )?;
    let valve = PathBuf::from(sdk)
        .join("redistributable_bin")
        .join(sdk_dir)
        .join(valve_name);
    if !valve.is_file() {
        return Err(format!("no `{}` in the Steamworks SDK", valve.display()));
    }
    let dir = match std::env::var_os("ACKEE_STEAM_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("this executable has no directory")?
            .to_path_buf(),
    };
    let shim = dir.join(format!(
        "{}ackee_steam{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let bytes = std::fs::read(&shim).map_err(|_| {
        format!(
            "no `{}`; build it with `cargo build --release -p ackee_steam` with STEAMWORKS_SDK set",
            shim.display()
        )
    })?;
    if !names_library(&bytes, valve_name) {
        return Err(format!(
            "`{}` is the stub built without the Steamworks SDK; rebuild it with STEAMWORKS_SDK set",
            shim.display()
        ));
    }
    Ok([shim, valve])
}

/// Whether a library's bytes name `library`: the shim built against the SDK imports Valve's
/// library by name (an import, or a `DT_NEEDED` entry), and the stub names nothing of Valve's.
fn names_library(bytes: &[u8], library: &str) -> bool {
    let needle = library.as_bytes();
    bytes
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shim_built_against_the_sdk_is_told_from_the_stub() {
        let real = b"MZ...KERNEL32.dll\0STEAM_API64.dll\0VCRUNTIME140.dll";
        let stub = b"MZ...KERNEL32.dll\0VCRUNTIME140.dll\0set STEAMWORKS_SDK";
        assert!(names_library(real, "steam_api64.dll"));
        assert!(!names_library(stub, "steam_api64.dll"));
        assert!(names_library(
            b"\x7fELF...libsteam_api.so\0",
            "libsteam_api.so"
        ));
    }
}

pub use ackee_project::normalize;

/// Path with forward slashes, for embedding in TOML and CMake files.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
