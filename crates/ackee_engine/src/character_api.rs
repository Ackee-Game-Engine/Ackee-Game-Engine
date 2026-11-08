//! The engine behind the ABI 1.14 character calls, and the weather their hair and clothes feel.
//!
//! `ackee_script_host` answers those calls through its [`CharacterApi`] trait rather than by
//! calling the engine, because the dependency runs the other way: the engine needs the host to
//! run gameplay at all. [`EngineCharacters`] is the engine's side of that trait, and
//! [`ensure_script_host`] is how every host the engine makes gets one -- a game whose scripts
//! call these functions would otherwise find a host that quietly answers `false` to all of them.
//!
//! Everything here is simulation. None of it reads the renderer, so a `--simulate` run and a
//! windowed one make the same calls and get the same answers.

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_render::MorphWeights;
use ackee_script_host::{CharacterApi, CharacterParameter, FootState, MatchState, ScriptHost};

use crate::animation_graph::{self, ParameterValue};
use crate::characters::{self, MorphNames};
use crate::faces::{self, FacePlayer};
use crate::rigs;

// The engine's foot feature bits are the ABI's (1.24), so they pass through unchanged.
const _: () = {
    use ackee_script_host::ffi;
    assert!(rigs::FOOT_LOCK == ffi::ACKEE_FOOT_LOCK);
    assert!(rigs::FOOT_TOE_ROLL == ffi::ACKEE_FOOT_TOE_ROLL);
    assert!(rigs::FOOT_STRIDE_WARP == ffi::ACKEE_FOOT_STRIDE_WARP);
};

/// The engine's character systems, as the ABI 1.14 calls reach them.
///
/// It holds nothing: everything it needs is on the entity, which is what keeps two worlds
/// running in the same process from sharing anything through the bridge.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineCharacters;

/// Gives `host` the bridge, unless something has already installed one.
///
/// A game that builds its own host and puts it in the world before the engine's plugins run
/// keeps whatever it installed -- a test double stays a test double.
pub fn install(host: &mut ScriptHost) {
    if host.character_api().is_none() {
        host.set_character_api(Some(Box::new(EngineCharacters)));
    }
    // And the weather's own bridge (ABI 1.15), installed here so that the one function every
    // host in the engine goes through gives a host both of them or neither.
    crate::weather::install(host);
    // And the sequences', property clips' and montages' (ABI 1.28).
    crate::action_api::install(host);
    // And the blackboards', behaviour trees', perception's and queries' (ABI 1.31).
    crate::agent_api::install(host);
    // And voice chat's and the connection's events (ABI 1.42).
    crate::connection_api::install(host);
    // And destruction's and soft bodies' (ABI 1.43).
    crate::destruction_api::install(host);
    // And crowds' and post effects' (ABI 1.44).
    crate::render_extras_api::install(host);
    // And synths' (ABI 1.45).
    crate::synth_api::install(host);
    // And full-body IK's (ABI 1.46).
    crate::full_body_api::install(host);
    // And reactivity's engine components (ABI 1.47).
    crate::reactivity_api::install(host);
    // And the agents of crowds that walk (ABI 1.48).
    crate::crowd_agents_api::install(host);
    // And the far field's data layers and streaming grid (ABI 1.51).
    crate::far_field_api::install(host);
    // And switching the running game's language (ABI 1.51).
    crate::strings::install_bridge(host);
    // And the game rules: state graphs, ability cues, cameras, the match, records (ABI 1.51).
    crate::game_rules_api::install(host);
    // And splines at run time (ABI 1.51).
    crate::splines::install(host);
    // And runtime procedural volumes (ABI 1.51).
    crate::procedural::install(host);
    // And the game's text assets, for layouts (ABI 1.51).
    crate::ui_assets::install(host);
}

