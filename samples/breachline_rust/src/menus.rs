//! The screens that are not the game: the main menu, pause, options, save slots, and the two
//! ways a run ends. Every widget on them answers to the mouse and to the keyboard.

use ackee::prelude::*;

use crate::hud::clock_text;
use crate::layout::SECTORS;
use crate::settings::{
    AA_NAMES, ACTION_COUNT, ACTION_NAMES, BLOOM_LEVELS, Binding, PRESET_CUSTOM, PRESET_NAMES,
    RENDER_TARGETS, Settings, WINDOW_SIZES,
};
use crate::tuning::DIFFICULTY_NAMES;
use crate::ui::{ACCENT, DIM, GOOD, ROW, TEXT, Ui, WARN};
use crate::{CHECKPOINT, Game, SLOTS, Screen};

const BUTTON_WIDTH: f32 = 380.0;
const BUTTON_HEIGHT: f32 = 46.0;
const BUTTON_GAP: f32 = 10.0;
const TABS: [&str; 3] = ["CONTROLS", "GRAPHICS", "GAME"];

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn step_index(index: usize, step: i32, count: usize) -> usize {
    (index as i32 + step).rem_euclid(count as i32) as usize
}

/// A column of buttons down the middle of the screen. Returns the one used.
fn column(
    ui: &mut Ui,
    ctx: &mut Context<'_>,
    centre: f32,
    top: f32,
    items: &[(&str, bool)],
) -> Option<usize> {
    let mut used = None;
    for (index, (label, enabled)) in items.iter().enumerate() {
        let rect = Rect::new(
            centre - BUTTON_WIDTH / 2.0,
            top + index as f32 * (BUTTON_HEIGHT + BUTTON_GAP),
            BUTTON_WIDTH,
            BUTTON_HEIGHT,
        );
        if ui.button(ctx, rect, label, *enabled) {
            used = Some(index);
        }
    }
    used
}

impl Game {
    pub(crate) fn run_menu(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let screen = ctx.ui_screen_size();
        let (w, h) = (screen.x, screen.y);
        let mut back = self.ui.begin(ctx, self.binding.is_some());
        self.toast_timer = (self.toast_timer - dt).max(0.0);

        // Escape backs out of binding a key before it backs out of the screen.
        if self.binding.is_some() && back {
            self.binding = None;
            back = false;
        }

        // The ship stays on screen behind every menu, dimmed.
        let dim = if self.screen == Screen::Main {
            0.5
        } else {
            0.68
        };
        ctx.ui_rect(Rect::new(0.0, 0.0, w, h), Color::rgba(0.0, 0.01, 0.02, dim));

        match self.screen {
            Screen::Main => self.main_menu(ctx, w, h),
            Screen::Pause => self.pause_menu(ctx, w, back),
            Screen::Options => self.options_menu(ctx, w, back),
            Screen::Slots => self.slots_menu(ctx, w, back),
            Screen::Dead => self.end_screen(ctx, w, false),
            Screen::Won => self.end_screen(ctx, w, true),
            Screen::Play => {}
        }

        if self.toast_timer > 0.0 && self.screen != Screen::Play {
            let alpha = self.toast_timer.min(1.0);
            let colour = Color::rgba(GOOD.r, GOOD.g, GOOD.b, alpha);
            ctx.ui_text(
                Vec2::new(w / 2.0, h - 40.0),
                18.0,
                &self.toast,
                colour,
                Align::Center,
            );
        }
    }

    fn open_options(&mut self, ctx: &mut Context<'_>) {
        self.came_from = self.screen;
        self.options_tab = 0;
        self.open_menu(ctx, Screen::Options);
    }

    fn open_slots(&mut self, ctx: &mut Context<'_>, saving: bool) {
        self.came_from = self.screen;
        self.saving = saving;
        self.open_menu(ctx, Screen::Slots);
    }

    /// What a slot holds, for its row in the list: `None` if it is empty.
    fn slot_summary(&self, ctx: &Context<'_>, slot: &str) -> Option<String> {
        if !ctx.save_exists(slot) || ctx.save_peek(slot, "saved").unwrap_or(0.0) < 0.5 {
            return None;
        }
        let peek = |name: &str| ctx.save_peek(slot, name).unwrap_or(0.0);
        let sector = (peek("sector") as usize).min(SECTORS.len() - 1);
        Some(format!(
            "{}  -  {}  -  {:06}",
            SECTORS[sector].name,
            clock_text(peek("time") as f32),
            peek("score") as u32
        ))
    }

