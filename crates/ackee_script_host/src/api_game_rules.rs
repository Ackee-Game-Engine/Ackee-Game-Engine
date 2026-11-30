//! ABI 1.51 engine functions (Phase 87, ADR 0107): the game rules from gameplay.
//!
//! - **Abilities** are `ackee_scene::gameplay`'s, called here directly: grant, revoke,
//!   activate (a client's `predicted` activation is the engine's own, settled by the server's
//!   state), cancel, events and external tasks. Their cues are played by the engine, which
//!   keeps the last of them; [`ability_cue_next`] reads them through the bridge.
//! - **State graphs, cameras, the match, persistent values and typed records** live in
//!   `ackee_engine`, reached through the [`crate::GameRulesApi`] it installs; without one every
//!   call answers as for a game without them.

use ackee_abi_core::{OptOut, SizedOut, SliceOut, TextOut};
use ackee_ecs::World;
use ackee_gameplay::abilities::Blocked;
use ackee_gameplay::cameras::{BlendCurve, ModifierDesc, ShakeDesc};
use ackee_gameplay::rules::MatchPhase;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{GameRulesApi, LoadedRecord, PersistValue, RecordValue, ScriptHost};
use crate::{from_abi_entity, to_abi_entity};

fn rules(state: &HostState) -> Option<&dyn GameRulesApi> {
    state.script_host().and_then(ScriptHost::game_rules_api)
}

// ----- State graphs (Phase 87a) ----------------------------------------------------------------

pub(crate) fn state_machine_start(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    !path.is_empty()
        && rules(state)
            .is_some_and(|api| api.start_state_machine(world, from_abi_entity(entity), path))
}

pub(crate) fn state_machine_send(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    event: &str,
) -> bool {
    !event.is_empty()
        && rules(state)
            .is_some_and(|api| api.send_state_event(world, from_abi_entity(entity), event))
}

pub(crate) fn state_machine_state(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: TextOut<'_>,
) -> usize {
    rules(state)
        .and_then(|api| api.current_state(world, from_abi_entity(entity)))
        .map_or(0, |current| out.put(&current))
}

// ----- Abilities (Phase 87b) -------------------------------------------------------------------

/// Why an ability did not activate, as the ABI's code.
pub(crate) fn blocked_code(blocked: &Blocked) -> i32 {
    match blocked {
        Blocked::NotGranted => ACKEE_ABILITY_NOT_GRANTED,
        Blocked::Active => ACKEE_ABILITY_ACTIVE,
        Blocked::MissingTags => ACKEE_ABILITY_MISSING_TAGS,
        Blocked::BlockedByTags => ACKEE_ABILITY_BLOCKED_BY_TAGS,
        Blocked::OnCooldown => ACKEE_ABILITY_ON_COOLDOWN,
        Blocked::CannotAfford(_) => ACKEE_ABILITY_CANNOT_AFFORD,
        Blocked::MissingEffect(_) => ACKEE_ABILITY_MISSING_EFFECT,
    }
}

pub(crate) fn ability_grant(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    !path.is_empty() && ackee_scene::gameplay::grant_ability(world, from_abi_entity(entity), path)
}

pub(crate) fn ability_revoke(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    ackee_scene::gameplay::revoke_ability(world, from_abi_entity(entity), path)
}

pub(crate) fn ability_activate(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
    predicted: bool,
    out_id: OptOut<'_, u64>,
) -> i32 {
    match ackee_scene::gameplay::activate_ability(world, from_abi_entity(entity), path, predicted) {
        Ok(id) => {
            out_id.set(id);
            ACKEE_ABILITY_OK
        }
        Err(blocked) => blocked_code(&blocked),
    }
}

pub(crate) fn ability_cancel(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    ackee_scene::gameplay::cancel_ability(world, from_abi_entity(entity), path)
}

pub(crate) fn ability_active(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
) -> bool {
    ackee_scene::gameplay::ability_active(world, from_abi_entity(entity), path)
}

pub(crate) fn ability_event(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    event: &str,
) -> bool {
    !event.is_empty()
        && ackee_scene::gameplay::send_ability_event(world, from_abi_entity(entity), event)
}

pub(crate) fn ability_finish_task(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    succeeded: bool,
) -> u32 {
    let finished =
        ackee_scene::gameplay::finish_ability_task(world, from_abi_entity(entity), name, succeeded);
    u32::try_from(finished).unwrap_or(u32::MAX)
}

