//! ABI 1.51 engine functions (Phase 82, ADR 0115): text assets, through the [`AssetApi`] the
//! engine installs (only it knows where the game's files are), and layouts the engine holds
//! for gameplay that cannot hold an SDK object: graphs.
//!
//! A held layout is the Rust SDK's own [`ackee::layout::Ui`], laid out and drawn by the SDK's
//! layout code and widget kit over [`HostCanvas`], whose every method is the engine function
//! the SDK's `Context` method of the same name reaches, given the arguments that method gives
//! it. So a layout drawn through `ui_layout_draw` makes exactly the draws a module's `Ui::draw`
//! makes (the probes compare the two, and C++'s, draw for draw), and there is no fourth copy of
//! the layout code or the kit. The layout is the SDK's, not `ackee_scene::ui_layout`'s: the
//! parity tests hold the three copies to the same rectangles, and only the SDKs draw.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use ackee::layout::{Ui, draw_stack};
use ackee::widgets::{Canvas, Composition, WidgetInput};
use ackee::{AccessRole, Align, Color, Font, Key, MouseButton, Pad, PadButton, Rect, Vec2};
use ackee_abi_core::{OptOut, TextOut};
use ackee_core::Time;
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{AssetApi, ScriptHost};

// ----- Text assets ------------------------------------------------------------------------------

/// A path the asset calls take: not empty, relative, and going nowhere up.
pub(crate) fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn with_assets<T>(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    f: impl FnOnce(&dyn AssetApi, &mut World) -> Option<T>,
) -> Option<T> {
    if !plain_path(path) {
        return None;
    }
    state
        .script_host()
        .and_then(ScriptHost::asset_api)
        .and_then(|api| f(api, world))
}

/// The UTF-8 text asset at `path`; `None` when it is not there or not UTF-8.
pub(crate) fn read_text_asset(
    state: &mut HostState,
    world: &mut World,
    path: &str,
) -> Option<String> {
    let bytes = with_assets(state, world, path, |api, world| api.read(world, path))?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn asset_read_text(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    out: TextOut<'_>,
) -> usize {
    match read_text_asset(state, world, path) {
        Some(text) => out.put(&text),
        None => ACKEE_ASSET_MISSING,
    }
}

pub(crate) fn asset_generation(state: &mut HostState, world: &mut World, path: &str) -> u64 {
    with_assets(state, world, path, |api, world| {
        Some(api.generation(world, path))
    })
    .unwrap_or(0)
}

// ----- The host's canvas ----------------------------------------------------------------------

/// What the SDK's kit draws on when the engine draws a layout: each method calls the engine
/// function the SDK's `Context` method of the same name reaches, with that method's arguments,
/// so the draws (and the reads of the input) are the ones a module's call would make.
pub(crate) struct HostCanvas<'a> {
    pub(crate) state: &'a mut HostState,
    pub(crate) world: &'a mut World,
}

