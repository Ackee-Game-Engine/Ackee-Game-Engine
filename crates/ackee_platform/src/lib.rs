//! Windowing configuration and input state.
//!
//! The window and event loop themselves are driven by `ackee_engine`; this crate
//! turns platform events into an [`Input`] resource that gameplay code reads.

mod actions;
pub mod app_menu;
#[cfg(not(target_arch = "wasm32"))]
#[cfg(target_vendor = "apple")]
#[expect(
    unsafe_code,
    reason = "GameController and Core Haptics are reached by Objective-C messages, which objc2 \
              cannot check (scripts/unsafe-allow.toml)"
)]
mod apple_pads;
mod backend;
pub mod clipboard;
pub mod contexts;
pub mod device;
pub mod display;
pub mod display_link;
mod gamepad;
#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "iCloud's storage is reached by Objective-C messages, which objc2 cannot check \
              (scripts/unsafe-allow.toml)"
)]
pub mod icloud;
pub mod ios_device;
pub mod ios_permissions;
pub mod ios_text;
pub mod onscreen;
#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "UIKit's pasteboard is reached by Objective-C messages, which objc2 cannot \
              check (scripts/unsafe-allow.toml)"
)]
mod pasteboard;
pub mod permissions;
pub mod players;
pub mod power;
pub mod text_input;
pub mod touch;
pub mod window_icon;

use std::collections::HashSet;

use ackee_core::math::Vec2;
pub use actions::{
    AnalogBinding, AxisBinding, Binding, ClockEvent, INPUT_RECORDING_VERSION, InputMap,
    InputRecording, KeyEvent, MouseEvent, MouseInput, PadEvent, PadInput, PlatformEvent,
    PlatformValue, TextEvent, TouchEvent, WheelDirection,
};
#[cfg(not(target_arch = "wasm32"))]
pub use backend::GamepadBackend;
pub use clipboard::Clipboard;
pub use contexts::{
    AxisModifier, ContextAction, ContextAxis, ContextDesc, ContextVector, InputOverrides, Trigger,
    first_pressed_binding, override_file_name, override_key,
};
pub use display::{
    DisplayInfo, DisplayMode, FrameGeneration, LowLatency, MonitorInfo, PendingWindowMode,
    WindowMode,
};
pub use gamepad::{
    AxisDirection, HapticPulse, InputDevice, MAX_PADS, PadAxis, PadButton, PadCapabilities,
    PadFamily, PadMotion, PadSettings, PadState, PadStick, PlatformActions, Rumble, TriggerEffect,
    radial_deadzone, trigger_deadzone,
};
pub use players::{LocalPlayer, LocalPlayers, MAX_LOCAL_PLAYERS, PlayerDevice, PlayerEvent};
pub use text_input::{Composition, KeyboardLayout, TextCapture};
pub use window_icon::WindowIcon;
pub use winit::event::MouseButton;
use winit::event::{ElementState, WindowEvent};
pub use winit::keyboard::KeyCode;
use winit::keyboard::PhysicalKey;

