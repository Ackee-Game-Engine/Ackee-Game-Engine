//! The mix a project describes (Phase 40a): buses beyond the four fixed ones, which bus ducks
//! under which, the master bus's dynamics, and snapshots that blend bus settings by name.
//!
//! Everything here runs on the calling thread and moves only when the engine says time has
//! passed ([`crate::Audio::advance`]), so a snapshot asked to blend in over a second is all the
//! way in on the frame a second later, on every machine and with or without a device. The
//! device is sent the result each frame and eases to it over the frame, so it does not click.

use std::collections::BTreeMap;

use crate::dsp::{CompressorSettings, DuckSettings, EqBand, FilterSettings};

/// A bus a project adds: a name and the bus it plays into.
#[derive(Debug, Clone, PartialEq)]
pub struct BusDef {
    pub name: String,
    /// `master`, another fixed bus, or a bus defined before this one.
    pub parent: String,
}

/// One bus ducking under another: dialogue (`by`) ducks music (`bus`).
#[derive(Debug, Clone, PartialEq)]
pub struct DuckDef {
    pub bus: String,
    pub by: String,
    pub settings: DuckSettings,
}

/// What a snapshot does to one bus. What it leaves out it leaves alone.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SnapshotBus {
    /// Multiplies the bus's volume (so the player's own setting still counts).
    pub volume: Option<f32>,
    /// A low-pass cutoff in Hz.
    pub low_pass: Option<f32>,
    /// A high-pass cutoff in Hz.
    pub high_pass: Option<f32>,
    /// The bus's EQ bands, by [`FilterSettings::eq`]'s order (a low shelf, a peak and a high
    /// shelf): each one given replaces the bus's own, blended in by the snapshot's weight.
    pub eq: [Option<EqBand>; 3],
}

/// A named set of bus settings (`pause`, `underwater`), blended in and out by weight.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// By bus name.
    pub buses: BTreeMap<String, SnapshotBus>,
}

/// The master bus's dynamics.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MasterDynamics {
    pub compressor: Option<CompressorSettings>,
    /// The limiter's ceiling in dBFS; none for no limiter.
    pub limiter_db: Option<f32>,
}

/// Everything a project says about its mix.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixConfig {
    pub buses: Vec<BusDef>,
    pub ducks: Vec<DuckDef>,
    pub snapshots: BTreeMap<String, Snapshot>,
    pub master: MasterDynamics,
}

/// A weight easing towards a target over a time, advanced by the caller's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Blend {
    from: f32,
    to: f32,
    elapsed: f64,
    seconds: f64,
}

impl Blend {
    pub(crate) fn new(from: f32, to: f32, seconds: f32) -> Self {
        Self {
            from,
            to,
            elapsed: 0.0,
            seconds: if seconds.is_finite() {
                f64::from(seconds.max(0.0))
            } else {
                0.0
            },
        }
    }

    /// Where it is now.
    pub(crate) fn value(&self) -> f32 {
        if self.done() {
            self.to
        } else {
            let t = (self.elapsed / self.seconds) as f32;
            self.from + (self.to - self.from) * t
        }
    }

    pub(crate) fn seconds(&self) -> f64 {
        self.seconds
    }

    /// Whether it has arrived. A sum of frame times is never exact, so a millionth of a second
    /// short counts as there: a blend of a second at 60 frames a second arrives on frame 60.
    pub(crate) fn done(&self) -> bool {
        self.elapsed >= self.seconds - 1.0e-6
    }

    pub(crate) fn advance(&mut self, dt: f64) {
        if !self.done() {
            self.elapsed += dt.max(0.0);
        }
    }
}

/// A bus's settings once snapshots are applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BusMix {
    pub volume: f32,
    pub filter: FilterSettings,
}

/// Applies `snapshot`'s settings for `bus` at `weight` to `mix`.
pub(crate) fn apply_snapshot(mix: &mut BusMix, snapshot: &SnapshotBus, weight: f32) {
    if weight <= 0.0 {
        return;
    }
    if let Some(volume) = snapshot.volume {
        mix.volume *= 1.0 + (volume.max(0.0) - 1.0) * weight;
    }
    let mut target = mix.filter;
    if let Some(hz) = snapshot.low_pass {
        target.low_pass = hz;
    }
    if let Some(hz) = snapshot.high_pass {
        target.high_pass = hz;
    }
    for (band, wanted) in target.eq.iter_mut().zip(snapshot.eq) {
        if let Some(wanted) = wanted {
            *band = wanted;
        }
    }
    mix.filter = mix.filter.lerp(target.clamped(), weight);
}

