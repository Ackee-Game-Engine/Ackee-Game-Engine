//! Graph modules: gameplay components written as visual scripts (`*.graph.ron`), compiled by
//! `ackee_graph` and run by its VM behind the same component model as C++ and Rust.
//!
//! A graph module is a directory. Each component asset becomes a component type named after
//! its file (`Door.graph.ron` in module `doors` is `doors.Door`); function and macro libraries
//! are named after their files too. Types are compiled against a node registry built from
//! everything the host has loaded: engine functions and components, and the fields, functions
//! and events of C++, Rust and graph components.
//!
//! # Objects
//! A graph object's memory is laid out like a module object's: its variables are reflected
//! fields at offsets, so scenes, the inspector, saves, replication and hot reload read and
//! write them unchanged. The first word points at the object's [`GraphObject`] (the VM
//! instance). Before the VM runs, variables are read from the fields; afterwards changed ones
//! are written back.
//!
//! # Engine access
//! [`GraphHost`] answers the VM through the same entry points modules call, with the
//! callback context's host pointer, so graphs follow the engine's rules for modules: a
//! component can't be reached while its own callback runs, RPCs are routed, despawns wait
//! for the end of the update.

use std::alloc::Layout;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ackee_ecs::{Entity, World};
use ackee_graph::vm::{self, RuntimeError, Value};
use ackee_graph::{
    ANIMATION_GRAPH_EXTENSION, ComponentDesc, EventOp, GRAPH_EXTENSION, GraphAsset, GraphKind,
    NodeRegistry, custom_events,
};
use ackee_reflect::{
    FieldDesc, FieldFlags, FunctionDesc, FunctionFlags, ParamDesc, PropertyValue, TypeDesc,
};
use ackee_scene::EngineComponents;
use ackee_script_api::{
    ACKEE_API_VERSION_MINOR, ACKEE_ERROR, ACKEE_OK, AckeeContext, AckeeInvokeFn, AckeeStatus,
    AckeeStr, AckeeValue,
};

use crate::api::with_host;
use crate::error::ScriptError;
use crate::module::{ComponentDef, Language, ModuleDef, ModuleInfo};
use crate::slot::ScriptVTable;
use crate::{ScriptHost, to_abi_entity};

/// What a graph component type runs.
#[derive(Debug)]
pub(crate) struct GraphRuntime {
    /// The qualified component name.
    pub(crate) name: String,
    pub(crate) program: vm::Program,
    /// The variables as reflected fields, in variable order.
    pub(crate) fields: Vec<FieldDesc>,
    /// Actions with `InputPressed` or `InputReleased` events.
    pub(crate) input_actions: Vec<String>,
    /// Gameplay console commands with `ConsoleCommand` events (ABI 1.51).
    pub(crate) console_commands: Vec<String>,
    /// What a function name reaches: a graph function, or a custom event by index.
    pub(crate) callables: HashMap<String, Callable>,
    /// The lifecycle events' indices, found once rather than on every call.
    begin_play: Option<usize>,
    tick: Option<usize>,
    fixed_tick: Option<usize>,
    end_play: Option<usize>,
    /// Latent engine calls whose graph objects went while waiting on them, for the host to
    /// cancel ([`ScriptHost::cancel_orphaned_waits`](crate::ScriptHost)): an object is freed
    /// where no callback context exists (the ECS dropping a despawned entity's component), so
    /// it leaves them here.
    orphans: std::sync::Mutex<Vec<OrphanedWait>>,
}

/// A latent engine call a graph object was waiting on when it went (see
/// [`ackee_graph::vm::waiting_natives`]).
#[derive(Debug, Clone)]
pub(crate) struct OrphanedWait {
    /// The entity the object was on, for the cancel's context.
    pub(crate) entity: Entity,
    /// The engine function, without its `#poll`.
    pub(crate) native: String,
    /// What its poll and cancel take: the handle, then the node's arguments.
    pub(crate) args: Vec<Value>,
}

impl GraphRuntime {
    /// The waits left by objects that went since the last call, in the order they went.
    pub(crate) fn take_orphans(&self) -> Vec<OrphanedWait> {
        std::mem::take(&mut *self.orphans.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Callable {
    Function,
    Event(usize),
}

/// The VM state of one graph object, behind the pointer at the start of its memory.
#[derive(Debug)]
pub(crate) struct GraphObject {
    pub(crate) instance: vm::Instance,
    /// Whether each input action was down after the last update.
    actions_down: HashMap<String, bool>,
    /// The entity the object last ran for, which its waits belong to.
    entity: Option<Entity>,
}

const HEADER: usize = size_of::<*mut GraphObject>();

/// A graph module compiled: its component types and function libraries.
pub(crate) struct GraphModule {
    pub(crate) def: ModuleDef,
    pub(crate) libraries: Vec<(String, Arc<vm::Program>)>,
    /// The assets, by the name other graphs use for them.
    pub(crate) assets: Vec<(String, GraphAsset)>,
}

unsafe extern "C" fn construct_nothing(_object: *mut c_void) -> AckeeStatus {
    ACKEE_OK
}

unsafe extern "C" fn destruct_nothing(_object: *mut c_void) {}

unsafe extern "C" fn invoke_nothing(
    _object: *mut c_void,
    _ctx: *const AckeeContext,
    _args: *const AckeeValue,
    _count: u32,
    _out: *mut AckeeValue,
) -> AckeeStatus {
    // Graph functions are run by the host, never through this entry point.
    ACKEE_ERROR
}

/// The vtable of graph types: objects are built and run by the host.
pub(crate) const VTABLE: ScriptVTable = ScriptVTable {
    construct: construct_nothing,
    destruct: destruct_nothing,
    on_begin_play: None,
    on_tick: None,
    on_end_play: None,
    on_fixed_tick: None,
    on_rep_notify: None,
    on_client_connected: None,
    on_client_disconnected: None,
};

/// Every `*.graph.ron` under `dir`, sorted. Animation graphs (`*.animgraph.ron`) are assets
/// the engine loads for an animator, not module components, so they are not among them: the
/// suffix carries the dot, and `Locomotion.animgraph.ron` doesn't end in `.graph.ron`.
fn graph_files(dir: &Path) -> Result<Vec<PathBuf>, ScriptError> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), ScriptError> {
        let entries = std::fs::read_dir(dir).map_err(|source| ScriptError::Io {
            path: dir.to_owned(),
            source,
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(GRAPH_EXTENSION))
            {
                out.push(path);
            }
        }
        Ok(())
    }
    if !dir.is_dir() {
        return Err(ScriptError::ModuleNotFound(dir.to_owned()));
    }
    let mut files = Vec::new();
    walk(dir, &mut files)?;
    files.sort();
    Ok(files)
}

/// When a graph module last changed: the newest modification time of its directories and
/// files (a directory's time changes when files are added or removed).
pub(crate) fn stamp(dir: &Path) -> Option<SystemTime> {
    fn newest(dir: &Path, best: &mut Option<SystemTime>) {
        if let Ok(time) = std::fs::metadata(dir).and_then(|m| m.modified()) {
            *best = (*best).max(Some(time));
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                newest(&path, best);
            } else if let Ok(time) = entry.metadata().and_then(|m| m.modified()) {
                *best = (*best).max(Some(time));
            }
        }
    }
    let mut best = None;
    newest(dir, &mut best);
    best
}

