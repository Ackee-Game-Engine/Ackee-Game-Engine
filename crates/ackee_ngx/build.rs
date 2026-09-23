//! Builds the C++ half of the shim against NVIDIA's DLSS SDK when `DLSS_SDK` names it and the
//! target is 64-bit Windows with MSVC, and sets `cfg(ackee_ngx_sdk)` so `src/lib.rs` exports it.
//! Anywhere else -- no SDK, Linux, the WSL CI -- the crate builds as a stub that reports it has
//! no NGX in it.
//!
//! Nothing from the SDK is copied: the headers are included from `$DLSS_SDK/include` and
//! `nvsdk_ngx_d.lib` (the /MD build, matching Rust's C runtime) is linked from
//! `$DLSS_SDK/lib/Windows_x86_64/x64`.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(ackee_ngx_sdk)");
    println!("cargo::rerun-if-env-changed=DLSS_SDK");
    println!("cargo::rerun-if-changed=src/shim.cpp");
    println!("cargo::rerun-if-changed=src/vk_min.h");
    println!("cargo::rerun-if-changed=src/vulkan/vulkan.h");
    println!("cargo::rerun-if-changed=include/ackee_ngx.h");

    let Some(sdk) = env::var_os("DLSS_SDK").filter(|sdk| !sdk.is_empty()) else {
        return;
    };
    let sdk = PathBuf::from(sdk);
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_arch != "x86_64" || target_env != "msvc" {
        println!(
            "cargo::warning=DLSS_SDK is set but the target is {target_arch}-{target_os}-{target_env}; \
             ackee_ngx builds as a stub (the shim is for x86_64 Windows with MSVC)"
        );
        return;
    }

    let include = sdk.join("include");
    let lib = sdk.join("lib").join("Windows_x86_64").join("x64");
    if !include.join("nvsdk_ngx_helpers.h").is_file() || !lib.join("nvsdk_ngx_d.lib").is_file() {
        panic!(
            "DLSS_SDK is '{}', which has no include/nvsdk_ngx_helpers.h or \
             lib/Windows_x86_64/x64/nvsdk_ngx_d.lib; point it at the NVIDIA DLSS SDK's root, or \
             unset it to build the stub",
            sdk.display()
        );
    }
    println!("cargo::rerun-if-changed={}", include.display());

    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("src/shim.cpp")
        .include("include")
        .include("src")
        .include(&include)
        // NVIDIA's headers are not ours to warn about.
        .warnings(false)
        .flag("/EHsc")
        .flag("/utf-8")
        .compile("ackee_ngx_shim");

    println!("cargo::rustc-link-search=native={}", lib.display());
    println!("cargo::rustc-link-lib=nvsdk_ngx_d");
    // What the NGX loader in nvsdk_ngx_d.lib calls to find the driver's NGX core (the registry,
    // and the window of the process it is loaded into).
    for system in ["advapi32", "user32"] {
        println!("cargo::rustc-link-lib={system}");
    }
    println!("cargo::rustc-cfg=ackee_ngx_sdk");
}
