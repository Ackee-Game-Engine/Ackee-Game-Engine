//! The window's low latency mode (ABI 1.51, ADR 0126): NVIDIA Reflex where the machine has it.
//!
//! A low latency mode has the GPU's driver decide when each frame starts, so that a frame
//! reaches the GPU just as the GPU is free and no input waits in a queue.
//! [`Context::low_latency_technology`] says which technology the window has, and
//! [`Context::low_latency_reason`] why it has none; [`Context::set_low_latency`] asks for a
//! mode, which is kept on every machine with a renderer and acted on where a technology is
//! available, and [`Context::low_latency`] reads it back (the same mode the graphics settings
//! call `low_latency` by name); [`Context::latency_report`] gives the latency figures a menu or
//! an overlay shows.
//!
//! On an engine older than 1.51 there is no technology and no reason, nothing is set, the mode
//! reads as off and there is no report.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// The driver technology behind a window's low latency mode
/// ([`Context::low_latency_technology`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LatencyTechnology {
    /// NVIDIA Reflex.
    NvidiaReflex,
}

impl LatencyTechnology {
    /// The technology's name as its owner writes it, for a settings menu's label.
    pub fn name(self) -> &'static str {
        match self {
            Self::NvidiaReflex => "NVIDIA Reflex",
        }
    }

    /// The technology the engine numbers `index` (`ACKEE_LATENCY_TECH_*`), if this SDK knows it.
    fn from_index(index: u32) -> Option<Self> {
        match index {
            ACKEE_LATENCY_TECH_NVIDIA_REFLEX => Some(Self::NvidiaReflex),
            _ => None,
        }
    }
}

/// What a game asks of the low latency mode ([`Context::set_low_latency`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LowLatencyMode {
    /// The driver does not pace frames.
    #[default]
    Off,
    /// The driver starts each frame just in time for the GPU.
    On,
    /// As `On`, and the GPU keeps its clocks up while it waits for a CPU-bound game, at some
    /// cost in power.
    Boost,
}

impl LowLatencyMode {
    /// The engine's number for the mode (`ACKEE_LOW_LATENCY_*`).
    fn index(self) -> u32 {
        match self {
            Self::Off => ACKEE_LOW_LATENCY_OFF,
            Self::On => ACKEE_LOW_LATENCY_ON,
            Self::Boost => ACKEE_LOW_LATENCY_BOOST,
        }
    }

    fn from_index(index: u32) -> Option<Self> {
        match index {
            ACKEE_LOW_LATENCY_OFF => Some(Self::Off),
            ACKEE_LOW_LATENCY_ON => Some(Self::On),
            ACKEE_LOW_LATENCY_BOOST => Some(Self::Boost),
            _ => None,
        }
    }
}

/// The GPU driver's own latency figures, each the mean of the frames it timed whole, in
/// milliseconds ([`LatencyReport::driver`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DriverLatency {
    /// How many frames the figures are the mean of.
    pub frames: u32,
    /// From the simulation's start to the GPU finishing the frame: the whole of what the game
    /// and the GPU add to latency.
    pub total_ms: f32,
    /// From the simulation's start to the driver handing the frame on: the game's share.
    pub game_ms: f32,
    /// From the frame entering the operating system's render queue to the GPU finishing it:
    /// the queue's and the GPU's share.
    pub render_ms: f32,
    pub simulation_ms: f32,
    pub render_submit_ms: f32,
    pub present_ms: f32,
    pub driver_ms: f32,
    pub os_render_queue_ms: f32,
    pub gpu_render_ms: f32,
}

/// The window's latest latency figures, in milliseconds ([`Context::latency_report`]).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LatencyReport {
    /// The newest frame whose real present returned, as the engine numbers frames.
    pub frame: u64,
    /// The engine's own measure: from a frame's input being read to the present of its real
    /// frame returning, smoothed.
    pub input_to_present_ms: f32,
    /// The driver's figures, once it has reported any; `None` where there is no technology and
    /// while the mode's report is not filled yet.
    pub driver: Option<DriverLatency>,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 low latency calls.
    pub fn has_low_latency(&self) -> bool {
        self.api().abi_minor >= ACKEE_LOW_LATENCY_MINOR
    }

    /// The technology the window's low latency mode would run on. `None` where it has none (a
    /// GPU or a driver without one, a game without a window: [`Context::low_latency_reason`]
    /// says which), for a technology newer than this SDK, and on an older host.
    pub fn low_latency_technology(&self) -> Option<LatencyTechnology> {
        if !self.has_low_latency() {
            return None;
        }
        LatencyTechnology::from_index(host_call!(self, low_latency_technology))
    }

    /// Why the window has no low latency mode, for a menu to show beside the greyed setting;
    /// `None` where a technology is available, and on an older host.
    pub fn low_latency_reason(&self) -> Option<String> {
        if !self.has_low_latency() {
            return None;
        }
        let reason = read_text(|buffer| {
            host_call!(
                self,
                low_latency_reason,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        });
        (!reason.is_empty()).then_some(reason)
    }

    /// Asks for a low latency mode. It is kept on any machine with a renderer and acted on
    /// where a technology is available, from the next frame. False without a renderer and on
    /// an older host.
    pub fn set_low_latency(&mut self, mode: LowLatencyMode) -> bool {
        self.has_low_latency() && host_call!(self, low_latency_set, mode.index())
    }

    /// The low latency mode asked for; off without a renderer and on an older host.
    pub fn low_latency(&self) -> LowLatencyMode {
        if !self.has_low_latency() {
            return LowLatencyMode::Off;
        }
        LowLatencyMode::from_index(host_call!(self, low_latency_get)).unwrap_or_default()
    }

    /// The latest latency figures. `None` before the first frame was presented, without a
    /// renderer and on an older host.
    pub fn latency_report(&self) -> Option<LatencyReport> {
        if !self.has_low_latency() {
            return None;
        }
        let mut out = AckeeLatencyReport {
            struct_size: size_of::<AckeeLatencyReport>() as u32,
            ..AckeeLatencyReport::default()
        };
        host_call!(self, latency_report, &mut out).then(|| LatencyReport {
            frame: out.frame,
            input_to_present_ms: out.input_to_present_ms,
            driver: (out.driver_frames != 0).then_some(DriverLatency {
                frames: out.driver_frames,
                total_ms: out.driver_total_ms,
                game_ms: out.driver_game_ms,
                render_ms: out.driver_render_ms,
                simulation_ms: out.simulation_ms,
                render_submit_ms: out.render_submit_ms,
                present_ms: out.present_ms,
                driver_ms: out.driver_ms,
                os_render_queue_ms: out.os_render_queue_ms,
                gpu_render_ms: out.gpu_render_ms,
            }),
        })
    }
}
