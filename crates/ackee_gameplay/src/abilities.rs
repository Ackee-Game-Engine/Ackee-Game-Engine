//! Abilities (Phase 87b): `*.ability.ron` assets an entity is granted and activates — a dash, a
//! heal, a grenade — built from Phase 54's parts.
//!
//! - **Costs and cooldowns are effects.** An ability names a `cost` effect (instant adds to
//!   stamina, ammo or mana) paid when it commits, and a `cooldown` effect (timed, granting a
//!   tag such as `Cooldown.Dash`) applied with it. While the cooldown's tags are on the owner,
//!   or the cooldown effect is in force, the ability cannot activate; a cost it cannot pay
//!   (an add that would take a base below zero) refuses it too.
//! - **Tags gate it.** `required` is a tag query the owner must match, `blocked` tags the owner
//!   must not carry; `active_tags` are the owner's while it runs; activating it ends the running
//!   abilities that carry any tag in its `cancels`.
//! - **Latent tasks.** An ability runs its `tasks` in order — waits, waits for a gameplay event
//!   sent to the owner, effects applied, cues fired, a `commit` where the cost and cooldown are
//!   paid, and external tasks gameplay finishes — and ends after the last.
//! - **Cues are cosmetic and predicted.** Each cue fired carries a key (the ability, the
//!   activation's serial and the cue), so the copy a client predicted and the copy the server
//!   sends later play once: [`Abilities::receive_cues`] skips keys already played.
//! - **Prediction.** An activation a client predicts at a known fixed tick
//!   ([`Abilities::activate`] with `prediction_tick`) is settled as Phase 54b settles effects:
//!   confirmed when the server's state for that tick agrees ([`Abilities::confirm_through`]),
//!   rolled back when it does not ([`Abilities::reject_predictions`]): the instance goes without
//!   its end cues, its serial is given back, and the effects it applied are rejected with the
//!   other predicted effects, so the owner is as though it never activated.
//!
//! Like the rest of the crate, this is rules only: the engine holds [`Abilities`] on an
//! entity, steps it on the fixed tick in entity order and plays the cues it hands out.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::attributes::{Attributes, ModOp};
use crate::effects::{EffectDesc, Effects};
use crate::tags::{TagQuery, TagSet};

/// The suffix of an ability file.
pub const ABILITY_SUFFIX: &str = ".ability.ron";

/// How many cue keys an owner remembers having played, to skip the server's copies of cues it
/// predicted. A cue the server sends is in its recent list for a few snapshots at most.
pub const REMEMBERED_CUES: usize = 64;

/// How far floating-point steps may fall short of a wait and still reach it.
const CLOCK_SLACK: f32 = 1e-5;

/// When a cue fires.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CueMoment {
    /// As the ability activates.
    #[default]
    Activate,
    /// As its cost and cooldown are paid.
    Commit,
    /// As it ends, on its own or cancelled (not when a prediction is rolled back).
    End,
}

/// A cosmetic cue: a tag gameplay and the engine react to (a sound, a flash, a camera shake).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CueDesc {
    pub cue: String,
    #[serde(default)]
    pub on: CueMoment,
    /// A sound the engine plays at the owner when the cue fires, under the asset root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
}

/// One step of an ability, run in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AbilityTask {
    /// Seconds of fixed steps.
    Wait(f32),
    /// Until a gameplay event of this name is sent to the owner, or `timeout` seconds pass
    /// (which fails the ability: it ends, cancelled).
    WaitEvent {
        event: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout: Option<f32>,
    },
    /// Applies an effect to the owner.
    ApplyEffect(String),
    /// Fires a cue now.
    Cue(String),
    /// Pays the cost and starts the cooldown here rather than as the ability activates.
    Commit,
    /// A task gameplay code runs and finishes, succeeded or failed.
    External(String),
}

/// `*.ability.ron`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AbilityDesc {
    /// What the ability is (`Ability.Dash`): what `cancels` of other abilities match.
    pub tags: Vec<String>,
    /// An instant effect paid when the ability commits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<String>,
    /// A timed effect applied when it commits; while it lasts (or its tags are on the owner)
    /// the ability cannot activate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown: Option<String>,
    /// What the owner's tags must match, written as the SDKs write a query
    /// (`"Status.Grounded, !Status.Stunned"`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub required: String,
    /// Tags that keep it from activating while the owner carries any of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<String>,
    /// Tags the owner carries while it runs.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub active_tags: Vec<String>,
    /// Activating it ends the running abilities carrying any of these tags.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cancels: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<AbilityTask>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<CueDesc>,
}

impl AbilityDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let desc: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        let problems = desc.check();
        if problems.is_empty() {
            Ok(desc)
        } else {
            Err(problems.join("; "))
        }
    }

    /// What is wrong with it: bad tags, negative times, empty names.
    pub fn check(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let query = TagQuery::parse(&self.required);
        for tag in self
            .tags
            .iter()
            .chain(&self.blocked)
            .chain(&self.active_tags)
            .chain(&self.cancels)
            .chain(query.all.iter().chain(&query.any).chain(&query.none))
            .chain(self.cues.iter().map(|c| &c.cue))
        {
            if !crate::tags::is_valid(tag) {
                problems.push(format!("`{tag}` is not a tag"));
            }
        }
        for (index, task) in self.tasks.iter().enumerate() {
            match task {
                AbilityTask::Wait(s) if !(s.is_finite() && *s >= 0.0) => {
                    problems.push(format!("task {index}: a wait can't be negative"));
                }
                AbilityTask::WaitEvent { event, timeout } => {
                    if event.is_empty() {
                        problems.push(format!("task {index}: the wait names no event"));
                    }
                    if timeout.is_some_and(|t| !(t.is_finite() && t >= 0.0)) {
                        problems.push(format!("task {index}: a timeout can't be negative"));
                    }
                }
                AbilityTask::ApplyEffect(path) | AbilityTask::External(path) if path.is_empty() => {
                    problems.push(format!("task {index}: the task names nothing"));
                }
                AbilityTask::Cue(cue) if !crate::tags::is_valid(cue) => {
                    problems.push(format!("task {index}: `{cue}` is not a tag"));
                }
                _ => {}
            }
        }
        if self
            .tasks
            .iter()
            .filter(|t| **t == AbilityTask::Commit)
            .count()
            > 1
        {
            problems.push("an ability commits once".into());
        }
        problems
    }

    fn commits_late(&self) -> bool {
        self.tasks.contains(&AbilityTask::Commit)
    }
}

