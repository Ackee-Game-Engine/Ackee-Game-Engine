//! Gameplay frameworks in a world (Phase 54): the components `ackee_gameplay`'s rules live in,
//! the libraries of effect and table assets, the fixed-step systems, and what gameplay asks.
//!
//! - `tags` sections become [`GameplayTags`]; an entity's tags are its own and those its
//!   effects grant.
//! - `attributes` sections become [`GameplayAttributes`], which also holds the effects on the
//!   entity; [`update_effects`] runs them down on the fixed step.
//! - `smart_object` sections become [`SmartObjectComponent`]; [`update_smart_objects`] frees
//!   the slots of users that have gone.
//! - `*.effect.ron` and `*.table.ron` assets load once into [`EffectLibrary`] and
//!   [`TableLibrary`]; the project's `tags.ron` into [`Tags`].
//!
//! Phase 87 adds:
//! - `abilities` sections become [`GameplayAbilities`] (`*.ability.ron` assets, loaded once
//!   into [`AbilityLibrary`]); [`update_abilities`] runs their tasks on the fixed step, and an
//!   entity's tags include those its running abilities give it.
//! - `camera_rig` sections ([`CameraRigDesc`]) and `pawn` sections ([`PawnDesc`]), which the
//!   engine's cameras and game rules run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::hierarchy::world_transform;
use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_gameplay::attributes::Attributes;
use ackee_gameplay::effects::{EffectDesc, Effects};
use ackee_gameplay::smart_objects::{SmartObject, SmartObjectDesc};
use ackee_gameplay::tables::{ColumnType, DataTable};
use ackee_gameplay::tags::{TagQuery, TagRegistry, TagSet};

pub use ackee_gameplay as rules;

/// An entity's own gameplay tags.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameplayTags(pub TagSet);

impl Component for GameplayTags {}

/// An entity's attributes and the effects on it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameplayAttributes {
    pub attributes: Attributes,
    pub effects: Effects,
}

impl Component for GameplayAttributes {}

/// An entity's abilities (Phase 87b): what it was granted and what runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameplayAbilities(pub ackee_gameplay::abilities::Abilities);

impl Component for GameplayAbilities {}

/// A `camera_rig` entity section (Phase 87c): a camera entity driven by a rig, following a
/// target entity.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraRigDesc {
    /// The rig written in the scene; or `asset`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<ackee_gameplay::cameras::RigDesc>,
    /// A `*.camera.ron` under the asset root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// The scene id of the entity it follows; none follows the pawn player 0 possesses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<u64>,
}

/// A `pawn` entity section (Phase 87d): the player who possesses the entity once the scene
/// is in.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PawnDesc {
    pub player: u32,
}

/// Which player possesses an entity (Phase 87d).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Possessed {
    pub player: u32,
}

impl Component for Possessed {}

/// An entity's smart object: its slots and who has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SmartObjectComponent(pub SmartObject);

impl Component for SmartObjectComponent {}

/// The project's declared tags, from `tags.ron` under the asset root. Without the file every
/// tag is allowed and none is checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tags(pub Option<TagRegistry>);

/// `*.effect.ron` files by path, loaded once.
#[derive(Debug, Clone, Default)]
pub struct EffectLibrary {
    root: PathBuf,
    loaded: BTreeMap<String, Result<EffectDesc, String>>,
}

impl EffectLibrary {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            loaded: BTreeMap::new(),
        }
    }

    /// The effect at `path` (under the asset root), loading it the first time. A file that
    /// will not load is remembered and logged once.
    pub fn get(&mut self, path: &str) -> Option<EffectDesc> {
        let root = self.root.clone();
        let entry = self.loaded.entry(path.to_owned()).or_insert_with(|| {
            let result = ackee_vfs::read_to_string(root.join(path))
                .map_err(|e| e.to_string())
                .and_then(|text| EffectDesc::parse(&text));
            if let Err(error) = &result {
                ackee_core::log::warn!(%path, %error, "an effect did not load");
            }
            result
        });
        entry.as_ref().ok().cloned()
    }
}

