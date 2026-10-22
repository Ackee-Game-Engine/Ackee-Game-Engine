//! What the options menu changes: key bindings, the mouse, graphics, difficulty and volume.
//!
//! Settings outlive any one game, so they are not part of a save. They are the engine's player
//! settings (`Context::setting`): numbers it keeps beside the saves, reads before the first
//! frame, and writes back at the end of any frame that changed one.
//!
//! The key bindings are the engine's own: the actions are in the input context `on_foot`
//! (`input.ron`), gameplay asks the engine whether they are down, and the controls menu reads
//! and sets each action's bindings with ABI 1.49's `input_bindings` calls. The engine keeps the
//! player's bindings beside the settings (`bindings.ron`) and records them with a replay.

use ackee::InputBinding;
use ackee::prelude::*;

/// Raised when what a stored number means changes; older ones are left unread.
const SETTINGS_VERSION: f64 = 2.0;

/// Things the player does, in the order the controls menu lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Action {
    Forward,
    Back,
    Left,
    Right,
    Jump,
    Sprint,
    Fire,
    Reload,
    Interact,
    Flashlight,
    Weapon1,
    Weapon2,
    Weapon3,
    NextWeapon,
}

pub const ACTION_COUNT: usize = 14;

/// The input context Breachline's actions are in (`input.ron`): on foot, active from the start.
pub const CONTEXT: &str = "on_foot";

/// The actions' names in the input map, in the order of [`Action`].
pub const ACTION_IDS: [&str; ACTION_COUNT] = [
    "forward",
    "back",
    "left",
    "right",
    "jump",
    "sprint",
    "fire",
    "reload",
    "interact",
    "flashlight",
    "weapon_1",
    "weapon_2",
    "weapon_3",
    "next_weapon",
];

pub const ACTION_NAMES: [&str; ACTION_COUNT] = [
    "Move forward",
    "Move back",
    "Strafe left",
    "Strafe right",
    "Jump",
    "Sprint",
    "Fire",
    "Reload",
    "Interact",
    "Flashlight",
    "Pulse carbine",
    "Scattergun",
    "Rail lance",
    "Next weapon",
];

/// Every key the controls menu can bind, in the order the menu numbers them.
const KEYS: [(Key, &str); 51] = [
    (Key::A, "A"),
    (Key::B, "B"),
    (Key::C, "C"),
    (Key::D, "D"),
    (Key::E, "E"),
    (Key::F, "F"),
    (Key::G, "G"),
    (Key::H, "H"),
    (Key::I, "I"),
    (Key::J, "J"),
    (Key::K, "K"),
    (Key::L, "L"),
    (Key::M, "M"),
    (Key::N, "N"),
    (Key::O, "O"),
    (Key::P, "P"),
    (Key::Q, "Q"),
    (Key::R, "R"),
    (Key::S, "S"),
    (Key::T, "T"),
    (Key::U, "U"),
    (Key::V, "V"),
    (Key::W, "W"),
    (Key::X, "X"),
    (Key::Y, "Y"),
    (Key::Z, "Z"),
    (Key::Digit0, "0"),
    (Key::Digit1, "1"),
    (Key::Digit2, "2"),
    (Key::Digit3, "3"),
    (Key::Digit4, "4"),
    (Key::Digit5, "5"),
    (Key::Digit6, "6"),
    (Key::Digit7, "7"),
    (Key::Digit8, "8"),
    (Key::Digit9, "9"),
    (Key::Space, "Space"),
    (Key::Enter, "Enter"),
    (Key::Escape, "Esc"),
    (Key::Tab, "Tab"),
    (Key::Backspace, "Backspace"),
    (Key::Left, "Left"),
    (Key::Right, "Right"),
    (Key::Up, "Up"),
    (Key::Down, "Down"),
    (Key::ShiftLeft, "L Shift"),
    (Key::ShiftRight, "R Shift"),
    (Key::ControlLeft, "L Ctrl"),
    (Key::ControlRight, "R Ctrl"),
    (Key::AltLeft, "L Alt"),
    (Key::AltRight, "R Alt"),
];

