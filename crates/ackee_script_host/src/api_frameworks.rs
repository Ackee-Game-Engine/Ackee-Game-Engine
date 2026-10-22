//! ABI 1.37 engine functions (Phase 54): gameplay tags, attributes and effects, data tables,
//! smart objects and input contexts. The components and libraries live in
//! `ackee_scene::gameplay`, so these reach them directly; the input contexts are the world's
//! [`InputMap`].

use std::ffi::{c_char, c_void};

use ackee_core::math::Vec3;
use ackee_gameplay::tables::Cell;
use ackee_gameplay::tags::TagQuery;
use ackee_platform::{Input, InputMap};
use ackee_scene::gameplay;
use ackee_script_api::*;

use crate::api::{HostState, with_host, with_host_own_entity};
use crate::api_characters::write_text;
use crate::api_gameplay::{abi_vec3, text};
use crate::{from_abi_entity, to_abi_entity};

// ----- Tags ------------------------------------------------------------------------------------

pub(crate) unsafe extern "C" fn tag_add(
    host: *mut c_void,
    entity: AckeeEntity,
    tag: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(tag) = (unsafe { text(tag, length) }).filter(|t| ackee_gameplay::tags::is_valid(t))
    else {
        return false;
    };
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        gameplay::add_tag(world, entity, tag)
    })
}

pub(crate) unsafe extern "C" fn tag_remove(
    host: *mut c_void,
    entity: AckeeEntity,
    tag: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(tag) = (unsafe { text(tag, length) }) else {
        return false;
    };
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        gameplay::remove_tag(world, entity, tag)
    })
}

pub(crate) unsafe extern "C" fn tag_has(
    host: *mut c_void,
    entity: AckeeEntity,
    tag: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(tag) = (unsafe { text(tag, length) }).filter(|t| !t.is_empty()) else {
        return false;
    };
    crate::api::with_host_parallel_safe(host, false, |_, world| {
        gameplay::has_tag(world, from_abi_entity(entity), tag)
    })
}

// ----- Attributes and effects --------------------------------------------------------------

/// Writes `value` to `out` if there is one.
fn answer(value: Option<f32>, out: *mut f32) -> bool {
    let Some(value) = value else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable float or null.
        unsafe { out.write(value) };
    }
    true
}

pub(crate) unsafe extern "C" fn attribute_get(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    let value = crate::api::with_host_parallel_safe(host, None, |_, world| {
        gameplay::attribute(world, from_abi_entity(entity), name)
    });
    answer(value, out)
}

pub(crate) unsafe extern "C" fn attribute_base(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    out: *mut f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    let value = crate::api::with_host_parallel_safe(host, None, |_, world| {
        gameplay::attribute_base(world, from_abi_entity(entity), name)
    });
    answer(value, out)
}

pub(crate) unsafe extern "C" fn attribute_set_base(
    host: *mut c_void,
    entity: AckeeEntity,
    name: *const c_char,
    length: usize,
    value: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    if !value.is_finite() {
        return false;
    }
    let entity = from_abi_entity(entity);
    with_host_own_entity(host, entity, false, |_, world| {
        gameplay::set_attribute_base(world, entity, name, value)
    })
}

pub(crate) unsafe extern "C" fn effect_apply(
    host: *mut c_void,
    entity: AckeeEntity,
    path: *const c_char,
    length: usize,
    predicted: bool,
) -> u64 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }).filter(|p| !p.is_empty()) else {
        return 0;
    };
    with_host(host, 0, |_, world| {
        gameplay::apply_effect(world, from_abi_entity(entity), path, predicted).unwrap_or(0)
    })
}

pub(crate) unsafe extern "C" fn effect_remove(
    host: *mut c_void,
    entity: AckeeEntity,
    id: u64,
) -> bool {
    with_host(host, false, |_, world| {
        gameplay::remove_effect(world, from_abi_entity(entity), id)
    })
}