fn text_of(read: impl FnMut(TextOut<'_>) -> usize) -> String {
    crate::natives_abi151::read_text(read)
}

impl Canvas for HostCanvas<'_> {
    fn ui_screen_size(&mut self) -> Vec2 {
        let mut out = AckeeVec2::default();
        crate::api_media::ui_screen_size(self.state, self.world, OptOut::to(Some(&mut out)));
        Vec2::new(out.x, out.y)
    }

    fn ui_rect(&mut self, rect: Rect, color: Color) {
        crate::api_media::ui_rect(self.state, self.world, rect.raw(), Some(color.raw()));
    }

    fn ui_rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        crate::api_ui::ui_rounded_rect(
            self.state,
            self.world,
            rect.raw(),
            radius,
            Some(color.raw()),
        );
    }

    fn ui_text(&mut self, position: Vec2, size: f32, text: &str, color: Color, align: Align) {
        crate::api_media::ui_text(
            self.state,
            self.world,
            position.x,
            position.y,
            size,
            Some(color.raw()),
            align.raw(),
            text,
        );
    }

    fn ui_image(&mut self, rect: Rect, path: &str, color: Color) -> bool {
        crate::api_media::ui_image(self.state, self.world, rect.raw(), Some(color.raw()), path)
            == ACKEE_OK
    }

    fn ui_set_clip(&mut self, rect: Option<Rect>) {
        crate::api_media::ui_set_clip(self.state, self.world, rect.map(Rect::raw));
    }

    fn ui_measure_text(&mut self, font: Font, size: f32, text: &str, max_width: f32) -> Vec2 {
        let mut out = AckeeVec2::default();
        crate::api_media::ui_measure_text(
            self.state,
            self.world,
            font.0,
            size,
            Some(text),
            max_width,
            OptOut::to(Some(&mut out)),
        );
        Vec2::new(out.x, out.y)
    }

    fn ui_accessible(&mut self, role: AccessRole, label: &str, focused: bool) {
        crate::api_ui::ui_accessible(self.state, self.world, role as u32, label, focused);
    }

    fn text(&mut self, key: &str, args: &[(&str, &str)]) -> String {
        crate::api_ui::text_lookup(self.world, key, args)
    }

    fn key_pressed(&mut self, key: Key) -> bool {
        crate::api::key_pressed(self.state, self.world, key as u32)
    }

    fn key_down(&mut self, key: Key) -> bool {
        crate::api::key_down(self.state, self.world, key as u32)
    }

    fn pad_pressed(&mut self, pad: Pad, button: PadButton) -> bool {
        crate::api_input::pad_button_pressed(self.state, self.world, pad.raw(), button as u32)
    }

    fn mouse_position(&mut self) -> Option<Vec2> {
        let mut out = AckeeVec2::default();
        crate::api_media::mouse_position(self.state, self.world, OptOut::to(Some(&mut out)))
            .then(|| Vec2::new(out.x, out.y))
    }

    fn mouse_pressed(&mut self, button: MouseButton) -> bool {
        crate::api_media::mouse_pressed(self.state, self.world, button.raw())
    }

    fn mouse_down(&mut self, button: MouseButton) -> bool {
        crate::api_media::mouse_down(self.state, self.world, button.raw())
    }

    fn mouse_wheel(&mut self) -> Vec2 {
        let mut out = AckeeVec2::default();
        crate::api_input::mouse_wheel(self.state, self.world, OptOut::to(Some(&mut out)));
        Vec2::new(out.x, out.y)
    }

    fn input_text(&mut self) -> String {
        let (state, world) = (&mut *self.state, &mut *self.world);
        text_of(|out| crate::api_input::input_text(state, world, out))
    }

    fn input_composition(&mut self) -> Option<Composition> {
        let (state, world) = (&mut *self.state, &mut *self.world);
        let mut caret = 0u32;
        let text = text_of(|out| {
            crate::api_text::input_composition(state, world, out, OptOut::to(Some(&mut caret)))
                as usize
        });
        (!text.is_empty()).then(|| Composition {
            caret: (caret as usize).min(text.len()),
            text,
        })
    }

    fn set_text_capture(&mut self, on: bool) {
        crate::api_input::input_text_capture(self.state, self.world, on);
    }

    fn set_ime_area(&mut self, area: Option<Rect>) {
        crate::api_text::input_ime_area(self.state, self.world, area.map(Rect::raw));
    }

    fn has_text_extras(&mut self) -> bool {
        true
    }

    fn clipboard(&mut self) -> String {
        let (state, world) = (&mut *self.state, &mut *self.world);
        text_of(|out| crate::api_text::clipboard_get(state, world, out))
    }

    fn set_clipboard(&mut self, text: &str) {
        crate::api_text::clipboard_set(self.state, self.world, text);
    }

    fn push_input_context(&mut self, name: &str) -> bool {
        crate::api_frameworks::input_context_push(self.state, self.world, name)
    }

    fn pop_input_context(&mut self, name: &str) -> bool {
        crate::api_frameworks::input_context_pop(self.state, self.world, name)
    }
}

// ----- Layouts the engine holds -----------------------------------------------------------------

/// The layouts the engine holds for gameplay (graphs, mostly), by handle, and its stack of
/// screens: a world resource, made by the first `ui_layout_open`.
#[derive(Debug, Default)]
pub struct UiLayouts {
    /// The last handle given.
    last: u32,
    open: BTreeMap<u32, Held>,
    /// The stack of screens, bottom first: each one's name and layout.
    screens: Vec<(String, u32)>,
}

