//! The prelude's `host engine` functions, for the Orchestrator component whose callback is
//! running.
//!
//! Entities are `i64` values of [`Entity::to_bits`]; 0 means no entity. Called outside the
//! component's callbacks (for example from `on_stop` during hot reload), a function does
//! nothing, logs a warning and returns its type's default.

use ackee::{Context, Entity, LogLevel, Transform, Value};

use crate::context;

/// The names of the functions in the prelude's `host engine` block, in order.
pub const FUNCTIONS: &[&str] = &[
    "self_entity",
    "find_entity",
    "entity_name",
    "is_alive",
    "despawn",
    "spawn_prefab",
    "position",
    "set_position",
    "rotation",
    "set_rotation",
    "rotate_x",
    "rotate_y",
    "rotate_z",
    "scale",
    "set_scale",
    "transform",
    "set_transform",
    "turn_x",
    "turn_y",
    "turn_z",
    "call",
    "call_float",
    "get_float",
    "set_float",
    "get_int",
    "set_int",
    "get_bool",
    "set_bool",
    "get_text",
    "set_text",
    "action_pressed",
    "action_down",
    "axis",
    "play_sound",
    "set_status",
    "global",
    "set_global",
    "elapsed",
    "broadcast",
    "is_server",
    "has_authority",
];

fn engine<R>(name: &str, default: R, f: impl FnOnce(&mut Context<'_>) -> R) -> R {
    context::with(f).unwrap_or_else(|| {
        ackee::log(
            LogLevel::Warn,
            &format!(
                "engine.{name} was called outside the Orchestrator component's callbacks and did nothing"
            ),
        );
        default
    })
}

/// An entity from its `i64` id (`None` for 0).
pub fn entity(id: i64) -> Option<Entity> {
    (id != 0).then(|| Entity::from_bits(id as u64))
}

/// The `i64` id of an entity.
pub fn id(entity: Entity) -> i64 {
    entity.to_bits() as i64
}

fn number(value: &Value<'_>) -> Option<f64> {
    match *value {
        Value::F32(v) => Some(f64::from(v)),
        Value::F64(v) => Some(v),
        Value::I32(v) => Some(f64::from(v)),
        Value::I64(v) => Some(v as f64),
        Value::U32(v) => Some(f64::from(v)),
        Value::U64(v) => Some(v as f64),
        _ => None,
    }
}

fn integer(value: &Value<'_>) -> Option<i64> {
    match *value {
        Value::I32(v) | Value::Enum(v) => Some(i64::from(v)),
        Value::I64(v) => Some(v),
        Value::U32(v) => Some(i64::from(v)),
        Value::U64(v) => i64::try_from(v).ok(),
        _ => None,
    }
}

fn field(
    ctx: &Context<'_>,
    entity_id: i64,
    component: &str,
    name: &str,
) -> Option<ackee::OwnedValue> {
    ctx.field(entity(entity_id)?, component, name)
}

pub fn self_entity() -> i64 {
    engine("self_entity", 0, |ctx| id(ctx.entity()))
}

pub fn find_entity(name: &str) -> i64 {
    engine("find_entity", 0, |ctx| ctx.find_entity(name).map_or(0, id))
}

pub fn entity_name(entity_id: i64) -> String {
    engine("entity_name", String::new(), |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.entity_name(e))
            .unwrap_or_default()
    })
}

pub fn is_alive(entity_id: i64) -> bool {
    engine("is_alive", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.is_alive(e))
    })
}

pub fn despawn(entity_id: i64) -> bool {
    engine("despawn", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.despawn(e))
    })
}

pub fn spawn_prefab(path: &str, position: [f64; 3]) -> i64 {
    engine("spawn_prefab", 0, |ctx| {
        let [x, y, z] = position;
        let spawned = ctx.spawn_prefab(path, &Transform::from_xyz(x as f32, y as f32, z as f32));
        if spawned.generation() == 0 {
            0
        } else {
            id(spawned)
        }
    })
}

pub fn position(entity_id: i64) -> [f64; 3] {
    engine("position", [0.0; 3], |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.transform_of(e))
            .map_or([0.0; 3], |t| {
                [
                    f64::from(t.translation.x),
                    f64::from(t.translation.y),
                    f64::from(t.translation.z),
                ]
            })
    })
}

pub fn set_position(entity_id: i64, position: [f64; 3]) -> bool {
    engine("set_position", false, |ctx| {
        let Some(e) = entity(entity_id) else {
            return false;
        };
        let Some(mut transform) = ctx.transform_of(e) else {
            return false;
        };
        let [x, y, z] = position;
        transform.translation = ackee::Vec3::new(x as f32, y as f32, z as f32);
        ctx.set_transform_of(e, &transform)
    })
}