/// How the main window is created.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    /// Wait for the display's refresh when presenting: where the window starts, which a game
    /// changes with `vsync` and `vsync_mode` by name.
    pub vsync: bool,
    /// Frames a second the window is held to, 0 for no limit: where it starts, which a game
    /// changes with `frame_rate_limit` by name. It counts rendered frames, and only the window
    /// acts on it; headless runs and replays store it and run as they would without.
    pub frame_rate_limit: f32,
    pub resizable: bool,
    /// Take an HDR surface where the display offers one. A display that has none gets the
    /// sRGB surface it always had, so this is a preference rather than a requirement.
    pub hdr: bool,
    /// Present a generated frame between every two rendered ones (`[window] frame_generation`,
    /// Phase 22). It takes effect in the window alone, on the Full tier; headless runs,
    /// replays and screenshots store it and draw what they draw without it.
    pub frame_generation: FrameGeneration,
    /// Move the render scale to hold a GPU frame budget (`[window] dynamic_resolution`,
    /// Phase 22); `None` keeps the scale fixed. It takes effect in the window alone, and not in
    /// a run on a fixed time step (a replay); headless runs, replays and screenshots store it
    /// and draw at the fixed scale.
    pub dynamic_resolution: Option<DynamicResolutionConfig>,
    /// Draw each frame on a render thread while the next one is simulated
    /// (`[window] pipelined_rendering`, Phase 23): the frame is on screen a frame later (two
    /// with frame generation) and the main thread no longer waits for the draw. On by default;
    /// it takes effect in the window alone, and headless runs, captures and the editor draw
    /// on the thread that simulates.
    pub pipelined_rendering: bool,
    /// The GPU driver's low latency mode (`[window] low_latency`): NVIDIA Reflex where the
    /// machine has it. Off by default; where the window starts, which a game changes with
    /// `low_latency` by name. It takes effect in the window alone, and not in a run on a fixed
    /// time step (a replay).
    pub low_latency: LowLatency,
    /// How the window covers the screen (`[window] mode`): windowed by default. In the
    /// windowed modes `width` and `height` are its size; borderless fullscreen takes its
    /// monitor's, and exclusive fullscreen starts at the desktop's display mode.
    pub mode: WindowMode,
    /// The monitor it opens on, as a place in the platform's list (`[window] monitor`); `None`
    /// is wherever the platform puts a new window. A monitor that is not there is `None`.
    pub monitor: Option<u32>,
    /// `[render] pipeline` (ADR 0069): `forward` or `deferred`, the project's choice, which a
    /// camera and the `render_pipeline` graphics setting go over. `None` is forward. Every
    /// renderer an app makes takes it, headless and windowed alike.
    pub render_pipeline: Option<String>,
    /// The window's icon where the executable has none of its own (`ackee run`'s player, a
    /// Linux build): what `ackee run` reads from `[package] icon`. On Windows the executable's
    /// icon, which `ackee package` writes, comes first ([`window_icon`]).
    pub icon: Option<WindowIcon>,
}

/// The window's dynamic resolution: the GPU time a frame may take and the render scales
/// (render size over output size) to hold it between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicResolutionConfig {
    /// Milliseconds a frame may take on the GPU.
    pub budget_ms: f32,
    /// The lowest render scale.
    pub min: f32,
    /// The highest render scale, where the window starts.
    pub max: f32,
}

impl Default for DynamicResolutionConfig {
    fn default() -> Self {
        Self {
            budget_ms: 16.6,
            min: 0.5,
            max: 1.0,
        }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "Ackee Engine".into(),
            width: 1280,
            height: 720,
            vsync: true,
            frame_rate_limit: 0.0,
            resizable: true,
            hdr: false,
            frame_generation: FrameGeneration::Off,
            dynamic_resolution: None,
            pipelined_rendering: true,
            low_latency: LowLatency::Off,
            mode: WindowMode::Windowed,
            monitor: None,
            render_pipeline: None,
            icon: None,
        }
    }
}

/// Logical pixels of touchpad scrolling that make one line of [`Input::scroll_delta`]: about
/// what a browser scrolls for one notch of a wheel.
pub const WHEEL_PIXELS_PER_LINE: f32 = 40.0;

/// Keyboard, mouse and gamepad state for the current frame.
#[derive(Debug, Default, Clone)]
pub struct Input {
    keys_down: HashSet<KeyCode>,
    keys_pressed: HashSet<KeyCode>,
    keys_released: HashSet<KeyCode>,
    buttons_down: HashSet<MouseButton>,
    buttons_pressed: HashSet<MouseButton>,
    buttons_released: HashSet<MouseButton>,
    cursor_position: Option<Vec2>,
    cursor_delta: Vec2,
    /// Raw device motion this frame, which keeps coming when the cursor cannot move.
    mouse_motion: Vec2,
    scroll_delta: Vec2,
    window_size: Option<Vec2>,
    /// Physical pixels per logical pixel, for turning a touchpad's pixel scrolling into lines.
    /// Zero until the window says, which reads as 1.
    scale_factor: f32,
    /// Gamepads (`gamepad.rs`).
    pads: gamepad::Pads,
    /// Text typed this frame, from key presses and the IME, without control characters.
    text: String,
    /// What the IME is composing and has not committed (Phase 70d): held from frame to frame
    /// until the IME changes it, commits it or is turned off.
    composition: Option<Composition>,
    /// Fingers on a touchscreen and their gestures (Phase 100A14).
    touches: touch::Touches,
    /// The game's on-screen controls, and what they hold as a pad would.
    touch_controls: Option<onscreen::TouchControls>,
    touch_pad: onscreen::TouchPad,
}

