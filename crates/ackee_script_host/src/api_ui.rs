//! ABI 1.40 engine functions (Phase 59): the new UI draws, rich text, strings in the run's
//! locale, captions, and canvases in the world.

use std::ffi::{c_char, c_void};

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use ackee_render::{Camera, Camera2d};
use ackee_scene::Transform;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::ui::{TextAlign, WorldCanvas};
use ackee_script_api::*;

use crate::api::{with_host, with_host_own_entity};
use crate::api_characters::write_text;
use crate::api_gameplay::text;
use crate::api_media::{color, draw, rect};
use crate::from_abi_entity;

/// # Safety
/// `v` must be null or point to a readable `AckeeVec2`.
unsafe fn vec2(v: *const AckeeVec2) -> Option<[f32; 2]> {
    // SAFETY: caller contract.
    unsafe { v.as_ref() }.map(|v| [v.x, v.y])
}

pub(crate) unsafe extern "C" fn ui_rounded_rect(
    host: *mut c_void,
    area: *const AckeeRect,
    radius: f32,
    tint: *const AckeeColor,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(area), tint) = (unsafe { rect(area) }, unsafe { color(tint) }) else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| c.rounded_rect(area, radius, tint))
    });
}

pub(crate) unsafe extern "C" fn ui_border(
    host: *mut c_void,
    area: *const AckeeRect,
    width: f32,
    radius: f32,
    tint: *const AckeeColor,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(area), tint) = (unsafe { rect(area) }, unsafe { color(tint) }) else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| c.border(area, width, radius, tint))
    });
}

pub(crate) unsafe extern "C" fn ui_linear_gradient(
    host: *mut c_void,
    area: *const AckeeRect,
    angle: f32,
    from: *const AckeeColor,
    to: *const AckeeColor,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(area), from, to) = (unsafe { rect(area) }, unsafe { color(from) }, unsafe {
        color(to)
    }) else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| c.linear_gradient(area, angle, from, to))
    });
}

pub(crate) unsafe extern "C" fn ui_radial_gradient(
    host: *mut c_void,
    area: *const AckeeRect,
    inner: *const AckeeColor,
    outer: *const AckeeColor,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(area), inner, outer) = (unsafe { rect(area) }, unsafe { color(inner) }, unsafe {
        color(outer)
    }) else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| c.radial_gradient(area, inner, outer))
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn ui_nine_slice(
    host: *mut c_void,
    area: *const AckeeRect,
    path: *const c_char,
    path_length: usize,
    slice: *const AckeeRect,
    borders: *const AckeeRect,
    tint: *const AckeeColor,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(area), Some(path), Some(slice), Some(borders), tint) = (
        unsafe { rect(area) },
        unsafe { text(path, path_length) },
        unsafe { rect(slice) },
        unsafe { rect(borders) },
        unsafe { color(tint) },
    ) else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| {
            c.nine_slice(area, tint, path, slice, borders)
        })
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn ui_quad(
    host: *mut c_void,
    center: *const AckeeVec2,
    size: *const AckeeVec2,
    rotation: f32,
    tint: *const AckeeColor,
    path: *const c_char,
    path_length: usize,
    uv: *const AckeeRect,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(center), Some(size), tint) =
        (unsafe { vec2(center) }, unsafe { vec2(size) }, unsafe {
            color(tint)
        })
    else {
        return;
    };
    let image = match path_length {
        0 => None,
        // SAFETY: as above.
        _ => match unsafe { text(path, path_length) } {
            Some(path) => {
                // SAFETY: as above.
                let uv = unsafe { rect(uv) }
                    .map_or([0.0, 0.0, 1.0, 1.0], |[x, y, w, h]| [x, y, x + w, y + h]);
                Some((path.to_owned(), uv))
            }
            None => return,
        },
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| {
            c.quad(center, size, rotation, tint, image)
        })
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe extern "C" fn ui_rich_text(
    host: *mut c_void,
    position: *const AckeeVec2,
    size: f32,
    tint: *const AckeeColor,
    align: u32,
    font: u32,
    bold_font: u32,
    value: *const c_char,
    length: usize,
) {
    // SAFETY: the module passes readable values or null.
    let (Some(position), tint, Some(value)) =
        (unsafe { vec2(position) }, unsafe { color(tint) }, unsafe {
            text(value, length)
        })
    else {
        return;
    };
    with_host(host, (), |state, world| {
        draw(state, world, |c| {
            c.rich_text(
                position,
                size,
                tint,
                TextAlign::from_raw(align),
                font,
                bold_font,
                value,
            )
        })
    });
}