/// Why an ability did not activate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// The owner was not granted it.
    NotGranted,
    /// It is running already.
    Active,
    /// The owner's tags do not match `required`.
    MissingTags,
    /// The owner carries one of `blocked`.
    BlockedByTags,
    /// Its cooldown is in force.
    OnCooldown,
    /// The cost would take this attribute below zero.
    CannotAfford(String),
    /// The cost or cooldown effect does not load.
    MissingEffect(String),
}

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotGranted => f.write_str("the ability was not granted"),
            Self::Active => f.write_str("the ability is running"),
            Self::MissingTags => f.write_str("the owner's tags do not match `required`"),
            Self::BlockedByTags => f.write_str("the owner carries a blocking tag"),
            Self::OnCooldown => f.write_str("the ability is cooling down"),
            Self::CannotAfford(a) => write!(f, "the cost would take `{a}` below zero"),
            Self::MissingEffect(e) => write!(f, "the effect `{e}` does not load"),
        }
    }
}

/// Which cue fired, for which activation: what de-duplicates a predicted cue and the server's
/// copy of it. Written `<ability>#<serial>#<cue>` in a replicated list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CueKey {
    pub ability: String,
    pub serial: u32,
    pub cue: String,
}

impl CueKey {
    pub fn to_text(&self) -> String {
        format!("{}#{}#{}", self.ability, self.serial, self.cue)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.rsplitn(3, '#');
        let cue = parts.next()?.to_owned();
        let serial = parts.next()?.parse().ok()?;
        let ability = parts.next()?.to_owned();
        Some(Self {
            ability,
            serial,
            cue,
        })
    }
}

/// A cue to play.
#[derive(Debug, Clone, PartialEq)]
pub struct CueEvent {
    pub key: CueKey,
    /// A sound to play with it (the cue's `sound`).
    pub sound: Option<String>,
    /// Fired by a prediction the server has not answered yet.
    pub predicted: bool,
}

/// An ability the owner was granted.
#[derive(Debug, Clone, PartialEq)]
pub struct Granted {
    /// The asset, by path: the ability's name everywhere.
    pub path: String,
    pub desc: AbilityDesc,
    /// Activations so far (the last one's serial).
    pub activations: u32,
}

/// A running activation.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveAbility {
    pub id: u64,
    /// The asset it runs.
    pub ability: String,
    /// Which activation of the ability it is, from 1.
    pub serial: u32,
    /// The task it is on; `tasks.len()` once they are done.
    pub task: usize,
    /// Seconds spent on the current task.
    pub task_time: f32,
    /// Whether the cost and cooldown are paid.
    pub committed: bool,
    /// Events sent to the owner since the current task started.
    events: Vec<String>,
    /// An external task's result once gameplay finishes it.
    external: Option<bool>,
    /// A client's guess the server has not answered yet.
    pub predicted: bool,
    /// The effects it applied, by id, in order.
    pub effects: Vec<u64>,
}

/// What activating, stepping and settling abilities reach of the owner: its attributes and
/// effects, its own tags, the effect assets, and the tick a client is predicting.
pub struct Owner<'a> {
    pub attributes: &'a mut Attributes,
    pub effects: &'a mut Effects,
    /// The owner's own tags (not those its effects grant, which are read from `effects`).
    pub tags: &'a TagSet,
    pub load_effect: &'a mut dyn FnMut(&str) -> Option<EffectDesc>,
    /// The fixed tick a networked client is predicting (Phase 54b), when it is.
    pub prediction_tick: Option<u64>,
}

impl std::fmt::Debug for Owner<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("attributes", &self.attributes)
            .field("effects", &self.effects)
            .field("tags", &self.tags)
            .field("prediction_tick", &self.prediction_tick)
            .finish_non_exhaustive()
    }
}

/// How an activation ended, for gameplay to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub ability: String,
    pub serial: u32,
    /// Whether every task ran; false when cancelled or a task failed.
    pub completed: bool,
}

/// An entity's abilities: what it was granted, what runs, and the cues to play.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Abilities {
    granted: Vec<Granted>,
    active: Vec<ActiveAbility>,
    next_id: u64,
    /// Cues fired and not yet taken by the engine.
    outbox: Vec<CueEvent>,
    /// The keys of cues played here, oldest first, at most [`REMEMBERED_CUES`].
    played: VecDeque<CueKey>,
    /// Activations predicted at a known tick: (instance id, tick), oldest first.
    predicted_at: Vec<(u64, u64)>,
    /// Activations that ended since the engine last asked.
    ended: Vec<Ended>,
    /// On a client: each ability's activations the server has announced.
    server_seen: BTreeMap<String, u32>,
    /// The last activations to end, by id, and whether they completed.
    finished: VecDeque<(u64, bool)>,
}

