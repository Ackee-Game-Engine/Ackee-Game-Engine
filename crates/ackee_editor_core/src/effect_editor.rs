//! The effect editor (Phase 76): `*.fx.ron` files read, changed a module at a time as undo
//! steps, converted from `*.particles.ron`, and previewed with the effects debugger's numbers
//! (76f).
//!
//! The preview is the effect as the engine runs it -- each emitter lowered for the tier, its CPU
//! modules run on the fixed step through the graph VM -- seeded, stepped at 1/60 s. A built-in
//! emitter's motion is closed form and a module's steps are fixed, so **scrubbing is exact**:
//! seeking to a time re-simulates from the start and lands on what playing to it shows. At any
//! moment it gives each emitter's live particles, capacity, CPU cost and GPU modules' size, and
//! the warnings of an effect past its budget.

use std::path::{Path, PathBuf};

use ackee_engine::core::math::Vec3;
use ackee_engine::effects::{CpuModules, run_modules};
use ackee_engine::fx::cpu::{CpuModule, CpuStack};
use ackee_engine::fx::debug::{self, BudgetWarning, EffectSummary, EmitterStats};
use ackee_engine::fx::{EffectDesc, LoweredEmitter, Module, Stage, Tier, lower_effect};
use ackee_engine::render::ParticleEmitter;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{ParticlesDesc, SubEmitterDesc};

use crate::editor::Editor;
use crate::history::Edit;
use crate::particle_editor::{PREVIEW_STEP, PreviewParticle};

/// The seed every preview starts from (an engine emitter's own seed, as the particle preview's).
const PREVIEW_SEED: u64 = 0x5eed;

/// One emitter of the preview.
#[derive(Debug)]
struct PreviewEmitter {
    lowered: LoweredEmitter,
    emitter: ParticleEmitter,
    modules: Option<CpuModules>,
    gpu_instructions: usize,
    /// CPU milliseconds the last step took.
    cpu_ms: f32,
}

/// An effect running on its own, with a clock that can be stopped, restarted and scrubbed.
#[derive(Debug)]
pub struct EffectPreview {
    effect: EffectDesc,
    asset_root: PathBuf,
    tier: Tier,
    emitters: Vec<PreviewEmitter>,
    /// Modules that did not compile, with why.
    pub errors: Vec<String>,
    time: f32,
    owed: f32,
    pub playing: bool,
    pub looping: bool,
}

fn sub_emitters(asset_root: &Path, desc: &ParticlesDesc) -> Vec<(SubEmitterDesc, ParticlesDesc)> {
    desc.sub_emitters
        .iter()
        .filter_map(|sub| {
            let text = std::fs::read_to_string(asset_root.join(&sub.particles)).ok()?;
            Some((sub.clone(), ron::from_str::<ParticlesDesc>(&text).ok()?))
        })
        .collect()
}

impl EffectPreview {
    /// A preview of `effect` on `tier`, its modules and sub-emitters read from under
    /// `asset_root`.
    pub fn new(effect: EffectDesc, asset_root: &Path, tier: Tier) -> Self {
        let mut preview = Self {
            effect,
            asset_root: asset_root.to_path_buf(),
            tier,
            emitters: Vec::new(),
            errors: Vec::new(),
            time: 0.0,
            owed: 0.0,
            playing: true,
            looping: true,
        };
        preview.seek(0.0);
        preview
    }

    pub fn effect(&self) -> &EffectDesc {
        &self.effect
    }

    /// Takes a changed effect and runs it back to where the clock was, so an edit shows at the
    /// same moment.
    pub fn set_effect(&mut self, effect: &EffectDesc) {
        if *effect == self.effect {
            return;
        }
        self.effect = effect.clone();
        let time = self.time;
        self.seek(time);
    }

