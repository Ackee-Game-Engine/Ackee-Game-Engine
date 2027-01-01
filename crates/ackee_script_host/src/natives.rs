//! Functions the engine provides by name, described like module functions so tools,
//! visual scripts (Phase 10) and RPCs (Phase 9) see one registry.
//!
//! This is the one description of every engine call a graph can make (Phase 36a). Each row
//! gives the call's name, parameters and results as reflection v2 types, its palette category,
//! whether it waits (a latent node), and the ABI calls it goes through. The graph registry's
//! nodes come from it, and a test holds it to the ABI table: every call there is reached by a
//! row here or is on [`NOT_FOR_GRAPHS`] with a reason.

use std::sync::OnceLock;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_graph::AssetType;
use ackee_physics::Physics;
use ackee_reflect::{FunctionDesc, FunctionFlags, ParamDesc, PropertyValue, TypeDesc};
use ackee_scene::{Globals, PrefabRequest, Transform};

use crate::api_gameplay::{find_named, requests};

pub(crate) type NativeFn =
    fn(&mut World, &[PropertyValue]) -> Result<Option<PropertyValue>, String>;

pub(crate) struct Native {
    pub(crate) desc: FunctionDesc,
    pub(crate) call: NativeCall,
    /// The palette category below `Engine`, `|`-separated.
    pub(crate) category: &'static str,
    /// The ABI calls (fields of `AckeeApi`) this function reaches.
    pub(crate) covers: &'static [&'static str],
    /// A latent node: the call answers a handle, and `<name>#poll` says how it is doing.
    pub(crate) latent: bool,
    /// Not a node of its own: a latent function's poll.
    pub(crate) hidden: bool,
}

impl Native {
    /// Files the function under a palette category and names the ABI calls it reaches.
    pub(crate) fn at(mut self, category: &'static str, covers: &'static [&'static str]) -> Self {
        self.category = category;
        self.covers = covers;
        self
    }

    /// The node as the graph registry sees it.
    pub(crate) fn node(&self) -> ackee_graph::NativeNode {
        ackee_graph::NativeNode {
            function: self.desc.clone(),
            category: self.category.to_owned(),
            latent: self.latent,
            assets: asset_types(&self.desc.name)
                .iter()
                .map(|(param, ty)| ((*param).to_owned(), *ty))
                .collect(),
        }
    }
}

/// What each engine function's asset parameters load (Phase 38b), so the graph editor's asset
/// picker offers files of that type. A test holds every asset parameter of every node to a row
/// here; a function's hidden poll and cancel take the start's parameters and share its row.
pub(crate) fn asset_types(function: &str) -> &'static [(&'static str, AssetType)] {
    use AssetType::*;
    let function = function.split('#').next().unwrap_or(function);
    match function {
        "play_sound" | "sound_play_at" | "music_play" | "music_stinger" | "play_on_beat" => {
            &[("path", Sound)]
        }
        "sound_play_loop" => &[("sound", Sound)],
        "sound_container_play" | "sound_container_play_at" => &[("path", SoundContainer)],
        "spawn_prefab" | "spawn_prefab_with" => &[("path", Prefab)],
        "net_spawn" => &[("prefab", Prefab)],
        "load_scene" | "add_scene" | "change_scene" => &[("path", Scene)],
        "ui_image" | "ui_nine_slice" | "ui_quad" => &[("path", Texture)],
        "ui_font" => &[("path", Font)],
        "play_sequence" | "start_sequence" | "play_shot" | "start_shot" => &[("path", Sequence)],
        "play_property_clip" => &[("path", PropertyClip)],
        "play_animation_graph" => &[("path", AnimationGraph)],
        "play_synth" | "play_synth_at" => &[("path", SynthGraph)],
        "play_face_performance" => &[("path", FacePerformance)],
        "start_behaviour" => &[("tree", BehaviourTree)],
        "env_query" | "env_query_best" => &[("query", EnvironmentQuery)],
        "sky_set" | "sky_blend" => &[("sky", Sky)],
        "set_forecast" => &[("forecast", Forecast)],
        "apply_effect" => &[("effect", Effect)],
        "table_number" | "table_text" | "table_rows" => &[("table", Table)],
        _ => &[],
    }
}

/// Engine functions whose asset parameter takes any file: they load whatever they are given.
#[cfg(test)]
const ANY_ASSET: &[&str] = &["preload", "asset_state"];