pub(crate) fn ability_cue_next(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeCue>,
    text: TextOut<'_>,
) -> i64 {
    let Some(api) = rules(state) else {
        return -1;
    };
    let entity = from_abi_entity(entity);
    let Some(cue) = api.next_ability_cue(world, entity, false) else {
        return -1;
    };
    let (ability, name) = (&cue.key.ability, &cue.key.cue);
    let length = ability.len() + name.len();
    out.set(AckeeCue {
        serial: cue.key.serial,
        ability_length: u32::try_from(ability.len()).unwrap_or(u32::MAX),
        cue_length: u32::try_from(name.len()).unwrap_or(u32::MAX),
        predicted: cue.predicted,
    });
    if length <= text.capacity() {
        text.put(&format!("{ability}{name}"));
        api.next_ability_cue(world, entity, true);
    }
    i64::try_from(length).unwrap_or(i64::MAX)
}

// ----- Cameras (Phase 87c) ---------------------------------------------------------------------

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

/// A blend curve from its ABI code.
pub(crate) fn blend_curve(curve: u32) -> Option<BlendCurve> {
    match curve {
        ACKEE_CAMERA_BLEND_LINEAR => Some(BlendCurve::Linear),
        ACKEE_CAMERA_BLEND_EASE_IN_OUT => Some(BlendCurve::EaseInOut),
        ACKEE_CAMERA_BLEND_EASE_OUT => Some(BlendCurve::EaseOut),
        _ => None,
    }
}

pub(crate) fn camera_view_target(
    state: &mut HostState,
    world: &mut World,
    camera: AckeeEntity,
    rig: AckeeEntity,
    seconds: f32,
    curve: u32,
) -> bool {
    let Some(curve) = blend_curve(curve) else {
        return false;
    };
    if !seconds.is_finite() {
        return false;
    }
    let (camera, rig) = (from_abi_entity(camera), from_abi_entity(rig));
    world.is_alive(camera)
        && rules(state)
            .is_some_and(|api| api.set_view_target(world, camera, rig, seconds.max(0.0), curve))
}

/// A shake from its ABI struct; `None` when a value is not finite or a time or rate is below 0.
pub(crate) fn shake_desc(shake: &AckeeShake) -> Option<ShakeDesc> {
    let (p, r) = (shake.position, shake.rotation);
    let numbers = [
        shake.duration,
        shake.frequency,
        shake.blend_out,
        p.x,
        p.y,
        p.z,
        r.x,
        r.y,
        r.z,
    ];
    if !finite(&numbers) || shake.duration < 0.0 || shake.frequency < 0.0 || shake.blend_out < 0.0 {
        return None;
    }
    Some(ShakeDesc {
        duration: shake.duration,
        frequency: if shake.frequency == 0.0 {
            12.0
        } else {
            shake.frequency
        },
        position: [p.x, p.y, p.z],
        rotation: [r.x, r.y, r.z],
        blend_out: shake.blend_out,
        seed: shake.seed,
    })
}

pub(crate) fn camera_shake(
    state: &mut HostState,
    world: &mut World,
    shake: AckeeShake,
    scale: f32,
) -> bool {
    let Some(desc) = shake_desc(&shake) else {
        return false;
    };
    if !scale.is_finite() || scale < 0.0 {
        return false;
    }
    rules(state).is_some_and(|api| api.shake_camera(world, desc, scale))
}

/// A modifier from its ABI struct; `None` when a value is not finite or a time is below 0.
pub(crate) fn modifier_desc(modifier: &AckeeCameraModifier) -> Option<ModifierDesc> {
    let o = modifier.offset;
    let numbers = [
        modifier.fov,
        o.x,
        o.y,
        o.z,
        modifier.duration,
        modifier.blend_in,
        modifier.blend_out,
    ];
    let times = [modifier.duration, modifier.blend_in, modifier.blend_out];
    if !finite(&numbers) || times.iter().any(|t| *t < 0.0) {
        return None;
    }
    Some(ModifierDesc {
        fov: modifier.fov,
        offset: [o.x, o.y, o.z],
        duration: modifier.duration,
        blend_in: modifier.blend_in,
        blend_out: modifier.blend_out,
    })
}

pub(crate) fn camera_modifier_add(
    state: &mut HostState,
    world: &mut World,
    modifier: AckeeCameraModifier,
) -> u64 {
    let Some(desc) = modifier_desc(&modifier) else {
        return 0;
    };
    rules(state)
        .and_then(|api| api.add_camera_modifier(world, desc))
        .unwrap_or(0)
}