const MOUSE: [(MouseButton, &str); 3] = [
    (MouseButton::Left, "Mouse 1"),
    (MouseButton::Right, "Mouse 2"),
    (MouseButton::Middle, "Mouse 3"),
];

/// One key or mouse button, or nothing, as the controls menu shows a cell: 0 is unbound, 1 to
/// 51 a key, 101 to 103 a mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Binding(pub u32);

impl Binding {
    pub const NONE: Self = Self(0);

    const fn key(key: Key) -> Self {
        let mut index = 0;
        while index < KEYS.len() {
            if KEYS[index].0 as u32 == key as u32 {
                return Self(index as u32 + 1);
            }
            index += 1;
        }
        Self::NONE
    }

    const fn mouse(index: u32) -> Self {
        Self(101 + index)
    }

    pub fn name(self) -> &'static str {
        match self.0 {
            0 => "-",
            code @ 1..=51 => KEYS[code as usize - 1].1,
            code @ 101..=103 => MOUSE[code as usize - 101].1,
            _ => "?",
        }
    }

    /// The engine's binding for this key or button; `None` for nothing.
    pub fn to_input(self) -> Option<InputBinding> {
        match self.0 {
            code @ 1..=51 => Some(InputBinding::Key(KEYS[code as usize - 1].0)),
            code @ 101..=103 => Some(InputBinding::Mouse(MOUSE[code as usize - 101].0)),
            _ => None,
        }
    }

    /// The cell an engine binding fills; `None` for one the controls menu does not show (a
    /// pad's, the wheel's, a key it has no name for).
    pub fn from_input(binding: &InputBinding) -> Option<Self> {
        match binding {
            InputBinding::Key(key) => KEYS
                .iter()
                .position(|(k, _)| k == key)
                .map(|i| Self(i as u32 + 1)),
            InputBinding::Mouse(button) => MOUSE
                .iter()
                .position(|(b, _)| b == button)
                .map(|i| Self(101 + i as u32)),
            _ => None,
        }
    }

    /// Whatever key or button went down this frame, for the controls menu to bind. Escape is
    /// left out: it is how a player backs out of binding, and it always pauses.
    pub fn just_pressed(ctx: &Context<'_>) -> Option<Self> {
        for (index, (key, _)) in KEYS.iter().enumerate() {
            if *key != Key::Escape && ctx.key_pressed(*key) {
                return Some(Self(index as u32 + 1));
            }
        }
        (0..3)
            .find(|index| ctx.mouse_pressed(MOUSE[*index as usize].0))
            .map(Self::mouse)
    }
}

/// What `input.ron` binds, as the controls menu shows it: what Reset puts back.
const fn default_bindings() -> [[Binding; 2]; ACTION_COUNT] {
    [
        [Binding::key(Key::W), Binding::NONE],
        [Binding::key(Key::S), Binding::NONE],
        [Binding::key(Key::A), Binding::NONE],
        [Binding::key(Key::D), Binding::NONE],
        [Binding::key(Key::Space), Binding::NONE],
        [Binding::key(Key::ShiftLeft), Binding::NONE],
        [Binding::mouse(0), Binding::key(Key::ControlLeft)],
        [Binding::key(Key::R), Binding::NONE],
        [Binding::key(Key::E), Binding::NONE],
        [Binding::key(Key::F), Binding::NONE],
        [Binding::key(Key::Digit1), Binding::NONE],
        [Binding::key(Key::Digit2), Binding::NONE],
        [Binding::key(Key::Digit3), Binding::NONE],
        [Binding::key(Key::Q), Binding::mouse(2)],
    ]
}

/// Heights a player can ask the scene to be rendered at. 0 is the window's own.
pub const RENDER_TARGETS: [u32; 7] = [0, 540, 720, 900, 1080, 1440, 2160];
/// Window sizes on offer. The first leaves the window as it is.
pub const WINDOW_SIZES: [(u32, u32); 5] =
    [(0, 0), (1280, 720), (1600, 900), (1920, 1080), (2560, 1440)];
