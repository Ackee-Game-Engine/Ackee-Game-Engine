//! ABI 1.2 engine functions: mouse, random numbers, in-game UI, particles, skeletal and
//! sprite animation, and profiling.

use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_platform::{Input, MouseButton};
use ackee_render::animation::{Animator, SpriteAnimator};
use ackee_render::{ParticleEmitter, Sprite};
use ackee_scene::ui::{TextAlign, UiCanvas};
use ackee_scene::{EngineRequests, GameRandom, Rng};
use ackee_script_api::*;

use ackee_render::text::{UiFonts, measure};

use crate::api::HostState;
use crate::from_abi_entity;

fn button(raw: u32) -> Option<MouseButton> {
    match raw {
        ACKEE_MOUSE_LEFT => Some(MouseButton::Left),
        ACKEE_MOUSE_RIGHT => Some(MouseButton::Right),
        ACKEE_MOUSE_MIDDLE => Some(MouseButton::Middle),
        _ => None,
    }
}

fn canvas(world: &mut World) -> &mut UiCanvas {
    if world.resource::<UiCanvas>().is_none() {
        world.insert_resource(UiCanvas::default());
    }
    world.resource_mut::<UiCanvas>().expect("inserted above")
}

/// Draws through `f` onto the canvas the caller targets (ABI 1.40): the screen's, or the
/// world canvas of the entity it chose with `ui_world_target`.
pub(crate) fn draw(state: &HostState, world: &mut World, f: impl FnOnce(&mut UiCanvas)) {
    let target = state
        .ui_target
        .filter(|(caller, _)| state.current_entity() == Some(*caller))
        .map(|(_, canvas)| canvas);
    if let Some(entity) = target
        && let Some(world_canvas) = world.get_mut::<ackee_scene::ui::WorldCanvas>(entity)
    {
        let mut scratch = UiCanvas {
            size: world_canvas.units,
            ..Default::default()
        };
        f(&mut scratch);
        world_canvas.commands.extend(scratch.commands);
        return;
    }
    f(canvas(world));
}

/// A tint a module passed: null is white.
pub(crate) fn tint(color: Option<AckeeColor>) -> [f32; 4] {
    color.map_or([1.0; 4], |c| [c.r, c.g, c.b, c.a])
}

/// A rectangle a module passed, as `[x, y, width, height]`.
pub(crate) fn rect_of(r: AckeeRect) -> [f32; 4] {
    [r.x, r.y, r.width, r.height]
}

pub(crate) fn mouse_position(
    _: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeVec2>,
) -> bool {
    let Some(input) = world.resource::<Input>() else {
        return false;
    };
    let (Some(cursor), Some(window)) = (input.cursor_position(), input.window_size()) else {
        return false;
    };
    if cursor.x < 0.0 || cursor.y < 0.0 || cursor.x > window.x || cursor.y > window.y {
        return false;
    }
    // In the UI units the canvas draws in, the player's UI scale included (Phase 59e).
    let scale = world.resource::<UiCanvas>().map_or(1.0, UiCanvas::scale);
    let units = cursor * (ackee_scene::ui::UI_HEIGHT / (window.y.max(1.0) * scale));
    out.set(AckeeVec2 {
        x: units.x,
        y: units.y,
    });
    true
}

pub(crate) fn mouse_down(_: &mut HostState, world: &mut World, raw: u32) -> bool {
    button(raw).is_some_and(|b| world.resource::<Input>().is_some_and(|i| i.mouse_down(b)))
}

pub(crate) fn mouse_pressed(_: &mut HostState, world: &mut World, raw: u32) -> bool {
    button(raw).is_some_and(|b| {
        world
            .resource::<Input>()
            .is_some_and(|i| i.mouse_pressed(b))
    })
}

pub(crate) fn random(_: &mut HostState, world: &mut World) -> f64 {
    if world.resource::<GameRandom>().is_none() {
        world.insert_resource(GameRandom(Rng::new(1)));
    }
    world
        .resource_mut::<GameRandom>()
        .expect("inserted above")
        .0
        .next_f64()
}

