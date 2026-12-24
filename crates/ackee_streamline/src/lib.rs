//! NVIDIA Streamline, loaded at run time (Phase 117a,
//! [ADR 0149](../../../docs/adr/0149-nvidia-streamline.md)).
//!
//! Streamline is NVIDIA's own way into DLSS Super Resolution, Ray Reconstruction, Frame
//! Generation and Reflex. Its interposer, `sl.interposer.dll`, sits between a program and the
//! graphics API: it makes the Vulkan instance and device (or is handed the Direct3D 12 one) with
//! what its features need, and owns the window's swapchain while frames are generated.
//!
//! **Nothing is linked and nothing is assumed.** The interposer exports plain C functions, so
//! this crate has their types ([`sys`]) and looks them up in a library it loads, needing no SDK
//! to build and no C++ runtime to run. The library is loaded only when [`Streamline::start`] is
//! called, only on Windows, and only when NVIDIA's signatures on it verify. Every failure
//! is an [`Unavailable`] with the reason, and the engine carries on without Streamline.
//!
//! **One at a time, before the device.** Streamline is process-wide state that has to be started
//! before the graphics device it serves is made, for one graphics API, with the features named
//! up front, and shut down before that device goes. So one [`Streamline`] runs at a time, and
//! [`Streamline::current`] is it; after it is shut down another can start, for the same API.
//!
//! **Updates are off.** Streamline can ask for newer versions of itself and of DLSS while a game
//! runs. A game made with Ackee contacts nobody its author did not choose to, so that is off
//! unless [`Options::allow_updates`] asks for it. NVIDIA's display driver has an updater of its
//! own, `nvngx_update.exe`, that it starts when any program starts DLSS; that is the driver's and
//! nothing here reaches it.

#![cfg_attr(
    windows,
    expect(
        unsafe_code,
        reason = "Streamline is a C interface in a library loaded at run time"
    )
)]

use std::path::PathBuf;

#[cfg(windows)]
mod session;
#[cfg(windows)]
mod signature;
pub mod sys;

#[cfg(windows)]
pub use session::{Streamline, Tag, Token};

/// The interposer's file name.
pub const INTERPOSER: &str = "sl.interposer.dll";

/// The graphics API Streamline is started for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Api {
    D3d12,
    Vulkan,
}

/// A feature of Streamline's the engine uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Feature {
    /// DLSS Super Resolution, and DLAA.
    SuperResolution,
    RayReconstruction,
    FrameGeneration,
    Reflex,
    /// The latency markers Reflex and Frame Generation are told of frames by.
    LatencyMarkers,
}

impl Feature {
    pub const ALL: [Self; 5] = [
        Self::SuperResolution,
        Self::RayReconstruction,
        Self::FrameGeneration,
        Self::Reflex,
        Self::LatencyMarkers,
    ];

    pub fn id(self) -> sys::Feature {
        match self {
            Self::SuperResolution => sys::FEATURE_DLSS,
            Self::RayReconstruction => sys::FEATURE_DLSS_RR,
            Self::FrameGeneration => sys::FEATURE_DLSS_G,
            Self::Reflex => sys::FEATURE_REFLEX,
            Self::LatencyMarkers => sys::FEATURE_PCL,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SuperResolution => "DLSS Super Resolution",
            Self::RayReconstruction => "DLSS Ray Reconstruction",
            Self::FrameGeneration => "DLSS Frame Generation",
            Self::Reflex => "NVIDIA Reflex",
            Self::LatencyMarkers => "latency markers",
        }
    }

    /// The files the feature needs beside the interposer: its plugin, and the NGX library that
    /// plugin loads.
    pub fn files(self) -> &'static [&'static str] {
        match self {
            Self::SuperResolution => &["sl.dlss.dll", "nvngx_dlss.dll"],
            Self::RayReconstruction => &["sl.dlss_d.dll", "nvngx_dlssd.dll"],
            Self::FrameGeneration => &["sl.dlss_g.dll", "nvngx_dlssg.dll"],
            Self::Reflex => &["sl.reflex.dll"],
            Self::LatencyMarkers => &["sl.pcl.dll"],
        }
    }
}

/// The files Streamline needs whatever features it runs.
pub const CORE_FILES: [&str; 2] = [INTERPOSER, "sl.common.dll"];

/// Whether a Streamline library is one of NVIDIA's development builds, which draw debugging text
/// over the game and may not be shipped, from the library's bytes: such a build says "NOT FOR
/// PRODUCTION" in its version resource. NVIDIA's `nvngx_*.dll` libraries do not say which they
/// are, so those are only ever taken from beside a production Streamline.
pub fn is_development_build(library: &[u8]) -> bool {
    let label: Vec<u8> = "NOT FOR PRODUCTION"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    library.windows(label.len()).any(|bytes| bytes == label)
}

/// How to start Streamline.
#[derive(Clone, Debug)]
pub struct Options {
    /// The full path of the folder with the interposer, its plugins and NVIDIA's libraries.
    pub directory: PathBuf,
    pub api: Api,
    pub features: Vec<Feature>,
    /// The GUID-like id the game identifies itself to NVIDIA's driver with.
    pub project_id: String,
    pub engine_version: String,
    /// Lets Streamline download and load newer versions of itself and of DLSS.
    pub allow_updates: bool,
}

/// Why Streamline, or a feature of it, cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable(pub String);

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unavailable {}

/// A Streamline call that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallFailed {
    pub call: &'static str,
    pub code: sys::ResultCode,
}

impl std::fmt::Display for CallFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} failed: {} ({})",
            self.call,
            sys::result_name(self.code),
            self.code
        )
    }
}

impl std::error::Error for CallFailed {}

impl From<CallFailed> for Unavailable {
    fn from(failed: CallFailed) -> Self {
        Self(failed.to_string())
    }
}

/// The first of `directories` that has the interposer.
pub fn find(directories: &[PathBuf]) -> Option<PathBuf> {
    directories
        .iter()
        .find(|directory| directory.join(INTERPOSER).is_file())
        .cloned()
}

/// Streamline where it does not exist: every platform but Windows.
#[cfg(not(windows))]
#[derive(Debug)]
pub struct Streamline {
    never: std::convert::Infallible,
}

#[cfg(not(windows))]
impl Streamline {
    pub fn start(_: &Options) -> Result<&'static Self, Unavailable> {
        Err(Unavailable("Streamline is for Windows only".into()))
    }

    pub fn current() -> Option<&'static Self> {
        None
    }

    pub fn api(&self) -> Api {
        match self.never {}
    }
}