/// `*.ability.ron` files by path, loaded once (Phase 87b).
#[derive(Debug, Clone, Default)]
pub struct AbilityLibrary {
    root: PathBuf,
    loaded: BTreeMap<String, Result<ackee_gameplay::abilities::AbilityDesc, String>>,
}

impl AbilityLibrary {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            loaded: BTreeMap::new(),
        }
    }

    /// The ability at `path` (under the asset root), loading it the first time. One that will
    /// not load is remembered and logged once.
    pub fn get(&mut self, path: &str) -> Option<ackee_gameplay::abilities::AbilityDesc> {
        let root = self.root.clone();
        let entry = self.loaded.entry(path.to_owned()).or_insert_with(|| {
            let result = ackee_vfs::read_to_string(root.join(path))
                .map_err(|e| e.to_string())
                .and_then(|text| ackee_gameplay::abilities::AbilityDesc::parse(&text));
            if let Err(error) = &result {
                ackee_core::log::warn!(%path, %error, "an ability did not load");
            }
            result
        });
        entry.as_ref().ok().cloned()
    }
}

/// `*.table.ron` files by path, loaded and checked once.
#[derive(Debug, Clone, Default)]
pub struct TableLibrary {
    root: PathBuf,
    loaded: BTreeMap<String, Result<DataTable, String>>,
    /// Each table's `row_type` checked against its reflected struct, by path, once.
    row_types: BTreeMap<String, Result<(), String>>,
}

impl TableLibrary {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            loaded: BTreeMap::new(),
            row_types: BTreeMap::new(),
        }
    }

    pub fn get(&mut self, path: &str) -> Option<&DataTable> {
        let root = self.root.clone();
        self.loaded
            .entry(path.to_owned())
            .or_insert_with(|| {
                let result = ackee_vfs::read_to_string(root.join(path))
                    .map_err(|e| e.to_string())
                    .and_then(|text| DataTable::parse(&text));
                if let Err(error) = &result {
                    ackee_core::log::warn!(%path, %error, "a table did not load");
                }
                result
            })
            .as_ref()
            .ok()
    }
}

/// Puts the libraries and the tag registry into a world whose assets are at `root`.
pub fn install(world: &mut World, root: &Path) {
    let registry = match ackee_vfs::read_to_string(root.join(ackee_gameplay::tags::TAGS_FILE)) {
        Ok(text) => match TagRegistry::parse(&text) {
            Ok(registry) => Some(registry),
            Err(error) => {
                ackee_core::log::error!(%error, "the project's tags.ron does not load");
                None
            }
        },
        Err(_) => None,
    };
    world.insert_resource(Tags(registry));
    world.insert_resource(EffectLibrary::new(root));
    world.insert_resource(TableLibrary::new(root));
    world.insert_resource(AbilityLibrary::new(root));
}

/// Warns of tags the project does not declare.
fn check_tags<'a>(world: &World, tags: impl IntoIterator<Item = &'a str>, what: &str) {
    if let Some(Tags(Some(registry))) = world.resource::<Tags>() {
        for tag in registry.undeclared(tags) {
            ackee_core::log::warn!(%tag, %what, "a tag tags.ron does not declare");
        }
    }
}

/// The components a scene entity's sections ask for.
pub fn spawn_sections(world: &mut World, entity: Entity, desc: &crate::format::EntityDesc) {
    if let Some(tags) = &desc.tags {
        check_tags(world, tags.iter().map(String::as_str), "an entity's tags");
        let _ = world.insert(entity, GameplayTags(TagSet::of(tags.iter().cloned())));
    }
    if let Some(attributes) = &desc.attributes {
        let _ = world.insert(
            entity,
            GameplayAttributes {
                attributes: Attributes::new(attributes.clone()),
                effects: Effects::default(),
            },
        );
    }
    if let Some(object) = &desc.smart_object {
        check_tags(
            world,
            object
                .tags
                .iter()
                .chain(object.slots.iter().flat_map(|s| s.tags.iter()))
                .map(String::as_str),
            "a smart object",
        );
        let _ = world.insert(
            entity,
            SmartObjectComponent(SmartObject::new(object.clone())),
        );
    }
    if let Some(abilities) = &desc.abilities {
        if world.get::<GameplayAbilities>(entity).is_none() {
            let _ = world.insert(entity, GameplayAbilities::default());
        }
        for path in abilities {
            grant_ability(world, entity, path);
        }
    }
    if let Some(pawn) = &desc.pawn {
        let _ = world.insert(
            entity,
            Possessed {
                player: pawn.player,
            },
        );
    }
}

