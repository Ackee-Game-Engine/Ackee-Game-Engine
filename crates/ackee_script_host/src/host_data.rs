//! The script host's data components, module resources and module systems (Phase 26).

use std::any::TypeId;
use std::sync::Arc;

use ackee_ecs::{
    Access, ComponentDescriptor, ComponentId, DynamicQuery, DynamicTerm, Entity, ExternalBody,
    ExternalSystem, ExternalSystems, TermAccess, World,
};
use ackee_reflect::{FieldDesc, PropertyValue};
use ackee_scene::{GlobalTransform, Parent, Transform};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::data::{DataDef, DataType, ResourceType, Value};
use crate::error::ScriptError;
use crate::systems::{ModuleSystem, SystemDef, SystemRuntime, Trigger, TriggerState, access_name};

/// An engine component a module may name as a query term or reach through a data handle, with
/// a C layout its SDKs mirror. The host knows `Transform`, `GlobalTransform` and `Parent`
/// itself; the engine adds its own with [`ScriptHost::add_engine_term`] (Phase 67a's
/// `CrowdAgent`).
#[derive(Debug, Clone, Copy)]
pub struct EngineTerm {
    /// The name a query term gives (`"Transform"`).
    pub name: &'static str,
    /// Whether a system or a behaviour may write it.
    pub writable: bool,
    /// Whether a command or a behaviour's insert may add it to an entity.
    pub insertable: bool,
    /// The size of one value, as its C struct has it.
    pub size: usize,
    /// Registers the component (when a system names it).
    pub register: fn(&mut World) -> ComponentId,
    /// Its id, if registered.
    pub lookup: fn(&World) -> Option<ComponentId>,
    /// Its fields, as `component_field` gives them (ABI 1.57).
    pub fields: &'static [EngineField],
}

/// One field of an [`EngineTerm`]'s C layout (ABI 1.57).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineField {
    pub name: &'static str,
    /// An `ACKEE_PROPERTY_*` constant.
    pub ty: u32,
    pub offset: u32,
}

impl EngineField {
    pub const fn new(name: &'static str, ty: u32, offset: usize) -> Self {
        Self {
            name,
            ty,
            offset: offset as u32,
        }
    }
}

const TRANSFORM_FIELDS: &[EngineField] = &[
    EngineField::new(
        "translation",
        ACKEE_PROPERTY_VEC3,
        std::mem::offset_of!(AckeeTransformData, translation),
    ),
    EngineField::new(
        "rotation",
        ACKEE_PROPERTY_QUAT,
        std::mem::offset_of!(AckeeTransformData, rotation),
    ),
    EngineField::new(
        "scale",
        ACKEE_PROPERTY_VEC3,
        std::mem::offset_of!(AckeeTransformData, scale),
    ),
];

const PARENT_FIELDS: &[EngineField] = &[EngineField::new("entity", ACKEE_PROPERTY_ENTITY, 0)];

/// The transforms a module reads as `AckeeTransformData`: offered only by a build that lays
/// the engine's `Transform` out that way ([`ackee_scene::TRANSFORM_HAS_C_LAYOUT`]).
const TRANSFORM_TERMS: [&str; 2] = ["Transform", "GlobalTransform"];

/// The engine terms the host knows itself.
pub(crate) fn builtin_engine_terms() -> Vec<EngineTerm> {
    let mut terms = Vec::new();
    if ackee_scene::TRANSFORM_HAS_C_LAYOUT {
        terms.push(EngineTerm {
            name: "Transform",
            writable: true,
            insertable: true,
            size: size_of::<Transform>(),
            register: |world| world.register_component::<Transform>(),
            lookup: |world| world.component_id::<Transform>(),
            fields: TRANSFORM_FIELDS,
        });
        terms.push(EngineTerm {
            name: "GlobalTransform",
            writable: false,
            insertable: false,
            size: size_of::<GlobalTransform>(),
            register: |world| world.register_component::<GlobalTransform>(),
            lookup: |world| world.component_id::<GlobalTransform>(),
            fields: TRANSFORM_FIELDS,
        });
    }
    terms.push(EngineTerm {
        name: "Parent",
        writable: false,
        insertable: false,
        size: size_of::<Parent>(),
        register: |world| world.register_component::<Parent>(),
        lookup: |world| world.component_id::<Parent>(),
        fields: PARENT_FIELDS,
    });
    terms
}

/// What a data handle names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handle {
    /// A data component, by index in `ScriptHost::data_types`.
    Data(usize),
    /// An engine component a query can name, and its index in `ScriptHost::engine_terms`.
    Engine(ComponentId, usize),
}

/// One module system as the editor, the profiler and the MCP server show it.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemSummary {
    /// `module.name`.
    pub label: String,
    /// `PreUpdate`, `FixedUpdate`, `Update` or `PostUpdate`.
    pub stage: &'static str,
    pub parallel: bool,
    pub main_thread: bool,
    pub commands: bool,
    pub predicted: bool,
    /// Each query's terms, as `access component`.
    pub queries: Vec<Vec<String>>,
    /// Resources, as `read name` or `write name`.
    pub resources: Vec<String>,
    /// What makes it run (ABI 1.58), as `event name`, `changed component`, `added component` or
    /// `removed component`; empty for a system that runs every time its stage does.
    pub trigger: String,
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// The last run's time, in milliseconds.
    pub last_ms: f64,
    /// Rows the last run was handed.
    pub last_rows: u64,
}

/// Every live data type's layout and defaults by component id, kept current by the host
/// ([`ScriptHost::publish_data_defaults`]). A requirement's inserter reads it when it runs, so a
/// requirement made before a hot reload inserts the new layout's defaults, and one whose type
/// has gone inserts nothing.
#[derive(Debug, Default)]
pub(crate) struct DataDefaults(
    std::collections::HashMap<ComponentId, (std::alloc::Layout, Vec<u8>)>,
);

/// Inserts data component `id` with its current defaults on `entity`, unless the entity has it,
/// the type is not live, or the world's layout for it is not the one its defaults were made for
/// (each logged but the first).
pub(crate) fn insert_current_defaults(world: &mut World, entity: Entity, id: ComponentId) {
    if world.has_by_id(entity, id) {
        return;
    }
    let Some((layout, defaults)) = world
        .resource::<DataDefaults>()
        .and_then(|d| d.0.get(&id))
        .cloned()
    else {
        ackee_core::log::warn!(target: "script", "a required data component's type is not loaded");
        return;
    };
    if world.component_descriptor(id).map(|d| d.layout()) != Some(layout) {
        ackee_core::log::warn!(target: "script", "a required data component's layout is out of date");
        return;
    }
    let value = Value::from_bytes(&defaults);
    let ptr = std::ptr::NonNull::new(value.as_ptr().cast_mut()).expect("never null");
    // SAFETY: the defaults are a valid value of the type's current layout (checked above);
    // plain data is copied in.
    if let Err(error) = unsafe { world.insert_by_ids(entity, &[(id, ptr)]) } {
        ackee_core::log::warn!(target: "script", %error, "a required data component could not be added");
    }
}