pub(crate) fn camera_modifier_remove(state: &mut HostState, world: &mut World, id: u64) -> bool {
    id != 0 && rules(state).is_some_and(|api| api.remove_camera_modifier(world, id))
}

pub(crate) fn camera_rig_turn(
    state: &mut HostState,
    world: &mut World,
    rig: AckeeEntity,
    yaw: f32,
    pitch: f32,
) -> bool {
    finite(&[yaw, pitch])
        && rules(state)
            .is_some_and(|api| api.turn_camera_rig(world, from_abi_entity(rig), yaw, pitch))
}

// ----- The match and its players (Phase 87d) ---------------------------------------------------

pub(crate) fn rules_join(state: &mut HostState, world: &mut World, name: &str) -> u32 {
    rules(state)
        .and_then(|api| api.join_match(world, name))
        .unwrap_or(ACKEE_RULES_NO_PLAYER)
}

pub(crate) fn rules_player(
    state: &mut HostState,
    world: &mut World,
    player: u32,
    out: SizedOut<'_, AckeePlayerState>,
    name: TextOut<'_>,
    team: TextOut<'_>,
) -> bool {
    let Some(found) = rules(state).and_then(|api| api.match_player(world, player)) else {
        return false;
    };
    let length = |text: &str| u32::try_from(text.len()).unwrap_or(u32::MAX);
    let team_name = found.team.as_deref().unwrap_or("");
    name.put(&found.name);
    team.put(team_name);
    out.write(AckeePlayerState {
        struct_size: size_of::<AckeePlayerState>() as u32,
        id: found.id,
        score: found.score,
        kills: found.kills,
        deaths: found.deaths,
        respawn_in: found.respawn_in,
        name_length: length(&found.name),
        team_length: length(team_name),
        alive: found.alive,
        has_team: found.team.is_some(),
    });
    true
}

pub(crate) fn rules_score(
    state: &mut HostState,
    world: &mut World,
    player: u32,
    points: i32,
) -> bool {
    rules(state).is_some_and(|api| api.add_score(world, player, points))
}

pub(crate) fn rules_killed(state: &mut HostState, world: &mut World, victim: u32, by: i64) -> bool {
    let by = match by {
        -1 => None,
        _ => match u32::try_from(by) {
            Ok(by) => Some(by),
            Err(_) => return false,
        },
    };
    rules(state).is_some_and(|api| api.player_killed(world, victim, by))
}

/// The match's phase as the ABI's code.
pub(crate) fn phase_code(phase: Option<MatchPhase>) -> u32 {
    match phase {
        None => ACKEE_MATCH_NONE,
        Some(MatchPhase::Waiting) => ACKEE_MATCH_WAITING,
        Some(MatchPhase::Warmup) => ACKEE_MATCH_WARMUP,
        Some(MatchPhase::Playing) => ACKEE_MATCH_PLAYING,
        Some(MatchPhase::Ended) => ACKEE_MATCH_ENDED,
    }
}

pub(crate) fn rules_phase(state: &mut HostState, world: &mut World) -> u32 {
    phase_code(rules(state).and_then(|api| api.match_phase(world)))
}

pub(crate) fn pawn_possess(
    state: &mut HostState,
    world: &mut World,
    player: u32,
    pawn: AckeeEntity,
) -> bool {
    rules(state).is_some_and(|api| api.possess(world, player, from_abi_entity(pawn)))
}

pub(crate) fn pawn_of(state: &mut HostState, world: &mut World, player: u32) -> AckeeEntity {
    rules(state)
        .and_then(|api| api.pawn_of(world, player))
        .map_or(AckeeEntity::default(), to_abi_entity)
}

/// A value to keep from its ABI struct and text: `Some(None)` forgets, `None` is refused.
pub(crate) fn persist_value(value: &AckeePersistValue, text: &str) -> Option<Option<PersistValue>> {
    Some(match value.kind {
        ACKEE_PERSIST_NONE => None,
        ACKEE_PERSIST_BOOL => Some(PersistValue::Bool(value.boolean)),
        ACKEE_PERSIST_INT => Some(PersistValue::Int(value.integer)),
        ACKEE_PERSIST_FLOAT if value.number.is_finite() => Some(PersistValue::Float(value.number)),
        ACKEE_PERSIST_TEXT => Some(PersistValue::Text(text.to_owned())),
        _ => return None,
    })
}

