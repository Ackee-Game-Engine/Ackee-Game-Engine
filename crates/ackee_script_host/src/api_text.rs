//! ABI 1.51 engine functions (Phases 70c, 70d and 70f): what a text field needs of the
//! platform (the IME's composition and where its candidate window goes, the clipboard), styled
//! text, and switching the running game's language.
//!
//! The composition is the frame's [`Input`], recorded and replayed with it; the candidate
//! window's place goes to [`TextCapture`], which the window applies at the end of the frame;
//! the clipboard is the world's [`Clipboard`] (the system's in a windowed game, the engine's
//! own elsewhere). Styled text is a [`UiCommand::StyledText`](ackee_scene::ui::UiCommand) on
//! the caller's canvas. The language switches through the [`crate::TextApi`] the engine
//! installs, which loads the locale's tables; without one, to the tables already loaded.

use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;
use ackee_platform::{Clipboard, Input, TextCapture};
use ackee_scene::ui::{TextAlign, TextStyle};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::HostState;
use crate::api_media::{draw, tint};

/// What the IME is composing as the ABI answers it: the text, and the caret in bytes into it
/// (the end of the IME's cursor range; the text's length where the IME hides it). `None`
/// while nothing is being composed.
pub(crate) fn composition(world: &World) -> Option<(String, u32)> {
    let composition = world.resource::<Input>()?.composition()?;
    let caret = composition
        .cursor
        .map_or(composition.text.len(), |(_, end)| {
            end.min(composition.text.len())
        });
    Some((composition.text.clone(), caret as u32))
}

pub(crate) fn input_composition(
    _: &mut HostState,
    world: &mut World,
    out: TextOut<'_>,
    caret: OptOut<'_, u32>,
) -> u32 {
    match composition(world) {
        Some((text, at)) => {
            caret.set(at);
            u32::try_from(out.put(&text)).unwrap_or(u32::MAX)
        }
        None => {
            caret.set(0);
            0
        }
    }
}

/// Puts the IME's candidate window beside `rect` (UI units), or lets the platform place it.
pub(crate) fn set_ime_area(world: &mut World, rect: Option<[f32; 4]>) {
    let rect = rect.filter(|r| r.iter().all(|v| v.is_finite()));
    if world.resource::<TextCapture>().is_none() {
        world.insert_resource(TextCapture::default());
    }
    world
        .resource_mut::<TextCapture>()
        .expect("inserted above")
        .area = rect;
}

pub(crate) fn input_ime_area(_: &mut HostState, world: &mut World, rect: Option<AckeeRect>) {
    set_ime_area(world, rect.map(crate::api_media::rect_of));
}

/// The world's clipboard, made (the engine's own) where the window gave it none.
fn clipboard(world: &mut World) -> &mut Clipboard {
    if world.resource::<Clipboard>().is_none() {
        world.insert_resource(Clipboard::held());
    }
    world.resource_mut::<Clipboard>().expect("inserted above")
}

/// The clipboard's text: what a paste takes.
pub(crate) fn clipboard_text(world: &mut World) -> String {
    clipboard(world).text()
}

/// Copies `text` to the clipboard.
pub(crate) fn set_clipboard_text(world: &mut World, text: &str) {
    clipboard(world).set_text(text);
}

pub(crate) fn clipboard_get(_: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    out.put(&clipboard_text(world))
}

pub(crate) fn clipboard_set(_: &mut HostState, world: &mut World, text: &str) {
    set_clipboard_text(world, text);
}

/// The engine's text style for the ABI's: flags to switches, and nothing that is not finite
/// (a width, a spread or a line height below zero is zero).
pub(crate) fn text_style(style: &AckeeTextStyle) -> TextStyle {
    let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
    let color = |c: AckeeColor| [c.r, c.g, c.b, c.a].map(finite);
    TextStyle {
        distance_field: style.flags & ACKEE_TEXT_DISTANCE_FIELD != 0,
        letter_spacing: finite(style.letter_spacing),
        line_height: finite(style.line_height).max(0.0),
        justify: style.flags & ACKEE_TEXT_JUSTIFY != 0,
        max_lines: style.max_lines,
        ellipsis: style.flags & ACKEE_TEXT_ELLIPSIS != 0,
        outline_width: finite(style.outline_width).max(0.0),
        outline_color: color(style.outline_color),
        shadow_offset: [finite(style.shadow_offset.x), finite(style.shadow_offset.y)],
        shadow_softness: finite(style.shadow_softness).max(0.0),
        shadow_color: color(style.shadow_color),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ui_text_styled(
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
    style: AckeeTextStyle,
) {
    let (tint, style) = (tint(tint_), text_style(&style));
    draw(state, world, |c| {
        c.styled_text(
            [x, y],
            size,
            tint,
            TextAlign::from_raw(align),
            font,
            max_width,
            value,
            style,
        )
    });
}

/// Switches the running game to `locale`: through the engine's bridge, which loads its tables,
/// or to the tables the world already has. False for an empty locale and without strings.
pub(crate) fn switch_locale(state: &mut HostState, world: &mut World, locale: &str) -> bool {
    let locale = locale.trim();
    if locale.is_empty() {
        return false;
    }
    if let Some(api) = state.script_host().and_then(ScriptHost::text_api) {
        return api.set_locale(world, locale);
    }
    let Some(strings) = world.resource_mut::<ackee_scene::strings::Strings>() else {
        return false;
    };
    strings.set_locale(locale);
    let locale = strings.locale.clone();
    if let Some(fonts) = world.resource_mut::<ackee_render::text::UiFonts>() {
        fonts.set_locale(&locale);
    }
    true
}

pub(crate) fn locale_set(state: &mut HostState, world: &mut World, locale: &str) -> bool {
    switch_locale(state, world, locale)
}