    // ----- Main ------------------------------------------------------------------------------

    fn main_menu(&mut self, ctx: &mut Context<'_>, w: f32, h: f32) {
        let centre = w / 2.0;
        ctx.ui_text(
            Vec2::new(centre, 96.0),
            84.0,
            "BREACHLINE",
            TEXT,
            Align::Center,
        );
        ctx.ui_rect(Rect::new(centre - 250.0, 190.0, 500.0, 2.0), ACCENT);
        ctx.ui_text(
            Vec2::new(centre, 202.0),
            17.0,
            "HALCYON DRIFT  //  BOARDING ACTION",
            ACCENT,
            Align::Center,
        );

        let latest = self.latest_slot(ctx);
        let items = [
            ("CONTINUE", latest.is_some()),
            ("NEW GAME", true),
            ("LOAD GAME", latest.is_some()),
            ("OPTIONS", true),
            ("QUIT TO DESKTOP", true),
        ];
        let used = column(&mut self.ui, ctx, centre, 290.0, &items);
        let summary = latest.and_then(|slot| self.slot_summary(ctx, slot));
        let note = summary.map_or_else(
            || "No saved game yet".to_string(),
            |text| format!("Continue:  {text}"),
        );
        ctx.ui_text(Vec2::new(centre, 258.0), 15.0, &note, DIM, Align::Center);
        ctx.ui_text(
            Vec2::new(centre, h - 34.0),
            14.0,
            "Mouse, or arrow keys and Enter",
            DIM,
            Align::Center,
        );

        match used {
            Some(0) => {
                if let Some(slot) = latest {
                    ctx.load_game(slot);
                }
            }
            Some(1) => self.new_game(ctx),
            Some(2) => self.open_slots(ctx, false),
            Some(3) => self.open_options(ctx),
            Some(4) => ctx.quit(),
            _ => {}
        }
    }

    // ----- Pause -----------------------------------------------------------------------------

    fn pause_menu(&mut self, ctx: &mut Context<'_>, w: f32, back: bool) {
        let centre = w / 2.0;
        Ui::panel(ctx, Rect::new(centre - 250.0, 110.0, 500.0, 500.0));
        Ui::heading(ctx, centre, 134.0, "PAUSED");
        let where_ = format!(
            "Sector {}  {}  -  {}",
            self.sector + 1,
            SECTORS[self.sector].name,
            clock_text(self.time)
        );
        ctx.ui_text(Vec2::new(centre, 176.0), 15.0, &where_, DIM, Align::Center);

        let can_load = self.latest_slot(ctx).is_some();
        let items = [
            ("CONTINUE", true),
            ("SAVE GAME", true),
            ("LOAD GAME", can_load),
            ("OPTIONS", true),
            ("RETURN TO MAIN MENU", true),
            ("CLOSE TO DESKTOP", true),
        ];
        let used = column(&mut self.ui, ctx, centre, 216.0, &items);
        if back {
            self.resume(ctx);
            return;
        }
        match used {
            Some(0) => self.resume(ctx),
            Some(1) => self.open_slots(ctx, true),
            Some(2) => self.open_slots(ctx, false),
            Some(3) => self.open_options(ctx),
            Some(4) => self.to_main_menu(ctx),
            Some(5) => ctx.quit(),
            _ => {}
        }
    }

    // ----- Save and load ---------------------------------------------------------------------

