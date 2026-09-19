//! Menu widgets over `ui_rect` and `ui_text`: buttons, cyclers and sliders that work with the
//! mouse and with the keyboard alike.
//!
//! It is immediate mode. A screen calls one function per widget per frame, in order; the
//! widget draws itself and says whether it was used. Every widget takes the next index, and
//! `focus` is the index the keyboard is on. Moving the mouse over a widget focuses it, so the
//! two ways in never disagree about what is lit.

use ackee::prelude::*;

pub const ACCENT: Color = Color::rgb(0.25, 0.85, 1.0);
pub const TEXT: Color = Color::rgb(0.86, 0.9, 0.94);
pub const DIM: Color = Color::rgb(0.45, 0.5, 0.56);
pub const WARN: Color = Color::rgb(1.0, 0.45, 0.2);
pub const GOOD: Color = Color::rgb(0.3, 1.0, 0.5);
const PANEL: Color = Color::rgba(0.03, 0.045, 0.06, 0.9);
const IDLE: Color = Color::rgba(0.1, 0.13, 0.16, 0.92);
const LIT: Color = Color::rgba(0.1, 0.32, 0.42, 0.96);
const OFF: Color = Color::rgba(0.07, 0.08, 0.09, 0.8);

pub const ROW: f32 = 36.0;

#[derive(Debug, Default)]
pub struct Ui {
    /// Which widget the keyboard is on.
    pub focus: usize,
    /// Widgets drawn so far this frame, and how many last frame drew.
    count: usize,
    last_count: usize,
    /// Which of them could be used, this frame and last: the keyboard steps over the rest.
    enabled: Vec<bool>,
    last_enabled: Vec<bool>,
    mouse: Option<Vec2>,
    last_mouse: Option<Vec2>,
    mouse_moved: bool,
    click: bool,
    held: bool,
    accept: bool,
    left: bool,
    right: bool,
    /// The slider being dragged, so a drag that leaves its track keeps hold of it.
    dragging: Option<usize>,
    hovered_last: Option<usize>,
    /// Sounds the widgets want played; the game plays them at its own volume.
    pub clicked: bool,
    pub hovered: bool,
}

impl Ui {
    /// Starts a frame: reads the mouse and the keys every menu shares. Returns whether the
    /// player asked to go back (Escape). `capturing` is for while a key is being bound: the
    /// key is for the binding, and must not also move the focus or press a button.
    pub fn begin(&mut self, ctx: &Context<'_>, capturing: bool) -> bool {
        self.last_count = self.count;
        self.count = 0;
        self.last_enabled = std::mem::take(&mut self.enabled);
        self.clicked = false;
        self.hovered = false;
        self.mouse = ctx.mouse_position();
        self.mouse_moved = match (self.mouse, self.last_mouse) {
            (Some(now), Some(before)) => now.distance_squared(before) > 0.25,
            (Some(_), None) => true,
            _ => false,
        };
        self.last_mouse = self.mouse;
        self.click = ctx.mouse_pressed(MouseButton::Left);
        self.held = ctx.mouse_down(MouseButton::Left);
        if !self.held {
            self.dragging = None;
        }
        self.accept = ctx.key_pressed(Key::Enter) || ctx.key_pressed(Key::Space);
        self.left = ctx.key_pressed(Key::Left) || ctx.key_pressed(Key::A);
        self.right = ctx.key_pressed(Key::Right) || ctx.key_pressed(Key::D);
        if capturing {
            self.click = false;
            self.accept = false;
            self.left = false;
            self.right = false;
        } else if self.last_count > 0 {
            let up = ctx.key_pressed(Key::Up) || ctx.key_pressed(Key::W);
            let down =
                ctx.key_pressed(Key::Down) || ctx.key_pressed(Key::S) || ctx.key_pressed(Key::Tab);
            self.focus = self.focus.min(self.last_count - 1);
            if up {
                self.step_focus(self.last_count - 1);
                self.hovered = true;
            } else if down {
                self.step_focus(1);
                self.hovered = true;
            } else if !self.usable(self.focus) {
                // A screen opens with the keyboard on its first widget, which may be greyed out.
                self.step_focus(1);
            }
        }
        ctx.key_pressed(Key::Escape)
    }

    fn usable(&self, index: usize) -> bool {
        self.last_enabled.get(index).copied().unwrap_or(true)
    }

    /// Moves the keyboard `by` widgets on, wrapping, to the next one that can be used.
    fn step_focus(&mut self, by: usize) {
        for _ in 0..self.last_count {
            self.focus = (self.focus + by) % self.last_count;
            if self.usable(self.focus) {
                return;
            }
        }
    }

    /// Forgets where the keyboard was: call when the screen changes.
    pub fn reset(&mut self, focus: usize) {
        self.focus = focus;
        self.count = 0;
        self.last_count = 0;
        self.enabled.clear();
        self.last_enabled.clear();
        self.dragging = None;
        self.hovered_last = None;
    }

    fn inside(&self, rect: Rect) -> bool {
        self.mouse.is_some_and(|m| {
            m.x >= rect.x
                && m.x < rect.x + rect.width
                && m.y >= rect.y
                && m.y < rect.y + rect.height
        })
    }

