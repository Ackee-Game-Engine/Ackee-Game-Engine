//! Loads gameplay modules (C++ or Rust shared libraries speaking the Ackee C ABI, and graph
//! modules: directories of visual scripts the host compiles and runs itself), attaches their
//! components to entities, runs their callbacks, and hot-reloads them when their files change
//! on disk.
//!
//! # Object model
//! Script components live on the heap. The host allocates each object and the
//! module constructs it in place; the ECS stores only a small `ScriptSlot`
//! (object pointer + type record). Objects are therefore never moved by byte
//! copies, which keeps C++ classes with vtables or self-referential members safe,
//! and lets a reload replace an object's code while its entity stays put.
//!
//! # Hot reload
//! 1. Load and validate a fresh copy of the library (the old one keeps running if this fails).
//! 2. Capture every instance's reflected properties, then destroy the old objects.
//! 3. Swap the type records to the new code and unload the old library.
//! 4. Construct new objects and restore properties by name and type.
#![expect(
    unsafe_code,
    reason = "loads game modules and calls them through the C ABI"
)]

mod abi_table;
mod api;
mod api_action;
mod api_agents;
mod api_animators;
mod api_audio;
mod api_characters;
mod api_connection;
mod api_crowd_agents;
mod api_debug;
mod api_destruction;
mod api_display;
mod api_frameworks;
mod api_full_body;
mod api_game_rules;
mod api_gameplay;
mod api_graphics;
mod api_hierarchy;
mod api_input;
mod api_instruments;
mod api_latency;
mod api_media;
mod api_mix_desk;
mod api_nav;
mod api_net;
mod api_online;
mod api_physics;
mod api_players;
mod api_privacy;
mod api_procedural;
mod api_ragdoll;
mod api_reactivity;
pub use api_reactivity::{ObserverCall, PendingObserverCalls, ScriptObserver, ScriptObservers};
mod api_cinematics;
mod api_meshes;
mod api_reflect;
mod api_render_extras;
mod api_scenes;
mod api_servers;
mod api_spawn_with;
mod api_splines;
pub use api_meshes::{
    RuntimeMaterial, RuntimeMaterialSource, RuntimeMesh, RuntimeMeshData, RuntimeMeshOf,
    RuntimeMeshes, RuntimeSubmesh, check_mesh, undress as undress_runtime_mesh,
};
pub use api_spawn_with::{FieldOverride, PrefabOverrides};
mod api_storefront;
mod api_synth;
pub use api_instruments::{CommandQueue, ModuleCommand, ModuleConsole, push_command};
pub use api_online::LobbySearchResults;
pub use api_storefront::TestState;
mod api_components;
mod api_events;
mod api_ground;
mod api_rules;
mod api_sky;
mod api_terraform;
mod api_terrain;
mod api_terrain_gen;
pub use api_ground::WorldBounds;
mod api_overlays;
pub use api_overlays::{Overlay, Overlays};
mod api_roads;
pub use api_roads::{
    RoadData, RoadJunctionData, Roads, clear_roads, load_junction, load_road, save_roads,
    update_roads,
};
mod api_road_networks;
pub use api_road_networks::{
    RoadNetworkData, RoadNetworks, clear_road_networks, load_road_network, load_saved_network,
    prepare_road_network, save_road_network, save_road_networks, update_road_networks,
};
mod api_dynamics;
pub use api_dynamics::{
    DrivetrainData, VEHICLE_DAMAGED, VehicleAidsData, VehicleDamageData, load_vehicle,
    save_vehicle, show_vehicle_data, take_vehicle_data,
};
mod api_drivers;
pub use api_drivers::{
    DriverAgentData, DrivingLineData, load_driver_agent, load_driving_line, save_driver_agent,
    save_driving_line, shift_driving_lines, update_drivers,
};
mod api_deform;
pub use api_deform::{
    CameOff, DEFORM_DENT, DEFORM_PART_OFF, Deformable, DeformableData, Dented, find_parts,
    hit as deform_hit, load_deformable, save_deformable,
};
mod api_assembly;
pub use api_assembly::{
    Assembly, AssemblyData, EngineModelData, PART_FAILED, PartModel, SETUP, VehicleSetupData,
    load_assembly, models_of, save_assembly, show_assemblies, show_vehicle_setup,
    take_vehicle_setup, wear_assemblies,
};
mod api_livery;
pub use api_livery::{Livery, LiveryPictures, load_livery, save_livery};
mod api_building;
pub use api_building::{SnapPoints, set_snap_points};
mod api_content;
pub use api_content::WorldContent;
mod api_gates;
pub use api_gates::{
    GATE_PASS, GateData, WorldGates, clear_gates, load_gate, load_gate_progress, save_gate,
    save_gate_progress, shift_gates, update_gates,
};
mod api_traffic;
pub use api_traffic::{
    ScheduledRouteData, TrafficCar, TrafficDriverData, WorldTraffic, clear_lanes, load_driver,
    load_lanes, own_lanes, save_driver, save_lanes, shift_traffic, traffic_hash, update_traffic,
};
mod api_tunnels;
pub use api_tunnels::{
    TunnelData, Tunnels, clear_tunnels, load_tunnel, save_tunnels, update_tunnels,
};
mod api_text;
mod api_time;
mod api_two_d;
mod api_ui;
mod api_ui_designer;
pub use api_ui::CaptionRequests;
pub use api_ui_designer::UiLayouts;
mod api_data;
mod api_far_field;
mod api_vehicles;
mod api_water;
mod api_water_bodies;
pub use api_water_bodies::{
    SheetOf, WaterBodies, WaterBodyData, clear_poured_water, load_placed_water, load_poured_water,
    save_placed_water, save_poured_water, update_water_bodies, water_ground_changed,
};
mod api_weather;
mod api_weather_map;
mod api_world_origin;
mod bindings;
mod data;
mod data_rules;
pub use data_rules::{DataRuleStatus, RuleFunction};
mod debug_shapes;
mod host_data;
pub use host_data::{EngineField, EngineTerm, SystemSummary};
mod error;
mod graph;
mod module;
mod module_commands;
mod natives;
mod systems;
pub use natives::{Coverage, graph_nodes_reference, graph_nodes_reference_path};
pub use natives_api::shift_latent_moves;

/// How graphs reach each call of the scripting ABI, in the ABI table's order (Phase 36f): the
/// same for every host, so tools can ask without one.
pub fn graph_coverage() -> Vec<Coverage> {
    natives::coverage()
}
mod natives_abi151;
mod natives_api;
mod natives_context;
mod slot;
mod types;
mod values;

use std::alloc::Layout;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{ComponentDescriptor, ComponentId, Entity, World};
use ackee_reflect::{
    EventDesc, FieldDesc, FieldFlags, FunctionDesc, FunctionFlags, PropertySnapshot, PropertyValue,
    TypeDesc,
};
use ackee_script_api::{ACKEE_OK, AckeeEntity, AckeeInvokeFn, AckeeValue};

pub use ackee_script_api as ffi;
pub use api_terrain::{TerrainSample, terrain_sample};
pub use bindings::{DESTROYED_EVENT, ENTITY_COMPONENT, EventBinding, NET_COMPONENT};
pub use error::ScriptError;
pub use module::{Language, ModuleInfo, ModuleTest};

use api::HostState;
use module::{ComponentDef, LoadedLibrary};
use slot::{ScriptSlot, ScriptType};

/// An event emitted by gameplay code (see `AckeeApi::event_emit`).
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptEvent {
    pub entity: Entity,
    /// The qualified type (`module.Type`) of the component that declares the event.
    pub component: String,
    pub name: String,
    pub args: Vec<PropertyValue>,
}

type EventHandler = Box<dyn FnMut(&ScriptEvent) + Send + Sync>;

/// A component function located on a live object, ready to call.
pub(crate) struct PreparedCall {
    pub(crate) object: *mut u8,
    pub(crate) desc: FunctionDesc,
    pub(crate) invoke: AckeeInvokeFn,
    /// Set when the component is a graph: the host runs the function itself.
    pub(crate) graph: Option<Arc<graph::GraphRuntime>>,
    /// The ABI minor the component's module was built against.
    pub(crate) abi_minor: u32,
}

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
    /// Data component values moved into a changed layout (Phase 26).
    pub data_migrated: usize,
    /// Fields a reload added to data components (`module.Type.field`), which took their
    /// defaults, and the ones it dropped.
    pub fields_added: Vec<String>,
    pub fields_dropped: Vec<String>,
}

struct Module {
    info: ModuleInfo,
    source_path: PathBuf,
    library: LoadedLibrary,
    modified: Option<SystemTime>,
    /// Linked into the executable: no file to watch or reload.
    linked: bool,
    /// A graph module: the directory of its `*.graph.ron` files.
    graph_dir: Option<PathBuf>,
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
    /// Events delivered since the start of the last frame update.
    events: Vec<ScriptEvent>,
    event_handlers: Vec<(String, EventHandler)>,
    /// Debounce before reloading a changed file, so a linker can finish writing it.
    pub reload_settle_time: Duration,
    /// Answers the input API per entity before the local input map does (networking).
    input_source: Option<Box<dyn EntityInputSource>>,
    /// Decides where calls to RPC-flagged functions run (networking).
    function_router: Option<Box<dyn FunctionRouter>>,
    /// Answers the ABI 1.14 character calls (see [`CharacterApi`]).
    character_api: Option<Box<dyn CharacterApi>>,
    /// Answers the ABI 1.15 weather, clock and looping-sound calls (see [`WeatherApi`]).
    weather_api: Option<Box<dyn WeatherApi>>,
    action_api: Option<Box<dyn ActionApi>>,
    agent_api: Option<Box<dyn AgentApi>>,
    connection_api: Option<Box<dyn ConnectionApi>>,
    /// The requirements modules' components declare (ABI 1.49), met or pending.
    declared: Vec<api_reactivity::Declared>,
    destruction_api: Option<Box<dyn DestructionApi>>,
    render_extras_api: Option<Box<dyn RenderExtrasApi>>,
    synth_api: Option<Box<dyn SynthApi>>,
    full_body_api: Option<Box<dyn FullBodyApi>>,
    reactivity_api: Option<Box<dyn ReactivityApi>>,
    /// The engine components modules may name as query terms (Phase 26, 67a).
    pub(crate) engine_terms: Vec<host_data::EngineTerm>,
    crowd_agents_api: Option<Box<dyn CrowdAgentsApi>>,
    world_partition_api: Option<Box<dyn WorldPartitionApi>>,
    text_api: Option<Box<dyn TextApi>>,
    game_rules_api: Option<Box<dyn GameRulesApi>>,
    spline_api: Option<Box<dyn SplineApi>>,
    procedural_api: Option<Box<dyn ProceduralApi>>,
    asset_api: Option<Box<dyn AssetApi>>,
    /// What the engine frees for each entity a script despawns (see
    /// [`ScriptHost::set_despawn_cleanup`]).
    despawn_cleanup: Option<DespawnCleanup>,
    /// Function libraries of graph modules, by name.
    graph_libraries: HashMap<String, Arc<ackee_graph::vm::Program>>,
    /// The assets of loaded graph modules by the name graphs use for them, with their module.
    graph_assets: HashMap<String, (String, ackee_graph::GraphAsset)>,
    /// Delivered events some graph handles, run at the start of the next update.
    graph_events: Vec<ScriptEvent>,
    /// Parallel types already warned about reaching outside the subset, so the message is
    /// once per type rather than once per entity per frame.
    warned_parallel: std::collections::HashSet<String>,
    /// Functions bound to other entities' events (ABI 1.25), in the order they were bound.
    bindings: Vec<EventBinding>,
    /// Calls those bindings queued, run at the start of the next update.
    bound_calls: Vec<bindings::BoundCall>,
    /// Data components (ABI 1.52), live and retired; a retired one keeps its component id.
    data_types: Vec<data::DataType>,
    data_by_name: HashMap<String, usize>,
    /// Module resources (ABI 1.52).
    resource_types: Vec<data::ResourceType>,
    resource_by_name: HashMap<String, usize>,
    /// Module systems (ABI 1.52), in the order the schedule is given them.
    systems: Vec<systems::ModuleSystem>,
    /// Modules' own functions (ABI 1.59), by `module.name`, which data rules call.
    module_functions: std::collections::BTreeMap<String, data_rules::ModuleFunction>,
    /// The scene's rules file (ADR 0159).
    data_rules: data_rules::DataRules,
}

/// Input for a script's entity from somewhere other than this machine's devices: on a
/// server, the commands of the client that owns the entity. `None` means "ask the local
/// input map", as for entities nobody remote controls.
pub trait EntityInputSource: Send + Sync + std::fmt::Debug {
    fn action_down(&self, world: &World, entity: Entity, action: &str) -> Option<bool>;
    fn action_pressed(&self, world: &World, entity: Entity, action: &str) -> Option<bool>;
    fn axis(&self, world: &World, entity: Entity, axis: &str) -> Option<f32>;
}

/// Where a call to a function flagged as an RPC runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallRoute {
    /// Here, as a plain call.
    Local,
    /// On another machine only: the router sent it, and the call has no result here.
    Remote,
    /// Here, and the router sent it to other machines too (a multicast on a server).
    LocalAndRemote,
    /// Nowhere, for this reason.
    Denied(String),
}

/// Decides where calls to functions flagged `server`, `client` or `multicast` go, and sends
/// the ones that run elsewhere. Without a router (standalone play) every call runs here;
/// plain functions never ask it.
pub trait FunctionRouter: Send + Sync + std::fmt::Debug {
    /// `component` is the qualified type name; `args` already match the parameters.
    fn route(
        &self,
        world: &mut World,
        entity: Entity,
        component: &str,
        function: &FunctionDesc,
        args: &[PropertyValue],
    ) -> CallRoute;
}

/// A value an animation-graph parameter can hold, in the shapes the ABI carries by value.
///
/// The same set as the engine's own `ParameterValue`; it is repeated here because the character
/// systems live in a crate that depends on this one, so the ABI side cannot name their types.
#[derive(Debug, Clone, PartialEq)]
pub enum CharacterParameter {
    Bool(bool),
    Int(i32),
    Float(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    /// Text, and the name of an enumerator.
    Text(String),
}

/// What one of a character's feet is doing (ABI 1.24's `foot_state`), in the engine's terms.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FootState {
    /// Pinned where it planted.
    pub locked: bool,
    /// Where it is pinned, in world space; zero while it is not.
    pub pinned_at: Vec3,
    /// How far it rolled onto its ball at the last fixed step, radians.
    pub toe_roll: f32,
    /// The ratio its stride is scaled by along the direction of travel.
    pub stride_ratio: f32,
    /// The `ACKEE_FOOT_*` features on for it.
    pub features: u32,
}