pub const PRESET_NAMES: [&str; 5] = ["Low", "Medium", "High", "Ultra", "Custom"];
pub const PRESET_CUSTOM: usize = 4;
/// Anti-aliasing, as the engine numbers it by name: the first three smooth edges at the render
/// resolution, and the last two are upscalers that draw below the window's size and reconstruct
/// it (Phase 22). Saved as its place here, so the first three mean what they always have.
pub const AA_NAMES: [&str; 5] = ["Off", "FXAA", "TAA", "AMD FSR", "NVIDIA DLSS"];
/// The first upscaler in [`AA_NAMES`]: AMD's FSR, which runs on every GPU.
pub const AA_FSR: usize = 3;
/// NVIDIA's DLSS, where the GPU and its libraries are there.
pub const AA_DLSS: usize = 4;
/// How far below the window an upscaler draws, as the engine numbers `upscaler_quality`: at
/// the window's size (DLAA, or FSR's native anti-aliasing), then 1.5, 1.7, 2 and 3 times below.
pub const QUALITY_NAMES: [&str; 5] = [
    "Native",
    "Quality",
    "Balanced",
    "Performance",
    "Ultra Performance",
];
/// The render scale each quality asks for, to say what it means beside its name.
pub const QUALITY_SCALES: [f32; 5] = [1.0, 1.0 / 1.5, 1.0 / 1.7, 0.5, 1.0 / 3.0];
/// FidelityFX's own default, which is the engine's too.
pub const DEFAULT_SHARPNESS: f32 = 0.8;
/// The frame rates dynamic resolution can hold, with the GPU time a frame may take for each:
/// the engine's `dynamic_resolution_budget`, in milliseconds.
pub const DYNAMIC_TARGETS: [(u32, f32); 3] = [(60, 16.6), (90, 11.1), (120, 8.3)];
/// Reflections: 0 off, 1 marched across the screen, 2 traced against the scene itself.
pub const REFLECTION_NAMES: [&str; 3] = ["Off", "Screen space", "Ray traced"];
pub const REFLECTION_TRACED: usize = 2;
/// A reflection ray for every four pixels, or for every one.
pub const REFLECTION_DETAIL_NAMES: [&str; 2] = ["Half", "Full"];
pub const BLOOM_LEVELS: [(f32, &str); 3] = [(0.0, "Off"), (0.15, "Subtle"), (0.3, "Full")];

#[derive(Debug, Clone)]
pub struct Settings {
    pub bindings: [[Binding; 2]; ACTION_COUNT],
    pub sensitivity: f32,
    pub invert_y: bool,
    pub preset: usize,
    pub dynamic_gi: bool,
    /// Index into [`REFLECTION_NAMES`] and [`REFLECTION_DETAIL_NAMES`].
    pub reflections: usize,
    pub reflection_detail: usize,
    pub ambient_occlusion: bool,
    /// Index into [`AA_NAMES`].
    pub anti_aliasing: usize,
    /// Index into [`QUALITY_NAMES`]. While an upscaler draws it sets the render resolution, and
    /// `render_target` waits for the upscaler to be turned off.
    pub upscaler_quality: usize,
    /// How much the upscaler sharpens, 0 to 1.
    pub sharpness: f32,
    /// Whether DLSS denoises traced reflections itself, where it can.
    pub ray_reconstruction: bool,
    /// Whether the window presents a generated frame between every two drawn ones.
    pub frame_generation: bool,
    /// Whether the window moves the render resolution to hold a frame rate.
    pub dynamic_resolution: bool,
    /// Index into [`DYNAMIC_TARGETS`]: the frame rate it holds.
    pub dynamic_target: usize,
    pub bloom: usize,
    /// Exposure, as a multiple of what the level was lit for.
    pub brightness: f32,
    /// Index into [`RENDER_TARGETS`] and [`WINDOW_SIZES`].
    pub render_target: usize,
    pub window_size: usize,
    pub difficulty: usize,
    pub volume: f32,
    /// The exposure the level asks for, which `brightness` multiplies. Not saved.
    pub base_exposure: f32,
    /// Settings the GPU refused, so the menu can say so instead of pretending.
    pub refused: Vec<&'static str>,
    /// The render resolution is to be asked for again next frame. Not saved.
    ///
    /// A render scale by name goes to whichever mode the renderer is in when it is set, and
    /// turning an upscaler off only reaches the renderer with the next frame's settings: asked
    /// for in the same frame, the render resolution would land on the upscaler that is on its
    /// way out and be lost. So it is asked for once now and once more after.
    pub render_target_due: bool,
}

