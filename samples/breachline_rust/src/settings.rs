//! What the options menu changes: key bindings, the mouse, graphics, difficulty and volume.
//!
//! Settings outlive any one game, so they are not part of a save. They are kept in a slot of
//! their own, `settings`, which is only ever looked into with `save_peek` and never loaded: a
//! save file is the one thing gameplay can write, and its globals are the part that can be read
//! back without loading it.

use ackee::prelude::*;

pub const SETTINGS_SLOT: &str = "settings";
/// Raised when what a saved number means changes; an older file is left unread.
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

/// Every key a binding can name, in an order that must never change: a binding is saved as
/// its place in this list.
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

/// One key or mouse button, or nothing. Saved as a number: 0 is unbound, 1 to 51 a key, 101
/// to 103 a mouse button.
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

    fn valid(self) -> bool {
        self.0 == 0 || (1..=KEYS.len() as u32).contains(&self.0) || (101..=103).contains(&self.0)
    }

    pub fn name(self) -> &'static str {
        match self.0 {
            0 => "-",
            code @ 1..=51 => KEYS[code as usize - 1].1,
            code @ 101..=103 => MOUSE[code as usize - 101].1,
            _ => "?",
        }
    }

    pub fn down(self, ctx: &Context<'_>) -> bool {
        match self.0 {
            code @ 1..=51 => ctx.key_down(KEYS[code as usize - 1].0),
            code @ 101..=103 => ctx.mouse_down(MOUSE[code as usize - 101].0),
            _ => false,
        }
    }

    pub fn pressed(self, ctx: &Context<'_>) -> bool {
        match self.0 {
            code @ 1..=51 => ctx.key_pressed(KEYS[code as usize - 1].0),
            code @ 101..=103 => ctx.mouse_pressed(MOUSE[code as usize - 101].0),
            _ => false,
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
pub const AA_NAMES: [&str; 3] = ["Off", "FXAA", "TAA"];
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
    pub anti_aliasing: usize,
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
            bloom: 2,
            brightness: 1.0,
            render_target: 0,
            window_size: 0,
            difficulty: 1,
            volume: 0.8,
            base_exposure: 1.0,
            refused: Vec::new(),
        }
    }
}

impl Settings {
    pub fn down(&self, ctx: &Context<'_>, action: Action) -> bool {
        self.bindings[action as usize].iter().any(|b| b.down(ctx))
    }

    pub fn pressed(&self, ctx: &Context<'_>, action: Action) -> bool {
        self.bindings[action as usize]
            .iter()
            .any(|b| b.pressed(ctx))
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
        self.anti_aliasing = aa;
        self.bloom = bloom;
    }

    /// Reads the settings slot, or keeps the defaults where there is none. Called on begin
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
            ..Self::default()
        };
        let peek = |ctx: &Context<'_>, name: &str| ctx.save_peek(SETTINGS_SLOT, name);
        if !ctx.save_exists(SETTINGS_SLOT)
            || peek(ctx, "opt_version").unwrap_or(0.0) < SETTINGS_VERSION
        {
            return settings;
        }
        let number = |ctx: &Context<'_>, name: &str| peek(ctx, name).unwrap_or(0.0);
        let index = |ctx: &Context<'_>, name: &str, count: usize| {
            (number(ctx, name).max(0.0) as usize).min(count - 1)
        };
        for action in 0..ACTION_COUNT {
            for column in 0..2 {
                let binding = Binding(number(ctx, &format!("opt_bind_{action}_{column}")) as u32);
                if binding.valid() {
                    settings.bindings[action][column] = binding;
                }
            }
        }
        settings.sensitivity = (number(ctx, "opt_sensitivity") as f32).clamp(0.2, 3.0);
        settings.invert_y = number(ctx, "opt_invert_y") > 0.5;
        settings.preset = index(ctx, "opt_preset", PRESET_NAMES.len());
        settings.dynamic_gi = number(ctx, "opt_gi") > 0.5;
        settings.reflections = index(ctx, "opt_reflections", REFLECTION_NAMES.len());
        settings.reflection_detail =
            index(ctx, "opt_reflection_detail", REFLECTION_DETAIL_NAMES.len());
        settings.ambient_occlusion = number(ctx, "opt_ao") > 0.5;
        settings.anti_aliasing = index(ctx, "opt_aa", AA_NAMES.len());
        settings.bloom = index(ctx, "opt_bloom", BLOOM_LEVELS.len());
        settings.brightness = (number(ctx, "opt_brightness") as f32).clamp(0.5, 2.0);
        settings.render_target = index(ctx, "opt_render_target", RENDER_TARGETS.len());
        settings.window_size = index(ctx, "opt_window_size", WINDOW_SIZES.len());
        settings.difficulty = index(ctx, "opt_difficulty", 3);
        settings.volume = (number(ctx, "opt_volume") as f32).clamp(0.0, 1.0);
        settings
    }

    /// Writes the settings slot. The save holds the whole scene as every save does, but only
    /// these globals are ever read back out of it.
    pub fn save(&self, ctx: &mut Context<'_>) {
        ctx.set_global("opt_version", SETTINGS_VERSION);
        for action in 0..ACTION_COUNT {
            for column in 0..2 {
                let code = f64::from(self.bindings[action][column].0);
                ctx.set_global(&format!("opt_bind_{action}_{column}"), code);
            }
        }
        let flag = |on: bool| if on { 1.0 } else { 0.0 };
        ctx.set_global("opt_sensitivity", f64::from(self.sensitivity));
        ctx.set_global("opt_invert_y", flag(self.invert_y));
        ctx.set_global("opt_preset", self.preset as f64);
        ctx.set_global("opt_gi", flag(self.dynamic_gi));
        ctx.set_global("opt_reflections", self.reflections as f64);
        ctx.set_global("opt_reflection_detail", self.reflection_detail as f64);
        ctx.set_global("opt_ao", flag(self.ambient_occlusion));
        ctx.set_global("opt_aa", self.anti_aliasing as f64);
        ctx.set_global("opt_bloom", self.bloom as f64);
        ctx.set_global("opt_brightness", f64::from(self.brightness));
        ctx.set_global("opt_render_target", self.render_target as f64);
        ctx.set_global("opt_window_size", self.window_size as f64);
        ctx.set_global("opt_difficulty", self.difficulty as f64);
        ctx.set_global("opt_volume", f64::from(self.volume));
        ctx.save_game(SETTINGS_SLOT);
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
        self.apply_render_target(ctx);
    }

    /// The render scale that makes the scene the height the player asked for.
    pub fn apply_render_target(&self, ctx: &mut Context<'_>) {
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
