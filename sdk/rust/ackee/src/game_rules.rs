//! The game rules of Phase 87 from gameplay (ABI 1.51): state graphs, abilities, gameplay
//! cameras, the match and its players, values a scene change keeps, and typed records.
//!
//! - **State graphs** (`*.states.ron`) step on the fixed tick on the machine with authority;
//!   [`Context::send_state_event`] queues an event for the next step.
//! - **Abilities** (`*.ability.ron`) pay their cost and start their cooldown as effects, run
//!   their tasks and play their cues. A client passes `predicted: true` to
//!   [`Context::activate_ability`] for an activation it guesses at: the server's state confirms
//!   it or takes it back (cost, cooldown and serial undone, no end cues), and the server's copy
//!   of a predicted cue does not play again. A server passes `false`.
//! - **Cameras**: rigs (`camera_rig` sections) shown through a director that blends between
//!   them and lays shakes and modifiers over the view.
//! - **The match** is the scene's `rules`; players possess pawns; named values survive a scene
//!   change.
//! - **Records** of a `*.schema.ron` are saved to a slot on a worker (and to the cloud) and read
//!   back migrated to the schema's version.
//!
//! On an older host every call answers `false`, `None`, 0 or [`AbilityBlocked::Refused`].

use ackee_script_api::*;

use crate::text::read_text;
use crate::{Context, Entity, Vec3};

/// Why an ability did not activate ([`Context::activate_ability`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbilityBlocked {
    /// The call was refused (a parallel tick, or an older host).
    Refused,
    /// The entity was not granted it.
    NotGranted,
    /// It is running already.
    Active,
    /// The entity's tags do not match the ability's `required`.
    MissingTags,
    /// The entity carries one of the ability's `blocked` tags.
    BlockedByTags,
    /// Its cooldown is in force.
    OnCooldown,
    /// Its cost would take an attribute below zero.
    CannotAfford,
    /// Its cost or cooldown effect does not load.
    MissingEffect,
}

impl AbilityBlocked {
    fn from_abi(code: i32) -> Self {
        match code {
            ACKEE_ABILITY_NOT_GRANTED => Self::NotGranted,
            ACKEE_ABILITY_ACTIVE => Self::Active,
            ACKEE_ABILITY_MISSING_TAGS => Self::MissingTags,
            ACKEE_ABILITY_BLOCKED_BY_TAGS => Self::BlockedByTags,
            ACKEE_ABILITY_ON_COOLDOWN => Self::OnCooldown,
            ACKEE_ABILITY_CANNOT_AFFORD => Self::CannotAfford,
            ACKEE_ABILITY_MISSING_EFFECT => Self::MissingEffect,
            _ => Self::Refused,
        }
    }
}

/// A cue an entity's ability played ([`Context::next_ability_cue`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbilityCue {
    /// The ability's path.
    pub ability: String,
    /// The activation's serial: the ability's activation count when it started.
    pub serial: u32,
    /// The cue's name.
    pub cue: String,
    /// Played by a client's prediction the server has not answered yet.
    pub predicted: bool,
}

/// How [`Context::set_view_target`] blends from what was shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CameraBlend {
    /// At an even pace.
    #[default]
    Linear,
    /// Slow at both ends.
    EaseInOut,
    /// Fast, then slow.
    EaseOut,
}

impl CameraBlend {
    fn to_abi(self) -> u32 {
        match self {
            Self::Linear => ACKEE_CAMERA_BLEND_LINEAR,
            Self::EaseInOut => ACKEE_CAMERA_BLEND_EASE_IN_OUT,
            Self::EaseOut => ACKEE_CAMERA_BLEND_EASE_OUT,
        }
    }
}

/// A camera shake ([`Context::shake_camera`]): seeded value noise, faded out at its end.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraShake {
    /// Seconds.
    pub duration: f32,
    /// Noise cycles a second; 0 for the default, 12.
    pub frequency: f32,
    /// Metres along the camera's right, up and back.
    pub position: Vec3,
    /// Degrees of pitch, yaw and roll.
    pub rotation: Vec3,
    /// Seconds at the end it fades out over.
    pub blend_out: f32,
    pub seed: u32,
}

/// A modifier laid over the directed camera's view ([`Context::add_camera_modifier`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraModifier {
    /// Degrees added to the field of view.
    pub fov: f32,
    /// Metres along the camera's right, up and back.
    pub offset: Vec3,
    /// Seconds in all; 0 lasts until it is removed.
    pub duration: f32,
    pub blend_in: f32,
    pub blend_out: f32,
}

