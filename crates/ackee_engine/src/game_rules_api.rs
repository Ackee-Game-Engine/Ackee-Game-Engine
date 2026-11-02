//! The engine behind the ABI 1.51 game rules calls (Phase 87, ADR 0107): state graphs
//! ([`crate::state_machines`]), the cues abilities played ([`crate::abilities::next_cue`]),
//! gameplay cameras ([`crate::gameplay_cameras`]), the match, possession and persistent values
//! ([`crate::game_rules`]) and typed records of a schema ([`crate::typed_saves`]), reached by
//! gameplay through `ackee_script_host`'s [`GameRulesApi`].
//!
//! Granting and activating abilities is `ackee_scene::gameplay`'s, which the host calls itself,
//! so a module's predicted activation is the engine's own.

use ackee_ecs::{Entity, World};
use ackee_gameplay::abilities::CueEvent;
use ackee_gameplay::cameras::{BlendCurve, ModifierDesc, ShakeDesc};
use ackee_gameplay::rules::{MatchPhase, PlayerState};
use ackee_scene::save_records::{FieldType, RecordSchema};
use ackee_script_host::{GameRulesApi, LoadedRecord, PersistValue, RecordValue, ScriptHost};
use ron::Value;

use crate::game_rules::PersistentValue;

/// The game rules, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineGameRules;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.game_rules_api().is_none() {
        host.set_game_rules_api(Some(Box::new(EngineGameRules)));
    }
}

/// The schema at `path` under the asset root.
fn schema(world: &World, path: &str) -> Result<RecordSchema, String> {
    let root = world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.root.clone())
        .unwrap_or_default();
    let text = ackee_vfs::read_to_string(root.join(path)).map_err(|e| e.to_string())?;
    RecordSchema::parse(&text)
}

fn key(name: &str) -> Value {
    Value::String(name.to_owned())
}

/// A record's value as the schema's RON.
fn ron_value(value: &RecordValue) -> Value {
    match value {
        RecordValue::Bool(v) => Value::Bool(*v),
        RecordValue::Int(v) => Value::Number((*v).into()),
        RecordValue::Float(v) => Value::Number((*v).into()),
        RecordValue::Text(v) => Value::String(v.clone()),
        RecordValue::TextList(items) => {
            Value::Seq(items.iter().map(|i| Value::String(i.clone())).collect())
        }
    }
}

/// A whole number as RON holds it.
fn integer(number: ron::value::Number) -> i64 {
    use ron::value::Number;
    match number {
        Number::I8(v) => v.into(),
        Number::I16(v) => v.into(),
        Number::I32(v) => v.into(),
        Number::I64(v) => v,
        Number::U8(v) => v.into(),
        Number::U16(v) => v.into(),
        Number::U32(v) => v.into(),
        Number::U64(v) => i64::try_from(v).unwrap_or(i64::MAX),
        other => other.into_f64() as i64,
    }
}

