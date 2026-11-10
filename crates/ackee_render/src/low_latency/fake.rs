//! A low latency backend that drives no driver and writes down what it was asked, for tests of
//! the pacing and the markers on a machine without the mode.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::{
    DriverStatus, FrameTimings, LatencyBackend, LatencyMarker, LatencyTechnology, SleepSettings,
};

/// One thing a [`FakeLatency`] was asked, in the order it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    Mode(SleepSettings),
    Sleep,
    Marker(LatencyMarker, u64),
    Reconfigured,
}

#[derive(Debug, Default)]
struct Inner {
    calls: Vec<Call>,
    refuse_modes: bool,
    timings: Vec<FrameTimings>,
    /// How long each sleep takes while the mode is on: the least interval asked for, measured
    /// from the sleep before, as a driver keeps it.
    last_sleep: Option<Duration>,
    mode: SleepSettings,
}

/// The backend: share it with the test through an [`Arc`], which is a backend too.
#[derive(Debug, Default)]
pub struct FakeLatency {
    inner: Mutex<Inner>,
}

impl FakeLatency {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Everything asked so far, in order.
    pub fn calls(&self) -> Vec<Call> {
        self.inner().calls.clone()
    }

    /// The modes set so far, in order.
    pub fn modes(&self) -> Vec<SleepSettings> {
        self.inner()
            .calls
            .iter()
            .filter_map(|call| match call {
                Call::Mode(settings) => Some(*settings),
                _ => None,
            })
            .collect()
    }

    /// How many times the sleep was called.
    pub fn sleeps(&self) -> usize {
        self.inner()
            .calls
            .iter()
            .filter(|call| matches!(call, Call::Sleep))
            .count()
    }

    /// The markers sent so far, in order.
    pub fn markers(&self) -> Vec<(LatencyMarker, u64)> {
        self.inner()
            .calls
            .iter()
            .filter_map(|call| match call {
                Call::Marker(marker, frame) => Some((*marker, *frame)),
                _ => None,
            })
            .collect()
    }

    /// Has every mode set from now on refused, or accepted again.
    pub fn refuse_modes(&self, refuse: bool) {
        self.inner().refuse_modes = refuse;
    }

    /// What [`LatencyBackend::timings`] reports from now on.
    pub fn set_timings(&self, timings: Vec<FrameTimings>) {
        self.inner().timings = timings;
    }
}

impl LatencyBackend for Arc<FakeLatency> {
    fn technology(&self) -> LatencyTechnology {
        LatencyTechnology::NvidiaReflex
    }

    fn set_sleep_mode(&self, settings: SleepSettings) -> Result<(), String> {
        let mut inner = self.inner();
        if inner.refuse_modes {
            return Err("the fake driver was told to refuse".to_owned());
        }
        inner.mode = settings;
        inner.calls.push(Call::Mode(settings));
        Ok(())
    }

    /// Waits as a driver keeping the least interval would: until that long after the sleep
    /// before returned.
    fn sleep(&self) -> Result<(), String> {
        let due = {
            let mut inner = self.inner();
            inner.calls.push(Call::Sleep);
            let interval = Duration::from_micros(u64::from(inner.mode.minimum_interval_us));
            inner.last_sleep.map(|last| last + interval)
        };
        if let Some(due) = due {
            let mut margin = crate::presentation::SleepMargin::default();
            crate::presentation::wait_until(due, &mut margin);
        }
        self.inner().last_sleep = Some(ackee_core::profile::now());
        Ok(())
    }

    fn marker(&self, marker: LatencyMarker, frame: u64) {
        self.inner().calls.push(Call::Marker(marker, frame));
    }

    fn timings(&self) -> Vec<FrameTimings> {
        self.inner().timings.clone()
    }

    fn status(&self) -> Option<DriverStatus> {
        let inner = self.inner();
        Some(DriverStatus {
            low_latency: inner.mode.mode != super::LowLatencyMode::Off,
            application_sleeps: inner.last_sleep.is_some(),
            sleep_interval_us: inner.mode.minimum_interval_us,
        })
    }

    fn reconfigure(&self, configure: &mut dyn FnMut()) {
        configure();
        self.inner().calls.push(Call::Reconfigured);
    }
}
