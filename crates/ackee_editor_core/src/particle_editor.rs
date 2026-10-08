//! The particle editor (Phase 41f): `*.particles.ron` files -- an emitter's settings, the form
//! a sub-emitter names -- read, written as undo steps, made new, and previewed live.
//!
//! The preview is the emitter itself on the CPU, seeded, stepped at 1/60 s: what the Downlevel
//! tier draws, and what every tier simulates. So it can be played, paused, restarted and
//! scrubbed along a timeline, and scrubbing to a time shows exactly what playing to it shows.
//! The panel paints its particles from above or the side; the editor's tests drive it here.

use std::path::{Path, PathBuf};

use ackee_engine::core::math::Vec3;
use ackee_engine::render::ParticleEmitter;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::ParticlesDesc;

use crate::editor::Editor;
use crate::history::Edit;

/// The preview's step: the same frame time every run, so a time is always the same picture.
pub const PREVIEW_STEP: f32 = 1.0 / 60.0;

/// The seed every preview starts from.
const PREVIEW_SEED: u64 = 0x5eed;

/// One particle as the preview paints it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewParticle {
    pub position: Vec3,
    pub size: f32,
    pub color: [f32; 4],
}

/// An emitter running on its own, with a clock that can be stopped, restarted and moved.
#[derive(Debug)]
pub struct ParticlePreview {
    desc: ParticlesDesc,
    /// Sub-emitters' settings, read from their files.
    subs: Vec<(ackee_engine::scene::format::SubEmitterDesc, ParticlesDesc)>,
    emitter: ParticleEmitter,
    /// Seconds since the emitter started.
    time: f32,
    /// Time the clock owes the emitter, less than a step.
    owed: f32,
    pub playing: bool,
    /// Whether the clock goes back to the start at the end of the timeline.
    pub looping: bool,
    asset_root: PathBuf,
}

impl ParticlePreview {
    /// A preview of `desc`, its sub-emitters read from their files under `asset_root`.
    pub fn new(desc: ParticlesDesc, asset_root: &Path) -> Self {
        let mut preview = Self {
            emitter: ParticleEmitter::new(desc.clone(), None, PREVIEW_SEED),
            desc: ParticlesDesc::default(),
            subs: Vec::new(),
            time: 0.0,
            owed: 0.0,
            playing: true,
            looping: true,
            asset_root: asset_root.to_path_buf(),
        };
        preview.set_desc(&desc);
        preview
    }

    /// The settings being previewed.
    pub fn desc(&self) -> &ParticlesDesc {
        &self.desc
    }

    /// Takes new settings: the emitter starts again from them and runs back to where the clock
    /// was, so an edit shows at the same moment of the effect.
    pub fn set_desc(&mut self, desc: &ParticlesDesc) {
        if *desc == self.desc {
            return;
        }
        if desc.sub_emitters != self.desc.sub_emitters {
            self.subs = desc
                .sub_emitters
                .iter()
                .filter_map(|sub| {
                    let text =
                        std::fs::read_to_string(self.asset_root.join(&sub.particles)).ok()?;
                    let child = ron::from_str::<ParticlesDesc>(&text).ok()?;
                    Some((sub.clone(), child))
                })
                .collect();
        }
        self.desc = desc.clone();
        let time = self.time;
        self.seek(time);
    }

    /// Back to the start, playing.
    pub fn restart(&mut self) {
        self.seek(0.0);
        self.playing = true;
    }

    /// The emitter as it is `seconds` after it started: made again and stepped there.
    pub fn seek(&mut self, seconds: f32) {
        let mut emitter = ParticleEmitter::new(self.desc.clone(), None, PREVIEW_SEED);
        emitter.set_sub_emitters(
            self.subs
                .iter()
                .map(|(sub, desc)| (sub.clone(), desc.clone(), None))
                .collect(),
        );
        self.emitter = emitter;
        self.time = 0.0;
        self.owed = 0.0;
        let steps = (seconds.max(0.0) / PREVIEW_STEP).round() as u32;
        for _ in 0..steps {
            self.step();
        }
    }

    fn step(&mut self) {
        self.emitter.update(PREVIEW_STEP, &Transform::default());
        self.time += PREVIEW_STEP;
    }

    /// Moves the clock on by `delta` seconds of wall time while playing, a whole step at a
    /// time; at the end of the timeline it loops or stops.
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

    /// Seconds since the emitter started.
    pub fn time(&self) -> f32 {
        self.time
    }

    /// How long the timeline is: an emitter with a duration runs that long and then until its
    /// last particle can have died; one without shows two of its longest lives.
    pub fn timeline(&self) -> f32 {
        let life = self.desc.lifetime[0].max(self.desc.lifetime[1]).max(0.1);
        match self.desc.duration {
            Some(duration) => duration.max(0.0) + life,
            None => 2.0 * life,
        }
    }

    /// The emitter, sub-emitters and all.
    pub fn emitter(&self) -> &ParticleEmitter {
        &self.emitter
    }

