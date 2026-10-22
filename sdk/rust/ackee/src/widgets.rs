//! A widget kit (Phase 59f): buttons, toggles, cyclers, sliders, lists, tabs, text fields and
//! rebinding rows, over the `ui_*` draws, that work with the mouse, the keyboard and a pad
//! alike. Breachline's menus, promoted so the next game does not write them again; the C++ SDK
//! has the same kit (`ackee/widgets.hpp`), drawing the same rectangles and text from the same
//! input.
//!
//! It is immediate mode. A screen calls [`Widgets::begin`] once a frame and then one method
//! per widget, in order; each widget draws itself and says whether it was used. Every
//! focusable widget takes the next index, and [`Widgets::focus`] is the index the keyboard or
//! pad is on: Up and Down (W and S, Tab, the d-pad) move it, skipping disabled widgets, and
//! moving the mouse over a widget focuses it, so the ways in never disagree about what is lit.
//! Enter, Space or the pad's south button uses the focused widget; Left and Right step a
//! cycler, a slider or a toggle; Q and E or the bumpers switch tabs. While a text field has
//! the focus, letters are text and only the arrows, Tab and Enter move.
//!
//! Each widget also tells a screen reader what it is (ABI 1.49's `ui_accessible`): its role,
//! its label with its value (`Volume: 80%`, `Invert Y: on`) and whether it has the focus, so
//! a player who cannot see the menu hears it as they move.
//!
//! ```no_run
//! # use ackee::prelude::*;
//! # use ackee::widgets::Widgets;
//! # fn menu(ctx: &mut Context<'_>, ui: &mut Widgets, volume: &mut f32) {
//! let back = ui.begin(ctx, false);
//! if ui.button(ctx, Rect::new(40.0, 100.0, 300.0, 36.0), "Play", true) {
//!     // start the game
//! }
//! if let Some(v) = ui.slider(ctx, Rect::new(40.0, 140.0, 300.0, 36.0), "Volume", *volume, "") {
//!     *volume = v;
//! }
//! # }
//! ```
//!
//! [`Widgets::begin_with`] takes the input from the caller instead of the engine: for a
//! scripted run, a replay, or a menu driven by something else.

use crate::{
    AccessRole, Align, Color, Context, Key, MouseButton, Pad, PadButton, Rect, Vec2, text_width,
};

/// The kit's colours and sizes; [`Theme::default`] is Breachline's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The focus bar, values and a filled track.
    pub accent: Color,
    pub text: Color,
    /// Disabled text and the arrows of a cycler.
    pub dim: Color,
    /// A panel's fill.
    pub panel: Color,
    /// A widget's fill: at rest, focused, and disabled.
    pub idle: Color,
    pub lit: Color,
    pub off: Color,
    /// A slider's track, a text field's well and a toggle's box.
    pub well: Color,
    /// Label text size.
    pub text_size: f32,
    /// A list's row height.
    pub row: f32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            accent: Color::rgb(0.25, 0.85, 1.0),
            text: Color::rgb(0.86, 0.9, 0.94),
            dim: Color::rgb(0.45, 0.5, 0.56),
            panel: Color::rgba(0.03, 0.045, 0.06, 0.9),
            idle: Color::rgba(0.1, 0.13, 0.16, 0.92),
            lit: Color::rgba(0.1, 0.32, 0.42, 0.96),
            off: Color::rgba(0.07, 0.08, 0.09, 0.8),
            well: Color::rgba(0.0, 0.0, 0.0, 0.6),
            text_size: 17.0,
            row: 36.0,
        }
    }
}

/// One frame's input to the kit: what [`WidgetInput::read`] gathers from the engine, or what a
/// scripted run supplies to [`Widgets::begin_with`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WidgetInput {
    /// The mouse, in UI units; `None` when it is outside the window.
    pub mouse: Option<Vec2>,
    /// The left button went down this frame, and is down.
    pub click: bool,
    pub held: bool,
    /// Wheel lines this frame, positive away from the player.
    pub wheel: f32,
    /// Use the focused widget.
    pub accept: bool,
    /// Leave the screen; returned by [`Widgets::begin`] for the game to act on.
    pub back: bool,
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub previous_tab: bool,
    pub next_tab: bool,
    /// Text typed this frame, for a focused text field.
    pub typed: String,
    /// Backspace, for a focused text field.
    pub erase: bool,
}