pub(crate) unsafe extern "C" fn text_get(
    host: *mut c_void,
    key: *const c_char,
    key_length: usize,
    args: *const AckeeStr,
    arg_count: usize,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    // SAFETY: the module passes a valid string.
    let Some(key) = (unsafe { text(key, key_length) }) else {
        return 0;
    };
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(arg_count);
    if !args.is_null() {
        for i in 0..arg_count {
            // SAFETY: the module passes `2 * arg_count` readable strings.
            let (name, value) = unsafe { (&*args.add(2 * i), &*args.add(2 * i + 1)) };
            // SAFETY: each string is valid for its length.
            let (Some(name), Some(value)) = (unsafe { text(name.data, name.length) }, unsafe {
                text(value.data, value.length)
            }) else {
                return 0;
            };
            pairs.push((name.to_owned(), value.to_owned()));
        }
    }
    let answer = with_host(host, key.to_owned(), |_, world| {
        let refs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        match world.resource_mut::<ackee_scene::strings::Strings>() {
            Some(strings) => strings.get(key, &refs),
            None => ackee_scene::strings::fill(key, &refs),
        }
    });
    // SAFETY: the module passes `capacity` writable bytes or null.
    unsafe { write_text(&answer, out, capacity) }
}

pub(crate) unsafe extern "C" fn locale_get(
    host: *mut c_void,
    out: *mut c_char,
    capacity: usize,
) -> usize {
    let locale = with_host(host, String::new(), |_, world| {
        world
            .resource::<ackee_scene::strings::Strings>()
            .map(|s| s.locale.clone())
            .unwrap_or_else(|| "en".into())
    });
    // SAFETY: the module passes `capacity` writable bytes or null.
    unsafe { write_text(&locale, out, capacity) }
}

/// Captions the engine shows: what `caption_show` queues for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptionRequests(pub Vec<(Option<String>, String, f32)>);

pub(crate) unsafe extern "C" fn caption_show(
    host: *mut c_void,
    speaker: *const c_char,
    speaker_length: usize,
    value: *const c_char,
    length: usize,
    seconds: f32,
) -> bool {
    // SAFETY: the module passes valid strings.
    let (Some(speaker), Some(value)) = (unsafe { text(speaker, speaker_length) }, unsafe {
        text(value, length)
    }) else {
        return false;
    };
    if !seconds.is_finite() || seconds <= 0.0 || value.is_empty() {
        return false;
    }
    let speaker = (!speaker.is_empty()).then(|| speaker.to_owned());
    with_host(host, false, |_, world| {
        if world.resource::<CaptionRequests>().is_none() {
            world.insert_resource(CaptionRequests::default());
        }
        world
            .resource_mut::<CaptionRequests>()
            .expect("inserted above")
            .0
            .push((speaker, value.to_owned(), seconds));
        true
    })
}

pub(crate) unsafe extern "C" fn ui_world_target(host: *mut c_void, entity: AckeeEntity) -> bool {
    let target = (entity.generation != 0).then(|| from_abi_entity(entity));
    with_host(host, false, |state, world| {
        let Some(caller) = state.current_entity() else {
            return false;
        };
        match target {
            None => {
                state.ui_target = None;
                true
            }
            Some(canvas) if world.get::<WorldCanvas>(canvas).is_some() => {
                state.ui_target = Some((caller, canvas));
                true
            }
            Some(_) => false,
        }
    })
}