/// Makes sure `world` has a [`ScriptHost`] and that the host can reach the character systems.
///
/// Every place the engine would have written `ScriptHost::new()` calls this instead, so a site
/// added later cannot leave the ABI 1.14 calls answering `false` in a real game.
pub fn ensure_script_host(world: &mut World) {
    if world.resource::<ScriptHost>().is_none() {
        world.insert_resource(ScriptHost::new());
    }
    if let Some(host) = world.resource_mut::<ScriptHost>() {
        install(host);
        // An entity a script despawns gives back what the engine holds for it, as one the
        // engine despawns does (Phase 30a).
        host.set_despawn_cleanup(Some(crate::game::release_entity));
    }
}

/// Which slot of the entity's morph weights a target's name is.
fn morph_index(world: &World, entity: Entity, name: &str) -> Option<usize> {
    world.get::<MorphNames>(entity)?.index(name)
}

fn to_engine(value: CharacterParameter) -> ParameterValue {
    match value {
        CharacterParameter::Bool(v) => ParameterValue::Bool(v),
        CharacterParameter::Int(v) => ParameterValue::Int(v),
        CharacterParameter::Float(v) => ParameterValue::Float(v),
        CharacterParameter::Vec2(v) => ParameterValue::Vec2(v),
        CharacterParameter::Vec3(v) => ParameterValue::Vec3(v),
        CharacterParameter::Text(v) => ParameterValue::Text(v),
    }
}

fn from_engine(value: ParameterValue) -> CharacterParameter {
    match value {
        ParameterValue::Bool(v) => CharacterParameter::Bool(v),
        ParameterValue::Int(v) => CharacterParameter::Int(v),
        ParameterValue::Float(v) => CharacterParameter::Float(v),
        ParameterValue::Vec2(v) => CharacterParameter::Vec2(v),
        ParameterValue::Vec3(v) => CharacterParameter::Vec3(v),
        ParameterValue::Text(v) => CharacterParameter::Text(v),
    }
}

impl CharacterApi for EngineCharacters {
    fn set_parameter(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        value: CharacterParameter,
    ) -> bool {
        animation_graph::set_parameter(world, entity, name, to_engine(value))
    }

    fn parameter(&self, world: &World, entity: Entity, name: &str) -> Option<CharacterParameter> {
        animation_graph::parameter(world, entity, name).map(from_engine)
    }

    fn play_graph(&self, world: &mut World, entity: Entity, path: &str) -> bool {
        animation_graph::play_graph(world, entity, path)
    }

    fn current_state(&self, world: &World, entity: Entity, machine: &str) -> Option<String> {
        animation_graph::current_state(world, entity, machine)
    }

    fn animation_event_count(&self, world: &World, entity: Entity) -> usize {
        animation_graph::animation_events(world, entity).len()
    }

    fn animation_event(
        &self,
        world: &World,
        entity: Entity,
        index: usize,
    ) -> Option<(String, String)> {
        animation_graph::animation_events(world, entity)
            .get(index)
            .map(|event| (event.clip.to_string(), event.name.clone()))
    }