/// The character systems (animation graphs, rigs, sockets, blendshapes, faces and variants) and
/// the weather their hair and clothes feel, as the ABI 1.14 calls need them.
///
/// The wind is here rather than behind a bridge of its own because it is here for the same
/// reason everything else is — it lives in `ackee_engine` and this crate cannot reach it — and
/// because what it blows on is a character's hair and a character's skirt. A second trait with
/// two methods on it would be a second name for one mechanism.
///
/// **Why a trait.** Those systems live in `ackee_engine`, which depends on this crate to run
/// scripts at all, so this crate cannot call them directly and a shared crate would have to
/// carry the whole animation stack. The engine installs an implementation with
/// [`ScriptHost::set_character_api`] once, the same way it installs an
/// [`EntityInputSource`] for networked input, and every ABI 1.14 call goes through it.
///
/// Without one installed, every call answers exactly as it does for an entity that has none of
/// those components: `false`, `None` or zero. That is deliberate — a host that cannot reach the
/// character systems must not look different from a character that has not got them.
///
/// Every method works on the simulation alone. None of them may read the renderer, so a
/// `--simulate` run and a windowed one do the same thing.
pub trait CharacterApi: Send + Sync + std::fmt::Debug {
    /// Sets a parameter of the entity's animation graph. False for an entity with no graph, a
    /// name the graph has not got, and a value of the wrong type.
    fn set_parameter(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        value: CharacterParameter,
    ) -> bool;
    /// A parameter of the entity's animation graph.
    fn parameter(&self, world: &World, entity: Entity, name: &str) -> Option<CharacterParameter>;
    /// Swaps the graph the entity plays, keeping its clips.
    fn play_graph(&self, world: &mut World, entity: Entity, path: &str) -> bool;
    /// The state one of the graph's machines is in, once a tick has reached it.
    fn current_state(&self, world: &World, entity: Entity, machine: &str) -> Option<String>;
    /// How many clip events the entity's graph fired during its most recent evaluation.
    ///
    /// Reading takes nothing away: the list stands until that entity's graph is evaluated again,
    /// so every component that polls this entity in the same step sees the same events.
    fn animation_event_count(&self, world: &World, entity: Entity) -> usize;
    /// One of those events as (clip, name), by its place in the order they fired. `None` for an
    /// entity with no graph and for an index past the count.
    ///
    /// It hands back owned strings rather than borrowing, because the trait object cannot promise
    /// where the engine keeps them and the ABI copies into the caller's buffers anyway.
    fn animation_event(
        &self,
        world: &World,
        entity: Entity,
        index: usize,
    ) -> Option<(String, String)>;
    /// Points a rig chain at a world-space position, and at a rotation where one is given.
    fn ik_set_target(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool;
    fn ik_clear_target(&self, world: &mut World, entity: Entity, chain: &str) -> bool;
    /// Puts a chain's end on another entity's socket and keeps it there as both move.
    fn ik_set_target_socket(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        other: Entity,
        socket: &str,
        weight: f32,
    ) -> bool;
    fn look_at(
        &self,
        world: &mut World,
        entity: Entity,
        chain: &str,
        target: Vec3,
        weight: f32,
    ) -> bool;
    fn clear_look_at(&self, world: &mut World, entity: Entity, chain: &str) -> bool;
    fn set_foot_placement(&self, world: &mut World, entity: Entity, enabled: bool) -> bool;
    /// Turns `ACKEE_FOOT_*` features on or off for the foot on the leg `foot` names, or for
    /// every foot when it is `None` (ABI 1.24). False, changing nothing, for an entity with no
    /// rig, a foot it has not got, unknown bits, and toe roll where there are no toes.
    fn set_foot_features(
        &self,
        world: &mut World,
        entity: Entity,
        foot: Option<&str>,
        features: u32,
        enabled: bool,
    ) -> bool {
        let _ = (world, entity, foot, features, enabled);
        false
    }
    /// What the foot on the leg `foot` names is doing. `None` for an entity with no rig and a
    /// foot the rig has not got.
    fn foot_state(&self, world: &World, entity: Entity, foot: &str) -> Option<FootState> {
        let _ = (world, entity, foot);
        None
    }
    /// A socket's world-space position and rotation, from the pose after everything that
    /// changes it. The name is a joint of the skeleton or a socket the character file names.
    fn socket_transform(&self, world: &World, entity: Entity, name: &str) -> Option<(Vec3, Quat)>;
    /// Holds a blendshape at a weight by the target's own name; a negative weight releases it.
    fn set_morph_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool;
    /// The weight a blendshape is at, whatever set it; zero when there is no such target.
    fn morph_weight(&self, world: &World, entity: Entity, name: &str) -> f32;
    /// Holds one ARKit shape of the entity's face at a weight; a negative weight releases it.
    fn set_face_weight(&self, world: &mut World, entity: Entity, name: &str, weight: f32) -> bool;
    fn play_face_performance(
        &self,
        world: &mut World,
        entity: Entity,
        path: &str,
        looping: bool,
    ) -> bool;
    fn stop_face(&self, world: &mut World, entity: Entity) -> bool;
    /// Wears one of the model's material variants.
    fn set_variant(&self, world: &mut World, entity: Entity, name: &str) -> bool;
    /// Sets the wind every groom and every garment feels, in metres a second, world space.
    /// False for a vector that is not finite; the wind is then unchanged.
    fn set_wind(&self, world: &mut World, wind: [f32; 3]) -> bool;
    /// The wind in force, which is still air where nothing has set any.
    fn wind(&self, world: &World) -> [f32; 3];

    // ----- ABI 1.51: the animators' calls (Phase 80) -----------------------------------------

    /// A float curve's value as of the entity's graph's last tick; `None` for an entity with no
    /// graph and a curve no playing clip carries.
    fn animation_curve(&self, world: &World, entity: Entity, name: &str) -> Option<f32> {
        let _ = (world, entity, name);
        None
    }
    /// Whether the notify state `state` is open on the entity's graph (begun and not ended as of
    /// its last tick). False for an entity with no graph.
    fn animation_notify_active(&self, world: &World, entity: Entity, state: &str) -> bool {
        let _ = (world, entity, state);
        false
    }
    /// Links one of the character file's layers. False for no graph and a layer the file has
    /// not got.
    fn link_animation_layer(&self, world: &mut World, entity: Entity, layer: &str) -> bool {
        let _ = (world, entity, layer);
        false
    }
    /// Unlinks a linked layer. False for no graph and a layer that is not linked.
    fn unlink_animation_layer(&self, world: &mut World, entity: Entity, layer: &str) -> bool {
        let _ = (world, entity, layer);
        false
    }
    /// Warps the entity's root motion onto `position` over the next `seconds`. False for no
    /// graph, root motion off, an empty name, values not finite and `seconds` not above zero.
    fn set_warp_target(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        position: [f32; 3],
        seconds: f32,
    ) -> bool {
        let _ = (world, entity, name, position, seconds);
        false
    }
    /// Stops a warp. False for no graph and a name that is not set.
    fn clear_warp(&self, world: &mut World, entity: Entity, name: &str) -> bool {
        let _ = (world, entity, name);
        false
    }
    /// The first motion-matching node's choice on the graph's last tick. The first ask starts
    /// recording the entity's ticks, so it answers from the next one. `None` for no graph, no
    /// motion-matching node, and until then.
    fn motion_match_state(&self, world: &mut World, entity: Entity) -> Option<MatchState> {
        let _ = (world, entity);
        None
    }
}

/// What a graph's first motion-matching node chose on a tick (ABI 1.51's
/// `animation_match_state`), in the engine's terms.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MatchState {
    /// The clip it plays after the tick, and seconds into it.
    pub clip: String,
    pub time: f32,
    /// The cheapest candidate's cost on a tick it searched; 0 on one it did not.
    pub cost: f32,
    pub searched: bool,
    pub switched: bool,
}

/// What the engine answers the ABI 1.51 procedural calls with (Phases 79c and 79d): a runtime
/// volume and the cells it has made are components of `ackee_engine`'s. Installed as
/// [`ActionApi`] is; without one, every entity answers as one that is not a runtime volume.
/// Positions are the world's, in metres.
pub trait ProceduralApi: Send + Sync + std::fmt::Debug {
    /// The cells the volume holds and each one's output hash, in cell order; `None` for an
    /// entity that is not a runtime volume.
    fn cells(&self, world: &World, volume: Entity) -> Option<Vec<((i32, i32), u64)>>;
    /// Gives the volume the cells to hold, in order (`Some`), or hands it back to the streaming
    /// sources (`None`). False for an entity that is not a runtime volume.
    fn request_cells(
        &self,
        world: &mut World,
        volume: Entity,
        cells: Option<Vec<(i32, i32)>>,
    ) -> bool;
    /// The volume's spawned instances within `radius` of `center`, nearest first; `None` for an
    /// entity that is not a runtime volume.
    fn instances_near(
        &self,
        world: &World,
        volume: Entity,
        center: [f32; 3],
        radius: f32,
    ) -> Option<Vec<Entity>>;
    /// The key of the point a generated instance stands on; `None` for an entity that is not
    /// one.
    fn point_key(&self, world: &World, entity: Entity) -> Option<u64>;
    /// Adds a `Removed(key)` edit to the volume; answers the instance to despawn when its cell
    /// is held (`Some(None)` when it is not). `None` for an entity that is not a runtime volume.
    fn remove(&self, world: &mut World, volume: Entity, key: u64) -> Option<Option<Entity>>;
}

/// One field of the weather, in the order [`WeatherApi`] and the ABI's `AckeeWeather` carry
/// them.
///
/// A copy of `ackee_engine::weather::WeatherField` under the name this crate can see, in the
/// same spirit as [`CharacterParameter`]: the engine's enum is defined below this crate in the
/// dependency graph, and a shared crate to hold ten names in would cost more than the ten
/// names do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeatherField {
    CloudCover,
    PrecipitationIntensity,
    Wetness,
    SnowCover,
    FogDensity,
    WindDirection,
    WindSpeed,
    WindGustiness,
    LightningRate,
    Temperature,
}

impl WeatherField {
    /// Every field, in the order the ABI and the graph nodes name them.
    pub const ALL: [WeatherField; 10] = [
        Self::CloudCover,
        Self::PrecipitationIntensity,
        Self::Wetness,
        Self::SnowCover,
        Self::FogDensity,
        Self::WindDirection,
        Self::WindSpeed,
        Self::WindGustiness,
        Self::LightningRate,
        Self::Temperature,
    ];

    /// The name a graph pin and a log line give it.
    pub fn name(self) -> &'static str {
        match self {
            Self::CloudCover => "CloudCover",
            Self::PrecipitationIntensity => "PrecipitationIntensity",
            Self::Wetness => "Wetness",
            Self::SnowCover => "SnowCover",
            Self::FogDensity => "FogDensity",
            Self::WindDirection => "WindDirection",
            Self::WindSpeed => "WindSpeed",
            Self::WindGustiness => "WindGustiness",
            Self::LightningRate => "LightningRate",
            Self::Temperature => "Temperature",
        }
    }

    /// The field an index names, for the enum pin a graph passes as an `i32`.
    pub fn from_index(index: i32) -> Option<Self> {
        usize::try_from(index)
            .ok()
            .and_then(|i| Self::ALL.get(i))
            .copied()
    }
}

/// The weather as the ABI 1.15 calls carry it: the ten continuous fields, the clock and where
/// the scene is. Rain is `false` for snow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherValues {
    pub time_of_day: f32,
    pub day_length: f32,
    pub latitude: f32,
    pub date: u32,
    /// Rain rather than snow.
    pub rain: bool,
    /// Every field of [`WeatherField::ALL`], in that order.
    pub fields: [f32; 10],
}

/// One thing the weather did this fixed step, for the polling calls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherEventValues {
    /// An `ACKEE_WEATHER_EVENT_*` constant.
    pub kind: u32,
    pub position: [f32; 3],
    pub distance: f32,
    pub tick: u64,
}

/// What the engine frees for an entity a script despawns ([`ScriptHost::set_despawn_cleanup`]).
pub type DespawnCleanup = fn(&mut World, Entity);

/// What the engine answers the ABI 1.28 calls with: sequences, property clips and montages
/// (Phase 42), whose players live in `ackee_engine`. Installed as [`WeatherApi`] is; without
/// one, every call answers as for a game that has none of them.
pub trait ActionApi: Send + Sync + std::fmt::Debug {
    /// Starts a sequence file, returning its handle; 0 if it does not load.
    fn sequence_play(&self, world: &mut World, path: &str) -> u32;
    /// Stops a sequence. Whether it was playing.
    fn sequence_stop(&self, world: &mut World, handle: u32) -> bool;
    /// Seconds into a playing sequence; `None` once it has stopped or never played.
    fn sequence_time(&self, world: &World, handle: u32) -> Option<f32>;
    /// Plays a property clip file on an entity from its start. Whether it loaded.
    fn property_clip_play(&self, world: &mut World, entity: Entity, path: &str) -> bool;
    /// Stops an entity's property clip. Whether one was playing.
    fn property_clip_stop(&self, world: &mut World, entity: Entity) -> bool;
    /// Plays a montage (a `*.montage.ron` path or a clip name) into a slot of the entity's
    /// animation graph, returning its id; 0 for an entity with no graph or a montage that does
    /// not load.
    fn montage_play(
        &self,
        world: &mut World,
        entity: Entity,
        slot: &str,
        montage: &str,
        section: Option<&str>,
    ) -> u32;
    /// Eases a slot's montage out. Whether one was playing.
    fn montage_stop(&self, world: &mut World, entity: Entity, slot: &str, seconds: f32) -> bool;
    /// Jumps a slot's montage to a section. Whether it could.
    fn montage_jump(&self, world: &mut World, entity: Entity, slot: &str, section: &str) -> bool;
    /// Where a montage is, as `ACKEE_MONTAGE_*`.
    fn montage_state(&self, world: &World, entity: Entity, id: u32) -> u32;

    // ----- ABI 1.51 (Phase 81) --------------------------------------------------------------
    // Each default answers as for a game with no sequences, rigs or take recorder.
    /// Holds a playing sequence where it is, or lets it go on. Whether it is playing.
    fn sequence_pause(&self, _world: &mut World, _handle: u32, _paused: bool) -> bool {
        false
    }
    /// Jumps a playing sequence to `seconds`, written on its next tick without the moments in
    /// between. Whether it is playing and the time is one.
    fn sequence_seek(&self, _world: &mut World, _handle: u32, _seconds: f32) -> bool {
        false
    }
    /// Plays a path's tracks on `entity` instead, before the sequence's first tick. Whether
    /// the sequence names the path and has not started.
    fn sequence_bind(
        &self,
        _world: &mut World,
        _handle: u32,
        _path: &str,
        _entity: Entity,
    ) -> bool {
        false
    }
    /// Starts one shot of a sequence file alone, returning its handle; 0 if it does not load or
    /// has no such shot.
    fn sequence_play_shot(&self, _world: &mut World, _path: &str, _shot: &str) -> u32 {
        0
    }
    /// How far a sequence has faded the frame, 0 to 1.
    fn screen_fade(&self, _world: &World) -> f32 {
        0.0
    }
    /// Sets a cinematic rig's keyable number (`ACKEE_CINE_*`). Whether it has one.
    fn cine_camera_set(
        &self,
        _world: &mut World,
        _camera: Entity,
        _control: u32,
        _value: f32,
    ) -> bool {
        false
    }
    /// A cinematic rig's keyable number (`ACKEE_CINE_*`); `None` without a rig.
    fn cine_camera_get(&self, _world: &World, _camera: Entity, _control: u32) -> Option<f32> {
        None
    }
    /// Aims a rig at a target by path (empty: none). Whether it has one.
    fn cine_look_at(&self, _world: &mut World, _camera: Entity, _target: &str, _lag: f32) -> bool {
        false
    }
    /// Focuses a rig's lens on a target by path (empty: none). Whether it has one.
    fn cine_focus_on(
        &self,
        _world: &mut World,
        _camera: Entity,
        _target: &str,
        _offset: f32,
        _lag: f32,
    ) -> bool {
        false
    }
    /// Starts recording a take of these paths (`None`: every named top-level entity). False
    /// while one records.
    fn take_record_start(&self, _world: &mut World, _targets: Option<Vec<String>>) -> bool {
        false
    }
    /// Stops the take and writes it as `path` (a `*.sequence.ron` under the save directory).
    /// False with none recording and for a path that leaves the save directory.
    fn take_record_stop(&self, _world: &mut World, _path: &str) -> bool {
        false
    }
}

/// What the engine answers the ABI 1.42 calls with (Phase 61): voice chat and the
/// connection's events, whose systems live in `ackee_engine`. Installed as [`ActionApi`] is;
/// without one, every call answers as for a game that is not networked.
pub trait ConnectionApi: Send + Sync + std::fmt::Debug {
    /// When the microphone sends (`ACKEE_TALK_*`). Whether the mode exists.
    fn voice_set_mode(&self, world: &mut World, mode: u32) -> bool;
    fn voice_set_push_to_talk(&self, world: &mut World, held: bool);
    fn voice_set_muted(&self, world: &mut World, muted: bool);
    fn voice_mute_player(&self, world: &mut World, client: u32, muted: bool);
    fn voice_set_volume(&self, world: &mut World, client: u32, volume: f32);
    /// `None`: everyone everywhere.
    fn voice_set_range(&self, world: &mut World, metres: Option<f32>);
    fn voice_talking(&self, world: &World, client: u32) -> bool;
    fn voice_sending(&self, world: &World) -> bool;
    /// This frame's connection events, as (`ACKEE_CONNECTION_*`, client, new client).
    fn connection_events(&self, world: &World) -> Vec<(u32, u32, u32)>;
    fn reconnecting(&self, world: &World) -> bool;

    // ----- ABI 1.49 (Phase 61) --------------------------------------------------------------
    /// Switches host migration for later relay sessions, and for the running relay client
    /// session where it can come back; whether a running session took it. The default keeps
    /// the setting in the world's `NetConfig` only, as for a game with no session running.
    fn set_host_migration(&self, world: &mut World, on: bool) -> bool {
        crate::api_net::store_host_migration(world, on);
        false
    }

    // ----- ABI 1.51 (Phase 69c) -------------------------------------------------------------
    /// Why the server refused this client the last time it tried; the default answers as for a
    /// game that never connected.
    fn net_refusal(&self, _world: &World) -> Option<String> {
        None
    }

