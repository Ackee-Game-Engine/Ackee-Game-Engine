//! Control buses (Phase 83e): values driven by LFOs and envelopes on the fixed tick, routed to
//! buses' volumes and filters and to voices' volume and pitch.
//!
//! A control bus's value at a tick is a pure function of the tick's number, its settings and
//! the ticks gameplay gated it on and off (or set it): an LFO's phase is `rate × tick × dt`
//! worked out from the tick count each time rather than added up, and an envelope's level from
//! the ticks since its gate changed. So a replay reaches the same values on the same ticks, at
//! one thread or many, with a device or none.
//!
//! What a route does to its target is applied where the record works out a bus's mix (so the
//! record's ducking hears it too) and sent to the device; it is not a report line of its own,
//! since it follows from the project's settings and the gates, which are. Gameplay's gates and
//! sets are report lines: `control <name> gate on|off frame <n>`, `control <name> set <v>
//! frame <n>`.

use std::collections::BTreeMap;

use crate::{Bus, SoundHandle};

/// An LFO's wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LfoShape {
    #[default]
    Sine,
    Triangle,
    Square,
    /// Rising from -1 to 1 each cycle.
    Saw,
    /// A new seeded random value each cycle, held.
    SampleAndHold,
}

impl LfoShape {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "sine" => Self::Sine,
            "triangle" => Self::Triangle,
            "square" => Self::Square,
            "saw" => Self::Saw,
            "sample_and_hold" | "random" => Self::SampleAndHold,
            _ => return None,
        })
    }
}

/// What drives a control bus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModSource {
    /// `offset + depth × wave`, the wave between -1 and 1, `rate` cycles a second, starting
    /// `phase` (0 to 1) into its cycle.
    Lfo {
        shape: LfoShape,
        rate: f32,
        depth: f32,
        offset: f32,
        phase: f32,
        seed: u64,
    },
    /// `offset + depth × level`, the level an ADSR between 0 and 1 that gameplay gates.
    Envelope {
        attack: f32,
        decay: f32,
        sustain: f32,
        release: f32,
        depth: f32,
        offset: f32,
    },
    /// A value gameplay sets ([`Modulation::set`]); `initial` until it does.
    Value { initial: f32 },
}

/// What a route moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModTarget {
    /// A bus's volume is multiplied by the route's value.
    BusVolume(Bus),
    /// A bus's low-pass cutoff (Hz) is the route's value, if lower than its own.
    BusLowPass(Bus),
    /// A bus's high-pass cutoff (Hz) is the route's value, if higher than its own.
    BusHighPass(Bus),
    /// A loop's or positional sound's volume is multiplied by it on the device.
    VoiceVolume(SoundHandle),
    /// A voice's playback rate is multiplied by it on the device.
    VoicePitch(SoundHandle),
}

impl ModTarget {
    /// `<bus>.volume`, `<bus>.low_pass` or `<bus>.high_pass`.
    pub fn parse_bus(text: &str) -> Option<Self> {
        let (bus, what) = text.rsplit_once('.')?;
        let bus = Bus::parse(bus)?;
        Some(match what {
            "volume" => Self::BusVolume(bus),
            "low_pass" => Self::BusLowPass(bus),
            "high_pass" => Self::BusHighPass(bus),
            _ => return None,
        })
    }
}

/// A route: the control's value `v` mapped to `from + (to - from) × v` (a cutoff on a log
/// scale), sent to a target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModRoute {
    pub target: ModTarget,
    pub from: f32,
    pub to: f32,
}

impl ModRoute {
    pub fn map(&self, value: f32) -> f32 {
        match self.target {
            ModTarget::BusLowPass(_) | ModTarget::BusHighPass(_) => {
                let (a, b) = (self.from.max(1.0).ln(), self.to.max(1.0).ln());
                libm::expf(a + (b - a) * value.clamp(0.0, 1.0))
            }
            _ => (self.from + (self.to - self.from) * value).max(0.0),
        }
    }
}