pub(crate) fn persist_set(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    value: AckeePersistValue,
    text: &str,
) -> bool {
    let Some(value) = persist_value(&value, text) else {
        return false;
    };
    // A module resource's field (`Resource.field`, Phase 87d) is set where it is; a field is
    // always there, so it cannot be forgotten.
    if let Some(host) = state.script_host() {
        match &value {
            Some(value) => {
                if let Some(done) = host.persist_to_resource(world, name, value) {
                    return done;
                }
            }
            None if host.is_resource_field(name) => return false,
            None => {}
        }
    }
    !name.is_empty() && rules(state).is_some_and(|api| api.persist(world, name, value))
}

pub(crate) fn persist_get(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    out: OptOut<'_, AckeePersistValue>,
    text: TextOut<'_>,
) -> i64 {
    let from_resource = state
        .script_host()
        .and_then(|host| host.persisted_from_resource(world, name));
    let value = match from_resource {
        Some(value) => value,
        None => rules(state).and_then(|api| api.persisted(world, name)),
    };
    let Some(value) = value else {
        return -1;
    };
    let mut abi = AckeePersistValue::default();
    let mut length = 0;
    match value {
        PersistValue::Bool(v) => {
            abi.kind = ACKEE_PERSIST_BOOL;
            abi.boolean = v;
        }
        PersistValue::Int(v) => {
            abi.kind = ACKEE_PERSIST_INT;
            abi.integer = v;
        }
        PersistValue::Float(v) => {
            abi.kind = ACKEE_PERSIST_FLOAT;
            abi.number = v;
        }
        PersistValue::Text(v) => {
            abi.kind = ACKEE_PERSIST_TEXT;
            length = text.put(&v);
        }
    }
    out.set(abi);
    i64::try_from(length).unwrap_or(i64::MAX)
}

// ----- Typed records (Phase 87e) ---------------------------------------------------------------

/// A record's fields from the ABI's: names and texts are byte ranges of `text`. `None` for a
/// range outside it (or not on a character's edge), an unknown type and a name twice.
pub(crate) fn record_fields(
    fields: &[AckeeRecordField],
    text: &str,
) -> Option<Vec<(String, RecordValue)>> {
    let range = |start: u32, length: u32| {
        let start = start as usize;
        text.get(start..start.checked_add(length as usize)?)
    };
    let mut out: Vec<(String, RecordValue)> = Vec::with_capacity(fields.len());
    for field in fields {
        let name = range(field.name_start, field.name_length)?;
        if out.iter().any(|(n, _)| n == name) {
            return None;
        }
        let value = match field.type_ {
            ACKEE_RECORD_BOOL => RecordValue::Bool(field.boolean),
            ACKEE_RECORD_INT => RecordValue::Int(field.integer),
            ACKEE_RECORD_FLOAT if field.number.is_finite() => RecordValue::Float(field.number),
            ACKEE_RECORD_TEXT => {
                RecordValue::Text(range(field.text_start, field.text_length)?.to_owned())
            }
            ACKEE_RECORD_TEXT_LIST => {
                RecordValue::TextList(text_list(range(field.text_start, field.text_length)?))
            }
            _ => return None,
        };
        out.push((name.to_owned(), value));
    }
    Some(out)
}

/// A text list from its text, one item a line; empty text is no items.
pub(crate) fn text_list(text: &str) -> Vec<String> {
    if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').map(str::to_owned).collect()
    }
}

/// Saves a record from values: what [`record_save`] does once the ranges are read.
pub(crate) fn save_record_values(
    state: &mut HostState,
    world: &mut World,
    schema: &str,
    slot: &str,
    fields: &[(String, RecordValue)],
) -> bool {
    !schema.is_empty()
        && !slot.is_empty()
        && rules(state).is_some_and(|api| api.save_record(world, schema, slot, fields))
}

pub(crate) fn record_save(
    state: &mut HostState,
    world: &mut World,
    schema: &str,
    slot: &str,
    fields: &[AckeeRecordField],
    text: &str,
) -> bool {
    match record_fields(fields, text) {
        Some(fields) => save_record_values(state, world, schema, slot, &fields),
        None => false,
    }
}

/// Reads a record as values: what [`record_load`] answers before it lays them out.
pub(crate) fn load_record_values(
    state: &mut HostState,
    world: &mut World,
    schema: &str,
    slot: &str,
) -> Option<LoadedRecord> {
    if schema.is_empty() || slot.is_empty() {
        return None;
    }
    rules(state).and_then(|api| api.load_record(world, schema, slot))
}

