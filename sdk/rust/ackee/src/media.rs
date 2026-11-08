//! ABI 1.2: mouse, random numbers, in-game UI, particles, animation and profiling.

use ackee_script_api::*;
use glam::Vec2;

use crate::{Context, Entity};

/// Linear RGBA.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Self = Self::rgb(1.0, 1.0, 1.0);
    pub const BLACK: Self = Self::rgb(0.0, 0.0, 0.0);

    pub const fn rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// The colour as the ABI carries it.
    pub fn raw(self) -> AckeeColor {
        AckeeColor {
            r: self.r,
            g: self.g,
            b: self.b,
            a: self.a,
        }
    }
}

/// A rectangle in UI units: top-left corner and size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The rectangle as the ABI carries it.
    pub fn raw(self) -> AckeeRect {
        AckeeRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Horizontal alignment of UI text relative to its position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    /// The alignment as the ABI numbers it (`ACKEE_ALIGN_*`).
    pub fn raw(self) -> u32 {
        crate::text::align_raw(self)
    }
}

/// Width of a line of UI text in UI units (the UI font is monospace).
pub fn text_width(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * 0.6021 * size
}

/// Times a region in the engine's profiler until dropped. See [`Context::profile`].
#[derive(Debug)]
#[must_use = "the scope ends when this guard is dropped"]
pub struct ProfileScope {
    api: *const AckeeApi,
    host: *mut std::ffi::c_void,
}

impl Drop for ProfileScope {
    fn drop(&mut self) {
        // SAFETY: the engine's API table is 'static and the host pointer is valid for the
        // callback this scope was opened in (scopes can't outlive it in practice: they are
        // created from a `Context`, which only exists during callbacks).
        unsafe { ((*self.api).profile_end)(self.host) };
    }
}