/// What a save writes of an entity's gameplay state: its own tags and its attributes' bases.
pub fn capture(world: &World, entity: Entity, desc: &mut crate::format::EntityDesc) {
    if let Some(tags) = world.get::<GameplayTags>(entity) {
        desc.tags = Some(tags.0.iter().map(str::to_owned).collect());
    }
    if let (Some(state), Some(attributes)) = (
        world.get::<GameplayAttributes>(entity),
        desc.attributes.as_mut(),
    ) {
        for (name, base) in state.attributes.bases() {
            if let Some(attribute) = attributes.get_mut(name) {
                attribute.base = *base;
            }
        }
    }
}

// ----- Tags ------------------------------------------------------------------------------------

/// Every tag an entity carries: its own and those its effects grant.
pub fn tags_of(world: &World, entity: Entity) -> TagSet {
    let mut tags = world
        .get::<GameplayTags>(entity)
        .map(|t| t.0.clone())
        .unwrap_or_default();
    if let Some(state) = world.get::<GameplayAttributes>(entity) {
        for tag in state.effects.granted_tags().iter() {
            tags.add(tag);
        }
    }
    if let Some(abilities) = world.get::<GameplayAbilities>(entity) {
        for tag in abilities.0.active_tags().iter() {
            tags.add(tag);
        }
    }
    tags
}

/// Whether an entity carries `query` or a tag under it.
pub fn has_tag(world: &World, entity: Entity, query: &str) -> bool {
    tags_of(world, entity).has(query)
}

/// Gives an entity a tag. Whether it was new.
pub fn add_tag(world: &mut World, entity: Entity, tag: &str) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    check_tags(world, [tag], "a tag added");
    if world.get::<GameplayTags>(entity).is_none() {
        let _ = world.insert(entity, GameplayTags::default());
    }
    world
        .get_mut::<GameplayTags>(entity)
        .is_some_and(|tags| tags.0.add(tag))
}

/// Takes a tag of its own away from an entity. Whether it had it.
pub fn remove_tag(world: &mut World, entity: Entity, tag: &str) -> bool {
    world
        .get_mut::<GameplayTags>(entity)
        .is_some_and(|tags| tags.0.remove(tag))
}

// ----- Attributes and effects --------------------------------------------------------------

pub fn attribute(world: &World, entity: Entity, name: &str) -> Option<f32> {
    world
        .get::<GameplayAttributes>(entity)?
        .attributes
        .value(name)
}

pub fn attribute_base(world: &World, entity: Entity, name: &str) -> Option<f32> {
    world
        .get::<GameplayAttributes>(entity)?
        .attributes
        .base(name)
}

pub fn set_attribute_base(world: &mut World, entity: Entity, name: &str, value: f32) -> bool {
    world
        .get_mut::<GameplayAttributes>(entity)
        .is_some_and(|state| state.attributes.set_base(name, value))
}

/// The fixed tick a client is predicting (Phase 54b): a networked client's session sets it
/// each tick and while it plays ticks again, so a predicted effect knows the tick it was made
/// at and the engine can settle it when the server's state for that tick arrives. Without it
/// a predicted effect waits for gameplay's own `settle_effect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PredictionTick(pub u64);

