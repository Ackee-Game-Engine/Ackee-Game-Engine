//! Phase 36a: the 72 engine nodes graphs had before Phase 36 keep their keys and pins.
//!
//! Phase 36 moved every native into one description table and added 126 more. A graph asset
//! saved before it names these nodes by key (`native.<name>`) and their pins by name, so each
//! must still be there as it was: the same parameters in the same order with the same types,
//! the same result, and the same purity. The list below was taken from the natives as they
//! stood before Phase 36 (commit 8b3ffa0a, `natives.rs` and `natives_context.rs`) and is frozen:
//! a change to it is a change to every graph that uses the node.

use std::path::Path;

use ackee_ecs::World;
use ackee_graph::asset::{GraphAsset, Node, NodeId};
use ackee_graph::diagnostic::Section;
use ackee_graph::{GraphContext, PinDir, PinKind};
use ackee_reflect::TypeDesc;
use ackee_script_host::ScriptHost;

struct Frozen {
    name: &'static str,
    pure: bool,
    params: Vec<(&'static str, TypeDesc)>,
    returns: Option<TypeDesc>,
}

fn frozen(
    name: &'static str,
    pure: bool,
    params: Vec<(&'static str, TypeDesc)>,
    returns: Option<TypeDesc>,
) -> Frozen {
    Frozen {
        name,
        pure,
        params,
        returns,
    }
}

/// The weather's field enum, as the weather nodes have always taken it.
fn weather_field() -> TypeDesc {
    let host = ScriptHost::new();
    host.native_desc("weather_field")
        .expect("the weather field node")
        .params[0]
        .ty
        .clone()
}

fn natives_before_phase_36() -> Vec<Frozen> {
    vec![
        frozen(
            "find_entity",
            true,
            vec![("name", TypeDesc::String)],
            Some(TypeDesc::Entity),
        ),
        frozen(
            "global",
            true,
            vec![("name", TypeDesc::String)],
            Some(TypeDesc::F64),
        ),
        frozen(
            "set_global",
            false,
            vec![("name", TypeDesc::String), ("value", TypeDesc::F64)],
            None,
        ),
        frozen(
            "play_sound",
            false,
            vec![("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            None,
        ),
        frozen(
            "spawn_prefab",
            false,
            vec![("path", TypeDesc::Asset), ("position", TypeDesc::Vec3)],
            Some(TypeDesc::Entity),
        ),
        frozen(
            "raycast",
            true,
            vec![
                ("origin", TypeDesc::Vec3),
                ("direction", TypeDesc::Vec3),
                ("max_distance", TypeDesc::F32),
            ],
            Some(TypeDesc::Entity),
        ),
        frozen("set_status", false, vec![("text", TypeDesc::String)], None),
        frozen("log", false, vec![("message", TypeDesc::String)], None),
        frozen(
            "play_animation_graph",
            false,
            vec![("entity", TypeDesc::Entity), ("path", TypeDesc::Asset)],
            None,
        ),
        frozen(
            "animation_state",
            true,
            vec![("entity", TypeDesc::Entity), ("machine", TypeDesc::String)],
            Some(TypeDesc::String),
        ),
        frozen(
            "animation_event_count",
            true,
            vec![("entity", TypeDesc::Entity)],
            Some(TypeDesc::I32),
        ),
        frozen(
            "animation_event_name",
            true,
            vec![("entity", TypeDesc::Entity), ("index", TypeDesc::I32)],
            Some(TypeDesc::String),
        ),
        frozen(
            "animation_event_clip",
            true,
            vec![("entity", TypeDesc::Entity), ("index", TypeDesc::I32)],
            Some(TypeDesc::String),
        ),
        frozen(
            "animation_event_fired",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "set_ik_target",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("chain", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "set_ik_target_rotated",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("chain", TypeDesc::String),
                ("position", TypeDesc::Vec3),
                ("rotation", TypeDesc::Quat),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "clear_ik_target",
            false,
            vec![("entity", TypeDesc::Entity), ("chain", TypeDesc::String)],
            None,
        ),
        frozen(
            "set_ik_target_socket",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("chain", TypeDesc::String),
                ("other", TypeDesc::Entity),
                ("socket", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "look_at",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("chain", TypeDesc::String),
                ("target", TypeDesc::Vec3),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "clear_look_at",
            false,
            vec![("entity", TypeDesc::Entity), ("chain", TypeDesc::String)],
            None,
        ),
        frozen(
            "set_foot_placement",
            false,
            vec![("entity", TypeDesc::Entity), ("enabled", TypeDesc::Bool)],
            None,
        ),
        frozen(
            "socket_position",
            true,
            vec![("entity", TypeDesc::Entity), ("socket", TypeDesc::String)],
            Some(TypeDesc::Vec3),
        ),
        frozen(
            "socket_rotation",
            true,
            vec![("entity", TypeDesc::Entity), ("socket", TypeDesc::String)],
            Some(TypeDesc::Quat),
        ),
        frozen(
            "set_morph_weight",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("target", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "morph_weight",
            true,
            vec![("entity", TypeDesc::Entity), ("target", TypeDesc::String)],
            Some(TypeDesc::F32),
        ),
        frozen(
            "set_face_weight",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("shape", TypeDesc::String),
                ("weight", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "play_face_performance",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("path", TypeDesc::Asset),
                ("looping", TypeDesc::Bool),
            ],
            None,
        ),
        frozen("stop_face", false, vec![("entity", TypeDesc::Entity)], None),
        frozen(
            "set_character_variant",
            false,
            vec![("entity", TypeDesc::Entity), ("variant", TypeDesc::String)],
            None,
        ),
        frozen("set_wind", false, vec![("wind", TypeDesc::Vec3)], None),
        frozen("wind", true, vec![], Some(TypeDesc::Vec3)),
        frozen(
            "weather_field",
            true,
            vec![("field", weather_field())],
            Some(TypeDesc::F32),
        ),
        frozen(
            "weather_set_field",
            false,
            vec![
                ("field", weather_field()),
                ("value", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "weather_set_preset",
            false,
            vec![("preset", TypeDesc::String), ("seconds", TypeDesc::F32)],
            None,
        ),
        frozen("time_of_day", true, vec![], Some(TypeDesc::F32)),
        frozen(
            "set_time_of_day",
            false,
            vec![("hours", TypeDesc::F32)],
            None,
        ),
        frozen("sun_direction", true, vec![], Some(TypeDesc::Vec3)),
        frozen(
            "sound_play_loop",
            false,
            vec![("sound", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            Some(TypeDesc::I32),
        ),
        frozen(
            "sound_set_volume",
            false,
            vec![("sound", TypeDesc::I32), ("volume", TypeDesc::F32)],
            None,
        ),
        frozen(
            "sound_stop",
            false,
            vec![("sound", TypeDesc::I32), ("seconds", TypeDesc::F32)],
            None,
        ),
        frozen(
            "sound_set_reverb",
            false,
            vec![
                ("bus", TypeDesc::I32),
                ("mix", TypeDesc::F32),
                ("feedback", TypeDesc::F32),
                ("damping", TypeDesc::F32),
                ("pre_delay", TypeDesc::F32),
                ("seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "sound_clear_reverb",
            false,
            vec![("bus", TypeDesc::I32), ("seconds", TypeDesc::F32)],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "axis",
            true,
            vec![("name", TypeDesc::String)],
            Some(TypeDesc::F32),
        ),
        frozen(
            "action_pressed",
            true,
            vec![("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "action_down",
            true,
            vec![("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "debug_line",
            false,
            vec![
                ("from", TypeDesc::Vec3),
                ("to", TypeDesc::Vec3),
                ("color", TypeDesc::Color),
                ("on_top", TypeDesc::Bool),
            ],
            None,
        ),
        frozen("elapsed", true, vec![], Some(TypeDesc::F64)),
        frozen("random", false, vec![], Some(TypeDesc::F64)),
        frozen(
            "entity_name",
            true,
            vec![("entity", TypeDesc::Entity)],
            Some(TypeDesc::String),
        ),
        frozen(
            "overlaps",
            true,
            vec![("entity", TypeDesc::Entity)],
            Some(TypeDesc::Array(Box::new(TypeDesc::Entity))),
        ),
        frozen("despawn", false, vec![("entity", TypeDesc::Entity)], None),
        frozen(
            "location",
            true,
            vec![("entity", TypeDesc::Entity)],
            Some(TypeDesc::Vec3),
        ),
        frozen(
            "rotation",
            true,
            vec![("entity", TypeDesc::Entity)],
            Some(TypeDesc::Quat),
        ),
        frozen(
            "set_location",
            false,
            vec![("entity", TypeDesc::Entity), ("location", TypeDesc::Vec3)],
            None,
        ),
        frozen(
            "set_rotation",
            false,
            vec![("entity", TypeDesc::Entity), ("rotation", TypeDesc::Quat)],
            None,
        ),
        frozen(
            "move_character",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("desired", TypeDesc::Vec3),
                ("delta_seconds", TypeDesc::F32),
            ],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "play_animation",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("clip", TypeDesc::String),
                ("blend_seconds", TypeDesc::F32),
                ("looping", TypeDesc::Bool),
            ],
            None,
        ),
        frozen("ui_screen_size", true, vec![], Some(TypeDesc::Vec2)),
        frozen(
            "ui_rect",
            false,
            vec![("rect", TypeDesc::Vec4), ("color", TypeDesc::Color)],
            None,
        ),
        frozen(
            "ui_text",
            false,
            vec![
                ("position", TypeDesc::Vec2),
                ("size", TypeDesc::F32),
                ("text", TypeDesc::String),
                ("color", TypeDesc::Color),
                ("align", TypeDesc::I32),
            ],
            None,
        ),
        frozen("save_game", false, vec![("slot", TypeDesc::String)], None),
        frozen("load_game", false, vec![("slot", TypeDesc::String)], None),
        frozen(
            "set_animation_parameter_f32",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("name", TypeDesc::String),
                ("value", TypeDesc::F32),
            ],
            None,
        ),
        frozen(
            "animation_parameter_f32",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::F32),
        ),
        frozen(
            "set_animation_parameter_bool",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("name", TypeDesc::String),
                ("value", TypeDesc::Bool),
            ],
            None,
        ),
        frozen(
            "animation_parameter_bool",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::Bool),
        ),
        frozen(
            "set_animation_parameter_i32",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("name", TypeDesc::String),
                ("value", TypeDesc::I32),
            ],
            None,
        ),
        frozen(
            "animation_parameter_i32",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::I32),
        ),
        frozen(
            "set_animation_parameter_vec3",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("name", TypeDesc::String),
                ("value", TypeDesc::Vec3),
            ],
            None,
        ),
        frozen(
            "animation_parameter_vec3",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::Vec3),
        ),
        frozen(
            "set_animation_parameter_text",
            false,
            vec![
                ("entity", TypeDesc::Entity),
                ("name", TypeDesc::String),
                ("value", TypeDesc::String),
            ],
            None,
        ),
        frozen(
            "animation_parameter_text",
            true,
            vec![("entity", TypeDesc::Entity), ("name", TypeDesc::String)],
            Some(TypeDesc::String),
        ),
    ]
}

#[test]
fn the_natives_from_before_phase_36_keep_their_keys_and_pins() {
    let frozen = natives_before_phase_36();
    assert_eq!(frozen.len(), 72);
    assert!(
        matches!(weather_field(), TypeDesc::Enum(_)),
        "the weather's field is still its enum"
    );
    let world = World::new();
    let host = ScriptHost::new();
    let registry = host.graph_registry(&world);
    let asset = GraphAsset::parse(
        "(version: 1, kind: Component)",
        Path::new("Frozen.graph.ron"),
    )
    .unwrap();
    let section = Section::EventGraph("EventGraph".into());
    let ctx = GraphContext::new(&asset, &section);
    let nodes = host.native_nodes();
    let mut wrong = Vec::new();
    for old in &frozen {
        let Some(node) = nodes.iter().find(|n| n.function.name == old.name) else {
            wrong.push(format!("`{}` is gone", old.name));
            continue;
        };
        let desc = &node.function;
        let params: Vec<(&str, &TypeDesc)> = desc
            .params
            .iter()
            .map(|p| (p.name.as_str(), &p.ty))
            .collect();
        let wanted: Vec<(&str, &TypeDesc)> = old.params.iter().map(|(n, t)| (*n, t)).collect();
        if params != wanted {
            wrong.push(format!("`{}` takes {params:?}, not {wanted:?}", old.name));
        }
        if desc.returns != old.returns {
            wrong.push(format!(
                "`{}` answers {:?}, not {:?}",
                old.name, desc.returns, old.returns
            ));
        }
        if desc.flags.contains(ackee_reflect::FunctionFlags::PURE) != old.pure {
            wrong.push(format!("`{}` changed its purity", old.name));
        }
        if node.latent {
            wrong.push(format!("`{}` became latent", old.name));
        }
        // The node a graph names: its key, and its value pins by name in order.
        let key = format!("native.{}", old.name);
        let def = match registry.resolve(&Node::new(NodeId(1), key.clone(), [0.0, 0.0]), &ctx) {
            Ok(def) => def,
            Err(error) => {
                wrong.push(format!("no node `{key}`: {error:?}"));
                continue;
            }
        };
        let inputs: Vec<&str> = def
            .pins
            .iter()
            .filter(|p| p.dir == PinDir::In && !matches!(p.kind, PinKind::Exec))
            .map(|p| p.name.as_str())
            .collect();
        let wanted_inputs: Vec<&str> = old.params.iter().map(|(n, _)| *n).collect();
        if inputs != wanted_inputs {
            wrong.push(format!(
                "`{key}` has inputs {inputs:?}, not {wanted_inputs:?}"
            ));
        }
        let outputs: Vec<&str> = def
            .pins
            .iter()
            .filter(|p| p.dir == PinDir::Out && !matches!(p.kind, PinKind::Exec))
            .map(|p| p.name.as_str())
            .collect();
        let wanted_outputs: Vec<&str> = match old.returns {
            Some(_) => vec!["Result"],
            None => Vec::new(),
        };
        if outputs != wanted_outputs {
            wrong.push(format!(
                "`{key}` has outputs {outputs:?}, not {wanted_outputs:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
