//! What the effects debugger shows (76f): each emitter's counts and cost, and the warnings an
//! effect past its budget raises. The editor's effect panel and the MCP tools both read these.
//!
//! The timeline scrubber itself is exact by construction: an effect's built-in motion is closed
//! form and its CPU modules run on the fixed step from a fixed seed, so scrubbing to a time
//! re-simulates from the start in fixed steps and lands on what playing to it shows (the editor's
//! `EffectPreview`).

use crate::effect::{EffectBudget, EffectDesc, LoweredEmitter};

/// One emitter's numbers at a moment.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EmitterStats {
    pub name: String,
    /// Live particles, its sub-emitters' included.
    pub live: u32,
    /// The most it keeps alive.
    pub capacity: u32,
    /// Particles born since the last sample that found no room.
    pub dropped: u32,
    /// CPU milliseconds its update took (simulation and CPU modules).
    pub cpu_ms: f32,
    /// Its GPU modules' naga instruction estimate, summed.
    pub gpu_instructions: usize,
    /// Particle lights it would give the clustered lights.
    pub lights: u32,
}

/// A budget passed, or an emitter that cannot keep up.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetWarning {
    /// The emitter, or `None` for the effect as a whole.
    pub emitter: Option<String>,
    pub message: String,
}

impl std::fmt::Display for BudgetWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.emitter {
            Some(name) => write!(f, "{name}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// The warnings for an effect's emitters at a moment: an emitter at its capacity (particles
/// born with no room are lost), and the effect past its budget's particles, lights or CPU time.
pub fn warnings(budget: &EffectBudget, stats: &[EmitterStats]) -> Vec<BudgetWarning> {
    let mut out = Vec::new();
    for emitter in stats {
        if emitter.capacity > 0 && emitter.live >= emitter.capacity {
            out.push(BudgetWarning {
                emitter: Some(emitter.name.clone()),
                message: format!(
                    "at its capacity of {} particles{}",
                    emitter.capacity,
                    if emitter.dropped > 0 {
                        format!("; {} born with no room", emitter.dropped)
                    } else {
                        String::new()
                    }
                ),
            });
        }
    }
    let live: u32 = stats.iter().map(|s| s.live).sum();
    let lights: u32 = stats.iter().map(|s| s.lights).sum();
    let cpu: f32 = stats.iter().map(|s| s.cpu_ms).sum();
    if let Some(max) = budget.particles
        && live > max
    {
        out.push(BudgetWarning {
            emitter: None,
            message: format!("{live} particles, past the budget of {max}"),
        });
    }
    if let Some(max) = budget.lights
        && lights > max
    {
        out.push(BudgetWarning {
            emitter: None,
            message: format!("{lights} particle lights, past the budget of {max}"),
        });
    }
    if let Some(max) = budget.cpu_ms
        && cpu > max
    {
        out.push(BudgetWarning {
            emitter: None,
            message: format!(
                "{cpu:.3} ms ({:.0} fps) of CPU a frame, past the budget of {max:.3} ms",
                1000.0 / cpu.max(1e-3)
            ),
        });
    }
    out
}

/// What an effect can reach at most, from its stacks alone: the debugger's summary before
/// anything plays.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EffectSummary {
    pub emitters: usize,
    pub modules: usize,
    pub max_particles: u32,
    pub max_lights: u32,
    pub cpu_modules: usize,
    pub gpu_modules: usize,
    pub grids: usize,
}

pub fn summary(effect: &EffectDesc, lowered: &[LoweredEmitter]) -> EffectSummary {
    EffectSummary {
        emitters: effect.emitters.len(),
        modules: effect.emitters.iter().map(|e| e.modules().count()).sum(),
        max_particles: lowered.iter().map(|e| e.particles.max_particles).sum(),
        max_lights: lowered
            .iter()
            .filter_map(|e| e.light.map(|l| l.max_lights.min(e.particles.max_particles)))
            .sum(),
        cpu_modules: lowered.iter().map(|e| e.cpu.len()).sum(),
        gpu_modules: lowered.iter().map(|e| e.gpu.len()).sum(),
        grids: lowered.iter().filter(|e| e.grid.is_some()).count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_emitter_at_capacity_and_an_effect_past_budget_warn() {
        let stats = [
            EmitterStats {
                name: "sparks".into(),
                live: 64,
                capacity: 64,
                dropped: 3,
                ..Default::default()
            },
            EmitterStats {
                name: "smoke".into(),
                live: 100,
                capacity: 256,
                cpu_ms: 0.5,
                lights: 4,
                ..Default::default()
            },
        ];
        let budget = EffectBudget {
            particles: Some(150),
            lights: Some(2),
            cpu_ms: Some(0.25),
        };
        let found: Vec<String> = warnings(&budget, &stats)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(found[0].starts_with("sparks: at its capacity of 64"));
        assert!(found[3].contains("2000 fps"));
    }
}