impl Abilities {
    /// What the owner was granted, in grant order.
    pub fn granted(&self) -> &[Granted] {
        &self.granted
    }

    /// The running activations, oldest first.
    pub fn active(&self) -> &[ActiveAbility] {
        &self.active
    }

    /// Grants an ability. Whether it was new.
    pub fn grant(&mut self, path: &str, desc: AbilityDesc) -> bool {
        if self.granted.iter().any(|g| g.path == path) {
            return false;
        }
        self.granted.push(Granted {
            path: path.to_owned(),
            desc,
            activations: 0,
        });
        true
    }

    /// Takes an ability away, ending it (cancelled) if it runs. Whether it was granted.
    pub fn revoke(&mut self, path: &str) -> bool {
        let Some(index) = self.granted.iter().position(|g| g.path == path) else {
            return false;
        };
        let running: Vec<u64> = self
            .active
            .iter()
            .filter(|a| a.ability == path)
            .map(|a| a.id)
            .collect();
        for id in running {
            self.end(id, false);
        }
        self.granted.remove(index);
        true
    }

    /// Whether `path` was granted.
    pub fn has(&self, path: &str) -> bool {
        self.granted.iter().any(|g| g.path == path)
    }

    /// Whether an activation of `path` is running.
    pub fn is_active(&self, path: &str) -> bool {
        self.active.iter().any(|a| a.ability == path)
    }

    /// The tags running abilities give their owner.
    pub fn active_tags(&self) -> TagSet {
        TagSet::of(self.active.iter().flat_map(|a| {
            self.desc(&a.ability)
                .map(|d| d.active_tags.clone())
                .unwrap_or_default()
        }))
    }

    fn desc(&self, path: &str) -> Option<&AbilityDesc> {
        self.granted
            .iter()
            .find(|g| g.path == path)
            .map(|g| &g.desc)
    }

    fn owner_tags(&self, owner: &Owner<'_>) -> TagSet {
        let mut tags = owner.tags.clone();
        for tag in owner.effects.granted_tags().iter() {
            tags.add(tag);
        }
        for tag in self.active_tags().iter() {
            tags.add(tag);
        }
        tags
    }

    /// Whether `path` could activate now, and if not why.
    pub fn can_activate(&self, path: &str, owner: &mut Owner<'_>) -> Result<(), Blocked> {
        let desc = self.desc(path).ok_or(Blocked::NotGranted)?;
        if self.is_active(path) {
            return Err(Blocked::Active);
        }
        let tags = self.owner_tags(owner);
        if !TagQuery::parse(&desc.required).matches(&tags) {
            return Err(Blocked::MissingTags);
        }
        if tags.has_any(desc.blocked.iter().map(String::as_str)) {
            return Err(Blocked::BlockedByTags);
        }
        if let Some(cooldown) = &desc.cooldown {
            let effect =
                (owner.load_effect)(cooldown).ok_or(Blocked::MissingEffect(cooldown.clone()))?;
            let running = owner.effects.active().iter().any(|e| e.asset == *cooldown);
            if running
                || (!effect.tags.is_empty() && tags.has_all(effect.tags.iter().map(String::as_str)))
            {
                return Err(Blocked::OnCooldown);
            }
        }
        if let Some(cost) = &desc.cost {
            let effect = (owner.load_effect)(cost).ok_or(Blocked::MissingEffect(cost.clone()))?;
            // Adds to one attribute count together, as they land.
            let mut spent: BTreeMap<String, f32> = BTreeMap::new();
            for modifier in &effect.modifiers {
                let modifier = modifier.resolved(owner.attributes);
                if modifier.op != ModOp::Add || modifier.value >= 0.0 {
                    continue;
                }
                let Some(base) = owner.attributes.base(&modifier.attribute) else {
                    continue;
                };
                let total = spent.entry(modifier.attribute.clone()).or_insert(0.0);
                *total += modifier.value;
                if base + *total < 0.0 {
                    return Err(Blocked::CannotAfford(modifier.attribute));
                }
            }
        }
        Ok(())
    }

    /// Activates `path`: checks it may, ends what it cancels, commits now unless a task does,
    /// fires its activation cues and runs its tasks as far as they go this tick. The
    /// activation's id. `predicted` marks a client's guess (see the module).
    pub fn activate(
        &mut self,
        path: &str,
        owner: &mut Owner<'_>,
        predicted: bool,
    ) -> Result<u64, Blocked> {
        self.can_activate(path, owner)?;
        let desc = self.desc(path).cloned().ok_or(Blocked::NotGranted)?;
        // What it cancels ends first, its end cues before this one's activation.
        let cancelled: Vec<u64> = self
            .active
            .iter()
            .filter(|a| {
                self.desc(&a.ability).is_some_and(|d| {
                    TagSet::of(d.tags.iter().cloned())
                        .has_any(desc.cancels.iter().map(String::as_str))
                })
            })
            .map(|a| a.id)
            .collect();
        for id in cancelled {
            self.end(id, false);
        }
        let granted = self
            .granted
            .iter_mut()
            .find(|g| g.path == path)
            .expect("checked above");
        granted.activations += 1;
        let serial = granted.activations;
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        self.active.push(ActiveAbility {
            id,
            ability: path.to_owned(),
            serial,
            task: 0,
            task_time: 0.0,
            committed: false,
            events: Vec::new(),
            external: None,
            predicted,
            effects: Vec::new(),
        });
        if predicted && let Some(tick) = owner.prediction_tick {
            self.predicted_at.push((id, tick));
        }
        self.fire_moment(id, CueMoment::Activate);
        if !desc.commits_late() {
            self.commit(id, owner);
        }
        self.run(id, owner, 0.0);
        Ok(id)
    }

