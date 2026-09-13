//! Loads gameplay modules (C++ or Rust shared libraries speaking the Ackee C ABI),
//! attaches their components to entities, runs their callbacks, and hot-reloads
//! them when the library file changes on disk.
//!
//! # Object model
//! Script components live on the heap. The host allocates each object and the
//! module constructs it in place; the ECS stores only a small [`ScriptSlot`]
//! (object pointer + type record). Objects are therefore never moved by byte
//! copies, which keeps C++ classes with vtables or self-referential members safe,
//! and lets a reload replace an object's code while its entity stays put.
//!
//! # Hot reload
//! 1. Load and validate a fresh copy of the library (the old one keeps running if this fails).
//! 2. Capture every instance's reflected properties, then destroy the old objects.
//! 3. Swap the type records to the new code and unload the old library.
//! 4. Construct new objects and restore properties by name and type.

mod api;
mod api_gameplay;
mod api_hierarchy;
mod api_media;
mod error;
mod module;
mod slot;

use std::alloc::Layout;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::time::{Duration, Instant, SystemTime};

use ackee_ecs::{ComponentDescriptor, ComponentId, Entity, World};
use ackee_reflect::{FieldDesc, PropertySnapshot, PropertyValue};
use ackee_script_api::{ACKEE_OK, AckeeEntity};

pub use error::ScriptError;
pub use module::{Language, ModuleInfo};

use api::HostState;
use module::{ComponentDef, LoadedLibrary};
use slot::{ScriptSlot, ScriptType};

/// Identifies a loaded module within a [`ScriptHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(usize);

/// What a reload did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReloadReport {
    pub module: String,
    /// Instances whose objects were recreated with the new code.
    pub instances_migrated: usize,
    /// Properties restored into the new objects.
    pub properties_restored: usize,
    /// Component types that no longer exist; their instances were removed.
    pub types_removed: Vec<String>,
    pub types_added: Vec<String>,
}

struct Module {
    info: ModuleInfo,
    source_path: PathBuf,
    library: LoadedLibrary,
    modified: Option<SystemTime>,
    /// Indices into `ScriptHost::types`.
    types: Vec<usize>,
    pending_change: Option<(SystemTime, Instant)>,
}

/// Owns loaded modules and script type records. Store it as a world resource.
pub struct ScriptHost {
    modules: Vec<Module>,
    /// Type records are heap-allocated and never freed or moved, because script
    /// slots in the ECS point at them (see [`ScriptSlot`]).
    types: Vec<NonNull<ScriptType>>,
    type_by_name: HashMap<String, usize>,
    elapsed: f64,
    /// Debounce before reloading a changed file, so a linker can finish writing it.
    pub reload_settle_time: Duration,
}

// SAFETY: type records are only accessed through `&self`/`&mut self` of the host
// (or by slot drops, which only read them), so the host can move between threads
// like any owner of its data. Loaded libraries are process-global.
unsafe impl Send for ScriptHost {}
// SAFETY: shared access to the host only reads type records.
unsafe impl Sync for ScriptHost {}

