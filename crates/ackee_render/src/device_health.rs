//! What becomes of the GPU device when the driver gives up on it.
//!
//! A driver reset (a TDR on Windows), an unplugged eGPU or a device that runs out of memory
//! loses the device. wgpu reports that through two callbacks, and its default for an error no
//! error scope caught is to panic -- so before this module, a reset in a shipped game was a
//! crash: no shutdown systems, no save, nothing in the log about why. Now:
//!
//! - The device-lost callback records the reason, and the next [`Renderer::render_world`]
//!   returns [`RenderError::DeviceLost`]. The windowed runner already stops on a frame's error
//!   the clean way: it logs it, leaves the event loop and runs the shutdown systems.
//! - Running out of GPU memory is treated the same way, since nothing after it can be trusted.
//! - A validation or internal error is a bug in the engine. A debug build panics on it as wgpu
//!   did, so tests and development still stop at the first one; a release build logs each
//!   distinct message once and keeps drawing, rather than taking a player's game down.
//! - Once the device is lost, the errors every later call reports are expected and only
//!   logged at debug level.
//!
//! [`Renderer::render_world`]: crate::Renderer::render_world
//! [`RenderError::DeviceLost`]: crate::RenderError::DeviceLost

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use crate::RenderError;

/// How many distinct error messages a release build reports before it stops listing them.
const MAX_REPORTED: usize = 256;

/// Whether the device is still usable, shared with the device's callbacks.
#[derive(Debug, Default)]
pub(crate) struct DeviceHealth {
    /// Why the device can no longer be used, once it cannot.
    lost: Mutex<Option<String>>,
    /// The error messages a release build has logged already, so one that recurs every frame
    /// is reported once.
    reported: Mutex<HashSet<String>>,
    /// The GPU's breadcrumbs, read into the crash report when the device is lost (Phase 85e).
    breadcrumbs: crate::gpu_breadcrumbs::Reader,
}

impl DeviceHealth {
    /// Installs the device's lost and uncaptured-error callbacks and returns what they report
    /// into. Called once per device; renderers that share a device share its health.
    pub(crate) fn watch(device: &wgpu::Device) -> Arc<Self> {
        let health = Arc::new(Self {
            breadcrumbs: crate::gpu_breadcrumbs::Reader::of(device),
            ..Self::default()
        });
        let on_lost = Arc::clone(&health);
        device.set_device_lost_callback(move |reason, message| {
            on_lost.device_lost(reason, &message);
        });
        let on_error = Arc::clone(&health);
        device.on_uncaptured_error(Arc::new(move |error| on_error.uncaptured(&error)));
        health
    }

    /// `Err(DeviceLost)` once the device is gone.
    pub(crate) fn check(&self) -> Result<(), RenderError> {
        match &*lock(&self.lost) {
            Some(reason) => Err(RenderError::DeviceLost(reason.clone())),
            None => Ok(()),
        }
    }

    pub(crate) fn device_lost(&self, reason: wgpu::DeviceLostReason, message: &str) {
        // A device dropped on purpose (a renderer shutting down) is not a failure.
        if matches!(reason, wgpu::DeviceLostReason::Destroyed) {
            tracing::debug!(message, "the GPU device was destroyed");
            return;
        }
        let why = if message.is_empty() {
            format!("{reason:?}")
        } else {
            message.to_owned()
        };
        tracing::error!(reason = %why, "the GPU device was lost");
        self.mark_lost(why);
    }

    fn uncaptured(&self, error: &wgpu::Error) {
        if lock(&self.lost).is_some() {
            tracing::debug!(%error, "a GPU error after the device was lost");
            return;
        }
        match error {
            wgpu::Error::OutOfMemory { .. } => {
                tracing::error!(%error, "the GPU ran out of memory");
                self.mark_lost(format!("the GPU ran out of memory: {error}"));
            }
            wgpu::Error::Validation { .. } | wgpu::Error::Internal { .. } => {
                if cfg!(debug_assertions) {
                    panic!("wgpu error: {error}");
                }
                if self.first_report(&error.to_string()) {
                    tracing::error!(%error, "a GPU error (later repeats are not logged)");
                }
            }
        }
    }

    fn mark_lost(&self, why: String) {
        let mut lost = lock(&self.lost);
        if lost.is_none() {
            // A report on disk where the game set crash reports up (Phase 29); nothing
            // otherwise. With the GPU's breadcrumbs in it where DRED recorded them (85e).
            if let Some(breadcrumbs) = self.breadcrumbs.read() {
                ackee_report::set_gpu_breadcrumbs(Some(breadcrumbs));
            }
            ackee_report::write_report(ackee_report::ReportKind::DeviceLost, Some(&why));
            *lost = Some(why);
        }
    }

    /// Whether `message` is new; the first [`MAX_REPORTED`] distinct ones are.
    fn first_report(&self, message: &str) -> bool {
        let mut reported = lock(&self.reported);
        reported.len() < MAX_REPORTED && reported.insert(message.to_owned())
    }
}

/// A poisoned lock still holds a usable value: the callbacks only ever set it.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_device_fails_the_next_check_with_its_reason() {
        let health = DeviceHealth::default();
        assert!(health.check().is_ok());
        health.device_lost(wgpu::DeviceLostReason::Unknown, "TDR");
        let Err(RenderError::DeviceLost(reason)) = health.check() else {
            panic!("the device should be lost");
        };
        assert_eq!(reason, "TDR");
    }

    #[test]
    fn a_destroyed_device_is_not_a_failure() {
        let health = DeviceHealth::default();
        health.device_lost(wgpu::DeviceLostReason::Destroyed, "dropped");
        assert!(health.check().is_ok());
    }

    #[test]
    fn the_first_reason_is_kept() {
        let health = DeviceHealth::default();
        health.mark_lost("first".into());
        health.mark_lost("second".into());
        let Err(RenderError::DeviceLost(reason)) = health.check() else {
            panic!("the device should be lost");
        };
        assert_eq!(reason, "first");
    }

    #[test]
    fn each_message_is_reported_once_up_to_a_limit() {
        let health = DeviceHealth::default();
        assert!(health.first_report("a"));
        assert!(!health.first_report("a"));
        for i in 0..MAX_REPORTED * 2 {
            health.first_report(&i.to_string());
        }
        assert_eq!(lock(&health.reported).len(), MAX_REPORTED);
        assert!(!health.first_report("never seen"));
    }
}