/// A latent engine function as its two rows: the start, which answers a `u64` handle, and its
/// hidden poll, which takes the handle and the start's arguments again and answers
/// `(done, ok, outputs...)` as a struct. `outputs` are the node's outputs once it is done.
pub(crate) fn latent(
    name: &'static str,
    params: &[(&str, TypeDesc)],
    outputs: &[(&str, TypeDesc)],
    start: crate::natives_context::ContextFn,
    poll: crate::natives_context::ContextFn,
) -> [Native; 2] {
    let returns = (!outputs.is_empty()).then(|| outputs_struct(name, outputs));
    let mut poll_params = vec![("handle", TypeDesc::U64)];
    poll_params.extend(params.iter().cloned());
    let mut poll_outputs = vec![("done", TypeDesc::Bool), ("ok", TypeDesc::Bool)];
    poll_outputs.extend(outputs.iter().cloned());
    [
        Native {
            desc: describe(name, FunctionFlags::default(), params, returns),
            call: NativeCall::Context(start),
            category: "",
            covers: &[],
            latent: true,
            hidden: false,
        },
        Native {
            desc: FunctionDesc {
                flags: FunctionFlags::default(),
                ..describe(
                    &ackee_graph::latent_poll_name(name),
                    FunctionFlags::default(),
                    &poll_params,
                    Some(outputs_struct(name, &poll_outputs)),
                )
            },
            call: NativeCall::Context(poll),
            category: "",
            covers: &[],
            latent: false,
            hidden: true,
        },
    ]
}

/// A latent engine function's hidden cancel (see [`ackee_graph::latent_cancel_name`]): takes
/// the handle and the start's arguments again and ends the work early.
pub(crate) fn latent_cancel(
    name: &'static str,
    params: &[(&str, TypeDesc)],
    cancel: crate::natives_context::ContextFn,
) -> Native {
    let mut cancel_params = vec![("handle", TypeDesc::U64)];
    cancel_params.extend(params.iter().cloned());
    Native {
        desc: describe(
            &ackee_graph::latent_cancel_name(name),
            FunctionFlags::default(),
            &cancel_params,
            None,
        ),
        call: NativeCall::Context(cancel),
        category: "",
        covers: &[],
        latent: false,
        hidden: true,
    }
}

/// A struct type the graph registry splits into output pins (its name ends in `.Outputs`).
pub(crate) fn outputs_struct(name: &str, fields: &[(&str, TypeDesc)]) -> TypeDesc {
    TypeDesc::Struct(std::sync::Arc::new(ackee_reflect::StructDesc {
        name: format!("native.{name}.Outputs"),
        size: 0,
        align: 1,
        fields: fields
            .iter()
            .map(|(field, ty)| ackee_reflect::FieldDesc::new(*field, ty.clone(), 0))
            .collect(),
    }))
}

/// Several results, in the order of the outputs struct's fields.
pub(crate) fn results(values: Vec<(&str, PropertyValue)>) -> PropertyValue {
    PropertyValue::Struct(
        values
            .into_iter()
            .map(|(field, value)| (field.to_owned(), value))
            .collect(),
    )
}

/// How an engine function runs.
#[derive(Clone, Copy)]
pub(crate) enum NativeCall {
    /// With the world alone; tools can call it too.
    World(NativeFn),
    /// For a component, inside one of its callbacks (see `natives_context`).
    Context(crate::natives_context::ContextFn),
}

fn native(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
    call: NativeFn,
) -> Native {
    Native {
        desc: describe(name, flags, params, returns),
        call: NativeCall::World(call),
        category: "",
        covers: &[],
        latent: false,
        hidden: false,
    }
}

/// A graph-callable function description.
pub(crate) fn describe(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
) -> FunctionDesc {
    FunctionDesc {
        name: name.to_owned(),
        flags: flags | FunctionFlags::GRAPH_CALLABLE,
        params: params
            .iter()
            .map(|(name, ty)| ParamDesc {
                name: (*name).to_owned(),
                ty: ty.clone(),
            })
            .collect(),
        returns,
    }
}

fn entity_bits(entity: Option<Entity>) -> PropertyValue {
    PropertyValue::Entity(entity.map_or(0, Entity::to_bits))
}

fn text(value: &PropertyValue) -> &str {
    match value {
        PropertyValue::String(s) | PropertyValue::Asset(s) => s,
        _ => "",
    }
}

fn vec3(value: &PropertyValue) -> Vec3 {
    match value {
        PropertyValue::Vec3(v) => Vec3::from(*v),
        _ => Vec3::ZERO,
    }
}

/// The engine function called `name`, hidden polls included.
pub(crate) fn find(name: &str) -> Option<&'static Native> {
    static INDEX: OnceLock<std::collections::HashMap<&'static str, usize>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        natives()
            .iter()
            .enumerate()
            .map(|(i, n)| (n.desc.name.as_str(), i))
            .collect()
    });
    index.get(name).map(|&i| &natives()[i])
}

/// How graphs reach one call of the scripting ABI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// The field of `AckeeApi`.
    pub call: &'static str,
    /// The engine nodes that go through it, as `native.<name>` keys.
    pub nodes: Vec<String>,
    /// Why it has no node of its own, when it has none.
    pub excluded: Option<&'static str>,
}