impl std::fmt::Debug for ScriptHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptHost")
            .field(
                "modules",
                &self
                    .modules
                    .iter()
                    .map(|m| &m.info.name)
                    .collect::<Vec<_>>(),
            )
            .field("types", &self.type_by_name.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Default for ScriptHost {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScriptHost {
    fn drop(&mut self) {
        // Script objects may still live in a world that outlives the host, and their
        // destructors are module code. Keep libraries loaded and type records alive for
        // the rest of the process; call `unload_all` first for a clean shutdown.
        for module in self.modules.drain(..) {
            module.library.leak();
        }
    }
}

impl ScriptHost {
    pub fn new() -> Self {
        Self {
            modules: Vec::new(),
            types: Vec::new(),
            type_by_name: HashMap::new(),
            elapsed: 0.0,
            reload_settle_time: Duration::from_millis(300),
        }
    }

    pub fn modules(&self) -> impl Iterator<Item = (ModuleId, &ModuleInfo)> {
        self.modules
            .iter()
            .enumerate()
            .map(|(i, m)| (ModuleId(i), &m.info))
    }

    /// Qualified names (`module.Type`) of all loaded component types.
    pub fn type_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .type_by_name
            .iter()
            .filter(|&(_, &i)| self.ty(i).vtable.is_some())
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names
    }

    pub fn component_id(&self, type_name: &str) -> Option<ComponentId> {
        self.type_by_name
            .get(type_name)
            .map(|&i| self.ty(i).component_id)
    }

    fn ty(&self, index: usize) -> &ScriptType {
        // SAFETY: type records are never freed, and are only mutated through `&mut self`.
        unsafe { self.types[index].as_ref() }
    }

    // ----- Loading -----------------------------------------------------------------------

    /// Loads a module and registers its component types in `world`.
    pub fn load_module(
        &mut self,
        world: &mut World,
        path: impl AsRef<Path>,
    ) -> Result<ModuleId, ScriptError> {
        let source_path = path.as_ref().to_path_buf();
        if let Some(existing) = self
            .modules
            .iter()
            .position(|m| m.source_path == source_path)
        {
            return Err(ScriptError::AlreadyLoaded {
                path: source_path,
                module: self.modules[existing].info.name.clone(),
            });
        }
        let modified = file_modified(&source_path);
        let (library, def) = module::load(&source_path, &api::HOST_API)?;
        if let Some(other) = self.modules.iter().find(|m| m.info.name == def.info.name) {
            return Err(ScriptError::DuplicateModuleName {
                name: def.info.name.clone(),
                other_path: other.source_path.clone(),
            });
        }

        let module_index = self.modules.len();
        let mut type_indices = Vec::new();
        for component in &def.components {
            match self.register_type(world, module_index, &def.info.name, component) {
                Ok(index) => type_indices.push(index),
                Err(error) => {
                    // Roll back the types registered so far; the library unloads when dropped.
                    for index in type_indices {
                        let ty = self.types[index].as_ptr();
                        // SAFETY: no references to the record are alive, and no instances exist yet.
                        let name = unsafe {
                            (*ty).vtable = None;
                            (*ty).qualified_name.clone()
                        };
                        self.type_by_name.remove(&name);
                    }
                    return Err(error);
                }
            }
        }
        ackee_core::log::info!(
            module = %def.info.name,
            language = %def.info.language,
            toolchain = %def.info.toolchain,
            types = def.components.len(),
            "loaded gameplay module"
        );
        self.modules.push(Module {
            info: def.info,
            source_path,
            library,
            modified,
            types: type_indices,
            pending_change: None,
        });
        Ok(ModuleId(module_index))
    }

    fn register_type(
        &mut self,
        world: &mut World,
        module_index: usize,
        module_name: &str,
        component: &ComponentDef,
    ) -> Result<usize, ScriptError> {
        let qualified = format!("{module_name}.{}", component.name);
        if self.type_by_name.contains_key(&qualified) {
            return Err(ScriptError::DuplicateType(qualified));
        }
        // SAFETY: slots are plain data, dropped by `slot::drop_slot`, which never unwinds.
        let descriptor = unsafe {
            ComponentDescriptor::new_foreign(
                format!("script:{qualified}"),
                Layout::new::<ScriptSlot>(),
                Some(slot::drop_slot),
            )
        };
        let component_id = world
            .register_component_descriptor(descriptor)
            .map_err(ScriptError::Ecs)?;
        let record = Box::new(ScriptType {
            qualified_name: qualified.clone(),
            component_id,
            module: module_index,
            layout: component.layout,
            fields: component.fields.clone(),
            vtable: Some(component.vtable),
        });
        let index = self.types.len();
        self.types.push(NonNull::from(Box::leak(record)));
        self.type_by_name.insert(qualified, index);
        Ok(index)
    }

    // ----- Instances ---------------------------------------------------------------------

    /// Creates a script component (`module.Type`) on `entity`, replacing an existing one.
    pub fn add_script(
        &mut self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
    ) -> Result<(), ScriptError> {
        let index = *self
            .type_by_name
            .get(type_name)
            .ok_or_else(|| ScriptError::UnknownType(type_name.into()))?;
        if !world.is_alive(entity) {
            return Err(ScriptError::Ecs(ackee_ecs::EcsError::NoSuchEntity(entity)));
        }
        let ty_ptr = self.types[index];
        let object = self.create_object(ty_ptr)?;
        let mut slot = ScriptSlot {
            object: object.as_ptr(),
            ty: ty_ptr.as_ptr(),
            begun: false,
        };
        // SAFETY: the slot is a valid `ScriptSlot` value for this component id; on
        // success the world owns it (and through it, the object).
        let result = unsafe {
            world.insert_by_id(
                entity,
                self.ty(index).component_id,
                NonNull::from(&mut slot).cast(),
            )
        };
        if let Err(e) = result {
            // SAFETY: the world did not take ownership; destroy the object ourselves.
            unsafe { slot::destroy_object(slot.object, slot.ty) };
            return Err(ScriptError::Ecs(e));
        }
        Ok(())
    }

    fn create_object(&self, ty_ptr: NonNull<ScriptType>) -> Result<NonNull<u8>, ScriptError> {
        // SAFETY: type records are never freed.
        let ty = unsafe { ty_ptr.as_ref() };
        let vtable = ty
            .vtable
            .ok_or_else(|| ScriptError::UnknownType(ty.qualified_name.clone()))?;
        let object = slot::allocate(ty.layout);
        // SAFETY: `object` is a fresh allocation of the type's size and alignment.
        let status = unsafe { (vtable.construct)(object.as_ptr().cast()) };
        if status != ACKEE_OK {
            // SAFETY: construction failed, so there is no object to destruct; free the memory.
            unsafe { slot::deallocate(object, ty.layout) };
            return Err(ScriptError::ConstructFailed(ty.qualified_name.clone()));
        }
        Ok(object)
    }

    /// Resolves `Type` (unique across loaded modules) or `module.Type` to a qualified name.
    pub fn resolve_type(&self, name: &str) -> Result<String, ScriptError> {
        if self.component_id(name).is_some() {
            return Ok(name.to_owned());
        }
        let matches: Vec<String> = self
            .type_names()
            .into_iter()
            .filter(|n| n.rsplit('.').next() == Some(name))
            .collect();
        match matches.as_slice() {
            [single] => Ok(single.clone()),
            [] => Err(ScriptError::UnknownType(name.to_owned())),
            _ => Err(ScriptError::AmbiguousType {
                name: name.to_owned(),
                candidates: matches,
            }),
        }
    }

    /// Qualified names of the script components on `entity`.
    pub fn scripts_on(&self, world: &World, entity: Entity) -> Vec<String> {
        self.type_names()
            .into_iter()
            .filter(|name| self.has_script(world, entity, name))
            .collect()
    }

    pub fn has_script(&self, world: &World, entity: Entity, type_name: &str) -> bool {
        self.component_id(type_name)
            .is_some_and(|id| world.has_by_id(entity, id))
    }

    /// All reflected properties of a script component, in declaration order.
    pub fn properties(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
    ) -> Vec<(String, PropertyValue)> {
        let Some(&index) = self.type_by_name.get(type_name) else {
            return Vec::new();
        };
        self.ty(index)
            .fields
            .iter()
            .filter_map(|f| {
                Some((
                    f.name.clone(),
                    self.get_property(world, entity, type_name, &f.name)?,
                ))
            })
            .collect()
    }

    /// The reflected property types of a component type.
    pub fn property_types(&self, type_name: &str) -> Vec<(String, ackee_reflect::PropertyType)> {
        self.type_by_name
            .get(type_name)
            .map(|&i| {
                self.ty(i)
                    .fields
                    .iter()
                    .map(|f| (f.name.clone(), f.ty))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Reads a reflected property of the script component `type_name` on `entity`.
    pub fn get_property(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
        property: &str,
    ) -> Option<PropertyValue> {
        let (object, field) = self.find_property(world, entity, type_name, property)?;
        // SAFETY: the object is live and the field lies within it (validated at load).
        Some(unsafe { PropertyValue::read(field.ty, object.add(field.offset)) })
    }

    /// Writes a reflected property. Fails if the property doesn't exist or has another type.
    pub fn set_property(
        &self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        property: &str,
        value: PropertyValue,
    ) -> Result<(), ScriptError> {
        let (object, field) = self
            .find_property(world, entity, type_name, property)
            .ok_or_else(|| ScriptError::UnknownProperty {
                type_name: type_name.into(),
                property: property.into(),
            })?;
        if field.ty != value.ty() {
            return Err(ScriptError::PropertyType {
                property: property.into(),
                expected: field.ty,
                got: value.ty(),
            });
        }
        // SAFETY: the object is live, the field lies within it, and the value has its type.
        unsafe { value.write(object.add(field.offset)) };
        Ok(())
    }

    fn find_property(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
        property: &str,
    ) -> Option<(*mut u8, &FieldDesc)> {
        let index = *self.type_by_name.get(type_name)?;
        let ty = self.ty(index);
        let field = ty.fields.iter().find(|f| f.name == property)?;
        let slot = world
            .get_by_id(entity, ty.component_id)?
            .cast::<ScriptSlot>();
        // SAFETY: the component id belongs to a script type, so the value is a `ScriptSlot`.
        let object = unsafe { slot.as_ref().object };
        (!object.is_null()).then_some((object, field))
    }

    // ----- Update ------------------------------------------------------------------------

    /// Runs `on_begin_play` (first update only) and `on_tick` for every script instance,
    /// then applies deferred commands such as despawns.
    ///
    /// The host must not be stored inside `world` while this runs (use
    /// `World::resource_scope`).
    pub fn update(&mut self, world: &mut World, delta_seconds: f32) {
        self.elapsed += f64::from(delta_seconds);
        self.dispatch(world, delta_seconds, true, "on_tick", |vtable| {
            vtable.on_tick
        });
    }

    /// Runs `on_fixed_tick` for every script instance that has begun play, then applies
    /// deferred commands. Call it once per fixed simulation step, before physics.
    ///
    /// `on_begin_play` always comes with an instance's first [`ScriptHost::update`], so an
    /// instance added this frame gets its first fixed tick in the next frame's steps.
    pub fn fixed_update(&mut self, world: &mut World, step_seconds: f32) {
        self.dispatch(world, step_seconds, false, "on_fixed_tick", |vtable| {
            vtable.on_fixed_tick
        });
    }

    fn dispatch(
        &mut self,
        world: &mut World,
        seconds: f32,
        begin_play: bool,
        callback_name: &str,
        callback: impl Fn(&slot::ScriptVTable) -> Option<ackee_script_api::AckeeTickFn>,
    ) {
        let mut state = HostState::new(self.elapsed);

        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated during update.
            let ty = unsafe { ty_ptr.as_ref() };
            let Some(vtable) = ty.vtable else { continue };
            let tick = callback(&vtable);
            if tick.is_none() && !begin_play {
                continue;
            }
            let _scope = ackee_core::profile::is_enabled()
                .then(|| ackee_core::profile::scope(ty.qualified_name.clone()));
            for entity in world.entities_with(ty.component_id) {
                let Some(slot_ptr) = world.get_mut_by_id(entity, ty.component_id) else {
                    continue;
                };
                let slot_ptr = slot_ptr.cast::<ScriptSlot>().as_ptr();
                // SAFETY: the component is a live `ScriptSlot`. Values are copied out
                // before any callback runs, because callbacks may move the slot.
                let (object, begun) = unsafe { ((*slot_ptr).object, (*slot_ptr).begun) };
                if object.is_null() || (!begun && !begin_play) {
                    continue;
                }
                if !begun {
                    // SAFETY: as above; set before the callback in case it moves the slot.
                    unsafe { (*slot_ptr).begun = true };
                    if let Some(begin) = vtable.on_begin_play {
                        let status = state.call(world, entity, |ctx| {
                            // SAFETY: `object` is a live object of this type and `ctx` is valid for the call.
                            unsafe { begin(object.cast(), ctx) }
                        });
                        report_failure(status, "on_begin_play", ty, entity);
                    }
                }
                if let Some(tick) = tick {
                    let status = state.call(world, entity, |ctx| {
                        // SAFETY: as above.
                        unsafe { tick(object.cast(), ctx, seconds) }
                    });
                    report_failure(status, callback_name, ty, entity);
                }
            }
        }

        for entity in state.take_despawns() {
            self.despawn(world, entity);
        }
    }

    /// Calls `on_end_play` for the scripts of the entity and its descendants (if they
    /// began play) and despawns them, children first.
    pub fn despawn(&mut self, world: &mut World, entity: Entity) -> bool {
        if !world.is_alive(entity) {
            return false;
        }
        let family = ackee_scene::hierarchy::with_descendants(world, entity);
        for &descendant in family.iter().skip(1).rev() {
            self.despawn_one(world, descendant);
        }
        ackee_scene::hierarchy::detach(world, entity);
        self.despawn_one(world, entity)
    }

    fn despawn_one(&mut self, world: &mut World, entity: Entity) -> bool {
        if !world.is_alive(entity) {
            return false;
        }
        let mut state = HostState::new(self.elapsed);
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated here.
            let ty = unsafe { ty_ptr.as_ref() };
            let (Some(vtable), Some(slot)) = (ty.vtable, world.get_by_id(entity, ty.component_id))
            else {
                continue;
            };
            // SAFETY: the component is a live `ScriptSlot`.
            let slot = unsafe { *slot.cast::<ScriptSlot>().as_ptr() };
            if let (Some(end), true, false) =
                (vtable.on_end_play, slot.begun, slot.object.is_null())
            {
                let status = state.call(world, entity, |ctx| {
                    // SAFETY: `object` is a live object of this type.
                    unsafe { end(slot.object.cast(), ctx) }
                });
                report_failure(status, "on_end_play", ty, entity);
            }
        }
        // Despawns requested from on_end_play are applied too (without recursion limits
        // they could cascade forever, so only direct requests are honoured).
        let extra = state.take_despawns();
        let despawned = world.despawn(entity);
        for other in extra {
            if other != entity {
                world.despawn(other);
            }
        }
        despawned
    }

    // ----- Hot reload --------------------------------------------------------------------

    /// Checks module files for changes and reloads the ones that have settled.
    pub fn poll_hot_reload(&mut self, world: &mut World) -> Vec<Result<ReloadReport, ScriptError>> {
        let now = Instant::now();
        let mut ready = Vec::new();
        for (index, module) in self.modules.iter_mut().enumerate() {
            let Some(modified) = file_modified(&module.source_path) else {
                continue;
            };
            if Some(modified) == module.modified {
                module.pending_change = None;
                continue;
            }
            match module.pending_change {
                Some((seen, since)) if seen == modified => {
                    if now.duration_since(since) >= self.reload_settle_time {
                        ready.push(index);
                    }
                }
                _ => module.pending_change = Some((modified, now)),
            }
        }
        ready
            .into_iter()
            .map(|index| {
                let result = self.reload_module(world, ModuleId(index));
                match &result {
                    Ok(report) => ackee_core::log::info!(
                        module = %report.module,
                        instances = report.instances_migrated,
                        properties = report.properties_restored,
                        "hot reloaded gameplay module"
                    ),
                    Err(error) => ackee_core::log::error!(%error, "hot reload failed; keeping the previous version"),
                }
                result
            })
            .collect()
    }

    /// Reloads a module from its file now, preserving reflected properties.
    pub fn reload_module(
        &mut self,
        world: &mut World,
        id: ModuleId,
    ) -> Result<ReloadReport, ScriptError> {
        let module_index = id.0;
        let source_path = self.modules[module_index].source_path.clone();
        let modified = file_modified(&source_path);
        // Mark the change as seen even if loading fails, so a broken build isn't retried every frame.
        self.modules[module_index].modified = modified;
        self.modules[module_index].pending_change = None;

        // 1. Load and validate the new version first; on failure the old one keeps running.
        let (new_library, def) = module::load(&source_path, &api::HOST_API)?;
        let old_name = self.modules[module_index].info.name.clone();
        if def.info.name != old_name {
            return Err(ScriptError::ModuleRenamed {
                old: old_name,
                new: def.info.name,
            });
        }

        // 2. Capture properties and destroy old objects.
        struct Captured {
            entity: Entity,
            type_index: usize,
            begun: bool,
            snapshot: PropertySnapshot,
        }
        let mut captured = Vec::new();
        // Old default values per type. Properties still equal to their old default take the
        // new default after the reload (so editing a default in source updates the game);
        // anything else keeps its runtime value.
        let mut old_defaults: HashMap<usize, PropertySnapshot> = HashMap::new();
        for &type_index in &self.modules[module_index].types {
            let ty_ptr = self.types[type_index];
            // SAFETY: type records are never freed; no mutation happens in this loop.
            let ty = unsafe { ty_ptr.as_ref() };
            let entities = world.entities_with(ty.component_id);
            if !entities.is_empty()
                && let Ok(prototype) = self.create_object(ty_ptr)
            {
                // SAFETY: a freshly constructed object of this type, destroyed right after.
                unsafe {
                    old_defaults.insert(
                        type_index,
                        ackee_reflect::capture(&ty.fields, prototype.as_ptr()),
                    );
                    slot::destroy_object(prototype.as_ptr(), ty_ptr.as_ptr());
                }
            }
            for entity in entities {
                let slot_ptr = world
                    .get_mut_by_id(entity, ty.component_id)
                    .expect("entity has the component");
                let slot = slot_ptr.cast::<ScriptSlot>().as_ptr();
                // SAFETY: live `ScriptSlot`; its object (if any) matches `ty.fields`.
                unsafe {
                    let object = (*slot).object;
                    if object.is_null() {
                        continue;
                    }
                    let snapshot = ackee_reflect::capture(&ty.fields, object);
                    slot::destroy_object(object, ty_ptr.as_ptr());
                    (*slot).object = std::ptr::null_mut();
                    captured.push(Captured {
                        entity,
                        type_index,
                        begun: (*slot).begun,
                        snapshot,
                    });
                }
            }
        }

        // 3. Swap type records to the new code.
        let mut report = ReloadReport {
            module: old_name.clone(),
            ..Default::default()
        };
        let old_types = std::mem::take(&mut self.modules[module_index].types);
        let mut new_types = Vec::new();
        for &type_index in &old_types {
            let ty_ptr = self.types[type_index].as_ptr();
            // SAFETY: no references to the record are alive; writes go through the raw pointer.
            let (name, component_id) =
                unsafe { ((*ty_ptr).qualified_name.clone(), (*ty_ptr).component_id) };
            let short_name = name.strip_prefix(&format!("{old_name}.")).unwrap_or(&name);
            match def.components.iter().find(|c| c.name == short_name) {
                Some(component) => {
                    // SAFETY: as above.
                    unsafe {
                        (*ty_ptr).layout = component.layout;
                        (*ty_ptr).fields = component.fields.clone();
                        (*ty_ptr).vtable = Some(component.vtable);
                    }
                    new_types.push(type_index);
                }
                None => {
                    // SAFETY: as above.
                    unsafe { (*ty_ptr).vtable = None };
                    for entity in world.entities_with(component_id) {
                        world.remove_by_id(entity, component_id);
                    }
                    self.type_by_name.remove(&name);
                    report.types_removed.push(name);
                }
            }
        }
        let old_library = std::mem::replace(&mut self.modules[module_index].library, new_library);
        old_library.unload();
        self.modules[module_index].info = def.info.clone();

        for component in &def.components {
            let qualified = format!("{old_name}.{}", component.name);
            if !self.type_by_name.contains_key(&qualified) {
                new_types.push(self.register_type(world, module_index, &old_name, component)?);
                report.types_added.push(qualified);
            }
        }
        self.modules[module_index].types = new_types;

        // 4. Recreate objects and restore properties.
        for mut item in captured {
            if let Some(defaults) = old_defaults.get(&item.type_index) {
                item.snapshot
                    .values
                    .retain(|value| !defaults.values.contains(value));
            }
            let ty_ptr = self.types[item.type_index];
            // SAFETY: type records are never freed.
            let ty = unsafe { ty_ptr.as_ref() };
            if ty.vtable.is_none() {
                continue; // type was removed
            }
            let component_id = ty.component_id;
            match self.create_object(ty_ptr) {
                Ok(object) => {
                    // SAFETY: fresh object of this type; the slot is live.
                    unsafe {
                        report.properties_restored +=
                            ackee_reflect::restore(&ty.fields, object.as_ptr(), &item.snapshot)
                                .restored;
                        let slot = world
                            .get_mut_by_id(item.entity, component_id)
                            .expect("slot survives reload");
                        let slot = slot.cast::<ScriptSlot>().as_ptr();
                        (*slot).object = object.as_ptr();
                        (*slot).begun = item.begun;
                    }
                    report.instances_migrated += 1;
                }
                Err(error) => {
                    ackee_core::log::error!(%error, entity = ?item.entity, "dropping script instance after reload");
                    world.remove_by_id(item.entity, component_id);
                }
            }
        }
        Ok(report)
    }

    /// Destroys every script instance in `world` and unloads all modules.
    pub fn unload_all(&mut self, world: &mut World) {
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed.
            let component_id = unsafe { ty_ptr.as_ref().component_id };
            for entity in world.entities_with(component_id) {
                world.remove_by_id(entity, component_id);
            }
            // SAFETY: no references to the record are alive.
            unsafe { (*ty_ptr.as_ptr()).vtable = None };
        }
        self.type_by_name.clear();
        for module in self.modules.drain(..) {
            module.library.unload();
        }
    }
}

fn report_failure(status: i32, callback: &str, ty: &ScriptType, entity: Entity) {
    if status != ACKEE_OK {
        ackee_core::log::error!(script = %ty.qualified_name, ?entity, callback, "script callback failed");
    }
}

fn file_modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn to_abi_entity(entity: Entity) -> AckeeEntity {
    AckeeEntity {
        index: entity.index(),
        generation: entity.generation(),
    }
}

fn from_abi_entity(entity: AckeeEntity) -> Entity {
    Entity::from_bits((u64::from(entity.generation) << 32) | u64::from(entity.index))
}