pub(crate) unsafe extern "C" fn effect_settle(
    host: *mut c_void,
    entity: AckeeEntity,
    id: u64,
    accepted: bool,
) -> bool {
    with_host(host, false, |_, world| {
        gameplay::settle_effect(world, from_abi_entity(entity), id, accepted)
    })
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

/// `cell` must be null or point to a reference whose strings are valid.
unsafe fn table_ref<'a>(cell: *const AckeeTableRef) -> Option<(&'a str, &'a str, &'a str)> {
    // SAFETY: caller contract.
    let r = unsafe { cell.as_ref() }?;
    // SAFETY: caller contract.
    unsafe {
        Some((
            text(r.path, r.path_length)?,
            text(r.key, r.key_length)?,
            text(r.column, r.column_length)?,
        ))
    }
}

pub(crate) unsafe extern "C" fn table_get(
    host: *mut c_void,
    cell: *const AckeeTableRef,
    out: *mut AckeeTableCell,
) -> bool {
    // SAFETY: the module passes a valid reference.
    let found = unsafe { table_ref(cell) }.and_then(|(path, key, column)| {
        with_host(host, None, |host, world| {
            check_row_type(host, world, path);
            gameplay::table_cell(world, path, key, column)
        })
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
    if !out.is_null() {
        // SAFETY: the module passes a writable cell or null.
        unsafe { out.write(value) };
    }
    found.is_some()
}

pub(crate) unsafe extern "C" fn table_text(
    host: *mut c_void,
    cell: *const AckeeTableRef,
    out: *mut c_char,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes a valid reference.
    let Some(Cell::Text(value)) = unsafe { table_ref(cell) }.and_then(|(path, key, column)| {
        with_host(host, None, |host, world| {
            check_row_type(host, world, path);
            gameplay::table_cell(world, path, key, column)
        })
    }) else {
        return 0;
    };
    // SAFETY: the module passes a buffer of `capacity` bytes, or null.
    unsafe { write_text(&value, out, capacity as usize) as u32 }
}

pub(crate) unsafe extern "C" fn table_rows(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return 0;
    };
    with_host(host, 0, |host, world| {
        check_row_type(host, world, path);
        gameplay::table_keys(world, path).len() as u32
    })
}

pub(crate) unsafe extern "C" fn table_row_key(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
    index: u32,
    out: *mut c_char,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return 0;
    };
    let Some(key) = with_host(host, None, |_, world| {
        gameplay::table_keys(world, path)
            .into_iter()
            .nth(index as usize)
    }) else {
        return 0;
    };
    // SAFETY: the module passes a buffer of `capacity` bytes, or null.
    unsafe { write_text(&key, out, capacity as usize) as u32 }
}

// ----- Smart objects ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn smart_object_find(
    host: *mut c_void,
    query: *const c_char,
    length: usize,
    near: AckeeVec3,
    radius: f32,
    out: *mut AckeeSmartSlot,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(query) = (unsafe { text(query, length) }) else {
        return 0;
    };
    let near = Vec3::new(near.x, near.y, near.z);
    if !near.is_finite() || !radius.is_finite() || radius < 0.0 {
        return 0;
    }
    let query = TagQuery::parse(query);
    let found = crate::api::with_host_parallel_safe(host, Vec::new(), |_, world| {
        gameplay::find_slots(world, &query, near, radius)
    });
    if !out.is_null() {
        for (i, slot) in found.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module passes room for `capacity` slots.
            unsafe {
                out.add(i).write(AckeeSmartSlot {
                    object: to_abi_entity(slot.object),
                    slot: slot.slot as u32,
                    position: abi_vec3(slot.position),
                    yaw: slot.yaw,
                    distance: slot.distance,
                });
            }
        }
    }
    found.len() as u32
}

pub(crate) unsafe extern "C" fn smart_object_claim(
    host: *mut c_void,
    object: AckeeEntity,
    slot: u32,
    user: AckeeEntity,
) -> bool {
    with_host(host, false, |_, world| {
        gameplay::claim_slot(
            world,
            from_abi_entity(object),
            slot as usize,
            from_abi_entity(user),
        )
    })
}

pub(crate) unsafe extern "C" fn smart_object_release(
    host: *mut c_void,
    object: AckeeEntity,
    slot: u32,
    user: AckeeEntity,
) -> bool {
    with_host(host, false, |_, world| {
        gameplay::release_slot(
            world,
            from_abi_entity(object),
            slot as usize,
            from_abi_entity(user),
        )
    })
}