/// A checked record's field as its schema types it.
fn record_value(ty: FieldType, value: &Value) -> Option<RecordValue> {
    Some(match (ty, value) {
        (FieldType::Bool, Value::Bool(v)) => RecordValue::Bool(*v),
        (FieldType::Int, Value::Number(n)) => RecordValue::Int(integer(*n)),
        (FieldType::Float, Value::Number(n)) => RecordValue::Float(n.into_f64()),
        (FieldType::Text, Value::String(v)) => RecordValue::Text(v.clone()),
        (FieldType::TextList, Value::Seq(items)) => RecordValue::TextList(
            items
                .iter()
                .map(|i| match i {
                    Value::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect::<Option<_>>()?,
        ),
        _ => return None,
    })
}

impl GameRulesApi for EngineGameRules {
    fn start_state_machine(&self, world: &mut World, entity: Entity, path: &str) -> bool {
        crate::state_machines::start_state_machine(world, entity, path)
    }

    fn send_state_event(&self, world: &mut World, entity: Entity, event: &str) -> bool {
        crate::state_machines::send_event(world, entity, event)
    }

    fn current_state(&self, world: &World, entity: Entity) -> Option<String> {
        crate::state_machines::current_state(world, entity)
    }

    fn next_ability_cue(&self, world: &mut World, entity: Entity, take: bool) -> Option<CueEvent> {
        crate::abilities::next_cue(world, entity, take)
    }

    fn set_view_target(
        &self,
        world: &mut World,
        camera: Entity,
        rig: Entity,
        seconds: f32,
        curve: BlendCurve,
    ) -> bool {
        crate::gameplay_cameras::set_view_target(world, camera, rig, seconds, curve)
    }

    fn shake_camera(&self, world: &mut World, shake: ShakeDesc, scale: f32) -> bool {
        crate::gameplay_cameras::shake(world, shake, scale)
    }

    fn add_camera_modifier(&self, world: &mut World, modifier: ModifierDesc) -> Option<u64> {
        crate::gameplay_cameras::add_modifier(world, modifier)
    }

    fn remove_camera_modifier(&self, world: &mut World, id: u64) -> bool {
        crate::gameplay_cameras::remove_modifier(world, id)
    }

    fn turn_camera_rig(&self, world: &mut World, rig: Entity, yaw: f32, pitch: f32) -> bool {
        crate::gameplay_cameras::turn_rig(world, rig, yaw, pitch)
    }

    fn join_match(&self, world: &mut World, name: &str) -> Option<u32> {
        crate::game_rules::join(world, name)
    }

    fn match_player(&self, world: &World, player: u32) -> Option<PlayerState> {
        crate::game_rules::player_state(world, player)
    }

    fn add_score(&self, world: &mut World, player: u32, points: i32) -> bool {
        crate::game_rules::add_score(world, player, points)
    }

    fn player_killed(&self, world: &mut World, victim: u32, by: Option<u32>) -> bool {
        crate::game_rules::killed(world, victim, by)
    }

    fn match_phase(&self, world: &World) -> Option<MatchPhase> {
        crate::game_rules::phase(world)
    }

    fn possess(&self, world: &mut World, player: u32, pawn: Entity) -> bool {
        crate::game_rules::possess(world, player, pawn)
    }

    fn pawn_of(&self, world: &World, player: u32) -> Option<Entity> {
        crate::game_rules::pawn_of(world, player)
    }

    fn persist(&self, world: &mut World, name: &str, value: Option<PersistValue>) -> bool {
        let value = match value {
            None => return crate::game_rules::forget(world, name),
            Some(PersistValue::Bool(v)) => PersistentValue::Bool(v),
            Some(PersistValue::Int(v)) => PersistentValue::Int(v),
            Some(PersistValue::Float(v)) => PersistentValue::Float(v),
            Some(PersistValue::Text(v)) => PersistentValue::Text(v),
        };
        crate::game_rules::persist(world, name, value);
        true
    }

    fn persisted(&self, world: &World, name: &str) -> Option<PersistValue> {
        Some(match crate::game_rules::persisted(world, name)? {
            PersistentValue::Bool(v) => PersistValue::Bool(v),
            PersistentValue::Int(v) => PersistValue::Int(v),
            PersistentValue::Float(v) => PersistValue::Float(v),
            PersistentValue::Text(v) => PersistValue::Text(v),
        })
    }

    fn save_record(
        &self,
        world: &mut World,
        schema_path: &str,
        slot: &str,
        fields: &[(String, RecordValue)],
    ) -> bool {
        let schema = match schema(world, schema_path) {
            Ok(schema) => schema,
            Err(error) => {
                ackee_core::log::error!(schema = %schema_path, %error, "a record's schema did not load");
                return false;
            }
        };
        let mut map = ron::Map::new();
        for (name, value) in fields {
            map.insert(key(name), ron_value(value));
        }
        match crate::typed_saves::save_schema_record(world, &schema, slot, &Value::Map(map)) {
            Ok(_) => true,
            Err(error) => {
                ackee_core::log::warn!(schema = %schema_path, %slot, %error, "a record was not saved");
                false
            }
        }
    }

    fn load_record(
        &self,
        world: &mut World,
        schema_path: &str,
        slot: &str,
    ) -> Option<LoadedRecord> {
        let schema = schema(world, schema_path).ok()?;
        if world
            .resource::<crate::typed_saves::SaveWorker>()
            .is_some_and(crate::typed_saves::SaveWorker::busy)
        {
            crate::typed_saves::flush_typed_saves(world);
        }
        let (value, written_at) =
            crate::typed_saves::load_schema_record(world, &schema, slot).ok()?;
        let Value::Map(map) = value else {
            return None;
        };
        let fields = schema
            .fields
            .iter()
            .map(|field| {
                let value = record_value(field.ty, map.get(&key(&field.name))?)?;
                Some((field.name.clone(), value))
            })
            .collect::<Option<_>>()?;
        Some(LoadedRecord { fields, written_at })
    }

    fn record_schema(&self, world: &World, path: &str) -> Option<RecordSchema> {
        schema(world, path).ok()
    }
}