/// Why the string and array calls have no node.
const ABI_MEMORY: &str =
    "the ABI's own memory: graphs hold strings and arrays as values, never ABI buffers";
/// Why the consent calls have no node.
const CONSENT: &str = "consent to crash reports and telemetry is the player's, asked by the \
                       game's own settings screen (ADR 0074): it is not gameplay";
/// Why the profiling calls have no node.
const PROFILING: &str = "a scope opened by one node and closed by another is left open by a \
                         branch or a wait; the Profiler already times each graph component's \
                         callbacks";

/// Why the weather's event calls have no node.
const WEATHER_EVENTS: &str = "graphs hear the weather's events as `event.WeatherChanged` and \
                              `event.Lightning` nodes, delivered rather than polled";

/// The ABI calls graphs reach other ways or have no business making, with the reason.
pub(crate) const NOT_FOR_GRAPHS: &[(&str, &str)] = &[
    (
        "net_connection_events",
        "a graph sees a connection come back or a host change by reading `net_reconnecting` \
         and the session's state each frame; a frame's list of events does not fit one node's \
         outputs",
    ),
    (
        "player_events",
        "a graph sees players join and go by reading `player_count` and `player_info` each \
         frame; a frame's list of events does not fit one node's outputs",
    ),
    ("string_assign", ABI_MEMORY),
    ("string_release", ABI_MEMORY),
    ("array_resize", ABI_MEMORY),
    ("array_release", ABI_MEMORY),
    (
        "call_function",
        "graphs call component functions with `call.<Type>.<function>` nodes",
    ),
    (
        "component_get_field",
        "graphs read component fields with `get.<Type>.<field>` nodes",
    ),
    (
        "component_set_field",
        "graphs write component fields with `set.<Type>.<field>` nodes",
    ),
    (
        "event_emit",
        "a graph emits the events its asset declares with `event.Emit.<name>` nodes",
    ),
    (
        "event_bind",
        "graphs bind with `event.Bind.<Component>.<event>` nodes, which name the handler",
    ),
    (
        "event_unbind",
        "graphs unbind with `event.Unbind.<Component>.<event>` nodes",
    ),
    (
        "net_call_rpc",
        "RPC-flagged graph functions and custom events send themselves when called",
    ),
    ("net_has_authority", "the built-in `net.HasAuthority` node"),
    (
        "net_is_locally_controlled",
        "the built-in `net.IsLocallyControlled` node",
    ),
    ("net_is_server", "the built-in `net.IsServer` node"),
    ("profile_begin", PROFILING),
    ("profile_end", PROFILING),
    (
        "test_fail",
        "tests are components of Rust and C++ modules that `ackee test` runs (Phase 44d); a \
         graph module declares none",
    ),
    (
        "test_pass",
        "tests are components of Rust and C++ modules that `ackee test` runs (Phase 44d); a \
         graph module declares none",
    ),
    ("weather_event_count", WEATHER_EVENTS),
    ("weather_event", WEATHER_EVENTS),
    ("consent_get", CONSENT),
    ("consent_set", CONSENT),
    ("crash_reports_pending", CONSENT),
    ("asset_read_text", ASSET_TEXT),
    ("asset_generation", ASSET_TEXT),
    ("system_query_next", SYSTEMS),
    ("system_mark_changed", SYSTEMS),
    ("system_resource", SYSTEMS),
    ("data_handle", DATA_ACCESS),
    ("resource_handle", DATA_ACCESS),
    ("data_get", DATA_ACCESS),
    ("resource_get", DATA_ACCESS),
    ("command_spawn", COMMANDS),
    ("command_insert", COMMANDS),
    ("command_remove", COMMANDS),
    ("command_despawn", COMMANDS),
    ("mesh_create", RUNTIME_MESHES),
    ("mesh_update", RUNTIME_MESHES),
    ("mesh_destroy", RUNTIME_MESHES),
    ("material_create", RUNTIME_MESHES),
    ("material_load", RUNTIME_MESHES),
    ("material_destroy", RUNTIME_MESHES),
    ("mesh_spawn", RUNTIME_MESHES),
    ("mesh_set_of", RUNTIME_MESHES),
    ("terrain_sculpt", TERRAFORMING),
    ("terrain_flatten_path", TERRAFORMING),
    ("terrain_paint", TERRAFORMING),
    ("rule_count", RULE_LISTING),
    ("rule_name", RULE_LISTING),
    ("rule_stage", RULE_LISTING),
    ("engine_component_count", SCHEMAS),
    ("engine_component_name", SCHEMAS),
    ("component_schema", SCHEMAS),
    ("component_field", SCHEMAS),
    (
        "event_send",
        "its data is raw bytes, which no pin carries; `native.trigger_event` raises the same event \
         without data",
    ),
    ("system_event_count", SYSTEM_EVENTS),
    ("system_event", SYSTEM_EVENTS),
    ("terrain_cut_holes", TERRAFORMING),
    ("terrain_fill_holes", TERRAFORMING),
    ("terrain_is_hole_at", TERRAFORMING),
    ("terrain_tunnel_create", TERRAFORMING),
    ("terrain_tunnel_remove", TERRAFORMING),
    ("terrain_set_xray", TERRAFORMING),
    ("water_fill", WATER_BODIES),
    ("water_set_level", WATER_BODIES),
    ("water_level_of", WATER_BODIES),
    ("water_set_look", WATER_BODIES),
    ("water_add_inflow", WATER_BODIES),
    ("water_clear_inflows", WATER_BODIES),
    ("water_remove", WATER_BODIES),
    ("water_body_at", WATER_BODIES),
    ("water_keep_out", WATER_BODIES),
    ("road_build", TERRAFORMING),
    ("road_junction_build", TERRAFORMING),
    ("terrain_import_heightmap", TERRAFORMING),
    ("terrain_buildable", TERRAFORMING),
    ("terrain_level_area", TERRAFORMING),
    ("overlay_set", OVERLAYS),
    ("overlay_show", OVERLAYS),
    ("overlay_remove", OVERLAYS),
    ("world_set_bounds", TERRAFORMING),
    ("world_bounds", TERRAFORMING),
    ("lane_add", TRAFFIC),
    ("lanes_from_road", TRAFFIC),
    ("lanes_join", TRAFFIC),
    ("lane_connect", TRAFFIC),
    ("lanes_beside", TRAFFIC),
    ("lane_remove", TRAFFIC),
    ("lane_set_open", TRAFFIC),
    ("lane_set_speed", TRAFFIC),
    ("lane_state", TRAFFIC),
    ("lane_nearest", TRAFFIC),
    ("route_find", TRAFFIC),
    ("traffic_driver_add", TRAFFIC),
    ("traffic_driver_remove", TRAFFIC),
    ("traffic_driver_go", TRAFFIC),
    ("timetable_add", TRAFFIC),
    ("traffic_driver_keep", TRAFFIC),
    ("traffic_set_physics", TRAFFIC),
    ("place_cast", BUILDING),
    ("snap_points_set", BUILDING),
    ("curve_sample", BUILDING),
    ("surface_brush", BUILDING),
    ("gate_set", BUILDING),
    ("gate_remove", BUILDING),
    ("gate_progress", BUILDING),
    ("gate_standings", BUILDING),
    ("gate_reset", BUILDING),
    ("content_save", CONTENT),
    ("content_validate", CONTENT),
    ("content_use", CONTENT),
    ("content_release", CONTENT),
    ("content_delete", CONTENT),
    ("content_count", CONTENT),
    ("content_name", CONTENT),
    ("content_text", CONTENT),
    ("workshop_publish", CONTENT),
    ("workshop_status", CONTENT),
    ("workshop_subscribe", CONTENT),
    ("workshop_items", CONTENT),
    ("workshop_open", CONTENT),
    ("road_network_load", NETWORKS),
    ("road_network_roads", NETWORKS),
    ("road_network_nodes", NETWORKS),
    ("road_network_line", NETWORKS),
    ("road_network_lanes", NETWORKS),
    ("vehicle_set_controls", DYNAMICS),
    ("vehicle_set_substeps", DYNAMICS),
    ("vehicle_set_tyre", DYNAMICS),
    ("vehicle_tyre", DYNAMICS),
    ("vehicle_tyre_set_condition", DYNAMICS),
    ("vehicle_steering_force", DYNAMICS),
    ("vehicle_set_aero_surface", DYNAMICS),
    ("driving_line_set", DYNAMICS),
    ("driving_line_at", DYNAMICS),
    ("driving_line_nearest", DYNAMICS),
    ("driver_agent_set", DYNAMICS),
    ("driver_agent_remove", DYNAMICS),
    ("deformable_set", DYNAMICS),
    ("deformable_add_part", DYNAMICS),
    ("deform_dent", DYNAMICS),
    ("deform_repair", DYNAMICS),
    ("deform_part_off", DYNAMICS),
    ("assembly_fit", ASSEMBLY),
    ("assembly_take", ASSEMBLY),
    ("assembly_place_count", ASSEMBLY),
    ("assembly_place_name", ASSEMBLY),
    ("assembly_place", ASSEMBLY),
    ("assembly_place_text", ASSEMBLY),
    ("assembly_set_wear", ASSEMBLY),
    ("assembly_value", ASSEMBLY),
    ("assembly_value_count", ASSEMBLY),
    ("assembly_value_name", ASSEMBLY),
    ("assembly_tune", ASSEMBLY),
    ("assembly_tune_curve", ASSEMBLY),
    ("assembly_untune", ASSEMBLY),
    ("assembly_validate", ASSEMBLY),
    ("assembly_sample", ASSEMBLY),
    ("assembly_export", ASSEMBLY),
    ("assembly_import", ASSEMBLY),
    ("assembly_load", ASSEMBLY),
    ("assembly_hash", ASSEMBLY),
    ("livery_load", ASSEMBLY),
    ("livery_set_paint", ASSEMBLY),
    ("livery_layer_set", ASSEMBLY),
    ("livery_layer", ASSEMBLY),
    ("livery_layer_image", ASSEMBLY),
    ("livery_layer_remove", ASSEMBLY),
    ("livery_layer_count", ASSEMBLY),
    ("livery_export", ASSEMBLY),
    ("livery_import", ASSEMBLY),
    ("livery_remove", ASSEMBLY),
    (
        "system_delta",
        "a graph's Tick events carry their own time step",
    ),
];

