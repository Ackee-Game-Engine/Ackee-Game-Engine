//! ABI 1.37 engine functions (Phase 54): gameplay tags, attributes and effects, data tables,
//! smart objects and input contexts. The components and libraries live in
//! `ackee_scene::gameplay`, so these reach them directly; the input contexts are the world's
//! [`InputMap`].

use ackee_abi_core::{OptOut, SliceOut, TextIn, TextOut};
use ackee_ecs::World;

use ackee_gameplay::tables::Cell;
use ackee_gameplay::tags::TagQuery;
use ackee_platform::{Input, InputMap};
use ackee_scene::gameplay;
use ackee_script_api::*;

use crate::api::HostState;
use crate::api_gameplay::abi_vec3;
use crate::{from_abi_entity, to_abi_entity};

// ----- Tags ------------------------------------------------------------------------------------

pub(crate) fn tag_add(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    tag: &str,
) -> bool {
    if !ackee_gameplay::tags::is_valid(tag) {
        return false;
    }
    gameplay::add_tag(world, from_abi_entity(entity), tag)
}

pub(crate) fn tag_remove(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    tag: &str,
) -> bool {
    gameplay::remove_tag(world, from_abi_entity(entity), tag)
}

pub(crate) fn tag_has(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    tag: &str,
) -> bool {
    if tag.is_empty() {
        return false;
    }
    gameplay::has_tag(world, from_abi_entity(entity), tag)
}

// ----- Attributes and effects --------------------------------------------------------------

/// Writes `value` to `out` if there is one.
fn answer(value: Option<f32>, out: &OptOut<'_, f32>) -> bool {
    let Some(value) = value else {
        return false;
    };
    out.set(value);
    true
}

pub(crate) fn attribute_get(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out: OptOut<'_, f32>,
) -> bool {
    answer(
        gameplay::attribute(world, from_abi_entity(entity), name),
        &out,
    )
}

pub(crate) fn attribute_base(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    out: OptOut<'_, f32>,
) -> bool {
    answer(
        gameplay::attribute_base(world, from_abi_entity(entity), name),
        &out,
    )
}

pub(crate) fn attribute_set_base(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    value: f32,
) -> bool {
    if !value.is_finite() {
        return false;
    }
    gameplay::set_attribute_base(world, from_abi_entity(entity), name, value)
}

pub(crate) fn effect_apply(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    path: &str,
    predicted: bool,
) -> u64 {
    if path.is_empty() {
        return 0;
    }
    gameplay::apply_effect(world, from_abi_entity(entity), path, predicted).unwrap_or(0)
}

pub(crate) fn effect_remove(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    id: u64,
) -> bool {
    gameplay::remove_effect(world, from_abi_entity(entity), id)
}

pub(crate) fn effect_settle(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    id: u64,
    accepted: bool,
) -> bool {
    gameplay::settle_effect(world, from_abi_entity(entity), id, accepted)
}

// ----- Tables ----------------------------------------------------------------------------------

/// The three strings a table reference names.
///
/// # Safety
/// Checks a table's `row_type` against the struct the loaded modules reflect, the first time
/// gameplay reads it (Phase 54c); see [`gameplay::check_table_row_type`].
fn check_row_type(state: &HostState, world: &mut ackee_ecs::World, path: &str) {
    // SAFETY: the host outlives the callbacks it runs, and only reads its types here.
    let Some(host) = (unsafe { state.script_host.as_ref() }) else {
        return;
    };
    let fields = |row_type: &str| host.table_row_fields(row_type);
    let _ = gameplay::check_table_row_type(world, path, &fields);
}

/// A cell reference's path, key and column; `None` for text that is not text.
fn table_ref<'a>(cell: &TextIn<'a, AckeeTableRef>) -> Option<(&'a str, &'a str, &'a str)> {
    Some((cell.text(0)?, cell.text(1)?, cell.text(2)?))
}

pub(crate) fn table_get(
    state: &mut HostState,
    world: &mut World,
    cell: Option<TextIn<'_, AckeeTableRef>>,
    out: OptOut<'_, AckeeTableCell>,
) -> bool {
    let found = cell
        .as_ref()
        .and_then(table_ref)
        .and_then(|(path, key, column)| {
            check_row_type(state, world, path);
            gameplay::table_cell(world, path, key, column)
        });
    let value = match &found {
        Some(Cell::Int(v)) => AckeeTableCell {
            kind: ACKEE_CELL_INT,
            int_value: *v,
            float_value: *v as f64,
            ..Default::default()
        },
        Some(Cell::Float(v)) => AckeeTableCell {
            kind: ACKEE_CELL_FLOAT,
            int_value: *v as i64,
            float_value: *v,
            ..Default::default()
        },
        Some(Cell::Bool(v)) => AckeeTableCell {
            kind: ACKEE_CELL_BOOL,
            int_value: i64::from(*v),
            float_value: f64::from(u8::from(*v)),
            ..Default::default()
        },
        Some(Cell::Text(_)) => AckeeTableCell {
            kind: ACKEE_CELL_TEXT,
            ..Default::default()
        },
        None => AckeeTableCell::default(),
    };
    out.set(value);
    found.is_some()
}