/// Applies the effect at `path` to an entity; its id. `predicted` marks a client's guess the
/// server confirms or rejects. `None` for an entity without attributes or an effect that will
/// not load.
pub fn apply_effect(world: &mut World, entity: Entity, path: &str, predicted: bool) -> Option<u64> {
    let desc = world.resource_mut::<EffectLibrary>()?.get(path)?;
    check_tags(
        world,
        desc.tags.iter().map(String::as_str),
        "an effect's tags",
    );
    let tick = world.resource::<PredictionTick>().map(|t| t.0);
    let state = world.get_mut::<GameplayAttributes>(entity)?;
    let GameplayAttributes {
        attributes,
        effects,
    } = state;
    Some(match (predicted, tick) {
        (true, Some(tick)) => effects.apply_predicted_at(attributes, path, &desc, tick),
        _ => effects.apply(attributes, path, &desc, predicted),
    })
}

pub fn remove_effect(world: &mut World, entity: Entity, id: u64) -> bool {
    world
        .get_mut::<GameplayAttributes>(entity)
        .is_some_and(|state| {
            let GameplayAttributes {
                attributes,
                effects,
            } = state;
            effects.remove(attributes, id)
        })
}

/// The server's word on a predicted effect: kept (`true`) or rolled back.
pub fn settle_effect(world: &mut World, entity: Entity, id: u64, accepted: bool) -> bool {
    world
        .get_mut::<GameplayAttributes>(entity)
        .is_some_and(|state| {
            let GameplayAttributes {
                attributes,
                effects,
            } = state;
            if accepted {
                effects.confirm(id);
                true
            } else {
                effects.reject(attributes, id)
            }
        })
}

/// Runs every entity's effects down by a fixed step, in entity order. A system.
pub fn update_effects(world: &mut World) {
    let Some(step) = world
        .resource::<ackee_core::FixedTime>()
        .map(ackee_core::FixedTime::step_secs)
    else {
        return;
    };
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &GameplayAttributes)>()
        .filter(|(_, s)| !s.effects.active().is_empty())
        .map(|(e, _)| e)
        .collect();
    entities.sort_by_key(|e| e.to_bits());
    for entity in entities {
        if let Some(state) = world.get_mut::<GameplayAttributes>(entity) {
            let GameplayAttributes {
                attributes,
                effects,
            } = state;
            effects.advance(attributes, step);
        }
    }
}

/// A hash of every entity's tags, attributes and abilities, in entity order: what the report
/// carries.
pub fn hash(world: &World) -> Option<u64> {
    let mut rows: Vec<(u64, u64)> = world
        .query_ref::<(Entity, &GameplayAttributes)>()
        .map(|(e, s)| (e.to_bits(), s.attributes.hash()))
        .collect();
    // Abilities (Phase 87b) only where an entity has some, so a world without them hashes as
    // it did before them.
    rows.extend(
        world
            .query_ref::<(Entity, &GameplayAbilities)>()
            .map(|(e, a)| (e.to_bits(), a.0.hash())),
    );
    let mut tagged: Vec<(u64, String)> = world
        .query_ref::<(Entity, &GameplayTags)>()
        .map(|(e, t)| (e.to_bits(), t.0.iter().collect::<Vec<_>>().join(",")))
        .collect();
    if rows.is_empty() && tagged.is_empty() {
        return None;
    }
    rows.sort();
    tagged.sort();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for (entity, h) in rows {
        eat(&entity.to_le_bytes());
        eat(&h.to_le_bytes());
    }
    for (entity, tags) in tagged {
        eat(&entity.to_le_bytes());
        eat(tags.as_bytes());
    }
    Some(hash)
}

// ----- Abilities (Phase 87b) -------------------------------------------------------------------

/// Grants an entity the ability at `path`, giving it [`GameplayAbilities`] if it has none.
/// Whether it was new; false too for an ability that does not load.
pub fn grant_ability(world: &mut World, entity: Entity, path: &str) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    let Some(desc) = world
        .resource_mut::<AbilityLibrary>()
        .and_then(|l| l.get(path))
    else {
        return false;
    };
    check_tags(
        world,
        desc.tags
            .iter()
            .chain(&desc.active_tags)
            .chain(&desc.blocked)
            .map(String::as_str),
        "an ability's tags",
    );
    if world.get::<GameplayAbilities>(entity).is_none() {
        let _ = world.insert(entity, GameplayAbilities::default());
    }
    world
        .get_mut::<GameplayAbilities>(entity)
        .is_some_and(|a| a.0.grant(path, desc))
}