/// Why the ABI 1.64 building calls have no node.
const ASSEMBLY: &str = "parts, their limits and liveries are files and a scene's, and what changes one while the \
     game runs is a workshop's code, with texts and curves in and out; `parts.Failed` reaches a graph as \
     any event does; nodes are a follow-up";
const DYNAMICS: &str = "tyres, wings, lines and drivers are set in the scene, and what is asked of them \
     while it runs is a struct of numbers every step; their events reach a graph as any do; nodes are a \
     follow-up";
const NETWORKS: &str = "a road network is set in the scene, and what is asked of one is a map's code \
     over lists of points; nodes are a follow-up";
const BUILDING: &str = "building tools take versioned settings structs and arrays of points, and \
     are driven by a pointer every frame; gates are set in the scene, and `gate.Pass` reaches a \
     graph as any event does; nodes for the rest are a follow-up";
/// Why the ABI 1.64 content calls have no node.
const CONTENT: &str = "saving, checking and sharing content is a menu's code over lists and text; \
     nodes are a follow-up";
/// Why the ABI 1.63 traffic calls have no node.
const TRAFFIC: &str = "lanes are laid from arrays of points and drivers from a versioned settings \
     struct, by code that builds a world; nodes for sending a driver and closing a lane are a \
     follow-up";