pub(crate) fn table_text(
    state: &mut HostState,
    world: &mut World,
    cell: TextIn<'_, AckeeTableRef>,
    out: TextOut<'_>,
) -> u32 {
    let Some((path, key, column)) = table_ref(&cell) else {
        return 0;
    };
    check_row_type(state, world, path);
    let Some(Cell::Text(value)) = gameplay::table_cell(world, path, key, column) else {
        return 0;
    };
    out.put(&value) as u32
}

pub(crate) fn table_rows(host: &mut HostState, world: &mut World, path: &str) -> u32 {
    check_row_type(host, world, path);
    gameplay::table_keys(world, path).len() as u32
}

pub(crate) fn table_row_key(
    _: &mut HostState,
    world: &mut World,
    path: &str,
    index: u32,
    out: TextOut<'_>,
) -> u32 {
    let Some(key) = gameplay::table_keys(world, path)
        .into_iter()
        .nth(index as usize)
    else {
        return 0;
    };
    out.put(&key) as u32
}

// ----- Smart objects ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(crate) fn smart_object_find(
    _: &mut HostState,
    world: &mut World,
    query: &str,
    near: AckeeVec3,
    radius: f32,
    out: SliceOut<'_, AckeeSmartSlot>,
) -> u32 {
    let near = crate::api_gameplay::vec3_of(near);
    if !near.is_finite() || !radius.is_finite() || radius < 0.0 {
        return 0;
    }
    let query = TagQuery::parse(query);
    let found = gameplay::find_slots(world, &query, near, radius);
    out.fill(found.iter().map(|slot| AckeeSmartSlot {
        object: to_abi_entity(slot.object),
        slot: slot.slot as u32,
        position: abi_vec3(slot.position),
        yaw: slot.yaw,
        distance: slot.distance,
    }));
    found.len() as u32
}

pub(crate) fn smart_object_claim(
    _: &mut HostState,
    world: &mut World,
    object: AckeeEntity,
    slot: u32,
    user: AckeeEntity,
) -> bool {
    gameplay::claim_slot(
        world,
        from_abi_entity(object),
        slot as usize,
        from_abi_entity(user),
    )
}

pub(crate) fn smart_object_release(
    _: &mut HostState,
    world: &mut World,
    object: AckeeEntity,
    slot: u32,
    user: AckeeEntity,
) -> bool {
    gameplay::release_slot(
        world,
        from_abi_entity(object),
        slot as usize,
        from_abi_entity(user),
    )
}

// ----- Input contexts --------------------------------------------------------------------------

pub(crate) fn input_context_push(_: &mut HostState, world: &mut World, name: &str) -> bool {
    world
        .resource_mut::<InputMap>()
        .is_some_and(|map| map.push_context(name))
}

pub(crate) fn input_context_pop(_: &mut HostState, world: &mut World, name: &str) -> bool {
    world
        .resource_mut::<InputMap>()
        .is_some_and(|map| map.pop_context(name))
}

pub(crate) fn input_vector(_: &mut HostState, world: &mut World, name: &str) -> AckeeVec2 {
    let v = match (world.resource::<InputMap>(), world.resource::<Input>()) {
        (Some(map), Some(input)) => map.vector(input, name),
        _ => Default::default(),
    };
    AckeeVec2 { x: v.x, y: v.y }
}

/// The context (`None` for an empty one) and the action.
///
/// # Safety
/// Both strings must be valid.
fn context_and_action<'a>(context: &'a str, action: &'a str) -> Option<(Option<&'a str>, &'a str)> {
    if action.is_empty() {
        return None;
    }
    Some(((!context.is_empty()).then_some(context), action))
}

pub(crate) fn input_rebind(
    _: &mut HostState,
    world: &mut World,
    context: &str,
    action: &str,
) -> bool {
    let Some((context, action)) = context_and_action(context, action) else {
        return false;
    };
    let Some(binding) = world
        .resource::<Input>()
        .and_then(ackee_platform::first_pressed_binding)
    else {
        return false;
    };
    let Some(map) = world.resource_mut::<InputMap>() else {
        return false;
    };
    map.rebind_action(context, action, vec![binding]);
    true
}

pub(crate) fn input_rebind_reset(
    _: &mut HostState,
    world: &mut World,
    context: &str,
    action: &str,
) -> bool {
    let Some((context, action)) = context_and_action(context, action) else {
        return false;
    };
    world
        .resource_mut::<InputMap>()
        .is_some_and(|map| map.reset_binding(context, action))
}