    // ----- ABI 1.51 (Phases 88c, 88d and 88e) -----------------------------------------------
    // Each default answers as for a game with no session running.
    /// The replication groups a joined client sees (server only); whether it was set.
    fn set_client_groups(&self, _world: &mut World, _client: u32, _groups: u64) -> bool {
        false
    }
    /// Lets every entity through to a joined client (server only); whether it was set.
    fn set_spectator(&self, _world: &mut World, _client: u32, _on: bool) -> bool {
        false
    }
    /// Starts recording this server's session: ticks between keyframes (0 for the default),
    /// the ticks kept (0 for all).
    fn record_start(&self, _world: &mut World, _keyframe_ticks: u32, _window_ticks: u32) -> bool {
        false
    }
    /// Writes the recording to `path` under the save directory (stopping it unless it keeps a
    /// window).
    fn record_save(&self, _world: &mut World, _path: &str) -> bool {
        false
    }
    /// Plays the recording at `path` under the save directory in this world.
    fn replay_start(&self, _world: &mut World, _path: &str) -> bool {
        false
    }
    fn replay_seek(&self, _world: &mut World, _tick: u64) -> bool {
        false
    }
    /// Ticks played per tick of real time, already finite and not below 0.
    fn replay_set_speed(&self, _world: &mut World, _speed: f32) {}
    fn replay_stop(&self, _world: &mut World) {}
    /// Where the playing replay is; `None` with none playing.
    fn replay_state(&self, _world: &World) -> Option<ffi::AckeeReplayState> {
        None
    }
    /// What the anti-cheat service last found wrong with this machine.
    fn anti_cheat_violation(&self, _world: &World) -> Option<String> {
        None
    }
}

/// What the engine answers the ABI 1.43 calls with (Phase 62): destruction and soft bodies,
/// whose systems live in `ackee_engine`. Installed as [`ActionApi`] is; without one, every
/// call answers as for an entity that is neither.
pub trait DestructionApi: Send + Sync + std::fmt::Debug {
    /// Blows at a point, on one destructible (`Some`) or all. Connections broken.
    fn damage(
        &self,
        world: &mut World,
        entity: Option<Entity>,
        point: [f32; 3],
        radius: f32,
        amount: f32,
    ) -> u32;
    fn shatter(&self, world: &mut World, entity: Entity) -> u32;
    /// (pieces, pieces off, connections, broken).
    fn state(&self, world: &World, entity: Entity) -> Option<[u32; 4]>;
    fn hash(&self, world: &World, entity: Entity) -> u64;
    fn soft_impulse(
        &self,
        world: &mut World,
        entity: Entity,
        point: [f32; 3],
        radius: f32,
        impulse: [f32; 3],
    ) -> bool;
    fn soft_volume(&self, world: &World, entity: Entity) -> Option<f32>;
    fn soft_set_compliance(
        &self,
        world: &mut World,
        entity: Entity,
        edge: f32,
        volume: f32,
    ) -> bool;
}

/// What the engine answers the ABI 1.45 calls with (Phase 64): synths, which `ackee_engine`
/// plays. Installed as [`ActionApi`] is; without one, nothing plays.
pub trait SynthApi: Send + Sync + std::fmt::Debug {
    /// A synth's handle, or `None` for a graph that does not build.
    fn play(&self, world: &mut World, path: &str, volume: f32, at: Option<[f32; 3]>)
    -> Option<u32>;
    fn set(&self, world: &mut World, synth: u32, parameter: &str, value: f32) -> bool;
    fn get(&self, world: &World, synth: u32, parameter: &str) -> Option<f32>;
    fn trigger(&self, world: &mut World, synth: u32, trigger: &str) -> bool;
    fn set_position(&self, world: &mut World, synth: u32, position: [f32; 3]) -> bool;
    fn stop(&self, world: &mut World, synth: u32, seconds: f32) -> bool;
    fn playing(&self, world: &World, synth: u32) -> bool;
}

/// What the engine answers the ABI 1.46 calls with (Phase 65): full-body IK on a humanoid's
/// rig, which `ackee_engine` solves. Installed as [`ActionApi`] is; without one, every call
/// answers as for an entity that is not a humanoid.
pub trait FullBodyApi: Send + Sync + std::fmt::Debug {
    /// Pulls an effector towards a world-space position, and a rotation where one is given.
    fn set_effector(
        &self,
        world: &mut World,
        entity: Entity,
        effector: &str,
        position: Vec3,
        rotation: Option<Quat>,
        weight: f32,
    ) -> bool;
    /// Holds an effector's joint where the animation puts it.
    fn pin_effector(&self, world: &mut World, entity: Entity, effector: &str, weight: f32) -> bool;
    fn clear_effector(&self, world: &mut World, entity: Entity, effector: &str) -> bool;
    fn set_joint(
        &self,
        world: &mut World,
        entity: Entity,
        joint: &str,
        stiffness: f32,
        max_degrees: f32,
    ) -> bool;
    fn set_body(&self, world: &mut World, entity: Entity, body_pull: f32, lean: f32) -> bool;
    /// How far the effector ended from its target at the last solve; `None` before one.
    fn effector_error(&self, world: &World, entity: Entity, effector: &str) -> Option<f32>;
}

/// What the engine answers the ABI 1.47 calls with for its own components (Phase 66): which
/// engine components gameplay can name in a requirement or an observer, and how a requirement
/// adds one with its defaults. Installed as [`ActionApi`] is; without one, only modules'
/// components can be named.
pub trait ReactivityApi: Send + Sync + std::fmt::Debug {
    /// The engine component gameplay calls `name` (`Transform`, `PointLight`), registered in
    /// `world` if it was not yet; `None` for a name the engine does not know.
    fn component(&self, world: &mut World, name: &str) -> Option<ComponentId>;
    /// What adds the engine component `name` to an entity with its defaults, as a requirement
    /// does; `None` for a component the engine cannot add that way.
    fn inserter(&self, name: &str) -> Option<ackee_ecs::RequireFn>;
}

/// A walking crowd's agent as the ABI 1.48 calls carry it: on the ground relative to the
/// crowd's entity, each place as `[x, z]`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdAgentState {
    pub position: [f32; 2],
    pub velocity: [f32; 2],
    pub goal: [f32; 2],
    pub arrived: bool,
    /// 0 near, 1 mid, 2 far.
    pub band: u32,
}

/// What the engine answers the ABI 1.48 calls with (Phase 67): the agents of crowds that walk,
/// whose sims live in `ackee_engine`. Places are on the ground relative to the crowd's entity,
/// as `[x, z]`. Installed as [`ActionApi`] is; without one, every call answers as for an
/// entity that is not a walking crowd.
pub trait CrowdAgentsApi: Send + Sync + std::fmt::Debug {
    fn agent_count(&self, world: &World, entity: Entity) -> u32;
    fn arrived_count(&self, world: &World, entity: Entity) -> u32;
    /// The new agent's id.
    fn add_agent(
        &self,
        world: &mut World,
        entity: Entity,
        position: [f32; 2],
        goal: [f32; 2],
    ) -> Option<u32>;
    fn remove_agent(&self, world: &mut World, entity: Entity, agent: u32) -> bool;
    fn set_goal(&self, world: &mut World, entity: Entity, agent: u32, goal: [f32; 2]) -> bool;
    fn agent(&self, world: &World, entity: Entity, agent: u32) -> Option<CrowdAgentState>;
}

/// A crowd's member as the ABI 1.44 calls carry it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdMember {
    pub position: [f32; 3],
    pub yaw: f32,
    pub scale: f32,
    pub clip: u32,
    pub time: f32,
    pub speed: f32,
}

/// What the engine answers the ABI 1.51 far field calls with (Phase 77): data layers and the
/// streaming grid, whose systems live in `ackee_engine`. Installed as [`ActionApi`] is;
/// without one, every call answers as for a scene with no world partition. Points are the
/// world's, relative to a moved origin.
pub trait WorldPartitionApi: Send + Sync + std::fmt::Debug {
    /// Whether a data layer is on, with the switches asked for this frame; `None` for a layer
    /// the scene does not declare.
    fn data_layer(&self, world: &World, name: &str) -> Option<bool>;
    /// Asks for a data layer to be switched at the end of the frame. False for a layer the
    /// scene does not declare and on a machine without authority over the layers.
    fn set_data_layer(&self, world: &mut World, name: &str, on: bool) -> bool;
    /// The cell of `layer` under a point: `None` without a grid or where the partition has no
    /// such cell.
    fn grid_cell(&self, world: &World, layer: &str, at: [f32; 3]) -> Option<GridCellState>;
    /// Whether every grid layer's cells around a point are in the world; true without a grid.
    fn grid_ready_at(&self, world: &World, at: [f32; 3]) -> bool;
    /// Whether the grid holds the game's clock this frame.
    fn grid_holding(&self, world: &World) -> bool;
}

/// What the engine answers the ABI 1.51 spline calls with (Phase 78b): an entity's spline
/// is a component of `ackee_engine`'s, kept from its scene `spline` section. Installed as
/// [`ActionApi`] is; without one, every entity answers as one without a spline. Positions and
/// distances are the world's, in metres.
pub trait SplineApi: Send + Sync + std::fmt::Debug {
    /// The frame `distance` metres along `entity`'s spline (clamped, or wrapped round a closed
    /// one); `None` for an entity without one.
    fn sample(&self, world: &World, entity: Entity, distance: f32) -> Option<SplineFrame>;
    /// The spline's length; `None` for an entity without one.
    fn length(&self, world: &World, entity: Entity) -> Option<f32>;
    /// How far along the spline the point of it nearest `point` is; `None` for an entity
    /// without one.
    fn nearest(&self, world: &World, entity: Entity, point: [f32; 3]) -> Option<f32>;
}

/// A frame on a spline, as [`SplineApi::sample`] answers: a world position and three unit
/// directions.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SplineFrame {
    pub position: [f32; 3],
    pub forward: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
}

/// What the engine answers ABI 1.51's asset calls with (Phase 82): the game's files, from its
/// mounted packs or its asset directory, which only the engine knows where to find. Installed
/// as [`ActionApi`] is; without one no asset is there. The host has checked each path: not
/// empty, relative, and going nowhere up (no `..`).
pub trait AssetApi: Send + Sync + std::fmt::Debug {
    /// The asset at `path` (relative to the asset directory); `None` when it is not there.
    fn read(&self, world: &mut World, path: &str) -> Option<Vec<u8>>;
    /// A number that changes whenever the asset at `path` changes: 1 the first time it is asked
    /// of, one more each time it is found changed since it was last asked of; 0 when it is not
    /// there.
    fn generation(&self, world: &mut World, path: &str) -> u64;
    /// The scene's entities and what hangs from them, as a package of a player's content has them
    /// (ABI 1.64): `None` where one of them is not there. Those made from a prefab name it.
    fn capture(
        &self,
        _world: &World,
        _host: &ScriptHost,
        _entities: &[Entity],
    ) -> Option<Vec<ackee_scene::format::EntityDesc>> {
        None
    }
}

/// What the engine answers ABI 1.51's `locale_set` with (Phase 70f): switching the running
/// game's language loads its string tables from the game's files, which only the engine knows
/// where to find. Installed as [`ActionApi`] is; without one the call switches the world's
/// `Strings` to the tables it already has, and the UI's fonts by locale with it.
pub trait TextApi: Send + Sync + std::fmt::Debug {
    /// Switches the running game to `locale` (not empty). False when the world has no strings.
    fn set_locale(&self, world: &mut World, locale: &str) -> bool;
}

/// What the engine answers the ABI 1.51 game rules calls with (Phase 87): state graphs,
/// ability cues, gameplay cameras, the match and its players, persistent values and typed
/// records, whose systems live in `ackee_engine`. (Granting and activating abilities is
/// `ackee_scene::gameplay`'s, which the host calls itself.) Installed as [`ActionApi`] is;
/// without one, every call answers as for a game without those systems.
pub trait GameRulesApi: Send + Sync + std::fmt::Debug {
    /// Gives `entity` the state graph at `path` and starts it. False for a dead entity.
    fn start_state_machine(&self, world: &mut World, entity: Entity, path: &str) -> bool;
    /// Queues an event for `entity`'s machine. False without one.
    fn send_state_event(&self, world: &mut World, entity: Entity, event: &str) -> bool;
    /// The state `entity`'s machine is in.
    fn current_state(&self, world: &World, entity: Entity) -> Option<String>;
    /// The oldest cue `entity`'s abilities played that gameplay has not taken, taken when
    /// `take`.
    fn next_ability_cue(
        &self,
        world: &mut World,
        entity: Entity,
        take: bool,
    ) -> Option<ackee_gameplay::abilities::CueEvent>;
    /// Shows `rig`'s view on `camera`, blending over `seconds`.
    fn set_view_target(
        &self,
        world: &mut World,
        camera: Entity,
        rig: Entity,
        seconds: f32,
        curve: ackee_gameplay::cameras::BlendCurve,
    ) -> bool;
    /// Shakes the directed camera. False without a director.
    fn shake_camera(
        &self,
        world: &mut World,
        shake: ackee_gameplay::cameras::ShakeDesc,
        scale: f32,
    ) -> bool;
    /// Lays a modifier over the directed camera's view; its id. `None` without a director.
    fn add_camera_modifier(
        &self,
        world: &mut World,
        modifier: ackee_gameplay::cameras::ModifierDesc,
    ) -> Option<u64>;
    /// Blends a modifier out. Whether it was there.
    fn remove_camera_modifier(&self, world: &mut World, id: u64) -> bool;
    /// Turns a rig by degrees. False for an entity without a loaded rig.
    fn turn_camera_rig(&self, world: &mut World, rig: Entity, yaw: f32, pitch: f32) -> bool;
    /// A player joins the match; their id. `None` without a match.
    fn join_match(&self, world: &mut World, name: &str) -> Option<u32>;
    /// A player's state.
    fn match_player(
        &self,
        world: &World,
        player: u32,
    ) -> Option<ackee_gameplay::rules::PlayerState>;
    /// Points for a player. Whether they counted.
    fn add_score(&self, world: &mut World, player: u32, points: i32) -> bool;
    /// A player was killed, by another or by nothing. Whether it counted.
    fn player_killed(&self, world: &mut World, victim: u32, by: Option<u32>) -> bool;
    /// The match's phase; `None` without a match.
    fn match_phase(&self, world: &World) -> Option<ackee_gameplay::rules::MatchPhase>;
    /// A player possesses `pawn`. False for a dead entity.
    fn possess(&self, world: &mut World, player: u32, pawn: Entity) -> bool;
    /// The pawn a player possesses.
    fn pawn_of(&self, world: &World, player: u32) -> Option<Entity>;
    /// Keeps a value across scene changes, or forgets it (`None`; false when it was not kept).
    fn persist(&self, world: &mut World, name: &str, value: Option<PersistValue>) -> bool;
    /// A value kept across scene changes.
    fn persisted(&self, world: &World, name: &str) -> Option<PersistValue>;
    /// Saves a record of the schema at `schema` to `slot` on the worker. False for a schema
    /// that does not load, a bad slot and a record the schema refuses.
    fn save_record(
        &self,
        world: &mut World,
        schema: &str,
        slot: &str,
        fields: &[(String, RecordValue)],
    ) -> bool;
    /// Reads the record in `slot`, migrated and checked: its fields in the schema's order and
    /// the version it was written at.
    fn load_record(&self, world: &mut World, schema: &str, slot: &str) -> Option<LoadedRecord>;
    /// The schema at `path` (relative to the asset root), for the graph nodes that read a
    /// record's values as text by its fields' types.
    fn record_schema(
        &self,
        world: &World,
        path: &str,
    ) -> Option<ackee_scene::save_records::RecordSchema>;
}

/// A value kept across scene changes ([`GameRulesApi::persist`]).
#[derive(Debug, Clone, PartialEq)]
pub enum PersistValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

/// One field's value in a typed record ([`GameRulesApi::save_record`]).
#[derive(Debug, Clone, PartialEq)]
pub enum RecordValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    TextList(Vec<String>),
}

/// A record read back ([`GameRulesApi::load_record`]): its fields in the schema's order and
/// the version it was written at.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedRecord {
    pub fields: Vec<(String, RecordValue)>,
    pub written_at: u32,
}

/// How far a streaming grid's cell has got, as [`WorldPartitionApi::grid_cell`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridCellState {
    /// Not asked for: out of every source's reach.
    Idle,
    /// Being read, or its preload decoding.
    Loading,
    /// Read and decoded, waiting to be due.
    Loaded,
    /// In the world.
    InWorld,
}