impl Context<'_> {
    /// Mouse cursor position in UI units (720 tall, (0, 0) top left), if over the game view.
    pub fn mouse_position(&self) -> Option<Vec2> {
        let mut out = AckeeVec2::default();
        // SAFETY: `out` is writable.
        unsafe { (self.api().mouse_position)(self.raw.host, &mut out) }
            .then(|| Vec2::new(out.x, out.y))
    }

    pub fn mouse_down(&self, button: MouseButton) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().mouse_down)(self.raw.host, mouse_raw(button)) }
    }

    pub fn mouse_pressed(&self, button: MouseButton) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().mouse_pressed)(self.raw.host, mouse_raw(button)) }
    }

    /// A number in [0, 1) from the game's seeded generator: the same sequence on every run.
    pub fn random(&mut self) -> f64 {
        // SAFETY: plain engine call.
        unsafe { (self.api().random)(self.raw.host) }
    }

    /// A number in [min, max) from the game's seeded generator.
    pub fn random_range(&mut self, min: f32, max: f32) -> f32 {
        min + (max - min) * self.random() as f32
    }

    /// Screen size in UI units (the height is always 720).
    pub fn ui_screen_size(&self) -> Vec2 {
        let mut out = AckeeVec2::default();
        // SAFETY: `out` is writable.
        unsafe { (self.api().ui_screen_size)(self.raw.host, &mut out) };
        Vec2::new(out.x, out.y)
    }

    /// Draws a filled rectangle this frame.
    pub fn ui_rect(&mut self, rect: Rect, color: Color) {
        let (rect, color) = (rect.raw(), color.raw());
        // SAFETY: both values are readable.
        unsafe { (self.api().ui_rect)(self.raw.host, &rect, &color) };
    }

    /// Draws a line of text this frame; `position` is the top of the line at the aligned edge.
    pub fn ui_text(&mut self, position: Vec2, size: f32, text: &str, color: Color, align: Align) {
        let color = color.raw();
        let align = match align {
            Align::Left => ACKEE_ALIGN_LEFT,
            Align::Center => ACKEE_ALIGN_CENTER,
            Align::Right => ACKEE_ALIGN_RIGHT,
        };
        // SAFETY: `text` is valid for its length and `color` is readable.
        unsafe {
            (self.api().ui_text)(
                self.raw.host,
                position.x,
                position.y,
                size,
                &color,
                align,
                text.as_ptr().cast(),
                text.len(),
            )
        };
    }

    /// Draws an image file (relative to the asset directory) this frame.
    pub fn ui_image(&mut self, rect: Rect, path: &str, color: Color) -> bool {
        let (rect, color) = (rect.raw(), color.raw());
        // SAFETY: `path` is valid for its length; `rect` and `color` are readable.
        unsafe {
            (self.api().ui_image)(
                self.raw.host,
                &rect,
                &color,
                path.as_ptr().cast(),
                path.len(),
            ) == ACKEE_OK
        }
    }

    /// Emits `count` particles from the entity's emitter at the end of the frame.
    pub fn burst_particles(&mut self, entity: Entity, count: u32) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().particles_burst)(self.raw.host, entity.0, count) == ACKEE_OK }
    }

    pub fn set_particles_emitting(&mut self, entity: Entity, emitting: bool) -> bool {
        // SAFETY: plain engine call.
        unsafe {
            (self.api().particles_set_emitting)(self.raw.host, entity.0, emitting) == ACKEE_OK
        }
    }

    /// Plays a skeletal animation clip, cross-fading over `blend_seconds`.
    pub fn play_animation(
        &mut self,
        entity: Entity,
        clip: &str,
        blend_seconds: f32,
        looping: bool,
    ) -> bool {
        // SAFETY: `clip` is valid for its length.
        unsafe {
            (self.api().animation_play)(
                self.raw.host,
                entity.0,
                clip.as_ptr().cast(),
                clip.len(),
                blend_seconds,
                looping,
            ) == ACKEE_OK
        }
    }

    pub fn set_animation_speed(&mut self, entity: Entity, speed: f32) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().animation_set_speed)(self.raw.host, entity.0, speed) == ACKEE_OK }
    }

    /// Seconds into the entity's current clip, if it has an animator.
    pub fn animation_time(&self, entity: Entity) -> Option<f32> {
        // SAFETY: plain engine call.
        let time = unsafe { (self.api().animation_time)(self.raw.host, entity.0) };
        (time >= 0.0).then_some(time)
    }

    /// Plays a named sprite sheet animation.
    pub fn play_sprite(&mut self, entity: Entity, animation: &str) -> bool {
        // SAFETY: `animation` is valid for its length.
        unsafe {
            (self.api().sprite_play)(
                self.raw.host,
                entity.0,
                animation.as_ptr().cast(),
                animation.len(),
            ) == ACKEE_OK
        }
    }

    pub fn set_sprite_frame(&mut self, entity: Entity, frame: u32) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().sprite_set_frame)(self.raw.host, entity.0, frame) == ACKEE_OK }
    }

    pub fn set_sprite_color(&mut self, entity: Entity, color: Color) -> bool {
        let color = color.raw();
        // SAFETY: `color` is readable.
        unsafe { (self.api().sprite_set_color)(self.raw.host, entity.0, &color) == ACKEE_OK }
    }

    pub fn set_sprite_flip(&mut self, entity: Entity, flip_x: bool, flip_y: bool) -> bool {
        // SAFETY: plain engine call.
        unsafe { (self.api().sprite_set_flip)(self.raw.host, entity.0, flip_x, flip_y) == ACKEE_OK }
    }

    /// Times the rest of the scope in the engine's profiler.
    ///
    /// ```ignore
    /// let _scope = ctx.profile("pathfinding");
    /// ```
    pub fn profile(&self, name: &str) -> ProfileScope {
        // SAFETY: `name` is valid for its length.
        unsafe { (self.api().profile_begin)(self.raw.host, name.as_ptr().cast(), name.len()) };
        ProfileScope {
            api: self.raw.api,
            host: self.raw.host,
        }
    }
}

fn mouse_raw(button: MouseButton) -> u32 {
    button.raw()
}

impl MouseButton {
    /// The button as the ABI numbers it (`ACKEE_MOUSE_*`).
    pub fn raw(self) -> u32 {
        match self {
            MouseButton::Left => ACKEE_MOUSE_LEFT,
            MouseButton::Right => ACKEE_MOUSE_RIGHT,
            MouseButton::Middle => ACKEE_MOUSE_MIDDLE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_width_counts_characters() {
        assert!((text_width("héllo", 10.0) - 30.105).abs() < 1e-3);
        assert_eq!(Color::WHITE.a, 1.0);
    }
}
