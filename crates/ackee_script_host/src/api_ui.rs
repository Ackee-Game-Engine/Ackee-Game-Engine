//! ABI 1.40 engine functions (Phase 59): the new UI draws, rich text, strings in the run's
//! locale, captions, and canvases in the world.

use crate::api::HostState;
use ackee_abi_core::{OptOut, TextOut, Texts};
use ackee_ecs::World;

use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use ackee_render::{Camera, Camera2d};
use ackee_scene::Transform;
use ackee_scene::hierarchy::world_transform;
use ackee_scene::ui::{TextAlign, WorldCanvas};
use ackee_script_api::*;

use crate::api_media::{draw, rect_of, tint};
use crate::from_abi_entity;

/// # Safety
/// `v` must be null or point to a readable `AckeeVec2`.
fn vec2(v: AckeeVec2) -> [f32; 2] {
    [v.x, v.y]
}

pub(crate) fn ui_rounded_rect(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    radius: f32,
    tint_: Option<AckeeColor>,
) {
    let (area, tint) = (rect_of(area), tint(tint_));
    draw(state, world, |c| c.rounded_rect(area, radius, tint));
}

pub(crate) fn ui_border(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    width: f32,
    radius: f32,
    tint_: Option<AckeeColor>,
) {
    let (area, tint) = (rect_of(area), tint(tint_));
    draw(state, world, |c| c.border(area, width, radius, tint));
}

pub(crate) fn ui_linear_gradient(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    angle: f32,
    from: Option<AckeeColor>,
    to: Option<AckeeColor>,
) {
    let (area, from, to) = (rect_of(area), tint(from), tint(to));
    draw(state, world, |c| c.linear_gradient(area, angle, from, to));
}

pub(crate) fn ui_radial_gradient(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    inner: Option<AckeeColor>,
    outer: Option<AckeeColor>,
) {
    let (area, inner, outer) = (rect_of(area), tint(inner), tint(outer));
    draw(state, world, |c| c.radial_gradient(area, inner, outer));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_nine_slice(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    path: &str,
    slice: AckeeRect,
    borders: AckeeRect,
    tint_: Option<AckeeColor>,
) {
    let (area, slice, borders, tint) =
        (rect_of(area), rect_of(slice), rect_of(borders), tint(tint_));
    draw(state, world, |c| {
        c.nine_slice(area, tint, path, slice, borders)
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_quad(
    state: &mut HostState,
    world: &mut World,
    center: AckeeVec2,
    size: AckeeVec2,
    rotation: f32,
    tint_: Option<AckeeColor>,
    path: &[u8],
    uv: Option<AckeeRect>,
) {
    let (center, size, tint) = (vec2(center), vec2(size), tint(tint_));
    let image = match path.len() {
        0 => None,
        _ => match std::str::from_utf8(path) {
            Ok(path) => {
                let uv = uv
                    .map(rect_of)
                    .map_or([0.0, 0.0, 1.0, 1.0], |[x, y, w, h]| [x, y, x + w, y + h]);
                Some((path.to_owned(), uv))
            }
            Err(_) => return,
        },
    };
    draw(state, world, |c| {
        c.quad(center, size, rotation, tint, image)
    });
}

/// Filled triangles (ABI 1.58, ADR 0160): every three vertices one, as far as both lists go.
pub(crate) fn ui_triangles(
    state: &mut HostState,
    world: &mut World,
    (points, colors): (&[AckeeVec2], &[AckeeColor]),
) {
    let count = points.len().min(colors.len()) / 3 * 3;
    if count == 0 {
        return;
    }
    let points: Vec<[f32; 2]> = points[..count].iter().copied().map(vec2).collect();
    let colors: Vec<[f32; 4]> = colors[..count]
        .iter()
        .map(|c| [c.r, c.g, c.b, c.a])
        .collect();
    draw(state, world, |c| c.triangles(&points, &colors));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_rich_text(
    state: &mut HostState,
    world: &mut World,
    position: AckeeVec2,
    size: f32,
    tint_: Option<AckeeColor>,
    align: u32,
    font: u32,
    bold_font: u32,
    value: &str,
) {
    let (position, tint) = (vec2(position), tint(tint_));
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
    });
}

pub(crate) fn text_get(
    _: &mut HostState,
    world: &mut World,
    key: &str,
    args: Texts<'_>,
    out: TextOut<'_>,
) -> usize {
    // The arguments are name and value pairs.
    let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(args.len() / 2);
    for i in 0..args.len() / 2 {
        let (Some(name), Some(value)) = (args.get(2 * i), args.get(2 * i + 1)) else {
            return 0;
        };
        pairs.push((name, value));
    }
    out.put(&text_lookup(world, key, &pairs))
}

/// The string `key` in the run's locale, `{name}` filled from `pairs`: what `text_get`
/// answers, for the engine's own callers (the layouts it draws, ABI 1.51).
pub(crate) fn text_lookup(world: &mut World, key: &str, pairs: &[(&str, &str)]) -> String {
    match world.resource_mut::<ackee_scene::strings::Strings>() {
        Some(strings) => strings.get(key, pairs),
        None => ackee_scene::strings::fill(key, pairs),
    }
}

pub(crate) fn locale_get(_: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    let locale = world
        .resource::<ackee_scene::strings::Strings>()
        .map(|s| s.locale.clone())
        .unwrap_or_else(|| "en".into());
    out.put(&locale)
}

/// Captions the engine shows: what `caption_show` queues for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaptionRequests(pub Vec<(Option<String>, String, f32)>);

pub(crate) fn caption_show(
    _: &mut HostState,
    world: &mut World,
    speaker: &str,
    value: &str,
    seconds: f32,
) -> bool {
    if !seconds.is_finite() || seconds <= 0.0 || value.is_empty() {
        return false;
    }
    let speaker = (!speaker.is_empty()).then(|| speaker.to_owned());
    if world.resource::<CaptionRequests>().is_none() {
        world.insert_resource(CaptionRequests::default());
    }
    world
        .resource_mut::<CaptionRequests>()
        .expect("inserted above")
        .0
        .push((speaker, value.to_owned(), seconds));
    true
}

pub(crate) fn ui_world_target(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> bool {
    let target = (entity.generation != 0).then(|| from_abi_entity(entity));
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

pub(crate) fn ui_world_hit(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeVec2>,
) -> bool {
    let entity = from_abi_entity(entity);
    let hit = (|| {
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
    })();
    let Some([x, y]) = hit else {
        return false;
    };
    out.set(AckeeVec2 { x, y });
    true
}

// ----- ABI 1.49 (Phase 59): widgets for a screen reader, and a canvas's depth test -------------

pub(crate) fn ui_accessible(
    _: &mut HostState,
    world: &mut World,
    role: u32,
    label: &str,
    focused: bool,
) {
    if role > ACKEE_ROLE_CYCLE {
        return;
    }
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
}

pub(crate) fn ui_world_canvas_depth_test(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    depth_test: bool,
) -> bool {
    let entity = from_abi_entity(entity);
    let Some(canvas) = world.get_mut::<WorldCanvas>(entity) else {
        return false;
    };
    canvas.depth_test = depth_test;
    true
}