    fn build(&mut self) {
        self.errors.clear();
        let mut emitters = Vec::new();
        for (index, lowered) in lower_effect(&self.effect, self.tier)
            .into_iter()
            .enumerate()
        {
            let seed = if index == 0 {
                PREVIEW_SEED
            } else {
                PREVIEW_SEED ^ (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            };
            let mut emitter = ParticleEmitter::new(lowered.particles.clone(), None, seed);
            emitter.scripted = lowered.stepped();
            emitter.set_sub_emitters(
                sub_emitters(&self.asset_root, &lowered.particles)
                    .into_iter()
                    .map(|(sub, desc)| (sub, desc, None))
                    .collect(),
            );
            // A stopped effect waits for gameplay; the preview starts it.
            emitter.emitting = true;
            let (mut spawn, mut update) = (Vec::new(), Vec::new());
            for (stage, module) in &lowered.cpu {
                match CpuModule::load(&self.asset_root, &module.graph, &module.function) {
                    Ok(m) if *stage == Stage::Spawn => spawn.push(m),
                    Ok(m) => update.push(m),
                    Err(e) => self.errors.push(e),
                }
            }
            let modules = (!spawn.is_empty() || !update.is_empty())
                .then(|| CpuModules::new(CpuStack::new(spawn, update)));
            let mut gpu_instructions = 0;
            for module in &lowered.gpu {
                match ackee_engine::fx::gpu::GpuModule::load(&self.asset_root, &module.graph) {
                    Ok(m) => gpu_instructions += m.instructions,
                    Err(e) => self.errors.push(e),
                }
            }
            emitters.push(PreviewEmitter {
                lowered,
                emitter,
                modules,
                gpu_instructions,
                cpu_ms: 0.0,
            });
        }
        self.emitters = emitters;
    }

    /// Back to the start, playing.
    pub fn restart(&mut self) {
        self.seek(0.0);
        self.playing = true;
    }

    /// The effect as it is `seconds` after it started: made again and stepped there.
    pub fn seek(&mut self, seconds: f32) {
        self.build();
        self.time = 0.0;
        self.owed = 0.0;
        let steps = (seconds.max(0.0) / PREVIEW_STEP).round() as u32;
        for _ in 0..steps {
            self.step();
        }
    }

    fn step(&mut self) {
        for e in &mut self.emitters {
            let started = std::time::Instant::now();
            e.emitter.update(PREVIEW_STEP, &Transform::default());
            if let Some(modules) = e.modules.as_mut() {
                run_modules(&mut e.emitter, modules, PREVIEW_STEP);
            }
            e.cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
        }
        self.time += PREVIEW_STEP;
    }

    /// Moves the clock on by `delta` seconds of wall time while playing, a step at a time; at
    /// the end of the timeline it loops or stops.
    pub fn advance(&mut self, delta: f32) {
        if !self.playing {
            return;
        }
        self.owed += delta.max(0.0);
        while self.owed >= PREVIEW_STEP {
            self.owed -= PREVIEW_STEP;
            if self.time + PREVIEW_STEP > self.timeline() + 1e-4 {
                if self.looping {
                    self.seek(0.0);
                } else {
                    self.playing = false;
                    self.owed = 0.0;
                    return;
                }
            }
            self.step();
        }
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    /// The longest of the emitters' timelines: an emitter with a duration runs that long and
    /// until its last particle can have died, one without shows two of its longest lives.
    pub fn timeline(&self) -> f32 {
        self.emitters
            .iter()
            .map(|e| {
                let d = &e.lowered.particles;
                let life = d.lifetime[0].max(d.lifetime[1]).max(0.1);
                match d.duration {
                    Some(duration) => duration.max(0.0) + life,
                    None => 2.0 * life,
                }
            })
            .fold(0.1, f32::max)
    }

    /// Each emitter, as the debugger lists them.
    pub fn stats(&self) -> Vec<EmitterStats> {
        self.emitters
            .iter()
            .map(|e| EmitterStats {
                name: e.lowered.name.clone(),
                live: e
                    .emitter
                    .with_children()
                    .map(|c| c.particles.len() as u32)
                    .sum(),
                capacity: e.lowered.particles.max_particles,
                dropped: 0,
                cpu_ms: e.cpu_ms,
                gpu_instructions: e.gpu_instructions,
                lights: e
                    .lowered
                    .light
                    .map_or(0, |l| l.max_lights.min(e.emitter.particles.len() as u32)),
            })
            .collect()
    }

    /// The budget warnings at this moment.
    pub fn warnings(&self) -> Vec<BudgetWarning> {
        debug::warnings(&self.effect.budget, &self.stats())
    }

    pub fn summary(&self) -> EffectSummary {
        let lowered: Vec<LoweredEmitter> =
            self.emitters.iter().map(|e| e.lowered.clone()).collect();
        debug::summary(&self.effect, &lowered)
    }

    /// An emitter's simulation, sub-emitters and all.
    pub fn emitter(&self, name: &str) -> Option<&ParticleEmitter> {
        self.emitters
            .iter()
            .find(|e| e.lowered.name == name)
            .map(|e| &e.emitter)
    }

    /// Every live particle of every emitter, as the preview paints them.
    pub fn particles(&self) -> Vec<PreviewParticle> {
        self.emitters
            .iter()
            .flat_map(|e| e.emitter.with_children().flat_map(|c| c.instances()))
            .map(|i| PreviewParticle {
                position: Vec3::from(i.center),
                size: i.size,
                color: i.color,
            })
            .collect()
    }
}

/// A module of an emitter's stacks, by where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModuleAt {
    pub stage: Stage,
    pub index: usize,
}

/// Adds `module` to an emitter's stack (its own stage's unless `stage` says, for a CPU module),
/// at `index` or the end. Returns where it went.
pub fn add_module(
    effect: &mut EffectDesc,
    emitter: &str,
    module: Module,
    stage: Option<Stage>,
    index: Option<usize>,
) -> Result<ModuleAt, String> {
    let stage = match (module.stage(), stage) {
        (Some(own), Some(asked)) if own != asked => {
            return Err(format!(
                "{} belongs in the {} stack, not the {}",
                module.name(),
                own.name(),
                asked.name()
            ));
        }
        (Some(own), _) => own,
        (None, Some(Stage::Render)) => {
            return Err("a CPU module runs in the spawn or the update stack".into());
        }
        (None, asked) => asked.unwrap_or(Stage::Update),
    };
    let stack = effect
        .emitter_mut(emitter)
        .ok_or_else(|| format!("the effect has no emitter `{emitter}`"))?
        .stack_mut(stage);
    let index = index.unwrap_or(stack.len()).min(stack.len());
    stack.insert(index, module);
    Ok(ModuleAt { stage, index })
}

/// Removes a module.
pub fn remove_module(
    effect: &mut EffectDesc,
    emitter: &str,
    at: ModuleAt,
) -> Result<Module, String> {
    let stack = effect
        .emitter_mut(emitter)
        .ok_or_else(|| format!("the effect has no emitter `{emitter}`"))?
        .stack_mut(at.stage);
    if at.index >= stack.len() {
        return Err(format!(
            "the {} stack has {} modules",
            at.stage.name(),
            stack.len()
        ));
    }
    Ok(stack.remove(at.index))
}

/// Moves a module within its stack.
pub fn move_module(
    effect: &mut EffectDesc,
    emitter: &str,
    at: ModuleAt,
    to: usize,
) -> Result<ModuleAt, String> {
    let module = remove_module(effect, emitter, at)?;
    let stack = effect
        .emitter_mut(emitter)
        .expect("found above")
        .stack_mut(at.stage);
    let to = to.min(stack.len());
    stack.insert(to, module);
    Ok(ModuleAt {
        stage: at.stage,
        index: to,
    })
}

/// A module from its text as an effect file writes it: `Rate(30.0)`, `Gravity((0.0, -9.8,
/// 0.0))`, `Lit`.
pub fn parse_module(text: &str) -> Result<Module, String> {
    ron::from_str(text).map_err(|e| format!("`{text}` is not a module: {e}"))
}

/// A module as its file text.
pub fn module_text(module: &Module) -> String {
    ron::ser::to_string(module).unwrap_or_default()
}

impl Editor {
    /// Reads an effect, or a `*.particles.ron` as the effect it converts to.
    pub fn load_effect_file(&self, path: &Path) -> Result<EffectDesc, String> {
        EffectDesc::load(path)
    }