impl UiLayouts {
    /// The open layouts' handles, in order.
    pub fn handles(&self) -> Vec<u32> {
        self.open.keys().copied().collect()
    }

    /// The layout of a handle, as the SDK holds it.
    pub fn get(&self, handle: u32) -> Option<&Ui> {
        self.open.get(&handle).map(|held| &held.ui)
    }

    /// The screens' names, bottom first.
    pub fn screens(&self) -> Vec<&str> {
        self.screens.iter().map(|(name, _)| name.as_str()).collect()
    }
}

#[derive(Debug)]
struct Held {
    ui: Ui,
    /// The frame (`Time::frame`) its animations last moved on in.
    moved: Option<u64>,
}

fn layouts(world: &mut World) -> &mut UiLayouts {
    if world.resource::<UiLayouts>().is_none() {
        world.insert_resource(UiLayouts::default());
    }
    world.resource_mut::<UiLayouts>().expect("inserted above")
}

/// The open layout `ui`, changed by `f`; `None` for a handle not open.
fn with_layout<T>(world: &mut World, ui: u32, f: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    world
        .resource_mut::<UiLayouts>()
        .and_then(|layouts| layouts.open.get_mut(&ui))
        .map(|held| f(&mut held.ui))
}

/// Takes the layout `ui` out of the world while it draws (its canvas holds the world).
fn take(world: &mut World, ui: u32) -> Option<Held> {
    world.resource_mut::<UiLayouts>()?.open.remove(&ui)
}

fn put(world: &mut World, ui: u32, held: Held) {
    layouts(world).open.insert(ui, held);
}

/// What a module does before drawing its `Ui`: reloads it if its file changed, and moves its
/// animations on by the frame's time (once a frame).
fn prepare(state: &mut HostState, world: &mut World, held: &mut Held) {
    if !held.ui.path.is_empty() {
        let path = held.ui.path.clone();
        let generation = asset_generation(state, world, &path);
        if held
            .ui
            .reload_with(generation, || read_text_asset(state, world, &path))
        {
            ackee_core::log::info!(target: "script", "ui layout `{path}` reloaded");
        }
    }
    if let Some(time) = world.resource::<Time>() {
        let frame = time.frame();
        if held.moved != Some(frame) {
            held.moved = Some(frame);
            held.ui.update(time.delta_secs());
        }
    }
}

pub(crate) fn ui_layout_open(state: &mut HostState, world: &mut World, path: &str) -> u32 {
    let generation = asset_generation(state, world, path);
    let text = read_text_asset(state, world, path);
    match Ui::load_with(path, generation, text) {
        Ok(ui) => {
            let layouts = layouts(world);
            layouts.last += 1;
            let handle = layouts.last;
            layouts.open.insert(handle, Held { ui, moved: None });
            handle
        }
        Err(error) => {
            ackee_core::log::warn!(target: "script", "ui layout `{path}`: {error}");
            0
        }
    }
}

/// Takes the screen at `index` off the stack, making its input context inactive.
fn remove_screen(state: &mut HostState, world: &mut World, index: usize) {
    let (_, ui) = layouts(world).screens.remove(index);
    let context = with_layout(world, ui, |ui| ui.layout.screen.input_context.clone());
    if let Some(context) = context.filter(|c| !c.is_empty()) {
        crate::api_frameworks::input_context_pop(state, world, &context);
    }
}

pub(crate) fn ui_layout_close(state: &mut HostState, world: &mut World, ui: u32) -> bool {
    if with_layout(world, ui, |_| ()).is_none() {
        return false;
    }
    if let Some(index) = layouts(world).screens.iter().position(|(_, h)| *h == ui) {
        remove_screen(state, world, index);
    }
    layouts(world).open.remove(&ui);
    true
}

fn set_value(world: &mut World, ui: u32, name: &str, value: ackee::layout::Value) -> bool {
    !name.is_empty() && with_layout(world, ui, |ui| ui.set(name, value)).is_some()
}