/// Why the ABI 1.62 overlay calls have no node.
const OVERLAYS: &str = "an overlay's grid is an array of thousands of numbers that code fills in; \
     nodes for showing one by name are a follow-up";
/// Why the ABI 1.58 calls a triggered system reads have no node.
const SYSTEM_EVENTS: &str = "what fired a system is read inside that system's run; a graph hears \
     of it through its event nodes";
/// Why the ABI 1.57 schemas have no node.
const SCHEMAS: &str = "engine component schemas are for SDKs, tools and languages that lay out \
                       query columns; a graph reaches an engine component's values by its \
                       property nodes";
/// Why the ABI 1.56 rule listing has no node.
const RULE_LISTING: &str = "listing the schedule's rules is for tools, debug screens and code \
     that walks them; a graph names the rules it switches, with `native.set_rule_enabled` and \
     `native.rule_state`";

/// Why the ABI 1.55 terraforming calls and the 1.60 holes and tunnels have no node.
const TERRAFORMING: &str = "terraforming is a city builder's or a landscaping tool's work, \
     written in Rust and C++: a path to level is an array of points a graph has no list for, \
     and a sculpt is a versioned settings struct; nodes for sculpting, painting, holes \
     and tunnels are a follow-up";

/// Why the ABI 1.61 water calls have no node.
const WATER_BODIES: &str = "pouring and draining water goes with terraforming, whose calls have \
     no nodes either; a graph asks about the water there is with the Water nodes, and nodes for \
     changing it are a follow-up";

/// Why the ABI 1.54 runtime mesh calls have no node.
const RUNTIME_MESHES: &str = "a runtime mesh is vertex and index arrays built in a loop, which \
     Rust and C++ write and a graph has no arrays of vectors to hold; a graph places geometry \
     with prefabs";

/// Why the ABI 1.52 system calls have no node.
const SYSTEMS: &str = "systems are written in Rust and C++ (Phase 26); a graph attaches to an      entity and has no queries to walk";

/// Why the ABI 1.52 typed access has no node.
const DATA_ACCESS: &str = "graphs read and write data components field by field with      `get.<Type>.<field>` and `set.<Type>.<field>` nodes, as they do behaviours'; a pointer to a      value is no use to them";

/// Why the ABI 1.52 commands have no node.
const COMMANDS: &str = "a graph adds and removes data components with `add_component` and      `remove_component` and spawns with prefabs; the commands carry raw values a graph cannot      build";

