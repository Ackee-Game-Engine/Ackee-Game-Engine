//! The engine behind the ABI 1.28 calls (Phase 42): sequences, property clips and montages,
//! reached by gameplay through `ackee_script_host`'s [`ActionApi`] as the character calls are
//! through `CharacterApi` (see [`crate::character_api`]); and ABI 1.51's cinematics (Phase 81):
//! pausing, seeking, binding and shots of sequences, the fade, cinematic rigs and the take
//! recorder.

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

    fn sequence_pause(&self, world: &mut World, handle: u32, paused: bool) -> bool {
        crate::sequences::pause(world, handle, paused)
    }

    fn sequence_seek(&self, world: &mut World, handle: u32, seconds: f32) -> bool {
        crate::sequences::seek(world, handle, seconds)
    }

    fn sequence_bind(&self, world: &mut World, handle: u32, path: &str, entity: Entity) -> bool {
        crate::sequences::bind(world, handle, path, entity)
    }

    fn sequence_play_shot(&self, world: &mut World, path: &str, shot: &str) -> u32 {
        match crate::sequences::play_shot(world, path, shot) {
            Ok(handle) => handle,
            Err(error) => {
                ackee_core::log::error!(%error, "the shot did not start");
                0
            }
        }
    }

    fn screen_fade(&self, world: &World) -> f32 {
        crate::sequences::fade(world)
    }

    fn cine_camera_set(&self, world: &mut World, camera: Entity, control: u32, value: f32) -> bool {
        cine_control(control)
            .is_some_and(|control| crate::cine_cameras::set_control(world, camera, control, value))
    }

    fn cine_camera_get(&self, world: &World, camera: Entity, control: u32) -> Option<f32> {
        crate::cine_cameras::control(world, camera, cine_control(control)?)
    }

    fn cine_look_at(&self, world: &mut World, camera: Entity, target: &str, lag: f32) -> bool {
        crate::cine_cameras::look_at(world, camera, target, lag)
    }

    fn cine_focus_on(
        &self,
        world: &mut World,
        camera: Entity,
        target: &str,
        offset: f32,
        lag: f32,
    ) -> bool {
        crate::cine_cameras::focus_on(world, camera, target, offset, lag)
    }

    fn take_record_start(&self, world: &mut World, targets: Option<Vec<String>>) -> bool {
        if world
            .resource::<crate::take_recorder::TakeRecorder>()
            .is_some()
        {
            return false;
        }
        crate::take_recorder::start(world, targets);
        true
    }

    fn take_record_stop(&self, world: &mut World, path: &str) -> bool {
        if !path.ends_with(ackee_scene::format::SEQUENCE_SUFFIX) {
            ackee_core::log::warn!(path, "a take is written as a `*.sequence.ron`");
            return false;
        }
        let Some(file) = crate::connection_api::save_file(world, path) else {
            return false;
        };
        let Some(recorder) = crate::take_recorder::stop(world) else {
            return false;
        };
        let written = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, recorder.to_ron()));
        match written {
            Ok(()) => true,
            Err(error) => {
                ackee_core::log::warn!(%error, file = %file.display(), "could not write a take");
                // Still recording, so another path can be tried.
                world.insert_resource(recorder);
                false
            }
        }
    }
}

/// The index of [`crate::cine_cameras::CONTROLS`] an `ACKEE_CINE_*` constant names.
fn cine_control(control: u32) -> Option<usize> {
    use ackee_script_host::ffi::{
        ACKEE_CINE_CRANE_ARM, ACKEE_CINE_CRANE_LIFT, ACKEE_CINE_CRANE_YAW, ACKEE_CINE_FOCUS_OFFSET,
        ACKEE_CINE_RAIL, ACKEE_CINE_SHAKE,
    };
    Some(match control {
        ACKEE_CINE_RAIL => 0,
        ACKEE_CINE_CRANE_YAW => 1,
        ACKEE_CINE_CRANE_LIFT => 2,
        ACKEE_CINE_CRANE_ARM => 3,
        ACKEE_CINE_FOCUS_OFFSET => 4,
        ACKEE_CINE_SHAKE => 5,
        _ => return None,
    })
}