/// The enums and structs a type mentions, at any depth.
fn named_types(ty: &TypeDesc, out: &mut Vec<TypeDesc>) {
    match ty {
        TypeDesc::Enum(_) => out.push(ty.clone()),
        TypeDesc::Struct(desc) => {
            out.push(ty.clone());
            for field in &desc.fields {
                named_types(&field.ty, out);
            }
        }
        TypeDesc::Array(element) | TypeDesc::FixedArray(element, _) => named_types(element, out),
        _ => {}
    }
}

/// A registry of everything graphs of module `module` can use: engine nodes, loaded
/// components of other modules (graph components by their assets), and libraries.
pub(crate) fn registry(host: &ScriptHost, world: &World, module: &str) -> NodeRegistry {
    let mut registry = NodeRegistry::with_builtins();
    registry.add_native_nodes(&host.native_nodes());
    match world.resource::<EngineComponents>() {
        Some(components) => registry.add_engine_components(components),
        None => registry.add_engine_components(&EngineComponents::with_scene_components()),
    }
    let prefix = format!("{module}.");
    for name in host.type_names() {
        if name.starts_with(&prefix) {
            continue;
        }
        let owner = name.split('.').next().unwrap_or_default();
        let fields = host.fields(&name);
        let functions = host.functions(&name);
        let mut named = Vec::new();
        for field in &fields {
            named_types(&field.ty, &mut named);
        }
        for function in &functions {
            for param in &function.params {
                named_types(&param.ty, &mut named);
            }
            if let Some(returns) = &function.returns {
                named_types(returns, &mut named);
            }
        }
        for ty in named {
            match ty {
                TypeDesc::Enum(desc) => {
                    let qualified = format!("{owner}.{}", desc.name);
                    registry.add_enum(&qualified, desc);
                }
                TypeDesc::Struct(desc) => {
                    let qualified = format!("{owner}.{}", desc.name);
                    registry.add_struct(&qualified, desc);
                }
                _ => {}
            }
        }
        registry.add_component(ComponentDesc {
            name: name.clone(),
            fields,
            read_only: Vec::new(),
            functions,
            events: host.events(&name),
        });
    }
    // Other modules' graph types first, so their components' fields resolve; then the rest,
    // in name order so the registry is the same however the map is laid out.
    let mut others: Vec<_> = host
        .graph_assets
        .iter()
        .filter(|(_, (asset_module, _))| asset_module != module)
        .collect();
    others.sort_by_key(|(name, (_, asset))| (asset.kind != GraphKind::Types, (*name).clone()));
    for (name, (_, asset)) in others {
        registry.add_graph(name, asset);
    }
    registry
}

