//! Using parts up.

use ackee_scene::assembly::{AssemblyDesc, WornBy};

use crate::{Built, Parts, Running};

/// What an assembly was put through for a while.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Use {
    pub seconds: f32,
    /// Metres it went.
    pub distance: f32,
    /// Of its engine: what it did, how fast it turned and how hot it was.
    pub running: Running,
    pub rpm: f32,
    pub heat: f32,
}

/// Wears the parts that are on. Those that failed by it, by their number.
pub fn wear(desc: &mut AssemblyDesc, built: &Built, parts: &Parts, used: &Use) -> Vec<usize> {
    let (mut load, mut over, mut hot) = (0.0, 0.0, 0.0);
    if let Some(engine) = &built.engine {
        let most = built
            .values
            .get("engine.peak_power")
            .copied()
            .unwrap_or(0.0);
        // Turning at all is a little of what full power is.
        let turns = (used.rpm / engine.limit).clamp(0.0, 2.0);
        load = (used.running.power.max(0.0) / most.max(1.0))
            .min(1.5)
            .max(0.02 * turns);
        over = (used.rpm / engine.limit - 1.0).max(0.0) * 10.0;
        // From ten degrees below what it may have.
        hot = ((used.heat - engine.max_heat) / 10.0 + 1.0).clamp(0.0, 5.0);
    }
    let knocks = used.running.knock.max(0.0) * load.min(1.0);
    let mut failed = Vec::new();
    for index in built.places.values().filter_map(|place| place.part) {
        let fitted = &mut desc.parts[index];
        let Some(how) = (parts.get(&fitted.part)).and_then(|part| part.wear.as_ref()) else {
            continue;
        };
        let goes = match how.by {
            WornBy::Time => used.seconds / 3600.0,
            WornBy::Work => used.seconds / 3600.0 * load,
            WornBy::Distance => used.distance / 1000.0,
        };
        let faster = 1.0 + how.heat * hot + how.knock * knocks + how.over_rev * over;
        fitted.wear = (fitted.wear + goes / how.life * faster).min(1.0);
        if !fitted.failed && fitted.wear >= how.fails_at {
            fitted.failed = true;
            failed.push(index);
        }
    }
    failed.sort_unstable();
    failed
}