/// Takes an ability away, ending it if it runs. Whether it was granted.
pub fn revoke_ability(world: &mut World, entity: Entity, path: &str) -> bool {
    world
        .get_mut::<GameplayAbilities>(entity)
        .is_some_and(|a| a.0.revoke(path))
}

/// Runs `f` with an entity's abilities and what they reach of it: its attributes and effects
/// (empty ones, for an entity without attributes), its own tags, the effect library and the
/// tick a client is predicting. `None` for an entity without abilities.
pub fn with_ability_owner<R>(
    world: &mut World,
    entity: Entity,
    f: impl FnOnce(
        &mut ackee_gameplay::abilities::Abilities,
        &mut ackee_gameplay::abilities::Owner<'_>,
    ) -> R,
) -> Option<R> {
    let mut abilities = std::mem::take(&mut world.get_mut::<GameplayAbilities>(entity)?.0);
    let tags = world
        .get::<GameplayTags>(entity)
        .map(|t| t.0.clone())
        .unwrap_or_default();
    let tick = world.resource::<PredictionTick>().map(|t| t.0);
    let mut library = world
        .remove_resource::<EffectLibrary>()
        .unwrap_or_else(|| EffectLibrary::new(Path::new("")));
    let had_attributes = world.get::<GameplayAttributes>(entity).is_some();
    let mut state = world
        .get_mut::<GameplayAttributes>(entity)
        .map(std::mem::take)
        .unwrap_or_default();
    let result = {
        let mut load = |path: &str| library.get(path);
        let mut owner = ackee_gameplay::abilities::Owner {
            attributes: &mut state.attributes,
            effects: &mut state.effects,
            tags: &tags,
            load_effect: &mut load,
            prediction_tick: tick,
        };
        f(&mut abilities, &mut owner)
    };
    world.insert_resource(library);
    if had_attributes && let Some(slot) = world.get_mut::<GameplayAttributes>(entity) {
        *slot = state;
    }
    if let Some(slot) = world.get_mut::<GameplayAbilities>(entity) {
        slot.0 = abilities;
    }
    Some(result)
}

/// Activates an entity's ability: its activation's id, or why not. `predicted` marks a
/// client's guess, settled as predicted effects are.
pub fn activate_ability(
    world: &mut World,
    entity: Entity,
    path: &str,
    predicted: bool,
) -> Result<u64, ackee_gameplay::abilities::Blocked> {
    with_ability_owner(world, entity, |abilities, owner| {
        abilities.activate(path, owner, predicted)
    })
    .unwrap_or(Err(ackee_gameplay::abilities::Blocked::NotGranted))
}

/// Whether an ability could activate now, and if not why.
pub fn can_activate_ability(
    world: &mut World,
    entity: Entity,
    path: &str,
) -> Result<(), ackee_gameplay::abilities::Blocked> {
    with_ability_owner(world, entity, |abilities, owner| {
        abilities.can_activate(path, owner)
    })
    .unwrap_or(Err(ackee_gameplay::abilities::Blocked::NotGranted))
}

/// Ends an entity's running ability, cancelled. Whether one ran.
pub fn cancel_ability(world: &mut World, entity: Entity, path: &str) -> bool {
    world
        .get_mut::<GameplayAbilities>(entity)
        .is_some_and(|a| a.0.cancel(path))
}

/// Whether an entity's ability is running.
pub fn ability_active(world: &World, entity: Entity, path: &str) -> bool {
    world
        .get::<GameplayAbilities>(entity)
        .is_some_and(|a| a.0.is_active(path))
}

/// Sends a gameplay event to an entity's abilities: those waiting for it go on at once.
/// Whether the entity has abilities.
pub fn send_ability_event(world: &mut World, entity: Entity, event: &str) -> bool {
    with_ability_owner(world, entity, |abilities, owner| {
        abilities.send_event(event, owner)
    })
    .is_some()
}