/// An event for an effect's data channel as [`RenderExtrasApi::fx_channel_write`] takes it
/// (ABI 1.51): world metres, the way it faces, and how strong it is, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChannelEventValues {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub strength: f32,
}

/// What the engine answers the ABI 1.44 calls with (Phase 63): crowds drawn from vertex
/// animation textures and the game's post effects, whose systems live in `ackee_engine`.
/// Installed as [`ActionApi`] is; without one, every call answers as for an entity that is not
/// a crowd and an effect that is not there.
pub trait RenderExtrasApi: Send + Sync + std::fmt::Debug {
    fn member_count(&self, world: &World, entity: Entity) -> u32;
    fn member(&self, world: &World, entity: Entity, member: u32) -> Option<CrowdMember>;
    fn set_member(
        &self,
        world: &mut World,
        entity: Entity,
        member: u32,
        value: CrowdMember,
    ) -> bool;
    /// The new member's index.
    fn add_member(&self, world: &mut World, entity: Entity, value: CrowdMember) -> Option<u32>;
    fn play(
        &self,
        world: &mut World,
        entity: Entity,
        member: u32,
        clip: &str,
        time: f32,
        speed: f32,
    ) -> bool;
    fn post_set(&self, world: &mut World, effect: &str, parameter: &str, value: [f32; 4]) -> bool;
    fn post_get(&self, world: &World, effect: &str, parameter: &str) -> Option<[f32; 4]>;
    fn post_enable(&self, world: &mut World, effect: &str, enabled: bool) -> bool;

    // ----- ABI 1.49 (Phases 41, 51g and 67c). Defaults answer as for an entity that is not a
    // crowd, has no model and no emitter.
    /// A crowd's distance bands: near, mid and the cull distance.
    fn crowd_bands(&self, _world: &World, _entity: Entity) -> Option<[f32; 3]> {
        None
    }
    /// Sets a crowd's distance bands (already checked: finite, in order, none negative).
    fn set_crowd_bands(&self, _world: &mut World, _entity: Entity, _bands: [f32; 3]) -> bool {
        false
    }
    /// Gives an entity an impostor, replacing one it had.
    fn set_impostor(
        &self,
        _world: &mut World,
        _entity: Entity,
        _impostor: ackee_scene::render_extras::ImpostorDesc,
    ) -> bool {
        false
    }
    /// Takes an entity's impostor away; whether it had one.
    fn clear_impostor(&self, _world: &mut World, _entity: Entity) -> bool {
        false
    }
    /// An entity's live particles and their hash, as the game report counts and hashes them.
    fn particles(&self, _world: &World, _entity: Entity) -> Option<(u32, u64)> {
        None
    }

    // ----- ABI 1.51 (Phase 74c): material parameters on one entity. Defaults answer as for
    // an entity that cannot have them.
    /// Sets one of the entity's own material parameters; false for a dead entity, an empty
    /// name or a value that is not finite.
    fn set_material_parameter(
        &self,
        _world: &mut World,
        _entity: Entity,
        _name: &str,
        _value: [f32; 4],
    ) -> bool {
        false
    }
    /// A material parameter as the entity draws: its own, else its graph material's.
    fn material_parameter(&self, _world: &World, _entity: Entity, _name: &str) -> Option<[f32; 4]> {
        None
    }
    /// Drops the entity's own material parameters; false for a dead entity.
    fn clear_material_parameters(&self, _world: &mut World, _entity: Entity) -> bool {
        false
    }

    // ----- ABI 1.51 (Phases 76d and 76f): effects' data channels. Defaults answer as for a
    // game with no effect that declares the channel.
    /// Writes an event (already checked: finite, its strength 0 to 1) to a data channel.
    fn fx_channel_write(
        &self,
        _world: &mut World,
        _channel: &str,
        _event: ChannelEventValues,
    ) -> bool {
        false
    }
    /// A data channel's counts: written, taken, culled, over budget, particles.
    fn fx_channel_stats(&self, _world: &World, _channel: &str) -> Option<[u64; 5]> {
        None
    }
}

/// What the engine answers the ABI 1.31 calls with (Phase 45): blackboards, behaviour trees,
/// perception and environment queries, whose systems live in `ackee_engine`. Installed as
/// [`ActionApi`] is; without one, every call answers as for an entity with none of them.
pub trait AgentApi: Send + Sync + std::fmt::Debug {
    /// A blackboard key of the entity; `None` without the blackboard or the key.
    fn blackboard_get(
        &self,
        world: &World,
        entity: Entity,
        key: &str,
    ) -> Option<ackee_scene::ai::BlackboardValue>;
    /// Writes a key. Refused for a key the blackboard lacks or a value of another type.
    fn blackboard_set(
        &self,
        world: &mut World,
        entity: Entity,
        key: &str,
        value: ackee_scene::ai::BlackboardValue,
    ) -> bool;
    /// Puts a key back to its type's zero. Whether the blackboard has it.
    fn blackboard_clear(&self, world: &mut World, entity: Entity, key: &str) -> bool;
    /// Gives the entity a tree to run. Whether the entity is alive.
    fn behaviour_start(&self, world: &mut World, entity: Entity, path: &str) -> bool;
    /// Starts or stops the entity's tree. Whether it has one.
    fn behaviour_set_running(&self, world: &mut World, entity: Entity, running: bool) -> bool;
    /// Whether the entity's tree is running.
    fn behaviour_running(&self, world: &World, entity: Entity) -> bool;
    /// The first external task the entity's tree waits on.
    fn behaviour_task(&self, world: &World, entity: Entity) -> Option<String>;
    /// Finishes a running external task. Whether one by that name was running.
    fn behaviour_finish_task(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        succeeded: bool,
    ) -> bool;
    /// Makes a noise agents can hear.
    fn noise(
        &self,
        world: &mut World,
        position: [f32; 3],
        loudness: f32,
        instigator: Option<Entity>,
    );
    /// Reports damage to an agent's perception.
    fn damage(&self, world: &mut World, victim: Entity, instigator: Option<Entity>, amount: f32);
    /// The entity the agent is most aware of.
    fn perception_target(&self, world: &World, entity: Entity) -> Option<Entity>;
    /// How the agent last sensed `source`, as `ACKEE_SENSE_*`.
    fn perception_sense(&self, world: &World, entity: Entity, source: Entity) -> u32;
    /// Forgets what the agent remembers. Whether it perceives.
    fn perception_forget(&self, world: &mut World, entity: Entity) -> bool;
    /// Runs an environment query for the entity: its points and scores, best first; `None`
    /// when it does not load.
    fn env_query(&self, world: &World, entity: Entity, path: &str) -> Option<Vec<([f32; 3], f32)>>;
}

/// Answers the ABI 1.15 weather, clock and looping-sound calls.
///
/// A second bridge beside [`CharacterApi`] rather than more methods on it, and deliberately:
/// the wind is on that trait because what it blows on is a character's hair, but a `Weather`
/// resource, the solar clock and the audio request queue are three mechanisms of their own
/// that a character knows nothing about. The two traits are installed the same way and for the
/// same reason — the systems behind them live in `ackee_engine`, which depends on this crate
/// to run scripts at all — but they are not the same mechanism wearing two names.
///
/// Without one installed, every call answers as it does in a scene that has no weather:
/// `false`, zero, nothing. A host that cannot reach the weather systems must not look
/// different from a game that has no weather, because that is a real and supported thing for a
/// game to be.
///
/// Everything here works on the simulation alone. None of it may read the renderer, so a
/// `--simulate` run and a windowed one do the same thing.
pub trait WeatherApi: Send + Sync + std::fmt::Debug {
    /// The weather in force. `None` in a scene that has no weather.
    fn weather(&self, world: &World) -> Option<WeatherValues>;
    /// Sends every field towards `targets` over `seconds`; the clock and the place snap.
    /// False in a scene with no weather and on a machine without authority.
    fn set_weather(&self, world: &mut World, targets: &WeatherValues, seconds: f32) -> bool;
    /// Applies a `*.weather.ron` preset by name over `seconds`. False on the same terms, and
    /// for a preset that will not load.
    fn set_preset(&self, world: &mut World, name: &str, seconds: f32) -> bool;
    /// Moves the clock. False on the same terms as [`WeatherApi::set_weather`].
    fn set_time_of_day(&self, world: &mut World, hours: f32) -> bool;
    /// A unit vector towards the sun. `None` in a scene with no weather.
    fn sun_direction(&self, world: &World) -> Option<[f32; 3]>;
    /// This fixed step's weather events. Reading takes nothing away.
    fn weather_events(&self, world: &World) -> Vec<WeatherEventValues>;
    /// Starts a looping sound and returns its handle; zero means it was not started.
    fn play_loop(&self, world: &mut World, path: &str, volume: f32) -> u32;
    /// Sets a loop's volume at once. A handle that names no loop is ignored.
    fn set_loop_volume(&self, world: &mut World, handle: u32, volume: f32);
    /// Stops a loop, fading out over `seconds` first.
    fn stop_loop(&self, world: &mut World, handle: u32, seconds: f32);

    // ----- ABI 1.36 (Phase 53): the weather over the world. Defaults answer as for a scene
    // without a map.
    /// The weather at a world point. `None` without weather.
    fn weather_at(&self, _world: &World, _at: [f32; 3]) -> Option<WeatherSampleValues> {
        None
    }
    /// Starts a storm cell at world `(x, z)`; its id, or 0.
    fn storm_spawn(
        &self,
        _world: &mut World,
        _x: f32,
        _z: f32,
        _cell: ackee_scene::weather_map::StormCellDesc,
    ) -> u64 {
        0
    }
    /// The storms in the sky, oldest first.
    fn storms(&self, _world: &World) -> Vec<StormValues> {
        Vec::new()
    }
    /// Plays a forecast file, or stops the one playing for an empty path.
    fn forecast_set(&self, _world: &mut World, _path: &str) -> bool {
        false
    }
    /// The season. `None` without weather.
    fn season(&self, _world: &World) -> Option<SeasonValues> {
        None
    }

    // ----- ABI 1.49 (Phase 53): the drops on the lens, which are the camera's and not the
    // simulation's, so any machine may switch them.
    /// Lets the weather's drops run down the lens, or stops them.
    fn set_lens_drops(&self, _world: &mut World, _enabled: bool) {}
    /// Whether the lens drops are on.
    fn lens_drops(&self, _world: &World) -> bool {
        false
    }

    // ----- ABI 1.51 (Phases 53f and 54a): the surfaces and the weather an entity feels.
    // Defaults answer as for a scene without a surface simulation or weather.
    /// How hard the deep snow at a world point holds back a wader, 0 to 1.
    fn deep_snow_resistance(&self, _world: &World, _at: [f32; 3]) -> f32 {
        0.0
    }
    /// The deep snow's surface above the ground at a world point, metres.
    fn deep_snow_depth(&self, _world: &World, _at: [f32; 3]) -> f32 {
        0.0
    }
    /// The mud's rut at a world point, 0 to 1.
    fn mud(&self, _world: &World, _at: [f32; 3]) -> f32 {
        0.0
    }
    /// The weather an entity feels where it stands, through the volumes its tags match.
    /// `None` without weather or for an entity that is not placed.
    fn weather_for(&self, _world: &World, _entity: Entity) -> Option<WeatherSampleValues> {
        None
    }
}

/// The weather at one place, as ABI 1.36 carries it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherSampleValues {
    /// Cloud cover, cloud type, precipitation, temperature, humidity, wind direction, wind
    /// speed, fog density, lightning rate and visibility, in that order.
    pub values: [f32; 10],
    /// What is falling, as an `ACKEE_PRECIPITATION_*`.
    pub kind: u32,
}

/// A storm in the sky, as ABI 1.36 carries it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StormValues {
    pub id: u64,
    pub x: f32,
    pub z: f32,
    pub age: f32,
    pub strength: f32,
}

/// The season, as ABI 1.36 carries it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeasonValues {
    /// An `ACKEE_SEASON_*`.
    pub season: u32,
    pub progress: f32,
    pub warmth: f32,
}