/// The entity's rotation as euler angles in degrees, `(pitch, yaw, roll)` around X, Y and Z.
///
/// This is the convention scene files use (`rotation: (0, 90, 0)` is a quarter turn to the
/// left), composed in YXZ order, so a value read here can be written into a scene and back.
pub fn rotation(entity_id: i64) -> [f64; 3] {
    engine("rotation", [0.0; 3], |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.transform_of(e))
            .map_or([0.0; 3], |t| {
                let (yaw, pitch, roll) = t.rotation.to_euler(ackee::EulerRot::YXZ);
                [
                    f64::from(pitch.to_degrees()),
                    f64::from(yaw.to_degrees()),
                    f64::from(roll.to_degrees()),
                ]
            })
    })
}

/// Sets the entity's rotation from euler angles in degrees; see [`rotation`].
pub fn set_rotation(entity_id: i64, rotation: [f64; 3]) -> bool {
    engine("set_rotation", false, |ctx| {
        let Some(e) = entity(entity_id) else {
            return false;
        };
        let Some(mut transform) = ctx.transform_of(e) else {
            return false;
        };
        let [pitch, yaw, roll] = rotation.map(|angle| (angle as f32).to_radians());
        transform.rotation = ackee::Quat::from_euler(ackee::EulerRot::YXZ, yaw, pitch, roll);
        ctx.set_transform_of(e, &transform)
    })
}

/// Turns the entity around its own X axis by `radians`, on top of the rotation it already has.
///
/// This is the engine's own incremental rotation (`Transform::rotate_x`): the turn is composed
/// with the current rotation as a quaternion and renormalized. Reading the rotation, adding to
/// the angle and writing it back is *not* the same operation and drifts differently.
pub fn rotate_x(entity_id: i64, radians: f64) -> bool {
    rotate_axis("rotate_x", entity_id, radians, Transform::rotate_x)
}

/// Turns the entity around its own Y axis; see [`rotate_x`].
pub fn rotate_y(entity_id: i64, radians: f64) -> bool {
    rotate_axis("rotate_y", entity_id, radians, Transform::rotate_y)
}

/// Turns the entity around its own Z axis; see [`rotate_x`].
pub fn rotate_z(entity_id: i64, radians: f64) -> bool {
    rotate_axis("rotate_z", entity_id, radians, Transform::rotate_z)
}

fn rotate_axis(name: &str, entity_id: i64, radians: f64, turn: fn(&mut Transform, f32)) -> bool {
    engine(name, false, |ctx| {
        let Some(e) = entity(entity_id) else {
            return false;
        };
        let Some(mut transform) = ctx.transform_of(e) else {
            return false;
        };
        turn(&mut transform, radians as f32);
        ctx.set_transform_of(e, &transform)
    })
}

/// The entity's scale along X, Y and Z (1, 1, 1 is unscaled).
pub fn scale(entity_id: i64) -> [f64; 3] {
    engine("scale", [1.0; 3], |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.transform_of(e))
            .map_or([1.0; 3], |t| {
                [
                    f64::from(t.scale.x),
                    f64::from(t.scale.y),
                    f64::from(t.scale.z),
                ]
            })
    })
}

/// Sets the entity's scale.
pub fn set_scale(entity_id: i64, scale: [f64; 3]) -> bool {
    engine("set_scale", false, |ctx| {
        let Some(e) = entity(entity_id) else {
            return false;
        };
        let Some(mut transform) = ctx.transform_of(e) else {
            return false;
        };
        let [x, y, z] = scale;
        transform.scale = ackee::Vec3::new(x as f32, y as f32, z as f32);
        ctx.set_transform_of(e, &transform)
    })
}

/// An entity's whole transform, as the prelude's `Transform` struct: position, rotation as a
/// quaternion `[x, y, z, w]`, and scale. Every component came from an `f32`, so it converts
/// back without loss.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformValue {
    pub position: [f64; 3],
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
}

impl Default for TransformValue {
    /// The identity transform, which is what a missing entity reads as.
    fn default() -> Self {
        Self::from_transform(&Transform::default())
    }
}

impl TransformValue {
    fn from_transform(t: &Transform) -> Self {
        Self {
            position: t.translation.to_array().map(f64::from),
            rotation: t.rotation.to_array().map(f64::from),
            scale: t.scale.to_array().map(f64::from),
        }
    }

    fn to_transform(self) -> Transform {
        Transform {
            translation: ackee::Vec3::from_array(self.position.map(|v| v as f32)),
            rotation: ackee::Quat::from_array(self.rotation.map(|v| v as f32)),
            scale: ackee::Vec3::from_array(self.scale.map(|v| v as f32)),
        }
    }
}