impl Input {
    /// The fingers on the screen and this frame's gestures.
    pub fn touches(&self) -> &touch::Touches {
        &self.touches
    }

    /// Moves the touch clock on by the frame's time (the engine's, so a replay sees the same
    /// gestures), reporting a long press that has come due. The engine calls it once a frame,
    /// before gameplay runs.
    pub fn advance_touch(&mut self, seconds: f64) {
        self.touches.advance(seconds);
        if let Some(controls) = &mut self.touch_controls {
            controls.update(&self.touches, &mut self.touch_pad);
        }
    }

    /// One finger's event: what the window reports, or what a replay plays back. Positions are
    /// physical pixels.
    pub fn touch_event(
        &mut self,
        id: u64,
        phase: touch::TouchPhase,
        position: Vec2,
        pressure: Option<f32>,
    ) {
        if phase == touch::TouchPhase::Started {
            self.pads.last_device = InputDevice::Touch;
        }
        self.touches.handle(id, phase, position, pressure);
    }

    /// Puts the game's on-screen controls in force (`None` takes them away); the input map's
    /// pad bindings read what they hold from the next frame.
    pub fn set_touch_controls(&mut self, controls: Option<onscreen::TouchControls>) {
        self.touch_controls = controls;
        if self.touch_controls.is_none() {
            self.touch_pad = onscreen::TouchPad::default();
        }
    }

    /// Places the on-screen controls an input map declared on a window `window` pixels across
    /// and down, inside `safe_area` (insets in pixels), at `pixels_per_unit` pixels a UI unit
    /// ([`onscreen::TouchControls::lay_out`]).
    pub fn lay_out_touch_controls(
        &mut self,
        window: Vec2,
        safe_area: [f32; 4],
        pixels_per_unit: f32,
    ) {
        if let Some(controls) = &mut self.touch_controls {
            controls.lay_out(window, safe_area, pixels_per_unit);
        }
    }

    /// The on-screen controls in force, to draw them.
    pub fn touch_controls(&self) -> Option<&onscreen::TouchControls> {
        self.touch_controls.as_ref()
    }

    /// The controls, to change what the player chose of them (Phase 100A15).
    pub fn touch_controls_mut(&mut self) -> Option<&mut onscreen::TouchControls> {
        self.touch_controls.as_mut()
    }

    /// What the on-screen controls hold, as a pad would.
    pub fn touch_pad(&self) -> &onscreen::TouchPad {
        &self.touch_pad
    }

    /// Is the key currently held?
    pub fn key_down(&self, key: KeyCode) -> bool {
        self.keys_down.contains(&key)
    }

    /// Was the key pressed this frame?
    pub fn key_pressed(&self, key: KeyCode) -> bool {
        self.keys_pressed.contains(&key)
    }

    /// Was the key released this frame?
    pub fn key_released(&self, key: KeyCode) -> bool {
        self.keys_released.contains(&key)
    }

    pub fn mouse_down(&self, button: MouseButton) -> bool {
        self.buttons_down.contains(&button)
    }

    pub fn mouse_pressed(&self, button: MouseButton) -> bool {
        self.buttons_pressed.contains(&button)
    }

    pub fn mouse_released(&self, button: MouseButton) -> bool {
        self.buttons_released.contains(&button)
    }

    /// Cursor position in physical pixels, or `None` if outside the window.
    pub fn cursor_position(&self) -> Option<Vec2> {
        self.cursor_position
    }

    /// Cursor movement since last frame, in physical pixels.
    pub fn cursor_delta(&self) -> Vec2 {
        self.cursor_delta
    }

    /// Raw mouse motion this frame, in device counts. Unlike [`Input::cursor_delta`] it does
    /// not stop when a captured cursor reaches the edge of the window.
    pub fn mouse_motion(&self) -> Vec2 {
        self.mouse_motion
    }

    /// Feeds raw device motion (`DeviceEvent::MouseMotion`).
    pub fn add_mouse_motion(&mut self, delta: Vec2) {
        self.mouse_motion += delta;
        self.mouse_moved();
    }

    /// The mouse wheel since last frame, in lines (notches): `y` positive for the wheel turned
    /// away from the player (up), `x` positive for right, where a wheel or a touchpad has it.
    /// A touchpad's pixel-precise scrolling comes in fractions of a line, at
    /// [`WHEEL_PIXELS_PER_LINE`] logical pixels a line.
    pub fn scroll_delta(&self) -> Vec2 {
        self.scroll_delta
    }

