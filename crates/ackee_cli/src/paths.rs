//! Locating the engine and the player.

use std::path::{Path, PathBuf};

/// The engine: `ACKEE_ENGINE_ROOT`; or, for a downloaded build, whose tree is wherever it was
/// unpacked (docs/RELEASING.md), the directory above the `bin/` this executable is in; or the
/// tree this CLI was built from.
pub fn engine_root() -> Result<PathBuf, String> {
    if let Some(root) = std::env::var_os("ACKEE_ENGINE_ROOT").map(PathBuf::from) {
        let root =
            normalize(&root).map_err(|e| format!("engine root `{}`: {e}", root.display()))?;
        return if is_engine(&root) {
            Ok(root)
        } else {
            Err(format!(
                "`{}` does not look like an Ackee engine checkout; set ACKEE_ENGINE_ROOT",
                root.display()
            ))
        };
    }
    // A downloaded build first: the machine that built it may well still have its checkout.
    if let Some(root) = installed_root() {
        return Ok(root);
    }
    let built_from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    if let Ok(root) = normalize(&built_from)
        && is_engine(&root)
    {
        return Ok(root);
    }
    Err(format!(
        "no Ackee engine at `{}`, where this program was built, or around this executable; \
         set ACKEE_ENGINE_ROOT",
        built_from.display()
    ))
}

/// Whether `root` holds both SDKs, which is what everything that asks for the engine needs.
fn is_engine(root: &Path) -> bool {
    root.join("sdk/rust/ackee/Cargo.toml").is_file()
        && root.join("sdk/cpp/ackeeConfig.cmake").is_file()
}

/// The engine a downloaded build was unpacked as: this executable is `<engine>/bin/ackee`.
fn installed_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let root = normalize(bin.parent()?).ok()?;
    is_engine(&root).then_some(root)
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

/// The two libraries a packaged game needs for Steam (Phase 44b), from this installation: the
/// shim, `ackee_steam.dll` (`libackee_steam.so`), from `ACKEE_STEAM_DIR` or beside this
/// executable, and Valve's `steam_api64.dll` (`libsteam_api.so`) beside the shim or, failing
/// that, in the Steamworks SDK `STEAMWORKS_SDK` names (`redistributable_bin/win64`,
/// `redistributable_bin/linux64`). Both or neither: the reason when either is missing.
///
/// The shim is built from `crates/ackee_steam` with `STEAMWORKS_SDK` set; Valve's library is a
/// redistributable of the SDK, which its access agreement lets a developer ship with their
/// game. Neither is ever in this repository.
pub fn steam_libraries() -> Result<[PathBuf; 2], String> {
    let valve = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "steam_api64.dll",
        ("linux", "x86_64") => "libsteam_api.so",
        ("macos", "aarch64") => "libsteam_api.dylib",
        (os, arch) => {
            return Err(format!(
                "Steam's libraries are packaged for 64-bit Windows and Linux and Apple silicon \
                 Macs, not {arch} {os}"
            ));
        }
    };
    let dir = match std::env::var_os("ACKEE_STEAM_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_exe()
            .map_err(|e| e.to_string())?
            .parent()
            .ok_or("this executable has no directory")?
            .to_path_buf(),
    };
    let shim = dir.join(ackee_engine::platform_services::steam_library_name());
    if !shim.is_file() {
        return Err(format!(
            "there is no {} (build it with STEAMWORKS_SDK set: `cargo build -p ackee_steam`)",
            shim.display()
        ));
    }
    let beside = dir.join(valve);
    if beside.is_file() {
        return Ok([shim, beside]);
    }
    let platform = if valve.ends_with(".dll") {
        "win64"
    } else if valve.ends_with(".dylib") {
        "osx"
    } else {
        "linux64"
    };
    let sdk = std::env::var_os("STEAMWORKS_SDK")
        .filter(|sdk| !sdk.is_empty())
        .map(|sdk| {
            PathBuf::from(sdk)
                .join("redistributable_bin")
                .join(platform)
                .join(valve)
        });
    match sdk {
        Some(library) if library.is_file() => Ok([shim, library]),
        Some(library) => Err(format!("there is no {}", library.display())),
        None => Err(format!(
            "there is no {valve} beside {} and STEAMWORKS_SDK is not set",
            shim.display()
        )),
    }
}

pub use ackee_project::normalize;

/// Path with forward slashes, for embedding in TOML and CMake files.
pub fn forward_slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