/// The entity's whole transform in one engine call (the identity if it has none).
pub fn transform(entity_id: i64) -> TransformValue {
    engine("transform", TransformValue::default(), |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.transform_of(e))
            .map_or_else(TransformValue::default, |t| {
                TransformValue::from_transform(&t)
            })
    })
}

/// Writes the entity's whole transform in one engine call.
pub fn set_transform(entity_id: i64, transform: TransformValue) -> bool {
    engine("set_transform", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.set_transform_of(e, &transform.to_transform()))
    })
}

/// [`rotate_x`] on a value: `rotation` turned around its X axis by `radians`, composed and
/// renormalized exactly as the engine does it. Pure; no engine call.
pub fn turn_x(rotation: [f64; 4], radians: f64) -> [f64; 4] {
    turn(rotation, radians, Transform::rotate_x)
}

/// [`rotate_y`] on a value; see [`turn_x`].
pub fn turn_y(rotation: [f64; 4], radians: f64) -> [f64; 4] {
    turn(rotation, radians, Transform::rotate_y)
}

/// [`rotate_z`] on a value; see [`turn_x`].
pub fn turn_z(rotation: [f64; 4], radians: f64) -> [f64; 4] {
    turn(rotation, radians, Transform::rotate_z)
}

fn turn(rotation: [f64; 4], radians: f64, turn: fn(&mut Transform, f32)) -> [f64; 4] {
    let mut transform = Transform {
        rotation: ackee::Quat::from_array(rotation.map(|v| v as f32)),
        ..Transform::default()
    };
    turn(&mut transform, radians as f32);
    transform.rotation.to_array().map(f64::from)
}

/// Calls a function without arguments; true if the call succeeded.
pub fn call(entity_id: i64, component: &str, function: &str) -> bool {
    engine("call", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.call_function(e, component, function, &[]).is_some())
    })
}

/// Calls a function taking one `f32`, returning its numeric result (0 if none or failed).
pub fn call_float(entity_id: i64, component: &str, function: &str, argument: f64) -> f64 {
    engine("call_float", 0.0, |ctx| {
        entity(entity_id)
            .and_then(|e| ctx.call_function(e, component, function, &[Value::F32(argument as f32)]))
            .flatten()
            .as_ref()
            .and_then(number)
            .unwrap_or(0.0)
    })
}

pub fn get_float(entity_id: i64, component: &str, name: &str) -> f64 {
    engine("get_float", 0.0, |ctx| {
        match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::Value(value)) => number(&value).unwrap_or(0.0),
            _ => 0.0,
        }
    })
}

/// Writes a float field (`f32` or `f64`, whichever it is).
pub fn set_float(entity_id: i64, component: &str, name: &str, value: f64) -> bool {
    engine("set_float", false, |ctx| {
        let new = match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::Value(Value::F32(_))) => Value::F32(value as f32),
            Some(ackee::OwnedValue::Value(Value::F64(_))) => Value::F64(value),
            _ => return false,
        };
        entity(entity_id).is_some_and(|e| ctx.set_field(e, component, name, new))
    })
}

pub fn get_int(entity_id: i64, component: &str, name: &str) -> i64 {
    engine("get_int", 0, |ctx| {
        match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::Value(value)) => integer(&value).unwrap_or(0),
            _ => 0,
        }
    })
}

/// Writes an integer or enum field of any width, if the value fits.
pub fn set_int(entity_id: i64, component: &str, name: &str, value: i64) -> bool {
    engine("set_int", false, |ctx| {
        let new = match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::Value(Value::I32(_))) => {
                i32::try_from(value).ok().map(Value::I32)
            }
            Some(ackee::OwnedValue::Value(Value::Enum(_))) => {
                i32::try_from(value).ok().map(Value::Enum)
            }
            Some(ackee::OwnedValue::Value(Value::I64(_))) => Some(Value::I64(value)),
            Some(ackee::OwnedValue::Value(Value::U32(_))) => {
                u32::try_from(value).ok().map(Value::U32)
            }
            Some(ackee::OwnedValue::Value(Value::U64(_))) => {
                u64::try_from(value).ok().map(Value::U64)
            }
            _ => None,
        };
        match (new, entity(entity_id)) {
            (Some(new), Some(e)) => ctx.set_field(e, component, name, new),
            _ => false,
        }
    })
}

pub fn get_bool(entity_id: i64, component: &str, name: &str) -> bool {
    engine("get_bool", false, |ctx| {
        matches!(
            field(ctx, entity_id, component, name),
            Some(ackee::OwnedValue::Value(Value::Bool(true)))
        )
    })
}