/// Loads and compiles the graph module `name` from `dir`.
pub(crate) fn load_module(
    host: &ScriptHost,
    world: &World,
    name: &str,
    dir: &Path,
) -> Result<GraphModule, ScriptError> {
    let mut assets: Vec<(PathBuf, String, GraphAsset)> = Vec::new();
    for path in graph_files(dir)? {
        let asset = GraphAsset::load(&path).map_err(|e| ScriptError::GraphInvalid {
            path: path.clone(),
            messages: vec![e.to_string()],
        })?;
        let stem = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_suffix(GRAPH_EXTENSION))
            .unwrap_or_default()
            .to_owned();
        if !ackee_graph::is_identifier(&stem) {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!("`{stem}` is not a valid component or library name")],
            });
        }
        if assets.iter().any(|(_, s, _)| *s == stem) {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!("two graphs are named `{stem}`")],
            });
        }
        // An animation graph is an asset the engine runs for an animator, not a component of
        // a module, so it belongs in an `*.animgraph.ron` file the engine loads instead.
        if asset.kind == GraphKind::Animation {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!(
                    "an animation graph is an asset, not a module component: name it \
                     `{stem}{ANIMATION_GRAPH_EXTENSION}`"
                )],
            });
        }
        if asset.kind == GraphKind::Behaviour {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!(
                    "a behaviour graph is an asset, not a module component: name it \
                     `{stem}{}`",
                    ackee_graph::behaviour::BEHAVIOUR_GRAPH_EXTENSION
                )],
            });
        }
        if asset.kind == GraphKind::StateMachine {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!(
                    "a state graph is an asset, not a module component: name it `{stem}{}`",
                    ackee_graph::state_graph::STATE_GRAPH_EXTENSION
                )],
            });
        }
        if asset.kind == GraphKind::Material {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!(
                    "a material graph is a material, not a module component: name it \
                     `{stem}{}`",
                    ackee_graph::MATERIAL_GRAPH_EXTENSION
                )],
            });
        }
        if asset.kind == GraphKind::Synth {
            return Err(ScriptError::GraphInvalid {
                path,
                messages: vec![format!(
                    "a synth graph is a sound asset, not a module component: name it \
                     `{stem}{}` and play it with `synth_play`",
                    ackee_graph::SYNTH_GRAPH_EXTENSION
                )],
            });
        }
        assets.push((path, stem, asset));
    }
    let registered = |stem: &str, asset: &GraphAsset| match asset.kind {
        // Types are qualified with the module, as a C++ or Rust module's are.
        GraphKind::Component | GraphKind::Types => format!("{name}.{stem}"),
        GraphKind::FunctionLibrary
        | GraphKind::MacroLibrary
        | GraphKind::Animation
        | GraphKind::Behaviour
        | GraphKind::Synth
        | GraphKind::Material
        | GraphKind::StateMachine => stem.to_owned(),
    };
    let mut registry = registry(host, world, name);
    // Types first, so components' variables and functions can use them.
    for types_first in [true, false] {
        for (_, stem, asset) in &assets {
            if (asset.kind == GraphKind::Types) == types_first {
                registry.add_graph(&registered(stem, asset), asset);
            }
        }
    }

    let mut components = Vec::new();
    let mut libraries = Vec::new();
    for (path, stem, asset) in &assets {
        let output = asset.compile(&registry);
        for warning in output.warnings() {
            ackee_core::log::warn!(target: "script", graph = %path.display(), "{warning}");
        }
        let Some(graph) = output.graph.clone() else {
            return Err(ScriptError::GraphInvalid {
                path: path.clone(),
                messages: output.errors().map(ToString::to_string).collect(),
            });
        };
        match asset.kind {
            GraphKind::Component => {
                components.push(component_def(&registry, name, stem, asset, graph));
            }
            GraphKind::FunctionLibrary => {
                libraries.push((stem.clone(), Arc::new(vm::Program::new(graph))));
            }
            // Macro libraries compile where they are used, and animation, behaviour, synth and
            // state graphs are refused above.
            GraphKind::MacroLibrary
            | GraphKind::Animation
            | GraphKind::Behaviour
            | GraphKind::Synth
            | GraphKind::Material
            | GraphKind::StateMachine
            | GraphKind::Types => {}
        }
    }
    components.sort_by(|a, b| a.name.cmp(&b.name));
    let info = ModuleInfo {
        name: name.to_owned(),
        language: Language::Graph,
        language_version: ackee_graph::GRAPH_VERSION,
        toolchain: format!("ackee_graph {}", env!("CARGO_PKG_VERSION")),
        component_types: components.iter().map(|c| c.name.clone()).collect(),
        tests: Vec::new(),
    };
    Ok(GraphModule {
        def: ModuleDef {
            info,
            components,
            data: Vec::new(),
            resources: Vec::new(),
            systems: Vec::new(),
            functions: Vec::new(),
            abi_minor: ACKEE_API_VERSION_MINOR,
        },
        libraries,
        assets: assets
            .into_iter()
            .map(|(_, stem, asset)| (registered(&stem, &asset), asset))
            .collect(),
    })
}