    /// Pays the cost and starts the cooldown of a running activation.
    fn commit(&mut self, id: u64, owner: &mut Owner<'_>) {
        let Some(index) = self.active.iter().position(|a| a.id == id) else {
            return;
        };
        if self.active[index].committed {
            return;
        }
        self.active[index].committed = true;
        let desc = self
            .desc(&self.active[index].ability)
            .cloned()
            .unwrap_or_default();
        for path in desc.cost.iter().chain(&desc.cooldown) {
            self.apply_effect(id, path, owner);
        }
        self.fire_moment(id, CueMoment::Commit);
    }

    fn apply_effect(&mut self, id: u64, path: &str, owner: &mut Owner<'_>) {
        let Some(effect) = (owner.load_effect)(path) else {
            return;
        };
        let Some(active) = self.active.iter_mut().find(|a| a.id == id) else {
            return;
        };
        let effect_id = match (active.predicted, owner.prediction_tick) {
            (true, Some(tick)) => {
                owner
                    .effects
                    .apply_predicted_at(owner.attributes, path, &effect, tick)
            }
            (predicted, _) => owner
                .effects
                .apply(owner.attributes, path, &effect, predicted),
        };
        active.effects.push(effect_id);
    }

    fn fire_moment(&mut self, id: u64, moment: CueMoment) {
        let Some(active) = self.active.iter().find(|a| a.id == id) else {
            return;
        };
        let (ability, serial, predicted) =
            (active.ability.clone(), active.serial, active.predicted);
        let cues: Vec<CueDesc> = self
            .desc(&ability)
            .map(|d| d.cues.iter().filter(|c| c.on == moment).cloned().collect())
            .unwrap_or_default();
        for cue in cues {
            self.fire(&ability, serial, &cue.cue, cue.sound.clone(), predicted);
        }
    }

    fn fire(
        &mut self,
        ability: &str,
        serial: u32,
        cue: &str,
        sound: Option<String>,
        predicted: bool,
    ) {
        let key = CueKey {
            ability: ability.to_owned(),
            serial,
            cue: cue.to_owned(),
        };
        if self.played.contains(&key) {
            return;
        }
        self.remember(key.clone());
        self.outbox.push(CueEvent {
            key,
            sound,
            predicted,
        });
    }

    fn remember(&mut self, key: CueKey) {
        if self.played.len() == REMEMBERED_CUES {
            self.played.pop_front();
        }
        self.played.push_back(key);
    }

    /// Runs an activation's tasks from where it is, `seconds` later, as far as they go.
    fn run(&mut self, id: u64, owner: &mut Owner<'_>, seconds: f32) {
        let mut seconds = seconds;
        loop {
            let Some(index) = self.active.iter().position(|a| a.id == id) else {
                return;
            };
            let ability = self.active[index].ability.clone();
            let tasks = self
                .desc(&ability)
                .map(|d| d.tasks.clone())
                .unwrap_or_default();
            let Some(task) = tasks.get(self.active[index].task).cloned() else {
                self.end(id, true);
                return;
            };
            let active = &mut self.active[index];
            active.task_time += seconds;
            seconds = 0.0;
            let (time, serial, predicted) = (active.task_time, active.serial, active.predicted);
            let done = match &task {
                AbilityTask::Wait(wait) => (time + CLOCK_SLACK >= *wait).then_some(true),
                AbilityTask::WaitEvent { event, timeout } => {
                    if active.events.iter().any(|e| e == event) {
                        Some(true)
                    } else if timeout.is_some_and(|t| time + CLOCK_SLACK >= t) {
                        Some(false)
                    } else {
                        None
                    }
                }
                AbilityTask::External(_) => active.external.take(),
                AbilityTask::ApplyEffect(path) => {
                    self.apply_effect(id, path, owner);
                    Some(true)
                }
                AbilityTask::Cue(cue) => {
                    self.fire(&ability, serial, cue, None, predicted);
                    Some(true)
                }
                AbilityTask::Commit => {
                    self.commit(id, owner);
                    Some(true)
                }
            };
            match done {
                None => return,
                Some(false) => {
                    self.end(id, false);
                    return;
                }
                Some(true) => {
                    if let Some(active) = self.active.iter_mut().find(|a| a.id == id) {
                        active.task += 1;
                        active.task_time = 0.0;
                        active.events.clear();
                        active.external = None;
                    }
                }
            }
        }
    }

    /// Ends an activation, firing its end cues.
    fn end(&mut self, id: u64, completed: bool) {
        self.fire_moment(id, CueMoment::End);
        if let Some(index) = self.active.iter().position(|a| a.id == id) {
            let active = self.active.remove(index);
            if self.finished.len() == REMEMBERED_CUES {
                self.finished.pop_front();
            }
            self.finished.push_back((id, completed));
            self.ended.push(Ended {
                ability: active.ability,
                serial: active.serial,
                completed,
            });
        }
    }

    /// Moves time on: each running activation's tasks, oldest first.
    pub fn advance(&mut self, owner: &mut Owner<'_>, seconds: f32) {
        let ids: Vec<u64> = self.active.iter().map(|a| a.id).collect();
        for id in ids {
            self.run(id, owner, seconds);
        }
    }

