//! Abilities in the engine (Phase 87b): the fixed-step system, the cues it plays, and how a
//! client's predicted activations are settled.
//!
//! The rules are `ackee_gameplay::abilities`; the components and the calls gameplay makes
//! (grant, activate, cancel, events, external tasks) are `ackee_scene::gameplay`, re-exported
//! here. Once a fixed step, before effects run down, every entity's running abilities move on
//! ([`update`]), and the cues they fired are played: the cue's sound at the entity, and the
//! cue kept in [`AbilityCues`] for gameplay and tests to read.
//!
//! **Networking.** An entity's abilities replicate as each granted ability's activation count
//! and the cues it played lately (`ackee_engine::replication`). A client's predicted activation
//! carries the tick it was predicted at, as a predicted effect does, and is settled with the
//! effects: confirmed when the server's state for the tick agrees, taken back when it does not
//! ([`settle_predicted`]), or answered by the server's counts on an entity the client does not
//! predict ([`settle_superseded`]). The server's cues a prediction already played are skipped,
//! so a predicted cue plays once.
//!
//! Behaviour trees reach abilities without a script call: a tree's `ability("...")` task
//! activates one and runs until it ends (`ackee_engine::behaviour`).

use std::collections::VecDeque;

use ackee_ecs::{Entity, World};
pub use ackee_gameplay::abilities::{
    AbilityDesc, AbilityTask, Blocked, CueEvent, CueKey, CueMoment, Ended,
};
pub use ackee_scene::gameplay::{
    GameplayAbilities, ability_active, activate_ability, can_activate_ability, cancel_ability,
    finish_ability_task, grant_ability, revoke_ability, send_ability_event,
};

/// How many cues [`AbilityCues`] keeps.
pub const KEPT_CUES: usize = 256;

/// The cues played lately, oldest first: which entity, and the cue.
#[derive(Debug, Clone, Default)]
pub struct AbilityCues(pub VecDeque<(Entity, CueEvent)>);

/// The activations that ended lately, oldest first.
#[derive(Debug, Clone, Default)]
pub struct EndedAbilities(pub VecDeque<(Entity, Ended)>);

/// One fixed step of every entity's abilities, then their cues played. A system (inside the
/// gameplay frameworks' step, before the effects run down).
pub fn update(world: &mut World) {
    ackee_scene::gameplay::update_abilities(world);
    play_cues(world);
}

/// Takes the cues every entity fired since the last call and plays them, in entity order.
pub fn play_cues(world: &mut World) {
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &GameplayAbilities)>()
        .map(|(e, _)| e)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_by_key(|e| e.to_bits());
    for entity in entities {
        let (cues, ended) = match world.get_mut::<GameplayAbilities>(entity) {
            Some(abilities) => (abilities.0.take_cues(), abilities.0.take_ended()),
            None => continue,
        };
        for cue in cues {
            if let Some(sound) = &cue.sound {
                let at = ackee_scene::hierarchy::world_transform(world, entity)
                    .map(|t| t.translation)
                    .unwrap_or_default();
                crate::audio::play_at(
                    world,
                    crate::audio::Bus::Sfx,
                    sound,
                    at,
                    1.0,
                    crate::audio::Spatial::default(),
                    false,
                );
            }
            if world.resource::<AbilityCues>().is_none() {
                world.insert_resource(AbilityCues::default());
            }
            let log = world.resource_mut::<AbilityCues>().expect("inserted above");
            if log.0.len() == KEPT_CUES {
                log.0.pop_front();
            }
            log.0.push_back((entity, cue));
        }
        if !ended.is_empty() {
            if world.resource::<EndedAbilities>().is_none() {
                world.insert_resource(EndedAbilities::default());
            }
            let log = world
                .resource_mut::<EndedAbilities>()
                .expect("inserted above");
            for end in ended {
                if log.0.len() == KEPT_CUES {
                    log.0.pop_front();
                }
                log.0.push_back((entity, end));
            }
        }
    }
}

/// The cues an entity played lately, oldest first.
pub fn cues_of(world: &World, entity: Entity) -> Vec<CueEvent> {
    world
        .resource::<AbilityCues>()
        .map(|log| {
            log.0
                .iter()
                .filter(|(e, _)| *e == entity)
                .map(|(_, c)| c.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// The activations of an entity that ended lately, oldest first.
pub fn ended_of(world: &World, entity: Entity) -> Vec<Ended> {
    world
        .resource::<EndedAbilities>()
        .map(|log| {
            log.0
                .iter()
                .filter(|(e, _)| *e == entity)
                .map(|(_, c)| c.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// On a client, for entities it predicts: the server's state for `tick` agreed (`agreed`) and
/// the activations predicted up to it are the server's, or it did not and every predicted
/// activation is taken back before the ticks since are played again.
pub fn settle_predicted(world: &mut World, entities: &[Entity], tick: u64, agreed: bool) {
    for entity in entities {
        if let Some(abilities) = world.get_mut::<GameplayAbilities>(*entity) {
            if agreed {
                abilities.0.confirm_through(tick);
            } else {
                abilities.0.reject_predictions();
            }
        }
    }
}

/// On a client, for an entity it does not predict: the server's activation counts as of `tick`
/// answer the activations predicted up to it. How many were taken back.
pub fn settle_superseded(
    world: &mut World,
    entity: Entity,
    tick: u64,
    server: &[(String, u32)],
) -> usize {
    world
        .get_mut::<GameplayAbilities>(entity)
        .map_or(0, |abilities| abilities.0.supersede_through(tick, server))
}
