//! The device's own figures over a run (Phase 100A22): its heat, Low Power Mode, battery and
//! the game's memory footprint against its budget, sampled once a second.
//!
//! While a trace is being recorded (`--trace run.ackt`, the editor's timeline) each figure is
//! a counter in it ([`ackee_core::trace::counter`]), beside the frame times, so a trace taken
//! on a phone says whether a slow stretch was the device warming. Whether or not one is, the
//! log says when the footprint first passes its budget, half of what the system lets the game
//! have ([`MemoryState::budget`]), and the peak at the end of the run.

use std::time::{Duration, Instant};

use ackee_platform::power::{self, MemoryState, PowerState};

/// How often the device is read.
const EVERY: Duration = Duration::from_secs(1);

/// The counters' names, each with its unit.
pub const FOOTPRINT: &str = "device.footprint_bytes";
pub const BUDGET: &str = "device.budget_bytes";
pub const AVAILABLE: &str = "device.available_bytes";
pub const THERMAL: &str = "device.thermal_state";
pub const LOW_POWER: &str = "device.low_power";
pub const BATTERY: &str = "device.battery_permille";

/// What the runner keeps between samples.
#[derive(Debug, Default)]
pub(crate) struct DeviceCounters {
    last: Option<Instant>,
    /// The footprint's budget, fixed from the first sample.
    budget: Option<u64>,
    peak: u64,
    /// Whether the log has said the footprint passed the budget.
    told: bool,
}

/// One sample's counters, by name: what [`DeviceCounters::tick`] files.
pub fn counters(
    power: Option<PowerState>,
    memory: Option<MemoryState>,
    budget: Option<u64>,
    battery: Option<f32>,
) -> Vec<(&'static str, i64)> {
    let mut out = Vec::new();
    let bytes = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
    if let Some(memory) = memory {
        out.push((FOOTPRINT, bytes(memory.footprint)));
        if let Some(available) = memory.available {
            out.push((AVAILABLE, bytes(available)));
        }
    }
    if let Some(budget) = budget {
        out.push((BUDGET, bytes(budget)));
    }
    if let Some(power) = power {
        out.push((THERMAL, power.heat as i64));
        out.push((LOW_POWER, i64::from(power.low_power)));
    }
    if let Some(level) = battery {
        out.push((BATTERY, (level.clamp(0.0, 1.0) * 1000.0).round() as i64));
    }
    out
}

impl DeviceCounters {
    /// One frame: reads the device when a second has passed.
    pub(crate) fn tick(&mut self) {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < EVERY)
        {
            return;
        }
        self.last = Some(now);
        let memory = power::memory();
        if self.budget.is_none() {
            self.budget = memory.and_then(|memory| memory.budget());
        }
        if let Some(memory) = memory {
            self.peak = self.peak.max(memory.footprint);
            if let Some(budget) = self.budget
                && memory.footprint > budget
                && !self.told
            {
                self.told = true;
                ackee_core::log::warn!(
                    footprint_mb = memory.footprint >> 20,
                    budget_mb = budget >> 20,
                    "the game's memory footprint is over the device's budget"
                );
            }
        }
        if !ackee_core::trace::is_recording() {
            return;
        }
        for (name, value) in counters(power::read(), memory, self.budget, power::battery()) {
            ackee_core::trace::counter(name, value);
        }
    }

    /// Says the run's peak footprint against its budget, once, at the end.
    pub(crate) fn report(&self) {
        if self.peak == 0 {
            return;
        }
        ackee_core::log::info!(
            peak_mb = self.peak >> 20,
            budget_mb = self.budget.map_or(0, |budget| budget >> 20),
            "the game's memory footprint"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform::power::Heat;

    #[test]
    fn a_sample_files_each_figure_in_its_unit() {
        let filed = counters(
            Some(PowerState {
                heat: Heat::Serious,
                low_power: true,
            }),
            Some(MemoryState {
                footprint: 700 << 20,
                available: Some(2300 << 20),
                physical: Some(6 << 30),
            }),
            Some(1500 << 20),
            Some(0.734),
        );
        assert_eq!(
            filed,
            [
                (FOOTPRINT, 700 << 20),
                (AVAILABLE, 2300 << 20),
                (BUDGET, 1500 << 20),
                (THERMAL, 2),
                (LOW_POWER, 1),
                (BATTERY, 734),
            ]
        );
        // A desktop without a battery or a thermal state files only its memory.
        let desk = counters(
            None,
            Some(MemoryState {
                footprint: 1,
                available: None,
                physical: None,
            }),
            None,
            None,
        );
        assert_eq!(desk, [(FOOTPRINT, 1)]);
    }
}