/// The match's phase ([`Context::match_phase`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchPhase {
    /// Waiting for enough players.
    Waiting,
    Warmup,
    Playing,
    /// Over: a winner or a draw.
    Ended,
}

/// A player of the match ([`Context::match_player`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchPlayer {
    pub id: u32,
    pub name: String,
    /// Their team, when the rules have teams.
    pub team: Option<String>,
    pub score: i32,
    pub kills: u32,
    pub deaths: u32,
    pub alive: bool,
    /// Seconds until they respawn, while dead.
    pub respawn_in: f32,
}

/// A value a scene change keeps ([`Context::persist`]).
#[derive(Debug, Clone, PartialEq)]
pub enum PersistValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

/// One field of a typed record ([`Context::save_record`]).
#[derive(Debug, Clone, PartialEq)]
pub enum RecordValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    /// A list of texts; no item holds a line break.
    TextList(Vec<String>),
}

/// A record read back ([`Context::load_record`]): its fields in the schema's order, and the
/// version it was written at.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Record {
    pub fields: Vec<(String, RecordValue)>,
    pub written_at: u32,
}

impl Record {
    /// The field `name`.
    pub fn get(&self, name: &str) -> Option<&RecordValue> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

fn abi_vec3(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

fn some(entity: AckeeEntity) -> Option<Entity> {
    (entity.index != 0 || entity.generation != 0).then_some(Entity(entity))
}

/// A record's fields as the ABI carries them: each field, and the text their names and texts
/// are ranges of. `None` when the text would pass 4 GiB.
fn record_fields(fields: &[(&str, RecordValue)]) -> Option<(Vec<AckeeRecordField>, String)> {
    let mut text = String::new();
    let mut put = |piece: &str| -> Option<(u32, u32)> {
        let start = u32::try_from(text.len()).ok()?;
        let length = u32::try_from(piece.len()).ok()?;
        text.push_str(piece);
        Some((start, length))
    };
    let mut out = Vec::with_capacity(fields.len());
    for (name, value) in fields {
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
        out.push(field);
    }
    Some((out, text))
}

/// A field the host wrote, read from the text it wrote beside the fields.
fn record_value(field: &AckeeRecordField, text: &str) -> Option<(String, RecordValue)> {
    let range = |start: u32, length: u32| {
        let start = start as usize;
        text.get(start..start.checked_add(length as usize)?)
    };
    let name = range(field.name_start, field.name_length)?.to_owned();
    let value = match field.type_ {
        ACKEE_RECORD_BOOL => RecordValue::Bool(field.boolean),
        ACKEE_RECORD_INT => RecordValue::Int(field.integer),
        ACKEE_RECORD_FLOAT => RecordValue::Float(field.number),
        ACKEE_RECORD_TEXT => RecordValue::Text(range(field.text_start, field.text_length)?.into()),
        ACKEE_RECORD_TEXT_LIST => {
            let list = range(field.text_start, field.text_length)?;
            RecordValue::TextList(if list.is_empty() {
                Vec::new()
            } else {
                list.split('\n').map(str::to_owned).collect()
            })
        }
        _ => return None,
    };
    Some((name, value))
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 game rules calls.
    pub fn has_game_rules(&self) -> bool {
        self.api().abi_minor >= ACKEE_GAME_RULES_MINOR
    }

    // ----- State graphs ------------------------------------------------------------------------

    /// Gives `entity` the state graph at `path` (relative to the asset root) and starts it,
    /// replacing any machine it ran; it takes its first step on the next fixed step. False for
    /// a dead entity and on an older host.
    pub fn start_state_machine(&mut self, entity: Entity, path: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                state_machine_start,
                entity.0,
                path.as_ptr().cast(),
                path.len()
            )
    }

    /// Queues an event for `entity`'s machine's next step. False without a machine and on an
    /// older host.
    pub fn send_state_event(&mut self, entity: Entity, event: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                state_machine_send,
                entity.0,
                event.as_ptr().cast(),
                event.len()
            )
    }

    /// The state `entity`'s machine is in; `None` without one, before its first step and on an
    /// older host.
    pub fn current_state(&self, entity: Entity) -> Option<String> {
        if !self.has_game_rules() {
            return None;
        }
        let state = read_text(|buffer| {
            host_call!(
                self,
                state_machine_state,
                entity.0,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            )
        });
        (!state.is_empty()).then_some(state)
    }

    // ----- Abilities ---------------------------------------------------------------------------