/// The ray through the mouse from the active camera (a 3D camera's, or a 2D camera's
/// straight down -Z): origin and direction.
fn mouse_ray(world: &ackee_ecs::World) -> Option<(Vec3, Vec3)> {
    let input = world.resource::<ackee_platform::Input>()?;
    let (cursor, window) = (input.cursor_position()?, input.window_size()?);
    let ndc = [
        cursor.x / window.x.max(1.0) * 2.0 - 1.0,
        1.0 - cursor.y / window.y.max(1.0) * 2.0,
    ];
    let aspect = window.x / window.y.max(1.0);
    let place = |entity: Entity| world_transform(world, entity);
    if let Some((entity, camera)) = world
        .query_ref::<(Entity, &Camera)>()
        .find(|(_, c)| c.active)
        .map(|(e, c)| (e, *c))
    {
        let t: Transform = place(entity)?;
        let half = (camera.fov_y_radians * 0.5).tan();
        let local = Vec3::new(ndc[0] * half * aspect, ndc[1] * half, -1.0);
        return Some((t.translation, (t.rotation * local).normalize()));
    }
    let (entity, camera) = world
        .query_ref::<(Entity, &Camera2d)>()
        .find(|(_, c)| c.active)
        .map(|(e, c)| (e, *c))?;
    let t: Transform = place(entity)?;
    let local = Vec3::new(
        ndc[0] * camera.height * 0.5 * aspect,
        ndc[1] * camera.height * 0.5,
        0.0,
    );
    Some((t.translation + t.rotation * local, t.rotation * Vec3::NEG_Z))
}

pub(crate) unsafe extern "C" fn ui_world_hit(
    host: *mut c_void,
    entity: AckeeEntity,
    out: *mut AckeeVec2,
) -> bool {
    let entity = from_abi_entity(entity);
    let hit = with_host_own_entity(host, entity, None, |_, world| {
        let canvas = world.get::<WorldCanvas>(entity)?.clone();
        let (origin, direction) = mouse_ray(world)?;
        let placed = world_transform(world, entity)?;
        let model = match canvas.billboard {
            true => {
                // Facing the camera the ray came from, as the renderer draws it.
                let forward = -direction.normalize();
                let right = Vec3::Y.cross(forward).normalize_or(Vec3::X);
                let up = forward.cross(right);
                Mat4::from_cols(
                    (right * placed.scale.x).extend(0.0),
                    (up * placed.scale.y).extend(0.0),
                    forward.extend(0.0),
                    placed.translation.extend(1.0),
                )
            }
            false => placed.matrix(),
        };
        ackee_scene::ui::world_canvas_hit(model, canvas.size, canvas.units, origin, direction)
    });
    let Some([x, y]) = hit else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable `AckeeVec2`.
        unsafe { out.write(AckeeVec2 { x, y }) };
    }
    true
}

// ----- ABI 1.49 (Phase 59): widgets for a screen reader, and a canvas's depth test -------------

pub(crate) unsafe extern "C" fn ui_accessible(
    host: *mut c_void,
    role: u32,
    label: *const c_char,
    label_length: usize,
    focused: bool,
) {
    // SAFETY: the module passes a valid string.
    let Some(label) = (unsafe { text(label, label_length) }) else {
        return;
    };
    if role > ACKEE_ROLE_CYCLE {
        return;
    }
    with_host(host, (), |_, world| {
        if world.resource::<ackee_scene::ui::UiCanvas>().is_none() {
            world.insert_resource(ackee_scene::ui::UiCanvas::default());
        }
        let canvas = world
            .resource_mut::<ackee_scene::ui::UiCanvas>()
            .expect("inserted above");
        canvas.accessible.push(ackee_scene::ui::AccessibleWidget {
            role,
            label: label.to_owned(),
            focused,
        });
    });
}

pub(crate) unsafe extern "C" fn ui_world_canvas_depth_test(
    host: *mut c_void,
    entity: AckeeEntity,
    depth_test: bool,
) -> bool {
    let entity = from_abi_entity(entity);
    with_host(host, false, |_, world| {
        let Some(canvas) = world.get_mut::<WorldCanvas>(entity) else {
            return false;
        };
        canvas.depth_test = depth_test;
        true
    })
}