    /// Adds wheel movement, in lines (the window, a replay or a test).
    pub fn add_scroll(&mut self, lines: Vec2) {
        if !lines.is_finite() || lines == Vec2::ZERO {
            return;
        }
        self.scroll_delta += lines;
        self.keyboard_mouse_used();
    }

    /// Tells the input the window's scale factor, which pixel scrolling is divided by.
    pub fn set_scale_factor(&mut self, scale_factor: f32) {
        self.scale_factor = scale_factor;
        self.touches.set_scale_factor(scale_factor);
    }

    /// Mouse buttons pressed this frame, in a stable order.
    pub fn pressed_buttons(&self) -> Vec<MouseButton> {
        let mut buttons: Vec<_> = self.buttons_pressed.iter().copied().collect();
        buttons.sort_by_key(|b| format!("{b:?}"));
        buttons
    }

    /// Mouse buttons released this frame, in a stable order.
    pub fn released_buttons(&self) -> Vec<MouseButton> {
        let mut buttons: Vec<_> = self.buttons_released.iter().copied().collect();
        buttons.sort_by_key(|b| format!("{b:?}"));
        buttons
    }

    /// Keys pressed this frame, in a stable order.
    pub fn pressed_keys(&self) -> Vec<KeyCode> {
        let mut keys: Vec<_> = self.keys_pressed.iter().copied().collect();
        keys.sort_by_key(|k| format!("{k:?}"));
        keys
    }

    /// Keys released this frame, in a stable order.
    pub fn released_keys(&self) -> Vec<KeyCode> {
        let mut keys: Vec<_> = self.keys_released.iter().copied().collect();
        keys.sort_by_key(|k| format!("{k:?}"));
        keys
    }

    /// The text the player typed this frame, from the keyboard and the IME (ABI 1.22): what a
    /// text field adds. Control characters are not text (Backspace and Enter are keys).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What the IME is composing and has not committed, with its caret (Phase 70d): what a
    /// text field draws in place. `None` while nothing is being composed.
    pub fn composition(&self) -> Option<&Composition> {
        self.composition.as_ref()
    }

    /// Sets what the IME is composing (the window, a replay or a test); empty text is none.
    pub fn set_composition(&mut self, composition: Option<Composition>) {
        self.composition = composition.filter(|c| !c.text.is_empty());
    }

    /// Adds typed text (the window, a replay or a test), leaving out control characters.
    pub fn add_text(&mut self, text: &str) {
        let before = self.text.len();
        self.text
            .extend(text.chars().filter(|character| !character.is_control()));
        if self.text.len() != before {
            self.keyboard_mouse_used();
        }
    }

    /// Records a key press or release (also used by tests and input replays).
    pub fn set_key(&mut self, key: KeyCode, down: bool) {
        if down {
            if self.keys_down.insert(key) {
                self.keys_pressed.insert(key);
                self.keyboard_mouse_used();
            }
        } else if self.keys_down.remove(&key) {
            self.keys_released.insert(key);
        }
    }

    pub fn set_mouse_button(&mut self, button: MouseButton, down: bool) {
        if down {
            if self.buttons_down.insert(button) {
                self.buttons_pressed.insert(button);
                self.keyboard_mouse_used();
            }
        } else if self.buttons_down.remove(&button) {
            self.buttons_released.insert(button);
        }
    }

    /// Updates state from a window event.
    /// Size in pixels of the area the cursor position is measured in, if known.
    pub fn window_size(&self) -> Option<Vec2> {
        self.window_size
    }

    pub fn set_window_size(&mut self, size: Vec2) {
        self.window_size = Some(size);
    }

    /// Overrides the cursor position (for example relative to an editor viewport).
    pub fn set_cursor_position(&mut self, position: Option<Vec2>) {
        self.cursor_position = position;
    }