    /// A gameplay event sent to the owner: the activations waiting for it go on, at once.
    pub fn send_event(&mut self, event: &str, owner: &mut Owner<'_>) {
        let ids: Vec<u64> = self.active.iter().map(|a| a.id).collect();
        for id in &ids {
            if let Some(active) = self.active.iter_mut().find(|a| a.id == *id) {
                active.events.push(event.to_owned());
            }
        }
        for id in ids {
            self.run(id, owner, 0.0);
        }
    }

    /// Finishes the external task `name` of the running activations that are on it. How many.
    pub fn finish_task(&mut self, name: &str, succeeded: bool, owner: &mut Owner<'_>) -> usize {
        let mut finished = Vec::new();
        for active in &mut self.active {
            let on_it = self
                .granted
                .iter()
                .find(|g| g.path == active.ability)
                .and_then(|g| g.desc.tasks.get(active.task))
                .is_some_and(|t| matches!(t, AbilityTask::External(n) if n == name));
            if on_it {
                active.external = Some(succeeded);
                finished.push(active.id);
            }
        }
        for id in &finished {
            self.run(*id, owner, 0.0);
        }
        finished.len()
    }

    /// How the activation `id` ended, if it has lately: whether it completed.
    pub fn finished(&self, id: u64) -> Option<bool> {
        self.finished
            .iter()
            .rev()
            .find(|(i, _)| *i == id)
            .map(|(_, completed)| *completed)
    }

    /// Ends the activation `id`, cancelled. Whether it ran.
    pub fn cancel_id(&mut self, id: u64) -> bool {
        if !self.active.iter().any(|a| a.id == id) {
            return false;
        }
        self.end(id, false);
        true
    }

    /// Ends the running activation of `path`, cancelled. Whether one ran.
    pub fn cancel(&mut self, path: &str) -> bool {
        let Some(id) = self.active.iter().find(|a| a.ability == path).map(|a| a.id) else {
            return false;
        };
        self.end(id, false);
        true
    }

    /// The cues fired since the last call, in order.
    pub fn take_cues(&mut self) -> Vec<CueEvent> {
        std::mem::take(&mut self.outbox)
    }

    /// The activations that ended since the last call, in order.
    pub fn take_ended(&mut self) -> Vec<Ended> {
        std::mem::take(&mut self.ended)
    }

    /// The keys of the cues played here, oldest first: what a server replicates.
    pub fn recent_cues(&self) -> impl Iterator<Item = &CueKey> {
        self.played.iter()
    }

    /// The server's recent cues: each one not played here yet is played (not predicted), and
    /// those a prediction already played are skipped. How many were new.
    pub fn receive_cues(&mut self, keys: &[CueKey]) -> usize {
        let mut new = 0;
        for key in keys {
            if self.played.contains(key) {
                continue;
            }
            let sound = self
                .desc(&key.ability)
                .and_then(|d| d.cues.iter().find(|c| c.cue == key.cue))
                .and_then(|c| c.sound.clone());
            self.remember(key.clone());
            self.outbox.push(CueEvent {
                key: key.clone(),
                sound,
                predicted: false,
            });
            new += 1;
        }
        new
    }