pub(crate) fn ui_layout_set_number(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
    value: f64,
) -> bool {
    set_value(world, ui, name, value.into())
}

pub(crate) fn ui_layout_set_text(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
    value: &str,
) -> bool {
    set_value(world, ui, name, value.into())
}

pub(crate) fn ui_layout_set_bool(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
    value: bool,
) -> bool {
    set_value(world, ui, name, value.into())
}

pub(crate) fn ui_layout_get_number(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
) -> f64 {
    with_layout(world, ui, |ui| ui.number(name)).unwrap_or(f64::NAN)
}

pub(crate) fn ui_layout_get_text(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
    out: TextOut<'_>,
) -> usize {
    with_layout(world, ui, |ui| out.put(ui.text(name))).unwrap_or(0)
}

pub(crate) fn ui_layout_set_theme(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    theme: &str,
) -> bool {
    with_layout(world, ui, |ui| ui.theme = theme.to_owned()).is_some()
}

pub(crate) fn ui_layout_play(
    _: &mut HostState,
    world: &mut World,
    ui: u32,
    animation: &str,
) -> bool {
    with_layout(world, ui, |ui| ui.play(animation)).unwrap_or(false)
}

pub(crate) fn ui_layout_go_to(_: &mut HostState, world: &mut World, ui: u32, state: &str) -> bool {
    with_layout(world, ui, |ui| ui.go_to(state)).unwrap_or(false)
}

pub(crate) fn ui_layout_draw(state: &mut HostState, world: &mut World, ui: u32) -> bool {
    let Some(mut held) = take(world, ui) else {
        return false;
    };
    prepare(state, world, &mut held);
    let back = held.ui.draw(&mut HostCanvas {
        state: &mut *state,
        world: &mut *world,
    });
    put(world, ui, held);
    back
}

pub(crate) fn ui_layout_fired(_: &mut HostState, world: &mut World, ui: u32, id: &str) -> bool {
    with_layout(world, ui, |ui| ui.fired(id)).unwrap_or(false)
}

pub(crate) fn ui_screen_push(
    state: &mut HostState,
    world: &mut World,
    ui: u32,
    name: &str,
) -> bool {
    let Some(context) = with_layout(world, ui, |ui| ui.layout.screen.input_context.clone()) else {
        return false;
    };
    if name.is_empty() || layouts(world).screens.iter().any(|(_, h)| *h == ui) {
        return false;
    }
    if !context.is_empty() {
        crate::api_frameworks::input_context_push(state, world, &context);
    }
    layouts(world).screens.push((name.to_owned(), ui));
    true
}

pub(crate) fn ui_screen_pop(state: &mut HostState, world: &mut World) -> bool {
    let count = layouts(world).screens.len();
    if count == 0 {
        return false;
    }
    remove_screen(state, world, count - 1);
    true
}

pub(crate) fn ui_screen_top(_: &mut HostState, world: &mut World, out: TextOut<'_>) -> usize {
    world
        .resource::<UiLayouts>()
        .and_then(|layouts| layouts.screens.last())
        .map_or(0, |(name, _)| out.put(name))
}

pub(crate) fn ui_screens_draw(state: &mut HostState, world: &mut World) -> bool {
    let handles: Vec<u32> = layouts(world).screens.iter().map(|(_, h)| *h).collect();
    if handles.is_empty() {
        return false;
    }
    let mut held: Vec<(u32, Held)> = handles
        .into_iter()
        .filter_map(|h| take(world, h).map(|held| (h, held)))
        .collect();
    for (_, h) in &mut held {
        prepare(state, world, h);
    }
    // As `Screens::draw`: the top screen's typing turns the IME on and reads the typed text.
    let typing = held.last().is_some_and(|(_, h)| h.ui.widgets.typing());
    let mut canvas = HostCanvas {
        state: &mut *state,
        world: &mut *world,
    };
    canvas.set_text_capture(typing);
    let input = WidgetInput::read_from(&mut canvas, typing);
    let back = draw_stack(&mut canvas, held.iter_mut().map(|(_, h)| &mut h.ui), input);
    for (handle, h) in held {
        put(world, handle, h);
    }
    if back {
        ui_screen_pop(state, world);
    }
    back
}