/// Finishes an external ability task by name. How many activations were on it.
pub fn finish_ability_task(
    world: &mut World,
    entity: Entity,
    name: &str,
    succeeded: bool,
) -> usize {
    with_ability_owner(world, entity, |abilities, owner| {
        abilities.finish_task(name, succeeded, owner)
    })
    .unwrap_or(0)
}

/// Runs every entity's abilities on by a fixed step, in entity order. A system, before the
/// effects run down.
pub fn update_abilities(world: &mut World) {
    let Some(step) = world
        .resource::<ackee_core::FixedTime>()
        .map(ackee_core::FixedTime::step_secs)
    else {
        return;
    };
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &GameplayAbilities)>()
        .filter(|(_, a)| !a.0.active().is_empty())
        .map(|(e, _)| e)
        .collect();
    entities.sort_by_key(|e| e.to_bits());
    for entity in entities {
        with_ability_owner(world, entity, |abilities, owner| {
            abilities.advance(owner, step)
        });
    }
}

// ----- Tables ----------------------------------------------------------------------------------

/// One cell of a table, by its path, row key and column.
pub fn table_cell(
    world: &mut World,
    path: &str,
    key: &str,
    column: &str,
) -> Option<ackee_gameplay::tables::Cell> {
    world
        .resource_mut::<TableLibrary>()?
        .get(path)?
        .get(key, column)
        .cloned()
}

/// The fields of a reflected struct by name, each with the column type that holds it: what
/// [`check_table_row_type`] checks a table against. The script host answers it from the
/// loaded modules.
pub type RowFields<'a> = &'a dyn Fn(&str) -> Option<Vec<(String, Option<ColumnType>)>>;

/// Checks a table's `row_type` against the reflected struct it names (Phase 54c), the first
/// time the table is read with modules to ask: the columns must be the struct's fields, of
/// their types. A mismatch is an error, logged once so the editor's Problems panel lists it;
/// the table is still read by its columns. `None` for a table that does not load, names no row
/// type, or names one no module has.
pub fn check_table_row_type(
    world: &mut World,
    path: &str,
    fields: RowFields<'_>,
) -> Option<Result<(), String>> {
    let library = world.resource_mut::<TableLibrary>()?;
    if let Some(done) = library.row_types.get(path) {
        return Some(done.clone());
    }
    let table = library.get(path)?;
    let row_type = table.row_type.clone()?;
    let result = table.check_row_type(&fields(&row_type)?);
    if let Err(error) = &result {
        ackee_core::log::error!(%path, %row_type, %error, "a table's columns do not match its row type");
    }
    library.row_types.insert(path.to_owned(), result.clone());
    Some(result)
}

/// A table's row keys, in order.
pub fn table_keys(world: &mut World, path: &str) -> Vec<String> {
    world
        .resource_mut::<TableLibrary>()
        .and_then(|library| library.get(path))
        .map(|table| table.rows.iter().map(|(k, _)| k.clone()).collect())
        .unwrap_or_default()
}

// ----- Smart objects ---------------------------------------------------------------------------

/// A slot an object offers: the object, the slot, and where its user stands.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundSlot {
    pub object: Entity,
    pub slot: usize,
    pub position: Vec3,
    /// Which way its user faces: degrees about +Y in the world.
    pub yaw: f32,
    pub distance: f32,
}

/// The free slots within `radius` of `near` whose tags (with their object's) match `query`,
/// nearest first (ties by entity, then slot).
pub fn find_slots(world: &World, query: &TagQuery, near: Vec3, radius: f32) -> Vec<FoundSlot> {
    let mut found = Vec::new();
    for (entity, object) in world.query_ref::<(Entity, &SmartObjectComponent)>() {
        let Some(t) = world_transform(world, entity) else {
            continue;
        };
        for slot in object.0.free_slots(query) {
            let desc = &object.0.desc.slots[slot];
            let position = t.translation + t.rotation * Vec3::from_array(desc.offset);
            let facing = t.rotation * Vec3::Z;
            let yaw = desc.yaw + facing.x.atan2(facing.z).to_degrees();
            let distance = position.distance(near);
            if distance <= radius {
                found.push(FoundSlot {
                    object: entity,
                    slot,
                    position,
                    yaw,
                    distance,
                });
            }
        }
    }
    found.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then(a.object.to_bits().cmp(&b.object.to_bits()))
            .then(a.slot.cmp(&b.slot))
    });
    found
}

