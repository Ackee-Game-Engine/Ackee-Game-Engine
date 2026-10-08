//! The engine behind the ABI 1.28 calls (Phase 42): sequences, property clips and montages,
//! reached by gameplay through `ackee_script_host`'s [`ActionApi`] as the character calls are
//! through `CharacterApi` (see [`crate::character_api`]).

use ackee_ecs::{Entity, World};
use ackee_script_host::ffi::{
    ACKEE_MONTAGE_COMPLETED, ACKEE_MONTAGE_INTERRUPTED, ACKEE_MONTAGE_PLAYING,
    ACKEE_MONTAGE_STOPPED, ACKEE_MONTAGE_UNKNOWN,
};
use ackee_script_host::{ActionApi, ScriptHost};

use crate::animation_graph::{AnimationGraph, MontageState};
use crate::property_animation::PropertyAnimator;

/// The engine's sequence, property clip and montage players, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineActions;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.action_api().is_none() {
        host.set_action_api(Some(Box::new(EngineActions)));
    }
}

/// A path relative to the game's asset directory, or as given without one.
fn asset_path(world: &World, path: &str) -> std::path::PathBuf {
    match world.resource::<crate::game::GameAssets>() {
        Some(assets) if std::path::Path::new(path).is_relative() => assets.root.join(path),
        _ => std::path::PathBuf::from(path),
    }
}

impl ActionApi for EngineActions {
    fn sequence_play(&self, world: &mut World, path: &str) -> u32 {
        match crate::sequences::play(world, path) {
            Ok(handle) => handle,
            Err(error) => {
                ackee_core::log::error!(%error, "the sequence did not start");
                0
            }
        }
    }

    fn sequence_stop(&self, world: &mut World, handle: u32) -> bool {
        crate::sequences::stop(world, handle)
    }

    fn sequence_time(&self, world: &World, handle: u32) -> Option<f32> {
        crate::sequences::time(world, handle)
    }

    fn property_clip_play(&self, world: &mut World, entity: Entity, path: &str) -> bool {
        let full = asset_path(world, path);
        let clip = match ackee_scene::format::PropertyClip::load(&full) {
            Ok(clip) => clip,
            Err(error) => {
                ackee_core::log::error!(%error, "the property clip did not load");
                return false;
            }
        };
        if !world.is_alive(entity) {
            return false;
        }
        world
            .insert(entity, PropertyAnimator::new(clip, &full))
            .is_ok()
    }

    fn property_clip_stop(&self, world: &mut World, entity: Entity) -> bool {
        match world.get_mut::<PropertyAnimator>(entity) {
            Some(animator) => std::mem::replace(&mut animator.playing, false),
            None => false,
        }
    }

    fn montage_play(
        &self,
        world: &mut World,
        entity: Entity,
        slot: &str,
        montage: &str,
        section: Option<&str>,
    ) -> u32 {
        let Some(graph) = world.get::<AnimationGraph>(entity) else {
            return 0;
        };
        let montage = if montage.ends_with(ackee_anim::MONTAGE_SUFFIX) {
            let path = graph.asset_root().join(montage);
            let parsed = ackee_vfs::read_to_string(&path)
                .map_err(|e| format!("`{}`: {e}", path.display()))
                .and_then(|text| ackee_anim::Montage::parse(&text, &path));
            match parsed {
                Ok(montage) => montage,
                Err(error) => {
                    ackee_core::log::error!(%error, "the montage did not load");
                    return 0;
                }
            }
        } else {
            ackee_anim::Montage::of(montage)
        };
        let graph = world
            .get_mut::<AnimationGraph>(entity)
            .expect("checked above");
        graph.play_montage(slot, montage, section)
    }

    fn montage_stop(&self, world: &mut World, entity: Entity, slot: &str, seconds: f32) -> bool {
        world
            .get_mut::<AnimationGraph>(entity)
            .is_some_and(|graph| graph.stop_montage(slot, seconds))
    }

    fn montage_jump(&self, world: &mut World, entity: Entity, slot: &str, section: &str) -> bool {
        world
            .get_mut::<AnimationGraph>(entity)
            .is_some_and(|graph| graph.jump_montage(slot, section))
    }

    fn montage_state(&self, world: &World, entity: Entity, id: u32) -> u32 {
        let state = world
            .get::<AnimationGraph>(entity)
            .map_or(MontageState::Unknown, |graph| graph.montage_state(id));
        match state {
            MontageState::Unknown => ACKEE_MONTAGE_UNKNOWN,
            MontageState::Playing => ACKEE_MONTAGE_PLAYING,
            MontageState::Completed => ACKEE_MONTAGE_COMPLETED,
            MontageState::Interrupted => ACKEE_MONTAGE_INTERRUPTED,
            MontageState::Stopped => ACKEE_MONTAGE_STOPPED,
        }
    }
}