/// A record laid out as the ABI carries it: its fields, and the text their ranges are of.
pub(crate) fn record_layout(record: &LoadedRecord) -> Option<(Vec<AckeeRecordField>, String)> {
    let mut text = String::new();
    let mut put = |piece: &str| -> Option<(u32, u32)> {
        let start = u32::try_from(text.len()).ok()?;
        let length = u32::try_from(piece.len()).ok()?;
        text.push_str(piece);
        u32::try_from(text.len()).ok()?;
        Some((start, length))
    };
    let mut fields = Vec::with_capacity(record.fields.len());
    for (name, value) in &record.fields {
        let (name_start, name_length) = put(name)?;
        let mut field = AckeeRecordField {
            name_start,
            name_length,
            ..AckeeRecordField::default()
        };
        match value {
            RecordValue::Bool(v) => {
                field.type_ = ACKEE_RECORD_BOOL;
                field.boolean = *v;
            }
            RecordValue::Int(v) => {
                field.type_ = ACKEE_RECORD_INT;
                field.integer = *v;
            }
            RecordValue::Float(v) => {
                field.type_ = ACKEE_RECORD_FLOAT;
                field.number = *v;
            }
            RecordValue::Text(v) => {
                field.type_ = ACKEE_RECORD_TEXT;
                (field.text_start, field.text_length) = put(v)?;
            }
            RecordValue::TextList(items) => {
                field.type_ = ACKEE_RECORD_TEXT_LIST;
                (field.text_start, field.text_length) = put(&items.join("\n"))?;
            }
        }
        fields.push(field);
    }
    Some((fields, text))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_load(
    state: &mut HostState,
    world: &mut World,
    schema: &str,
    slot: &str,
    out: SliceOut<'_, AckeeRecordField>,
    text: TextOut<'_>,
    text_length: OptOut<'_, usize>,
    written_at: OptOut<'_, u32>,
) -> i32 {
    let Some(record) = load_record_values(state, world, schema, slot) else {
        return -1;
    };
    let Some((fields, laid_out)) = record_layout(&record) else {
        return -1;
    };
    let count = i32::try_from(fields.len()).unwrap_or(-1);
    if count < 0 {
        return -1;
    }
    out.fill(fields);
    text_length.set(text.put(&laid_out));
    written_at.set(record.written_at);
    count
}

// ----- Records as text, for graphs -------------------------------------------------------------

/// A field's value from text, read as the schema types the field: `true`/`false`, a whole
/// number, a number, the text, or a text list one item a line. `None` for text its type does
/// not read (a field the schema lacks is passed as text, for the schema to refuse).
pub(crate) fn record_value_from_text(
    ty: Option<ackee_scene::save_records::FieldType>,
    text: &str,
) -> Option<RecordValue> {
    use ackee_scene::save_records::FieldType;
    Some(match ty {
        Some(FieldType::Bool) => RecordValue::Bool(text.parse().ok()?),
        Some(FieldType::Int) => RecordValue::Int(text.parse().ok()?),
        Some(FieldType::Float) => {
            RecordValue::Float(text.parse().ok().filter(|v: &f64| v.is_finite())?)
        }
        Some(FieldType::TextList) => RecordValue::TextList(text_list(text)),
        Some(FieldType::Text) | None => RecordValue::Text(text.to_owned()),
    })
}

/// A field's value as text: what [`record_value_from_text`] reads back.
pub(crate) fn record_value_text(value: &RecordValue) -> String {
    match value {
        RecordValue::Bool(v) => v.to_string(),
        RecordValue::Int(v) => v.to_string(),
        RecordValue::Float(v) => v.to_string(),
        RecordValue::Text(v) => v.clone(),
        RecordValue::TextList(items) => items.join("\n"),
    }
}

/// Saves a record whose values are text (a graph's), each read as its field's type.
pub(crate) fn save_record_texts(
    state: &mut HostState,
    world: &mut World,
    schema: &str,
    slot: &str,
    names: &[String],
    values: &[String],
) -> bool {
    if names.len() != values.len() {
        return false;
    }
    let Some(desc) = rules(state).and_then(|api| api.record_schema(world, schema)) else {
        return false;
    };
    let mut fields = Vec::with_capacity(names.len());
    for (name, text) in names.iter().zip(values) {
        let ty = desc.fields.iter().find(|f| f.name == *name).map(|f| f.ty);
        let Some(value) = record_value_from_text(ty, text) else {
            return false;
        };
        fields.push((name.clone(), value));
    }
    save_record_values(state, world, schema, slot, &fields)
}