    /// On a client, the server's activation counts: each activation it announces for the
    /// first time fires its activation and commit cues, which a prediction of the same
    /// activation already played are skipped (the keys match). The first counts heard only
    /// say where the server is. How many cues were new.
    pub fn receive_activations(&mut self, server: &[(String, u32)]) -> usize {
        let mut new = 0;
        for (path, count) in server {
            // The client's count catches up with the server's, so its next prediction has the
            // serial the server's next activation will have; not while one is predicted.
            let predicting = self
                .active
                .iter()
                .any(|a| a.predicted && a.ability == *path);
            if !predicting && let Some(granted) = self.granted.iter_mut().find(|g| g.path == *path)
            {
                granted.activations = granted.activations.max(*count);
            }
            let Some(seen) = self.server_seen.insert(path.clone(), *count) else {
                continue;
            };
            let cues: Vec<CueDesc> = self
                .desc(path)
                .map(|d| {
                    d.cues
                        .iter()
                        .filter(|c| matches!(c.on, CueMoment::Activate | CueMoment::Commit))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for serial in seen + 1..=*count {
                for cue in &cues {
                    let key = CueKey {
                        ability: path.clone(),
                        serial,
                        cue: cue.cue.clone(),
                    };
                    if self.played.contains(&key) {
                        continue;
                    }
                    self.remember(key.clone());
                    self.outbox.push(CueEvent {
                        key,
                        sound: cue.sound.clone(),
                        predicted: false,
                    });
                    new += 1;
                }
            }
        }
        new
    }

    /// Each granted ability's activations, in grant order: what a server replicates.
    pub fn activation_counts(&self) -> Vec<(String, u32)> {
        self.granted
            .iter()
            .map(|g| (g.path.clone(), g.activations))
            .collect()
    }

    /// The activations predicted at a known tick and not yet answered: (id, tick), oldest
    /// first.
    pub fn predictions(&self) -> &[(u64, u64)] {
        &self.predicted_at
    }

    /// The server's state for `tick` agreed: the activations predicted up to it are the
    /// server's. How many.
    pub fn confirm_through(&mut self, tick: u64) -> usize {
        let ids: Vec<u64> = self
            .predicted_at
            .iter()
            .filter(|(_, at)| *at <= tick)
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            if let Some(active) = self.active.iter_mut().find(|a| a.id == *id) {
                active.predicted = false;
            }
        }
        self.predicted_at.retain(|(_, at)| *at > tick);
        ids.len()
    }

    /// The server's state disagreed: every activation predicted at a known tick is taken
    /// back, latest first, without its end cues, and its serial given back, so the ticks since
    /// can be played again from the server's state. The effects it applied are predictions the
    /// effects' own settlement undoes ([`Effects::reject_predictions`]). How many.
    pub fn reject_predictions(&mut self) -> usize {
        let predicted: Vec<(u64, u64)> = self.predicted_at.drain(..).rev().collect();
        for (id, _) in &predicted {
            self.roll_back(*id);
        }
        predicted.len()
    }

    /// Takes one predicted activation back.
    fn roll_back(&mut self, id: u64) {
        let Some(index) = self.active.iter().position(|a| a.id == id) else {
            // It ended already: give its serial back if it was the last one.
            return;
        };
        let active = self.active.remove(index);
        if let Some(granted) = self.granted.iter_mut().find(|g| g.path == active.ability)
            && granted.activations == active.serial
        {
            granted.activations -= 1;
        }
        // Its cues were predictions: forget them, so the server's copies would play.
        self.played
            .retain(|k| !(k.ability == active.ability && k.serial == active.serial));
        self.outbox
            .retain(|c| !(c.key.ability == active.ability && c.key.serial == active.serial));
    }

    /// For an owner the client does not predict: the server's activation counts as of `tick`
    /// answer the activations predicted up to it. One the server made too (its count reached
    /// the serial) is kept as the server's; one it did not is taken back. How many were taken
    /// back.
    pub fn supersede_through(&mut self, tick: u64, server: &[(String, u32)]) -> usize {
        let answered: Vec<u64> = self
            .predicted_at
            .iter()
            .filter(|(_, at)| *at <= tick)
            .map(|(id, _)| *id)
            .collect();
        self.predicted_at.retain(|(_, at)| *at > tick);
        let mut rejected = 0;
        for id in answered.into_iter().rev() {
            let Some(active) = self.active.iter().find(|a| a.id == id) else {
                continue;
            };
            let made = server
                .iter()
                .find(|(path, _)| *path == active.ability)
                .is_some_and(|(_, count)| *count >= active.serial);
            if made {
                if let Some(active) = self.active.iter_mut().find(|a| a.id == id) {
                    active.predicted = false;
                }
            } else {
                self.roll_back(id);
                rejected += 1;
            }
        }
        rejected
    }

    /// A hash of what was granted, what runs and how far, bit for bit: what reports carry.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for granted in &self.granted {
            eat(granted.path.as_bytes());
            eat(&granted.activations.to_le_bytes());
        }
        for active in &self.active {
            eat(&active.id.to_le_bytes());
            eat(active.ability.as_bytes());
            eat(&active.serial.to_le_bytes());
            eat(&(active.task as u64).to_le_bytes());
            eat(&active.task_time.to_bits().to_le_bytes());
            eat(&[u8::from(active.committed), u8::from(active.predicted)]);
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attributes::AttributeDesc;

    const COST: &str = r#"(duration: Instant, modifiers: [(attribute: "stamina", value: -30.0)])"#;
    const COOLDOWN: &str = r#"(duration: Timed(1.0), tags: ["Cooldown.Dash"])"#;
    const HASTE: &str =
        r#"(duration: Timed(0.5), modifiers: [(attribute: "speed", op: Multiply, value: 2.0)])"#;
    const DASH: &str = r#"(
        tags: ["Ability.Dash"],
        cost: Some("effects/dash_cost.effect.ron"),
        cooldown: Some("effects/dash_cooldown.effect.ron"),
        required: "Status.Grounded",
        blocked: ["Status.Stunned"],
        active_tags: ["State.Dashing"],
        tasks: [ApplyEffect("effects/haste.effect.ron"), Cue("Cue.Dash.Trail"), Wait(0.25)],
        cues: [(cue: "Cue.Dash.Start"), (cue: "Cue.Dash.End", on: End)],
    )"#;

    struct World {
        attributes: Attributes,
        effects: Effects,
        tags: TagSet,
        library: BTreeMap<String, EffectDesc>,
    }

    impl World {
        fn new() -> Self {
            let mut descs = BTreeMap::new();
            descs.insert(
                "stamina".to_owned(),
                AttributeDesc {
                    base: 100.0,
                    min: 0.0,
                    max: 100.0,
                },
            );
            descs.insert(
                "speed".to_owned(),
                AttributeDesc {
                    base: 5.0,
                    ..Default::default()
                },
            );
            let mut library = BTreeMap::new();
            for (path, text) in [
                ("effects/dash_cost.effect.ron", COST),
                ("effects/dash_cooldown.effect.ron", COOLDOWN),
                ("effects/haste.effect.ron", HASTE),
            ] {
                library.insert(path.to_owned(), EffectDesc::parse(text).unwrap());
            }
            Self {
                attributes: Attributes::new(descs),
                effects: Effects::default(),
                tags: TagSet::of(["Status.Grounded"]),
                library,
            }
        }

        fn with<R>(&mut self, tick: Option<u64>, f: impl FnOnce(&mut Owner<'_>) -> R) -> R {
            let library = self.library.clone();
            let mut load = move |path: &str| library.get(path).cloned();
            let mut owner = Owner {
                attributes: &mut self.attributes,
                effects: &mut self.effects,
                tags: &self.tags,
                load_effect: &mut load,
                prediction_tick: tick,
            };
            f(&mut owner)
        }
    }

    fn dash() -> Abilities {
        let mut abilities = Abilities::default();
        assert!(abilities.grant(
            "abilities/dash.ability.ron",
            AbilityDesc::parse(DASH).unwrap()
        ));
        abilities
    }