    fn slots_menu(&mut self, ctx: &mut Context<'_>, w: f32, back: bool) {
        let centre = w / 2.0;
        let width = 640.0;
        Ui::panel(
            ctx,
            Rect::new(centre - width / 2.0 - 30.0, 110.0, width + 60.0, 470.0),
        );
        Ui::heading(
            ctx,
            centre,
            134.0,
            if self.saving {
                "SAVE GAME"
            } else {
                "LOAD GAME"
            },
        );
        let hint = if self.saving {
            "Choose a slot. Saving over one replaces it."
        } else {
            "The checkpoint is written each time you open a sector door."
        };
        ctx.ui_text(Vec2::new(centre, 176.0), 15.0, hint, DIM, Align::Center);

        // The checkpoint is the game's to write, so it is only in the list to load from.
        let rows = if self.saving { 3 } else { 4 };
        let mut chosen = None;
        for (index, slot) in SLOTS.iter().enumerate().take(rows) {
            let summary = self.slot_summary(ctx, slot);
            let name = if index == CHECKPOINT {
                "CHECKPOINT".to_string()
            } else {
                format!("SLOT {}", index + 1)
            };
            let label = format!("{name:<11} {}", summary.as_deref().unwrap_or("- empty -"));
            let rect = Rect::new(
                centre - width / 2.0,
                216.0 + index as f32 * 58.0,
                width,
                48.0,
            );
            if self
                .ui
                .button(ctx, rect, &label, self.saving || summary.is_some())
            {
                chosen = Some(*slot);
            }
        }
        let back_rect = Rect::new(
            centre - 110.0,
            216.0 + rows as f32 * 58.0 + 14.0,
            220.0,
            44.0,
        );
        let leave = self.ui.button(ctx, back_rect, "BACK", true) || back;

        if let Some(slot) = chosen {
            if self.saving {
                self.save_to(ctx, slot);
                self.say("Game saved");
                let from = self.came_from;
                self.open_menu(ctx, from);
            } else {
                // The load replaces the scene, this component with it: nothing more to do here.
                ctx.load_game(slot);
            }
        } else if leave {
            let from = self.came_from;
            self.open_menu(ctx, from);
        }
    }

    // ----- How a run ends --------------------------------------------------------------------

    fn end_screen(&mut self, ctx: &mut Context<'_>, w: f32, won: bool) {
        let centre = w / 2.0;
        Ui::panel(ctx, Rect::new(centre - 300.0, 90.0, 600.0, 540.0));
        let (title, colour, line) = if won {
            (
                "EXTRACTION COMPLETE",
                GOOD,
                "The Warden is dead and the Halcyon Drift is dark.",
            )
        } else {
            ("SIGNAL LOST", WARN, "The ship keeps what it kills.")
        };
        ctx.ui_text(Vec2::new(centre, 116.0), 38.0, title, colour, Align::Center);
        ctx.ui_text(Vec2::new(centre, 166.0), 15.0, line, DIM, Align::Center);

        let accuracy = if self.shots > 0 {
            self.hits as f32 / self.shots as f32 * 100.0
        } else {
            0.0
        };
        let stats = [
            ("Score", format!("{:06}", self.score)),
            (
                "Sector reached",
                format!("{} of {}", self.sector + 1, SECTORS.len()),
            ),
            ("Time", clock_text(self.time)),
            ("Machines destroyed", format!("{}", self.kills)),
            ("Accuracy", format!("{accuracy:.0}%")),
            (
                "Difficulty",
                DIFFICULTY_NAMES[self.settings.difficulty].to_string(),
            ),
        ];
        for (index, (name, value)) in stats.iter().enumerate() {
            let y = 206.0 + index as f32 * 28.0;
            ctx.ui_text(Vec2::new(centre - 200.0, y), 17.0, name, DIM, Align::Left);
            ctx.ui_text(
                Vec2::new(centre + 200.0, y),
                17.0,
                value,
                TEXT,
                Align::Right,
            );
        }

        let latest = self.latest_slot(ctx);
        if won {
            let items = [
                ("NEW GAME", true),
                ("MAIN MENU", true),
                ("CLOSE TO DESKTOP", true),
            ];
            match column(&mut self.ui, ctx, centre, 400.0, &items) {
                Some(0) => self.new_game(ctx),
                Some(1) => self.to_main_menu(ctx),
                Some(2) => ctx.quit(),
                _ => {}
            }
        } else {
            let items = [
                ("LOAD LAST SAVE", latest.is_some()),
                ("RESTART FROM THE AIRLOCK", true),
                ("MAIN MENU", true),
                ("CLOSE TO DESKTOP", true),
            ];
            match column(&mut self.ui, ctx, centre, 390.0, &items) {
                Some(0) => {
                    if let Some(slot) = latest {
                        ctx.load_game(slot);
                    }
                }
                Some(1) => self.new_game(ctx),
                Some(2) => self.to_main_menu(ctx),
                Some(3) => ctx.quit(),
                _ => {}
            }
        }
    }

