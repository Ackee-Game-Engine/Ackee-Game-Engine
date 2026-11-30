//! Game rules and players in the engine (Phase 87d): the match, who possesses which pawn, and
//! state that survives scene changes.
//!
//! - **The match** is [`Match`], a resource holding `ackee_gameplay::rules::GameRules`, started
//!   from the scene's `rules` environment setting (a `*.rules.ron`) or by gameplay
//!   ([`start_rules`]), and stepped once a fixed step ([`update_rules`]). Its events are kept
//!   for gameplay to read ([`take_rule_events`]); a respawn with the rules' `pawn` prefab spawns
//!   it at the next player start (an entity tagged `Rules.PlayerStart`, in entity order, round
//!   the starts in turn) and possesses it.
//! - **Possession** is [`Possessed`] on a pawn: `pawn` scene sections, [`possess`] and
//!   [`unpossess`]; one pawn a player.
//! - **Persistent state** ([`PersistentState`]) is named values gameplay keeps across scene
//!   changes, as the match and its player states are kept: a scene change clears the scene's
//!   entities and its globals, not these resources, and the new scene's `pawn` sections give
//!   the players their pawns again.
//!
//! Phase 26's module resources would let a game keep its own typed state across scene
//! changes; until they exist this is the engine's own, reached by name.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_ecs::{Entity, World};
pub use ackee_gameplay::rules::{GameRules, MatchPhase, PlayerState, RuleEvent, RulesDesc, Winner};
use ackee_scene::gameplay::Possessed;
use ackee_scene::{EngineRequests, PrefabRequest, Transform};

/// The tag of an entity a respawned pawn is put at.
pub const PLAYER_START_TAG: &str = "Rules.PlayerStart";

/// How many rule events are kept for gameplay to read.
const KEPT_EVENTS: usize = 256;

/// The match in progress.
#[derive(Debug, Clone, Default)]
pub struct Match {
    pub rules: GameRules,
    /// The events since gameplay last took them, oldest first.
    pub events: Vec<RuleEvent>,
    /// The player start the next respawn uses.
    next_start: usize,
    /// Where the rules came from, when from a file.
    pub path: Option<String>,
}

/// A value kept across scene changes.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PersistentValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

/// Named values gameplay keeps across scene changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersistentState(pub BTreeMap<String, PersistentValue>);

fn to_host(value: &PersistentValue) -> ackee_script_host::PersistValue {
    use ackee_script_host::PersistValue as P;
    match value {
        PersistentValue::Bool(v) => P::Bool(*v),
        PersistentValue::Int(v) => P::Int(*v),
        PersistentValue::Float(v) => P::Float(*v),
        PersistentValue::Text(v) => P::Text(v.clone()),
    }
}

fn from_host(value: ackee_script_host::PersistValue) -> PersistentValue {
    use ackee_script_host::PersistValue as P;
    match value {
        P::Bool(v) => PersistentValue::Bool(v),
        P::Int(v) => PersistentValue::Int(v),
        P::Float(v) => PersistentValue::Float(v),
        P::Text(v) => PersistentValue::Text(v),
    }
}

/// Keeps a value across scene changes. A name that is a module resource's field
/// (`Resource.field`, Phase 87d) sets that field instead, if the value fits its type: the
/// named values are a convenience over a game's typed state, which is kept across scene changes
/// when its resource is persistent.
pub fn persist(world: &mut World, name: &str, value: PersistentValue) {
    if world.resource::<ackee_script_host::ScriptHost>().is_some() {
        let done = world.resource_scope::<ackee_script_host::ScriptHost, _>(|world, host| {
            host.persist_to_resource(world, name, &to_host(&value))
        });
        match done {
            Some(true) => return,
            Some(false) => {
                ackee_core::log::warn!(%name, "the value does not fit the resource field it names");
                return;
            }
            None => {}
        }
    }
    if world.resource::<PersistentState>().is_none() {
        world.insert_resource(PersistentState::default());
    }
    world
        .resource_mut::<PersistentState>()
        .expect("inserted above")
        .0
        .insert(name.to_owned(), value);
}

/// A value kept across scene changes, or a module resource's field (`Resource.field`).
pub fn persisted(world: &World, name: &str) -> Option<PersistentValue> {
    if let Some(value) = world
        .resource::<ackee_script_host::ScriptHost>()
        .and_then(|host| host.persisted_from_resource(world, name))
    {
        return value.map(from_host);
    }
    world.resource::<PersistentState>()?.0.get(name).cloned()
}

/// Forgets a kept value. Whether it was there. A resource's field cannot be forgotten (it is
/// always there): false.
pub fn forget(world: &mut World, name: &str) -> bool {
    if world
        .resource::<ackee_script_host::ScriptHost>()
        .is_some_and(|host| host.is_resource_field(name))
    {
        return false;
    }
    world
        .resource_mut::<PersistentState>()
        .is_some_and(|state| state.0.remove(name).is_some())
}

/// Starts a match, replacing any. Players already in the old one are not carried over.
pub fn start_rules(world: &mut World, desc: RulesDesc) {
    world.insert_resource(Match {
        rules: GameRules::new(desc),
        ..Match::default()
    });
}

/// Starts the match a scene's `rules` names, unless one is running (a match goes on over a
/// scene change). The players its `pawn` sections name join, in order, as `Player <n>`.
pub fn start_scene_rules(world: &mut World, path: &str, asset_root: &std::path::Path) {
    if world.resource::<Match>().is_none() {
        let desc = ackee_vfs::read_to_string(asset_root.join(path))
            .map_err(|e| e.to_string())
            .and_then(|text| RulesDesc::parse(&text));
        match desc {
            Ok(desc) => {
                start_rules(world, desc);
                if let Some(state) = world.resource_mut::<Match>() {
                    state.path = Some(path.to_owned());
                }
            }
            Err(error) => {
                ackee_core::log::error!(%path, %error, "the scene's rules did not load");
            }
        }
    }
}