    /// Live particles, its sub-emitters' included.
    pub fn count(&self) -> usize {
        self.emitter
            .with_children()
            .map(|e| e.particles.len())
            .sum()
    }

    /// Every live particle, as the preview paints it.
    pub fn particles(&self) -> Vec<PreviewParticle> {
        self.emitter
            .with_children()
            .flat_map(|e| e.instances())
            .map(|i| PreviewParticle {
                position: Vec3::from(i.center),
                size: i.size,
                color: i.color,
            })
            .collect()
    }

    /// The box the live particles fill, each as big as it is drawn: the emitter's bounds, which
    /// is what the rooms cull it by. `None` with nothing alive.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        self.particles().into_iter().fold(None, |bounds, p| {
            let half = Vec3::splat(p.size * 0.5);
            let (low, high) = (p.position - half, p.position + half);
            Some(match bounds {
                Some((min, max)) => (Vec3::min(min, low), Vec3::max(max, high)),
                None => (low, high),
            })
        })
    }
}

impl Editor {
    /// Reads a `*.particles.ron` file.
    pub fn load_particles_file(&self, path: &Path) -> Result<ParticlesDesc, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))
    }

    /// A preview of `desc`, with sub-emitter files found under the project's assets.
    pub fn particle_preview(&self, desc: &ParticlesDesc) -> ParticlePreview {
        ParticlePreview::new(desc.clone(), self.asset_root())
    }

    /// Writes a `*.particles.ron` file as an undo step of the scene's history.
    pub fn save_particles_file(&mut self, path: &Path, desc: &ParticlesDesc) -> Result<(), String> {
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the particles file is outside the asset directory".to_owned())?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        let after = ron::ser::to_string_pretty(desc, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(after),
            },
            &format!("Save {name}"),
            None,
        )?;
        Ok(())
    }

    /// Makes a new particles file (a default emitter) in `dir`, "New Particles.particles.ron"
    /// or the first free name like it, as an undo step, and returns it.
    pub fn new_particles_file(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let path = (1..)
            .map(|n| match n {
                1 => dir.join("New Particles.particles.ron"),
                n => dir.join(format!("New Particles ({n}).particles.ron")),
            })
            .find(|p| !p.exists())
            .expect("some name is free");
        self.save_particles_file(&path, &ParticlesDesc::default())?;
        self.history.relabel_last("New Particles");
        Ok(path)
    }

    /// Puts `desc` on an entity as its emitter, as an undo step: what the particle editor's
    /// Apply does for an emitter opened from the selection.
    pub fn set_particles(
        &mut self,
        entity: ackee_engine::ecs::Entity,
        desc: &ParticlesDesc,
    ) -> Result<(), String> {
        let desc = desc.clone();
        self.modify(entity, "Particles", None, move |entity| {
            entity.particles = Some(desc);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fountain() -> ParticlesDesc {
        ParticlesDesc {
            rate: 30.0,
            burst: 10,
            lifetime: [0.5, 1.0],
            speed: [2.0, 3.0],
            gravity: [0.0, -9.8, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn scrubbing_shows_what_playing_shows() {
        let dir = std::env::temp_dir();
        let mut played = ParticlePreview::new(fountain(), &dir);
        played.looping = false;
        for _ in 0..45 {
            played.advance(1.0 / 60.0);
        }
        let mut scrubbed = ParticlePreview::new(fountain(), &dir);
        scrubbed.seek(0.75);
        assert!((played.time() - scrubbed.time()).abs() < 1e-4);
        assert_eq!(played.particles(), scrubbed.particles());
        assert!(played.count() > 10);
        // Restarted, it is back at the burst.
        played.restart();
        assert_eq!(played.time(), 0.0);
        assert_eq!(played.count(), 0, "nothing until the first step");
        played.advance(1.0 / 60.0);
        assert!(played.count() >= 10);
    }

    #[test]
    fn edits_show_at_the_same_moment_and_the_timeline_loops() {
        let dir = std::env::temp_dir();
        let mut preview = ParticlePreview::new(fountain(), &dir);
        preview.seek(0.5);
        let (min, max) = preview.bounds().expect("particles");
        assert!(max.y > 0.3 && min.y < max.y);
        let mut faster = fountain();
        faster.speed = [6.0, 6.0];
        preview.set_desc(&faster);
        assert!(
            (preview.time() - 0.5).abs() < 1e-4,
            "still half a second in"
        );
        assert!(
            preview.bounds().unwrap().1.y > max.y,
            "the faster fountain is taller"
        );
        // No duration: two of the longest lives, then round again.
        assert!((preview.timeline() - 2.0).abs() < 1e-6);
        preview.advance(1.6);
        assert!(preview.time() < 0.2, "looped: {}", preview.time());
        // Stopped, the clock does not move.
        preview.playing = false;
        let at = preview.time();
        preview.advance(1.0);
        assert_eq!(preview.time(), at);
    }
}