    /// Grants `entity` the ability at `path`. False when it had it, for an ability that does
    /// not load, a dead entity and on an older host.
    pub fn grant_ability(&mut self, entity: Entity, path: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                ability_grant,
                entity.0,
                path.as_ptr().cast(),
                path.len()
            )
    }

    /// Takes an ability away, cancelling it if it runs. False when it was not granted.
    pub fn revoke_ability(&mut self, entity: Entity, path: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                ability_revoke,
                entity.0,
                path.as_ptr().cast(),
                path.len()
            )
    }

    /// Activates `entity`'s ability: the activation's id, or why not. `predicted` marks a
    /// client's guess, settled by the server's state (see the module).
    pub fn activate_ability(
        &mut self,
        entity: Entity,
        path: &str,
        predicted: bool,
    ) -> Result<u64, AbilityBlocked> {
        if !self.has_game_rules() {
            return Err(AbilityBlocked::Refused);
        }
        let mut id = 0u64;
        match host_call!(
            self,
            ability_activate,
            entity.0,
            path.as_ptr().cast(),
            path.len(),
            predicted,
            &mut id
        ) {
            ACKEE_ABILITY_OK => Ok(id),
            code => Err(AbilityBlocked::from_abi(code)),
        }
    }

    /// Ends the running activation of an ability, cancelled. False when none ran.
    pub fn cancel_ability(&mut self, entity: Entity, path: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                ability_cancel,
                entity.0,
                path.as_ptr().cast(),
                path.len()
            )
    }

    /// Whether `entity`'s ability is running.
    pub fn ability_active(&self, entity: Entity, path: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                ability_active,
                entity.0,
                path.as_ptr().cast(),
                path.len()
            )
    }

    /// Sends a gameplay event to `entity`'s abilities: those waiting for it go on at once.
    /// False for an entity without abilities and on an older host.
    pub fn send_ability_event(&mut self, entity: Entity, event: &str) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                ability_event,
                entity.0,
                event.as_ptr().cast(),
                event.len()
            )
    }

    /// Finishes the external task `name` of `entity`'s activations on it: how many were.
    pub fn finish_ability_task(&mut self, entity: Entity, name: &str, succeeded: bool) -> u32 {
        if !self.has_game_rules() {
            return 0;
        }
        host_call!(
            self,
            ability_finish_task,
            entity.0,
            name.as_ptr().cast(),
            name.len(),
            succeeded
        )
    }

    /// Takes the oldest cue `entity`'s abilities played that this has not taken. The engine
    /// keeps the last 256 cues of every entity together, so read them each tick.
    pub fn next_ability_cue(&mut self, entity: Entity) -> Option<AbilityCue> {
        if !self.has_game_rules() {
            return None;
        }
        let mut buffer = vec![0u8; 64];
        loop {
            let mut cue = AckeeCue::default();
            let length = host_call!(
                self,
                ability_cue_next,
                entity.0,
                &mut cue,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            );
            let length = usize::try_from(length).ok()?;
            if length > buffer.len() {
                buffer.resize(length, 0);
                continue;
            }
            let split = (cue.ability_length as usize).min(length);
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            return Some(AbilityCue {
                ability: text(&buffer[..split]),
                serial: cue.serial,
                cue: text(&buffer[split..length]),
                predicted: cue.predicted,
            });
        }
    }

    // ----- Cameras -----------------------------------------------------------------------------

    /// Shows `rig`'s view on `camera` from now on, blending from what was shown over `seconds`
    /// (0 cuts). Starts the director the other camera calls need. False for an entity without
    /// a rig, a time that is not finite and on an older host.
    pub fn set_view_target(
        &mut self,
        camera: Entity,
        rig: Entity,
        seconds: f32,
        blend: CameraBlend,
    ) -> bool {
        self.has_game_rules()
            && host_call!(
                self,
                camera_view_target,
                camera.0,
                rig.0,
                seconds,
                blend.to_abi()
            )
    }

    /// Shakes the directed camera, `scale` times as hard. False without a director, for values
    /// that are not finite or below 0, and on an older host.
    pub fn shake_camera(&mut self, shake: &CameraShake, scale: f32) -> bool {
        let raw = AckeeShake {
            struct_size: size_of::<AckeeShake>() as u32,
            duration: shake.duration,
            frequency: shake.frequency,
            position: abi_vec3(shake.position),
            rotation: abi_vec3(shake.rotation),
            blend_out: shake.blend_out,
            seed: shake.seed,
        };
        self.has_game_rules() && host_call!(self, camera_shake, &raw, scale)
    }

    /// Lays a modifier over the directed camera's view: its id. `None` without a director, for
    /// values that are not finite or times below 0, and on an older host.
    pub fn add_camera_modifier(&mut self, modifier: &CameraModifier) -> Option<u64> {
        if !self.has_game_rules() {
            return None;
        }
        let raw = AckeeCameraModifier {
            struct_size: size_of::<AckeeCameraModifier>() as u32,
            fov: modifier.fov,
            offset: abi_vec3(modifier.offset),
            duration: modifier.duration,
            blend_in: modifier.blend_in,
            blend_out: modifier.blend_out,
        };
        let id = host_call!(self, camera_modifier_add, &raw);
        (id != 0).then_some(id)
    }

    /// Blends a modifier out. False when it was not there.
    pub fn remove_camera_modifier(&mut self, id: u64) -> bool {
        self.has_game_rules() && host_call!(self, camera_modifier_remove, id)
    }

    /// Turns a rig by degrees, as its look axes would. False for an entity without a loaded
    /// rig and on an older host.
    pub fn turn_camera_rig(&mut self, rig: Entity, yaw: f32, pitch: f32) -> bool {
        self.has_game_rules() && host_call!(self, camera_rig_turn, rig.0, yaw, pitch)
    }

    // ----- The match and its players -----------------------------------------------------------

    /// A player joins the match, onto the smallest team: their id. `None` without a match and
    /// on an older host.
    pub fn join_match(&mut self, name: &str) -> Option<u32> {
        if !self.has_game_rules() {
            return None;
        }
        let id = host_call!(self, rules_join, name.as_ptr().cast(), name.len());
        (id != ACKEE_RULES_NO_PLAYER).then_some(id)
    }

    /// A player of the match. `None` for no such player, no match and on an older host.
    pub fn match_player(&self, id: u32) -> Option<MatchPlayer> {
        if !self.has_game_rules() {
            return None;
        }
        let (mut name, mut team) = (vec![0u8; 64], vec![0u8; 64]);
        loop {
            let mut state = AckeePlayerState {
                struct_size: size_of::<AckeePlayerState>() as u32,
                ..AckeePlayerState::default()
            };
            let found = host_call!(
                self,
                rules_player,
                id,
                &mut state,
                name.as_mut_ptr().cast(),
                name.len(),
                team.as_mut_ptr().cast(),
                team.len()
            );
            if !found {
                return None;
            }
            let (name_length, team_length) =
                (state.name_length as usize, state.team_length as usize);
            if name_length > name.len() || team_length > team.len() {
                name.resize(name_length.max(name.len()), 0);
                team.resize(team_length.max(team.len()), 0);
                continue;
            }
            let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
            return Some(MatchPlayer {
                id: state.id,
                name: text(&name[..name_length]),
                team: state.has_team.then(|| text(&team[..team_length])),
                score: state.score,
                kills: state.kills,
                deaths: state.deaths,
                alive: state.alive,
                respawn_in: state.respawn_in,
            });
        }
    }

    /// Points for a player (negative takes them away). False for no such player, no match, a
    /// match not playing and on an older host.
    pub fn add_score(&mut self, player: u32, points: i32) -> bool {
        self.has_game_rules() && host_call!(self, rules_score, player, points)
    }

    /// A player was killed, by another player or by nothing: their pawn is let go of. False
    /// for no such player, one already dead, no match and on an older host.
    pub fn player_killed(&mut self, victim: u32, by: Option<u32>) -> bool {
        self.has_game_rules() && host_call!(self, rules_killed, victim, by.map_or(-1, i64::from))
    }

    /// The match's phase; `None` without a match and on an older host.
    pub fn match_phase(&self) -> Option<MatchPhase> {
        if !self.has_game_rules() {
            return None;
        }
        match host_call!(self, rules_phase) {
            ACKEE_MATCH_WAITING => Some(MatchPhase::Waiting),
            ACKEE_MATCH_WARMUP => Some(MatchPhase::Warmup),
            ACKEE_MATCH_PLAYING => Some(MatchPhase::Playing),
            ACKEE_MATCH_ENDED => Some(MatchPhase::Ended),
            _ => None,
        }
    }

    /// A player possesses `pawn`, letting go of any pawn they had. False for a dead entity and
    /// on an older host.
    pub fn possess(&mut self, player: u32, pawn: Entity) -> bool {
        self.has_game_rules() && host_call!(self, pawn_possess, player, pawn.0)
    }

    /// The pawn a player possesses.
    pub fn pawn_of(&self, player: u32) -> Option<Entity> {
        if !self.has_game_rules() {
            return None;
        }
        some(host_call!(self, pawn_of, player))
    }

    /// Keeps a named value across scene changes. False for a float that is not finite and on
    /// an older host.
    pub fn persist(&mut self, name: &str, value: &PersistValue) -> bool {
        if !self.has_game_rules() {
            return false;
        }
        let mut raw = AckeePersistValue::default();
        let mut text = "";
        match value {
            PersistValue::Bool(v) => {
                raw.kind = ACKEE_PERSIST_BOOL;
                raw.boolean = *v;
            }
            PersistValue::Int(v) => {
                raw.kind = ACKEE_PERSIST_INT;
                raw.integer = *v;
            }
            PersistValue::Float(v) => {
                raw.kind = ACKEE_PERSIST_FLOAT;
                raw.number = *v;
            }
            PersistValue::Text(v) => {
                raw.kind = ACKEE_PERSIST_TEXT;
                text = v.as_str();
            }
        }
        host_call!(
            self,
            persist_set,
            name.as_ptr().cast(),
            name.len(),
            &raw,
            text.as_ptr().cast(),
            text.len()
        )
    }

    /// Forgets a kept value. False when it was not kept and on an older host.
    pub fn forget_persisted(&mut self, name: &str) -> bool {
        let raw = AckeePersistValue::default();
        self.has_game_rules()
            && host_call!(
                self,
                persist_set,
                name.as_ptr().cast(),
                name.len(),
                &raw,
                std::ptr::null(),
                0
            )
    }

    /// A value kept across scene changes.
    pub fn persisted(&self, name: &str) -> Option<PersistValue> {
        if !self.has_game_rules() {
            return None;
        }
        let mut buffer = vec![0u8; 64];
        loop {
            let mut raw = AckeePersistValue::default();
            let length = host_call!(
                self,
                persist_get,
                name.as_ptr().cast(),
                name.len(),
                &mut raw,
                buffer.as_mut_ptr().cast(),
                buffer.len()
            );
            let length = usize::try_from(length).ok()?;
            if length > buffer.len() {
                buffer.resize(length, 0);
                continue;
            }
            return match raw.kind {
                ACKEE_PERSIST_BOOL => Some(PersistValue::Bool(raw.boolean)),
                ACKEE_PERSIST_INT => Some(PersistValue::Int(raw.integer)),
                ACKEE_PERSIST_FLOAT => Some(PersistValue::Float(raw.number)),
                ACKEE_PERSIST_TEXT => Some(PersistValue::Text(
                    String::from_utf8_lossy(&buffer[..length]).into_owned(),
                )),
                _ => None,
            };
        }
    }

    // ----- Typed records -----------------------------------------------------------------------

    /// Saves a record of the schema at `schema` (relative to the asset root) to the save slot
    /// `slot`, on the engine's worker: every field the schema has, of its type, in any order.
    /// False for a schema that does not load, a record it refuses and on an older host.
    pub fn save_record(
        &mut self,
        schema: &str,
        slot: &str,
        fields: &[(&str, RecordValue)],
    ) -> bool {
        if !self.has_game_rules() {
            return false;
        }
        let Some((raw, text)) = record_fields(fields) else {
            return false;
        };
        let Ok(count) = u32::try_from(raw.len()) else {
            return false;
        };
        host_call!(
            self,
            record_save,
            schema.as_ptr().cast(),
            schema.len(),
            slot.as_ptr().cast(),
            slot.len(),
            raw.as_ptr(),
            count,
            text.as_ptr().cast(),
            text.len()
        )
    }

    /// Reads the record in `slot`, migrated to the schema's version (a save still being written
    /// is waited for). `None` for a schema that does not load, a missing or damaged record, one
    /// of another kind or newer than the schema, and on an older host.
    pub fn load_record(&self, schema: &str, slot: &str) -> Option<Record> {
        if !self.has_game_rules() {
            return None;
        }
        let mut fields = vec![AckeeRecordField::default(); 16];
        let mut text = vec![0u8; 256];
        loop {
            let (mut text_length, mut written_at) = (0usize, 0u32);
            let count = host_call!(
                self,
                record_load,
                schema.as_ptr().cast(),
                schema.len(),
                slot.as_ptr().cast(),
                slot.len(),
                fields.as_mut_ptr(),
                u32::try_from(fields.len()).unwrap_or(u32::MAX),
                text.as_mut_ptr().cast(),
                text.len(),
                &mut text_length,
                &mut written_at
            );
            let count = usize::try_from(count).ok()?;
            if count > fields.len() || text_length > text.len() {
                fields.resize(count.max(fields.len()), AckeeRecordField::default());
                text.resize(text_length.max(text.len()), 0);
                continue;
            }
            let text = std::str::from_utf8(&text[..text_length]).ok()?;
            let fields = fields[..count]
                .iter()
                .map(|f| record_value(f, text))
                .collect::<Option<_>>()?;
            return Some(Record { fields, written_at });
        }
    }
}
