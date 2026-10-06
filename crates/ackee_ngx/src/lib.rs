//! A C shim over NVIDIA NGX (DLSS Super Resolution, DLAA and, from interface version 2, Ray
//! Reconstruction, from interface version 3, Frame Generation, from interface version 4, the
//! game's own NGX project id, from interface version 5, Super Resolution render presets, and from
//! interface version 6, D3D12 evaluations recorded into the caller's command list), loaded at run
//! time by `ackee_upscale::dlss` (Phase 22).
//!
//! The work is in `src/shim.cpp`, which `build.rs` compiles against NVIDIA's DLSS SDK when
//! `DLSS_SDK` names it on 64-bit Windows. Its functions are called `ackee_ngx_impl_*`; this file
//! re-exports each under the `ackee_ngx_*` name `include/ackee_ngx.h` documents, which is what
//! puts them in `ackee_ngx.dll`'s export table (a cdylib exports its Rust `no_mangle` functions,
//! not the C++ objects linked into it).
//!
//! Built without the SDK -- on Linux, in CI, or on a machine without it -- every function is a
//! stub: [`ackee_ngx_version`] returns 0 and the rest return `ACKEE_NGX_UNAVAILABLE` with a
//! reason, so `ackee_upscale` reports DLSS unavailable rather than failing to load.
#![expect(unsafe_code, reason = "the NGX shim is loaded and called through FFI")]

use std::ffi::{c_char, c_void};

/// The call succeeded.
pub const ACKEE_NGX_OK: i32 = 0;
/// DLSS cannot run here; the reason says why.
pub const ACKEE_NGX_UNAVAILABLE: i32 = 1;

/// Writes the stub's reason into a caller's error buffer and returns `ACKEE_NGX_UNAVAILABLE`.
#[cfg(not(ackee_ngx_sdk))]
fn unavailable(err: *mut c_char, err_len: usize) -> i32 {
    const REASON: &[u8] = b"ackee_ngx.dll was built without the NVIDIA DLSS SDK \
        (set DLSS_SDK to the SDK's directory and rebuild ackee_ngx)";
    if !err.is_null() && err_len > 0 {
        let length = REASON.len().min(err_len - 1);
        // SAFETY: the caller promises `err` points at `err_len` writable bytes; at most
        // `err_len - 1` bytes and the terminating NUL are written.
        unsafe {
            std::ptr::copy_nonoverlapping(REASON.as_ptr(), err.cast::<u8>(), length);
            *err.add(length) = 0;
        }
    }
    ACKEE_NGX_UNAVAILABLE
}