    // ----- Options ---------------------------------------------------------------------------

    fn options_menu(&mut self, ctx: &mut Context<'_>, w: f32, back: bool) {
        let centre = w / 2.0;
        let width = 760.0;
        let left = centre - width / 2.0;
        Ui::panel(ctx, Rect::new(left - 24.0, 28.0, width + 48.0, 684.0));
        Ui::heading(ctx, centre, 40.0, "OPTIONS");

        let tab_width = width / TABS.len() as f32;
        for (index, name) in TABS.iter().enumerate() {
            let rect = Rect::new(left + index as f32 * tab_width, 86.0, tab_width - 6.0, 34.0);
            if self.ui.button(ctx, rect, name, true) {
                self.options_tab = index;
                self.binding = None;
            }
            if index == self.options_tab {
                ctx.ui_rect(
                    Rect::new(rect.x, rect.y + rect.height, rect.width, 3.0),
                    ACCENT,
                );
            }
        }

        let before = self.settings.clone();
        match self.options_tab {
            0 => self.controls_tab(ctx, left, width),
            1 => self.graphics_tab(ctx, left, width),
            _ => self.game_tab(ctx, left, width),
        }

        let reset = self.ui.button(
            ctx,
            Rect::new(left, 664.0, 250.0, 38.0),
            "RESET THIS TAB",
            true,
        );
        let leave = self.ui.button(
            ctx,
            Rect::new(left + width - 250.0, 664.0, 250.0, 38.0),
            "BACK",
            true,
        );
        if reset {
            let defaults = Settings::default();
            match self.options_tab {
                0 => {
                    self.settings.reset_bindings();
                    self.settings.sensitivity = defaults.sensitivity;
                    self.settings.invert_y = defaults.invert_y;
                }
                1 => {
                    self.settings.apply_preset(defaults.preset);
                    self.settings.brightness = defaults.brightness;
                    self.settings.render_target = defaults.render_target;
                }
                _ => {
                    self.settings.difficulty = defaults.difficulty;
                    self.settings.volume = defaults.volume;
                }
            }
        }

        if self.settings != before {
            self.settings_dirty = true;
            self.settings.apply_graphics(ctx);
            if self.settings.window_size != before.window_size {
                self.settings.apply_window_size(ctx);
            }
        }
        if leave || back {
            if self.settings_dirty {
                self.settings.save(ctx);
                self.settings_dirty = false;
            }
            let from = self.came_from;
            self.open_menu(ctx, from);
        }
    }

    fn controls_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        let top = 134.0;
        let (name_width, cell_width) = (width - 2.0 * 190.0, 184.0);
        ctx.ui_text(
            Vec2::new(left + 12.0, top),
            13.0,
            "ACTION",
            DIM,
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(left + name_width + cell_width / 2.0, top),
            13.0,
            "PRIMARY",
            DIM,
            Align::Center,
        );
        ctx.ui_text(
            Vec2::new(left + name_width + 190.0 + cell_width / 2.0, top),
            13.0,
            "SECONDARY",
            DIM,
            Align::Center,
        );

        // A key that arrives while a cell is waiting goes to that cell. Backspace clears it.
        if let Some((action, column)) = self.binding
            && let Some(pressed) = Binding::just_pressed(ctx)
        {
            let binding = if pressed.name() == "Backspace" {
                Binding::NONE
            } else {
                pressed
            };
            self.settings.bind(action, column, binding);
            self.binding = None;
            self.ui.clicked = true;
        }

