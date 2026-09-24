//! The screens that are not the game: the main menu, the mission list, the briefing a mission
//! opens with, pause, options, save slots, and the two ways a mission ends. Every widget on
//! them answers to the mouse and to the keyboard.

use ackee::prelude::*;

use crate::campaign::mission_label;
use crate::hud::clock_text;
use crate::layout::LEVELS;
use crate::settings::{
    AA_DLSS, AA_FSR, AA_NAMES, ACTION_COUNT, ACTION_NAMES, BLOOM_LEVELS, Binding,
    DEFAULT_SHARPNESS, DYNAMIC_TARGETS, FOV_RANGE, PRESET_CUSTOM, PRESET_NAMES, QUALITY_NAMES,
    QUALITY_SCALES, REFLECTION_DETAIL_NAMES, REFLECTION_NAMES, RENDER_TARGETS, Settings,
    WINDOW_SIZES,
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
            Screen::Missions => self.missions_menu(ctx, w, back),
            Screen::Briefing => self.briefing_screen(ctx, w),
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
                // Clear of the options screen's buttons, which sit where other menus have none.
                Vec2::new(
                    w / 2.0,
                    if self.screen == Screen::Options {
                        612.0
                    } else {
                        h - 40.0
                    },
                ),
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
        // Editing starts from what is in force.
        self.pending = self.settings.clone();
        self.open_menu(ctx, Screen::Options);
    }

    fn open_slots(&mut self, ctx: &mut Context<'_>, saving: bool) {
        self.came_from = self.screen;
        self.saving = saving;
        self.open_menu(ctx, Screen::Slots);
    }

    /// What a slot holds, for its row in the list: `None` if it is empty. A save embeds its
    /// scene, so which mission it is comes out of the same globals as everything else.
    fn slot_summary(&self, ctx: &Context<'_>, slot: &str) -> Option<String> {
        if !Self::save_usable(ctx, slot) {
            return None;
        }
        let peek = |name: &str| ctx.save_peek(slot, name).unwrap_or(0.0);
        let level = (peek("level") as usize).min(LEVELS.len() - 1);
        let sectors = LEVELS[level].sectors;
        let sector = (peek("sector") as usize).min(sectors.len() - 1);
        Some(format!(
            "{} {}  -  {}  -  {}  -  {:06}",
            mission_label(level),
            LEVELS[level].name,
            sectors[sector].name,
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
            ("MISSIONS", true),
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
        // How far the campaign has got, once it has got anywhere.
        let difficulty = self.settings.difficulty;
        let unlocked = self.unlocked(ctx);
        if unlocked > 0 {
            let reached = format!(
                "{} of {} missions unlocked on {}",
                unlocked + 1,
                LEVELS.len(),
                DIFFICULTY_NAMES[difficulty]
            );
            ctx.ui_text(
                Vec2::new(centre, 232.0),
                15.0,
                &reached,
                GOOD,
                Align::Center,
            );
        }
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
                    self.load_slot(ctx, slot);
                }
            }
            Some(1) => self.new_game(ctx),
            Some(2) => self.open_slots(ctx, false),
            Some(3) => self.open_menu(ctx, Screen::Missions),
            Some(4) => self.open_options(ctx),
            Some(5) => ctx.quit(),
            _ => {}
        }
    }

    // ----- The mission list ------------------------------------------------------------------

    /// Every mission, in order, with what it is and what it has been worth. A mission past the
    /// campaign's high-water mark is greyed out: they are meant to be played in order, and
    /// what carries between them only makes sense that way.
    fn missions_menu(&mut self, ctx: &mut Context<'_>, w: f32, back: bool) {
        let centre = w / 2.0;
        let width = 760.0;
        Ui::panel(
            ctx,
            Rect::new(centre - width / 2.0 - 24.0, 40.0, width + 48.0, 644.0),
        );
        Ui::heading(ctx, centre, 58.0, "MISSIONS");
        let difficulty = self.settings.difficulty;
        let unlocked = self.unlocked(ctx);
        let mut chosen = None;
        for (index, level) in LEVELS.iter().enumerate() {
            let open = index <= unlocked;
            let records = Self::read_records(ctx, index, difficulty);
            let note = if !open {
                "LOCKED".to_string()
            } else if records.score > 0 {
                format!(
                    "best {:06}  in  {}",
                    records.score,
                    clock_text(records.time)
                )
            } else {
                level.tagline.to_string()
            };
            let label = format!("{}   {}   -   {note}", mission_label(index), level.name);
            let rect = Rect::new(
                centre - width / 2.0,
                104.0 + index as f32 * 46.0,
                width,
                40.0,
            );
            if self.ui.button(ctx, rect, &label, open) {
                chosen = Some(index);
            }
        }
        let back_rect = Rect::new(centre - 110.0, 580.0, 220.0, 44.0);
        let leave = self.ui.button(ctx, back_rect, "BACK", true) || back;
        if let Some(index) = chosen {
            self.start_mission(ctx, index);
        } else if leave {
            self.open_menu(ctx, Screen::Main);
        }
    }

    // ----- The briefing ----------------------------------------------------------------------

    /// What the mission is, before the mouse is taken away. The game is paused behind it, the
    /// world already set up: pressing Deploy is the first frame of play.
    fn briefing_screen(&mut self, ctx: &mut Context<'_>, w: f32) {
        let centre = w / 2.0;
        let level = self.level();
        Ui::panel(ctx, Rect::new(centre - 360.0, 80.0, 720.0, 540.0));
        ctx.ui_text(
            Vec2::new(centre, 106.0),
            15.0,
            &format!("MISSION {} OF {}", self.level + 1, LEVELS.len()),
            ACCENT,
            Align::Center,
        );
        ctx.ui_text(
            Vec2::new(centre, 132.0),
            40.0,
            &level.name.to_uppercase(),
            TEXT,
            Align::Center,
        );
        ctx.ui_text(
            Vec2::new(centre, 186.0),
            16.0,
            level.tagline,
            DIM,
            Align::Center,
        );
        ctx.ui_rect(Rect::new(centre - 300.0, 218.0, 600.0, 2.0), ACCENT);
        for (index, line) in level.briefing.iter().enumerate() {
            ctx.ui_text(
                Vec2::new(centre, 240.0 + index as f32 * 26.0),
                16.0,
                line,
                TEXT,
                Align::Center,
            );
        }
        let y = 264.0 + level.briefing.len() as f32 * 26.0;
        ctx.ui_text(
            Vec2::new(centre, y),
            13.0,
            "FIRST OBJECTIVE",
            DIM,
            Align::Center,
        );
        ctx.ui_text(
            Vec2::new(centre, y + 22.0),
            18.0,
            &self.objective_text(),
            GOOD,
            Align::Center,
        );
        let deploy = Rect::new(centre - 190.0, 538.0, 380.0, 52.0);
        if self.ui.button(ctx, deploy, "DEPLOY", true) {
            self.resume(ctx);
        }
    }

    // ----- Pause -----------------------------------------------------------------------------

    fn pause_menu(&mut self, ctx: &mut Context<'_>, w: f32, back: bool) {
        let centre = w / 2.0;
        Ui::panel(ctx, Rect::new(centre - 250.0, 100.0, 500.0, 520.0));
        Ui::heading(ctx, centre, 124.0, "PAUSED");
        let where_ = format!("{}  -  {}", self.where_text(), clock_text(self.time));
        ctx.ui_text(Vec2::new(centre, 166.0), 15.0, &where_, DIM, Align::Center);

        let can_load = self.latest_slot(ctx).is_some();
        let items = [
            ("CONTINUE", true),
            ("SAVE GAME", true),
            ("LOAD GAME", can_load),
            ("RESTART MISSION", true),
            ("OPTIONS", true),
            ("RETURN TO MAIN MENU", true),
            ("CLOSE TO DESKTOP", true),
        ];
        let used = column(&mut self.ui, ctx, centre, 200.0, &items);
        if back {
            self.resume(ctx);
            return;
        }
        match used {
            Some(0) => self.resume(ctx),
            Some(1) => self.open_slots(ctx, true),
            Some(2) => self.open_slots(ctx, false),
            Some(3) => self.restart_mission(ctx),
            Some(4) => self.open_options(ctx),
            Some(5) => self.return_to_main_menu(ctx),
            Some(6) => ctx.quit(),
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
                self.load_slot(ctx, slot);
            }
        } else if leave {
            let from = self.came_from;
            self.open_menu(ctx, from);
        }
    }

    // ----- How a run ends --------------------------------------------------------------------

    fn end_screen(&mut self, ctx: &mut Context<'_>, w: f32, won: bool) {
        let centre = w / 2.0;
        let last = self.level + 1 >= LEVELS.len();
        Ui::panel(ctx, Rect::new(centre - 300.0, 90.0, 600.0, 540.0));
        let finished = format!("{} {}", mission_label(self.level), self.level().name);
        let (title, colour, line) = if won && last {
            ("CAMPAIGN COMPLETE", GOOD, "Every mission is behind you.")
        } else if won {
            ("MISSION COMPLETE", GOOD, finished.as_str())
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
        // Each line, and whether it is a record: only a run that was won can set one.
        let tally = self.tally;
        let mut stats = vec![
            (
                "Score",
                format!("{:06}", self.score),
                won && tally.best_score,
            ),
            (
                "Sector reached",
                format!("{} of {}", self.sector + 1, self.level().sectors.len()),
                false,
            ),
            ("Time", clock_text(self.time), won && tally.best_time),
            ("Machines destroyed", format!("{}", self.kills), false),
            ("Accuracy", format!("{accuracy:.0}%"), false),
            ("Eye shots", format!("{}", self.crits), false),
            ("Longest chain", format!("{}", self.best_chain), false),
        ];
        if won {
            stats.push(("Health bonus", format!("+{}", tally.health_bonus), false));
            stats.push(("Time bonus", format!("+{}", tally.time_bonus), false));
        }
        stats.push((
            "Difficulty",
            DIFFICULTY_NAMES[self.settings.difficulty].to_string(),
            false,
        ));
        for (index, (name, value, best)) in stats.iter().enumerate() {
            let y = 196.0 + index as f32 * 24.0;
            ctx.ui_text(Vec2::new(centre - 200.0, y), 16.0, name, DIM, Align::Left);
            if *best {
                ctx.ui_text(
                    Vec2::new(centre + 20.0, y + 1.0),
                    13.0,
                    "NEW BEST",
                    GOOD,
                    Align::Right,
                );
            }
            ctx.ui_text(
                Vec2::new(centre + 200.0, y),
                16.0,
                value,
                if *best { GOOD } else { TEXT },
                Align::Right,
            );
        }

        let latest = self.latest_slot(ctx);
        if won {
            // The next mission is the one the player is carried into, so it comes first; and
            // after the last one there is no next.
            let items = [
                ("NEXT MISSION", !last),
                ("REPLAY MISSION", true),
                ("MAIN MENU", true),
            ];
            let used = column(&mut self.ui, ctx, centre, 450.0, &items);
            match used {
                Some(0) => self.next_mission(ctx),
                Some(1) => self.restart_mission(ctx),
                Some(2) => self.return_to_main_menu(ctx),
                _ => {}
            }
        } else {
            let items = [
                ("LOAD LAST SAVE", latest.is_some()),
                ("RESTART MISSION", true),
                ("MAIN MENU", true),
                ("CLOSE TO DESKTOP", true),
            ];
            match column(&mut self.ui, ctx, centre, 398.0, &items) {
                Some(0) => {
                    if let Some(slot) = latest {
                        self.load_slot(ctx, slot);
                    }
                }
                Some(1) => self.restart_mission(ctx),
                Some(2) => self.return_to_main_menu(ctx),
                Some(3) => ctx.quit(),
                _ => {}
            }
        }
    }

    // ----- Options ---------------------------------------------------------------------------
    //
    // The options screens edit a copy, `pending`. Nothing a player changes here is in force
    // until Apply is pressed, which puts the copy in force at once - in the frame it is
    // pressed, mid-game as much as from the main menu - and stores it as player settings.
    // Back without Apply throws the copy away.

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

        match self.options_tab {
            0 => self.controls_tab(ctx, left, width),
            1 => self.graphics_tab(ctx, left, width),
            _ => self.game_tab(ctx, left, width),
        }

        let changed = self.pending != self.settings;
        if changed {
            ctx.ui_text(
                Vec2::new(centre, 640.0),
                14.0,
                "Unapplied changes.  Apply puts them in force; Back discards them.",
                WARN,
                Align::Center,
            );
        }
        let third = (width - 24.0) / 3.0;
        let button = |slot: f32| Rect::new(left + slot * (third + 12.0), 664.0, third, 38.0);
        let reset = self.ui.button(ctx, button(0.0), "RESET THIS TAB", true);
        let apply = self.ui.button(ctx, button(1.0), "APPLY", changed);
        let leave = self.ui.button(ctx, button(2.0), "BACK", true);

        if reset {
            let defaults = Settings::default();
            match self.options_tab {
                0 => self.pending.reset_bindings(),
                1 => {
                    // The preset leaves an upscaler alone, so it goes back first.
                    self.pending.anti_aliasing = defaults.anti_aliasing;
                    self.pending.upscaler_quality = defaults.upscaler_quality;
                    self.pending.sharpness = defaults.sharpness;
                    self.pending.ray_reconstruction = defaults.ray_reconstruction;
                    self.pending.frame_generation = defaults.frame_generation;
                    self.pending.dynamic_resolution = defaults.dynamic_resolution;
                    self.pending.dynamic_target = defaults.dynamic_target;
                    self.pending.apply_preset(defaults.preset);
                    self.pending.brightness = defaults.brightness;
                    self.pending.render_target = defaults.render_target;
                    self.pending.window_size = defaults.window_size;
                }
                _ => {
                    self.pending.difficulty = defaults.difficulty;
                    self.pending.volume = defaults.volume;
                    self.pending.sensitivity = defaults.sensitivity;
                    self.pending.invert_y = defaults.invert_y;
                    self.pending.fov = defaults.fov;
                    self.pending.view_bob = defaults.view_bob;
                }
            }
        }
        if apply {
            self.apply_pending(ctx);
        }
        if leave || back {
            let from = self.came_from;
            self.open_menu(ctx, from);
        }
    }

    /// Puts the edited copy in force, now, and keeps it for next time.
    fn apply_pending(&mut self, ctx: &mut Context<'_>) {
        let window_changed = self.pending.window_size != self.settings.window_size;
        self.settings = self.pending.clone();
        self.settings.apply_graphics(ctx);
        if window_changed {
            self.settings.apply_window_size(ctx);
        }
        self.settings.save(ctx);
        // What the GPU refused is worth showing on the copy being edited too.
        self.pending = self.settings.clone();
        self.say("Settings applied");
    }

    fn controls_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        let top = 134.0;
        let (name_width, cell_width) = (width - 2.0 * 190.0, 184.0);
        let header = |ctx: &mut Context<'_>, x: f32, text: &str, align: Align| {
            ctx.ui_text(Vec2::new(x, top), 13.0, text, DIM, align);
        };
        header(ctx, left + 12.0, "ACTION", Align::Left);
        header(
            ctx,
            left + name_width + cell_width / 2.0,
            "PRIMARY",
            Align::Center,
        );
        header(
            ctx,
            left + name_width + 190.0 + cell_width / 2.0,
            "SECONDARY",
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
            self.pending.bind(action, column, binding);
            self.binding = None;
            self.ui.clicked = true;
        }

        let row_height = 25.0;
        for (action, action_name) in ACTION_NAMES.iter().enumerate() {
            let y = top + 20.0 + action as f32 * (row_height + 2.0);
            ctx.ui_rect(
                Rect::new(left, y, name_width - 6.0, row_height),
                Color::rgba(0.1, 0.13, 0.16, 0.5),
            );
            ctx.ui_text(
                Vec2::new(left + 12.0, y + 4.0),
                16.0,
                action_name,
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
                    self.pending.bindings[action][column].name()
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
        let y = top + 20.0 + ACTION_COUNT as f32 * (row_height + 2.0) + 4.0;
        let (hint, colour) = if self.binding.is_some() {
            (
                "Press a key or a mouse button.  Backspace clears it.  Esc cancels.",
                WARN,
            )
        } else {
            (
                "Click a binding to change it. A key already in use moves to the new action.",
                DIM,
            )
        };
        ctx.ui_text(
            Vec2::new(left + width / 2.0, y),
            13.0,
            hint,
            colour,
            Align::Center,
        );
    }

    fn graphics_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        // What this machine can run, asked of the engine by name every frame the tab is open:
        // an engine that does not know a name reads it as 0, which is "not here".
        let dlss_available = ctx.graphics("upscaler_available_dlss") > 0.5;
        let reconstruction_available = ctx.graphics("upscaler_available_ray_reconstruction") > 0.5;
        let generation_available = Settings::frame_generation_available(ctx);
        let dynamic_offered = Settings::dynamic_resolution_offered(ctx);
        // Three rows come and go with the machine and the window. With any of them there, the
        // rows close up a little so the tab still ends above the Apply line; without them it is
        // laid out as it always was, which is what the recorded menu tests click on.
        let rows = 11
            + usize::from(reconstruction_available)
            + usize::from(generation_available)
            + usize::from(dynamic_offered);
        let (pitch, height) = if rows > 11 {
            (35.0, ROW - 4.0)
        } else {
            (ROW + 2.0, ROW - 3.0)
        };
        let mut y = 134.0;
        let row = |y: &mut f32| {
            let rect = Rect::new(left, *y, width, height);
            *y += pitch;
            rect
        };
        // A setting the GPU refused says so, as long as it is still what is being asked for.
        let refused = self.settings.refused.clone();
        let label = |name: &str, text: &str, same: bool| -> String {
            if same && refused.contains(&name) {
                format!("{text} - not supported by this GPU")
            } else {
                text.to_string()
            }
        };

        let preset = PRESET_NAMES[self.pending.preset];
        let step = self
            .ui
            .cycle(ctx, row(&mut y), "Quality preset", preset, true);
        if step != 0 {
            // Custom is where changing a single setting lands; stepping passes over it.
            let from = self.pending.preset.min(PRESET_CUSTOM - 1);
            self.pending
                .apply_preset(step_index(from, step, PRESET_CUSTOM));
        }

        let (window_width, window_height) = ctx.resolution();
        let (wanted_width, wanted_height) = WINDOW_SIZES[self.pending.window_size];
        let window_text = if wanted_width == 0 {
            format!("As it is ({window_width} x {window_height})")
        } else {
            format!("{wanted_width} x {wanted_height}")
        };
        let step = self
            .ui
            .cycle(ctx, row(&mut y), "Window size", &window_text, true);
        if step != 0 {
            self.pending.window_size =
                step_index(self.pending.window_size, step, WINDOW_SIZES.len());
        }

        // With an upscaler, how far below the window it draws is the render resolution: the
        // row asks for its quality instead, and the resolution chosen here waits, untouched,
        // for the upscaler to be turned off again.
        if self.pending.upscales() {
            let quality = self.pending.upscaler_quality;
            let name = match (quality, self.pending.anti_aliasing) {
                (0, AA_DLSS) => "Native (DLAA)",
                (0, _) => "Native (FSR AA)",
                _ => QUALITY_NAMES[quality],
            };
            let text = format!("{name}  {:.0}%", QUALITY_SCALES[quality] * 100.0);
            let step = self
                .ui
                .cycle(ctx, row(&mut y), "Upscaler quality", &text, true);
            if step != 0 {
                self.pending.upscaler_quality = step_index(quality, step, QUALITY_NAMES.len());
            }
        } else {
            let target = RENDER_TARGETS[self.pending.render_target];
            let target_text = if target == 0 {
                "Native".to_string()
            } else {
                format!("{target}p")
            };
            let step = self
                .ui
                .cycle(ctx, row(&mut y), "Render resolution", &target_text, true);
            if step != 0 {
                self.pending.render_target =
                    step_index(self.pending.render_target, step, RENDER_TARGETS.len());
            }
        }
        let scale = ctx.graphics("render_scale").max(0.01);
        let (render_width, render_height) = (
            (window_width as f32 * scale).round() as u32,
            (window_height as f32 * scale).round() as u32,
        );
        // What is in force, not what is being edited: the upscaler that draws now.
        let note = match self.settings.anti_aliasing {
            AA_DLSS if !dlss_available => format!(
                "DLSS is not available here, so FSR draws at {render_width} x {render_height} and rebuilds {window_width} x {window_height}."
            ),
            aa @ (AA_FSR | AA_DLSS) => format!(
                "{} draws at {render_width} x {render_height} and rebuilds {window_width} x {window_height} ({:.0}%). Menus and HUD stay sharp.",
                AA_NAMES[aa],
                scale * 100.0,
            ),
            _ => format!(
                "Now rendering at {render_width} x {render_height}, shown at {window_width} x {window_height} ({:.0}%). Menus and HUD stay sharp.",
                scale * 100.0,
            ),
        };
        ctx.ui_text(
            Vec2::new(left + 14.0, y - 1.0),
            13.0,
            &note,
            DIM,
            Align::Left,
        );
        let fps = format!("{:.0} fps", self.fps);
        ctx.ui_text(
            Vec2::new(left + width - 12.0, y - 1.0),
            13.0,
            &fps,
            ACCENT,
            Align::Right,
        );
        y += 20.0;

        let mut custom = false;
        let same = self.pending.dynamic_gi == self.settings.dynamic_gi;
        let text = label("dynamic_gi", on_off(self.pending.dynamic_gi), same);
        if self
            .ui
            .cycle(ctx, row(&mut y), "Global illumination", &text, true)
            != 0
        {
            self.pending.dynamic_gi = !self.pending.dynamic_gi;
            custom = true;
        }

        let same = self.pending.reflections == self.settings.reflections;
        let text = label(
            "ray_traced_reflections",
            REFLECTION_NAMES[self.pending.reflections],
            same,
        );
        let step = self.ui.cycle(ctx, row(&mut y), "Reflections", &text, true);
        if step != 0 {
            self.pending.reflections =
                step_index(self.pending.reflections, step, REFLECTION_NAMES.len());
            custom = true;
        }
        let detail = REFLECTION_DETAIL_NAMES[self.pending.reflection_detail];
        let enabled = self.pending.reflections > 0;
        if self
            .ui
            .cycle(ctx, row(&mut y), "Reflection detail", detail, enabled)
            != 0
        {
            self.pending.reflection_detail = 1 - self.pending.reflection_detail;
            custom = true;
        }

        let occlusion = on_off(self.pending.ambient_occlusion);
        if self
            .ui
            .cycle(ctx, row(&mut y), "Ambient occlusion", occlusion, true)
            != 0
        {
            self.pending.ambient_occlusion = !self.pending.ambient_occlusion;
            custom = true;
        }
        // Off, FXAA and TAA smooth edges at the render resolution; FSR and DLSS are upscalers,
        // drawn below the window's size and rebuilt at it. DLSS is only offered where it runs:
        // stepping passes over it, and the row says why it is not there.
        let aa = self.pending.anti_aliasing;
        let smoothing = if aa == AA_DLSS && !dlss_available {
            "DLSS - not available"
        } else {
            AA_NAMES[aa]
        };
        let rect = row(&mut y);
        let step = self
            .ui
            .cycle(ctx, rect, "Anti-aliasing / upscaler", smoothing, true);
        if step != 0 {
            let mut next = step_index(aa, step, AA_NAMES.len());
            if next == AA_DLSS && !dlss_available {
                next = step_index(next, step, AA_NAMES.len());
            }
            self.pending.anti_aliasing = next;
            custom = true;
        }
        if !dlss_available {
            ctx.ui_text(
                Vec2::new(
                    rect.x + rect.width * 0.5 - 10.0,
                    rect.y + (rect.height - 12.0) / 2.0,
                ),
                12.0,
                "DLSS not available",
                DIM,
                Align::Right,
            );
        }

        // The upscaler's own settings. Not part of a preset, so they leave it alone.
        let sharpness_rect = row(&mut y);
        if self.pending.upscales() {
            let sharpness = self.pending.sharpness;
            let text = format!("{:.0}%", sharpness * 100.0);
            if let Some(value) =
                self.ui
                    .slider(ctx, sharpness_rect, "Upscaler sharpness", sharpness, &text)
            {
                self.pending.sharpness = (value * 20.0).round() / 20.0;
            }
        } else {
            let text = format!("{:.0}% with FSR or DLSS", DEFAULT_SHARPNESS * 100.0);
            self.ui
                .cycle(ctx, sharpness_rect, "Upscaler sharpness", &text, false);
        }
        if reconstruction_available {
            // DLSS denoising the traced reflections itself: only with DLSS and traced
            // reflections both chosen.
            let enabled = self.pending.anti_aliasing == AA_DLSS
                && self.pending.reflections == crate::settings::REFLECTION_TRACED;
            let text = if enabled {
                on_off(self.pending.ray_reconstruction)
            } else {
                "With DLSS and ray-traced reflections"
            };
            if self
                .ui
                .cycle(ctx, row(&mut y), "Ray Reconstruction", text, enabled)
                != 0
            {
                self.pending.ray_reconstruction = !self.pending.ray_reconstruction;
            }
        }
        // ----- Frame generation -----
        // Offered only where the window can present generated frames. It doubles what is
        // shown, not what is simulated or drawn, and adds a frame of latency.
        if generation_available {
            let text = on_off(self.pending.frame_generation);
            if self
                .ui
                .cycle(ctx, row(&mut y), "Frame generation", text, true)
                != 0
            {
                self.pending.frame_generation = !self.pending.frame_generation;
            }
        }
        // ----- Dynamic resolution -----
        // Offered in a window, where the engine acts on it: off, or a frame rate to hold by
        // moving the render resolution. It holds what is drawn; frame generation shows more.
        if dynamic_offered {
            let (fps, _) = DYNAMIC_TARGETS[self.pending.dynamic_target];
            let text = if self.pending.dynamic_resolution {
                format!("Hold {fps} fps")
            } else {
                "Off".to_string()
            };
            let step = self
                .ui
                .cycle(ctx, row(&mut y), "Dynamic resolution", &text, true);
            if step != 0 {
                // Off, then each frame rate in turn.
                let place = if self.pending.dynamic_resolution {
                    self.pending.dynamic_target + 1
                } else {
                    0
                };
                let next = step_index(place, step, DYNAMIC_TARGETS.len() + 1);
                self.pending.dynamic_resolution = next > 0;
                if next > 0 {
                    self.pending.dynamic_target = next - 1;
                }
            }
        }
        let bloom = BLOOM_LEVELS[self.pending.bloom].1;
        let step = self.ui.cycle(ctx, row(&mut y), "Bloom", bloom, true);
        if step != 0 {
            self.pending.bloom = step_index(self.pending.bloom, step, BLOOM_LEVELS.len());
            custom = true;
        }
        if custom {
            self.pending.preset = PRESET_CUSTOM;
        }

        let brightness = self.pending.brightness;
        let text = format!("{:.0}%", brightness * 100.0);
        let position = (brightness - 0.5) / 1.5;
        if let Some(value) = self
            .ui
            .slider(ctx, row(&mut y), "Brightness", position, &text)
        {
            self.pending.brightness = 0.5 + value * 1.5;
        }
    }

    fn game_tab(&mut self, ctx: &mut Context<'_>, left: f32, width: f32) {
        let rect = Rect::new(left, 138.0, width, ROW - 2.0);
        let difficulty = DIFFICULTY_NAMES[self.pending.difficulty];
        let step = self.ui.cycle(ctx, rect, "Difficulty", difficulty, true);
        if step != 0 {
            self.pending.difficulty =
                step_index(self.pending.difficulty, step, DIFFICULTY_NAMES.len());
        }
        let notes = [
            "The machines hit for about half. For seeing the ship.",
            "As the ship was built to be boarded.",
            "The machines hit for half as much again. Use the barrels.",
        ];
        ctx.ui_text(
            Vec2::new(left + 14.0, 178.0),
            13.0,
            notes[self.pending.difficulty],
            DIM,
            Align::Left,
        );

        let volume = self.pending.volume;
        let text = format!("{:.0}%", volume * 100.0);
        let rect = Rect::new(left, 210.0, width, ROW - 2.0);
        if let Some(value) = self.ui.slider(ctx, rect, "Volume", volume, &text) {
            self.pending.volume = value;
        }

        let sensitivity = self.pending.sensitivity;
        let text = format!("{sensitivity:.2}");
        let rect = Rect::new(left, 250.0, width, ROW - 2.0);
        let position = (sensitivity - 0.2) / 2.8;
        if let Some(value) = self
            .ui
            .slider(ctx, rect, "Mouse sensitivity", position, &text)
        {
            self.pending.sensitivity = 0.2 + value * 2.8;
        }
        let rect = Rect::new(left, 290.0, width, ROW - 2.0);
        let inverted = on_off(self.pending.invert_y);
        if self.ui.cycle(ctx, rect, "Invert mouse Y", inverted, true) != 0 {
            self.pending.invert_y = !self.pending.invert_y;
        }

        let (narrow, wide) = FOV_RANGE;
        let fov = self.pending.fov;
        let text = format!("{fov:.0}");
        let rect = Rect::new(left, 330.0, width, ROW - 2.0);
        let position = (fov - narrow) / (wide - narrow);
        if let Some(value) = self.ui.slider(ctx, rect, "Field of view", position, &text) {
            // Whole degrees: a slider that stops on 78.37 is one nobody can set back to 78.
            self.pending.fov = (narrow + value * (wide - narrow)).round();
        }
        let rect = Rect::new(left, 370.0, width, ROW - 2.0);
        let bob = on_off(self.pending.view_bob);
        if self.ui.cycle(ctx, rect, "View bob", bob, true) != 0 {
            self.pending.view_bob = !self.pending.view_bob;
        }
        ctx.ui_text(
            Vec2::new(left + 14.0, 410.0),
            13.0,
            "Degrees from top to bottom. View bob rocks the head with a walk and dips it on a landing.",
            DIM,
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(left + 14.0, 440.0),
            13.0,
            "Options are kept between games, apart from any save.",
            DIM,
            Align::Left,
        );
    }
}