    fn ik_set_target(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool {
        rigs::ik_set_target(world, entity, chain, position, rotation, weight)
    }

    fn ik_clear_target(&self, world: &mut World, entity: Entity, chain: &str) -> bool {
        rigs::ik_clear_target(world, entity, chain)
    }

    fn ik_set_target_socket(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        other: Entity,
        socket: &str,
        weight: f32,
    ) -> bool {
        rigs::ik_set_target_socket(world, entity, chain, other, socket, weight)
    }

    fn look_at(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        target: Vec3,
        weight: f32,
    ) -> bool {
        rigs::look_at(world, entity, chain, target, weight)
    }

    fn clear_look_at(&self, world: &mut World, entity: Entity, chain: &str) -> bool {
        rigs::clear_look_at(world, entity, chain)
    }

    fn set_foot_placement(&self, world: &mut World, entity: Entity, enabled: bool) -> bool {
        rigs::set_foot_placement(world, entity, enabled)
    }

    fn set_foot_features(
        &self,
        world: &mut World,
        entity: Entity,
        foot: Option<&str>,
        features: u32,
        enabled: bool,
    ) -> bool {
        rigs::set_foot_features(world, entity, foot, features, enabled)
    }

    fn foot_state(&self, world: &World, entity: Entity, foot: &str) -> Option<FootState> {
        let report = rigs::foot_report(world, entity, foot)?;
        Some(FootState {
            locked: report.locked,
            pinned_at: report.pinned_at,
            toe_roll: report.toe_roll,
            stride_ratio: report.stride_ratio,
            features: rigs::foot_features(world, entity, foot)?,
        })
    }

    fn socket_transform(&self, world: &World, entity: Entity, name: &str) -> Option<(Vec3, Quat)> {
        characters::socket_transform(world, entity, name)
    }

    fn set_morph_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool {
        // A shape the face can hold goes on the face's manual layer, which is written after the
        // animation every step and so holds over a clip and a performance. Anything else is
        // written straight into the weights, where only a clip that drives that same target
        // could take it back.
        if world.get::<FacePlayer>(entity).is_some()
            && ackee_asset::face::arkit_index(name).is_some()
        {
            return faces::face_set_weight(world, entity, name, weight);
        }
        let Some(index) = morph_index(world, entity, name) else {
            return false;
        };
        match world
            .get_mut::<MorphWeights>(entity)
            .and_then(|weights| weights.weights.get_mut(index))
        {
            Some(slot) => {
                *slot = weight.max(0.0);
                true
            }
            None => false,
        }
    }

    fn morph_weight(&self, world: &World, entity: Entity, name: &str) -> f32 {
        let Some(index) = morph_index(world, entity, name) else {
            return 0.0;
        };
        world
            .get::<MorphWeights>(entity)
            .and_then(|weights| weights.weights.get(index).copied())
            .unwrap_or(0.0)
    }

    fn set_face_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool {
        faces::face_set_weight(world, entity, name, weight)
    }

    fn play_face_performance(
        &self,
        world: &mut World,
        entity: Entity,
        path: &str,
        looping: bool,
    ) -> bool {
        faces::face_play_performance(world, entity, path, looping)
    }

    fn stop_face(&self, world: &mut World, entity: Entity) -> bool {
        faces::face_stop(world, entity)
    }

    fn set_variant(&self, world: &mut World, entity: Entity, name: &str) -> bool {
        crate::game::set_character_variant(world, entity, name)
    }

    fn set_wind(&self, world: &mut World, wind: [f32; 3]) -> bool {
        let wind = Vec3::from(wind);
        if !wind.is_finite() {
            return false;
        }
        crate::simulation::set_wind(world, wind);
        true
    }

    fn wind(&self, world: &World) -> [f32; 3] {
        crate::simulation::wind(world).to_array()
    }

    fn animation_curve(&self, world: &World, entity: Entity, name: &str) -> Option<f32> {
        animation_graph::curve(world, entity, name)
    }

    fn animation_notify_active(&self, world: &World, entity: Entity, state: &str) -> bool {
        animation_graph::notify_active(world, entity, state)
    }

    fn link_animation_layer(&self, world: &mut World, entity: Entity, layer: &str) -> bool {
        animation_graph::link_layer(world, entity, layer)
    }

    fn unlink_animation_layer(&self, world: &mut World, entity: Entity, layer: &str) -> bool {
        animation_graph::unlink_layer(world, entity, layer)
    }

    fn set_warp_target(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        position: [f32; 3],
        seconds: f32,
    ) -> bool {
        animation_graph::set_warp_target(world, entity, name, Vec3::from_array(position), seconds)
    }

    fn clear_warp(&self, world: &mut World, entity: Entity, name: &str) -> bool {
        animation_graph::clear_warp(world, entity, name)
    }

    fn motion_match_state(&self, world: &mut World, entity: Entity) -> Option<MatchState> {
        animation_graph::match_choice(world, entity).map(|choice| MatchState {
            clip: choice.clip,
            time: choice.time,
            cost: choice.cost,
            searched: choice.searched,
            switched: choice.switched,
        })
    }
}