    const PATH: &str = "abilities/dash.ability.ron";

    #[test]
    fn activation_pays_its_cost_runs_its_tasks_and_ends() {
        let mut world = World::new();
        let mut abilities = dash();
        let id = world
            .with(None, |o| abilities.activate(PATH, o, false))
            .unwrap();
        assert_eq!(id, 1);
        assert_eq!(world.attributes.value("stamina"), Some(70.0), "the cost");
        assert_eq!(
            world.attributes.value("speed"),
            Some(10.0),
            "the haste task"
        );
        assert!(abilities.active_tags().has("State.Dashing"));
        assert!(world.effects.granted_tags().has("Cooldown.Dash"));
        let cues: Vec<String> = abilities
            .take_cues()
            .into_iter()
            .map(|c| c.key.cue)
            .collect();
        assert_eq!(cues, ["Cue.Dash.Start", "Cue.Dash.Trail"]);
        for _ in 0..14 {
            world.with(None, |o| abilities.advance(o, 1.0 / 60.0));
            world.effects.advance(&mut world.attributes, 1.0 / 60.0);
        }
        assert!(abilities.is_active(PATH), "a quarter second is 15 steps");
        world.with(None, |o| abilities.advance(o, 1.0 / 60.0));
        assert!(!abilities.is_active(PATH));
        assert!(!abilities.active_tags().has("State.Dashing"));
        assert_eq!(
            abilities.take_ended(),
            [Ended {
                ability: PATH.into(),
                serial: 1,
                completed: true
            }]
        );
        let cues: Vec<String> = abilities
            .take_cues()
            .into_iter()
            .map(|c| c.key.cue)
            .collect();
        assert_eq!(cues, ["Cue.Dash.End"]);
    }

    #[test]
    fn tags_cooldowns_and_costs_refuse_an_activation() {
        let mut world = World::new();
        let mut abilities = dash();
        world.tags = TagSet::new();
        assert_eq!(
            world.with(None, |o| abilities.activate(PATH, o, false)),
            Err(Blocked::MissingTags)
        );
        world.tags = TagSet::of(["Status.Grounded", "Status.Stunned"]);
        assert_eq!(
            world.with(None, |o| abilities.activate(PATH, o, false)),
            Err(Blocked::BlockedByTags)
        );
        world.tags = TagSet::of(["Status.Grounded"]);
        world
            .with(None, |o| abilities.activate(PATH, o, false))
            .unwrap();
        world.with(None, |o| abilities.advance(o, 0.5));
        assert!(!abilities.is_active(PATH));
        assert_eq!(
            world.with(None, |o| abilities.activate(PATH, o, false)),
            Err(Blocked::OnCooldown)
        );
        world.effects.advance(&mut world.attributes, 1.0);
        world
            .with(None, |o| abilities.activate(PATH, o, false))
            .unwrap();
        world.with(None, |o| abilities.advance(o, 0.5));
        world.effects.advance(&mut world.attributes, 1.0);
        world
            .with(None, |o| abilities.activate(PATH, o, false))
            .unwrap();
        world.with(None, |o| abilities.advance(o, 0.5));
        world.effects.advance(&mut world.attributes, 1.0);
        assert_eq!(world.attributes.value("stamina"), Some(10.0));
        assert_eq!(
            world.with(None, |o| abilities.activate(PATH, o, false)),
            Err(Blocked::CannotAfford("stamina".into()))
        );
        assert_eq!(
            world.with(None, |o| abilities.activate("nope", o, false)),
            Err(Blocked::NotGranted)
        );
    }

    #[test]
    fn events_external_tasks_commits_and_cancels() {
        let mut world = World::new();
        let mut abilities = Abilities::default();
        let throw = AbilityDesc::parse(
            r#"(tags: ["Ability.Throw"], cost: Some("effects/dash_cost.effect.ron"),
                tasks: [WaitEvent(event: "Event.Release", timeout: Some(2.0)), Commit, External("throw")],
                cues: [(cue: "Cue.Throw", on: Commit)])"#,
        )
        .unwrap();
        let block = AbilityDesc::parse(
            r#"(tags: ["Ability.Block"], cancels: ["Ability.Throw"], tasks: [Wait(1.0)])"#,
        )
        .unwrap();
        abilities.grant("throw", throw);
        abilities.grant("block", block);
        world
            .with(None, |o| abilities.activate("throw", o, false))
            .unwrap();
        assert_eq!(
            world.attributes.value("stamina"),
            Some(100.0),
            "not committed yet"
        );
        world.with(None, |o| abilities.send_event("Event.Other", o));
        world.with(None, |o| abilities.send_event("Event.Release", o));
        assert_eq!(world.attributes.value("stamina"), Some(70.0), "committed");
        assert_eq!(abilities.take_cues().len(), 1);
        assert_eq!(
            world.with(None, |o| abilities.finish_task("throw", true, o)),
            1
        );
        assert!(!abilities.is_active("throw"));
        assert!(abilities.take_ended()[0].completed);
        // A timeout fails it; a block cancels it.
        world
            .with(None, |o| abilities.activate("throw", o, false))
            .unwrap();
        world.with(None, |o| abilities.advance(o, 2.0));
        assert!(!abilities.take_ended()[0].completed);
        world
            .with(None, |o| abilities.activate("throw", o, false))
            .unwrap();
        world
            .with(None, |o| abilities.activate("block", o, false))
            .unwrap();
        assert!(!abilities.is_active("throw") && abilities.is_active("block"));
    }