/// Checks a config: every parent and every ducking bus exists, and names are not reused.
/// `fixed` are the names that always exist.
pub fn validate(config: &MixConfig, fixed: &[&str]) -> Result<(), String> {
    let mut known: Vec<&str> = fixed.to_vec();
    for bus in &config.buses {
        let name = bus.name.as_str();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(format!(
                "bus `{name}`: a bus name is lowercase letters, digits and `_`"
            ));
        }
        if known.contains(&name) {
            return Err(format!("bus `{name}` is defined twice"));
        }
        if !known.contains(&bus.parent.as_str()) {
            return Err(format!(
                "bus `{name}` plays into `{}`, which is not a bus defined before it",
                bus.parent
            ));
        }
        known.push(name);
    }
    if known.len() > crate::fx::MAX_BUSES {
        return Err(format!(
            "{} buses; a mixer has at most {}",
            known.len(),
            crate::fx::MAX_BUSES
        ));
    }
    for duck in &config.ducks {
        for name in [&duck.bus, &duck.by] {
            if !known.contains(&name.as_str()) {
                return Err(format!("ducking names `{name}`, which is not a bus"));
            }
        }
        if duck.bus == duck.by {
            return Err(format!("bus `{}` cannot duck under itself", duck.bus));
        }
    }
    for (name, snapshot) in &config.snapshots {
        for bus in snapshot.buses.keys() {
            if !known.contains(&bus.as_str()) {
                return Err(format!(
                    "snapshot `{name}` names `{bus}`, which is not a bus"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blend_of_a_second_arrives_on_the_sixtieth_frame() {
        let mut blend = Blend::new(0.0, 1.0, 1.0);
        for frame in 1..=60 {
            blend.advance(f64::from(1.0f32 / 60.0));
            if frame < 60 {
                assert!(!blend.done(), "frame {frame}");
                assert!(blend.value() < 1.0);
            }
        }
        assert!(blend.done());
        assert_eq!(blend.value(), 1.0);
    }

    #[test]
    fn a_snapshot_multiplies_volume_and_blends_filters() {
        let mut mix = BusMix {
            volume: 0.8,
            filter: FilterSettings::OFF,
        };
        let underwater = SnapshotBus {
            volume: Some(0.5),
            low_pass: Some(500.0),
            high_pass: None,
            eq: [
                None,
                Some(EqBand {
                    freq: 2_000.0,
                    gain_db: -9.0,
                    q: 2.0,
                }),
                None,
            ],
        };
        let mut half = mix;
        apply_snapshot(&mut mix, &underwater, 1.0);
        assert!((mix.volume - 0.4).abs() < 1e-6);
        assert!((mix.filter.low_pass - 500.0).abs() < 0.01);
        assert_eq!(
            mix.filter.eq[1].gain_db, -9.0,
            "the peak band, all the way in"
        );
        assert_eq!(
            mix.filter.eq[0],
            FilterSettings::OFF.eq[0],
            "the others left alone"
        );
        // Half in: the gain in decibels half way, the frequency half way on a log scale.
        apply_snapshot(&mut half, &underwater, 0.5);
        assert!((half.filter.eq[1].gain_db + 4.5).abs() < 1e-4);
        assert!(
            (half.filter.eq[1].freq - 1_414.2).abs() < 0.5,
            "{}",
            half.filter.eq[1].freq
        );
    }

    #[test]
    fn configs_that_name_missing_buses_are_refused() {
        let fixed = ["master", "ambience", "sfx", "music"];
        let mut config = MixConfig {
            buses: vec![BusDef {
                name: "dialogue".into(),
                parent: "master".into(),
            }],
            ..Default::default()
        };
        assert!(validate(&config, &fixed).is_ok());
        config.buses.push(BusDef {
            name: "radio".into(),
            parent: "voices".into(),
        });
        assert!(validate(&config, &fixed).unwrap_err().contains("voices"));
        config.buses.pop();
        config.ducks.push(DuckDef {
            bus: "music".into(),
            by: "dialog".into(),
            settings: DuckSettings::default(),
        });
        assert!(validate(&config, &fixed).unwrap_err().contains("dialog"));
    }
}