/// A graph component as a component type: its variables laid out after the header, its
/// functions and custom events as callable functions.
fn component_def(
    registry: &NodeRegistry,
    module: &str,
    stem: &str,
    asset: &GraphAsset,
    graph: ackee_graph::CompiledGraph,
) -> ComponentDef {
    let program = vm::Program::new(graph);
    let compiled = program.graph();
    let notified: Vec<&str> = compiled
        .events
        .iter()
        .filter_map(|e| match &e.op {
            EventOp::RepNotify(name) => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let mut offset = HEADER;
    let mut align = align_of::<*mut GraphObject>();
    let fields: Vec<FieldDesc> = compiled
        .variables
        .iter()
        .map(|slot| {
            let field_align = slot.ty.align();
            offset = offset.next_multiple_of(field_align);
            // The compiler's own variables (the timer table) are saved but not shown.
            let mut meta = match asset.variable(&slot.name) {
                Some(variable) => variable.meta(),
                None => ackee_reflect::FieldMeta {
                    flags: FieldFlags::SAVE_GAME | FieldFlags::HIDDEN,
                    ..Default::default()
                },
            };
            if notified.contains(&slot.name.as_str()) {
                meta.flags = meta.flags | FieldFlags::REP_NOTIFY;
            }
            let field = FieldDesc {
                name: slot.name.clone(),
                ty: slot.ty.clone(),
                offset,
                meta,
            };
            offset += slot.ty.size();
            align = align.max(field_align);
            field
        })
        .collect();
    let layout = Layout::from_size_align(offset.next_multiple_of(align), align)
        .expect("graph layouts are small and aligned to powers of two");

    let mut functions: Vec<(FunctionDesc, AckeeInvokeFn)> = Vec::new();
    let mut callables = HashMap::new();
    for function in &asset.functions {
        let params: Option<Vec<ParamDesc>> = function
            .inputs
            .iter()
            .map(|p| {
                let ty = registry.resolve_type(p.ty.value()?).ok()?;
                Some(ParamDesc {
                    name: p.name.clone(),
                    ty,
                })
            })
            .collect();
        let outputs: Option<Vec<TypeDesc>> = function
            .outputs
            .iter()
            .map(|p| p.ty.value().and_then(|t| registry.resolve_type(t).ok()))
            .collect();
        callables.insert(function.name.clone(), Callable::Function);
        // Callers through the engine get one result at most.
        let (Some(params), Some(outputs)) = (params, outputs) else {
            continue;
        };
        if outputs.len() > 1 {
            continue;
        }
        functions.push((
            FunctionDesc {
                name: function.name.clone(),
                flags: function.function_flags(),
                params,
                returns: outputs.into_iter().next(),
            },
            invoke_nothing,
        ));
    }
    for (index, entry) in compiled.events.iter().enumerate() {
        let EventOp::Custom(event_name) = &entry.op else {
            continue;
        };
        let Some(event) = custom_events(asset)
            .into_iter()
            .find(|e| &e.name == event_name)
        else {
            continue;
        };
        callables.insert(event_name.clone(), Callable::Event(index));
        let params: Option<Vec<ParamDesc>> = event
            .params
            .iter()
            .map(|(name, ty)| {
                Some(ParamDesc {
                    name: name.clone(),
                    ty: registry.resolve_type(ty).ok()?,
                })
            })
            .collect();
        let Some(params) = params else { continue };
        let mut flags = FunctionFlags::GRAPH_CALLABLE;
        if let Some(rpc) = event.rpc {
            flags = flags | rpc.function_flags();
        }
        if event.reliable {
            flags = flags | FunctionFlags::RELIABLE;
        }
        functions.push((
            FunctionDesc {
                name: event_name.clone(),
                flags,
                params,
                returns: None,
            },
            invoke_nothing,
        ));
    }
    functions.sort_by(|a, b| a.0.name.cmp(&b.0.name));

    let mut input_actions: Vec<String> = compiled
        .events
        .iter()
        .filter_map(|e| match &e.op {
            EventOp::InputPressed(a) | EventOp::InputReleased(a) => Some(a.clone()),
            _ => None,
        })
        .collect();
    input_actions.sort();
    input_actions.dedup();
    let mut console_commands: Vec<String> = compiled
        .events
        .iter()
        .filter_map(|e| match &e.op {
            EventOp::ConsoleCommand(command) => Some(command.clone()),
            _ => None,
        })
        .collect();
    console_commands.sort();
    console_commands.dedup();

    let name = format!("{module}.{stem}");
    ComponentDef {
        name: stem.to_owned(),
        layout,
        fields: fields.clone(),
        functions,
        // The events it declares, as the registry described them for other graphs.
        events: registry
            .component(&name)
            .map(|c| c.events.clone())
            .unwrap_or_default(),
        vtable: VTABLE,
        graph: Some(Arc::new(GraphRuntime {
            name,
            begin_play: program.event(&EventOp::BeginPlay),
            tick: program.event(&EventOp::Tick),
            fixed_tick: program.event(&EventOp::FixedTick),
            end_play: program.event(&EventOp::EndPlay),
            program,
            fields,
            input_actions,
            console_commands,
            callables,
            orphans: std::sync::Mutex::new(Vec::new()),
        })),
        // Graph components stay serial: the VM keeps state the host does not own.
        parallel: false,
        requires: asset.requires.clone(),
        abi_minor: ackee_script_api::ACKEE_API_VERSION_MINOR,
    }
}

/// Builds a graph object in fresh memory: variables at their defaults.
///
/// # Safety
/// `object` must be an allocation of the type's layout holding no object.
pub(crate) unsafe fn construct(graph: &GraphRuntime, object: *mut u8, size: usize) {
    // SAFETY: caller contract; zeroed bytes are valid empty strings and arrays.
    unsafe { std::ptr::write_bytes(object, 0, size) };
    let state = Box::new(GraphObject {
        instance: graph.program.instantiate(),
        actions_down: HashMap::new(),
        entity: None,
    });
    for (field, value) in graph.fields.iter().zip(&state.instance.variables) {
        // SAFETY: the field lies within the object and holds a zeroed value of its type.
        let _ = unsafe {
            ackee_reflect::write(
                &field.ty,
                object.add(field.offset),
                &PropertyValue::from(value),
            )
        };
    }
    // SAFETY: the header word lies within the object.
    unsafe {
        object
            .cast::<*mut GraphObject>()
            .write_unaligned(Box::into_raw(state))
    };
}

/// Releases a graph object's fields and VM state. The latent engine calls its suspended runs
/// were waiting on are left on the runtime for the host to cancel.
///
/// # Safety
/// `object` must hold a live object built by [`construct`] for `graph`, not used afterwards.
pub(crate) unsafe fn destruct(graph: &GraphRuntime, object: *mut u8) {
    for field in &graph.fields {
        // SAFETY: caller contract.
        unsafe { ackee_reflect::release(&field.ty, object.add(field.offset)) };
    }
    // SAFETY: the header was written by `construct` and is freed once.
    let state = unsafe { Box::from_raw(object.cast::<*mut GraphObject>().read_unaligned()) };
    if let Some(entity) = state.entity {
        let waits = vm::waiting_natives(&graph.program, &state.instance);
        if !waits.is_empty() {
            let mut orphans = graph.orphans.lock().unwrap_or_else(|e| e.into_inner());
            orphans.extend(waits.into_iter().map(|(native, args)| OrphanedWait {
                entity,
                native,
                args,
            }));
        }
    }
}

/// Runs `f` with the object's VM state: variables whose fields changed since the last run are
/// read from the object first, and the ones the run changed are written back afterwards.
///
/// # Safety
/// `object` must be a live object of `graph`, not accessed elsewhere while `f` runs (the
/// host's active-object rule).
pub(crate) unsafe fn with_object<T>(
    graph: &GraphRuntime,
    object: *mut u8,
    entity: Entity,
    f: impl FnOnce(&mut GraphObject) -> T,
) -> T {
    // SAFETY: caller contract.
    let state = unsafe { &mut *object.cast::<*mut GraphObject>().read_unaligned() };
    state.entity = Some(entity);
    for (field, slot) in graph.fields.iter().zip(&mut state.instance.variables) {
        // SAFETY: the field lies within the live object.
        let ptr = unsafe { object.add(field.offset) };
        // SAFETY: as above.
        if !unsafe { holds(&field.ty, ptr, slot) } {
            // SAFETY: as above.
            *slot = Value::from(unsafe { ackee_reflect::read(&field.ty, ptr) });
        }
    }
    let result = f(state);
    for (field, now) in graph.fields.iter().zip(&state.instance.variables) {
        // SAFETY: the field lies within the live object.
        let ptr = unsafe { object.add(field.offset) };
        // SAFETY: as above; the value has the field's type.
        unsafe { store(&field.ty, ptr, now) };
    }
    result
}

/// Whether the field at `ptr` holds `value`, compared without allocating for scalars, vectors,
/// text and entities (bit for bit, so a NaN matches itself); other types are read.
///
/// # Safety
/// `ptr` must point at a live value of type `ty`.
unsafe fn holds(ty: &TypeDesc, ptr: *const u8, value: &Value) -> bool {
    // SAFETY: caller contract; unaligned reads make no assumption about the offset.
    unsafe {
        let floats = |v: &[f32]| {
            v.iter().enumerate().all(|(i, f)| {
                ptr.add(i * 4).cast::<f32>().read_unaligned().to_bits() == f.to_bits()
            })
        };
        match (ty, value) {
            (TypeDesc::Bool, Value::Bool(v)) => (ptr.read() != 0) == *v,
            (TypeDesc::I32, Value::I32(v)) | (TypeDesc::Enum(_), Value::Enum(v)) => {
                ptr.cast::<i32>().read_unaligned() == *v
            }
            (TypeDesc::I64, Value::I64(v)) => ptr.cast::<i64>().read_unaligned() == *v,
            (TypeDesc::U32, Value::U32(v)) => ptr.cast::<u32>().read_unaligned() == *v,
            (TypeDesc::U64, Value::U64(v)) => ptr.cast::<u64>().read_unaligned() == *v,
            (TypeDesc::F32, Value::F32(v)) => floats(&[*v]),
            (TypeDesc::F64, Value::F64(v)) => {
                ptr.cast::<f64>().read_unaligned().to_bits() == v.to_bits()
            }
            (TypeDesc::Vec2, Value::Vec2(v)) => floats(v),
            (TypeDesc::Vec3, Value::Vec3(v)) => floats(v),
            (TypeDesc::Vec4, Value::Vec4(v))
            | (TypeDesc::Quat, Value::Quat(v))
            | (TypeDesc::Color, Value::Color(v)) => floats(v),
            (TypeDesc::Mat4, Value::Mat4(v)) => floats(&v[..]),
            (TypeDesc::String, Value::String(v)) | (TypeDesc::Asset, Value::Asset(v)) => {
                ptr.cast::<ackee_reflect::raw::RawString>()
                    .read_unaligned()
                    .bytes()
                    == v.as_bytes()
            }
            (TypeDesc::Entity, Value::Entity(bits)) => {
                let index = ptr.cast::<u32>().read_unaligned();
                let generation = ptr.add(4).cast::<u32>().read_unaligned();
                ((u64::from(generation) << 32) | u64::from(index)) == *bits
            }
            _ => Value::from(ackee_reflect::read(ty, ptr)) == *value,
        }
    }
}

/// Writes `value` to the field at `ptr` if it differs: scalars and vectors directly (writing the
/// same bits again changes nothing, so they aren't compared first), everything else through
/// reflection when [`holds`] says it changed.
///
/// # Safety
/// `ptr` must point at a live value of type `ty`.
unsafe fn store(ty: &TypeDesc, ptr: *mut u8, value: &Value) {
    // SAFETY: caller contract; unaligned writes make no assumption about the offset.
    unsafe {
        match (ty, value) {
            (TypeDesc::Bool, Value::Bool(v)) => ptr.write(u8::from(*v)),
            (TypeDesc::I32, Value::I32(v)) | (TypeDesc::Enum(_), Value::Enum(v)) => {
                ptr.cast::<i32>().write_unaligned(*v);
            }
            (TypeDesc::I64, Value::I64(v)) => ptr.cast::<i64>().write_unaligned(*v),
            (TypeDesc::U32, Value::U32(v)) => ptr.cast::<u32>().write_unaligned(*v),
            (TypeDesc::U64, Value::U64(v)) => ptr.cast::<u64>().write_unaligned(*v),
            (TypeDesc::F32, Value::F32(v)) => ptr.cast::<f32>().write_unaligned(*v),
            (TypeDesc::F64, Value::F64(v)) => ptr.cast::<f64>().write_unaligned(*v),
            (TypeDesc::Vec2, Value::Vec2(v)) => ptr.cast::<[f32; 2]>().write_unaligned(*v),
            (TypeDesc::Vec3, Value::Vec3(v)) => ptr.cast::<[f32; 3]>().write_unaligned(*v),
            (TypeDesc::Vec4, Value::Vec4(v))
            | (TypeDesc::Quat, Value::Quat(v))
            | (TypeDesc::Color, Value::Color(v)) => ptr.cast::<[f32; 4]>().write_unaligned(*v),
            _ => {
                if !holds(ty, ptr, value) {
                    let _ = ackee_reflect::write(ty, ptr, &PropertyValue::from(value));
                }
            }
        }
    }
}

/// The lifecycle calls a graph object gets.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Lifecycle {
    BeginPlay,
    /// A frame: resume waiting events, input action events, then Tick.
    Tick(f32),
    FixedTick(f32),
    EndPlay,
}

fn report(graph: &GraphRuntime, entity: Entity, errors: impl IntoIterator<Item = RuntimeError>) {
    for error in errors {
        ackee_core::log::error!(target: "script", script = %graph.name, ?entity, %error, "graph error");
    }
}

/// Runs a lifecycle call on a graph object from a callback context.
///
/// # Safety
/// As for [`with_object`]; `host` is the context's host pointer.
pub(crate) unsafe fn run_lifecycle(
    graph: &GraphRuntime,
    object: *mut u8,
    host: *mut c_void,
    entity: Entity,
    call: Lifecycle,
) {
    let mut vm_host = GraphHost::new(host, entity, &graph.name);
    let program = &graph.program;
    // Lines typed for the graph's console commands, taken before the object runs: each fires
    // its command's event once, oldest first, on this tick (ABI 1.51). The command is
    // registered the first time, so the event needs no registering node.
    let typed: Vec<(usize, String)> = match &call {
        Lifecycle::Tick(_) if !graph.console_commands.is_empty() => {
            crate::api::with_host(host, Vec::new(), |_, world| {
                let mut typed = Vec::new();
                for command in &graph.console_commands {
                    crate::api_instruments::ensure_command(world, command);
                    let Some(event) = program.event(&EventOp::ConsoleCommand(command.clone()))
                    else {
                        continue;
                    };
                    while let Some((_, Some(args))) =
                        crate::api_instruments::next_command(world, command, None)
                    {
                        typed.push((event, args));
                    }
                }
                typed
            })
        }
        _ => Vec::new(),
    };
    let fire =
        |state: &mut GraphObject, host: &mut GraphHost, event: Option<usize>, args: &[Value]| {
            if let Some(event) = event
                && let Err(error) = vm::fire(program, &mut state.instance, host, event, args)
            {
                report(graph, entity, [error]);
            }
        };
    // SAFETY: caller contract.
    unsafe {
        with_object(graph, object, entity, |state| match call {
            Lifecycle::BeginPlay => fire(state, &mut vm_host, graph.begin_play, &[]),
            Lifecycle::EndPlay => fire(state, &mut vm_host, graph.end_play, &[]),
            Lifecycle::FixedTick(step) => {
                // Waits for the fixed step (`latent.WaitUntil`) resume first.
                report(
                    graph,
                    entity,
                    vm::fixed_tick(program, &mut state.instance, &mut vm_host),
                );
                fire(state, &mut vm_host, graph.fixed_tick, &[Value::F32(step)]);
            }
            Lifecycle::Tick(delta) => {
                report(
                    graph,
                    entity,
                    vm::tick(program, &mut state.instance, &mut vm_host, delta),
                );
                for action in &graph.input_actions {
                    let (pressed, down) = vm_host.action(action);
                    let was_down = state.actions_down.insert(action.clone(), down);
                    if pressed {
                        fire(
                            state,
                            &mut vm_host,
                            program.event(&EventOp::InputPressed(action.clone())),
                            &[],
                        );
                    }
                    if was_down == Some(true) && !down {
                        fire(
                            state,
                            &mut vm_host,
                            program.event(&EventOp::InputReleased(action.clone())),
                            &[],
                        );
                    }
                }
                for (event, args) in &typed {
                    fire(
                        state,
                        &mut vm_host,
                        Some(*event),
                        &[Value::String(args.as_str().into())],
                    );
                }
                fire(state, &mut vm_host, graph.tick, &[Value::F32(delta)]);
            }
        });
    }
}

/// Runs every event of the graph handling component event `component.event`.
///
/// # Safety
/// As for [`run_lifecycle`].
pub(crate) unsafe fn run_component_event(
    graph: &GraphRuntime,
    object: *mut u8,
    host: *mut c_void,
    entity: Entity,
    component: &str,
    event: &str,
    args: &[PropertyValue],
) {
    let program = &graph.program;
    let indices: Vec<usize> = program
        .graph()
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            matches!(&e.op, EventOp::Component { component: c, event: n } if c == component && n == event)
        })
        .map(|(i, _)| i)
        .collect();
    if indices.is_empty() {
        return;
    }
    let args: Vec<Value> = args.iter().map(Value::from).collect();
    let mut vm_host = GraphHost::new(host, entity, &graph.name);
    // SAFETY: caller contract.
    unsafe {
        with_object(graph, object, entity, |state| {
            for index in indices {
                if let Err(error) =
                    vm::fire(program, &mut state.instance, &mut vm_host, index, &args)
                {
                    report(graph, entity, [error]);
                }
            }
        });
    }
}