/// Joins the players the scene's pawns name that the match does not have yet. Run once the
/// scene's entities are in.
pub fn join_pawn_players(world: &mut World) {
    let mut wanted: Vec<u32> = world.query_ref::<&Possessed>().map(|p| p.player).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let Some(state) = world.resource_mut::<Match>() else {
        return;
    };
    for player in wanted {
        while state.rules.player(player).is_none() {
            let n = state.rules.players.len() + 1;
            if state.rules.join(&format!("Player {n}")) >= player {
                break;
            }
        }
    }
}

/// A player joins the match; their id.
pub fn join(world: &mut World, name: &str) -> Option<u32> {
    world
        .resource_mut::<Match>()
        .map(|state| state.rules.join(name))
}

/// The pawn a player possesses.
pub fn pawn_of(world: &World, player: u32) -> Option<Entity> {
    let mut pawns: Vec<Entity> = world
        .query_ref::<(Entity, &Possessed)>()
        .filter(|(_, p)| p.player == player)
        .map(|(e, _)| e)
        .collect();
    pawns.sort_by_key(|e| e.to_bits());
    pawns.first().copied()
}

/// The player possessing an entity.
pub fn player_of(world: &World, pawn: Entity) -> Option<u32> {
    world.get::<Possessed>(pawn).map(|p| p.player)
}

/// A player possesses `pawn`, letting go of any pawn they had. Whether the pawn is alive.
pub fn possess(world: &mut World, player: u32, pawn: Entity) -> bool {
    if !world.is_alive(pawn) {
        return false;
    }
    if let Some(old) = pawn_of(world, player)
        && old != pawn
    {
        let _ = world.remove::<Possessed>(old);
    }
    world.insert(pawn, Possessed { player }).is_ok()
}

/// A pawn is let go of. Whether it was possessed.
pub fn unpossess(world: &mut World, pawn: Entity) -> bool {
    world.remove::<Possessed>(pawn).is_some()
}

/// A player's state.
pub fn player_state(world: &World, player: u32) -> Option<PlayerState> {
    world.resource::<Match>()?.rules.player(player).cloned()
}

/// Points for a player. Whether they counted.
pub fn add_score(world: &mut World, player: u32, points: i32) -> bool {
    world
        .resource_mut::<Match>()
        .is_some_and(|state| state.rules.add_score(player, points))
}

/// A player was killed, by another or by nothing. Their pawn is let go of.
pub fn killed(world: &mut World, victim: u32, by: Option<u32>) -> bool {
    let counted = world
        .resource_mut::<Match>()
        .is_some_and(|state| state.rules.killed(victim, by));
    if counted && let Some(pawn) = pawn_of(world, victim) {
        unpossess(world, pawn);
    }
    counted
}

/// The match's phase.
pub fn phase(world: &World) -> Option<MatchPhase> {
    world.resource::<Match>().map(|state| state.rules.phase)
}

/// The rule events since the last call, oldest first.
pub fn take_rule_events(world: &mut World) -> Vec<RuleEvent> {
    world
        .resource_mut::<Match>()
        .map(|state| std::mem::take(&mut state.events))
        .unwrap_or_default()
}

/// The player starts, in entity order.
fn player_starts(world: &World) -> Vec<Entity> {
    let mut starts: Vec<Entity> = world
        .query_ref::<(Entity, &ackee_scene::gameplay::GameplayTags)>()
        .filter(|(_, tags)| tags.0.has(PLAYER_START_TAG))
        .map(|(e, _)| e)
        .collect();
    starts.sort_by_key(|e| e.to_bits());
    starts
}

/// One fixed step of the match: phases, limits and respawns. A respawn with a `pawn` prefab
/// spawns it at the next player start and possesses it.
pub fn update_rules(world: &mut World) {
    let Some(step) = world.resource::<FixedTime>().map(FixedTime::step_secs) else {
        return;
    };
    let Some(state) = world.resource_mut::<Match>() else {
        return;
    };
    state.rules.step(step);
    let events = state.rules.take_events();
    if events.is_empty() {
        return;
    }
    let prefab = state.rules.desc.pawn.clone();
    for event in &events {
        if let (RuleEvent::Respawn(player), Some(prefab)) = (event, &prefab) {
            respawn(world, *player, prefab);
        }
    }
    let state = world.resource_mut::<Match>().expect("checked above");
    state.events.extend(events);
    let excess = state.events.len().saturating_sub(KEPT_EVENTS);
    state.events.drain(..excess);
}

fn respawn(world: &mut World, player: u32, prefab: &str) {
    let starts = player_starts(world);
    let transform = match starts.is_empty() {
        true => Transform::default(),
        false => {
            let state = world.resource_mut::<Match>().expect("the match is running");
            let start = starts[state.next_start % starts.len()];
            state.next_start += 1;
            ackee_scene::hierarchy::world_transform(world, start).unwrap_or_default()
        }
    };
    let transform = Transform {
        scale: Transform::default().scale,
        ..transform
    };
    let pawn = world.spawn_bundle(transform);
    if world.resource::<EngineRequests>().is_none() {
        world.insert_resource(EngineRequests::default());
    }
    world
        .resource_mut::<EngineRequests>()
        .expect("inserted above")
        .prefabs
        .push(PrefabRequest {
            entity: pawn,
            path: prefab.to_owned(),
            transform,
        });
    possess(world, player, pawn);
}