pub(crate) fn ui_screen_size(_: &mut HostState, world: &mut World, out: OptOut<'_, AckeeVec2>) {
    let size = world
        .resource::<UiCanvas>()
        .map_or_else(|| UiCanvas::default().screen_size(), UiCanvas::screen_size);
    out.set(AckeeVec2 {
        x: size[0],
        y: size[1],
    });
}

pub(crate) fn ui_rect(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    tint_: Option<AckeeColor>,
) {
    let (area, tint) = (rect_of(area), tint(tint_));
    draw(state, world, |c| c.rect(area, tint));
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_text(
    state: &mut HostState,
    world: &mut World,
    x: f32,
    y: f32,
    size: f32,
    tint_: Option<AckeeColor>,
    align: u32,
    value: &str,
) {
    let tint = tint(tint_);
    draw(state, world, |c| {
        c.text([x, y], size, tint, TextAlign::from_raw(align), value)
    });
}

// ----- ABI 1.22: fonts, wrapped and measured text, the clip ---------------------------------

/// The world's fonts, made (Hack alone) where there are none yet.
fn fonts(world: &mut World) -> &mut UiFonts {
    if world.resource::<UiFonts>().is_none() {
        world.insert_resource(UiFonts::default());
    }
    world.resource_mut::<UiFonts>().expect("inserted above")
}

pub(crate) fn ui_font(_: &mut HostState, world: &mut World, path: &str) -> u32 {
    match fonts(world).load(path) {
        Ok(id) => id,
        Err(error) => {
            ackee_core::log::warn!(target: "script", %error, "the default font is used instead");
            ACKEE_FONT_DEFAULT
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_text_box(
    state: &mut HostState,
    world: &mut World,
    font: u32,
    x: f32,
    y: f32,
    size: f32,
    max_width: f32,
    tint_: Option<AckeeColor>,
    align: u32,
    value: &str,
) {
    let tint = tint(tint_);
    draw(state, world, |c| {
        c.text_box(
            [x, y],
            size,
            tint,
            TextAlign::from_raw(align),
            font,
            max_width,
            value,
        )
    });
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_measure_text(
    _: &mut HostState,
    world: &mut World,
    font: u32,
    size: f32,
    value: Option<&str>,
    max_width: f32,
    out: OptOut<'_, AckeeVec2>,
) {
    let measured = match value {
        Some(value) => match world.resource::<UiFonts>() {
            Some(fonts) => measure(fonts, font, size, value, max_width),
            None => measure(&UiFonts::default(), font, size, value, max_width),
        },
        None => [0.0, 0.0],
    };
    out.set(AckeeVec2 {
        x: measured[0],
        y: measured[1],
    });
}

pub(crate) fn ui_set_clip(state: &mut HostState, world: &mut World, area: Option<AckeeRect>) {
    let area = area.map(rect_of);
    draw(state, world, |c| c.set_clip(area));
}

pub(crate) fn ui_image(
    state: &mut HostState,
    world: &mut World,
    area: AckeeRect,
    tint_: Option<AckeeColor>,
    path: &str,
) -> AckeeStatus {
    let (area, tint) = (rect_of(area), tint(tint_));
    draw(state, world, |c| c.image(area, tint, path));
    ACKEE_OK
}

pub(crate) fn particles_burst(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    count: u32,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    if !world.has::<ParticleEmitter>(entity) {
        return ACKEE_ERROR;
    }
    if world.resource::<EngineRequests>().is_none() {
        world.insert_resource(EngineRequests::default());
    }
    world
        .resource_mut::<EngineRequests>()
        .expect("inserted above")
        .particle_bursts
        .push((entity, count));
    ACKEE_OK
}

fn with_component<T: ackee_ecs::Component>(
    world: &mut World,
    entity: AckeeEntity,
    f: impl FnOnce(&mut T) -> bool,
) -> AckeeStatus {
    match world.get_mut::<T>(from_abi_entity(entity)) {
        Some(component) => {
            if f(component) {
                ACKEE_OK
            } else {
                ACKEE_ERROR
            }
        }
        None => ACKEE_ERROR,
    }
}

pub(crate) fn particles_set_emitting(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    emitting: bool,
) -> AckeeStatus {
    with_component::<ParticleEmitter>(world, entity, |emitter| {
        emitter.emitting = emitting;
        if emitting {
            emitter.elapsed = 0.0;
        }
        true
    })
}

pub(crate) fn animation_play(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
    blend_seconds: f32,
    looping: bool,
) -> AckeeStatus {
    with_component::<Animator>(world, entity, |animator| {
        animator.play(name, blend_seconds.max(0.0), looping)
    })
}

pub(crate) fn animation_set_speed(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    speed: f32,
) -> AckeeStatus {
    with_component::<Animator>(world, entity, |animator| {
        animator.speed = speed;
        true
    })
}

pub(crate) fn animation_time(_: &mut HostState, world: &mut World, entity: AckeeEntity) -> f32 {
    world
        .get::<Animator>(from_abi_entity(entity))
        .map_or(-1.0, Animator::time)
}

pub(crate) fn sprite_play(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    name: &str,
) -> AckeeStatus {
    with_component::<SpriteAnimator>(world, entity, |animator| animator.play(name))
}

pub(crate) fn sprite_set_frame(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    frame: u32,
) -> AckeeStatus {
    let entity = from_abi_entity(entity);
    let Some(animator) = world.get_mut::<SpriteAnimator>(entity) else {
        return ACKEE_ERROR;
    };
    animator.set_frame(frame);
    let uv = animator.uv_rect();
    if let Some(sprite) = world.get_mut::<Sprite>(entity) {
        sprite.uv_rect = uv;
    }
    ACKEE_OK
}

pub(crate) fn sprite_set_color(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    tint_: Option<AckeeColor>,
) -> AckeeStatus {
    let tint = tint(tint_);
    with_component::<Sprite>(world, entity, |sprite| {
        sprite.color = tint;
        true
    })
}

pub(crate) fn sprite_set_flip(
    _: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    flip_x: bool,
    flip_y: bool,
) -> AckeeStatus {
    with_component::<Sprite>(world, entity, |sprite| {
        sprite.flip_x = flip_x;
        sprite.flip_y = flip_y;
        true
    })
}

pub(crate) fn profile_begin(_: &mut HostState, _: &mut World, name: Option<&str>) {
    // Always push (an inert scope when profiling is off) so `profile_end` stays balanced.
    let name = name.unwrap_or("?");
    if ackee_core::profile::is_enabled() {
        ackee_core::profile::begin(name.to_owned());
    } else {
        ackee_core::profile::begin("");
    }
}

pub(crate) fn profile_end(_: &mut HostState, _: &mut World) {
    ackee_core::profile::end();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{HOST_API, HostState};
    use crate::to_abi_entity;
    use ackee_scene::Transform;
    use ackee_scene::format::{ParticlesDesc, SpriteAnimationDesc};
    use ackee_scene::ui::UiCommand;
    use std::ffi::c_void;

    /// Runs `f` with a live host pointer for `entity`, as a script callback would.
    fn call(
        world: &mut World,
        entity: ackee_ecs::Entity,
        f: impl FnOnce(&AckeeApi, *mut c_void, AckeeEntity),
    ) {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        state.call_object(world, entity, std::ptr::null_mut(), |context| {
            // SAFETY: the context is valid for this callback.
            let context = unsafe { &*context };
            f(&HOST_API, context.host, context.entity);
            ACKEE_OK
        });
    }

    #[test]
    fn ui_random_and_mouse() {
        let mut world = World::new();
        let mut input = Input::default();
        input.set_window_size(ackee_core::math::Vec2::new(640.0, 360.0));
        input.set_cursor_position(Some(ackee_core::math::Vec2::new(320.0, 180.0)));
        input.set_mouse_button(MouseButton::Left, true);
        // The wheel's click reaches modules too (Fogbound binds it as "Mouse 3").
        input.set_mouse_button(MouseButton::Middle, true);
        world.insert_resource(input);
        world.insert_resource(GameRandom(Rng::new(5)));
        let entity = world.spawn();
        let mut expected = Rng::new(5);
        call(&mut world, entity, |api, host, _| {
            let mut mouse = AckeeVec2::default();
            // SAFETY: valid host and output pointers.
            unsafe {
                assert!((api.mouse_position)(host, &mut mouse));
                assert_eq!((mouse.x, mouse.y), (640.0, 360.0), "UI units: 720 tall");
                assert!((api.mouse_down)(host, ACKEE_MOUSE_LEFT));
                assert!((api.mouse_down)(host, ACKEE_MOUSE_MIDDLE));
                assert!((api.mouse_pressed)(host, ACKEE_MOUSE_MIDDLE));
                assert!(!(api.mouse_down)(host, ACKEE_MOUSE_RIGHT));
                assert!(!(api.mouse_down)(host, 42));
                assert_eq!((api.random)(host), expected.next_f64());
                let rect = AckeeRect {
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.0,
                };
                let color = AckeeColor {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                };
                (api.ui_rect)(host, &rect, &color);
                (api.ui_text)(
                    host,
                    5.0,
                    6.0,
                    24.0,
                    std::ptr::null(),
                    ACKEE_ALIGN_CENTER,
                    c"Hi".as_ptr(),
                    2,
                );
                assert_eq!(
                    (api.ui_image)(host, &rect, &color, c"a.png".as_ptr(), 5),
                    ACKEE_OK
                );
                let mut size = AckeeVec2::default();
                (api.ui_screen_size)(host, &mut size);
                assert_eq!(size.y, 720.0);
            }
        });
        let canvas = world.resource::<UiCanvas>().unwrap();
        assert_eq!(canvas.commands.len(), 3);
        assert!(matches!(
            &canvas.commands[1],
            UiCommand::Text { text, align: TextAlign::Center, color, .. } if text == "Hi" && *color == [1.0; 4]
        ));
    }

    #[test]
    fn particles_animation_and_sprites() {
        let mut world = World::new();
        let emitter = world.spawn_bundle((
            Transform::default(),
            ParticleEmitter::new(ParticlesDesc::default(), None, 1),
            Sprite::default(),
            SpriteAnimator::new(
                [2, 2],
                0,
                vec![SpriteAnimationDesc {
                    name: "Spin".into(),
                    first: 0,
                    last: 3,
                    ..Default::default()
                }],
            ),
        ));
        let plain = world.spawn();
        call(&mut world, emitter, |api, host, me| {
            // SAFETY: valid host pointer and entities.
            unsafe {
                assert_eq!((api.particles_burst)(host, me, 9), ACKEE_OK);
                assert_eq!(
                    (api.particles_burst)(host, to_abi_entity(plain), 9),
                    ACKEE_ERROR
                );
                assert_eq!((api.particles_set_emitting)(host, me, false), ACKEE_OK);
                assert_eq!((api.sprite_play)(host, me, c"Spin".as_ptr(), 4), ACKEE_OK);
                assert_eq!(
                    (api.sprite_play)(host, me, c"Nope".as_ptr(), 4),
                    ACKEE_ERROR
                );
                assert_eq!((api.sprite_set_frame)(host, me, 3), ACKEE_OK);
                assert_eq!((api.sprite_set_flip)(host, me, true, false), ACKEE_OK);
                let red = AckeeColor {
                    r: 1.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.5,
                };
                assert_eq!((api.sprite_set_color)(host, me, &red), ACKEE_OK);
                assert_eq!(
                    (api.animation_play)(host, me, c"Walk".as_ptr(), 4, 0.2, true),
                    ACKEE_ERROR
                );
                assert!((api.animation_time)(host, me) < 0.0, "no animator");
                (api.profile_begin)(host, c"x".as_ptr(), 1);
                (api.profile_end)(host);
            }
        });
        assert_eq!(
            world.resource::<EngineRequests>().unwrap().particle_bursts,
            vec![(emitter, 9)]
        );
        assert!(!world.get::<ParticleEmitter>(emitter).unwrap().emitting);
        let sprite = world.get::<Sprite>(emitter).unwrap();
        assert_eq!(
            sprite.uv_rect,
            [0.5, 0.5, 1.0, 1.0],
            "frame 3 of a 2x2 sheet"
        );
        assert!(sprite.flip_x && sprite.color[3] == 0.5);
        assert_eq!(
            world.get::<SpriteAnimator>(emitter).unwrap().current(),
            None,
            "set_frame stops animating"
        );
    }
}