        let row_height = 27.0;
        for action in 0..ACTION_COUNT {
            let y = top + 20.0 + action as f32 * (row_height + 2.0);
            ctx.ui_rect(
                Rect::new(left, y, name_width - 6.0, row_height),
                Color::rgba(0.1, 0.13, 0.16, 0.5),
            );
            ctx.ui_text(
                Vec2::new(left + 12.0, y + 5.0),
                16.0,
                ACTION_NAMES[action],
                TEXT,
                Align::Left,
            );
            for column in 0..2 {
                let rect = Rect::new(
                    left + name_width + column as f32 * 190.0,
                    y,
                    cell_width,
                    row_height,
                );
                let waiting = self.binding == Some((action, column));
                let label = if waiting {
                    "press a key..."
                } else {
                    self.settings.bindings[action][column].name()
                };
                if self.ui.button(ctx, rect, label, true) {
                    self.binding = Some((action, column));
                }
                if waiting {
                    ctx.ui_rect(
                        Rect::new(rect.x, rect.y + rect.height - 2.0, rect.width, 2.0),
                        WARN,
                    );
                }
            }
        }
        let y = top + 20.0 + ACTION_COUNT as f32 * (row_height + 2.0) + 6.0;
        let hint = if self.binding.is_some() {
            "Press a key or a mouse button.  Backspace clears it.  Esc cancels."
        } else {
            "Click a binding to change it. A key already in use moves to the new action.  Esc always pauses."
        };
        ctx.ui_text(
            Vec2::new(left + width / 2.0, y),
            13.0,
            hint,
            if self.binding.is_some() { WARN } else { DIM },
            Align::Center,
        );