    /// A preview of `effect` on the tier the editor draws with.
    pub fn effect_preview(&self, effect: &EffectDesc) -> EffectPreview {
        EffectPreview::new(effect.clone(), self.asset_root(), Tier::Full)
    }

    /// Writes an effect file as an undo step of the scene's history.
    pub fn save_effect_file(&mut self, path: &Path, effect: &EffectDesc) -> Result<(), String> {
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the effect file is outside the asset directory".to_owned())?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(effect.to_ron()),
            },
            &format!("Save {name}"),
            None,
        )?;
        Ok(())
    }

    /// Changes an effect file through `change`, as one undo step labelled `label`.
    pub fn edit_effect<R>(
        &mut self,
        path: &Path,
        label: &str,
        change: impl FnOnce(&mut EffectDesc) -> Result<R, String>,
    ) -> Result<(R, EffectDesc), String> {
        let mut effect = if path.exists() {
            self.load_effect_file(path)?
        } else {
            EffectDesc::default()
        };
        let result = change(&mut effect)?;
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the effect file is outside the asset directory".to_owned())?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(effect.to_ron()),
            },
            label,
            None,
        )?;
        Ok((result, effect))
    }

    /// Converts a `*.particles.ron` into a `*.fx.ron` beside it (76a), as an undo step, and
    /// returns the new file. The emitter lowers back to the same description, so the effect
    /// runs exactly as the particles file did.
    pub fn convert_particles_file(&mut self, path: &Path) -> Result<PathBuf, String> {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(".particles.ron"))
            .ok_or("not a `*.particles.ron` file")?
            .to_owned();
        let effect = EffectDesc::load(path)?;
        let out = path.with_file_name(format!("{name}{}", ackee_engine::fx::EFFECT_EXTENSION));
        self.save_effect_file(&out, &effect)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_engine::fx::from_particles;

    fn effect() -> EffectDesc {
        EffectDesc {
            emitters: vec![from_particles(
                "sparks",
                &ParticlesDesc {
                    rate: 200.0,
                    max_particles: 40,
                    lifetime: [0.5, 1.0],
                    ..Default::default()
                },
            )],
            ..Default::default()
        }
    }

    #[test]
    fn scrubbing_lands_where_playing_does() {
        let mut played = EffectPreview::new(effect(), Path::new("."), Tier::Full);
        for _ in 0..45 {
            played.advance(PREVIEW_STEP);
        }
        let mut scrubbed = EffectPreview::new(effect(), Path::new("."), Tier::Full);
        scrubbed.seek(played.time());
        assert_eq!(
            played.emitter("sparks").unwrap().particles,
            scrubbed.emitter("sparks").unwrap().particles
        );
        assert_eq!(played.particles(), scrubbed.particles());
    }

    #[test]
    fn an_emitter_at_capacity_warns() {
        let mut preview = EffectPreview::new(effect(), Path::new("."), Tier::Full);
        preview.seek(0.4);
        let stats = preview.stats();
        assert_eq!(stats[0].live, 40);
        let warnings = preview.warnings();
        assert!(
            warnings[0].to_string().contains("at its capacity of 40"),
            "{warnings:?}"
        );
    }

    #[test]
    fn modules_are_added_moved_and_removed_in_their_stacks() {
        let mut e = effect();
        let at = add_module(
            &mut e,
            "sparks",
            parse_module("Gravity((0.0, -9.8, 0.0))").unwrap(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            at,
            ModuleAt {
                stage: Stage::Update,
                index: 0
            }
        );
        let error =
            add_module(&mut e, "sparks", Module::Lit, Some(Stage::Spawn), None).unwrap_err();
        assert!(error.contains("render stack"), "{error}");
        let moved = move_module(
            &mut e,
            "sparks",
            ModuleAt {
                stage: Stage::Spawn,
                index: 0,
            },
            9,
        )
        .unwrap();
        assert_eq!(moved.index, e.emitters[0].spawn.len() - 1);
        let removed = remove_module(
            &mut e,
            "sparks",
            ModuleAt {
                stage: Stage::Update,
                index: 0,
            },
        )
        .unwrap();
        assert_eq!(module_text(&removed), "Gravity((0.0,-9.8,0.0))");
    }
}