/// Continues a graph object's paused run (see `ackee_graph::vm::debug`). A runtime error
/// ends the run and is logged, like any other graph error.
///
/// # Safety
/// As for [`run_lifecycle`].
pub(crate) unsafe fn run_resume(
    graph: &GraphRuntime,
    object: *mut u8,
    host: *mut c_void,
    entity: Entity,
    mode: vm::StepMode,
) -> vm::Resumed {
    let mut vm_host = GraphHost::new(host, entity, &graph.name);
    // SAFETY: caller contract.
    unsafe {
        with_object(graph, object, entity, |state| {
            match vm::resume(&graph.program, &mut state.instance, &mut vm_host, mode) {
                Ok(resumed) => resumed,
                Err(error) => {
                    report(graph, entity, [error]);
                    vm::Resumed::Finished
                }
            }
        })
    }
}

/// A graph object's VM state.
///
/// # Safety
/// `object` must be a live object of `graph`'s type, with no run in progress.
pub(crate) unsafe fn object_state<'a>(object: *mut u8) -> &'a mut GraphObject {
    // SAFETY: caller contract: the header points at the object's state.
    unsafe { &mut *object.cast::<*mut GraphObject>().read_unaligned() }
}

/// Whether the graph has an event for component event `component.event`.
pub(crate) fn handles(graph: &GraphRuntime, component: &str, event: &str) -> bool {
    graph.program.graph().events.iter().any(|e| {
        matches!(&e.op, EventOp::Component { component: c, event: n } if c == component && n == event)
    })
}