impl WidgetInput {
    /// This frame's mouse, keyboard and the player's pad. With `typing` (a text field has the
    /// focus) letters and Space are text, not movement, and the typed text is read.
    pub fn read(ctx: &Context<'_>, typing: bool) -> Self {
        let key = |k| ctx.key_pressed(k);
        let pad = |b| ctx.pad_pressed(Pad::PLAYER, b);
        let letters = !typing;
        Self {
            mouse: ctx.mouse_position(),
            click: ctx.mouse_pressed(MouseButton::Left),
            held: ctx.mouse_down(MouseButton::Left),
            wheel: ctx.mouse_wheel().y,
            accept: key(Key::Enter) || (letters && key(Key::Space)) || pad(PadButton::South),
            back: key(Key::Escape) || pad(PadButton::East),
            up: key(Key::Up) || (letters && key(Key::W)) || pad(PadButton::DPadUp),
            down: key(Key::Down)
                || (letters && key(Key::S))
                || key(Key::Tab)
                || pad(PadButton::DPadDown),
            left: key(Key::Left) || (letters && key(Key::A)) || pad(PadButton::DPadLeft),
            right: key(Key::Right) || (letters && key(Key::D)) || pad(PadButton::DPadRight),
            previous_tab: (letters && key(Key::Q)) || pad(PadButton::LeftBumper),
            next_tab: (letters && key(Key::E)) || pad(PadButton::RightBumper),
            typed: if typing {
                ctx.input_text()
            } else {
                String::new()
            },
            erase: typing && key(Key::Backspace),
        }
    }
}

/// The kit's state between frames: which widget has the focus, and what the last frame drew.
#[derive(Debug, Default)]
pub struct Widgets {
    pub theme: Theme,
    /// Which widget the keyboard and pad are on.
    pub focus: usize,
    /// A widget was used this frame (play a click), or the focus moved onto one (a hover).
    /// The game plays them at its own volume.
    pub clicked: bool,
    pub hovered: bool,
    /// Widgets drawn so far this frame, and how many last frame drew.
    count: usize,
    last_count: usize,
    /// Which of them could be used, this frame and last: the focus steps over the rest.
    enabled: Vec<bool>,
    last_enabled: Vec<bool>,
    /// Which were text fields.
    text_fields: Vec<usize>,
    last_text_fields: Vec<usize>,
    last_mouse: Option<Vec2>,
    mouse_moved: bool,
    input: WidgetInput,
    /// The slider being dragged, so a drag that leaves its track keeps hold of it.
    dragging: Option<usize>,
    hovered_last: Option<usize>,
}

