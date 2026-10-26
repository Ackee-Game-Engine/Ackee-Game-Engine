//! Builds the C++ backends of the middleware shim (Phase 83d) where their SDKs are named, and
//! sets `cfg(ackee_fmod_sdk)` or `cfg(ackee_wwise_sdk)` so `src/lib.rs` sends calls to them.
//!
//! - `FMOD_SDK`: FMOD Studio's API directory, the one with `api/studio/inc/fmod_studio.h` and
//!   `api/core/inc/fmod.h` (the "FMOD Studio API" install). `fmodstudio_vc.lib` and
//!   `fmod_vc.lib` are linked from `api/studio/lib/x64` and `api/core/lib/x64`, and their DLLs
//!   must sit beside the game.
//! - `WWISE_SDK`: Wwise's `SDK` directory, with `include/AK/SoundEngine/Common/AkSoundEngine.h`
//!   and the static libraries under `x64_vc170/Release/lib` (or `WWISE_SDK_LIB` to name
//!   another).
//!
//! Anywhere else -- no SDK, Linux, CI -- the crate builds as a stub that has no backends.
//! Nothing from either SDK is copied into the repository.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ackee_fmod_sdk)");
    println!("cargo::rustc-check-cfg=cfg(ackee_wwise_sdk)");
    println!("cargo::rerun-if-env-changed=FMOD_SDK");
    println!("cargo::rerun-if-env-changed=WWISE_SDK");
    println!("cargo::rerun-if-env-changed=WWISE_SDK_LIB");
    println!("cargo::rerun-if-changed=src/fmod_shim.cpp");
    println!("cargo::rerun-if-changed=src/wwise_shim.cpp");
    println!("cargo::rerun-if-changed=include/ackee_audio_shim.h");

    let windows_msvc = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64");

    if let Some(sdk) = env::var_os("FMOD_SDK").filter(|s| !s.is_empty()) {
        let sdk = PathBuf::from(sdk);
        let studio = sdk.join("api/studio");
        let core = sdk.join("api/core");
        if !windows_msvc {
            println!(
                "cargo::warning=FMOD_SDK is set but the shim's FMOD backend is for x86_64 Windows with MSVC; building without it"
            );
        } else if !studio.join("inc/fmod_studio.h").is_file() || !core.join("inc/fmod.h").is_file()
        {
            panic!(
                "FMOD_SDK is '{}', which has no api/studio/inc/fmod_studio.h or api/core/inc/fmod.h; \
                 point it at the FMOD Studio API's root, or unset it",
                sdk.display()
            );
        } else {
            cc::Build::new()
                .cpp(true)
                .std("c++17")
                .file("src/fmod_shim.cpp")
                .include("include")
                .include(studio.join("inc"))
                .include(core.join("inc"))
                .compile("ackee_audio_shim_fmod");
            println!(
                "cargo::rustc-link-search=native={}",
                studio.join("lib/x64").display()
            );
            println!(
                "cargo::rustc-link-search=native={}",
                core.join("lib/x64").display()
            );
            println!("cargo::rustc-link-lib=fmodstudio_vc");
            println!("cargo::rustc-link-lib=fmod_vc");
            println!("cargo::rustc-cfg=ackee_fmod_sdk");
        }
    }

    if let Some(sdk) = env::var_os("WWISE_SDK").filter(|s| !s.is_empty()) {
        let sdk = PathBuf::from(sdk);
        let lib = env::var_os("WWISE_SDK_LIB")
            .map(PathBuf::from)
            .unwrap_or_else(|| sdk.join("x64_vc170/Release/lib"));
        if !windows_msvc {
            println!(
                "cargo::warning=WWISE_SDK is set but the shim's Wwise backend is for x86_64 Windows with MSVC; building without it"
            );
        } else if !sdk
            .join("include/AK/SoundEngine/Common/AkSoundEngine.h")
            .is_file()
        {
            panic!(
                "WWISE_SDK is '{}', which has no include/AK/SoundEngine/Common/AkSoundEngine.h; \
                 point it at Wwise's SDK directory, or unset it",
                sdk.display()
            );
        } else {
            // The file reader is the SDK sample's (its low-level IO hook), compiled from the
            // SDK where it is, as Audiokinetic's integrations do.
            let samples = sdk.join("samples/SoundEngine");
            let mut build = cc::Build::new();
            build
                .cpp(true)
                .std("c++17")
                .file("src/wwise_shim.cpp")
                .include("include")
                .include(sdk.join("include"))
                .include(samples.join("Common"))
                .include(samples.join("Win32"))
                .define("AK_OPTIMIZED", None)
                .define("UNICODE", None);
            for sample in [
                "Win32/AkDefaultIOHookDeferred.cpp",
                "Common/AkFileLocationBase.cpp",
                "Common/AkMultipleFileLocation.cpp",
                "Common/AkGeneratedSoundBanksResolver.cpp",
                "Common/AkFilePackage.cpp",
                "Common/AkFilePackageLUT.cpp",
            ] {
                let path = samples.join(sample);
                if path.is_file() {
                    build.file(path);
                }
            }
            build.compile("ackee_audio_shim_wwise");
            println!("cargo::rustc-link-search=native={}", lib.display());
            for name in [
                "AkSoundEngine",
                "AkMemoryMgr",
                "AkStreamMgr",
                "AkMusicEngine",
                "AkSpatialAudio",
            ] {
                println!("cargo::rustc-link-lib={name}");
            }
            for system in ["dxguid", "ws2_32", "dsound", "winmm", "ole32", "user32"] {
                println!("cargo::rustc-link-lib={system}");
            }
            println!("cargo::rustc-cfg=ackee_wwise_sdk");
        }
    }
}