/// Whether `desc` is flagged as any kind of RPC.
pub fn is_rpc(desc: &FunctionDesc) -> bool {
    let rpc =
        FunctionFlags::RPC_SERVER.0 | FunctionFlags::RPC_CLIENT.0 | FunctionFlags::RPC_MULTICAST.0;
    desc.flags.0 & rpc != 0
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

/// Rows per chunk when a parallel type's ticks are split across the pool. A script tick is
/// usually small, so the chunks are large enough that the split costs less than the work.
const PARALLEL_TICK_CHUNK: usize = 64;

/// One entity's object, waiting to be ticked.
#[derive(Clone, Copy)]
struct TickTarget {
    entity: Entity,
    object: *mut u8,
}

// SAFETY: an object belongs to exactly one entity and an entity to exactly one chunk, so
// handing a target to that chunk's worker hands over access no other worker has. The objects
// are only ever reached through their own callbacks, which the parallel subset confines to
// their own entity.
unsafe impl Send for TickTarget {}
// SAFETY: see the `Send` impl; a shared reference yields the same pointer, which only the
// owning chunk uses.
unsafe impl Sync for TickTarget {}

/// What every worker of one parallel dispatch shares: the world they read, the host they look
/// types up in, and the type being ticked.
#[derive(Clone, Copy)]
struct ParallelTick {
    world: *mut World,
    host: *const ScriptHost,
    ty: *const slot::ScriptType,
}

// SAFETY: the world is only reached through callbacks confined to their own entity, and the
// host and type records are read-only for the duration of the dispatch.
unsafe impl Send for ParallelTick {}
// SAFETY: see the `Send` impl.
unsafe impl Sync for ParallelTick {}

impl ScriptHost {
    pub fn new() -> Self {
        Self {
            modules: Vec::new(),
            types: Vec::new(),
            type_by_name: HashMap::new(),
            elapsed: 0.0,
            events: Vec::new(),
            event_handlers: Vec::new(),
            reload_settle_time: Duration::from_millis(300),
            input_source: None,
            function_router: None,
            character_api: None,
            weather_api: None,
            action_api: None,
            agent_api: None,
            connection_api: None,
            declared: Vec::new(),
            destruction_api: None,
            render_extras_api: None,
            synth_api: None,
            full_body_api: None,
            reactivity_api: None,
            engine_terms: host_data::builtin_engine_terms(),
            crowd_agents_api: None,
            world_partition_api: None,
            text_api: None,
            game_rules_api: None,
            spline_api: None,
            procedural_api: None,
            asset_api: None,
            despawn_cleanup: None,
            graph_libraries: HashMap::new(),
            graph_assets: HashMap::new(),
            graph_events: Vec::new(),
            warned_parallel: std::collections::HashSet::new(),
            bindings: Vec::new(),
            bound_calls: Vec::new(),
            data_types: Vec::new(),
            data_by_name: HashMap::new(),
            resource_types: Vec::new(),
            resource_by_name: HashMap::new(),
            systems: Vec::new(),
            module_functions: Default::default(),
            data_rules: Default::default(),
        }
    }

    /// Sends calls to RPC-flagged functions through `router` (see [`FunctionRouter`]);
    /// `None` runs every call locally again.
    pub fn set_function_router(&mut self, router: Option<Box<dyn FunctionRouter>>) {
        self.function_router = router;
    }

    pub fn function_router(&self) -> Option<&dyn FunctionRouter> {
        self.function_router.as_deref()
    }

    /// Asks the router where a call goes: [`CallRoute::Local`] for plain functions or
    /// without a router.
    pub(crate) fn route_call(
        &self,
        world: &mut World,
        entity: Entity,
        component: &str,
        desc: &FunctionDesc,
        args: &[PropertyValue],
    ) -> CallRoute {
        match &self.function_router {
            Some(router) if is_rpc(desc) => router.route(world, entity, component, desc, args),
            _ => CallRoute::Local,
        }
    }

    /// Routes the input API through `source` first (see [`EntityInputSource`]); `None`
    /// goes back to the local input map alone.
    pub fn set_input_source(&mut self, source: Option<Box<dyn EntityInputSource>>) {
        self.input_source = source;
    }

    pub fn input_source(&self) -> Option<&dyn EntityInputSource> {
        self.input_source.as_deref()
    }

    /// Answers the ABI 1.14 character calls through `api` (see [`CharacterApi`]). The engine
    /// installs one once, when it starts the scripts; `None` makes every one of those calls
    /// answer as it does for an entity with none of the character components.
    /// Sets what runs for each entity a script despawns, after its `on_end_play` and before it
    /// goes: the engine's own cleanup (`ackee_engine::game::release_entity`), which gives back
    /// materials, terrain, foliage and grooms. Without it, a script despawn frees only the
    /// entity's components.
    pub fn set_despawn_cleanup(&mut self, cleanup: Option<DespawnCleanup>) {
        self.despawn_cleanup = cleanup;
    }

    pub fn set_character_api(&mut self, api: Option<Box<dyn CharacterApi>>) {
        self.character_api = api;
    }

    pub fn character_api(&self) -> Option<&dyn CharacterApi> {
        self.character_api.as_deref()
    }

    /// Answers the ABI 1.15 weather calls through `api` (see [`WeatherApi`]). The engine
    /// installs one once, when it starts the scripts; `None` makes every one of those calls
    /// answer as it does in a scene that has no weather.
    pub fn set_weather_api(&mut self, api: Option<Box<dyn WeatherApi>>) {
        self.weather_api = api;
    }

    pub fn weather_api(&self) -> Option<&dyn WeatherApi> {
        self.weather_api.as_deref()
    }

    /// Answers the ABI 1.28 sequence, property clip and montage calls through `api` (see
    /// [`ActionApi`]). `None` makes them answer as for a game with none of those.
    pub fn set_action_api(&mut self, api: Option<Box<dyn ActionApi>>) {
        self.action_api = api;
    }

    pub fn action_api(&self) -> Option<&dyn ActionApi> {
        self.action_api.as_deref()
    }

    /// Answers the ABI 1.31 blackboard, behaviour, perception and query calls through `api`
    /// (see [`AgentApi`]). `None` makes them answer as for a game with no agents.
    pub fn set_agent_api(&mut self, api: Option<Box<dyn AgentApi>>) {
        self.agent_api = api;
    }

    pub fn agent_api(&self) -> Option<&dyn AgentApi> {
        self.agent_api.as_deref()
    }

    /// Answers the ABI 1.42 voice and connection calls through `api` (see [`ConnectionApi`]).
    /// `None` makes them answer as for a game that is not networked.
    pub fn set_connection_api(&mut self, api: Option<Box<dyn ConnectionApi>>) {
        self.connection_api = api;
    }

    pub fn connection_api(&self) -> Option<&dyn ConnectionApi> {
        self.connection_api.as_deref()
    }

    /// Answers the ABI 1.43 destruction and soft body calls through `api` (see
    /// [`DestructionApi`]). `None` makes them answer as for entities that are neither.
    pub fn set_destruction_api(&mut self, api: Option<Box<dyn DestructionApi>>) {
        self.destruction_api = api;
    }

    pub fn destruction_api(&self) -> Option<&dyn DestructionApi> {
        self.destruction_api.as_deref()
    }

    /// Answers the ABI 1.44 crowd and post effect calls through `api` (see
    /// [`RenderExtrasApi`]). `None` makes them answer as for entities and effects that are not
    /// there.
    pub fn set_render_extras_api(&mut self, api: Option<Box<dyn RenderExtrasApi>>) {
        self.render_extras_api = api;
    }

    pub fn render_extras_api(&self) -> Option<&dyn RenderExtrasApi> {
        self.render_extras_api.as_deref()
    }

    /// Answers the ABI 1.45 synth calls through `api` (see [`SynthApi`]). `None` makes them
    /// answer as for a synth that is not there.
    pub fn set_synth_api(&mut self, api: Option<Box<dyn SynthApi>>) {
        self.synth_api = api;
    }

    pub fn synth_api(&self) -> Option<&dyn SynthApi> {
        self.synth_api.as_deref()
    }

    /// Answers the ABI 1.46 full-body IK calls through `api` (see [`FullBodyApi`]). `None`
    /// makes them answer as for an entity that is not a humanoid.
    pub fn set_full_body_api(&mut self, api: Option<Box<dyn FullBodyApi>>) {
        self.full_body_api = api;
    }

    pub fn full_body_api(&self) -> Option<&dyn FullBodyApi> {
        self.full_body_api.as_deref()
    }

    /// Lets the ABI 1.47 requirements and observers name engine components through `api` (see
    /// [`ReactivityApi`]). `None` leaves them modules' components only.
    pub fn set_reactivity_api(&mut self, api: Option<Box<dyn ReactivityApi>>) {
        self.reactivity_api = api;
    }

    pub fn reactivity_api(&self) -> Option<&dyn ReactivityApi> {
        self.reactivity_api.as_deref()
    }

    /// Answers the ABI 1.48 crowd agent calls through `api` (see [`CrowdAgentsApi`]). `None`
    /// makes them answer as for an entity that is not a walking crowd.
    pub fn set_crowd_agents_api(&mut self, api: Option<Box<dyn CrowdAgentsApi>>) {
        self.crowd_agents_api = api;
    }

    pub fn crowd_agents_api(&self) -> Option<&dyn CrowdAgentsApi> {
        self.crowd_agents_api.as_deref()
    }

    /// Answers the ABI 1.51 data layer and streaming grid calls through `api` (see
    /// [`WorldPartitionApi`]). `None` makes them answer as for a scene with no world partition.
    pub fn set_world_partition_api(&mut self, api: Option<Box<dyn WorldPartitionApi>>) {
        self.world_partition_api = api;
    }

    pub fn world_partition_api(&self) -> Option<&dyn WorldPartitionApi> {
        self.world_partition_api.as_deref()
    }

    /// Answers ABI 1.51's `locale_set` through `api` (see [`TextApi`]). `None` switches to
    /// string tables already loaded.
    pub fn set_text_api(&mut self, api: Option<Box<dyn TextApi>>) {
        self.text_api = api;
    }

    /// Answers the ABI 1.51 game rules calls the engine owns through `api` (see
    /// [`GameRulesApi`]). `None` makes them answer as for a game without those systems.
    pub fn set_game_rules_api(&mut self, api: Option<Box<dyn GameRulesApi>>) {
        self.game_rules_api = api;
    }

    pub fn game_rules_api(&self) -> Option<&dyn GameRulesApi> {
        self.game_rules_api.as_deref()
    }

    /// Answers the ABI 1.51 spline calls through `api` (see [`SplineApi`]). `None` makes every
    /// entity answer as one without a spline.
    pub fn set_spline_api(&mut self, api: Option<Box<dyn SplineApi>>) {
        self.spline_api = api;
    }

    pub fn spline_api(&self) -> Option<&dyn SplineApi> {
        self.spline_api.as_deref()
    }

    /// Answers the ABI 1.51 procedural calls through `api` (see [`ProceduralApi`]). `None` makes
    /// every entity answer as one that is not a runtime volume.
    pub fn set_procedural_api(&mut self, api: Option<Box<dyn ProceduralApi>>) {
        self.procedural_api = api;
    }

    pub fn procedural_api(&self) -> Option<&dyn ProceduralApi> {
        self.procedural_api.as_deref()
    }

    /// Answers the ABI 1.51 asset calls through `api` (see [`AssetApi`]). `None` makes every
    /// asset answer as one that is not there (and no layout open).
    pub fn set_asset_api(&mut self, api: Option<Box<dyn AssetApi>>) {
        self.asset_api = api;
    }

    pub fn asset_api(&self) -> Option<&dyn AssetApi> {
        self.asset_api.as_deref()
    }

    pub fn text_api(&self) -> Option<&dyn TextApi> {
        self.text_api.as_deref()
    }

    pub fn modules(&self) -> impl Iterator<Item = (ModuleId, &ModuleInfo)> {
        self.modules
            .iter()
            .enumerate()
            .map(|(i, m)| (ModuleId(i), &m.info))
    }

    /// Qualified names (`module.Type`) of all loaded component types.
    /// The ABI minor the module of `type_name` was built against (its
    /// `AckeeModuleDesc::abi_minor`; the host's own for a graph component): the version whose
    /// answers its calls get where an answer changed (ABI 1.51's senses).
    pub fn type_abi_minor(&self, type_name: &str) -> Option<u32> {
        if let Some(index) = self.data_index(type_name) {
            return Some(self.data_types[index].abi_minor);
        }
        let index = *self.type_by_name.get(type_name)?;
        Some(self.ty(index).abi_minor)
    }

    /// The qualified names of every loaded component type, behaviours and data components
    /// (Phase 26) alike, sorted: what scenes, prefabs, the inspector and the Add Component menu
    /// name. [`ScriptHost::is_data_type`] tells them apart.
    pub fn type_names(&self) -> Vec<String> {
        let mut names: Vec<_> = self
            .type_by_name
            .iter()
            .filter(|&(_, &i)| self.ty(i).vtable.is_some())
            .map(|(name, _)| name.clone())
            .collect();
        names.extend(self.data_type_names());
        names.sort();
        names
    }

    /// The behaviour types only: those with objects and callbacks.
    pub fn behaviour_type_names(&self) -> Vec<String> {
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
        if let Some(index) = self.data_index(type_name) {
            return Some(self.data_types[index].component_id);
        }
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
        self.add_module(world, source_path, modified, library, def, false)
    }

    /// Registers a module linked into the executable, given its entry point. Static modules
    /// behave like loaded ones, except that they never hot reload.
    ///
    /// `name` must be the name the module reports.
    ///
    /// # Safety
    /// `init` must be the module's `ackee_module_init` (for C++ modules built with
    /// `ackee_add_module(... STATIC)`, `ackee_module_init_<name>`), linked into this program.
    pub unsafe fn register_static(
        &mut self,
        world: &mut World,
        name: &str,
        init: ackee_script_api::AckeeModuleInitFn,
    ) -> Result<ModuleId, ScriptError> {
        let label = PathBuf::from(format!("<static>/{name}"));
        if self.modules.iter().any(|m| m.source_path == label) {
            return Err(ScriptError::AlreadyLoaded {
                path: label,
                module: name.to_owned(),
            });
        }
        // SAFETY: a linked entry point stays loaded for the life of the process.
        let def = unsafe { module::init_module(&label, init, &api::HOST_API) }?;
        if def.info.name != name {
            return Err(ScriptError::InvalidModule {
                path: label,
                reason: format!("the module calls itself `{}`", def.info.name),
            });
        }
        self.add_module(
            world,
            label,
            None,
            module::LoadedLibrary::linked(),
            def,
            true,
        )
    }

    /// Loads the graph module `name` from the `*.graph.ron` files under `dir` (see
    /// [`Language::Graph`]): component assets become component types `name.File`, function
    /// and macro libraries are available to every graph by file name. Graphs compile against
    /// everything loaded so far, so load C++ and Rust modules first.
    pub fn load_graph_module(
        &mut self,
        world: &mut World,
        name: &str,
        dir: impl AsRef<Path>,
    ) -> Result<ModuleId, ScriptError> {
        let dir = dir.as_ref().to_path_buf();
        if let Some(existing) = self.modules.iter().find(|m| m.source_path == dir) {
            return Err(ScriptError::AlreadyLoaded {
                path: dir,
                module: existing.info.name.clone(),
            });
        }
        let modified = graph::stamp(&dir);
        let compiled = graph::load_module(self, world, name, &dir)?;
        let id = self.add_module(
            world,
            dir.clone(),
            modified,
            module::LoadedLibrary::linked(),
            compiled.def,
            false,
        )?;
        self.modules[id.0].graph_dir = Some(dir);
        self.graph_libraries.extend(compiled.libraries);
        for (asset_name, asset) in compiled.assets {
            self.graph_assets
                .insert(asset_name, (name.to_owned(), asset));
        }
        Ok(id)
    }

    /// Every graph component in the world: its entity and qualified type name.
    pub fn graph_components(&self, world: &World) -> Vec<(Entity, String)> {
        let mut out = Vec::new();
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed.
            let ty = unsafe { ty_ptr.as_ref() };
            if ty.graph.is_none() {
                continue;
            }
            for entity in world.entities_with(ty.component_id) {
                out.push((entity, ty.qualified_name.clone()));
            }
        }
        out
    }

    /// Every entity carrying a script component of any kind, in a stable order.
    ///
    /// What it is for is an engine event that belongs to no entity — the weather's, which
    /// happens to the world rather than to a thing in it. Physics publishes a contact to the
    /// two entities that touched; a bolt of lightning has touched everyone, so it goes to
    /// everyone who is running code. The alternative, delivering only to entities whose graph
    /// declares a handler for that exact event, would be cheaper and is what the dispatch does
    /// anyway — but it would make [`ScriptHost::subscribe`] and [`ScriptHost::take_events`]
    /// silently see nothing in a scene with no graphs in it, which is a worse surprise than a
    /// few events nobody reads.
    ///
    /// The order is by entity bits rather than by the order the types were loaded in, so two
    /// runs of the same scene deliver in the same order.
    pub fn scripted_entities(&self, world: &World) -> Vec<Entity> {
        let mut out = Vec::new();
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed.
            let ty = unsafe { ty_ptr.as_ref() };
            out.extend(world.entities_with(ty.component_id));
        }
        // An entity with two script components on it is one entity.
        out.sort_by_key(|entity| entity.to_bits());
        out.dedup();
        out
    }

    /// Runs `f` with a graph component's compiled program and VM instance, to set up its
    /// debugger or read its state. `None` if the entity has no such graph component.
    pub fn with_graph_instance<T>(
        &self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        f: impl FnOnce(&ackee_graph::vm::Program, &mut ackee_graph::vm::Instance) -> T,
    ) -> Option<T> {
        let qualified = self.resolve_type(type_name).ok()?;
        let (graph, object) = self.graph_object(world, entity, &qualified)?;
        // SAFETY: the object is live, and no callback runs while the host is borrowed here.
        let state = unsafe { graph::object_state(object) };
        Some(f(&graph.program, &mut state.instance))
    }

    /// Runs `f` with a graph VM host acting for `entity`, as a component graph's callbacks
    /// do: engine functions (latent ones' hidden poll and cancel halves included), other
    /// components and function libraries. The engine runs behaviour graphs' functions and
    /// latent tasks through it (Phase 45a).
    pub fn with_graph_host<T>(
        &mut self,
        world: &mut World,
        entity: Entity,
        f: impl FnOnce(&mut dyn ackee_graph::Host) -> T,
    ) -> T {
        let mut state = HostState::new(self);
        let mut out = None;
        state.call_object(world, entity, std::ptr::null_mut(), |ctx| {
            // SAFETY: `ctx` is valid for the call.
            let mut host = graph::GraphHost::new(unsafe { (*ctx).host }, entity, "");
            out = Some(f(&mut host));
            ACKEE_OK
        });
        self.finish(world, state);
        out.expect("the callback always runs")
    }

    /// How many paths graphs' latent `move_to` nodes are walking (Phase 36e). A walk ends when
    /// it arrives or fails, and when the graph that started it goes ([`ScriptHost::despawn`],
    /// a despawn by the engine, a removed component, a hot reload).
    pub fn graph_walks(world: &World) -> usize {
        natives_api::walks(world)
    }

    /// The description of an engine function, hidden halves of latent ones included.
    pub fn native_desc(&self, name: &str) -> Option<FunctionDesc> {
        natives::find(name).map(|n| n.desc.clone())
    }

    /// The graph components whose run the debugger paused, with their call stacks
    /// (innermost frame first).
    pub fn paused_graphs(&self, world: &mut World) -> Vec<GraphPause> {
        self.graph_components(world)
            .into_iter()
            .filter_map(|(entity, type_name)| {
                let stack = self
                    .with_graph_instance(world, entity, &type_name, |program, instance| {
                        ackee_graph::vm::paused_stack(program, instance)
                    })
                    .flatten()?;
                Some(GraphPause {
                    entity,
                    type_name,
                    stack,
                })
            })
            .collect()
    }

    /// Continues a graph component's paused run inside a callback, as an update would run
    /// it: to the next breakpoint, or by a step.
    pub fn resume_graph(
        &mut self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        mode: ackee_graph::vm::StepMode,
    ) -> Result<ackee_graph::vm::Resumed, ScriptError> {
        let qualified = self.resolve_type(type_name)?;
        let Some((graph, object)) = self.graph_object(world, entity, &qualified) else {
            return Err(ScriptError::UnknownType(qualified));
        };
        let mut resumed = ackee_graph::vm::Resumed::NotPaused;
        let mut state = HostState::new(self);
        state.call_object(world, entity, object, |ctx| {
            // SAFETY: the object is live and active; `ctx` is valid for the call.
            resumed = unsafe { graph::run_resume(&graph, object, (*ctx).host, entity, mode) };
            ACKEE_OK
        });
        self.finish(world, state);
        Ok(resumed)
    }

    /// The last value of a node's output pin in a graph component (see
    /// `ackee_graph::vm::pin_value`).
    pub fn graph_pin_value(
        &self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        section: &ackee_graph::Section,
        node: ackee_graph::NodeId,
        pin: &str,
    ) -> Option<PropertyValue> {
        self.with_graph_instance(world, entity, type_name, |program, instance| {
            ackee_graph::vm::pin_value(program, instance, section, node, pin)
                .map(|v| PropertyValue::from(&v))
        })
        .flatten()
    }

    /// The graph runtime and live object of a graph component on an entity.
    pub(crate) fn graph_object(
        &self,
        world: &World,
        entity: Entity,
        qualified: &str,
    ) -> Option<(Arc<graph::GraphRuntime>, *mut u8)> {
        let ty = self.ty(*self.type_by_name.get(qualified)?);
        let graph = ty.graph.clone()?;
        let slot = world
            .get_by_id(entity, ty.component_id)?
            .cast::<ScriptSlot>();
        // SAFETY: the component id belongs to a script type, so the value is a `ScriptSlot`.
        let object = unsafe { slot.as_ref().object };
        (!object.is_null()).then_some((graph, object))
    }

    fn add_module(
        &mut self,
        world: &mut World,
        source_path: PathBuf,
        modified: Option<SystemTime>,
        library: module::LoadedLibrary,
        def: module::ModuleDef,
        linked: bool,
    ) -> Result<ModuleId, ScriptError> {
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
        // Data components, resources and systems (ABI 1.52), after the behaviours so a system's
        // checks see every type. A refusal takes the whole module back out.
        let module_name = def.info.name.clone();
        self.register_functions(module_index, &module_name, &def.functions, def.abi_minor);
        let registered = self
            .register_data(world, module_index, &module_name, &def.data, def.abi_minor)
            .and_then(|_| {
                self.register_resources(world, module_index, &module_name, &def.resources)
            })
            .and_then(|_| {
                self.register_systems(
                    world,
                    module_index,
                    &module_name,
                    &def.systems,
                    def.abi_minor,
                )
            });
        self.publish_data_defaults(world);
        if let Err(error) = registered {
            self.retire_data(world, module_index);
            self.end_functions(module_index);
            self.publish_data_defaults(world);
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
        // What its components require (ABI 1.49), met now that its types are registered, with
        // any earlier module's that were waiting for them.
        self.declare_requirements(module_index, &def.info.name.clone(), &def.components);
        self.modules.push(Module {
            info: def.info,
            source_path,
            library,
            modified,
            linked,
            graph_dir: None,
            types: type_indices,
            pending_change: None,
        });
        self.resolve_declared(world);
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
            functions: component.functions.clone(),
            events: component.events.clone(),
            vtable: Some(component.vtable),
            graph: component.graph.clone(),
            parallel: component.parallel,
            abi_minor: component.abi_minor,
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
        if !world.is_alive(entity) {
            return Err(ScriptError::Ecs(ackee_ecs::EcsError::NoSuchEntity(entity)));
        }
        // A data component (Phase 26) starts as its defaults.
        if let Some(index) = self.data_index(type_name) {
            return self.insert_data_default(world, entity, index);
        }
        let index = *self
            .type_by_name
            .get(type_name)
            .ok_or_else(|| ScriptError::UnknownType(type_name.into()))?;
        insert_script(world, entity, self.types[index])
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
        // Behaviours' and data components' (Phase 26) alike.
        self.fields(type_name)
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
    pub fn property_types(&self, type_name: &str) -> Vec<(String, TypeDesc)> {
        self.fields(type_name)
            .into_iter()
            .map(|f| (f.name, f.ty))
            .collect()
    }

    /// The fields of a reflected struct a data table's `row_type` names (Phase 54c), each with
    /// the column type that holds it (`None` for one no column holds): a component type by its
    /// qualified name, or a struct (`module.Struct`) one of that module's components has among
    /// its properties. `None` for a name no loaded module has.
    pub fn table_row_fields(
        &self,
        row_type: &str,
    ) -> Option<Vec<(String, Option<ackee_gameplay::tables::ColumnType>)>> {
        use ackee_gameplay::tables::ColumnType;
        fn column(ty: &TypeDesc) -> Option<ColumnType> {
            match ty {
                TypeDesc::Bool => Some(ColumnType::Bool),
                TypeDesc::I32 | TypeDesc::I64 | TypeDesc::U32 | TypeDesc::U64 => {
                    Some(ColumnType::Int)
                }
                // An enum is stored as its number.
                TypeDesc::Enum(_) => Some(ColumnType::Int),
                TypeDesc::F32 | TypeDesc::F64 => Some(ColumnType::Float),
                TypeDesc::String => Some(ColumnType::Text),
                TypeDesc::Asset => Some(ColumnType::Asset),
                _ => None,
            }
        }
        fn find<'a>(ty: &'a TypeDesc, name: &str) -> Option<&'a ackee_reflect::StructDesc> {
            match ty {
                TypeDesc::Struct(desc) if desc.name == name => Some(desc),
                TypeDesc::Struct(desc) => desc.fields.iter().find_map(|f| find(&f.ty, name)),
                TypeDesc::Array(inner) | TypeDesc::FixedArray(inner, _) => find(inner, name),
                _ => None,
            }
        }
        let fields: Vec<FieldDesc> = if self.type_by_name.contains_key(row_type) {
            self.fields(row_type)
        } else {
            let (module, name) = row_type.rsplit_once('.')?;
            let prefix = format!("{module}.");
            let mut types: Vec<&String> = self
                .type_by_name
                .keys()
                .filter(|t| t.starts_with(&prefix))
                .collect();
            types.sort();
            types.into_iter().find_map(|t| {
                self.fields(t)
                    .iter()
                    .find_map(|f| find(&f.ty, name))
                    .map(|desc| desc.fields.clone())
            })?
        };
        Some(
            fields
                .into_iter()
                .map(|f| {
                    let ty = column(&f.ty);
                    (f.name, ty)
                })
                .collect(),
        )
    }

    /// The reflected properties of a component type, with their types and metadata.
    pub fn fields(&self, type_name: &str) -> Vec<FieldDesc> {
        if let Some(index) = self.data_index(type_name) {
            return self.data_types[index].fields.clone();
        }
        self.type_by_name
            .get(type_name)
            .map(|&i| self.ty(i).fields.clone())
            .unwrap_or_default()
    }

    /// The functions a component type exposes.
    pub fn functions(&self, type_name: &str) -> Vec<FunctionDesc> {
        self.type_by_name
            .get(type_name)
            .map(|&i| {
                self.ty(i)
                    .functions
                    .iter()
                    .map(|(f, _)| f.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The events a component type can emit.
    pub fn events(&self, type_name: &str) -> Vec<EventDesc> {
        self.type_by_name
            .get(type_name)
            .map(|&i| self.ty(i).events.clone())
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
        Some(unsafe { ackee_reflect::read(&field.ty, object.add(field.offset)) })
    }

    /// Writes a reflected property. Fails if the property doesn't exist or the value
    /// doesn't fit its type.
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
        // A write to a data component is a change its systems' `Changed` terms see.
        if let Some(index) = self.data_index(type_name) {
            world.get_mut_by_id(entity, self.data_types[index].component_id);
        }
        // SAFETY: the object is live and the field lies within it; strings and arrays in it
        // use the engine allocator.
        unsafe { ackee_reflect::write(&field.ty, object.add(field.offset), &value) }.map_err(
            |error| ScriptError::PropertyValue {
                property: property.into(),
                message: error.to_string(),
            },
        )
    }

    /// The type of a property of the script component `component` (short or qualified, as the
    /// engine API names it) on `entity`: `None` if the entity has no such component or the
    /// component no such property. What property animation converts its keys with (Phase 42).
    pub fn field_type(
        &self,
        world: &World,
        entity: Entity,
        component: &str,
        property: &str,
    ) -> Option<ackee_reflect::TypeDesc> {
        self.field_location(world, entity, component, property)
            .map(|(_, field)| field.ty)
    }

    /// Reads a property of a script component named as [`ScriptHost::field_type`] names it.
    pub fn read_field(
        &self,
        world: &World,
        entity: Entity,
        component: &str,
        property: &str,
    ) -> Option<PropertyValue> {
        let qualified = self.resolve_type(component).ok()?;
        self.get_property(world, entity, &qualified, property)
    }

    /// Writes a property of a script component named as [`ScriptHost::field_type`] names it.
    pub fn write_field(
        &self,
        world: &mut World,
        entity: Entity,
        component: &str,
        property: &str,
        value: PropertyValue,
    ) -> Result<(), ScriptError> {
        let qualified = self.resolve_type(component)?;
        self.set_property(world, entity, &qualified, property, value)
    }

    /// The live object and field description of a property, for engine API access by a
    /// (possibly short) type name.
    pub(crate) fn field_location(
        &self,
        world: &World,
        entity: Entity,
        component: &str,
        property: &str,
    ) -> Option<(*mut u8, FieldDesc)> {
        let qualified = self.resolve_type(component).ok()?;
        self.find_property(world, entity, &qualified, property)
            .map(|(object, field)| (object, field.clone()))
    }

    // ----- Functions and events ----------------------------------------------------------

    pub(crate) fn prepare_call(
        &self,
        world: &World,
        entity: Entity,
        component: &str,
        function: &str,
    ) -> Result<PreparedCall, ScriptError> {
        let qualified = self.resolve_type(component)?;
        let index = self.type_by_name[&qualified];
        let ty = self.ty(index);
        let (desc, invoke) = ty
            .functions
            .iter()
            .find(|(f, _)| f.name == function)
            .ok_or_else(|| ScriptError::UnknownFunction {
                type_name: qualified.clone(),
                function: function.into(),
            })?;
        let object = world
            .get_by_id(entity, ty.component_id)
            // SAFETY: the component id belongs to a script type, so the value is a slot.
            .map(|slot| unsafe { slot.cast::<ScriptSlot>().as_ref().object })
            .filter(|object| !object.is_null())
            .ok_or_else(|| ScriptError::MissingComponent {
                entity,
                type_name: qualified.clone(),
            })?;
        Ok(PreparedCall {
            object,
            desc: desc.clone(),
            invoke: *invoke,
            graph: ty.graph.clone(),
            abi_minor: ty.abi_minor,
        })
    }

    /// Calls a function of a script component on an entity with reflected arguments.
    /// Returns its result, if it has one. A function flagged as an RPC goes where the
    /// [`FunctionRouter`] says: a call that runs on another machine returns `Ok(None)`.
    /// The parameter types of `function` of the script component `type_name` on `entity`:
    /// what a sequence's event keys convert their arguments to (Phase 42b).
    pub fn function_params(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
        function: &str,
    ) -> Result<Vec<ackee_reflect::TypeDesc>, ScriptError> {
        let call = self.prepare_call(world, entity, type_name, function)?;
        Ok(call.desc.params.iter().map(|p| p.ty.clone()).collect())
    }

    pub fn call_function(
        &mut self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        function: &str,
        args: &[PropertyValue],
    ) -> Result<Option<PropertyValue>, ScriptError> {
        let call = self.prepare_call(world, entity, type_name, function)?;
        call.desc
            .check_args(args)
            .map_err(ScriptError::InvalidArguments)?;
        let qualified = self.resolve_type(type_name)?;
        match self.route_call(world, entity, &qualified, &call.desc, args) {
            CallRoute::Local | CallRoute::LocalAndRemote => {}
            CallRoute::Remote => return Ok(None),
            CallRoute::Denied(reason) => {
                return Err(ScriptError::CallDenied {
                    function: function.into(),
                    reason,
                });
            }
        }
        self.invoke_prepared(world, entity, function, call, args)
    }

    /// Runs a function here without asking the router: how a machine runs an RPC another
    /// one sent it.
    pub fn invoke_function(
        &mut self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        function: &str,
        args: &[PropertyValue],
    ) -> Result<Option<PropertyValue>, ScriptError> {
        let call = self.prepare_call(world, entity, type_name, function)?;
        call.desc
            .check_args(args)
            .map_err(ScriptError::InvalidArguments)?;
        self.invoke_prepared(world, entity, function, call, args)
    }

    fn invoke_prepared(
        &mut self,
        world: &mut World,
        entity: Entity,
        function: &str,
        call: PreparedCall,
        args: &[PropertyValue],
    ) -> Result<Option<PropertyValue>, ScriptError> {
        if let Some(graph) = call.graph.clone() {
            let values: Vec<ackee_graph::Value> =
                args.iter().map(ackee_graph::Value::from).collect();
            let mut state = HostState::new(self);
            let mut result = Err(String::new());
            let status = state.call_object_for(world, entity, call.object, call.abi_minor, |ctx| {
                // SAFETY: `ctx` is valid for the call and the object is live and active.
                result = unsafe {
                    graph::run_call(&graph, call.object, (*ctx).host, entity, function, &values)
                };
                ACKEE_OK
            });
            self.finish(world, state);
            return match (status, result) {
                (ACKEE_OK, Ok(outputs)) => Ok(call
                    .desc
                    .returns
                    .as_ref()
                    .and(outputs.first().map(PropertyValue::from))),
                (_, Err(message)) => {
                    ackee_core::log::error!(target: "script", function, %message, "graph function failed");
                    Err(ScriptError::FunctionFailed {
                        function: function.into(),
                    })
                }
                _ => Err(ScriptError::FunctionFailed {
                    function: function.into(),
                }),
            };
        }
        let abi_args: Vec<AckeeValue> = args
            .iter()
            .map(values::to_abi_value)
            .collect::<Option<_>>()
            .ok_or_else(|| {
                ScriptError::InvalidArguments(format!(
                    "`{function}` takes values that can't be passed"
                ))
            })?;
        let mut state = HostState::new(self);
        // SAFETY: a zeroed value is a valid "no result".
        let mut result: AckeeValue = unsafe { std::mem::zeroed() };
        let status = state.call_object_for(world, entity, call.object, call.abi_minor, |ctx| {
            // SAFETY: `object` is a live object of the function's type, the arguments match
            // its parameters, and `result` is writable.
            unsafe {
                (call.invoke)(
                    call.object.cast(),
                    ctx,
                    abi_args.as_ptr(),
                    abi_args.len() as u32,
                    &mut result,
                )
            }
        });
        self.finish(world, state);
        if status != ACKEE_OK {
            return Err(ScriptError::FunctionFailed {
                function: function.into(),
            });
        }
        match &call.desc.returns {
            None => Ok(None),
            // SAFETY: results are never strings (checked at load).
            Some(ty) => unsafe { values::from_abi_value(&result, ty) }
                .map(Some)
                .ok_or(ScriptError::FunctionFailed {
                    function: function.into(),
                }),
        }
    }

    /// The graph nodes of everything loaded: engine functions and components (from the
    /// world's `EngineComponents`), every module's components with their fields, functions
    /// and events, and graph modules' assets. Graph modules compile against the same
    /// registry, less their own module's types.
    pub fn graph_registry(&self, world: &World) -> ackee_graph::NodeRegistry {
        graph::registry(self, world, "")
    }

    /// Functions the engine itself provides to visual scripts and tools.
    pub fn native_functions(&self) -> Vec<FunctionDesc> {
        natives::natives()
            .iter()
            .filter(|n| !n.hidden)
            .map(|n| n.desc.clone())
            .collect()
    }

    /// The engine functions as graph nodes: with their palette categories and whether they
    /// wait (Phase 36).
    pub fn native_nodes(&self) -> Vec<ackee_graph::NativeNode> {
        natives::natives()
            .iter()
            .filter(|n| !n.hidden)
            .map(natives::Native::node)
            .collect()
    }

    /// How graphs reach each call of the scripting ABI: the engine nodes that go through it,
    /// or why it has none (Phase 36f). In the ABI table's order.
    pub fn graph_coverage(&self) -> Vec<natives::Coverage> {
        graph_coverage()
    }

    /// Calls an engine-provided function by name.
    pub fn call_native(
        &mut self,
        world: &mut World,
        name: &str,
        args: &[PropertyValue],
    ) -> Result<Option<PropertyValue>, ScriptError> {
        let native = natives::find(name).filter(|n| !n.hidden).ok_or_else(|| {
            ScriptError::UnknownFunction {
                type_name: "engine".into(),
                function: name.into(),
            }
        })?;
        native
            .desc
            .check_args(args)
            .map_err(ScriptError::InvalidArguments)?;
        match native.call {
            natives::NativeCall::World(call) => {
                call(world, args).map_err(ScriptError::InvalidArguments)
            }
            natives::NativeCall::Context(_) => Err(ScriptError::InvalidArguments(format!(
                "`{name}` acts for a component and runs only inside its callbacks"
            ))),
        }
    }

    /// The event `name` declared by a script component on `entity`, with the component's
    /// qualified type.
    pub(crate) fn find_event(
        &self,
        world: &World,
        entity: Entity,
        name: &str,
    ) -> Option<(String, EventDesc)> {
        // In load order, so which of two components declaring the name wins never changes.
        self.types.iter().find_map(|ty| {
            // SAFETY: type records are never freed.
            let ty = unsafe { ty.as_ref() };
            if ty.vtable.is_none() || !world.has_by_id(entity, ty.component_id) {
                return None;
            }
            ty.events
                .iter()
                .find(|e| e.name == name)
                .map(|e| (ty.qualified_name.clone(), e.clone()))
        })
    }

    /// Calls `handler` for every event named `name` as it is delivered.
    pub fn subscribe(
        &mut self,
        name: impl Into<String>,
        handler: impl FnMut(&ScriptEvent) + Send + Sync + 'static,
    ) {
        self.event_handlers.push((name.into(), Box::new(handler)));
    }

    /// Publishes events raised by the engine itself (physics contacts, triggers, broken joints)
    /// through the same registry as gameplay events: subscribers see them, and so does
    /// [`ScriptHost::take_events`].
    pub fn publish(&mut self, events: Vec<ScriptEvent>) {
        self.deliver(events);
    }

    /// Takes the events delivered since the last frame update began (or since last taken).
    pub fn take_events(&mut self) -> Vec<ScriptEvent> {
        std::mem::take(&mut self.events)
    }

    /// Cancels the latent engine calls that graph objects were waiting on when they went --
    /// despawned, removed, reloaded or unloaded -- through each call's `#cancel` engine
    /// function (Phase 36c), so work that outlives its polls ends with the graph that asked:
    /// a `move_to`'s walk, a montage. Calls without a cancel simply stop being polled. Runs at
    /// the start of every update and fixed update, and at once after the host's own despawns,
    /// removals, reloads and unloads; in type order, and for each type in the order its
    /// objects went, so a run cancels the same things in the same order every time.
    pub(crate) fn cancel_orphaned_waits(&mut self, world: &mut World) {
        let mut orphans = Vec::new();
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed.
            let ty = unsafe { ty_ptr.as_ref() };
            if let Some(graph) = &ty.graph {
                orphans.extend(graph.take_orphans());
            }
        }
        for orphan in orphans {
            let cancel = ackee_graph::latent_cancel_name(&orphan.native);
            if natives::find(&cancel).is_none() {
                continue;
            }
            let mut args = orphan.args;
            let result = self.with_graph_host(world, orphan.entity, |host| {
                host.call_native(&cancel, &std::mem::take(&mut args))
            });
            if let Err(error) = result {
                ackee_core::log::warn!(
                    target: "script",
                    %error,
                    native = %orphan.native,
                    "a latent call left by a graph that went could not be cancelled"
                );
            }
        }
    }

    /// Applies what callbacks requested: despawns, then event delivery.
    fn finish(&mut self, world: &mut World, mut state: HostState) {
        let events = std::mem::take(&mut state.events);
        for name in state.take_refusals() {
            if self.warned_parallel.insert(name.clone()) {
                ackee_core::log::warn!(
                    component = %name,
                    "a parallel component reached for something a parallel tick may not do (another entity, or a change to the world's shape); the call returned its default. Remove `parallel` from the type, or move the work into a request."
                );
            }
        }
        let requests = std::mem::take(&mut state.requests);
        self.apply_requests(world, requests);
        // Data components added and removed, and entities spawned with them (ABI 1.52), in the
        // order the callbacks queued them, before the despawns as the despawns come last.
        for queue in state.take_module_commands() {
            queue.apply(world, &mut |world, entity| {
                self.despawn(world, entity);
            });
        }
        for entity in state.take_despawns() {
            self.despawn(world, entity);
        }
        self.deliver(events);
    }

    fn deliver(&mut self, events: Vec<ScriptEvent>) {
        for event in &events {
            let handled = self.types.iter().any(|&ty| {
                // SAFETY: type records are never freed.
                let ty = unsafe { ty.as_ref() };
                ty.graph
                    .as_ref()
                    .is_some_and(|g| graph::handles(g, &event.component, &event.name))
            });
            if handled {
                self.graph_events.push(event.clone());
            }
        }
        self.queue_bound_calls(&events);
        for event in &events {
            for (name, handler) in &mut self.event_handlers {
                if *name == event.name {
                    handler(event);
                }
            }
        }
        self.events.extend(events);
    }

    fn find_property(
        &self,
        world: &World,
        entity: Entity,
        type_name: &str,
        property: &str,
    ) -> Option<(*mut u8, &FieldDesc)> {
        // A data component's fields are in its column (Phase 26).
        if let Some(index) = self.data_index(type_name) {
            return self.data_field(world, entity, index, property);
        }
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
    /// then applies deferred commands such as despawns. Before any of that it makes the calls
    /// bindings and observers (ABI 1.47) queued since the last update or fixed update.
    ///
    /// The host must not be stored inside `world` while this runs (use
    /// `World::resource_scope`).
    pub fn update(&mut self, world: &mut World, delta_seconds: f32) {
        self.elapsed += f64::from(delta_seconds);
        self.cancel_orphaned_waits(world);
        self.run_graph_events(world);
        self.run_bound_calls(world);
        self.run_observer_calls(world);
        self.events.clear();
        self.dispatch(world, delta_seconds, true, None, "on_tick", |vtable| {
            vtable.on_tick
        });
    }

    /// Runs `on_fixed_tick` for every script instance that has begun play, then applies
    /// deferred commands. Call it once per fixed simulation step, before physics.
    ///
    /// `on_begin_play` always comes with an instance's first [`ScriptHost::update`], so an
    /// instance added this frame gets its first fixed tick in the next frame's steps. The calls
    /// observers (ABI 1.47) queued since the last update or fixed update are made first.
    pub fn fixed_update(&mut self, world: &mut World, step_seconds: f32) {
        self.cancel_orphaned_waits(world);
        self.run_observer_calls(world);
        self.dispatch(
            world,
            step_seconds,
            false,
            None,
            "on_fixed_tick",
            |vtable| vtable.on_fixed_tick,
        );
    }

    /// Tells every script instance that has begun play that client `client` joined
    /// (`on_client_connected`). A server calls it.
    pub fn client_connected(&mut self, world: &mut World, client: u32) {
        self.dispatch_client(world, client, "on_client_connected", |vtable| {
            vtable.on_client_connected
        });
        self.publish_client_event(world, client, "ClientConnected");
    }

    /// Raises a client's `ClientConnected` or `ClientDisconnected` on every scripted entity,
    /// for graphs (`event.ClientConnected`), which have no vtable callback for it.
    fn publish_client_event(&mut self, world: &World, client: u32, name: &str) {
        let events = self
            .scripted_entities(world)
            .into_iter()
            .map(|entity| ScriptEvent {
                entity,
                component: NET_COMPONENT.to_owned(),
                name: name.to_owned(),
                args: vec![PropertyValue::I32(
                    i32::try_from(client).unwrap_or(i32::MAX),
                )],
            })
            .collect();
        self.deliver(events);
    }

    /// Tells every script instance that has begun play that client `client` left
    /// (`on_client_disconnected`). A server calls it.
    pub fn client_disconnected(&mut self, world: &mut World, client: u32) {
        self.dispatch_client(world, client, "on_client_disconnected", |vtable| {
            vtable.on_client_disconnected
        });
        self.publish_client_event(world, client, "ClientDisconnected");
    }

    fn dispatch_client(
        &mut self,
        world: &mut World,
        client: u32,
        callback_name: &str,
        callback: impl Fn(&slot::ScriptVTable) -> Option<ackee_script_api::AckeeClientFn>,
    ) {
        let mut state = HostState::new(self);
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated during dispatch.
            let ty = unsafe { ty_ptr.as_ref() };
            let Some(function) = ty.vtable.as_ref().and_then(&callback) else {
                continue;
            };
            for entity in world.entities_with(ty.component_id) {
                let Some(slot_ptr) = world.get_mut_by_id(entity, ty.component_id) else {
                    continue;
                };
                let slot_ptr = slot_ptr.cast::<ScriptSlot>().as_ptr();
                // SAFETY: the component is a live `ScriptSlot`; values are copied out first.
                let (object, begun) = unsafe { ((*slot_ptr).object, (*slot_ptr).begun) };
                if object.is_null() || !begun {
                    continue;
                }
                let status = state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
                    // SAFETY: `object` is a live object of this type and `ctx` is valid.
                    unsafe { function(object.cast(), ctx, client) }
                });
                report_failure(status, callback_name, ty, entity);
            }
        }
        self.finish(world, state);
    }

    /// A client received a new value for `field` of the component `type_name` on `entity`:
    /// runs the property's named `notify` function (if it has one), then the component's
    /// `on_rep_notify`. Returns `false`, doing nothing, for a property without the notify
    /// flag.
    pub fn notify_replicated(
        &mut self,
        world: &mut World,
        entity: Entity,
        type_name: &str,
        field: &str,
    ) -> Result<bool, ScriptError> {
        let qualified = self.resolve_type(type_name)?;
        let ty_ptr = self.types[self.type_by_name[&qualified]];
        // SAFETY: type records are never freed.
        let ty = unsafe { ty_ptr.as_ref() };
        let desc = ty.fields.iter().find(|f| f.name == field).ok_or_else(|| {
            ScriptError::UnknownProperty {
                type_name: qualified.clone(),
                property: field.into(),
            }
        })?;
        if !desc.meta.flags.contains(FieldFlags::REP_NOTIFY) {
            return Ok(false);
        }
        if let Some(graph) = ty.graph.clone() {
            let (_, object) = self
                .graph_object(world, entity, &qualified)
                .ok_or_else(|| ScriptError::MissingComponent {
                    entity,
                    type_name: qualified.clone(),
                })?;
            let mut state = HostState::new(self);
            state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
                // SAFETY: the object is live and active; `ctx` is valid.
                unsafe { graph::run_notify(&graph, object, (*ctx).host, entity, field) };
                ACKEE_OK
            });
            self.finish(world, state);
            return Ok(true);
        }
        if let Some(function) = desc.meta.notify.clone() {
            self.invoke_function(world, entity, &qualified, &function, &[])?;
        }
        let Some(callback) = ty.vtable.and_then(|v| v.on_rep_notify) else {
            return Ok(true);
        };
        // Look the object up again: the notify function may have moved the slot.
        let object = world
            .get_by_id(entity, ty.component_id)
            // SAFETY: the component id belongs to a script type, so the value is a slot.
            .map(|slot| unsafe { slot.cast::<ScriptSlot>().as_ref().object })
            .filter(|object| !object.is_null())
            .ok_or_else(|| ScriptError::MissingComponent {
                entity,
                type_name: qualified.clone(),
            })?;
        let mut state = HostState::new(self);
        let status = state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
            let name = ackee_script_api::AckeeStr {
                data: field.as_ptr().cast(),
                length: field.len(),
            };
            // SAFETY: `object` is a live object of this type, `ctx` is valid, and `name`
            // outlives the call.
            unsafe { callback(object.cast(), ctx, name) }
        });
        self.finish(world, state);
        report_failure(status, "on_rep_notify", ty, entity);
        Ok(true)
    }

    /// `on_fixed_tick` for the scripts of `entities` only: a networked client re-simulating
    /// the entities it predicts.
    pub fn fixed_update_entities(
        &mut self,
        world: &mut World,
        step_seconds: f32,
        entities: &HashSet<Entity>,
    ) {
        self.dispatch(
            world,
            step_seconds,
            false,
            Some(entities),
            "on_fixed_tick",
            |vtable| vtable.on_fixed_tick,
        );
    }

    /// Runs the graph handlers of events delivered since the last update: engine events
    /// published after a physics step, and events components emitted.
    fn run_graph_events(&mut self, world: &mut World) {
        let events = std::mem::take(&mut self.graph_events);
        if events.is_empty() {
            return;
        }
        let mut state = HostState::new(self);
        for event in &events {
            for &ty_ptr in &self.types {
                // SAFETY: type records are never freed and not mutated here.
                let ty = unsafe { ty_ptr.as_ref() };
                let Some(graph) = ty.graph.clone() else {
                    continue;
                };
                if !graph::handles(&graph, &event.component, &event.name) {
                    continue;
                }
                let Some(slot) = world.get_by_id(event.entity, ty.component_id) else {
                    continue;
                };
                // SAFETY: the component is a live `ScriptSlot`.
                let slot = unsafe { *slot.cast::<ScriptSlot>().as_ptr() };
                if slot.object.is_null() || !slot.begun {
                    continue;
                }
                state.call_object_for(world, event.entity, slot.object, ty.abi_minor, |ctx| {
                    // SAFETY: the object is live and active; `ctx` is valid for the call.
                    unsafe {
                        graph::run_component_event(
                            &graph,
                            slot.object,
                            (*ctx).host,
                            event.entity,
                            &event.component,
                            &event.name,
                            &event.args,
                        );
                    }
                    ACKEE_OK
                });
            }
        }
        self.finish(world, state);
    }

    fn dispatch(
        &mut self,
        world: &mut World,
        seconds: f32,
        begin_play: bool,
        only: Option<&HashSet<Entity>>,
        callback_name: &str,
        callback: impl Fn(&slot::ScriptVTable) -> Option<ackee_script_api::AckeeTickFn>,
    ) {
        let mut state = HostState::new(self);

        // The serial pass runs first and, for a type flagged `ACKEE_COMPONENT_PARALLEL`, runs
        // only its `on_begin_play` — constructing an instance can change the world's shape, so
        // it cannot happen on a worker. The parallel pass then ticks everything that has begun,
        // including instances that began a moment ago, so a parallel type gets its begin-play
        // and its first tick in the same frame, exactly as a serial one does.
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated during update.
            let ty = unsafe { ty_ptr.as_ref() };
            let Some(vtable) = ty.vtable else { continue };
            let ticks_in_parallel = ty.parallel && ty.graph.is_none();
            let tick = if ticks_in_parallel {
                None
            } else {
                callback(&vtable)
            };
            if tick.is_none() && !begin_play && ty.graph.is_none() {
                continue;
            }
            let _scope = ackee_core::profile::is_enabled()
                .then(|| ackee_core::profile::scope(ty.qualified_name.clone()));
            for entity in world.entities_with(ty.component_id) {
                if only.is_some_and(|only| !only.contains(&entity)) {
                    continue;
                }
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
                if let Some(graph) = ty.graph.as_deref() {
                    if !begun {
                        // SAFETY: as above.
                        unsafe { (*slot_ptr).begun = true };
                    }
                    let calls = [
                        (!begun).then_some(graph::Lifecycle::BeginPlay),
                        Some(if begin_play {
                            graph::Lifecycle::Tick(seconds)
                        } else {
                            graph::Lifecycle::FixedTick(seconds)
                        }),
                    ];
                    for call in calls.into_iter().flatten() {
                        state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
                            // SAFETY: the object is live and active; `ctx` is valid.
                            unsafe {
                                graph::run_lifecycle(graph, object, (*ctx).host, entity, call)
                            };
                            ACKEE_OK
                        });
                    }
                    continue;
                }
                if !begun {
                    // SAFETY: as above; set before the callback in case it moves the slot.
                    unsafe { (*slot_ptr).begun = true };
                    if let Some(begin) = vtable.on_begin_play {
                        let status =
                            state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
                                // SAFETY: `object` is a live object of this type and `ctx` is valid for the call.
                                unsafe { begin(object.cast(), ctx) }
                            });
                        report_failure(status, "on_begin_play", ty, entity);
                    }
                }
                if let Some(tick) = tick {
                    let status =
                        state.call_object_for(world, entity, object, ty.abi_minor, |ctx| {
                            // SAFETY: as above.
                            unsafe { tick(object.cast(), ctx, seconds) }
                        });
                    report_failure(status, callback_name, ty, entity);
                }
            }
        }

        // The parallel types' ticks, in chunks across the pool.
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated during update.
            let ty = unsafe { ty_ptr.as_ref() };
            if !ty.parallel || ty.graph.is_some() {
                continue;
            }
            let Some(vtable) = ty.vtable else { continue };
            let Some(tick) = callback(&vtable) else {
                continue;
            };
            self.dispatch_parallel(world, &mut state, ty, seconds, only, callback_name, tick);
        }

        self.finish(world, state);
    }

    /// Runs one parallel type's ticks in row chunks across the engine's workers.
    ///
    /// Each worker gets its own [`HostState`], so what a callback queues — despawns, events,
    /// refusals — is its own; the chunks come back in order and are merged into the caller's
    /// state in entity order, which is the order a serial run would have produced.
    ///
    /// `on_begin_play` is *not* run here. An instance's first tick comes with its begin-play,
    /// which constructs and can insert, so a type's new instances are left to the serial pass
    /// and pick up their parallel ticks from the next frame.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_parallel(
        &self,
        world: &mut World,
        state: &mut HostState,
        ty: &slot::ScriptType,
        seconds: f32,
        only: Option<&HashSet<Entity>>,
        callback_name: &str,
        tick: ackee_script_api::AckeeTickFn,
    ) {
        let entities: Vec<Entity> = world
            .entities_with(ty.component_id)
            .into_iter()
            .filter(|e| only.is_none_or(|only| only.contains(e)))
            .collect();
        if entities.is_empty() {
            return;
        }
        let _scope = ackee_core::profile::is_enabled()
            .then(|| ackee_core::profile::scope(ty.qualified_name.clone()));

        // Instances that have not begun play yet are left to the serial pass.
        let ready: Vec<TickTarget> = entities
            .into_iter()
            .filter_map(|entity| {
                let slot_ptr = world.get_mut_by_id(entity, ty.component_id)?;
                let slot_ptr = slot_ptr.cast::<ScriptSlot>().as_ptr();
                // SAFETY: the component is a live `ScriptSlot`.
                let (object, begun) = unsafe { ((*slot_ptr).object, (*slot_ptr).begun) };
                (!object.is_null() && begun).then_some(TickTarget { entity, object })
            })
            .collect();
        if ready.is_empty() {
            return;
        }

        let shared = ParallelTick {
            world,
            host: self,
            ty,
        };
        let name = ty.qualified_name.as_str();
        let chunks = ackee_core::tasks::par_chunks(&ready, PARALLEL_TICK_CHUNK, |_, chunk| {
            // Naming the whole value is not redundant: a closure captures a struct's *fields*
            // one by one, which would capture the bare raw pointers and lose the `Send` and
            // `Sync` that `ParallelTick` carries deliberately.
            #[allow(clippy::redundant_locals)]
            let shared = shared;
            // SAFETY: every callback of a parallel type may touch only its own entity — the
            // engine API refuses anything else (see `HostState::parallel`) — so the workers'
            // reaches into the world are disjoint, and nothing here changes its shape.
            let mut worker = unsafe { HostState::for_chunk(&*shared.host, shared.world, name) };
            worker.caller_minor = ty.abi_minor;
            for entry in chunk {
                let (entity, object) = (entry.entity, entry.object);
                let status = worker.call_object_raw(entity, object, |ctx| {
                    // SAFETY: the object is a live object of this type and `ctx` is valid.
                    unsafe { tick(object.cast(), ctx, seconds) }
                });
                // SAFETY: type records are never freed or moved.
                report_failure(status, callback_name, unsafe { &*shared.ty }, entity);
            }
            worker.into_queues()
        });

        for queues in chunks {
            state.merge_from_chunk(queues);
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
        let destroyed = ScriptEvent {
            entity,
            component: ENTITY_COMPONENT.to_owned(),
            name: DESTROYED_EVENT.to_owned(),
            args: Vec::new(),
        };
        // The entity's own graphs hear `Destroyed` first, while it is still whole.
        self.run_graph_event_now(world, &destroyed);
        // A listener being despawned is called no more; bindings to this entity's events
        // still hear its `Destroyed`.
        self.drop_bindings(entity, true);
        let mut state = HostState::new(self);
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated here.
            let ty = unsafe { ty_ptr.as_ref() };
            let (Some(vtable), Some(slot)) = (ty.vtable, world.get_by_id(entity, ty.component_id))
            else {
                continue;
            };
            // SAFETY: the component is a live `ScriptSlot`.
            let slot = unsafe { *slot.cast::<ScriptSlot>().as_ptr() };
            if let (Some(graph), true, false) =
                (ty.graph.clone(), slot.begun, slot.object.is_null())
            {
                state.call_object_for(world, entity, slot.object, ty.abi_minor, |ctx| {
                    // SAFETY: the object is live and active; `ctx` is valid.
                    unsafe {
                        graph::run_lifecycle(
                            &graph,
                            slot.object,
                            (*ctx).host,
                            entity,
                            graph::Lifecycle::EndPlay,
                        );
                    }
                    ACKEE_OK
                });
                continue;
            }
            if let (Some(end), true, false) =
                (vtable.on_end_play, slot.begun, slot.object.is_null())
            {
                let status =
                    state.call_object_for(world, entity, slot.object, ty.abi_minor, |ctx| {
                        // SAFETY: `object` is a live object of this type.
                        unsafe { end(slot.object.cast(), ctx) }
                    });
                report_failure(status, "on_end_play", ty, entity);
            }
        }
        // Despawns requested from on_end_play are applied too, with their children, but
        // without running theirs: without a limit they could cascade forever, so only direct
        // requests are honoured.
        let events = std::mem::take(&mut state.events);
        let extra = state.take_despawns();
        self.release(world, entity);
        let despawned = world.despawn(entity);
        for other in extra {
            if other != entity && world.is_alive(other) {
                let family = ackee_scene::hierarchy::with_descendants(world, other);
                ackee_scene::hierarchy::detach(world, other);
                for &member in family.iter().rev() {
                    self.release(world, member);
                    world.despawn(member);
                }
            }
        }
        let mut events = events;
        events.push(destroyed);
        self.deliver(events);
        self.drop_bindings(entity, false);
        // Its observers (ABI 1.47) end with it, and what its graphs were waiting on.
        api_reactivity::drop_observers(world, |o| o.observer == entity);
        self.cancel_orphaned_waits(world);
        despawned
    }

    /// Runs `event` on the graphs of its entity at once, rather than at the next update.
    fn run_graph_event_now(&mut self, world: &mut World, event: &ScriptEvent) {
        let mut state = HostState::new(self);
        for &ty_ptr in &self.types {
            // SAFETY: type records are never freed and not mutated here.
            let ty = unsafe { ty_ptr.as_ref() };
            let Some(graph) = ty.graph.clone() else {
                continue;
            };
            if !graph::handles(&graph, &event.component, &event.name) {
                continue;
            }
            let Some(slot) = world.get_by_id(event.entity, ty.component_id) else {
                continue;
            };
            // SAFETY: the component is a live `ScriptSlot`.
            let slot = unsafe { *slot.cast::<ScriptSlot>().as_ptr() };
            if slot.object.is_null() || !slot.begun {
                continue;
            }
            state.call_object_for(world, event.entity, slot.object, ty.abi_minor, |ctx| {
                // SAFETY: the object is live and active; `ctx` is valid for the call.
                unsafe {
                    graph::run_component_event(
                        &graph,
                        slot.object,
                        (*ctx).host,
                        event.entity,
                        &event.component,
                        &event.name,
                        &event.args,
                    );
                }
                ACKEE_OK
            });
        }
        self.finish(world, state);
    }

    /// Runs one script component's `on_end_play` (or its graph's `EndPlay`), if it began.
    fn end_play_one(&mut self, world: &mut World, entity: Entity, qualified: &str) {
        let Some(&index) = self.type_by_name.get(qualified) else {
            return;
        };
        let ty_ptr = self.types[index];
        // SAFETY: type records are never freed and not mutated here.
        let ty = unsafe { ty_ptr.as_ref() };
        let (Some(vtable), Some(slot)) = (ty.vtable, world.get_by_id(entity, ty.component_id))
        else {
            return;
        };
        // SAFETY: the component is a live `ScriptSlot`.
        let slot = unsafe { *slot.cast::<ScriptSlot>().as_ptr() };
        if !slot.begun || slot.object.is_null() {
            return;
        }
        let mut state = HostState::new(self);
        if let Some(graph) = ty.graph.clone() {
            state.call_object_for(world, entity, slot.object, ty.abi_minor, |ctx| {
                // SAFETY: the object is live and active; `ctx` is valid.
                unsafe {
                    graph::run_lifecycle(
                        &graph,
                        slot.object,
                        (*ctx).host,
                        entity,
                        graph::Lifecycle::EndPlay,
                    );
                }
                ACKEE_OK
            });
        } else if let Some(end) = vtable.on_end_play {
            let status = state.call_object_for(world, entity, slot.object, ty.abi_minor, |ctx| {
                // SAFETY: `object` is a live object of this type.
                unsafe { end(slot.object.cast(), ctx) }
            });
            report_failure(status, "on_end_play", ty, entity);
        }
        self.finish(world, state);
    }

    fn release(&self, world: &mut World, entity: Entity) {
        if let Some(cleanup) = self.despawn_cleanup {
            cleanup(world, entity);
        }
    }

    // ----- Hot reload --------------------------------------------------------------------

    /// Checks module files for changes and reloads the ones that have settled.
    pub fn poll_hot_reload(&mut self, world: &mut World) -> Vec<Result<ReloadReport, ScriptError>> {
        let now = Instant::now();
        let mut ready = Vec::new();
        for (index, module) in self.modules.iter_mut().enumerate() {
            if module.linked {
                continue;
            }
            let modified = match &module.graph_dir {
                Some(dir) => graph::stamp(dir),
                None => file_modified(&module.source_path),
            };
            let Some(modified) = modified else {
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
                let started = Instant::now();
                let result = self.reload_module(world, ModuleId(index));
                match &result {
                    Ok(report) => ackee_core::log::info!(
                        module = %report.module,
                        instances = report.instances_migrated,
                        properties = report.properties_restored,
                        // Loading the new copy and moving the state over, which
                        // docs/perf.md's hot reload row reads.
                        reload_us = started.elapsed().as_micros() as u64,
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
        if self.modules[module_index].linked {
            return Err(ScriptError::StaticModule(
                self.modules[module_index].info.name.clone(),
            ));
        }
        let source_path = self.modules[module_index].source_path.clone();
        let graph_dir = self.modules[module_index].graph_dir.clone();
        let modified = match &graph_dir {
            Some(dir) => graph::stamp(dir),
            None => file_modified(&source_path),
        };
        // Mark the change as seen even if loading fails, so a broken build isn't retried every frame.
        self.modules[module_index].modified = modified;
        self.modules[module_index].pending_change = None;

        // 1. Load and validate the new version first; on failure the old one keeps running.
        let old_name = self.modules[module_index].info.name.clone();
        let (new_library, def) = match &graph_dir {
            Some(dir) => {
                let compiled = graph::load_module(self, world, &old_name, dir)?;
                self.graph_libraries.extend(compiled.libraries);
                self.graph_assets
                    .retain(|_, (module, _)| *module != old_name);
                for (asset_name, asset) in compiled.assets {
                    self.graph_assets
                        .insert(asset_name, (old_name.clone(), asset));
                }
                (module::LoadedLibrary::linked(), compiled.def)
            }
            None => module::load(&source_path, &api::HOST_API)?,
        };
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
                && let Ok(prototype) = create_object(ty_ptr)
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

        // What the old objects' graphs were waiting on ends with them, before their runtimes
        // are swapped for the new ones'.
        self.cancel_orphaned_waits(world);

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
                        (*ty_ptr).functions = component.functions.clone();
                        (*ty_ptr).events = component.events.clone();
                        (*ty_ptr).vtable = Some(component.vtable);
                        (*ty_ptr).graph = component.graph.clone();
                        (*ty_ptr).parallel = component.parallel;
                        (*ty_ptr).abi_minor = component.abi_minor;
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
        // Its systems stop before the old code goes (a body the schedule still holds for the
        // rest of a stage sees the flag and returns); the new ones are handed over below.
        self.end_systems(world, module_index);
        self.end_functions(module_index);
        let old_library = std::mem::replace(&mut self.modules[module_index].library, new_library);
        old_library.unload();
        self.modules[module_index].info = def.info.clone();
        // Data components whose layout changed move into the new one by field name and type;
        // resources too (Phase 26).
        let reloaded = self.reload_data(world, module_index, &old_name, &def, &mut report);
        self.publish_data_defaults(world);
        reloaded?;
        self.register_functions(module_index, &old_name, &def.functions, def.abi_minor);
        self.register_systems(world, module_index, &old_name, &def.systems, def.abi_minor)?;

        for component in &def.components {
            let qualified = format!("{old_name}.{}", component.name);
            if !self.type_by_name.contains_key(&qualified) {
                new_types.push(self.register_type(world, module_index, &old_name, component)?);
                report.types_added.push(qualified);
            }
        }
        self.modules[module_index].types = new_types;
        if !report.types_added.is_empty() {
            // A data rule may name a type that has just come.
            self.publish_systems(world);
        }
        // What its components require (ABI 1.49), read again: the old declarations end, and
        // the new ones are met from now on with whatever else was waiting.
        self.end_declared(world, |module| module == module_index);
        self.declare_requirements(module_index, &old_name, &def.components);
        self.resolve_declared(world);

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
            match create_object(ty_ptr) {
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
        // Systems stop first, then data leaves its entities (Phase 26).
        self.clear_data_rules(world);
        for index in 0..self.modules.len() {
            self.end_systems(world, index);
            self.end_functions(index);
            self.retire_data(world, index);
        }
        self.publish_data_defaults(world);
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
        self.graph_libraries.clear();
        self.graph_assets.clear();
        self.graph_events.clear();
        // What the graphs were waiting on ends with them.
        self.cancel_orphaned_waits(world);
        // No component is left to observe with (ABI 1.47), and no module to declare what a
        // component requires or to make a required module component.
        self.end_declared(world, |_| true);
        api_reactivity::drop_observers(world, |_| true);
        api_reactivity::drop_requirements(world);
        if let Some(pending) = world.resource_mut::<PendingObserverCalls>() {
            pending.0.clear();
        }
        for module in self.modules.drain(..) {
            module.library.unload();
        }
    }
}

/// Constructs a new object of a script type: the module's constructor, or a graph's defaults.
fn create_object(ty_ptr: NonNull<ScriptType>) -> Result<NonNull<u8>, ScriptError> {
    // SAFETY: type records are never freed.
    let ty = unsafe { ty_ptr.as_ref() };
    let vtable = ty
        .vtable
        .ok_or_else(|| ScriptError::UnknownType(ty.qualified_name.clone()))?;
    let object = slot::allocate(ty.layout);
    if let Some(graph) = &ty.graph {
        // SAFETY: a fresh allocation of the type's layout.
        unsafe { graph::construct(graph, object.as_ptr(), ty.layout.size()) };
        return Ok(object);
    }
    // SAFETY: `object` is a fresh allocation of the type's size and alignment.
    let status = unsafe { (vtable.construct)(object.as_ptr().cast()) };
    if status != ACKEE_OK {
        // SAFETY: construction failed, so there is no object to destruct; free the memory.
        unsafe { slot::deallocate(object, ty.layout) };
        return Err(ScriptError::ConstructFailed(ty.qualified_name.clone()));
    }
    Ok(object)
}

/// Creates a script component of the type `ty_ptr` on a live `entity`, replacing an existing
/// one: [`ScriptHost::add_script`], and what a required module component (ABI 1.47) adds.
fn insert_script(
    world: &mut World,
    entity: Entity,
    ty_ptr: NonNull<ScriptType>,
) -> Result<(), ScriptError> {
    let object = create_object(ty_ptr)?;
    let mut slot = ScriptSlot {
        object: object.as_ptr(),
        ty: ty_ptr.as_ptr(),
        begun: false,
    };
    // SAFETY: type records are never freed.
    let component_id = unsafe { ty_ptr.as_ref() }.component_id;
    // SAFETY: the slot is a valid `ScriptSlot` value for this component id; on success the
    // world owns it (and through it, the object).
    let result =
        unsafe { world.insert_by_id(entity, component_id, NonNull::from(&mut slot).cast()) };
    if let Err(e) = result {
        // SAFETY: the world did not take ownership; destroy the object ourselves.
        unsafe { slot::destroy_object(slot.object, slot.ty) };
        return Err(ScriptError::Ecs(e));
    }
    Ok(())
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

/// A graph component whose run the debugger paused.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphPause {
    pub entity: Entity,
    /// The qualified type name.
    pub type_name: String,
    /// Innermost frame first: the node it stopped at, then the nodes that called it.
    pub stack: Vec<ackee_graph::vm::StackEntry>,
}