// ----- ABI 1.49 (Phase 54): an action's bindings, read and set ---------------------------------

/// A binding as the ABI carries it.
fn abi_binding(binding: &ackee_platform::Binding) -> AckeeBinding {
    use ackee_platform::{AxisDirection, Binding, MouseButton, WheelDirection};
    let simple = |kind, code| AckeeBinding {
        kind,
        code,
        ..AckeeBinding::default()
    };
    match *binding {
        Binding::Key(key) => simple(ACKEE_BINDING_KEY, crate::api::abi_key(key)),
        Binding::Mouse(button) => simple(
            ACKEE_BINDING_MOUSE,
            match button {
                MouseButton::Left => ACKEE_MOUSE_LEFT,
                MouseButton::Right => ACKEE_MOUSE_RIGHT,
                MouseButton::Middle => ACKEE_MOUSE_MIDDLE,
                _ => 0,
            },
        ),
        Binding::MouseWheel(direction) => simple(
            ACKEE_BINDING_WHEEL,
            match direction {
                WheelDirection::Up => ACKEE_WHEEL_UP,
                WheelDirection::Down => ACKEE_WHEEL_DOWN,
                WheelDirection::Left => ACKEE_WHEEL_LEFT,
                WheelDirection::Right => ACKEE_WHEEL_RIGHT,
            },
        ),
        Binding::PadButton(button) => simple(ACKEE_BINDING_PAD_BUTTON, button.index()),
        Binding::PadAxis {
            axis,
            direction,
            threshold,
        } => AckeeBinding {
            kind: ACKEE_BINDING_PAD_AXIS,
            code: axis.index(),
            direction: match direction {
                AxisDirection::Positive => ACKEE_AXIS_POSITIVE,
                AxisDirection::Negative => ACKEE_AXIS_NEGATIVE,
            },
            threshold,
        },
        Binding::Gesture(kind) => simple(ACKEE_BINDING_GESTURE, kind.index()),
    }
}

/// The binding an ABI binding names, or `None` for one there isn't.
fn engine_binding(binding: &AckeeBinding) -> Option<ackee_platform::Binding> {
    use ackee_platform::{AxisDirection, Binding, MouseButton, PadAxis, PadButton, WheelDirection};
    Some(match binding.kind {
        ACKEE_BINDING_KEY => Binding::Key(crate::api::key_code(binding.code)?),
        ACKEE_BINDING_MOUSE => Binding::Mouse(match binding.code {
            ACKEE_MOUSE_LEFT => MouseButton::Left,
            ACKEE_MOUSE_RIGHT => MouseButton::Right,
            ACKEE_MOUSE_MIDDLE => MouseButton::Middle,
            _ => return None,
        }),
        ACKEE_BINDING_WHEEL => Binding::MouseWheel(match binding.code {
            ACKEE_WHEEL_UP => WheelDirection::Up,
            ACKEE_WHEEL_DOWN => WheelDirection::Down,
            ACKEE_WHEEL_LEFT => WheelDirection::Left,
            ACKEE_WHEEL_RIGHT => WheelDirection::Right,
            _ => return None,
        }),
        ACKEE_BINDING_PAD_BUTTON => Binding::PadButton(PadButton::from_index(binding.code)?),
        ACKEE_BINDING_PAD_AXIS => Binding::PadAxis {
            axis: PadAxis::from_index(binding.code)?,
            direction: match binding.direction {
                ACKEE_AXIS_POSITIVE => AxisDirection::Positive,
                ACKEE_AXIS_NEGATIVE => AxisDirection::Negative,
                _ => return None,
            },
            threshold: Some(binding.threshold).filter(|t| (0.0..=1.0).contains(t))?,
        },
        ACKEE_BINDING_GESTURE => Binding::Gesture(ackee_platform::touch::GestureKind::from_index(
            binding.code,
        )?),
        _ => return None,
    })
}

pub(crate) fn input_bindings_get(
    _: &mut HostState,
    world: &mut World,
    context: &str,
    action: &str,
    out: SliceOut<'_, AckeeBinding>,
) -> u32 {
    let Some((context, action)) = context_and_action(context, action) else {
        return 0;
    };
    let bindings = world
        .resource::<InputMap>()
        .map(|map| map.action_bindings(context, action))
        .unwrap_or_default();
    out.fill(bindings.iter().map(abi_binding));
    bindings.len() as u32
}

pub(crate) fn input_bindings_set(
    _: &mut HostState,
    world: &mut World,
    context: &str,
    action: &str,
    bindings: &[AckeeBinding],
) -> bool {
    let Some((context, action)) = context_and_action(context, action) else {
        return false;
    };
    let Some(bindings) = bindings
        .iter()
        .map(engine_binding)
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some(map) = world.resource_mut::<InputMap>() else {
        return false;
    };
    map.rebind_action(context, action, bindings);
    true
}