impl Widgets {
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            ..Default::default()
        }
    }

    /// Whether a text field has the focus: letters are text.
    pub fn typing(&self) -> bool {
        self.last_text_fields.contains(&self.focus)
    }

    /// Starts a frame with the engine's input. Returns whether the player asked to go back
    /// (Escape, the pad's east button). `capturing` is for while a key is being bound: the
    /// key is for the binding, and must not also move the focus or press a widget.
    pub fn begin(&mut self, ctx: &mut Context<'_>, capturing: bool) -> bool {
        let typing = !capturing && self.typing();
        ctx.set_text_capture(typing);
        let input = WidgetInput::read(ctx, typing);
        self.begin_with(input, capturing)
    }

    /// Starts a frame with this input. As [`Widgets::begin`].
    pub fn begin_with(&mut self, input: WidgetInput, capturing: bool) -> bool {
        self.last_count = self.count;
        self.count = 0;
        self.last_enabled = std::mem::take(&mut self.enabled);
        self.last_text_fields = std::mem::take(&mut self.text_fields);
        self.clicked = false;
        self.hovered = false;
        self.mouse_moved = match (input.mouse, self.last_mouse) {
            (Some(now), Some(before)) => now.distance_squared(before) > 0.25,
            (Some(_), None) => true,
            _ => false,
        };
        self.last_mouse = input.mouse;
        if !input.held {
            self.dragging = None;
        }
        let back = input.back;
        self.input = input;
        if capturing {
            self.input = WidgetInput {
                mouse: self.input.mouse,
                held: self.input.held,
                ..Default::default()
            };
        } else if self.last_count > 0 {
            self.focus = self.focus.min(self.last_count - 1);
            if self.input.up {
                self.step_focus(self.last_count - 1);
                self.hovered = true;
            } else if self.input.down {
                self.step_focus(1);
                self.hovered = true;
            } else if !self.usable(self.focus) {
                // A screen opens with the focus on its first widget, which may be disabled.
                self.step_focus(1);
            }
        }
        back
    }

    fn usable(&self, index: usize) -> bool {
        self.last_enabled.get(index).copied().unwrap_or(true)
    }

    /// Moves the focus `by` widgets on, wrapping, to the next one that can be used.
    fn step_focus(&mut self, by: usize) {
        for _ in 0..self.last_count {
            self.focus = (self.focus + by) % self.last_count;
            if self.usable(self.focus) {
                return;
            }
        }
    }

    /// Forgets where the focus was: call when the screen changes.
    pub fn reset(&mut self, focus: usize) {
        self.focus = focus;
        self.count = 0;
        self.last_count = 0;
        self.enabled.clear();
        self.last_enabled.clear();
        self.text_fields.clear();
        self.last_text_fields.clear();
        self.dragging = None;
        self.hovered_last = None;
    }

    fn inside(&self, rect: Rect) -> bool {
        self.input.mouse.is_some_and(|m| {
            m.x >= rect.x
                && m.x < rect.x + rect.width
                && m.y >= rect.y
                && m.y < rect.y + rect.height
        })
    }

    /// Takes the next index, and works out whether the widget is lit and whether the mouse is
    /// on it.
    fn next(&mut self, rect: Rect, enabled: bool) -> (usize, bool, bool) {
        let index = self.count;
        self.count += 1;
        self.enabled.push(enabled);
        let over = enabled && self.inside(rect);
        if over && (self.mouse_moved || self.input.click) && self.focus != index {
            self.focus = index;
            if self.hovered_last != Some(index) {
                self.hovered = true;
            }
        }
        if over {
            self.hovered_last = Some(index);
        }
        (index, self.focus == index, over)
    }

    /// Takes a click or Enter: one widget uses it.
    fn use_press(&mut self) {
        self.clicked = true;
        self.input.click = false;
        self.input.accept = false;
    }

    /// A panel behind a screen's widgets.
    pub fn panel(&self, ctx: &mut Context<'_>, rect: Rect) {
        ctx.ui_rect(rect, self.theme.panel);
        ctx.ui_rect(
            Rect::new(rect.x, rect.y, rect.width, 2.0),
            self.theme.accent,
        );
    }

    /// A heading centred on `centre`.
    pub fn heading(&self, ctx: &mut Context<'_>, centre: f32, y: f32, text: &str) {
        ctx.ui_text(
            Vec2::new(centre, y),
            30.0,
            text,
            self.theme.text,
            Align::Center,
        );
    }

    fn frame(&self, ctx: &mut Context<'_>, rect: Rect, lit: bool, enabled: bool) {
        let fill = match (enabled, lit) {
            (false, _) => self.theme.off,
            (true, true) => self.theme.lit,
            (true, false) => self.theme.idle,
        };
        ctx.ui_rect(rect, fill);
        if lit && enabled {
            ctx.ui_rect(
                Rect::new(rect.x, rect.y, 3.0, rect.height),
                self.theme.accent,
            );
        }
    }

    /// The label at a row's left, and the y its text sits at.
    fn label(&self, ctx: &mut Context<'_>, rect: Rect, label: &str, enabled: bool) -> f32 {
        let size = self.theme.text_size;
        let y = rect.y + (rect.height - size) / 2.0;
        let colour = if enabled {
            self.theme.text
        } else {
            self.theme.dim
        };
        ctx.ui_text(
            Vec2::new(rect.x + 14.0, y),
            size,
            label,
            colour,
            Align::Left,
        );
        y
    }

    /// The right half of a row, where its value goes.
    fn field(rect: Rect) -> Rect {
        Rect::new(
            rect.x + rect.width * 0.5,
            rect.y,
            rect.width * 0.5,
            rect.height,
        )
    }

    /// A button. True on the frame it is clicked, or accepted with the focus on it.
    pub fn button(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        enabled: bool,
    ) -> bool {
        let (_, lit, over) = self.next(rect, enabled);
        ctx.ui_accessible(AccessRole::Button, label, lit);
        self.frame(ctx, rect, lit, enabled);
        let colour = if enabled {
            self.theme.text
        } else {
            self.theme.dim
        };
        let size = (rect.height * 0.5).min(20.0);
        ctx.ui_text(
            Vec2::new(
                rect.x + rect.width / 2.0,
                rect.y + (rect.height - size) / 2.0,
            ),
            size,
            label,
            colour,
            Align::Center,
        );
        let used = enabled && ((over && self.input.click) || (lit && self.input.accept));
        if used {
            self.use_press();
        }
        used
    }

    /// A labelled box that is ticked or not. The new value on the frame it is flipped: by a
    /// click, by accepting, or by Left or Right.
    pub fn toggle(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        value: bool,
    ) -> Option<bool> {
        let (_, lit, over) = self.next(rect, true);
        let state = if value { "on" } else { "off" };
        ctx.ui_accessible(AccessRole::Toggle, &format!("{label}: {state}"), lit);
        self.frame(ctx, rect, lit, true);
        self.label(ctx, rect, label, true);
        let side = 18.0;
        let tick = Rect::new(
            rect.x + rect.width - 14.0 - side,
            rect.y + (rect.height - side) / 2.0,
            side,
            side,
        );
        ctx.ui_rect(tick, self.theme.well);
        if value {
            ctx.ui_rect(
                Rect::new(tick.x + 4.0, tick.y + 4.0, side - 8.0, side - 8.0),
                self.theme.accent,
            );
        }
        let flip = (over && self.input.click)
            || (lit && (self.input.accept || self.input.left || self.input.right));
        if !flip {
            return None;
        }
        self.use_press();
        Some(!value)
    }

    /// A labelled value with an arrow either side. Returns -1, 0 or 1: which way to step.
    /// Clicking the left third of the value steps back, anywhere else forward; so do Left
    /// and Right, and accepting steps forward.
    pub fn cycle(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        value: &str,
        enabled: bool,
    ) -> i32 {
        let (_, lit, over) = self.next(rect, enabled);
        ctx.ui_accessible(AccessRole::Cycle, &format!("{label}: {value}"), lit);
        self.frame(ctx, rect, lit, enabled);
        let y = self.label(ctx, rect, label, enabled);
        let size = self.theme.text_size;
        let field = Self::field(rect);
        let value_colour = if enabled {
            self.theme.accent
        } else {
            self.theme.dim
        };
        ctx.ui_text(
            Vec2::new(field.x + field.width / 2.0, y),
            size,
            value,
            value_colour,
            Align::Center,
        );
        if !enabled {
            return 0;
        }
        ctx.ui_text(
            Vec2::new(field.x + 8.0, y),
            size,
            "<",
            self.theme.dim,
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(field.x + field.width - 8.0, y),
            size,
            ">",
            self.theme.dim,
            Align::Right,
        );
        let mut step = 0;
        if over && self.input.click {
            let back = self
                .input
                .mouse
                .is_some_and(|m| m.x < field.x + field.width / 3.0 && m.x >= field.x);
            step = if back { -1 } else { 1 };
        } else if lit && (self.input.right || self.input.accept) {
            step = 1;
        } else if lit && self.input.left {
            step = -1;
        }
        if step != 0 {
            self.use_press();
        }
        step
    }

    /// A slider over 0 to 1, with `text` (its value as the game words it) at its right.
    /// Returns the new value while it is being changed: dragged, or stepped by a twentieth
    /// with Left and Right.
    pub fn slider(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        value: f32,
        text: &str,
    ) -> Option<f32> {
        let (index, lit, over) = self.next(rect, true);
        ctx.ui_accessible(AccessRole::Slider, &format!("{label}: {text}"), lit);
        self.frame(ctx, rect, lit, true);
        let y = self.label(ctx, rect, label, true);
        let track = Rect::new(
            rect.x + rect.width * 0.5 + 10.0,
            rect.y + rect.height / 2.0 - 3.0,
            rect.width * 0.5 - 90.0,
            6.0,
        );
        ctx.ui_rect(track, self.theme.well);
        let filled = track.width * value.clamp(0.0, 1.0);
        ctx.ui_rect(
            Rect::new(track.x, track.y, filled, track.height),
            self.theme.accent,
        );
        ctx.ui_rect(
            Rect::new(track.x + filled - 4.0, track.y - 6.0, 8.0, 18.0),
            self.theme.text,
        );
        ctx.ui_text(
            Vec2::new(rect.x + rect.width - 12.0, y),
            self.theme.text_size,
            text,
            self.theme.accent,
            Align::Right,
        );
        if over && self.input.click {
            self.dragging = Some(index);
            self.use_press();
        }
        if self.dragging == Some(index)
            && let Some(mouse) = self.input.mouse
        {
            let new = ((mouse.x - track.x) / track.width).clamp(0.0, 1.0);
            return (new != value).then_some(new);
        }
        if lit && self.input.right {
            return Some((value + 0.05).min(1.0));
        }
        if lit && self.input.left {
            return Some((value - 0.05).max(0.0));
        }
        None
    }

    /// A list of rows, `selected` marked, scrolled so `first` is the top row shown: each row
    /// takes the focus like a widget of its own, and the list scrolls to keep the focused row
    /// in view (and with the wheel over it). The row chosen, on the frame it is clicked or
    /// accepted.
    pub fn list(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        items: &[&str],
        selected: usize,
        first: &mut usize,
    ) -> Option<usize> {
        let row = self.theme.row;
        let shown = ((rect.height / row) as usize).max(1);
        let start = self.count;
        if self.focus >= start && self.focus < start + items.len() {
            let focused = self.focus - start;
            if focused < *first {
                *first = focused;
            } else if focused >= *first + shown {
                *first = focused + 1 - shown;
            }
        }
        if self.input.wheel != 0.0 && self.inside(rect) {
            *first = match self.input.wheel > 0.0 {
                true => first.saturating_sub(1),
                false => *first + 1,
            };
        }
        *first = (*first).min(items.len().saturating_sub(shown));
        ctx.ui_rect(rect, self.theme.well);
        ctx.ui_set_clip(Some(rect));
        let mut chosen = None;
        for (i, item) in items.iter().enumerate() {
            let visible = i >= *first && i < *first + shown;
            let place = match visible {
                true => Rect::new(rect.x, rect.y + (i - *first) as f32 * row, rect.width, row),
                // Hidden rows take an index, so the focus can reach them, but no mouse.
                false => Rect::new(rect.x, rect.y, 0.0, 0.0),
            };
            let (_, lit, over) = self.next(place, true);
            ctx.ui_accessible(AccessRole::ListItem, item, lit);
            if visible {
                self.frame(ctx, place, lit, true);
                let colour = if i == selected {
                    self.theme.accent
                } else {
                    self.theme.text
                };
                let size = self.theme.text_size;
                let y = place.y + (place.height - size) / 2.0;
                ctx.ui_text(
                    Vec2::new(place.x + 14.0, y),
                    size,
                    item,
                    colour,
                    Align::Left,
                );
                if i == selected {
                    ctx.ui_rect(
                        Rect::new(
                            place.x + place.width - 14.0,
                            place.y + row / 2.0 - 3.0,
                            6.0,
                            6.0,
                        ),
                        colour,
                    );
                }
            }
            if (over && self.input.click) || (lit && self.input.accept) {
                self.use_press();
                chosen = Some(i);
            }
        }
        ctx.ui_set_clip(None);
        chosen
    }

    /// A row of tabs across `rect`, `selected` lit. Not focusable: a click, or Q and E (the
    /// bumpers) step through them. The tab to show, on the frame it changes.
    pub fn tabs(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        labels: &[&str],
        selected: usize,
    ) -> Option<usize> {
        if labels.is_empty() {
            return None;
        }
        let width = rect.width / labels.len() as f32;
        let mut chosen = None;
        for (i, label) in labels.iter().enumerate() {
            let tab = Rect::new(rect.x + i as f32 * width, rect.y, width, rect.height);
            // Not focusable: a screen reader hears which is selected from its label.
            let state = if i == selected {
                "selected"
            } else {
                "not selected"
            };
            ctx.ui_accessible(AccessRole::Tab, &format!("{label}: {state}"), false);
            let fill = if i == selected {
                self.theme.lit
            } else {
                self.theme.idle
            };
            ctx.ui_rect(tab, fill);
            if i == selected {
                ctx.ui_rect(
                    Rect::new(tab.x, tab.y + tab.height - 3.0, tab.width, 3.0),
                    self.theme.accent,
                );
            }
            let size = self.theme.text_size;
            let colour = if i == selected {
                self.theme.text
            } else {
                self.theme.dim
            };
            ctx.ui_text(
                Vec2::new(tab.x + tab.width / 2.0, tab.y + (tab.height - size) / 2.0),
                size,
                label,
                colour,
                Align::Center,
            );
            if self.input.click && self.inside(tab) && i != selected {
                chosen = Some(i);
            }
        }
        let count = labels.len();
        if chosen.is_none() && self.input.previous_tab {
            chosen = Some((selected + count - 1) % count);
        } else if chosen.is_none() && self.input.next_tab {
            chosen = Some((selected + 1) % count);
        }
        if chosen.is_some() {
            self.use_press();
            self.input.previous_tab = false;
            self.input.next_tab = false;
        }
        chosen
    }

    /// A labelled text field holding `text`, up to `max_chars` characters. With the focus it
    /// takes typed text and Backspace (and [`Widgets::begin`] turns the IME on). True on a
    /// frame the text changed.
    pub fn text_field(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        text: &mut String,
        max_chars: usize,
    ) -> bool {
        let (index, lit, _) = self.next(rect, true);
        ctx.ui_accessible(AccessRole::TextField, &format!("{label}: {text}"), lit);
        self.text_fields.push(index);
        self.frame(ctx, rect, lit, true);
        let y = self.label(ctx, rect, label, true);
        let field = Self::field(rect);
        let well = Rect::new(
            field.x,
            field.y + 4.0,
            field.width - 10.0,
            field.height - 8.0,
        );
        ctx.ui_rect(well, self.theme.well);
        let mut changed = false;
        if lit {
            for c in self.input.typed.chars().filter(|c| !c.is_control()) {
                if text.chars().count() < max_chars {
                    text.push(c);
                    changed = true;
                }
            }
            if self.input.erase && text.pop().is_some() {
                changed = true;
            }
            self.input.typed.clear();
            self.input.erase = false;
        }
        let size = self.theme.text_size;
        ctx.ui_text(
            Vec2::new(well.x + 8.0, y),
            size,
            text,
            self.theme.text,
            Align::Left,
        );
        if lit {
            let caret = well.x + 8.0 + text_width(text, size);
            ctx.ui_rect(Rect::new(caret, y, 2.0, size), self.theme.accent);
        }
        changed
    }

    /// A row naming an action and what it is bound to; `waiting` while it is being rebound
    /// (`begin` with `capturing`, and [`Context::rebind_action`] each frame until it takes).
    /// True on the frame the player asks to rebind it.
    pub fn rebind(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        action: &str,
        binding: &str,
        waiting: bool,
    ) -> bool {
        let (_, lit, over) = self.next(rect, true);
        let shown = if waiting { "Press a key..." } else { binding };
        ctx.ui_accessible(AccessRole::Button, &format!("{action}: {shown}"), lit);
        self.frame(ctx, rect, lit || waiting, true);
        let y = self.label(ctx, rect, action, true);
        ctx.ui_text(
            Vec2::new(rect.x + rect.width - 14.0, y),
            self.theme.text_size,
            shown,
            self.theme.accent,
            Align::Right,
        );
        let used = !waiting && ((over && self.input.click) || (lit && self.input.accept));
        if used {
            self.use_press();
        }
        used
    }
}