/// Calls a graph function or custom event by name, returning its outputs.
///
/// # Safety
/// As for [`run_lifecycle`].
pub(crate) unsafe fn run_call(
    graph: &GraphRuntime,
    object: *mut u8,
    host: *mut c_void,
    entity: Entity,
    function: &str,
    args: &[Value],
) -> Result<Vec<Value>, String> {
    let callable = *graph
        .callables
        .get(function)
        .ok_or_else(|| format!("`{}` has no function `{function}`", graph.name))?;
    let mut vm_host = GraphHost::new(host, entity, &graph.name);
    let program = &graph.program;
    // SAFETY: caller contract.
    unsafe {
        with_object(graph, object, entity, |state| match callable {
            Callable::Function => {
                vm::call(program, &mut state.instance, &mut vm_host, function, args)
                    .map_err(|e| e.to_string())
            }
            Callable::Event(index) => {
                vm::fire(program, &mut state.instance, &mut vm_host, index, args)
                    .map(|()| Vec::new())
                    .map_err(|e| e.to_string())
            }
        })
    }
}

/// Runs a replicated variable's notify function and RepNotify events.
///
/// # Safety
/// As for [`run_lifecycle`].
pub(crate) unsafe fn run_notify(
    graph: &GraphRuntime,
    object: *mut u8,
    host: *mut c_void,
    entity: Entity,
    field: &str,
) {
    let mut vm_host = GraphHost::new(host, entity, &graph.name);
    // SAFETY: caller contract.
    unsafe {
        with_object(graph, object, entity, |state| {
            if let Err(error) =
                vm::notify_replicated(&graph.program, &mut state.instance, &mut vm_host, field)
            {
                report(graph, entity, [error]);
            }
        });
    }
}