/// Two sets of settings are equal if the player chose the same things: what the GPU refused
/// is not a choice, and is left out.
impl PartialEq for Settings {
    fn eq(&self, other: &Self) -> bool {
        let choices = |s: &Self| {
            (
                s.bindings,
                (s.sensitivity, s.invert_y, s.preset, s.dynamic_gi),
                (s.reflections, s.reflection_detail, s.ambient_occlusion),
                (s.anti_aliasing, s.bloom, s.brightness, s.render_target),
                (s.window_size, s.difficulty, s.volume),
                (
                    s.upscaler_quality,
                    s.sharpness,
                    s.ray_reconstruction,
                    s.frame_generation,
                ),
                (s.dynamic_resolution, s.dynamic_target),
            )
        };
        choices(self) == choices(other)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bindings: default_bindings(),
            sensitivity: 1.0,
            invert_y: false,
            preset: 2,
            dynamic_gi: true,
            reflections: REFLECTION_TRACED,
            reflection_detail: 0,
            ambient_occlusion: true,
            anti_aliasing: 2,
            upscaler_quality: 1,
            sharpness: DEFAULT_SHARPNESS,
            ray_reconstruction: true,
            frame_generation: false,
            dynamic_resolution: false,
            dynamic_target: 0,
            bloom: 2,
            brightness: 1.0,
            render_target: 0,
            window_size: 0,
            difficulty: 1,
            volume: 0.8,
            base_exposure: 1.0,
            refused: Vec::new(),
            render_target_due: false,
        }
    }
}

impl Settings {
    /// Whether an action's keys or buttons are down, as the engine's input context says.
    pub fn down(&self, ctx: &Context<'_>, action: Action) -> bool {
        ctx.action_down(ACTION_IDS[action as usize])
    }

    /// Whether one of an action's keys or buttons went down this frame.
    pub fn pressed(&self, ctx: &Context<'_>, action: Action) -> bool {
        ctx.action_pressed(ACTION_IDS[action as usize])
    }

    /// The first two keys or mouse buttons each action has in the engine's input context --
    /// the player's own, or `input.ron`'s -- as the controls menu and the HUD's prompts show
    /// them.
    pub fn engine_bindings(ctx: &Context<'_>) -> [[Binding; 2]; ACTION_COUNT] {
        if !ctx.has_input_bindings() {
            return default_bindings();
        }
        let mut out = [[Binding::NONE; 2]; ACTION_COUNT];
        for (action, id) in ACTION_IDS.iter().enumerate() {
            let shown = ctx.input_bindings(CONTEXT, id);
            for (column, cell) in shown
                .iter()
                .filter_map(Binding::from_input)
                .take(2)
                .enumerate()
            {
                out[action][column] = cell;
            }
        }
        out
    }

    /// Gives the engine's input context the keys the menu shows, for each action whose keys
    /// changed (the engine saves them for the next run); what the menu does not show, a pad's
    /// buttons, stays bound.
    pub fn apply_bindings(&self, ctx: &mut Context<'_>) {
        for (action, id) in ACTION_IDS.iter().enumerate() {
            let now = ctx.input_bindings(CONTEXT, id);
            let shown: Vec<Binding> = now.iter().filter_map(Binding::from_input).take(2).collect();
            let wanted: Vec<Binding> = self.bindings[action]
                .iter()
                .copied()
                .filter(|b| *b != Binding::NONE)
                .collect();
            if shown == wanted {
                continue;
            }
            let mut bindings: Vec<InputBinding> =
                wanted.iter().filter_map(|b| b.to_input()).collect();
            bindings.extend(
                now.iter()
                    .filter(|b| Binding::from_input(b).is_none())
                    .copied(),
            );
            ctx.set_input_bindings(CONTEXT, id, &bindings);
        }
    }