/// Why the ABI 1.51 text-asset calls have no node.
const ASSET_TEXT: &str = "a graph reads a layout from the assets with `open_layout`, which also \
     reloads it when its file changes; a graph has no layout code of its own to give a file's \
     text or its generation to";

/// The calls of the scripting ABI, in the order of the host's table (its version fields
/// left out).
pub(crate) fn abi_calls() -> Vec<&'static str> {
    crate::abi_table::ABI_CALLS.to_vec()
}

/// How graphs reach every ABI call, in the table's order.
pub(crate) fn coverage() -> Vec<Coverage> {
    abi_calls()
        .into_iter()
        .map(|call| Coverage {
            call,
            nodes: natives()
                .iter()
                .filter(|n| !n.hidden && n.covers.contains(&call))
                .map(|n| format!("native.{}", n.desc.name))
                .collect(),
            excluded: NOT_FOR_GRAPHS
                .iter()
                .find(|(name, _)| *name == call)
                .map(|(_, why)| *why),
        })
        .collect()
}

/// Where the book keeps the engine node reference.
pub fn graph_nodes_reference_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/book/src/reference/graph-engine-nodes.md")
}

/// A pin type as graphs write it.
fn type_text(ty: &TypeDesc) -> String {
    match ty {
        TypeDesc::Array(item) => format!("array<{}>", type_text(item)),
        TypeDesc::Struct(desc) => desc.name.clone(),
        other => other.to_string(),
    }
}

/// The book's page of every engine node and every ABI call graphs don't make, generated from
/// the description table so it cannot leave one out.
pub fn graph_nodes_reference() -> String {
    use std::fmt::Write;
    let mut out = String::from(
        "<!-- Generated by `cargo run -p ackee_script_host --example graph_nodes_reference`.\n\
         Edit the description table in `crates/ackee_script_host/src/natives*.rs`, not this file. -->\n\n\
         # Engine nodes\n\n\
         Every `native.*` node a graph can use, by palette category, with its pins and the calls of\n\
         the scripting ABI it goes through, so a graph does exactly what C++ and Rust code calling the\n\
         same functions does. An `entity` pin left at 0 means the graph's own entity; a layer `mask`\n\
         of 0 means every layer. A **latent** node waits: execution leaves by `Completed` or\n\
         `Failed`, a tick or more later, and its outputs are set when it completes. See\n\
         [Visual scripting](../visual-scripting.md#engine-functions) for how the nodes are used.\n",
    );
    let mut rows: Vec<&Native> = natives().iter().filter(|n| !n.hidden).collect();
    rows.sort_by(|a, b| (a.category, &a.desc.name).cmp(&(b.category, &b.desc.name)));
    let mut category = "";
    for native in rows {
        if native.category != category {
            category = native.category;
            let _ = write!(out, "\n## {}\n\n", category.replace('|', " / "));
            out.push_str("| Node | Inputs | Outputs | ABI calls |\n|---|---|---|---|\n");
        }
        let inputs: Vec<String> = native
            .desc
            .params
            .iter()
            .map(|p| format!("`{}`: {}", p.name, type_text(&p.ty)))
            .collect();
        let outputs = match &native.desc.returns {
            Some(TypeDesc::Struct(desc)) if desc.name.ends_with(".Outputs") => desc
                .fields
                .iter()
                .map(|f| format!("`{}`: {}", f.name, type_text(&f.ty)))
                .collect::<Vec<_>>()
                .join(", "),
            Some(ty) => format!("`Result`: {}", type_text(ty)),
            None => String::new(),
        };
        let pure = native.desc.flags.contains(FunctionFlags::PURE);
        let kind = if native.latent {
            " (latent)"
        } else if pure {
            " (pure)"
        } else {
            ""
        };
        let calls: Vec<String> = native.covers.iter().map(|c| format!("`{c}`")).collect();
        let _ = writeln!(
            out,
            "| `native.{}`{} | {} | {} | {} |",
            native.desc.name,
            kind,
            inputs.join(", "),
            outputs,
            calls.join(", ")
        );
    }
    out.push_str(
        "\n## ABI calls without a node\n\n\
         Every other call of the scripting ABI is reached another way, or is not for graphs:\n\n\
         | Call | Why |\n|---|---|\n",
    );
    for coverage in coverage() {
        if let Some(why) = coverage.excluded {
            let _ = writeln!(out, "| `{}` | {} |", coverage.call, why);
        }
    }
    out
}