// ----- Input contexts --------------------------------------------------------------------------

pub(crate) unsafe extern "C" fn input_context_push(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        world
            .resource_mut::<InputMap>()
            .is_some_and(|map| map.push_context(name))
    })
}

pub(crate) unsafe extern "C" fn input_context_pop(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| {
        world
            .resource_mut::<InputMap>()
            .is_some_and(|map| map.pop_context(name))
    })
}

pub(crate) unsafe extern "C" fn input_vector(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> AckeeVec2 {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return AckeeVec2::default();
    };
    let v = crate::api::with_host_parallel_safe(host, None, |_, world| {
        match (world.resource::<InputMap>(), world.resource::<Input>()) {
            (Some(map), Some(input)) => Some(map.vector(input, name)),
            _ => None,
        }
    })
    .unwrap_or_default();
    AckeeVec2 { x: v.x, y: v.y }
}

/// The context (`None` for an empty one) and the action.
///
/// # Safety
/// Both strings must be valid.
unsafe fn context_and_action<'a>(
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
) -> Option<(Option<&'a str>, &'a str)> {
    // SAFETY: caller contract.
    let context = unsafe { text(context, context_length) }?;
    // SAFETY: caller contract.
    let action = unsafe { text(action, action_length) }.filter(|a| !a.is_empty())?;
    Some(((!context.is_empty()).then_some(context), action))
}

pub(crate) unsafe extern "C" fn input_rebind(
    host: *mut c_void,
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
) -> bool {
    // SAFETY: the module passes valid strings.
    let Some((context, action)) =
        (unsafe { context_and_action(context, context_length, action, action_length) })
    else {
        return false;
    };
    with_host(host, false, |_, world| {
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
    })
}

pub(crate) unsafe extern "C" fn input_rebind_reset(
    host: *mut c_void,
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
) -> bool {
    // SAFETY: the module passes valid strings.
    let Some((context, action)) =
        (unsafe { context_and_action(context, context_length, action, action_length) })
    else {
        return false;
    };
    with_host(host, false, |_, world| {
        world
            .resource_mut::<InputMap>()
            .is_some_and(|map| map.reset_binding(context, action))
    })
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
        _ => return None,
    })
}

pub(crate) unsafe extern "C" fn input_bindings_get(
    host: *mut c_void,
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
    out: *mut AckeeBinding,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes valid strings.
    let Some((context, action)) =
        (unsafe { context_and_action(context, context_length, action, action_length) })
    else {
        return 0;
    };
    let bindings = crate::api::with_host_parallel_safe(host, Vec::new(), |_, world| {
        world
            .resource::<InputMap>()
            .map(|map| map.action_bindings(context, action))
            .unwrap_or_default()
    });
    if !out.is_null() {
        for (i, binding) in bindings.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module gives room for `capacity` bindings.
            unsafe { out.add(i).write(abi_binding(binding)) };
        }
    }
    bindings.len() as u32
}

pub(crate) unsafe extern "C" fn input_bindings_set(
    host: *mut c_void,
    context: *const c_char,
    context_length: usize,
    action: *const c_char,
    action_length: usize,
    bindings: *const AckeeBinding,
    count: u32,
) -> bool {
    // SAFETY: the module passes valid strings.
    let Some((context, action)) =
        (unsafe { context_and_action(context, context_length, action, action_length) })
    else {
        return false;
    };
    let given: &[AckeeBinding] = if count == 0 {
        &[]
    } else if bindings.is_null() {
        return false;
    } else {
        // SAFETY: the module passes `count` readable bindings.
        unsafe { std::slice::from_raw_parts(bindings, count as usize) }
    };
    let Some(bindings) = given.iter().map(engine_binding).collect::<Option<Vec<_>>>() else {
        return false;
    };
    with_host(host, false, |_, world| {
        let Some(map) = world.resource_mut::<InputMap>() else {
            return false;
        };
        map.rebind_action(context, action, bindings);
        true
    })
}