    /// A rejected prediction leaves the owner as though it never activated: no instance, its
    /// serial given back, its cost, cooldown and task effects undone, its cues forgotten so
    /// the server's would play. A confirmed one is the server's, and the server's copy of its
    /// cue is skipped.
    #[test]
    fn a_rejected_prediction_rolls_back_and_a_confirmed_cue_plays_once() {
        let mut world = World::new();
        let mut abilities = dash();
        world
            .with(Some(7), |o| abilities.activate(PATH, o, true))
            .unwrap();
        assert_eq!(world.attributes.value("stamina"), Some(70.0));
        assert_eq!(abilities.predictions().len(), 1);
        assert_eq!(abilities.reject_predictions(), 1);
        world.effects.reject_predictions(&mut world.attributes);
        assert_eq!(world.attributes.value("stamina"), Some(100.0));
        assert_eq!(world.attributes.value("speed"), Some(5.0));
        assert!(!world.effects.granted_tags().has("Cooldown.Dash"));
        assert!(!abilities.is_active(PATH) && abilities.take_ended().is_empty());
        assert_eq!(abilities.activation_counts(), [(PATH.to_owned(), 0)]);
        assert_eq!(abilities.recent_cues().count(), 0);
        abilities.take_cues();

        // Predicted again and confirmed: the same serial as the server's, whose cues are
        // skipped.
        world
            .with(Some(9), |o| abilities.activate(PATH, o, true))
            .unwrap();
        let predicted: Vec<CueKey> = abilities.take_cues().into_iter().map(|c| c.key).collect();
        assert_eq!(abilities.confirm_through(9), 1);
        world.effects.confirm_through(9);
        assert!(!abilities.active()[0].predicted);
        let mut server = dash();
        World::new()
            .with(None, |o| server.activate(PATH, o, false))
            .unwrap();
        let sent: Vec<CueKey> = server.recent_cues().cloned().collect();
        assert_eq!(sent, predicted);
        assert_eq!(abilities.receive_cues(&sent), 0, "played once");
        assert_eq!(world.attributes.value("stamina"), Some(70.0));
    }

    #[test]
    fn a_superseded_prediction_is_kept_or_taken_back_by_the_servers_counts() {
        let mut world = World::new();
        let mut abilities = dash();
        world
            .with(Some(3), |o| abilities.activate(PATH, o, true))
            .unwrap();
        assert_eq!(abilities.supersede_through(3, &[(PATH.to_owned(), 1)]), 0);
        assert!(abilities.is_active(PATH) && !abilities.active()[0].predicted);
        world.with(None, |o| abilities.advance(o, 1.0));
        world.effects.advance(&mut world.attributes, 2.0);
        world
            .with(Some(20), |o| abilities.activate(PATH, o, true))
            .unwrap();
        assert_eq!(abilities.supersede_through(20, &[(PATH.to_owned(), 1)]), 1);
        assert!(!abilities.is_active(PATH));
        assert_eq!(abilities.activation_counts(), [(PATH.to_owned(), 1)]);
        // The server's cue for a serial played nowhere here plays.
        let key = CueKey::parse(&format!("{PATH}#2#Cue.Dash.Start")).unwrap();
        assert_eq!(key.serial, 2);
        assert_eq!(abilities.receive_cues(std::slice::from_ref(&key)), 1);
        assert_eq!(abilities.receive_cues(&[key]), 0);
    }

    #[test]
    fn the_servers_activations_play_their_cues_once() {
        let mut world = World::new();
        let mut client = dash();
        assert_eq!(
            client.receive_activations(&[(PATH.to_owned(), 4)]),
            0,
            "where it is"
        );
        world
            .with(Some(1), |o| client.activate(PATH, o, true))
            .unwrap();
        let predicted = client.take_cues();
        assert_eq!(predicted[0].key.serial, 5, "the server's next");
        // The server's fifth is the predicted one: its cue is not played again. Its sixth,
        // announced twice, plays once.
        assert_eq!(
            client.receive_activations(&[(PATH.to_owned(), 5)]),
            0,
            "predicted"
        );
        assert_eq!(client.receive_activations(&[(PATH.to_owned(), 6)]), 1);
        assert_eq!(client.receive_activations(&[(PATH.to_owned(), 6)]), 0);
        assert_eq!(client.take_cues()[0].key.serial, 6);
    }

    #[test]
    fn the_same_activations_give_the_same_hash() {
        let run = || {
            let mut world = World::new();
            let mut abilities = dash();
            let mut hashes = Vec::new();
            for step in 0..240 {
                if step % 50 == 0 {
                    let _ = world.with(None, |o| abilities.activate(PATH, o, false));
                }
                world.with(None, |o| abilities.advance(o, 1.0 / 60.0));
                world.effects.advance(&mut world.attributes, 1.0 / 60.0);
                hashes.push((abilities.hash(), world.attributes.hash()));
            }
            hashes
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn bad_abilities_are_named() {
        let error = AbilityDesc::parse(
            r#"(tags: ["Bad..Tag"], tasks: [Wait(-1.0), Commit, Commit, WaitEvent(event: "")])"#,
        )
        .unwrap_err();
        assert!(error.contains("`Bad..Tag` is not a tag"), "{error}");
        assert!(error.contains("a wait can't be negative"), "{error}");
        assert!(error.contains("commits once"), "{error}");
        assert!(error.contains("names no event"), "{error}");
        assert_eq!(
            CueKey::parse("a#b.ability.ron#3#Cue.X"),
            Some(CueKey {
                ability: "a#b.ability.ron".into(),
                serial: 3,
                cue: "Cue.X".into()
            })
        );
    }
}