pub fn set_bool(entity_id: i64, component: &str, name: &str, value: bool) -> bool {
    engine("set_bool", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.set_field(e, component, name, Value::Bool(value)))
    })
}

/// Reads a string or asset path field.
pub fn get_text(entity_id: i64, component: &str, name: &str) -> String {
    engine("get_text", String::new(), |ctx| {
        match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::String(text) | ackee::OwnedValue::Asset(text)) => text,
            _ => String::new(),
        }
    })
}

/// Writes a string or asset path field (whichever it is).
pub fn set_text(entity_id: i64, component: &str, name: &str, value: &str) -> bool {
    engine("set_text", false, |ctx| {
        let new = match field(ctx, entity_id, component, name) {
            Some(ackee::OwnedValue::String(_)) => Value::String(value),
            Some(ackee::OwnedValue::Asset(_)) => Value::Asset(value),
            _ => return false,
        };
        entity(entity_id).is_some_and(|e| ctx.set_field(e, component, name, new))
    })
}

pub fn action_pressed(action: &str) -> bool {
    engine("action_pressed", false, |ctx| ctx.action_pressed(action))
}

pub fn action_down(action: &str) -> bool {
    engine("action_down", false, |ctx| ctx.action_down(action))
}

pub fn axis(name: &str) -> f64 {
    engine("axis", 0.0, |ctx| f64::from(ctx.axis(name)))
}

pub fn play_sound(path: &str, volume: f64) {
    engine("play_sound", (), |ctx| ctx.play_sound(path, volume as f32));
}

pub fn set_status(text: &str) {
    engine("set_status", (), |ctx| ctx.set_status(text));
}

pub fn global(name: &str) -> f64 {
    engine("global", 0.0, |ctx| ctx.global(name))
}

pub fn set_global(name: &str, value: f64) {
    engine("set_global", (), |ctx| ctx.set_global(name, value));
}

pub fn elapsed() -> f64 {
    engine("elapsed", 0.0, |ctx| ctx.elapsed())
}

/// Emits the Orchestrator component's `message` event.
pub fn broadcast(name: &str, payload: &str) {
    engine("broadcast", (), |ctx| {
        if !ctx.emit_event("message", &[Value::String(name), Value::String(payload)]) {
            ackee::log(
                LogLevel::Warn,
                &format!("engine.broadcast could not emit message `{name}`"),
            );
        }
    });
}

pub fn is_server() -> bool {
    engine("is_server", false, |ctx| ctx.net_is_server())
}

pub fn has_authority(entity_id: i64) -> bool {
    engine("has_authority", false, |ctx| {
        entity(entity_id).is_some_and(|e| ctx.net_has_authority(e))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_ids_round_trip_and_zero_is_none() {
        assert_eq!(entity(0), None);
        let e = Entity::from_bits((7 << 32) | 42);
        assert_eq!((e.index(), e.generation()), (42, 7));
        assert_eq!(entity(id(e)), Some(e));
    }

    #[test]
    fn outside_callbacks_functions_return_defaults() {
        assert_eq!(self_entity(), 0);
        assert_eq!(position(5), [0.0; 3]);
        assert_eq!(transform(5), TransformValue::default());
        assert_eq!(transform(5).rotation, [0.0, 0.0, 0.0, 1.0]);
        assert!(!set_transform(5, TransformValue::default()));
        assert!(!set_float(5, "Health", "value", 1.0));
        assert_eq!(get_text(5, "Sign", "text"), "");
    }

    #[test]
    fn turning_a_value_is_the_engines_rotation_bit_for_bit() {
        let mut expected = Transform::default();
        let mut rotation = transform(0).rotation;
        for step in 0..600 {
            let radians = 0.3 + step as f32 * 1e-3;
            expected.rotate_y(radians);
            rotation = turn_y(rotation, f64::from(radians));
            assert_eq!(
                rotation.map(|v| (v as f32).to_bits()),
                expected.rotation.to_array().map(f32::to_bits),
                "differs at step {step}"
            );
        }
        expected.rotate_x(0.25);
        expected.rotate_z(-1.5);
        rotation = turn_z(turn_x(rotation, 0.25), -1.5);
        assert_eq!(rotation.map(|v| v as f32), expected.rotation.to_array());
    }

    #[test]
    fn the_prelude_declares_exactly_these_functions() {
        let block = crate::PRELUDE
            .split("host engine {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("the prelude has a `host engine` block");
        let declared: Vec<&str> = block
            .lines()
            .filter_map(|line| line.trim().strip_prefix("fn "))
            .map(|rest| rest.split('(').next().unwrap_or_default())
            .collect();
        assert_eq!(declared, FUNCTIONS);
    }
}