pub fn claim_slot(world: &mut World, object: Entity, slot: usize, user: Entity) -> bool {
    world.is_alive(user)
        && world
            .get_mut::<SmartObjectComponent>(object)
            .is_some_and(|o| o.0.claim(slot, user.to_bits()))
}

pub fn release_slot(world: &mut World, object: Entity, slot: usize, user: Entity) -> bool {
    world
        .get_mut::<SmartObjectComponent>(object)
        .is_some_and(|o| o.0.release(slot, user.to_bits()))
}

/// Who has a slot.
pub fn slot_user(world: &World, object: Entity, slot: usize) -> Option<Entity> {
    world
        .get::<SmartObjectComponent>(object)?
        .0
        .user(slot)
        .map(Entity::from_bits)
}

/// Frees the slots of users that are gone. A system, on the fixed step.
pub fn update_smart_objects(world: &mut World) {
    let objects: Vec<Entity> = world
        .query_ref::<(Entity, &SmartObjectComponent)>()
        .map(|(e, _)| e)
        .collect();
    for entity in objects {
        let alive: Vec<u64> = world
            .get::<SmartObjectComponent>(entity)
            .map(|o| {
                (0..o.0.desc.slots.len())
                    .filter_map(|i| o.0.user(i))
                    .filter(|u| world.is_alive(Entity::from_bits(*u)))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(object) = world.get_mut::<SmartObjectComponent>(entity) {
            object.0.free_departed(|u| alive.contains(&u));
        }
    }
}

/// A smart object's description, for tools.
pub fn smart_object_desc(world: &World, entity: Entity) -> Option<SmartObjectDesc> {
    world
        .get::<SmartObjectComponent>(entity)
        .map(|o| o.0.desc.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claimed_slot_is_freed_when_its_user_despawns_in_a_world() {
        let mut world = World::new();
        let chair = world.spawn_bundle((
            crate::Transform::from_xyz(2.0, 0.0, 0.0),
            SmartObjectComponent(SmartObject::new(SmartObjectDesc {
                tags: vec!["Furniture.Chair".into()],
                slots: vec![Default::default()],
            })),
        ));
        let (a, b) = (world.spawn(), world.spawn());
        let query = TagQuery {
            all: vec!["Furniture".into()],
            ..Default::default()
        };
        assert_eq!(find_slots(&world, &query, Vec3::ZERO, 5.0).len(), 1);
        assert!(claim_slot(&mut world, chair, 0, a));
        assert!(
            !claim_slot(&mut world, chair, 0, b),
            "two agents never claim one slot"
        );
        assert!(find_slots(&world, &query, Vec3::ZERO, 5.0).is_empty());
        world.despawn(a);
        update_smart_objects(&mut world);
        assert_eq!(slot_user(&world, chair, 0), None);
        assert!(claim_slot(&mut world, chair, 0, b));
    }

    #[test]
    fn tags_survive_a_save() {
        let mut world = World::new();
        let entity = world.spawn();
        assert!(add_tag(&mut world, entity, "Status.Burning"));
        assert!(has_tag(&world, entity, "Status"));
        let mut desc = crate::format::EntityDesc::default();
        capture(&world, entity, &mut desc);
        let text = ron::to_string(&desc).unwrap();
        let back: crate::format::EntityDesc = ron::from_str(&text).unwrap();
        let mut again = World::new();
        let restored = again.spawn();
        spawn_sections(&mut again, restored, &back);
        assert!(has_tag(&again, restored, "Status.Burning"));
    }
}