/// Every engine function, in a stable order.
pub(crate) fn natives() -> &'static [Native] {
    static NATIVES: OnceLock<Vec<Native>> = OnceLock::new();
    NATIVES.get_or_init(|| {
        let mut natives = vec![
            native(
                "find_entity",
                FunctionFlags::PURE,
                &[("name", TypeDesc::String)],
                Some(TypeDesc::Entity),
                |world, args| Ok(Some(entity_bits(find_named(world, text(&args[0]))))),
            )
            .at("Entities", &["find_entity"]),
            native(
                "global",
                FunctionFlags::PURE,
                &[("name", TypeDesc::String)],
                Some(TypeDesc::F64),
                |world, args| {
                    let value = world
                        .resource::<Globals>()
                        .and_then(|g| g.0.get(text(&args[0])).copied())
                        .unwrap_or(0.0);
                    Ok(Some(PropertyValue::F64(value)))
                },
            )
            .at("Game|Globals", &["global_get"]),
            native(
                "set_global",
                FunctionFlags::default(),
                &[("name", TypeDesc::String), ("value", TypeDesc::F64)],
                None,
                |world, args| {
                    let PropertyValue::F64(value) = args[1] else {
                        return Err("`value` must be f64".into());
                    };
                    if world.resource::<Globals>().is_none() {
                        world.insert_resource(Globals::default());
                    }
                    world
                        .resource_mut::<Globals>()
                        .expect("inserted above")
                        .0
                        .insert(text(&args[0]).to_owned(), value);
                    Ok(None)
                },
            )
            .at("Game|Globals", &["global_set"]),
            native(
                "rule_state",
                FunctionFlags::PURE,
                &[("name", TypeDesc::String)],
                Some(TypeDesc::I32),
                |world, args| {
                    let state = match ackee_ecs::rule_state(world, text(&args[0])) {
                        Some(ackee_ecs::RuleState::On) => ackee_script_api::ACKEE_RULE_ON,
                        Some(ackee_ecs::RuleState::Off) => ackee_script_api::ACKEE_RULE_OFF,
                        Some(ackee_ecs::RuleState::Replaced) => {
                            ackee_script_api::ACKEE_RULE_REPLACED
                        }
                        None => ackee_script_api::ACKEE_RULE_UNKNOWN,
                    };
                    Ok(Some(PropertyValue::I32(state)))
                },
            )
            .at("Game|Rules", &["rule_state"]),
            native(
                "set_rule_enabled",
                FunctionFlags::default(),
                &[("name", TypeDesc::String), ("enabled", TypeDesc::Bool)],
                Some(TypeDesc::Bool),
                |world, args| {
                    let PropertyValue::Bool(enabled) = args[1] else {
                        return Err("`enabled` must be bool".into());
                    };
                    let done = ackee_ecs::set_rule_enabled(world, text(&args[0]), enabled).is_ok();
                    Ok(Some(PropertyValue::Bool(done)))
                },
            )
            .at("Game|Rules", &["rule_set_enabled"]),
            native(
                "play_sound",
                FunctionFlags::default(),
                &[("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
                None,
                |world, args| {
                    let PropertyValue::F32(volume) = args[1] else {
                        return Err("`volume` must be f32".into());
                    };
                    requests(world)
                        .sounds
                        .push((text(&args[0]).to_owned(), volume));
                    Ok(None)
                },
            )
            .at("Audio", &["play_sound"]),
            native(
                "spawn_prefab",
                FunctionFlags::default(),
                &[("path", TypeDesc::Asset), ("position", TypeDesc::Vec3)],
                Some(TypeDesc::Entity),
                |world, args| {
                    let transform = Transform::from_translation(vec3(&args[1]));
                    let entity = world.spawn_bundle(transform);
                    requests(world).prefabs.push(PrefabRequest {
                        entity,
                        path: text(&args[0]).to_owned(),
                        transform,
                    });
                    Ok(Some(entity_bits(Some(entity))))
                },
            )
            .at("Entities", &["spawn_prefab"]),
            native(
                "raycast",
                FunctionFlags::PURE,
                &[
                    ("origin", TypeDesc::Vec3),
                    ("direction", TypeDesc::Vec3),
                    ("max_distance", TypeDesc::F32),
                ],
                Some(TypeDesc::Entity),
                |world, args| {
                    let PropertyValue::F32(max) = args[2] else {
                        return Err("`max_distance` must be f32".into());
                    };
                    let hit = world
                        .resource::<Physics>()
                        .and_then(|p| p.raycast(vec3(&args[0]), vec3(&args[1]), max, None));
                    Ok(Some(entity_bits(hit.map(|h| h.entity))))
                },
            )
            .at("Physics|Queries", &["raycast"]),
            native(
                "set_status",
                FunctionFlags::default(),
                &[("text", TypeDesc::String)],
                None,
                |world, args| {
                    requests(world).status_text = Some(text(&args[0]).to_owned());
                    Ok(None)
                },
            )
            .at("UI", &["set_status_text"]),
            native(
                "log",
                FunctionFlags::default(),
                &[("message", TypeDesc::String)],
                None,
                |_, args| {
                    ackee_core::log::info!(target: "script", "{}", text(&args[0]));
                    Ok(None)
                },
            )
            .at("Debug", &["log"]),
        ];
        natives.extend(crate::natives_context::natives());
        natives.extend(crate::natives_api::natives());
        natives.extend(crate::natives_abi151::natives());
        natives
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_abi_call_is_a_node_or_excluded_with_a_reason() {
        let calls: BTreeSet<&str> = abi_calls().into_iter().collect();
        assert!(calls.len() > 150, "the parser found the ABI table");
        let mut missing = Vec::new();
        for coverage in coverage() {
            match (coverage.nodes.is_empty(), coverage.excluded) {
                (true, None) => missing.push(coverage.call),
                (false, Some(_)) => panic!(
                    "`{}` has nodes ({:?}) and is excluded too",
                    coverage.call, coverage.nodes
                ),
                _ => {}
            }
        }
        assert!(
            missing.is_empty(),
            "ABI calls with no node and no reason: {missing:?}"
        );
        for native in natives() {
            for call in native.covers {
                assert!(
                    calls.contains(call),
                    "`{}` says it reaches `{call}`, which the ABI hasn't got",
                    native.desc.name
                );
            }
        }
        for (call, _) in NOT_FOR_GRAPHS {
            assert!(
                calls.contains(call),
                "`{call}` is excluded but not in the ABI"
            );
        }
    }

    /// Line endings differ between a checkout on Windows and one elsewhere.
    fn lines(text: &str) -> Vec<&str> {
        text.lines().map(str::trim_end).collect()
    }

    #[test]
    fn the_books_engine_node_reference_is_what_the_table_would_write() {
        let path = graph_nodes_reference_path();
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));
        assert_eq!(
            lines(&on_disk),
            lines(&graph_nodes_reference()),
            "`{}` is out of date: run \
             `cargo run -p ackee_script_host --example graph_nodes_reference`",
            path.display()
        );
    }

    /// Every asset parameter of every node says what it loads, or is one of the few that load
    /// anything; and every row names a parameter that is there and is an asset.
    #[test]
    fn every_asset_parameter_says_what_it_loads() {
        let mut undeclared = Vec::new();
        for native in natives() {
            let name = native.desc.name.as_str();
            let declared = asset_types(name);
            for param in &native.desc.params {
                let is_asset = matches!(param.ty, TypeDesc::Asset);
                let row = declared.iter().find(|(p, _)| *p == param.name);
                match (is_asset, row) {
                    (true, None) if !ANY_ASSET.contains(&name.split('#').next().unwrap()) => {
                        undeclared.push(format!("{name}({})", param.name));
                    }
                    (false, Some(_)) => panic!("`{name}`'s `{}` is not an asset", param.name),
                    _ => {}
                }
            }
            for (param, _) in declared {
                assert!(
                    native.desc.params.iter().any(|p| p.name == *param),
                    "`{name}` has no parameter `{param}`"
                );
            }
        }
        assert!(
            undeclared.is_empty(),
            "asset parameters with no type: {undeclared:?}"
        );
        // The registry carries the type to the node's pin.
        let mut registry = ackee_graph::NodeRegistry::with_builtins();
        registry.add_native_nodes(&natives().iter().map(Native::node).collect::<Vec<_>>());
        let asset = ackee_graph::GraphAsset::new(ackee_graph::GraphKind::Component);
        let section = ackee_graph::Section::EventGraph("Events".into());
        let ctx = ackee_graph::GraphContext::new(&asset, &section);
        for (key, pin, ty) in [
            ("native.play_sound", "path", AssetType::Sound),
            ("native.spawn_prefab", "path", AssetType::Prefab),
            ("native.preload", "path", AssetType::Sound),
        ] {
            let node = ackee_graph::Node::new(ackee_graph::NodeId(1), key, [0.0, 0.0]);
            let def = registry.resolve(&node, &ctx).unwrap();
            let asset = def.pin(pin).unwrap().asset;
            if key == "native.preload" {
                assert_eq!(asset, None, "preload takes any file");
            } else {
                assert_eq!(asset, Some(ty), "{key}");
            }
        }
    }

    #[test]
    fn every_node_has_a_category_and_every_latent_one_a_poll() {
        let mut names = BTreeSet::new();
        for native in natives() {
            assert!(
                names.insert(native.desc.name.as_str()),
                "`{}` is described twice",
                native.desc.name
            );
            if native.hidden {
                continue;
            }
            assert!(
                !native.category.is_empty() && !native.covers.is_empty(),
                "`{}` has no category or reaches no ABI call",
                native.desc.name
            );
            if native.latent {
                let poll = find(&ackee_graph::latent_poll_name(&native.desc.name))
                    .unwrap_or_else(|| panic!("`{}` has no poll", native.desc.name));
                assert!(poll.hidden);
            }
        }
    }
}