    /// The name of the first thing bound to an action, for prompts on the HUD.
    pub fn key_name(&self, action: Action) -> &'static str {
        let [first, second] = self.bindings[action as usize];
        if first == Binding::NONE {
            second.name()
        } else {
            first.name()
        }
    }

    /// Binds a cell, taking the key away from whatever had it: one key, one action.
    pub fn bind(&mut self, action: usize, column: usize, binding: Binding) {
        if binding != Binding::NONE {
            for cell in self.bindings.iter_mut().flatten() {
                if *cell == binding {
                    *cell = Binding::NONE;
                }
            }
        }
        self.bindings[action][column] = binding;
    }

    pub fn reset_bindings(&mut self) {
        self.bindings = default_bindings();
    }

    pub fn apply_preset(&mut self, preset: usize) {
        self.preset = preset;
        let (gi, reflections, detail, ao, aa, bloom) = match preset {
            0 => (false, 0, 0, false, 1, 0),
            1 => (false, 1, 0, true, 2, 1),
            2 => (true, REFLECTION_TRACED, 0, true, 2, 2),
            3 => (true, REFLECTION_TRACED, 1, true, 2, 2),
            _ => return,
        };
        self.dynamic_gi = gi;
        self.reflections = reflections;
        self.reflection_detail = detail;
        self.ambient_occlusion = ao;
        // An upscaler is a choice about the frame rate that the presets leave alone: they
        // choose how edges are smoothed only while nothing is upscaling.
        if !self.upscales() {
            self.anti_aliasing = aa;
        }
        self.bloom = bloom;
    }

    /// Whether an upscaler (FSR or DLSS) is chosen.
    pub fn upscales(&self) -> bool {
        self.anti_aliasing >= AA_FSR
    }

    /// Reads the player settings, or keeps the defaults where there are none. Called on begin
    /// play, which is also what follows a loaded save: a load brings back the save's own
    /// rendering settings, and the player's go back on top.
    pub fn load(ctx: &mut Context<'_>) -> Self {
        let mut settings = Self {
            // The level says what it was lit for. Asking the renderer instead would read back
            // an exposure this option had already multiplied.
            base_exposure: match ctx.global("base_exposure") as f32 {
                value if value > 0.0 => value,
                _ => 1.0,
            },
            // The bindings are the engine's, whatever the stored settings say.
            bindings: Self::engine_bindings(ctx),
            ..Self::default()
        };
        if ctx.setting("opt_version").unwrap_or(0.0) < SETTINGS_VERSION {
            return settings;
        }
        let number = |ctx: &Context<'_>, name: &str| ctx.setting(name).unwrap_or(0.0);
        let index = |ctx: &Context<'_>, name: &str, count: usize| {
            (number(ctx, name).max(0.0) as usize).min(count - 1)
        };
        settings.sensitivity = (number(ctx, "opt_sensitivity") as f32).clamp(0.2, 3.0);
        settings.invert_y = number(ctx, "opt_invert_y") > 0.5;
        settings.preset = index(ctx, "opt_preset", PRESET_NAMES.len());
        settings.dynamic_gi = number(ctx, "opt_gi") > 0.5;
        settings.reflections = index(ctx, "opt_reflections", REFLECTION_NAMES.len());
        settings.reflection_detail =
            index(ctx, "opt_reflection_detail", REFLECTION_DETAIL_NAMES.len());
        settings.ambient_occlusion = number(ctx, "opt_ao") > 0.5;
        settings.anti_aliasing = index(ctx, "opt_aa", AA_NAMES.len());
        // The upscaler's settings came after version 2, and are read with their defaults where
        // a file from before them has none.
        let or = |ctx: &Context<'_>, name: &str, default: f64| ctx.setting(name).unwrap_or(default);
        settings.upscaler_quality =
            (or(ctx, "opt_upscaler_quality", 1.0).max(0.0) as usize).min(QUALITY_NAMES.len() - 1);
        settings.sharpness =
            (or(ctx, "opt_sharpness", f64::from(DEFAULT_SHARPNESS)) as f32).clamp(0.0, 1.0);
        settings.ray_reconstruction = or(ctx, "opt_ray_reconstruction", 1.0) > 0.5;
        // Until the player has chosen, whatever the project's `[window] frame_generation` set.
        let generating = f64::from(ctx.graphics("frame_generation"));
        settings.frame_generation = or(ctx, "opt_frame_generation", generating) > 0.5;
        // Dynamic resolution likewise: the project's `[window] dynamic_resolution` until the
        // player chooses, with the target nearest the project's budget.
        let dynamic = f64::from(ctx.graphics("dynamic_resolution"));
        settings.dynamic_resolution = or(ctx, "opt_dynamic_resolution", dynamic) > 0.5;
        let target = Self::nearest_target(ctx.graphics("dynamic_resolution_budget")) as f64;
        settings.dynamic_target = (or(ctx, "opt_dynamic_resolution_target", target).max(0.0)
            as usize)
            .min(DYNAMIC_TARGETS.len() - 1);
        settings.bloom = index(ctx, "opt_bloom", BLOOM_LEVELS.len());
        settings.brightness = (number(ctx, "opt_brightness") as f32).clamp(0.5, 2.0);
        settings.render_target = index(ctx, "opt_render_target", RENDER_TARGETS.len());
        settings.window_size = index(ctx, "opt_window_size", WINDOW_SIZES.len());
        settings.difficulty = index(ctx, "opt_difficulty", 3);
        settings.volume = (number(ctx, "opt_volume") as f32).clamp(0.0, 1.0);
        settings
    }

    /// Stores the settings, and gives the engine the bindings. The engine writes them out at
    /// the end of the frame, and only if one of them is not what it already had.
    pub fn save(&self, ctx: &mut Context<'_>) {
        ctx.set_setting("opt_version", SETTINGS_VERSION);
        self.apply_bindings(ctx);
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        ctx.set_setting("opt_sensitivity", f64::from(self.sensitivity));
        ctx.set_setting("opt_invert_y", flag(self.invert_y));
        ctx.set_setting("opt_preset", self.preset as f64);
        ctx.set_setting("opt_gi", flag(self.dynamic_gi));
        ctx.set_setting("opt_reflections", self.reflections as f64);
        ctx.set_setting("opt_reflection_detail", self.reflection_detail as f64);
        ctx.set_setting("opt_ao", flag(self.ambient_occlusion));
        ctx.set_setting("opt_aa", self.anti_aliasing as f64);
        ctx.set_setting("opt_upscaler_quality", self.upscaler_quality as f64);
        ctx.set_setting("opt_sharpness", f64::from(self.sharpness));
        ctx.set_setting("opt_ray_reconstruction", flag(self.ray_reconstruction));
        ctx.set_setting("opt_frame_generation", flag(self.frame_generation));
        ctx.set_setting("opt_dynamic_resolution", flag(self.dynamic_resolution));
        ctx.set_setting("opt_dynamic_resolution_target", self.dynamic_target as f64);
        ctx.set_setting("opt_bloom", self.bloom as f64);
        ctx.set_setting("opt_brightness", f64::from(self.brightness));
        ctx.set_setting("opt_render_target", self.render_target as f64);
        ctx.set_setting("opt_window_size", self.window_size as f64);
        ctx.set_setting("opt_difficulty", self.difficulty as f64);
        ctx.set_setting("opt_volume", f64::from(self.volume));
    }

    /// Hands the graphics settings to the engine, and notes what it refused. They take hold in
    /// the frame they are handed over in, in a menu or in the middle of a fight alike.
    pub fn apply_graphics(&mut self, ctx: &mut Context<'_>) {
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        self.refused.clear();
        let reflections = self.reflections > 0;
        let traced = self.reflections == REFLECTION_TRACED;
        let wanted = [
            ("dynamic_gi", flag(self.dynamic_gi), self.dynamic_gi),
            ("reflections", flag(reflections), reflections),
            ("ray_traced_reflections", flag(traced), traced),
            (
                "reflection_resolution",
                self.reflection_detail as f32,
                reflections,
            ),
            (
                "ambient_occlusion",
                flag(self.ambient_occlusion),
                self.ambient_occlusion,
            ),
            ("anti_aliasing", self.anti_aliasing as f32, true),
            ("bloom", BLOOM_LEVELS[self.bloom].0, true),
            ("exposure", self.base_exposure * self.brightness, true),
        ];
        for (name, value, asked) in wanted {
            // Turning something off that the GPU cannot do anyway is not a refusal.
            if !ctx.set_graphics(name, value) && asked {
                self.refused.push(name);
            }
        }
        // An upscaler's own settings are only handed over with one, so a player who never
        // chooses one leaves the scene's as they are.
        if self.upscales() {
            ctx.set_graphics("upscaler_quality", self.upscaler_quality as f32);
            ctx.set_graphics("sharpness", self.sharpness);
            ctx.set_graphics("ray_reconstruction", flag(self.ray_reconstruction));
        }
        self.apply_frame_generation(ctx);
        self.apply_dynamic_resolution(ctx);
        // With an upscaler its quality is the render resolution, and a scale by name would
        // override it; without one, the resolution the player asked for comes back.
        if !self.upscales() {
            self.apply_render_target(ctx);
            self.render_target_due = true;
        }
    }

    // ----- Frame generation ------------------------------------------------------------------
    //
    // Only the windowed player generates frames, and only on a GPU that can. Where
    // `frame_generation_available` reads 0 -- a headless run, a WebGL2-class GPU, or an engine
    // from before Phase 22, which reads 0 for any name it does not know -- the option is not
    // offered and nothing is written, so the project's `[window] frame_generation` stands.

    /// Whether this machine and window can present generated frames.
    pub fn frame_generation_available(ctx: &Context<'_>) -> bool {
        ctx.graphics("frame_generation_available") > 0.5
    }

    fn apply_frame_generation(&self, ctx: &mut Context<'_>) {
        if Self::frame_generation_available(ctx) {
            let on = if self.frame_generation { 1.0 } else { 0.0 };
            ctx.set_graphics("frame_generation", on);
        }
    }

    // ----- Dynamic resolution ----------------------------------------------------------------
    //
    // The engine moves the render scale to hold a GPU frame budget only in a window, and not
    // while it replays a recording; everywhere else it keeps the setting and draws at the
    // fixed scale. No name says "this is a window" on its own, so the option is offered where
    // frame generation is, which reads 1 for a window on the Full tier: the only place
    // Breachline's upscalers draw. Elsewhere nothing is written and the project's
    // `[window] dynamic_resolution` stands.

    /// Whether the option is offered: a window, on the Full tier.
    pub fn dynamic_resolution_offered(ctx: &Context<'_>) -> bool {
        Self::frame_generation_available(ctx)
    }

    /// The place in [`DYNAMIC_TARGETS`] whose budget is nearest `budget_ms`.
    fn nearest_target(budget_ms: f32) -> usize {
        DYNAMIC_TARGETS
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (a.1 - budget_ms).abs().total_cmp(&(b.1 - budget_ms).abs()))
            .map_or(0, |(index, _)| index)
    }

    /// Turns dynamic resolution on with the chosen frame rate's budget, or off. The bounds are
    /// the project's; an upscaler keeps the top one at its own size or below.
    fn apply_dynamic_resolution(&self, ctx: &mut Context<'_>) {
        if !Self::dynamic_resolution_offered(ctx) {
            return;
        }
        if self.dynamic_resolution {
            let (_, budget_ms) = DYNAMIC_TARGETS[self.dynamic_target];
            ctx.set_graphics("dynamic_resolution_budget", budget_ms);
        }
        let on = if self.dynamic_resolution { 1.0 } else { 0.0 };
        ctx.set_graphics("dynamic_resolution", on);
    }

    /// The render scale that makes the scene the height the player asked for. Nothing while an
    /// upscaler draws: its quality says how far below the window it draws.
    pub fn apply_render_target(&self, ctx: &mut Context<'_>) {
        if self.upscales() {
            return;
        }
        let target = RENDER_TARGETS[self.render_target];
        let (_, window_height) = ctx.resolution();
        let scale = if target == 0 || window_height == 0 {
            1.0
        } else {
            (target as f32 / window_height as f32).clamp(0.25, 2.0)
        };
        ctx.set_graphics("render_scale", scale);
    }

    pub fn apply_window_size(&self, ctx: &mut Context<'_>) {
        let (width, height) = WINDOW_SIZES[self.window_size];
        if width > 0 {
            ctx.set_resolution(width, height);
        }
    }

    pub fn damage_scale(&self) -> f32 {
        crate::tuning::DIFFICULTY_DAMAGE[self.difficulty]
    }
}