    pub fn handle_window_event(&mut self, event: &WindowEvent) {
        match event {
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    self.set_key(code, event.state == ElementState::Pressed);
                }
                if event.state == ElementState::Pressed
                    && let Some(text) = &event.text
                {
                    self.add_text(text);
                }
            }
            // What an IME composed, once the player commits it; while it composes, what it has
            // so far and its caret, for a text field to draw in place (Phase 70d).
            WindowEvent::Ime(winit::event::Ime::Commit(text)) => {
                self.set_composition(None);
                self.add_text(text);
            }
            WindowEvent::Ime(winit::event::Ime::Preedit(text, cursor)) => {
                self.set_composition(Some(Composition {
                    text: text.clone(),
                    cursor: *cursor,
                }));
            }
            WindowEvent::Ime(winit::event::Ime::Disabled) => self.set_composition(None),
            WindowEvent::MouseInput { state, button, .. } => {
                self.set_mouse_button(*button, *state == ElementState::Pressed);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position = Vec2::new(position.x as f32, position.y as f32);
                if let Some(previous) = self.cursor_position {
                    self.cursor_delta += position - previous;
                }
                self.cursor_position = Some(position);
            }
            WindowEvent::CursorLeft { .. } => self.cursor_position = None,
            WindowEvent::Touch(touch) => {
                let pressure = touch.force.map(|force| force.normalized() as f32);
                self.touch_event(
                    touch.id,
                    touch.phase.into(),
                    Vec2::new(touch.location.x as f32, touch.location.y as f32),
                    pressure,
                );
            }
            WindowEvent::Resized(size) => {
                self.window_size = Some(Vec2::new(size.width as f32, size.height as f32));
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => Vec2::new(*x, *y),
                    winit::event::MouseScrollDelta::PixelDelta(p) => {
                        let scale = if self.scale_factor > 0.0 {
                            self.scale_factor
                        } else {
                            1.0
                        };
                        Vec2::new(p.x as f32, p.y as f32) / (scale * WHEEL_PIXELS_PER_LINE)
                    }
                };
                self.add_scroll(lines);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = *scale_factor as f32;
            }
            WindowEvent::Focused(false) => {
                // Keys released while unfocused never arrive; release everything.
                for key in std::mem::take(&mut self.keys_down) {
                    self.keys_released.insert(key);
                }
                for button in std::mem::take(&mut self.buttons_down) {
                    self.buttons_released.insert(button);
                }
                // A pad is not the window's, but a game in the background should not be
                // played by it either; the backend ignores pads until focus comes back.
                self.release_pads();
                // A finger on the screen of a window in the background is no longer ours.
                self.touches.cancel_all();
            }
            _ => {}
        }
    }

    /// Clears per-frame state. Call once at the end of every frame.
    pub fn end_frame(&mut self) {
        self.keys_pressed.clear();
        self.keys_released.clear();
        self.buttons_pressed.clear();
        self.buttons_released.clear();
        self.cursor_delta = Vec2::ZERO;
        self.mouse_motion = Vec2::ZERO;
        self.scroll_delta = Vec2::ZERO;
        self.text.clear();
        self.touches.end_frame();
        self.touch_pad.end_frame();
        self.end_pad_frame();
    }

    /// Takes the keyboard from everything that reads input after the caller this frame: the
    /// keys held, pressed and released, and the text typed (the engine's console while it is
    /// open, Phase 85c). A key still held reads as up until it is pressed again.
    pub fn take_keyboard(&mut self) {
        self.keys_down.clear();
        self.keys_pressed.clear();
        self.keys_released.clear();
        self.text.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressed_and_released_last_one_frame() {
        let mut input = Input::default();
        input.set_key(KeyCode::Space, true);
        assert!(input.key_down(KeyCode::Space) && input.key_pressed(KeyCode::Space));
        input.end_frame();
        input.set_key(KeyCode::Space, true); // key repeat
        assert!(input.key_down(KeyCode::Space) && !input.key_pressed(KeyCode::Space));
        input.set_key(KeyCode::Space, false);
        assert!(!input.key_down(KeyCode::Space) && input.key_released(KeyCode::Space));
        input.end_frame();
        assert!(!input.key_released(KeyCode::Space));
    }

    #[test]
    fn losing_focus_releases_everything() {
        let mut input = Input::default();
        input.set_key(KeyCode::KeyW, true);
        input.set_mouse_button(MouseButton::Left, true);
        input.handle_window_event(&WindowEvent::Focused(false));
        assert!(!input.key_down(KeyCode::KeyW) && input.key_released(KeyCode::KeyW));
        assert!(!input.mouse_down(MouseButton::Left) && input.mouse_released(MouseButton::Left));
    }
}