/// One control bus.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlBus {
    pub source: ModSource,
    pub routes: Vec<ModRoute>,
    /// The tick its gate last opened and closed (an envelope's), and the level it had when it
    /// closed.
    gate_on: Option<u64>,
    gate_off: Option<(u64, f32)>,
    /// A value gameplay set.
    set: Option<f32>,
    value: f32,
}

impl ControlBus {
    pub fn new(source: ModSource) -> Self {
        let mut bus = Self {
            source,
            routes: Vec::new(),
            gate_on: None,
            gate_off: None,
            set: None,
            value: 0.0,
        };
        bus.value = bus.value_at(0, 0.0);
        bus
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    /// Its value at `tick` with ticks of `dt` seconds.
    fn value_at(&self, tick: u64, dt: f64) -> f32 {
        match self.source {
            ModSource::Value { initial } => self.set.unwrap_or(initial),
            ModSource::Lfo {
                shape,
                rate,
                depth,
                offset,
                phase,
                seed,
            } => {
                let cycles = f64::from(phase) + f64::from(rate) * tick as f64 * dt;
                let at = cycles - libm::floor(cycles);
                let wave = match shape {
                    LfoShape::Sine => libm::sin(2.0 * std::f64::consts::PI * at),
                    LfoShape::Triangle => 1.0 - 4.0 * (at - 0.5).abs(),
                    LfoShape::Square => {
                        if at < 0.5 {
                            1.0
                        } else {
                            -1.0
                        }
                    }
                    LfoShape::Saw => 2.0 * at - 1.0,
                    LfoShape::SampleAndHold => {
                        let cycle = libm::floor(cycles) as i64 as u64;
                        let mut z = seed ^ cycle.wrapping_mul(0x9E37_79B9_7F4A_7C15);
                        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                        z ^= z >> 31;
                        (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
                    }
                };
                (f64::from(offset) + f64::from(depth) * wave) as f32
            }
            ModSource::Envelope {
                attack,
                decay,
                sustain,
                release,
                depth,
                offset,
            } => {
                let level = self.envelope(tick, dt, attack, decay, sustain, release);
                offset + depth * level
            }
        }
    }

    fn envelope(
        &self,
        tick: u64,
        dt: f64,
        attack: f32,
        decay: f32,
        sustain: f32,
        release: f32,
    ) -> f32 {
        let sustain = sustain.clamp(0.0, 1.0);
        let attack_decay = |since: f64| -> f32 {
            let (a, d) = (f64::from(attack.max(0.0)), f64::from(decay.max(0.0)));
            if since < a {
                (since / a) as f32
            } else if since < a + d {
                (1.0 - (1.0 - f64::from(sustain)) * (since - a) / d) as f32
            } else {
                sustain
            }
        };
        match (self.gate_on, self.gate_off) {
            (Some(on), off) if off.is_none_or(|(off, _)| off < on) => {
                attack_decay((tick.saturating_sub(on)) as f64 * dt)
            }
            (_, Some((off, from))) => {
                let since = tick.saturating_sub(off) as f64 * dt;
                let r = f64::from(release.max(0.0));
                if since >= r {
                    0.0
                } else {
                    (f64::from(from) * (1.0 - since / r)) as f32
                }
            }
            _ => 0.0,
        }
    }
}

/// Every control bus, by name, and the tick they are on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Modulation {
    buses: BTreeMap<String, ControlBus>,
    tick: u64,
    dt: f64,
}

impl Modulation {
    /// Defines (or redefines) a control bus.
    pub fn define(&mut self, name: &str, source: ModSource, routes: Vec<ModRoute>) {
        let mut bus = ControlBus::new(source);
        bus.routes = routes;
        bus.value = bus.value_at(self.tick, self.dt);
        self.buses.insert(name.to_owned(), bus);
    }