/// Unless ordered otherwise, a stage's module systems run after its behaviours; the schedule
/// applies it, since it knows whether the stage has them.
pub(crate) fn default_after(stage: u32) -> Vec<String> {
    match stage {
        ACKEE_STAGE_FIXED_UPDATE => vec!["scripts fixed".to_owned()],
        ACKEE_STAGE_UPDATE => vec!["scripts".to_owned()],
        _ => Vec::new(),
    }
}

pub(crate) fn stage_name(stage: usize) -> &'static str {
    match stage {
        0 => "PreUpdate",
        1 => "FixedUpdate",
        2 => "Update",
        _ => "PostUpdate",
    }
}

fn invalid(module: &str, reason: String) -> ScriptError {
    ScriptError::InvalidModule {
        path: std::path::PathBuf::from(module),
        reason,
    }
}

impl ScriptHost {
    // ----- Lookups ------------------------------------------------------------------------

    /// A live data type by qualified name.
    pub(crate) fn data_index(&self, qualified: &str) -> Option<usize> {
        self.data_by_name
            .get(qualified)
            .copied()
            .filter(|&i| self.data_types[i].live)
    }

    /// Resolves a data component's name as a module writes it: `module.Name`, `Name` in
    /// `module` (the caller's own), or a short name only one module uses.
    pub(crate) fn resolve_data(&self, name: &str, module: Option<&str>) -> Option<usize> {
        if let Some(i) = self.data_index(name) {
            return Some(i);
        }
        if !name.contains('.')
            && let Some(module) = module
            && let Some(i) = self.data_index(&format!("{module}.{name}"))
        {
            return Some(i);
        }
        let mut matches = self
            .data_types
            .iter()
            .enumerate()
            .filter(|(_, d)| d.live && d.qualified_name.rsplit('.').next() == Some(name));
        let first = matches.next()?.0;
        matches.next().is_none().then_some(first)
    }

    /// Resolves a module resource's name as [`ScriptHost::resolve_data`] does a component's.
    pub(crate) fn resolve_resource(&self, name: &str, module: Option<&str>) -> Option<usize> {
        let live = |i: usize| self.resource_types[i].live.then_some(i);
        if let Some(&i) = self.resource_by_name.get(name)
            && let Some(i) = live(i)
        {
            return Some(i);
        }
        if !name.contains('.')
            && let Some(module) = module
            && let Some(&i) = self.resource_by_name.get(&format!("{module}.{name}"))
            && let Some(i) = live(i)
        {
            return Some(i);
        }
        let mut matches = self
            .resource_types
            .iter()
            .enumerate()
            .filter(|(_, r)| r.live && r.qualified_name.rsplit('.').next() == Some(name));
        let first = matches.next()?.0;
        matches.next().is_none().then_some(first)
    }

    /// Adds an engine component modules may name as a query term (the engine's own, such as
    /// `CrowdAgent`). A name already known is replaced.
    pub fn add_engine_term(&mut self, term: EngineTerm) {
        self.engine_terms.retain(|t| t.name != term.name);
        self.engine_terms.push(term);
    }

    /// The engine term of this name.
    pub(crate) fn engine_term(&self, name: &str) -> Option<(usize, EngineTerm)> {
        let name = name.strip_prefix("engine.").unwrap_or(name);
        self.engine_terms
            .iter()
            .enumerate()
            .find(|(_, t)| t.name == name)
            .map(|(i, t)| (i, *t))
    }

    /// The `index`th engine term, in the order they were added.
    pub fn engine_term_at(&self, index: usize) -> Option<EngineTerm> {
        self.engine_terms.get(index).copied()
    }

    /// The engine term called `name`.
    pub fn engine_term_named(&self, name: &str) -> Option<EngineTerm> {
        self.engine_term(name).map(|(_, t)| t)
    }

