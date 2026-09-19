//! Functions the engine provides by name, described like module functions so tools,
//! visual scripts (Phase 10) and RPCs (Phase 9) see one registry.

use std::sync::OnceLock;

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_physics::Physics;
use ackee_reflect::{FunctionDesc, FunctionFlags, ParamDesc, PropertyValue, TypeDesc};
use ackee_scene::{Globals, PrefabRequest, Transform};

use crate::api_gameplay::{find_named, requests};

pub(crate) type NativeFn =
    fn(&mut World, &[PropertyValue]) -> Result<Option<PropertyValue>, String>;

pub(crate) struct Native {
    pub(crate) desc: FunctionDesc,
    pub(crate) call: NativeCall,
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

/// Every engine function, in a stable order.
/// The engine function called `name`, found in one hash rather than a walk over every
/// native comparing strings -- graphs call these tens of times a frame.
pub(crate) fn native_by_name(name: &str) -> Option<&'static Native> {
    static BY_NAME: OnceLock<std::collections::HashMap<&'static str, usize>> = OnceLock::new();
    let index = BY_NAME.get_or_init(|| {
        natives()
            .iter()
            .enumerate()
            .map(|(index, native)| (native.desc.name.as_str(), index))
            .collect()
    });
    natives().get(*index.get(name)?)
}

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
            ),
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
            ),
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
            ),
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
            ),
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
            ),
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
            ),
            native(
                "set_status",
                FunctionFlags::default(),
                &[("text", TypeDesc::String)],
                None,
                |world, args| {
                    requests(world).status_text = Some(text(&args[0]).to_owned());
                    Ok(None)
                },
            ),
            native(
                "log",
                FunctionFlags::default(),
                &[("message", TypeDesc::String)],
                None,
                |_, args| {
                    ackee_core::log::info!(target: "script", "{}", text(&args[0]));
                    Ok(None)
                },
            ),
        ];
        natives.extend(crate::natives_context::natives());
        natives
    })
}