    pub fn is_empty(&self) -> bool {
        self.buses.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&ControlBus> {
        self.buses.get(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.buses.keys().map(String::as_str)
    }

    /// Whether `name` is a value control bus, the kind [`Modulation::set`] moves.
    pub fn is_value(&self, name: &str) -> bool {
        matches!(
            self.get(name).map(|bus| &bus.source),
            Some(ModSource::Value { .. })
        )
    }

    /// Whether `name` is an envelope control bus, the kind [`Modulation::gate`] opens.
    pub fn is_envelope(&self, name: &str) -> bool {
        matches!(
            self.get(name).map(|bus| &bus.source),
            Some(ModSource::Envelope { .. })
        )
    }

    /// Opens or closes an envelope's gate on the current tick; whether the bus exists.
    pub fn gate(&mut self, name: &str, on: bool) -> bool {
        let (tick, dt) = (self.tick, self.dt);
        let Some(bus) = self.buses.get_mut(name) else {
            return false;
        };
        if on {
            bus.gate_on = Some(tick);
        } else if bus.gate_on.is_some()
            && bus
                .gate_off
                .is_none_or(|(off, _)| off < bus.gate_on.unwrap_or(0))
        {
            let level = match bus.source {
                ModSource::Envelope {
                    attack,
                    decay,
                    sustain,
                    release,
                    ..
                } => bus.envelope(tick, dt, attack, decay, sustain, release),
                _ => 0.0,
            };
            bus.gate_off = Some((tick, level));
        }
        bus.value = bus.value_at(tick, dt);
        true
    }

    /// Sets a value bus's value; whether the bus exists.
    pub fn set(&mut self, name: &str, value: f32) -> bool {
        let (tick, dt) = (self.tick, self.dt);
        let Some(bus) = self.buses.get_mut(name) else {
            return false;
        };
        bus.set = value.is_finite().then_some(value);
        bus.value = bus.value_at(tick, dt);
        true
    }

    /// Moves every control bus to the next fixed tick of `dt` seconds.
    pub fn tick(&mut self, dt: f64) {
        self.tick += 1;
        self.dt = dt;
        let tick = self.tick;
        for bus in self.buses.values_mut() {
            bus.value = bus.value_at(tick, dt);
        }
    }

    /// The tick it is on.
    pub fn ticks(&self) -> u64 {
        self.tick
    }

    /// The factor a bus's volume is multiplied by, and the low- and high-pass cutoffs routes
    /// put on it (`None` for none).
    pub fn bus(&self, bus: Bus) -> (f32, Option<f32>, Option<f32>) {
        let mut volume = 1.0;
        let (mut low, mut high): (Option<f32>, Option<f32>) = (None, None);
        for control in self.buses.values() {
            for route in &control.routes {
                let v = route.map(control.value);
                match route.target {
                    ModTarget::BusVolume(b) if b == bus => volume *= v,
                    ModTarget::BusLowPass(b) if b == bus => {
                        low = Some(low.map_or(v, |l| l.min(v)));
                    }
                    ModTarget::BusHighPass(b) if b == bus => {
                        high = Some(high.map_or(v, |h| h.max(v)));
                    }
                    _ => {}
                }
            }
        }
        (volume, low, high)
    }

    /// Every voice route's target and value now.
    pub fn voice_routes(&self) -> Vec<(ModTarget, f32)> {
        self.buses
            .values()
            .flat_map(|control| {
                control
                    .routes
                    .iter()
                    .filter_map(|route| match route.target {
                        ModTarget::VoiceVolume(_) | ModTarget::VoicePitch(_) => {
                            Some((route.target, route.map(control.value)))
                        }
                        _ => None,
                    })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 1.0 / 60.0;

    fn lfo(shape: LfoShape) -> ModSource {
        ModSource::Lfo {
            shape,
            rate: 1.0,
            depth: 1.0,
            offset: 0.0,
            phase: 0.0,
            seed: 9,
        }
    }

    #[test]
    fn an_lfo_is_where_its_tick_says() {
        let mut m = Modulation::default();
        m.define("wobble", lfo(LfoShape::Sine), Vec::new());
        for _ in 0..15 {
            m.tick(DT);
        }
        // A quarter of a second at 1 Hz: the sine's peak.
        assert!((m.get("wobble").unwrap().value() - 1.0).abs() < 1e-6);
        for _ in 0..30 {
            m.tick(DT);
        }
        assert!((m.get("wobble").unwrap().value() + 1.0).abs() < 1e-6);
        // Ten thousand ticks later it has not drifted: the phase is worked from the count.
        let mut far = Modulation::default();
        far.define("wobble", lfo(LfoShape::Triangle), Vec::new());
        for _ in 0..60_000 {
            far.tick(DT);
        }
        assert!((far.get("wobble").unwrap().value() - -1.0).abs() < 1e-4);
    }

    #[test]
    fn sample_and_hold_follows_its_seed() {
        let values = |seed: u64| {
            let mut m = Modulation::default();
            m.define(
                "r",
                ModSource::Lfo {
                    shape: LfoShape::SampleAndHold,
                    rate: 2.0,
                    depth: 1.0,
                    offset: 0.0,
                    phase: 0.0,
                    seed,
                },
                Vec::new(),
            );
            (0..120)
                .map(|_| {
                    m.tick(DT);
                    m.get("r").unwrap().value()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(values(1), values(1));
        assert_ne!(values(1), values(2));
        let v = values(1);
        // Held for half a second (30 ticks) at a time.
        assert_eq!(v[0], v[28]);
        assert_ne!(v[28], v[31]);
    }

    #[test]
    fn an_envelope_attacks_decays_holds_and_releases() {
        let mut m = Modulation::default();
        m.define(
            "swell",
            ModSource::Envelope {
                attack: 0.5,
                decay: 0.5,
                sustain: 0.5,
                release: 1.0,
                depth: 1.0,
                offset: 0.0,
            },
            Vec::new(),
        );
        assert_eq!(m.get("swell").unwrap().value(), 0.0);
        m.gate("swell", true);
        for _ in 0..15 {
            m.tick(DT);
        }
        assert!((m.get("swell").unwrap().value() - 0.5).abs() < 1e-6);
        for _ in 0..15 {
            m.tick(DT);
        }
        assert!((m.get("swell").unwrap().value() - 1.0).abs() < 1e-6);
        for _ in 0..60 {
            m.tick(DT);
        }
        assert!((m.get("swell").unwrap().value() - 0.5).abs() < 1e-6);
        m.gate("swell", false);
        for _ in 0..30 {
            m.tick(DT);
        }
        assert!((m.get("swell").unwrap().value() - 0.25).abs() < 1e-6);
        for _ in 0..30 {
            m.tick(DT);
        }
        assert_eq!(m.get("swell").unwrap().value(), 0.0);
    }

    #[test]
    fn routes_map_onto_buses() {
        let mut m = Modulation::default();
        m.define(
            "wind",
            ModSource::Value { initial: 0.0 },
            vec![
                ModRoute {
                    target: ModTarget::BusVolume(Bus::Ambience),
                    from: 0.25,
                    to: 1.0,
                },
                ModRoute {
                    target: ModTarget::BusLowPass(Bus::Ambience),
                    from: 500.0,
                    to: 20_000.0,
                },
            ],
        );
        let (volume, low, high) = m.bus(Bus::Ambience);
        assert_eq!((volume, high), (0.25, None));
        assert!((low.unwrap() - 500.0).abs() < 0.01);
        assert!(m.set("wind", 1.0));
        let (volume, low, _) = m.bus(Bus::Ambience);
        assert_eq!(volume, 1.0);
        assert!((low.unwrap() - 20_000.0).abs() < 1.0);
        assert_eq!(m.bus(Bus::Music), (1.0, None, None));
        assert!(!m.set("nothing", 1.0));
        assert_eq!(
            ModTarget::parse_bus("ambience.low_pass"),
            Some(ModTarget::BusLowPass(Bus::Ambience))
        );
    }
}