/// The engine as a graph's VM sees it, through a callback context's host pointer.
pub(crate) struct GraphHost<'a> {
    host: *mut c_void,
    entity: Entity,
    component: &'a str,
}

impl<'a> GraphHost<'a> {
    pub(crate) fn new(host: *mut c_void, entity: Entity, component: &'a str) -> Self {
        Self {
            host,
            entity,
            component,
        }
    }

    fn target(&self, bits: u64) -> Entity {
        if bits == 0 {
            self.entity
        } else {
            Entity::from_bits(bits)
        }
    }

    /// Whether an input action was pressed this frame, and whether it is down.
    fn action(&self, action: &str) -> (bool, bool) {
        let (ptr, len) = (action.as_ptr().cast(), action.len());
        // SAFETY: `host` is a live callback host pointer and the name is valid for the call.
        unsafe {
            (
                (crate::api::HOST_API.action_pressed)(self.host, ptr, len),
                (crate::api::HOST_API.action_down)(self.host, ptr, len),
            )
        }
    }
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

/// A graph object reachable for a call: its runtime and memory, marked active.
struct Reached {
    graph: Arc<GraphRuntime>,
    object: *mut u8,
}

impl vm::Host for GraphHost<'_> {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        let args: Vec<PropertyValue> = args.iter().map(PropertyValue::from).collect();
        let native =
            crate::natives::find(name).ok_or_else(|| format!("no engine function `{name}`"))?;
        native.desc.check_args(&args)?;
        match native.call {
            crate::natives::NativeCall::World(call) => {
                with_host(self.host, Err("no world".to_owned()), |_, world| {
                    call(world, &args).map(|v| v.map(Value::from))
                })
            }
            // SAFETY: `host` is the live host pointer of the callback running this graph.
            crate::natives::NativeCall::Context(call) => unsafe {
                call(self.host, self.entity, &args).map(|v| v.map(Value::from))
            },
        }
    }

    fn call_component(
        &mut self,
        target: u64,
        component: &str,
        function: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, String> {
        let entity = self.target(target);
        // A graph component runs directly, with every output; others go through the engine.
        let reached = with_host(self.host, Ok(None), |state, world| {
            // SAFETY: the host outlives every callback it runs.
            let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
                return Ok(None);
            };
            let Ok(qualified) = script_host.resolve_type(component) else {
                return Ok(None);
            };
            let Some((graph, object)) = script_host.graph_object(world, entity, &qualified) else {
                return Ok(None);
            };
            if state.active_objects.contains(&object) {
                return Err(format!(
                    "`{qualified}` is running a callback and can't be called through the engine"
                ));
            }
            state.active_objects.push(object);
            Ok(Some(Reached { graph, object }))
        })?;
        if let Some(reached) = reached {
            // SAFETY: the object is live and marked active for the call.
            let result = unsafe {
                run_call(
                    &reached.graph,
                    reached.object,
                    self.host,
                    entity,
                    function,
                    args,
                )
            };
            with_host(self.host, (), |state, _| {
                state.active_objects.retain(|&o| o != reached.object);
            });
            return result;
        }
        let values: Vec<PropertyValue> = args.iter().map(PropertyValue::from).collect();
        let abi: Vec<AckeeValue> = values
            .iter()
            .map(crate::values::to_abi_value)
            .collect::<Option<_>>()
            .ok_or_else(|| format!("`{function}` takes values that can't be passed"))?;
        let returns = with_host(self.host, None, |state, _| {
            // SAFETY: the host outlives every callback it runs.
            let script_host = unsafe { state.script_host.as_ref() }?;
            let qualified = script_host.resolve_type(component).ok()?;
            script_host
                .functions(&qualified)
                .into_iter()
                .find(|f| f.name == function)
                .map(|f| f.returns)
        })
        .flatten();
        // SAFETY: a zeroed value is a valid "no result".
        let mut out: AckeeValue = unsafe { std::mem::zeroed() };
        // SAFETY: `host` is live, the strings and arguments outlive the call, `out` is writable.
        let status = unsafe {
            crate::api_reflect::call_function(
                self.host,
                to_abi_entity(entity),
                abi_str(component),
                abi_str(function),
                abi.as_ptr(),
                abi.len() as u32,
                &mut out,
            )
        };
        if status != ACKEE_OK {
            return Err(format!("calling `{component}.{function}` failed"));
        }
        Ok(match returns {
            // SAFETY: results are never strings.
            Some(ty) => unsafe { crate::values::from_abi_value(&out, &ty) }
                .map(|v| vec![Value::from(v)])
                .unwrap_or_default(),
            None => Vec::new(),
        })
    }

    fn call_library(
        &mut self,
        library: &str,
        function: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, String> {
        let program = with_host(self.host, None, |state, _| {
            // SAFETY: the host outlives every callback it runs.
            let script_host = unsafe { state.script_host.as_ref() }?;
            script_host.graph_libraries.get(library).cloned()
        })
        .ok_or_else(|| format!("no function library `{library}`"))?;
        let mut instance = program.instantiate();
        vm::call(&program, &mut instance, self, function, args).map_err(|e| e.to_string())
    }

    fn get_field(&mut self, target: u64, component: &str, field: &str) -> Result<Value, String> {
        let entity = self.target(target);
        with_host(self.host, Err("no world".to_owned()), |state, world| {
            // SAFETY: the host outlives every callback it runs.
            let script_host = unsafe { state.script_host.as_ref() }.ok_or("no host")?;
            if let Some((object, desc)) =
                script_host.field_location(world, entity, component, field)
            {
                if state.active_objects.contains(&object) {
                    return Err(format!(
                        "`{component}` is running a callback; read its field from itself"
                    ));
                }
                // SAFETY: the field lies within the live, inactive object.
                return Ok(Value::from(unsafe {
                    ackee_reflect::read(&desc.ty, object.add(desc.offset))
                }));
            }
            world
                .resource::<EngineComponents>()
                .and_then(|registry| registry.get_field(world, entity, component, field))
                .map(Value::from)
                .ok_or_else(|| format!("entity has no `{component}.{field}`"))
        })
    }

    fn set_field(
        &mut self,
        target: u64,
        component: &str,
        field: &str,
        value: &Value,
    ) -> Result<(), String> {
        let entity = self.target(target);
        let value = PropertyValue::from(value);
        with_host(self.host, Err("no world".to_owned()), |state, world| {
            // SAFETY: the host outlives every callback it runs.
            let script_host = unsafe { state.script_host.as_ref() }.ok_or("no host")?;
            if let Some((object, desc)) =
                script_host.field_location(world, entity, component, field)
            {
                if state.active_objects.contains(&object) {
                    return Err(format!(
                        "`{component}` is running a callback; set its field from itself"
                    ));
                }
                // SAFETY: the field lies within the live, inactive object.
                return unsafe { ackee_reflect::write(&desc.ty, object.add(desc.offset), &value) }
                    .map_err(|e| e.to_string());
            }
            let registry = world
                .remove_resource::<EngineComponents>()
                .ok_or_else(|| format!("entity has no `{component}.{field}`"))?;
            let result = registry.set_field(world, entity, component, field, value);
            world.insert_resource(registry);
            result
        })
    }

    fn has_authority(&mut self, target: u64) -> bool {
        // SAFETY: `host` is a live callback host pointer.
        unsafe {
            (crate::api::HOST_API.net_has_authority)(self.host, to_abi_entity(self.target(target)))
        }
    }

    fn is_locally_controlled(&mut self, target: u64) -> bool {
        // SAFETY: as above.
        unsafe {
            (crate::api::HOST_API.net_is_locally_controlled)(
                self.host,
                to_abi_entity(self.target(target)),
            )
        }
    }

    fn is_server(&mut self) -> bool {
        // SAFETY: as above.
        unsafe { (crate::api::HOST_API.net_is_server)(self.host) }
    }

    fn call_rpc(
        &mut self,
        target: u64,
        component: Option<&str>,
        function: &str,
        args: &[Value],
    ) -> Result<bool, String> {
        let entity = self.target(target);
        let component = component.unwrap_or(self.component).to_owned();
        let values: Vec<PropertyValue> = args.iter().map(PropertyValue::from).collect();
        let abi: Vec<AckeeValue> = values
            .iter()
            .map(crate::values::to_abi_value)
            .collect::<Option<_>>()
            .ok_or_else(|| format!("`{function}` takes values that can't be sent"))?;
        let mut run_here = false;
        // SAFETY: `host` is live, the strings and arguments outlive the call.
        let status = unsafe {
            crate::api_reflect::net_call_rpc(
                self.host,
                to_abi_entity(entity),
                abi_str(&component),
                abi_str(function),
                abi.as_ptr(),
                abi.len() as u32,
                &mut run_here,
            )
        };
        if status == ACKEE_OK {
            Ok(run_here)
        } else {
            Err(format!("the RPC `{component}.{function}` was refused"))
        }
    }

    fn emit_event(&mut self, event: &str, args: &[Value]) -> Result<(), String> {
        let entity = self.entity;
        let component = self.component.to_owned();
        let args: Vec<PropertyValue> = args.iter().map(PropertyValue::from).collect();
        crate::api::with_host(self.host, Err("no host".to_owned()), |state, _| {
            state.events.push(crate::ScriptEvent {
                entity,
                component,
                name: event.to_owned(),
                args,
            });
            Ok(())
        })
    }

    fn bind_event(
        &mut self,
        bind: bool,
        source: u64,
        _component: &str,
        event: &str,
        handler: &str,
    ) -> Result<(), String> {
        let binding = crate::EventBinding {
            source: self.target(source),
            event: event.to_owned(),
            listener: self.entity,
            component: self.component.to_owned(),
            function: handler.to_owned(),
        };
        crate::api::with_host(self.host, Err("no host".to_owned()), |state, world| {
            // SAFETY: the host outlives every callback it runs.
            let Some(script_host) = (unsafe { state.script_host.as_ref() }) else {
                return Err("no host".to_owned());
            };
            if !bind {
                state
                    .requests
                    .push(crate::api::HostRequest::Unbind(binding));
                return Ok(());
            }
            let binding = script_host
                .check_binding(world, binding)
                .map_err(|e| e.to_string())?;
            state.requests.push(crate::api::HostRequest::Bind(binding));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_graphs_are_not_module_components() {
        let dir = std::env::temp_dir().join(format!("ackee_graph_files_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("poses")).unwrap();
        for name in [
            "Door.graph.ron",
            "poses/Helpers.graph.ron",
            "Locomotion.animgraph.ron",
            "poses/Upper.animgraph.ron",
            "notes.txt",
        ] {
            std::fs::write(dir.join(name), "(version: 1, kind: Component)").unwrap();
        }
        let found: Vec<String> = graph_files(&dir)
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(found, ["Door.graph.ron", "Helpers.graph.ron"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