    /// The names of the engine terms, in the order they were added.
    pub fn engine_term_names(&self) -> Vec<&'static str> {
        self.engine_terms.iter().map(|t| t.name).collect()
    }

    /// The handle (`ComponentId` index + 1) for a data component or an engine term.
    pub(crate) fn data_handle(&self, world: &World, name: &str) -> u32 {
        // A data component wins over an engine component of the same name (see
        // `resolve_system`); `engine.` always names the engine's.
        if !name.starts_with("engine.")
            && let Some(i) = self.resolve_data(name, None)
        {
            return self.data_types[i].component_id.index() + 1;
        }
        if let Some((_, term)) = self.engine_term(name) {
            return (term.lookup)(world).map_or(0, |id| id.index() + 1);
        }
        self.resolve_data(name, None)
            .map_or(0, |i| self.data_types[i].component_id.index() + 1)
    }

    /// What a handle names.
    pub(crate) fn handle(&self, world: &World, handle: u32) -> Option<Handle> {
        let index = handle.checked_sub(1)?;
        if let Some(i) = self
            .data_types
            .iter()
            .position(|d| d.live && d.component_id.index() == index)
        {
            return Some(Handle::Data(i));
        }
        self.engine_terms.iter().enumerate().find_map(|(i, term)| {
            (term.lookup)(world)
                .filter(|id| id.index() == index)
                .map(|id| Handle::Engine(id, i))
        })
    }

    /// The size of a value of a handle's component, and where its entities are.
    pub(crate) fn handle_value(&self, handle: Handle) -> (ComponentId, usize, Vec<usize>) {
        match handle {
            Handle::Data(i) => {
                let d = &self.data_types[i];
                (d.component_id, d.layout.size(), d.entity_offsets.clone())
            }
            // Each engine term's own size: a `Parent` is 8 bytes, not a `Transform`'s 48.
            Handle::Engine(id, i) => (id, self.engine_terms[i].size, Vec::new()),
        }
    }

    /// The qualified names of the live data components, sorted.
    pub fn data_type_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .data_types
            .iter()
            .filter(|d| d.live)
            .map(|d| d.qualified_name.clone())
            .collect();
        names.sort();
        names
    }

    /// Whether `type_name` (qualified) is a data component rather than a behaviour.
    pub fn is_data_type(&self, type_name: &str) -> bool {
        self.data_index(type_name).is_some()
    }

    /// The qualified names of the live module resources, sorted.
    pub fn resource_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .resource_types
            .iter()
            .filter(|r| r.live)
            .map(|r| r.qualified_name.clone())
            .collect();
        names.sort();
        names
    }

    /// A module resource's fields.
    pub fn resource_fields(&self, name: &str) -> Vec<FieldDesc> {
        self.resolve_resource(name, None)
            .map(|i| self.resource_types[i].fields.clone())
            .unwrap_or_default()
    }

    /// Whether a module resource is replicated as a whole.
    pub fn resource_replicated(&self, name: &str) -> bool {
        self.resolve_resource(name, None)
            .is_some_and(|i| self.resource_types[i].flags & ACKEE_DATA_REPLICATED != 0)
    }

    /// The module resource and field a persistent value's name names (Phase 87d):
    /// `Resource.field` or `module.Resource.field`.
    fn resource_field_named(&self, name: &str) -> Option<(String, FieldDesc)> {
        let (resource, field) = name.rsplit_once('.')?;
        let index = self.resolve_resource(resource, None)?;
        let record = &self.resource_types[index];
        let field = record.fields.iter().find(|f| f.name == field)?.clone();
        Some((record.qualified_name.clone(), field))
    }

    /// Whether a persistent value's name is a module resource's field.
    pub fn is_resource_field(&self, name: &str) -> bool {
        self.resource_field_named(name).is_some()
    }

    /// Sets the module resource field a persistent value's name names (Phase 87d): `None` when
    /// the name is no resource's field, else whether the value fit the field and was set.
    pub fn persist_to_resource(
        &self,
        world: &mut World,
        name: &str,
        value: &crate::PersistValue,
    ) -> Option<bool> {
        use ackee_scene::format::PropertyLiteral as L;
        let (resource, field) = self.resource_field_named(name)?;
        let literal = match value {
            crate::PersistValue::Bool(v) => L::Bool(*v),
            crate::PersistValue::Int(v) => L::Number(*v as f64),
            crate::PersistValue::Float(v) => L::Number(*v),
            crate::PersistValue::Text(v) => L::Text(v.clone()),
        };
        let Some(property) = literal.to_value(&field.ty) else {
            return Some(false);
        };
        Some(
            self.set_resource_property(world, &resource, &field.name, property)
                .is_ok(),
        )
    }

    /// The module resource field a persistent value's name names, as a persistent value:
    /// `None` when the name is no resource's field, `Some(None)` for a field no persistent
    /// value can hold (a vector).
    pub fn persisted_from_resource(
        &self,
        world: &World,
        name: &str,
    ) -> Option<Option<crate::PersistValue>> {
        use crate::PersistValue as P;
        let (resource, field) = self.resource_field_named(name)?;
        let value = self
            .resource_properties(world, &resource)
            .into_iter()
            .find(|(n, _)| *n == field.name)
            .map(|(_, v)| v);
        Some(value.and_then(|value| {
            Some(match value {
                PropertyValue::Bool(v) => P::Bool(v),
                PropertyValue::I32(v) | PropertyValue::Enum(v) => P::Int(i64::from(v)),
                PropertyValue::I64(v) => P::Int(v),
                PropertyValue::U32(v) => P::Int(i64::from(v)),
                PropertyValue::U64(v) => P::Int(i64::try_from(v).ok()?),
                PropertyValue::F32(v) => P::Float(f64::from(v)),
                PropertyValue::F64(v) => P::Float(v),
                _ => return None,
            })
        }))
    }

    /// Whether a module resource is kept across scene changes (`ACKEE_DATA_PERSISTENT`).
    pub fn resource_persistent(&self, name: &str) -> bool {
        self.resolve_resource(name, None)
            .is_some_and(|i| self.resource_types[i].flags & ACKEE_DATA_PERSISTENT != 0)
    }

    /// Puts module resources back to their defaults, as a scene change does: every one that is
    /// not persistent, or every one with `persistent_too`. Returns how many were reset.
    pub fn reset_resources(&self, world: &mut World, persistent_too: bool) -> usize {
        let mut reset = 0;
        for resource in self.resource_types.iter().filter(|r| r.live) {
            if !persistent_too && resource.flags & ACKEE_DATA_PERSISTENT != 0 {
                continue;
            }
            if let Some(ptr) = world.dynamic_resource_mut(resource.resource_id) {
                // SAFETY: the defaults are a whole value of the resource's layout.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        resource.defaults.as_ptr(),
                        ptr.as_ptr(),
                        resource.layout.size().min(resource.defaults.len()),
                    );
                }
                reset += 1;
            }
        }
        reset
    }

    /// Every field of a module resource with its value.
    pub fn resource_properties(&self, world: &World, name: &str) -> Vec<(String, PropertyValue)> {
        let Some(i) = self.resolve_resource(name, None) else {
            return Vec::new();
        };
        let resource = &self.resource_types[i];
        let Some(ptr) = world.dynamic_resource(resource.resource_id) else {
            return Vec::new();
        };
        resource
            .fields
            .iter()
            .map(|f| {
                // SAFETY: the resource's value is laid out as its fields (checked at load).
                let value = unsafe { ackee_reflect::read(&f.ty, ptr.as_ptr().add(f.offset)) };
                (f.name.clone(), value)
            })
            .collect()
    }

    /// Writes one field of a module resource.
    pub fn set_resource_property(
        &self,
        world: &mut World,
        name: &str,
        property: &str,
        value: PropertyValue,
    ) -> Result<(), ScriptError> {
        let i = self
            .resolve_resource(name, None)
            .ok_or_else(|| ScriptError::UnknownType(name.into()))?;
        let resource = &self.resource_types[i];
        let field = resource
            .fields
            .iter()
            .find(|f| f.name == property)
            .ok_or_else(|| ScriptError::UnknownProperty {
                type_name: name.into(),
                property: property.into(),
            })?;
        let ptr = world
            .dynamic_resource_mut(resource.resource_id)
            .ok_or_else(|| ScriptError::UnknownType(name.into()))?;
        // SAFETY: as above; plain data allocates nothing.
        unsafe { ackee_reflect::write(&field.ty, ptr.as_ptr().add(field.offset), &value) }.map_err(
            |error| ScriptError::PropertyValue {
                property: property.into(),
                message: error.to_string(),
            },
        )
    }

    /// A module resource's whole value as bytes, and its replacement: what saves and
    /// replication carry.
    pub fn resource_bytes(&self, world: &World, name: &str) -> Option<Vec<u8>> {
        let resource = &self.resource_types[self.resolve_resource(name, None)?];
        let ptr = world.dynamic_resource(resource.resource_id)?;
        // SAFETY: the value is `layout.size()` bytes.
        Some(unsafe { std::slice::from_raw_parts(ptr.as_ptr(), resource.layout.size()) }.to_vec())
    }

    /// Replaces a module resource's value with `bytes` (its exact size). Entity fields are
    /// taken as they are.
    pub fn set_resource_bytes(&self, world: &mut World, name: &str, bytes: &[u8]) -> bool {
        let Some(i) = self.resolve_resource(name, None) else {
            return false;
        };
        let resource = &self.resource_types[i];
        if bytes.len() != resource.layout.size() {
            return false;
        }
        let Some(ptr) = world.dynamic_resource_mut(resource.resource_id) else {
            return false;
        };
        // SAFETY: the value is exactly `bytes.len()` bytes of plain data.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.as_ptr(), bytes.len()) };
        true
    }

    /// The module systems, in the order the schedule is given them.
    pub fn systems(&self) -> Vec<SystemSummary> {
        self.systems
            .iter()
            .map(|s| SystemSummary {
                label: s.label.clone(),
                stage: stage_name(s.stage),
                parallel: s.flags & ACKEE_SYSTEM_PARALLEL != 0,
                main_thread: s.flags & ACKEE_SYSTEM_MAIN_THREAD != 0,
                commands: s.flags & ACKEE_SYSTEM_COMMANDS != 0,
                predicted: s.flags & ACKEE_SYSTEM_PREDICTED != 0,
                queries: s.query_text.clone(),
                resources: s.resource_text.clone(),
                trigger: s.trigger_text.clone(),
                before: s.before.clone(),
                after: s.after.clone(),
                last_ms: s
                    .runtime
                    .last_nanos
                    .load(std::sync::atomic::Ordering::Relaxed) as f64
                    / 1e6,
                last_rows: s
                    .runtime
                    .last_rows
                    .load(std::sync::atomic::Ordering::Relaxed),
            })
            .collect()
    }

    // ----- Registration -------------------------------------------------------------------

    /// Registers a module's data components: each straight into the ECS with its own layout and
    /// no destructor. A type that comes back after a reload dropped it keeps its old id.
    pub(crate) fn register_data(
        &mut self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        defs: &[DataDef],
        abi_minor: u32,
    ) -> Result<Vec<String>, ScriptError> {
        let mut added = Vec::new();
        for def in defs {
            let qualified = format!("{module_name}.{}", def.name);
            if self.data_index(&qualified).is_some() || self.type_by_name.contains_key(&qualified) {
                return Err(ScriptError::DuplicateType(qualified));
            }
            let component_id = match world.component_id_by_name(&qualified) {
                Some(id) => {
                    // A type returning: re-lay out its (empty) columns if its layout changed.
                    let same = world
                        .component_descriptor(id)
                        .is_some_and(|d| d.layout() == def.layout);
                    if !same {
                        let mut nothing = |_: *const u8, _: *mut u8| {};
                        // SAFETY: the type was removed from every entity when it went, so no
                        // value is migrated; plain data has no destructor.
                        unsafe { world.relayout_component(id, def.layout, None, &mut nothing) }
                            .map_err(ScriptError::Ecs)?;
                    }
                    id
                }
                None => {
                    // SAFETY: plain data, moved by copying bytes, with no destructor; the field
                    // rule keeps out anything that owns memory.
                    let descriptor = unsafe {
                        ComponentDescriptor::new_foreign(qualified.clone(), def.layout, None)
                    };
                    world
                        .register_component_descriptor(descriptor)
                        .map_err(ScriptError::Ecs)?
                }
            };
            let record = DataType {
                qualified_name: qualified.clone(),
                component_id,
                module: module_index,
                layout: def.layout,
                fields: def.fields.clone(),
                defaults: def.defaults.clone(),
                entity_offsets: crate::data::entity_offsets(&def.fields),
                abi_minor,
                live: true,
            };
            match self.data_by_name.get(&qualified) {
                Some(&i) => self.data_types[i] = record,
                None => {
                    self.data_by_name
                        .insert(qualified.clone(), self.data_types.len());
                    self.data_types.push(record);
                }
            }
            added.push(qualified);
        }
        Ok(added)
    }

    /// Registers a module's resources, each starting as its defaults unless the world already
    /// holds a value of the same layout under its name.
    pub(crate) fn register_resources(
        &mut self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        defs: &[DataDef],
    ) -> Result<(), ScriptError> {
        for def in defs {
            let qualified = format!("{module_name}.{}", def.name);
            if self.resolve_resource(&qualified, None).is_some() {
                return Err(ScriptError::DuplicateType(qualified));
            }
            let keep = world
                .dynamic_resource_id(&qualified)
                .and_then(|id| world.dynamic_resource_layout(id))
                .is_some_and(|layout| layout == def.layout);
            let resource_id = match (keep, world.dynamic_resource_id(&qualified)) {
                (true, Some(id)) => id,
                _ => {
                    let value = Value::from_bytes(&def.defaults);
                    if let Some(id) = world.dynamic_resource_id(&qualified) {
                        world.remove_dynamic_resource(id);
                    }
                    // SAFETY: the defaults are a valid value of the layout; plain data.
                    unsafe {
                        world.insert_dynamic_resource(&qualified, def.layout, value.as_ptr(), None)
                    }
                    .map_err(ScriptError::Ecs)?
                }
            };
            let record = ResourceType {
                qualified_name: qualified.clone(),
                resource_id,
                module: module_index,
                layout: def.layout,
                fields: def.fields.clone(),
                defaults: def.defaults.clone(),
                flags: def.flags,
                live: true,
            };
            match self.resource_by_name.get(&qualified) {
                Some(&i) => self.resource_types[i] = record,
                None => {
                    self.resource_by_name
                        .insert(qualified, self.resource_types.len());
                    self.resource_types.push(record);
                }
            }
        }
        Ok(())
    }

    /// Resolves and registers a module's systems, then hands every module system to the
    /// schedule. Refused, naming the system, for a term or a resource nothing has, an ordering
    /// that names nothing, or a parallel system that writes outside its first query.
    pub(crate) fn register_systems(
        &mut self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        defs: &[SystemDef],
        abi_minor: u32,
    ) -> Result<(), ScriptError> {
        let mut resolved = Vec::with_capacity(defs.len());
        for def in defs {
            resolved.push(self.resolve_system(
                world,
                module_index,
                module_name,
                def,
                defs,
                abi_minor,
            )?);
        }
        self.systems.extend(resolved);
        self.publish_systems(world);
        Ok(())
    }

    /// The component a module's query term or trigger names, and whether systems may write it; or
    /// why there is none, to follow "names `X`, ".
    fn resolve_term(
        &self,
        world: &mut World,
        module_name: &str,
        name: &str,
    ) -> Result<(ComponentId, bool), &'static str> {
        // A module's own data component wins over an engine component of the same name
        // (ABI 1.57 added engine terms a module may already use as names); `engine.` always
        // names the engine's.
        let own = !name.contains('.')
            && self
                .resolve_data(&format!("{module_name}.{name}"), None)
                .is_some();
        let engine_term = (!own).then(|| self.engine_term(name)).flatten();
        if let Some((_, term)) = engine_term {
            return Ok(((term.register)(world), term.writable));
        }
        if !ackee_scene::TRANSFORM_HAS_C_LAYOUT && TRANSFORM_TERMS.contains(&name) {
            return Err(
                "which this build of the engine keeps in another layout than the one modules \
                 read (a deterministic or wasm32 build), so a system cannot be given it",
            );
        }
        self.resolve_data(name, Some(module_name))
            .map(|index| (self.data_types[index].component_id, true))
            .ok_or("which is no data component")
    }

    /// The component `name` is, as [`ScriptHost::resolve_term`] finds it, or the behaviour.
    pub(crate) fn resolve_component(
        &self,
        world: &mut World,
        module_name: &str,
        name: &str,
    ) -> Result<ComponentId, &'static str> {
        self.resolve_term(world, module_name, name)
            .map(|(id, _)| id)
            .or_else(|why| {
                self.component_id(&format!("{module_name}.{name}"))
                    .or_else(|| self.component_id(&self.resolve_type(name).ok()?))
                    .ok_or(why)
            })
    }

    /// What makes a system run (ABI 1.58), its text for the editor, and the query's access it
    /// needs. Events and removals are logged from here on.
    pub(crate) fn resolve_trigger(
        &self,
        world: &mut World,
        module_name: &str,
        (kind, subject): &(u32, String),
    ) -> Result<(Trigger, String), String> {
        let rows = |id, access| {
            DynamicQuery::new(vec![DynamicTerm::new(id, access)])
                .map(|query| Trigger::Rows(Box::new(query)))
                .map_err(|e| e.to_string())
        };
        // A behaviour comes and goes as data does, but its fields' writes are not tracked.
        let component = |world: &mut World| {
            self.resolve_component(world, module_name, subject)
                .map_err(|why| format!("its trigger names `{subject}`, {why}"))
        };
        Ok(match *kind {
            ACKEE_TRIGGER_ON_EVENT => {
                world.log_events(subject);
                (Trigger::Event(subject.clone()), format!("event {subject}"))
            }
            ACKEE_TRIGGER_ON_CHANGED => {
                let (id, _) = self
                    .resolve_term(world, module_name, subject)
                    .map_err(|why| format!("its trigger names `{subject}`, {why}"))?;
                (rows(id, TermAccess::Changed)?, format!("changed {subject}"))
            }
            ACKEE_TRIGGER_ON_ADDED => {
                let id = component(world)?;
                (rows(id, TermAccess::Added)?, format!("added {subject}"))
            }
            ACKEE_TRIGGER_ON_REMOVED => {
                let id = component(world)?;
                world.log_removals(id);
                (Trigger::Removed(id), format!("removed {subject}"))
            }
            _ => (Trigger::EveryRun, String::new()),
        })
    }

    fn resolve_system(
        &self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        def: &SystemDef,
        siblings: &[SystemDef],
        abi_minor: u32,
    ) -> Result<ModuleSystem, ScriptError> {
        let label = format!("{module_name}.{}", def.name);
        let fail = |reason: String| invalid(module_name, format!("system `{label}`: {reason}"));
        let parallel = def.flags & ACKEE_SYSTEM_PARALLEL != 0;
        let main_thread = def.flags & ACKEE_SYSTEM_MAIN_THREAD != 0;
        if parallel && main_thread {
            return Err(fail(
                "a system cannot be both parallel and main-thread".into(),
            ));
        }
        if def.flags & ACKEE_SYSTEM_PREDICTED != 0 && def.stage != ACKEE_STAGE_FIXED_UPDATE {
            return Err(fail("only a fixed-update system can be predicted".into()));
        }
        if def.flags & ACKEE_SYSTEM_PREDICTED != 0 && def.trigger.0 != ACKEE_TRIGGER_EVERY_RUN {
            return Err(fail(
                "a predicted system runs again for past ticks, whose events and changes are gone, \
                 so it cannot have a trigger"
                    .into(),
            ));
        }
        let mut access = Access::default();
        let mut queries = Vec::with_capacity(def.queries.len());
        let mut query_text = Vec::new();
        for (q, terms) in def.queries.iter().enumerate() {
            let mut dynamic = Vec::with_capacity(terms.len());
            let mut text = Vec::new();
            for (name, term_access) in terms {
                let (id, writable) = self
                    .resolve_term(world, module_name, name)
                    .map_err(|why| fail(format!("query {q} names `{name}`, {why}")))?;
                let term = match *term_access {
                    ACKEE_TERM_READ => TermAccess::Read,
                    ACKEE_TERM_WRITE => TermAccess::Write,
                    ACKEE_TERM_WRITE_MARKED => TermAccess::WriteMarked,
                    ACKEE_TERM_WITH => TermAccess::With,
                    ACKEE_TERM_WITHOUT => TermAccess::Without,
                    ACKEE_TERM_ADDED => TermAccess::Added,
                    _ => TermAccess::Changed,
                };
                if term.writes() && !writable {
                    return Err(fail(format!(
                        "query {q} writes `{name}`, which is read only"
                    )));
                }
                if term.writes() && parallel && q > 0 {
                    return Err(fail(format!(
                        "a parallel system may write only through its first query; query {q} writes `{name}`"
                    )));
                }
                dynamic.push(DynamicTerm::new(id, term));
                text.push(format!("{} {name}", access_name(*term_access)));
            }
            let query = DynamicQuery::new(dynamic).map_err(|e| fail(format!("query {q}: {e}")))?;
            access.extend(query.access());
            queries.push(query);
            query_text.push(text);
        }
        // Queries of one system may not alias each other's writes either.
        for (i, a) in queries.iter().enumerate() {
            for b in &queries[i + 1..] {
                let overlap = a.access().writes().any(|w| {
                    b.access()
                        .reads()
                        .chain(b.access().writes())
                        .any(|r| r == w)
                }) || b
                    .access()
                    .writes()
                    .any(|w| a.access().reads().any(|r| r == w));
                if overlap {
                    return Err(fail(
                        "two of its queries reach the same component and one writes it".into(),
                    ));
                }
            }
        }
        let mut resources = Vec::with_capacity(def.resources.len());
        let mut resource_text = Vec::new();
        for (name, write) in &def.resources {
            let index = self
                .resolve_resource(name, Some(module_name))
                .ok_or_else(|| {
                    fail(format!(
                        "it names the resource `{name}`, which nothing declares"
                    ))
                })?;
            if *write && parallel {
                return Err(fail(format!(
                    "a parallel system's pieces run at once, so it may not write the resource `{name}`"
                )));
            }
            let id = self.resource_types[index].resource_id;
            match write {
                true => access.dynamic_resource_write(id),
                false => access.dynamic_resource_read(id),
            }
            resources.push((id, *write));
            resource_text.push(format!(
                "{} {}",
                if *write { "write" } else { "read" },
                self.resource_types[index].qualified_name
            ));
        }
        if def.flags & ACKEE_SYSTEM_COMMANDS != 0 {
            access.set_commands();
        }
        let (trigger, trigger_text) = self
            .resolve_trigger(world, module_name, &def.trigger)
            .map_err(&fail)?;
        if let Trigger::Rows(query) = &trigger {
            access.extend(query.access());
        }
        // What every system body reads to run: the host's type records and the time.
        access.resource_read(TypeId::of::<ScriptHost>());
        access.resource_read(TypeId::of::<ackee_core::Time>());
        access.resource_read(TypeId::of::<ackee_core::FixedTime>());

        let stage = def.stage as usize;
        let known: Vec<String> = world
            .resource::<ExternalSystems>()
            .map(|e| e.labels(stage).to_vec())
            .unwrap_or_default();
        let resolve_label = |name: &str| -> Result<String, ScriptError> {
            if known.iter().any(|k| k == name) {
                return Ok(name.to_owned());
            }
            if let Some(sibling) = siblings.iter().find(|s| s.name == name) {
                if sibling.stage != def.stage {
                    return Err(fail(format!(
                        "it orders itself against `{name}`, which runs in another stage"
                    )));
                }
                return Ok(format!("{module_name}.{name}"));
            }
            if let Some(other) = self.systems.iter().find(|s| s.label == name) {
                if other.stage != stage {
                    return Err(fail(format!(
                        "it orders itself against `{name}`, which runs in another stage"
                    )));
                }
                return Ok(name.to_owned());
            }
            if let Some(own) = name.strip_prefix(&format!("{module_name}."))
                && siblings
                    .iter()
                    .any(|s| s.name == own && s.stage == def.stage)
            {
                return Ok(name.to_owned());
            }
            // Before the schedule has said what it has (a host without an app), an engine
            // label cannot be checked; the schedule warns about one it lacks.
            if known.is_empty()
                && world
                    .resource::<ExternalSystems>()
                    .is_none_or(|e| !e.knows_labels())
            {
                return Ok(name.to_owned());
            }
            Err(fail(format!(
                "it orders itself against `{name}`, which is no system in {}",
                stage_name(stage)
            )))
        };
        let before = def
            .before
            .iter()
            .map(|n| resolve_label(n))
            .collect::<Result<Vec<_>, _>>()?;
        let after = def
            .after
            .iter()
            .map(|n| resolve_label(n))
            .collect::<Result<Vec<_>, _>>()?;
        // Only one of the engine's own systems can be replaced (ADR 0156), in its own stage,
        // and by one system at a time.
        let replaces = match &def.replaces {
            None => None,
            Some(target) => {
                let engine_knows = world
                    .resource::<ExternalSystems>()
                    .is_some_and(|e| e.knows_labels());
                if engine_knows && !known.iter().any(|k| k == target) {
                    let elsewhere = (0..4).filter(|&other| other != stage).find(|&other| {
                        world
                            .resource::<ExternalSystems>()
                            .is_some_and(|e| e.labels(other).iter().any(|k| k == target))
                    });
                    return Err(fail(match elsewhere {
                        Some(other) => format!(
                            "it replaces `{target}`, which runs in {}, not {}",
                            stage_name(other),
                            stage_name(stage)
                        ),
                        None => format!(
                            "it replaces `{target}`, which is none of the engine's systems in {}",
                            stage_name(stage)
                        ),
                    }));
                }
                if let Some(twin) = siblings
                    .iter()
                    .find(|s| s.name != def.name && s.replaces.as_ref() == Some(target))
                {
                    return Err(fail(format!(
                        "it replaces `{target}`, which `{module_name}.{}` replaces too",
                        twin.name
                    )));
                }
                if let Some(other) = self
                    .systems
                    .iter()
                    .find(|s| s.replaces.as_deref() == Some(target.as_str()))
                {
                    return Err(fail(format!(
                        "it replaces `{target}`, which `{}` already replaces",
                        other.label
                    )));
                }
                Some(target.clone())
            }
        };
        let mut names: Vec<String> = query_text.iter().flatten().cloned().collect();
        names.extend(resource_text.iter().cloned());
        if parallel {
            names.push("parallel".into());
        }
        if !trigger_text.is_empty() {
            names.push(format!("on {trigger_text}"));
        }
        let runtime = Arc::new(SystemRuntime::new(
            label.clone(),
            def,
            queries,
            TriggerState::new(trigger, world.event_cursor()),
            resources,
            abi_minor,
        ));
        Ok(ModuleSystem {
            label,
            module: module_index,
            stage,
            flags: def.flags,
            before,
            after,
            replaces,
            default_after: default_after(def.stage),
            access,
            names,
            runtime,
            query_text,
            resource_text,
            trigger_text,
        })
    }

    /// Hands every live module system and the scene's data rules that fit what is loaded to the
    /// schedule, through the world's [`ExternalSystems`].
    pub(crate) fn publish_systems(&mut self, world: &mut World) {
        let rules = self.data_rule_systems(world);
        let systems = self
            .systems
            .iter()
            .map(|s| {
                let runtime = s.runtime.clone();
                let body = if s.flags & ACKEE_SYSTEM_MAIN_THREAD != 0 {
                    ExternalBody::Exclusive(Arc::new(move |world: &mut World| {
                        if world.resource::<ScriptHost>().is_some() {
                            world.resource_scope::<ScriptHost, _>(|world, host| {
                                runtime.run_exclusive(host, world);
                            });
                        }
                    }))
                } else {
                    ExternalBody::Parallel(Arc::new(
                        move |view: &mut ackee_ecs::SystemWorld<'_>| {
                            runtime.run_view(view);
                        },
                    ))
                };
                ExternalSystem {
                    label: s.label.clone(),
                    stage: s.stage,
                    before: s.before.clone(),
                    after: s.after.clone(),
                    default_after: s.default_after.clone(),
                    replaces: s.replaces.clone(),
                    access: s.access.clone(),
                    names: s.names.clone(),
                    body,
                }
            })
            .chain(rules)
            .collect();
        if world.resource::<ExternalSystems>().is_none() {
            world.insert_resource(ExternalSystems::default());
        }
        if let Some(external) = world.resource_mut::<ExternalSystems>() {
            external.set(systems);
        }
    }

    /// Runs the fixed-update systems flagged `predicted`, in their order, over `entities` only:
    /// a networked client re-simulating the entities it predicts, after their behaviours'
    /// `on_fixed_tick` ([`ScriptHost::fixed_update_entities`]). Systems not flagged do not
    /// re-run. Each one's commands are applied before the next runs.
    pub fn fixed_update_systems_entities(
        &mut self,
        world: &mut World,
        entities: &std::collections::HashSet<Entity>,
    ) {
        // Each one's label, `before`, `after` and body.
        type Predicted = (String, Vec<String>, Vec<String>, Arc<SystemRuntime>);
        let predicted: Vec<Predicted> = self
            .systems
            .iter()
            .filter(|s| s.stage == 1 && s.flags & ACKEE_SYSTEM_PREDICTED != 0)
            .map(|s| {
                (
                    s.label.clone(),
                    s.before.clone(),
                    s.after.clone(),
                    s.runtime.clone(),
                )
            })
            .collect();
        // Their order among themselves, as the schedule would put them.
        let mut order: Vec<usize> = Vec::new();
        let mut placed = vec![false; predicted.len()];
        while order.len() < predicted.len() {
            let before = order.len();
            for i in 0..predicted.len() {
                if placed[i] {
                    continue;
                }
                let blocked = (0..predicted.len()).any(|j| {
                    !placed[j]
                        && j != i
                        && (predicted[i].2.contains(&predicted[j].0)
                            || predicted[j].1.contains(&predicted[i].0))
                });
                if !blocked {
                    placed[i] = true;
                    order.push(i);
                }
            }
            if order.len() == before {
                // A cycle the schedule would have refused: keep the rest in name order.
                order.extend((0..predicted.len()).filter(|&i| !placed[i]));
                break;
            }
        }
        for i in order {
            predicted[i]
                .3
                .run_exclusive_over(self, world, Some(entities));
            world.apply_commands();
        }
    }

    /// Ends a module's systems: their bodies stop calling into it before its code goes.
    pub(crate) fn end_systems(&mut self, world: &mut World, module_index: usize) {
        for system in &self.systems {
            if system.module == module_index {
                system
                    .runtime
                    .alive
                    .store(false, std::sync::atomic::Ordering::Release);
            }
        }
        self.systems.retain(|s| s.module != module_index);
        self.publish_systems(world);
    }

    /// Takes a module's data components off every entity and its resources out of the world,
    /// and forgets them; their component ids stay for their return.
    pub(crate) fn retire_data(&mut self, world: &mut World, module_index: usize) {
        for data in &mut self.data_types {
            if data.module == module_index && data.live {
                for entity in world.entities_with(data.component_id) {
                    world.remove_by_id(entity, data.component_id);
                }
                data.live = false;
            }
        }
        for resource in &mut self.resource_types {
            if resource.module == module_index && resource.live {
                world.remove_dynamic_resource(resource.resource_id);
                resource.live = false;
            }
        }
    }

    /// Publishes every live data type's defaults as [`DataDefaults`], for requirements to
    /// insert from; called whenever a type is registered, re-laid out or retired.
    pub(crate) fn publish_data_defaults(&self, world: &mut World) {
        let defaults = DataDefaults(
            self.data_types
                .iter()
                .filter(|d| d.live)
                .map(|d| (d.component_id, (d.layout, d.defaults.clone())))
                .collect(),
        );
        world.insert_resource(defaults);
    }

    /// Inserts a data component with its defaults (what `add_script` does for a data type).
    pub(crate) fn insert_data_default(
        &self,
        world: &mut World,
        entity: Entity,
        index: usize,
    ) -> Result<(), ScriptError> {
        let data = &self.data_types[index];
        if world.has_by_id(entity, data.component_id) {
            return Ok(());
        }
        let value = Value::from_bytes(&data.defaults);
        let ptr = std::ptr::NonNull::new(value.as_ptr().cast_mut()).expect("never null");
        // SAFETY: the defaults are a valid value of the type; plain data is copied in.
        unsafe { world.insert_by_ids(entity, &[(data.component_id, ptr)]) }
            .map_err(ScriptError::Ecs)
    }

    /// The location of a data component's field on an entity.
    pub(crate) fn data_field(
        &self,
        world: &World,
        entity: Entity,
        index: usize,
        property: &str,
    ) -> Option<(*mut u8, &FieldDesc)> {
        let data = &self.data_types[index];
        let field = data.fields.iter().find(|f| f.name == property)?;
        let ptr = world.get_by_id(entity, data.component_id)?;
        Some((ptr.as_ptr(), field))
    }

    /// Migrates a module's data components and resources to a reloaded definition: a type
    /// whose layout changed is re-laid out by field name and type through the ECS, one that
    /// went is taken off its entities, a new one registered. Returns what it did.
    pub(crate) fn reload_data(
        &mut self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        def: &crate::module::ModuleDef,
        report: &mut crate::ReloadReport,
    ) -> Result<(), ScriptError> {
        let (data, resources, abi_minor) = (&def.data[..], &def.resources[..], def.abi_minor);
        // Data components.
        let old: Vec<usize> = (0..self.data_types.len())
            .filter(|&i| self.data_types[i].module == module_index && self.data_types[i].live)
            .collect();
        for i in old {
            let qualified = self.data_types[i].qualified_name.clone();
            let short = qualified
                .strip_prefix(&format!("{module_name}."))
                .unwrap_or(&qualified)
                .to_owned();
            match data.iter().find(|d| d.name == short) {
                Some(def) => {
                    let old_type = self.data_types[i].clone();
                    if old_type.layout != def.layout || old_type.fields != def.fields {
                        let mut kept = Vec::new();
                        let mut added = Vec::new();
                        let mut dropped = Vec::new();
                        let mut migrate = |from: *const u8, to: *mut u8| {
                            // SAFETY: `from` is a live old value, `to` room for a new one.
                            let m = unsafe {
                                crate::data::migrate(
                                    &old_type.fields,
                                    from,
                                    &def.fields,
                                    &def.defaults,
                                    to,
                                )
                            };
                            if kept.is_empty() && added.is_empty() && dropped.is_empty() {
                                kept = m.kept;
                                added = [m.added, m.retyped].concat();
                                dropped = m.dropped;
                            }
                        };
                        // SAFETY: `migrate` writes a whole new value from each old one; plain
                        // data has no destructor.
                        let moved = unsafe {
                            world.relayout_component(
                                old_type.component_id,
                                def.layout,
                                None,
                                &mut migrate,
                            )
                        }
                        .map_err(ScriptError::Ecs)?;
                        if added.is_empty() && dropped.is_empty() {
                            let m = crate::data::field_changes(&old_type.fields, &def.fields);
                            added = m.0;
                            dropped = m.1;
                        }
                        ackee_core::log::info!(
                            target: "script",
                            data = %qualified,
                            values = moved,
                            added = ?added,
                            dropped = ?dropped,
                            "a data component's layout changed; its values were migrated by field name"
                        );
                        report.data_migrated += moved;
                        report
                            .fields_added
                            .extend(added.into_iter().map(|f| format!("{qualified}.{f}")));
                        report
                            .fields_dropped
                            .extend(dropped.into_iter().map(|f| format!("{qualified}.{f}")));
                    }
                    let record = &mut self.data_types[i];
                    record.layout = def.layout;
                    record.fields = def.fields.clone();
                    record.defaults = def.defaults.clone();
                    record.entity_offsets = crate::data::entity_offsets(&def.fields);
                    record.abi_minor = abi_minor;
                }
                None => {
                    let id = self.data_types[i].component_id;
                    let entities = world.entities_with(id);
                    ackee_core::log::warn!(
                        target: "script",
                        data = %qualified,
                        entities = entities.len(),
                        "a data component went with a reload; it was taken off its entities"
                    );
                    for entity in entities {
                        world.remove_by_id(entity, id);
                    }
                    self.data_types[i].live = false;
                    report.types_removed.push(qualified);
                }
            }
        }
        let new: Vec<DataDef> = data
            .iter()
            .filter(|d| {
                self.data_index(&format!("{module_name}.{}", d.name))
                    .is_none()
            })
            .cloned()
            .collect();
        report.types_added.extend(self.register_data(
            world,
            module_index,
            module_name,
            &new,
            abi_minor,
        )?);

        // Resources.
        let old: Vec<usize> = (0..self.resource_types.len())
            .filter(|&i| {
                self.resource_types[i].module == module_index && self.resource_types[i].live
            })
            .collect();
        for i in old {
            let qualified = self.resource_types[i].qualified_name.clone();
            let short = qualified
                .strip_prefix(&format!("{module_name}."))
                .unwrap_or(&qualified)
                .to_owned();
            match resources.iter().find(|d| d.name == short) {
                Some(def) => {
                    let old_type = self.resource_types[i].clone();
                    if old_type.layout != def.layout || old_type.fields != def.fields {
                        let mut migrate = |from: *const u8, to: *mut u8| {
                            // SAFETY: as for a component.
                            unsafe {
                                crate::data::migrate(
                                    &old_type.fields,
                                    from,
                                    &def.fields,
                                    &def.defaults,
                                    to,
                                )
                            };
                        };
                        // SAFETY: as for a component.
                        unsafe {
                            world.relayout_dynamic_resource(
                                old_type.resource_id,
                                def.layout,
                                None,
                                &mut migrate,
                            )
                        }
                        .map_err(ScriptError::Ecs)?;
                    }
                    let record = &mut self.resource_types[i];
                    record.layout = def.layout;
                    record.fields = def.fields.clone();
                    record.defaults = def.defaults.clone();
                    record.flags = def.flags;
                }
                None => {
                    world.remove_dynamic_resource(self.resource_types[i].resource_id);
                    self.resource_types[i].live = false;
                    report.types_removed.push(qualified);
                }
            }
        }
        let new: Vec<DataDef> = resources
            .iter()
            .filter(|d| {
                self.resolve_resource(&format!("{module_name}.{}", d.name), None)
                    .is_none()
            })
            .cloned()
            .collect();
        self.register_resources(world, module_index, module_name, &new)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn nothing(_: *const AckeeSystemContext) -> AckeeStatus {
        ACKEE_OK
    }

    fn system(queries: Vec<Vec<(String, u32)>>, after: Vec<String>) -> SystemDef {
        SystemDef {
            name: "steer".into(),
            stage: ACKEE_STAGE_UPDATE,
            flags: 0,
            before: Vec::new(),
            after,
            replaces: None,
            queries,
            resources: Vec::new(),
            run: nothing,
            trigger: (ACKEE_TRIGGER_EVERY_RUN, String::new()),
        }
    }

    fn refusal(world: &mut World, def: SystemDef) -> String {
        let mut host = ScriptHost::new();
        let error = host
            .register_systems(world, 0, "flock", &[def], ACKEE_DATA_SYSTEMS_MINOR)
            .expect_err("refused");
        assert!(host.systems().is_empty(), "nothing registered");
        error.to_string()
    }

    /// A term naming no data component is refused, naming the system and the term.
    #[test]
    fn an_unknown_term_is_refused_naming_the_system() {
        let mut world = World::new();
        let error = refusal(
            &mut world,
            system(vec![vec![("Boid".into(), ACKEE_TERM_READ)]], Vec::new()),
        );
        assert!(error.contains("system `flock.steer`"), "{error}");
        assert!(
            error.contains("`Boid`, which is no data component"),
            "{error}"
        );
    }

    /// A trigger on nothing, and one on a system that runs again for past ticks, are refused.
    #[test]
    fn a_trigger_that_cannot_work_is_refused() {
        let terms = || vec![vec![("Transform".to_owned(), ACKEE_TERM_WRITE)]];
        let mut world = World::new();
        for kind in [
            ACKEE_TRIGGER_ON_ADDED,
            ACKEE_TRIGGER_ON_CHANGED,
            ACKEE_TRIGGER_ON_REMOVED,
        ] {
            let mut def = system(terms(), Vec::new());
            def.trigger = (kind, "Boid".into());
            let error = refusal(&mut world, def);
            assert!(
                error.contains("its trigger names `Boid`, which is no data component"),
                "{error}"
            );
        }
        let mut def = system(terms(), Vec::new());
        def.stage = ACKEE_STAGE_FIXED_UPDATE;
        def.flags = ACKEE_SYSTEM_PREDICTED;
        def.trigger = (ACKEE_TRIGGER_ON_EVENT, "ping".into());
        let error = refusal(&mut world, def);
        assert!(error.contains("cannot have a trigger"), "{error}");
    }

    /// Once the schedule has said what labels it has, an ordering against one it lacks is
    /// refused; before, it is left for the schedule to warn about.
    #[test]
    fn an_unknown_label_is_refused_once_labels_are_known() {
        let terms = || vec![vec![("Transform".to_owned(), ACKEE_TERM_WRITE)]];
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.register_systems(
            &mut world,
            0,
            "flock",
            &[system(terms(), vec!["sripts".into()])],
            ACKEE_DATA_SYSTEMS_MINOR,
        )
        .expect("labels not known yet");

        let mut world = World::new();
        let mut external = ExternalSystems::default();
        external.set_labels(ACKEE_STAGE_UPDATE as usize, vec!["scripts".into()]);
        world.insert_resource(external);
        let mut host = ScriptHost::new();
        host.register_systems(
            &mut world,
            0,
            "flock",
            &[system(terms(), vec!["scripts".into()])],
            ACKEE_DATA_SYSTEMS_MINOR,
        )
        .expect("a label the schedule has");
        let error = refusal(&mut world, system(terms(), vec!["sripts".into()]));
        assert!(error.contains("system `flock.steer`"), "{error}");
        assert!(
            error.contains("`sripts`, which is no system in Update"),
            "{error}"
        );
    }

    /// A system replaces one engine rule of its own stage (ADR 0156), and only one system
    /// replaces it; the replacement reaches the schedule.
    #[test]
    fn a_replacement_names_an_engine_rule_of_its_stage_once() {
        let terms = || vec![vec![("Transform".to_owned(), ACKEE_TERM_WRITE)]];
        let replacing = |name: &str, target: &str| SystemDef {
            name: name.into(),
            replaces: Some(target.into()),
            ..system(terms(), Vec::new())
        };
        let mut world = World::new();
        let mut external = ExternalSystems::default();
        external.set_labels(ACKEE_STAGE_UPDATE as usize, vec!["water".into()]);
        external.set_labels(ACKEE_STAGE_FIXED_UPDATE as usize, vec!["physics".into()]);
        world.insert_resource(external);

        let error = refusal(&mut world, replacing("steer", "physics"));
        assert!(
            error.contains("it replaces `physics`, which runs in FixedUpdate, not Update"),
            "{error}"
        );
        let error = refusal(&mut world, replacing("steer", "wind"));
        assert!(
            error.contains("`wind`, which is none of the engine's systems in Update"),
            "{error}"
        );
        let mut host = ScriptHost::new();
        let error = host
            .register_systems(
                &mut world,
                0,
                "flock",
                &[replacing("one", "water"), replacing("two", "water")],
                ACKEE_DATA_SYSTEMS_MINOR,
            )
            .expect_err("two replace one");
        assert!(
            error.to_string().contains("which `flock.two` replaces too"),
            "{error}"
        );

        let mut host = ScriptHost::new();
        host.register_systems(
            &mut world,
            0,
            "flock",
            &[replacing("steer", "water")],
            ACKEE_DATA_SYSTEMS_MINOR,
        )
        .expect("an engine rule of its stage");
        let published = world
            .resource::<ExternalSystems>()
            .unwrap()
            .systems()
            .to_vec();
        assert_eq!(published[0].replaces.as_deref(), Some("water"));
    }
}