        let sensitivity = self.settings.sensitivity;
        let text = format!("{sensitivity:.2}");
        let rect = Rect::new(left, y + 22.0, width, 32.0);
        if let Some(value) = self.ui.slider(
            ctx,
            rect,
            "Mouse sensitivity",
            (sensitivity - 0.2) / 2.8,
            &text,
        ) {
            self.settings.sensitivity = 0.2 + value * 2.8;
        }
        let rect = Rect::new(left, y + 58.0, width, 32.0);
        if self.ui.cycle(
            ctx,
            rect,
            "Invert mouse Y",
            on_off(self.settings.invert_y),
            true,
        ) != 0
        {
            self.settings.invert_y = !self.settings.invert_y;
        }
    }

    fn graphics_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        let mut y = 138.0;
        let row = |y: &mut f32| {
            let rect = Rect::new(left, *y, width, ROW - 2.0);
            *y += ROW + 4.0;
            rect
        };
        let refused = |settings: &Settings, name: &str| settings.refused.contains(&name);
        let switch = |on: bool, refused: bool| -> String {
            if refused {
                "Not supported by this GPU".into()
            } else {
                on_off(on).into()
            }
        };

        let step = self.ui.cycle(
            ctx,
            row(&mut y),
            "Quality preset",
            PRESET_NAMES[self.settings.preset],
            true,
        );
        if step != 0 {
            // Custom is where changing a single setting lands; stepping passes over it.
            let next = step_index(
                self.settings.preset.min(PRESET_CUSTOM - 1),
                step,
                PRESET_CUSTOM,
            );
            self.settings.apply_preset(next);
        }

        let (window_width, window_height) = ctx.resolution();
        let (wanted_width, wanted_height) = WINDOW_SIZES[self.settings.window_size];
        let window_text = if wanted_width == 0 {
            format!("Current ({window_width} x {window_height})")
        } else {
            format!("{wanted_width} x {wanted_height}")
        };
        let step = self
            .ui
            .cycle(ctx, row(&mut y), "Window size", &window_text, true);
        if step != 0 {
            self.settings.window_size =
                step_index(self.settings.window_size, step, WINDOW_SIZES.len());
        }

        let target = RENDER_TARGETS[self.settings.render_target];
        let target_text = if target == 0 {
            "Native".to_string()
        } else {
            format!("{target}p")
        };
        let step = self
            .ui
            .cycle(ctx, row(&mut y), "Render resolution", &target_text, true);
        if step != 0 {
            self.settings.render_target =
                step_index(self.settings.render_target, step, RENDER_TARGETS.len());
        }
        let scale = ctx.graphics("render_scale").max(0.01);
        let rendered = (
            (window_width as f32 * scale).round() as u32,
            (window_height as f32 * scale).round() as u32,
        );
        let note = format!(
            "Renders at {} x {}, shown at {window_width} x {window_height} ({:.0}%). Menus and HUD stay sharp.",
            rendered.0,
            rendered.1,
            scale * 100.0,
        );
        ctx.ui_text(
            Vec2::new(left + 14.0, y - 2.0),
            13.0,
            &note,
            DIM,
            Align::Left,
        );
        let fps = format!("{:.0} fps", self.fps);
        ctx.ui_text(
            Vec2::new(left + width - 12.0, y - 2.0),
            13.0,
            &fps,
            ACCENT,
            Align::Right,
        );
        y += 22.0;

        let mut custom = false;
        let gi = switch(
            self.settings.dynamic_gi,
            refused(&self.settings, "dynamic_gi"),
        );
        if self
            .ui
            .cycle(ctx, row(&mut y), "Global illumination", &gi, true)
            != 0
        {
            self.settings.dynamic_gi = !self.settings.dynamic_gi;
            custom = true;
        }
        let reflections = switch(
            self.settings.reflections,
            refused(&self.settings, "reflections"),
        );
        if self
            .ui
            .cycle(ctx, row(&mut y), "Reflections", &reflections, true)
            != 0
        {
            self.settings.reflections = !self.settings.reflections;
            custom = true;
        }
        let traced = switch(
            self.settings.ray_tracing,
            refused(&self.settings, "ray_traced_reflections"),
        );
        if self.ui.cycle(
            ctx,
            row(&mut y),
            "Ray-traced reflections",
            &traced,
            self.settings.reflections,
        ) != 0
        {
            self.settings.ray_tracing = !self.settings.ray_tracing;
            custom = true;
        }
        let occlusion = on_off(self.settings.ambient_occlusion);
        if self
            .ui
            .cycle(ctx, row(&mut y), "Ambient occlusion", occlusion, true)
            != 0
        {
            self.settings.ambient_occlusion = !self.settings.ambient_occlusion;
            custom = true;
        }
        let step = self.ui.cycle(
            ctx,
            row(&mut y),
            "Anti-aliasing",
            AA_NAMES[self.settings.anti_aliasing],
            true,
        );
        if step != 0 {
            self.settings.anti_aliasing =
                step_index(self.settings.anti_aliasing, step, AA_NAMES.len());
            custom = true;
        }
        let step = self.ui.cycle(
            ctx,
            row(&mut y),
            "Bloom",
            BLOOM_LEVELS[self.settings.bloom].1,
            true,
        );
        if step != 0 {
            self.settings.bloom = step_index(self.settings.bloom, step, BLOOM_LEVELS.len());
            custom = true;
        }
        if custom {
            self.settings.preset = PRESET_CUSTOM;
        }

        let brightness = self.settings.brightness;
        let text = format!("{:.0}%", brightness * 100.0);
        if let Some(value) = self.ui.slider(
            ctx,
            row(&mut y),
            "Brightness",
            (brightness - 0.5) / 1.5,
            &text,
        ) {
            self.settings.brightness = 0.5 + value * 1.5;
        }
    }

    fn game_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        let rect = Rect::new(left, 138.0, width, ROW - 2.0);
        let step = self.ui.cycle(
            ctx,
            rect,
            "Difficulty",
            DIFFICULTY_NAMES[self.settings.difficulty],
            true,
        );
        if step != 0 {
            self.settings.difficulty =
                step_index(self.settings.difficulty, step, DIFFICULTY_NAMES.len());
        }
        let notes = [
            "The machines hit for about half. For seeing the ship.",
            "As the ship was built to be boarded.",
            "The machines hit for half as much again. Use the barrels.",
        ];
        ctx.ui_text(
            Vec2::new(left + 14.0, 178.0),
            13.0,
            notes[self.settings.difficulty],
            DIM,
            Align::Left,
        );

        let volume = self.settings.volume;
        let text = format!("{:.0}%", volume * 100.0);
        let rect = Rect::new(left, 210.0, width, ROW - 2.0);
        if let Some(value) = self.ui.slider(ctx, rect, "Volume", volume, &text) {
            self.settings.volume = value;
        }
        ctx.ui_text(
            Vec2::new(left + 14.0, 262.0),
            13.0,
            "Options are kept between games, apart from any save.",
            DIM,
            Align::Left,
        );
    }
}
