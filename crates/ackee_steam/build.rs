//! Builds the C++ half of the shim against Valve's Steamworks SDK when `STEAMWORKS_SDK` names it
//! and the target is 64-bit Windows with MSVC or 64-bit Linux, and sets `cfg(ackee_steam_sdk)`
//! so `src/lib.rs` exports it. Anywhere else -- no SDK, the WSL CI -- the crate builds as a stub
//! that says it has no Steam in it.
//!
//! Nothing from the SDK is copied: the headers are included from `$STEAMWORKS_SDK/public` and
//! `steam_api64.lib` (`libsteam_api.so`) is linked from `$STEAMWORKS_SDK/redistributable_bin`.
//! The redistributable library itself goes beside the game from the SDK, under Valve's terms
//! (`ackee package` copies it for a game with `[platform] steam_app_id`).
//!
//! Built and run against SDK 1.65 with MSVC. The SDK's headers are included as external headers
//! with their warnings off, so the shim's own code builds at `/W4`. On Windows `steam_api64.dll`
//! is delay-loaded: the shim loads without it and its init says it is missing, where an import
//! would have failed the load with "module not found". On Linux the shim finds
//! `libsteam_api.so` beside itself through `$ORIGIN`, and on macOS `libsteam_api.dylib`
//! (`redistributable_bin/osx`) through `@loader_path`.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ackee_steam_sdk)");
    println!("cargo::rerun-if-env-changed=STEAMWORKS_SDK");
    println!("cargo::rerun-if-changed=src/shim.cpp");
    println!("cargo::rerun-if-changed=include/ackee_steam.h");

    let Some(sdk) = env::var_os("STEAMWORKS_SDK").filter(|sdk| !sdk.is_empty()) else {
        return;
    };
    let sdk = PathBuf::from(sdk);
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let (lib_dir, lib) = match (
        target_os.as_str(),
        target_arch.as_str(),
        target_env.as_str(),
    ) {
        ("windows", "x86_64", "msvc") => ("win64", "steam_api64"),
        ("linux", "x86_64", _) => ("linux64", "steam_api"),
        // One universal library for both Mac architectures; packages are Apple silicon's.
        ("macos", "aarch64" | "x86_64", _) => ("osx", "steam_api"),
        _ => {
            println!(
                "cargo::warning=STEAMWORKS_SDK is set but the target is {target_arch}-{target_os}-{target_env}; \
                 ackee_steam builds as a stub"
            );
            return;
        }
    };
    let include = sdk.join("public");
    let lib_path = sdk.join("redistributable_bin").join(lib_dir);
    if !include.join("steam").join("steam_api.h").is_file() {
        panic!(
            "STEAMWORKS_SDK is '{}', which has no public/steam/steam_api.h; point it at the \
             Steamworks SDK's `sdk` directory, or unset it to build the stub",
            sdk.display()
        );
    }
    println!("cargo::rerun-if-changed={}", include.display());
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .file("src/shim.cpp")
        .include("include")
        .warnings(true);
    if target_env == "msvc" {
        build
            .flag("/EHsc")
            .flag("/utf-8")
            .flag("/external:W0")
            .flag(format!("/external:I{}", include.display()));
    } else {
        build.flag("-isystem").flag(include.display().to_string());
    }
    build.compile("ackee_steam_shim");
    println!("cargo::rustc-link-search=native={}", lib_path.display());
    println!("cargo::rustc-link-lib={lib}");
    if target_os == "windows" {
        println!("cargo::rustc-link-arg=/DELAYLOAD:steam_api64.dll");
        println!("cargo::rustc-link-lib=delayimp");
    } else if target_os == "macos" {
        // The shim finds libsteam_api.dylib beside itself, as `$ORIGIN` does on Linux.
        println!("cargo::rustc-link-arg=-Wl,-rpath,@loader_path");
    } else {
        println!("cargo::rustc-link-arg=-Wl,-rpath,$ORIGIN");
    }
    println!("cargo::rustc-cfg=ackee_steam_sdk");
}