/// Declares each shim function once: the C++ import (with the SDK) and the exported wrapper
/// (always), whose body is the stub expression when the SDK is absent.
macro_rules! shim {
    ($(
        $(#[$doc:meta])*
        fn $name:ident => $imp:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? = $stub:expr;
    )*) => {
        #[cfg(ackee_ngx_sdk)]
        unsafe extern "C" {
            $(fn $imp($($arg: $ty),*) $(-> $ret)?;)*
        }

        $(
            $(#[$doc])*
            ///
            /// # Safety
            ///
            /// The pointers must be valid as `include/ackee_ngx.h` describes: live NGX contexts
            /// and features from this library, live graphics API objects, and error buffers of
            /// at least `err_len` writable bytes.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? {
                #[cfg(ackee_ngx_sdk)]
                {
                    // SAFETY: the arguments are passed through unchanged to the C++
                    // implementation, which has the same contract as this function.
                    unsafe { $imp($($arg),*) }
                }
                #[cfg(not(ackee_ngx_sdk))]
                {
                    let _ = ($($arg,)*);
                    $stub
                }
            }
        )*
    };
}

/// The shim's interface version: 6 when built with the DLSS SDK, 0 without. Version 2 adds Ray
/// Reconstruction to version 1, version 3 adds Frame Generation, version 4 the game's own
/// project id, version 5 Super Resolution render presets and NGX's memory statistic, and
/// version 6 D3D12 evaluations recorded into the caller's command list, each changing nothing
/// of the versions before it.
#[unsafe(no_mangle)]
pub extern "C" fn ackee_ngx_version() -> u32 {
    #[cfg(ackee_ngx_sdk)]
    {
        unsafe extern "C" {
            fn ackee_ngx_impl_version() -> u32;
        }
        // SAFETY: the C++ function takes nothing and returns a constant.
        unsafe { ackee_ngx_impl_version() }
    }
    #[cfg(not(ackee_ngx_sdk))]
    {
        0
    }
}

shim! {
    /// Names the game's NGX project id (interface 4).
    fn ackee_ngx_set_project_id => ackee_ngx_impl_set_project_id(
        project_id: *const c_char,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Creates a DLSS feature on D3D12 with a Super Resolution render preset (interface 5).
    fn ackee_ngx_d3d12_create_dlss_preset => ackee_ngx_impl_d3d12_create_dlss_preset(
        context: *mut c_void,
        desc: *const c_void,
        preset: u32,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a DLSS feature's creation on Vulkan with a Super Resolution render preset
    /// (interface 5).
    fn ackee_ngx_vulkan_create_dlss_preset => ackee_ngx_impl_vulkan_create_dlss_preset(
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: *const c_void,
        preset: u32,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// The video memory NGX's DLSS library has allocated, in bytes (interface 5).
    fn ackee_ngx_dlss_vram => ackee_ngx_impl_dlss_vram(
        context: *mut c_void,
        out_bytes: *mut u64,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records one DLSS evaluation into the caller's D3D12 command list (interface 6).
    fn ackee_ngx_d3d12_evaluate_dlss_on_list => ackee_ngx_impl_d3d12_evaluate_dlss_on_list(
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        colour: *mut c_void,
        depth: *mut c_void,
        motion: *mut c_void,
        exposure: *mut c_void,
        output: *mut c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records one Ray Reconstruction evaluation into the caller's D3D12 command list
    /// (interface 6).
    fn ackee_ngx_d3d12_evaluate_rr_on_list => ackee_ngx_impl_d3d12_evaluate_rr_on_list(
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records one Frame Generation evaluation into the caller's D3D12 command list
    /// (interface 6).
    fn ackee_ngx_d3d12_evaluate_fg_on_list => ackee_ngx_impl_d3d12_evaluate_fg_on_list(
        context: *mut c_void,
        command_list: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// NGX's optimal render size for a quality mode at an output size.
    fn ackee_ngx_optimal_settings => ackee_ngx_impl_optimal_settings(
        context: *mut c_void,
        output_width: u32,
        output_height: u32,
        quality: i32,
        out: *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Initialises NGX on a D3D12 device and queue.
    fn ackee_ngx_d3d12_create_context => ackee_ngx_impl_d3d12_create_context(
        device: *mut c_void,
        queue: *mut c_void,
        data_path: *const u16,
        engine_version: *const c_char,
        out_context: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Creates a DLSS feature on a D3D12 context.
    fn ackee_ngx_d3d12_create_dlss => ackee_ngx_impl_d3d12_create_dlss(
        context: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Evaluates DLSS on a D3D12 context's queue.
    fn ackee_ngx_d3d12_evaluate_dlss => ackee_ngx_impl_d3d12_evaluate_dlss(
        context: *mut c_void,
        feature: *mut c_void,
        colour: *mut c_void,
        depth: *mut c_void,
        motion: *mut c_void,
        exposure: *mut c_void,
        output: *mut c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Releases a D3D12 DLSS feature.
    fn ackee_ngx_d3d12_release_dlss => ackee_ngx_impl_d3d12_release_dlss(
        context: *mut c_void,
        feature: *mut c_void,
    ) = ();

    /// Destroys a D3D12 context.
    fn ackee_ngx_d3d12_destroy_context => ackee_ngx_impl_d3d12_destroy_context(
        context: *mut c_void,
    ) = ();

    /// The Vulkan instance extensions NGX needs.
    fn ackee_ngx_vulkan_instance_extensions => ackee_ngx_impl_vulkan_instance_extensions(
        out: *mut c_char,
        out_len: usize,
        needed: *mut usize,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// The Vulkan device extensions NGX needs on a physical device.
    fn ackee_ngx_vulkan_device_extensions => ackee_ngx_impl_vulkan_device_extensions(
        instance: *mut c_void,
        physical_device: *mut c_void,
        out: *mut c_char,
        out_len: usize,
        needed: *mut usize,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Initialises NGX on a Vulkan device.
    fn ackee_ngx_vulkan_create_context => ackee_ngx_impl_vulkan_create_context(
        instance: *mut c_void,
        physical_device: *mut c_void,
        device: *mut c_void,
        get_instance_proc_addr: *mut c_void,
        get_device_proc_addr: *mut c_void,
        data_path: *const u16,
        engine_version: *const c_char,
        out_context: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a DLSS feature's creation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_create_dlss => ackee_ngx_impl_vulkan_create_dlss(
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a DLSS evaluation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_evaluate_dlss => ackee_ngx_impl_vulkan_evaluate_dlss(
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        colour: *const c_void,
        depth: *const c_void,
        motion: *const c_void,
        exposure: *const c_void,
        output: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Releases a Vulkan DLSS feature.
    fn ackee_ngx_vulkan_release_dlss => ackee_ngx_impl_vulkan_release_dlss(
        context: *mut c_void,
        feature: *mut c_void,
    ) = ();

    /// Destroys a Vulkan context.
    fn ackee_ngx_vulkan_destroy_context => ackee_ngx_impl_vulkan_destroy_context(
        context: *mut c_void,
    ) = ();

    /// Whether DLSS Ray Reconstruction can run on a context's device (interface version 2).
    fn ackee_ngx_rr_available => ackee_ngx_impl_rr_available(
        context: *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Ray Reconstruction's optimal render size for a quality mode at an output size.
    fn ackee_ngx_rr_optimal_settings => ackee_ngx_impl_rr_optimal_settings(
        context: *mut c_void,
        output_width: u32,
        output_height: u32,
        quality: i32,
        out: *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Creates a Ray Reconstruction feature on a D3D12 context.
    fn ackee_ngx_d3d12_create_rr => ackee_ngx_impl_d3d12_create_rr(
        context: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Evaluates Ray Reconstruction on a D3D12 context's queue.
    fn ackee_ngx_d3d12_evaluate_rr => ackee_ngx_impl_d3d12_evaluate_rr(
        context: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a Ray Reconstruction feature's creation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_create_rr => ackee_ngx_impl_vulkan_create_rr(
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a Ray Reconstruction evaluation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_evaluate_rr => ackee_ngx_impl_vulkan_evaluate_rr(
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Whether DLSS Frame Generation can run on a context's device (interface version 3).
    fn ackee_ngx_fg_available => ackee_ngx_impl_fg_available(
        context: *mut c_void,
        adapter_luid: *const u8,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Creates a Frame Generation feature on a D3D12 context.
    fn ackee_ngx_d3d12_create_fg => ackee_ngx_impl_d3d12_create_fg(
        context: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Evaluates Frame Generation on a D3D12 context's queue.
    fn ackee_ngx_d3d12_evaluate_fg => ackee_ngx_impl_d3d12_evaluate_fg(
        context: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Releases a D3D12 Frame Generation feature.
    fn ackee_ngx_d3d12_release_fg => ackee_ngx_impl_d3d12_release_fg(
        context: *mut c_void,
        feature: *mut c_void,
    ) = ();

    /// Records a Frame Generation feature's creation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_create_fg => ackee_ngx_impl_vulkan_create_fg(
        context: *mut c_void,
        command_buffer: *mut c_void,
        desc: *const c_void,
        out_feature: *mut *mut c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Records a Frame Generation evaluation into a Vulkan command buffer.
    fn ackee_ngx_vulkan_evaluate_fg => ackee_ngx_impl_vulkan_evaluate_fg(
        context: *mut c_void,
        command_buffer: *mut c_void,
        feature: *mut c_void,
        images: *const c_void,
        frame: *const c_void,
        err: *mut c_char,
        err_len: usize,
    ) -> i32 = unavailable(err, err_len);

    /// Releases a Vulkan Frame Generation feature.
    fn ackee_ngx_vulkan_release_fg => ackee_ngx_impl_vulkan_release_fg(
        context: *mut c_void,
        feature: *mut c_void,
    ) = ();
}