    /// Takes the next index, and works out whether the widget is lit and whether the mouse is
    /// what is on it.
    fn next(&mut self, rect: Rect, enabled: bool) -> (usize, bool, bool) {
        let index = self.count;
        self.count += 1;
        self.enabled.push(enabled);
        let over = enabled && self.inside(rect);
        if over && (self.mouse_moved || self.click) && self.focus != index {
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

    pub fn panel(ctx: &mut Context<'_>, rect: Rect) {
        ctx.ui_rect(rect, PANEL);
        ctx.ui_rect(Rect::new(rect.x, rect.y, rect.width, 2.0), ACCENT);
    }

    pub fn heading(ctx: &mut Context<'_>, centre: f32, y: f32, text: &str) {
        ctx.ui_text(Vec2::new(centre, y), 30.0, text, TEXT, Align::Center);
    }

    fn frame(ctx: &mut Context<'_>, rect: Rect, lit: bool, enabled: bool) {
        let fill = match (enabled, lit) {
            (false, _) => OFF,
            (true, true) => LIT,
            (true, false) => IDLE,
        };
        ctx.ui_rect(rect, fill);
        if lit && enabled {
            ctx.ui_rect(Rect::new(rect.x, rect.y, 3.0, rect.height), ACCENT);
        }
    }

    /// A button. True on the frame it is clicked, or Enter is pressed with it focused.
    pub fn button(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        enabled: bool,
    ) -> bool {
        let (_, lit, over) = self.next(rect, enabled);
        Self::frame(ctx, rect, lit, enabled);
        let colour = if enabled { TEXT } else { DIM };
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
        let used = enabled && ((over && self.click) || (lit && self.accept));
        if used {
            self.clicked = true;
            self.click = false;
            self.accept = false;
        }
        used
    }

    /// A labelled value with an arrow either side. Returns -1, 0 or 1: which way to step.
    /// Clicking the left third steps back, anywhere else forward; so do Left and Right.
    pub fn cycle(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        value: &str,
        enabled: bool,
    ) -> i32 {
        let (_, lit, over) = self.next(rect, enabled);
        Self::frame(ctx, rect, lit, enabled);
        let colour = if enabled { TEXT } else { DIM };
        let y = rect.y + (rect.height - 17.0) / 2.0;
        ctx.ui_text(
            Vec2::new(rect.x + 14.0, y),
            17.0,
            label,
            colour,
            Align::Left,
        );
        let field = Rect::new(
            rect.x + rect.width * 0.5,
            rect.y,
            rect.width * 0.5,
            rect.height,
        );
        let value_colour = if enabled { ACCENT } else { DIM };
        ctx.ui_text(
            Vec2::new(field.x + field.width / 2.0, y),
            17.0,
            value,
            value_colour,
            Align::Center,
        );
        if enabled {
            ctx.ui_text(Vec2::new(field.x + 8.0, y), 17.0, "<", DIM, Align::Left);
            ctx.ui_text(
                Vec2::new(field.x + field.width - 8.0, y),
                17.0,
                ">",
                DIM,
                Align::Right,
            );
        }
        if !enabled {
            return 0;
        }
        let mut step = 0;
        if over && self.click {
            let back = self
                .mouse
                .is_some_and(|m| m.x < field.x + field.width / 3.0 && m.x >= field.x);
            step = if back { -1 } else { 1 };
            self.click = false;
        } else if lit && (self.right || self.accept) {
            step = 1;
        } else if lit && self.left {
            step = -1;
        }
        if step != 0 {
            self.clicked = true;
            self.accept = false;
        }
        step
    }

    /// A slider over 0 to 1. Returns the new value while it is being changed.
    pub fn slider(
        &mut self,
        ctx: &mut Context<'_>,
        rect: Rect,
        label: &str,
        value: f32,
        text: &str,
    ) -> Option<f32> {
        let (index, lit, over) = self.next(rect, true);
        Self::frame(ctx, rect, lit, true);
        let y = rect.y + (rect.height - 17.0) / 2.0;
        ctx.ui_text(Vec2::new(rect.x + 14.0, y), 17.0, label, TEXT, Align::Left);
        let track = Rect::new(
            rect.x + rect.width * 0.5 + 10.0,
            rect.y + rect.height / 2.0 - 3.0,
            rect.width * 0.5 - 90.0,
            6.0,
        );
        ctx.ui_rect(track, Color::rgba(0.0, 0.0, 0.0, 0.6));
        let filled = track.width * value.clamp(0.0, 1.0);
        ctx.ui_rect(Rect::new(track.x, track.y, filled, track.height), ACCENT);
        ctx.ui_rect(
            Rect::new(track.x + filled - 4.0, track.y - 6.0, 8.0, 18.0),
            TEXT,
        );
        ctx.ui_text(
            Vec2::new(rect.x + rect.width - 12.0, y),
            17.0,
            text,
            ACCENT,
            Align::Right,
        );

        if over && self.click {
            self.dragging = Some(index);
            self.click = false;
        }
        if self.dragging == Some(index)
            && let Some(mouse) = self.mouse
        {
            let new = ((mouse.x - track.x) / track.width).clamp(0.0, 1.0);
            return (new != value).then_some(new);
        }
        if lit && self.right {
            return Some((value + 0.05).min(1.0));
        }
        if lit && self.left {
            return Some((value - 0.05).max(0.0));
        }
        None
    }
}
