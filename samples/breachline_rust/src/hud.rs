//! What is on screen while playing: crosshair, health and shield, ammunition, the compass
//! with hostiles on it, the objective, damage from where it came, the health of whatever was
//! last shot, the chain of kills and what each was worth, and the boss's bar.
//!
//! What a mission asks of the player is the other half of it: the objective line and its
//! counts, a console's progress while it is being worked, the clock on a sector that has to be
//! held, the clock on getting out, and a word for a deck that is burning or missing.
//!
//! UI units are 720 tall whatever the window is, and as wide as the window's shape makes them.

use ackee::prelude::*;

use crate::campaign::mission_label;
use crate::combat::Target;
use crate::layout::*;
use crate::settings::Action;
use crate::tuning::*;
use crate::ui::{ACCENT, DIM, GOOD, TEXT, WARN};
use crate::{Game, wrap};

const SHADE: Color = Color::rgba(0.0, 0.0, 0.0, 0.45);
const RED: Color = Color::rgb(1.0, 0.22, 0.15);
const SHIELD: Color = Color::rgb(0.3, 0.75, 1.0);
const CRIT: Color = Color::rgb(1.0, 0.8, 0.15);

fn fade(colour: Color, alpha: f32) -> Color {
    Color::rgba(
        colour.r,
        colour.g,
        colour.b,
        colour.a * alpha.clamp(0.0, 1.0),
    )
}

pub(crate) fn clock_text(seconds: f32) -> String {
    let whole = seconds.max(0.0) as u32;
    format!("{}:{:02}", whole / 60, whole % 60)
}

fn bar(ctx: &mut Context<'_>, rect: Rect, fraction: f32, colour: Color) {
    ctx.ui_rect(rect, SHADE);
    let filled = (rect.width - 4.0) * fraction.clamp(0.0, 1.0);
    ctx.ui_rect(
        Rect::new(rect.x + 2.0, rect.y + 2.0, filled, rect.height - 4.0),
        colour,
    );
}

impl Game {
    pub(crate) fn draw_hud(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let screen = ctx.ui_screen_size();
        let (w, h) = (screen.x, screen.y);
        let centre = Vec2::new(w / 2.0, h / 2.0);

        self.draw_damage(ctx, w, h, centre);
        if self.scoped() {
            self.draw_scope(ctx, w, h, centre);
        } else {
            self.draw_crosshair(ctx, centre);
        }
        self.draw_markers(ctx, centre);
        self.draw_compass(ctx, w);
        self.draw_weather(ctx, w);
        self.draw_focus(ctx, w);
        self.draw_vitals(ctx, h);
        self.draw_weapon(ctx, w, h);

        // Top left: which mission, where in it you are, and what to do about it.
        ctx.ui_rect(Rect::new(20.0, 18.0, 460.0, 62.0), SHADE);
        ctx.ui_rect(Rect::new(20.0, 18.0, 3.0, 62.0), ACCENT);
        let sector = format!(
            "{}  SECTOR {}  {}",
            mission_label(self.level),
            self.sector + 1,
            self.level().sectors[self.sector].name.to_uppercase()
        );
        ctx.ui_text(Vec2::new(34.0, 24.0), 17.0, &sector, ACCENT, Align::Left);
        let objective = self.objective_text();
        let done = self.sector_clear();
        ctx.ui_text(
            Vec2::new(34.0, 50.0),
            16.0,
            &objective,
            if done { GOOD } else { TEXT },
            Align::Left,
        );

        // Top right: the score and the clock.
        ctx.ui_rect(Rect::new(w - 200.0, 18.0, 180.0, 62.0), SHADE);
        ctx.ui_text(
            Vec2::new(w - 32.0, 22.0),
            24.0,
            &format!("{:06}", self.score),
            TEXT,
            Align::Right,
        );
        ctx.ui_text(
            Vec2::new(w - 32.0, 54.0),
            15.0,
            &clock_text(self.time),
            DIM,
            Align::Right,
        );
        if self.chain > 1 {
            // The chain, and how long is left to add to it.
            ctx.ui_rect(Rect::new(w - 200.0, 84.0, 180.0, 30.0), SHADE);
            ctx.ui_text(
                Vec2::new(w - 32.0, 88.0),
                15.0,
                &format!("CHAIN {}   x{:.2}", self.chain, self.chain_multiplier()),
                CRIT,
                Align::Right,
            );
            let left = (self.chain_timer / CHAIN_SECONDS).clamp(0.0, 1.0);
            ctx.ui_rect(
                Rect::new(w - 198.0, 110.0, 176.0 * left, 2.0),
                fade(CRIT, 0.8),
            );
        }

        self.draw_prompts(ctx, centre);
        self.draw_clocks(ctx, h, centre);

        if matches!(self.warden_phase, 1 | 2) {
            let width = 520.0;
            let x = centre.x - width / 2.0;
            let open = self.warden_phase == 2;
            let name = self.boss_name().to_uppercase();
            let label = if open {
                format!(
                    "THE {name}  -  core open {:.0}s",
                    self.warden_timer.max(0.0)
                )
            } else {
                format!("THE {name}  -  shielded")
            };
            ctx.ui_text(
                Vec2::new(centre.x, h - 118.0),
                15.0,
                &label,
                if open { WARN } else { DIM },
                Align::Center,
            );
            bar(
                ctx,
                Rect::new(x, h - 96.0, width, 16.0),
                self.warden_health / self.boss_health(),
                if open {
                    WARN
                } else {
                    Color::rgb(0.5, 0.3, 0.6)
                },
            );
            for (index, health) in self.node_health.iter().enumerate() {
                let node = Rect::new(
                    x + index as f32 * (width / 4.0),
                    h - 76.0,
                    width / 4.0 - 4.0,
                    6.0,
                );
                bar(ctx, node, health / NODE_HEALTH, Color::rgb(1.0, 0.25, 0.8));
            }
        }

        if self.banner_timer > 0.0 {
            let alpha = (self.banner_timer / 0.6).min(1.0)
                * ((3.5 - self.banner_timer) / 0.3).clamp(0.0, 1.0);
            ctx.ui_rect(
                Rect::new(0.0, 150.0, w, 84.0),
                fade(Color::rgba(0.0, 0.0, 0.0, 0.5), alpha),
            );
            ctx.ui_text(
                Vec2::new(centre.x, 160.0),
                38.0,
                &self.banner,
                fade(TEXT, alpha),
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(centre.x, 204.0),
                17.0,
                &self.banner_sub,
                fade(ACCENT, alpha),
                Align::Center,
            );
        }
        if self.toast_timer > 0.0 {
            let alpha = self.toast_timer.min(1.0);
            ctx.ui_text(
                Vec2::new(centre.x, h - 170.0),
                18.0,
                &self.toast,
                fade(TEXT, alpha),
                Align::Center,
            );
        }
    }

    /// What is under the hand, in the middle of the screen: a door to open, or a console to
    /// hold Interact on and the bar that fills while it is held.
    fn draw_prompts(&self, ctx: &mut Context<'_>, centre: Vec2) {
        let key = self.settings.key_name(Action::Interact);
        let prompt = if self.console_in_reach(ctx).is_some() {
            Some(format!(
                "[{key}]  Hold to work the {}",
                self.level().console_name
            ))
        } else if self.door_in_reach(ctx) {
            Some(if self.sector == self.last_sector() {
                format!("[{key}]  Open the way out")
            } else {
                format!("[{key}]  Open the door")
            })
        } else {
            None
        };
        let Some(prompt) = prompt else {
            return;
        };
        let width = text_width_of(&prompt, 20.0) + 36.0;
        ctx.ui_rect(
            Rect::new(centre.x - width / 2.0, centre.y + 90.0, width, 40.0),
            SHADE,
        );
        ctx.ui_text(
            Vec2::new(centre.x, centre.y + 100.0),
            20.0,
            &prompt,
            GOOD,
            Align::Center,
        );
        if self.console_timer > 0.0 {
            let total = self.level().console_seconds.max(0.01);
            bar(
                ctx,
                Rect::new(centre.x - 110.0, centre.y + 136.0, 220.0, 10.0),
                self.console_timer / total,
                ACCENT,
            );
        }
    }

    /// The clocks a mission can put on the player, and the two warnings about what is underfoot.
    fn draw_clocks(&self, ctx: &mut Context<'_>, h: f32, centre: Vec2) {
        if let Objective::Hold(seconds) = self.level().sectors[self.sector].objective
            && !self.objective_done(self.sector)
        {
            let left = (seconds - self.hold_timer).max(0.0);
            ctx.ui_text(
                Vec2::new(centre.x, 96.0),
                34.0,
                &clock_text(left),
                if left < 10.0 { WARN } else { TEXT },
                Align::Center,
            );
        }
        if self.escaping {
            // Nothing else on the screen matters while this is on it.
            let left = self.escape_left.max(0.0);
            let urgent = left < 10.0;
            let flash = if urgent {
                0.55 + 0.45 * (self.clock * 8.0).sin()
            } else {
                1.0
            };
            ctx.ui_rect(Rect::new(centre.x - 150.0, 92.0, 300.0, 80.0), SHADE);
            ctx.ui_text(
                Vec2::new(centre.x, 98.0),
                16.0,
                "GET OUT",
                fade(WARN, flash),
                Align::Center,
            );
            ctx.ui_text(
                Vec2::new(centre.x, 120.0),
                44.0,
                &format!("{left:04.1}"),
                fade(if urgent { RED } else { WARN }, flash),
                Align::Center,
            );
        }
        if self.in_hazard {
            let flash = 0.5 + 0.5 * (self.clock * 7.0).sin();
            ctx.ui_text(
                Vec2::new(centre.x, h - 212.0),
                24.0,
                self.level().hazard_name,
                fade(WARN, flash),
                Align::Center,
            );
        }
        if self.level().movement == Movement::ZeroG {
            // No deck, so no pace: what there is instead is how fast the drift is carrying you.
            ctx.ui_rect(Rect::new(20.0, h - 146.0, 300.0, 26.0), SHADE);
            ctx.ui_text(
                Vec2::new(30.0, h - 142.0),
                14.0,
                "ZERO-G",
                ACCENT,
                Align::Left,
            );
            ctx.ui_text(
                Vec2::new(312.0, h - 142.0),
                14.0,
                &format!("DRIFT  {:.1} m/s", self.drift.length()),
                TEXT,
                Align::Right,
            );
        }
    }

    fn draw_crosshair(&self, ctx: &mut Context<'_>, centre: Vec2) {
        // The gap is the spread, so the crosshair never lies about where a shot may go.
        let gap = 5.0 + self.spread * 3.2;
        let colour = if self.reload_timer > 0.0 || self.switch_timer > 0.0 {
            DIM
        } else if self.on_target {
            RED
        } else {
            TEXT
        };
        let (long, thick) = (9.0, 2.0);
        ctx.ui_rect(
            Rect::new(centre.x - gap - long, centre.y - thick / 2.0, long, thick),
            colour,
        );
        ctx.ui_rect(
            Rect::new(centre.x + gap, centre.y - thick / 2.0, long, thick),
            colour,
        );
        ctx.ui_rect(
            Rect::new(centre.x - thick / 2.0, centre.y - gap - long, thick, long),
            colour,
        );
        ctx.ui_rect(
            Rect::new(centre.x - thick / 2.0, centre.y + gap, thick, long),
            colour,
        );
        ctx.ui_rect(Rect::new(centre.x - 1.0, centre.y - 1.0, 2.0, 2.0), colour);
    }

    /// The lance's scope: the ship blacked out but for a window, and hairs across it.
    fn draw_scope(&self, ctx: &mut Context<'_>, w: f32, h: f32, centre: Vec2) {
        let half = h * 0.36;
        let dark = Color::rgba(0.0, 0.0, 0.0, 0.92);
        ctx.ui_rect(Rect::new(0.0, 0.0, w, centre.y - half), dark);
        ctx.ui_rect(
            Rect::new(0.0, centre.y + half, w, h - centre.y - half),
            dark,
        );
        ctx.ui_rect(
            Rect::new(0.0, centre.y - half, centre.x - half, half * 2.0),
            dark,
        );
        ctx.ui_rect(
            Rect::new(
                centre.x + half,
                centre.y - half,
                w - centre.x - half,
                half * 2.0,
            ),
            dark,
        );
        let hair = if self.on_target {
            RED
        } else {
            fade(ACCENT, 0.8)
        };
        let gap = 10.0;
        ctx.ui_rect(
            Rect::new(centre.x - half, centre.y - 0.5, half - gap, 1.0),
            hair,
        );
        ctx.ui_rect(
            Rect::new(centre.x + gap, centre.y - 0.5, half - gap, 1.0),
            hair,
        );
        ctx.ui_rect(
            Rect::new(centre.x - 0.5, centre.y - half, 1.0, half - gap),
            hair,
        );
        ctx.ui_rect(
            Rect::new(centre.x - 0.5, centre.y + gap, 1.0, half - gap),
            hair,
        );
        ctx.ui_rect(Rect::new(centre.x - 1.0, centre.y - 1.0, 2.0, 2.0), hair);
        for corner in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let (x, y) = (centre.x + corner.0 * half, centre.y + corner.1 * half);
            ctx.ui_rect(Rect::new(x - 12.0, y - 1.0, 24.0, 2.0), ACCENT);
            ctx.ui_rect(Rect::new(x - 1.0, y - 12.0, 2.0, 24.0), ACCENT);
        }
    }

    /// What a shot did, round the crosshair: a hit, a hit to the eye, a kill; what a kill was
    /// worth, rising; and how the reload is getting on.
    fn draw_markers(&self, ctx: &mut Context<'_>, centre: Vec2) {
        let marker = self.hit_marker.max(self.kill_marker).max(self.crit_marker);
        if marker > 0.0 {
            let colour = if self.kill_marker > 0.0 {
                RED
            } else if self.crit_marker > 0.0 {
                CRIT
            } else {
                TEXT
            };
            // A hit to the eye is marked further out, so it reads apart even without colour.
            let out = if self.crit_marker > 0.0 { 4.0 } else { 0.0 };
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                for step in 0..3 {
                    let reach = 9.0 + out + step as f32 * 3.0;
                    ctx.ui_rect(
                        Rect::new(
                            centre.x + dx * reach - 1.5,
                            centre.y + dy * reach - 1.5,
                            3.0,
                            3.0,
                        ),
                        colour,
                    );
                }
            }
        }
        for (index, (text, left)) in self.popups.iter().rev().enumerate() {
            let rise = (1.4 - left) * 26.0;
            let crit = text.contains("EYE");
            ctx.ui_text(
                Vec2::new(
                    centre.x + 46.0,
                    centre.y - 34.0 - rise - index as f32 * 18.0,
                ),
                15.0,
                text,
                fade(if crit { CRIT } else { TEXT }, *left / 0.5),
                Align::Left,
            );
        }
        if self.reload_timer > 0.0 {
            let total = WEAPONS[self.weapon].reload;
            let rect = Rect::new(centre.x - 50.0, centre.y + 44.0, 100.0, 8.0);
            bar(ctx, rect, 1.0 - self.reload_timer / total, ACCENT);
            ctx.ui_text(
                Vec2::new(centre.x, centre.y + 56.0),
                13.0,
                "RELOADING",
                DIM,
                Align::Center,
            );
        }
    }

    /// A strip of heading across the top, with the way to go and every hostile that is awake.
    fn draw_compass(&self, ctx: &mut Context<'_>, w: f32) {
        let half = 230.0;
        let span = 70.0_f32.to_radians();
        let centre = w / 2.0;
        let y = 22.0;
        ctx.ui_rect(Rect::new(centre - half, y, half * 2.0, 30.0), SHADE);
        ctx.ui_rect(Rect::new(centre - 1.0, y, 2.0, 30.0), fade(TEXT, 0.5));
        // Yaw turns left as it grows; a heading turns right.
        let heading = -self.yaw;
        for tick in 0..24 {
            let bearing = tick as f32 * 15.0_f32.to_radians();
            let offset = wrap(bearing - heading);
            if offset.abs() > span {
                continue;
            }
            let x = centre + offset / span * half;
            let label = match tick {
                0 => Some("N"),
                6 => Some("E"),
                12 => Some("S"),
                18 => Some("W"),
                _ => None,
            };
            match label {
                Some(text) => ctx.ui_text(Vec2::new(x, y + 12.0), 14.0, text, TEXT, Align::Center),
                None => ctx.ui_rect(Rect::new(x - 0.5, y + 20.0, 1.0, 8.0), DIM),
            }
        }
        let player = ctx.transform().translation;
        let mark = |ctx: &mut Context<'_>, target: Vec3, colour: Color, tall: f32| {
            let to = target - player;
            let offset = wrap(to.x.atan2(-to.z) - heading);
            // Off the strip, it sits at the edge it is nearer to.
            let x = centre + (offset / span).clamp(-1.0, 1.0) * half;
            let alpha = if offset.abs() > span { 0.45 } else { 1.0 };
            ctx.ui_rect(Rect::new(x - 3.0, y + 2.0, 6.0, tall), fade(colour, alpha));
        };
        // Where the wind is coming from, on the same strip as everything else: a bearing is a
        // bearing, and on the shelf the one thing worth knowing is which way to lean.
        if self.weather_on {
            let from = wrap((self.wind_bearing + 180.0).to_radians() - heading);
            if from.abs() <= span {
                let x = centre + from / span * half;
                ctx.ui_rect(Rect::new(x - 2.0, y + 21.0, 4.0, 9.0), fade(SHIELD, 0.9));
            }
        }
        for machine in self.machines.iter().filter(|m| m.alive && m.awake) {
            if let Some(at) = ctx.transform_of(machine.root) {
                // A crawler is the one that has to be dealt with before it arrives.
                let colour = if machine.kind == CRAWLER { CRIT } else { RED };
                mark(ctx, at.translation, colour, 9.0);
            }
        }
        mark(ctx, self.objective_point(ctx), GOOD, 14.0);
    }

    /// The sky, beside the compass, on a mission that has one: what time it is where the
    /// mission is, how hard the wind is blowing - which way it blows from is the pale tick on
    /// the compass itself - and a word for the worst of it.
    fn draw_weather(&self, ctx: &mut Context<'_>, w: f32) {
        if !self.weather_on {
            return;
        }
        let x = w / 2.0 + 238.0;
        ctx.ui_rect(Rect::new(x, 22.0, 196.0, 30.0), SHADE);
        // Every number is made an integer before it is formatted, as the rest of this HUD does.
        let minutes = ((self.hour - self.hour.floor()) * 60.0) as i32;
        ctx.ui_text(
            Vec2::new(x + 12.0, 28.0),
            16.0,
            &format!("{:02}:{minutes:02}", self.hour as i32),
            TEXT,
            Align::Left,
        );
        ctx.ui_text(
            Vec2::new(x + 184.0, 29.0),
            15.0,
            &format!("WIND {} M/S", self.wind_speed as i32),
            ACCENT,
            Align::Right,
        );
        if self.weather_step >= 3 {
            let tag = if self.level == FROST {
                "BLIZZARD"
            } else {
                "STORM"
            };
            ctx.ui_rect(Rect::new(x, 54.0, 196.0, 24.0), SHADE);
            ctx.ui_text(
                Vec2::new(x + 98.0, 58.0),
                16.0,
                tag,
                fade(WARN, 0.6 + 0.4 * (self.clock * 5.0).sin()),
                Align::Center,
            );
        }
    }

    /// The health of whatever was last hurt, under the compass, for a moment after.
    fn draw_focus(&self, ctx: &mut Context<'_>, w: f32) {
        if self.focus_timer <= 0.0 {
            return;
        }
        let (name, fraction) = match self.focus {
            Some(Target::Machine(index)) => {
                let machine = &self.machines[index];
                let health = if machine.alive { machine.health } else { 0.0 };
                (
                    KIND_NAMES[machine.kind].to_uppercase(),
                    health / MACHINES[machine.kind].health,
                )
            }
            Some(Target::Node(index)) => (
                format!("NODE {}", index + 1),
                self.node_health[index] / NODE_HEALTH,
            ),
            Some(Target::Objective(index)) => (
                self.level().target_name.to_uppercase(),
                self.target_health.get(index).copied().unwrap_or(0.0)
                    / self.level().target_health.max(1.0),
            ),
            _ => return,
        };
        let alpha = (self.focus_timer / 0.4).min(1.0);
        let width = 220.0;
        let x = w / 2.0 - width / 2.0;
        ctx.ui_text(
            Vec2::new(w / 2.0, 66.0),
            13.0,
            &name,
            fade(TEXT, alpha),
            Align::Center,
        );
        ctx.ui_rect(Rect::new(x, 84.0, width, 8.0), fade(SHADE, alpha));
        ctx.ui_rect(
            Rect::new(x + 1.0, 85.0, (width - 2.0) * fraction.clamp(0.0, 1.0), 6.0),
            fade(RED, alpha),
        );
    }

    fn draw_vitals(&self, ctx: &mut Context<'_>, h: f32) {
        let x = 24.0;
        ctx.ui_rect(Rect::new(x - 4.0, h - 114.0, 300.0, 94.0), SHADE);
        // The dash: full is ready.
        let ready = self.dash_cooldown <= 0.0;
        ctx.ui_text(
            Vec2::new(x + 6.0, h - 109.0),
            13.0,
            "DASH",
            DIM,
            Align::Left,
        );
        bar(
            ctx,
            Rect::new(x + 70.0, h - 107.0, 150.0, 10.0),
            1.0 - self.dash_cooldown / DASH_COOLDOWN,
            if ready { ACCENT } else { fade(ACCENT, 0.4) },
        );
        if ready {
            ctx.ui_text(
                Vec2::new(x + 288.0, h - 110.0),
                13.0,
                self.settings.key_name(Action::Dash),
                ACCENT,
                Align::Right,
            );
        }
        let low = self.health < 30.0;
        let pulse = if low {
            0.6 + 0.4 * (self.clock * 8.0).sin()
        } else {
            1.0
        };
        let health = if low {
            RED
        } else {
            Color::rgb(0.35, 0.95, 0.5)
        };
        ctx.ui_text(
            Vec2::new(x + 6.0, h - 86.0),
            13.0,
            "SHIELD",
            DIM,
            Align::Left,
        );
        bar(
            ctx,
            Rect::new(x + 70.0, h - 86.0, 180.0, 14.0),
            self.shield / MAX_SHIELD,
            SHIELD,
        );
        ctx.ui_text(
            Vec2::new(x + 288.0, h - 87.0),
            14.0,
            &format!("{:.0}", self.shield.ceil()),
            SHIELD,
            Align::Right,
        );
        ctx.ui_text(
            Vec2::new(x + 6.0, h - 58.0),
            13.0,
            "HEALTH",
            DIM,
            Align::Left,
        );
        bar(
            ctx,
            Rect::new(x + 70.0, h - 62.0, 180.0, 22.0),
            self.health / MAX_HEALTH,
            fade(health, pulse),
        );
        ctx.ui_text(
            Vec2::new(x + 288.0, h - 62.0),
            20.0,
            &format!("{:.0}", self.health.ceil()),
            health,
            Align::Right,
        );
    }

    fn draw_weapon(&self, ctx: &mut Context<'_>, w: f32, h: f32) {
        let weapon = &WEAPONS[self.weapon];
        ctx.ui_rect(Rect::new(w - 300.0, h - 112.0, 280.0, 92.0), SHADE);
        ctx.ui_text(
            Vec2::new(w - 32.0, h - 106.0),
            14.0,
            weapon.name,
            ACCENT,
            Align::Right,
        );
        let mag = self.mag[self.weapon];
        let low = mag * 4 <= weapon.magazine;
        ctx.ui_text(
            Vec2::new(w - 110.0, h - 86.0),
            40.0,
            &format!("{mag}"),
            if low { WARN } else { TEXT },
            Align::Right,
        );
        ctx.ui_text(
            Vec2::new(w - 100.0, h - 66.0),
            18.0,
            &format!("/ {}", self.reserve[self.weapon]),
            DIM,
            Align::Left,
        );
        // The three slots, lit if owned, framed if in hand.
        for slot in 0..3 {
            let x = w - 290.0 + slot as f32 * 34.0;
            let rect = Rect::new(x, h - 50.0, 28.0, 22.0);
            let colour = if slot == self.weapon {
                ACCENT
            } else if self.owned[slot] {
                fade(TEXT, 0.5)
            } else {
                fade(DIM, 0.3)
            };
            ctx.ui_rect(rect, fade(colour, 0.35));
            ctx.ui_text(
                Vec2::new(x + 14.0, h - 47.0),
                15.0,
                &format!("{}", slot + 1),
                colour,
                Align::Center,
            );
        }
        if low && self.reload_timer <= 0.0 && self.reserve[self.weapon] > 0 {
            let key = self.settings.key_name(Action::Reload);
            ctx.ui_text(
                Vec2::new(w - 32.0, h - 136.0),
                14.0,
                &format!("[{key}] RELOAD"),
                WARN,
                Align::Right,
            );
        }
    }

    /// A red wash for a wound, a blue one for the shield, and a block on the side each hit
    /// came from.
    fn draw_damage(&self, ctx: &mut Context<'_>, w: f32, h: f32, centre: Vec2) {
        let wash = |ctx: &mut Context<'_>, colour: Color, strength: f32| {
            let edge = 70.0;
            let colour = fade(colour, strength);
            ctx.ui_rect(Rect::new(0.0, 0.0, w, edge), colour);
            ctx.ui_rect(Rect::new(0.0, h - edge, w, edge), colour);
            ctx.ui_rect(Rect::new(0.0, edge, edge, h - edge * 2.0), colour);
            ctx.ui_rect(Rect::new(w - edge, edge, edge, h - edge * 2.0), colour);
        };
        // A bolt that came down on you: the white of it, before anything else is drawn over it.
        if self.bolt_flash > 0.0 {
            wash(ctx, Color::rgba(0.92, 0.95, 1.0, 0.6), self.bolt_flash);
        }
        if self.hurt > 0.0 {
            wash(ctx, Color::rgba(0.9, 0.05, 0.02, 0.4), self.hurt / 0.6);
        }
        if self.shield_flash > 0.0 {
            wash(
                ctx,
                Color::rgba(0.2, 0.6, 1.0, 0.3),
                self.shield_flash / 0.5,
            );
        }
        if self.health < 30.0 {
            wash(
                ctx,
                Color::rgba(0.7, 0.0, 0.0, 0.18),
                0.6 + 0.4 * (self.clock * 5.0).sin(),
            );
        }
        for (heading, left) in &self.damage_from {
            // Kept as a bearing in the ship; the yaw turns it into one in the view.
            let bearing = wrap(heading + self.yaw);
            let at = centre + Vec2::new(bearing.sin(), -bearing.cos()) * 130.0;
            // Wide across the top and bottom, tall at the sides: it reads as an arc.
            let sideways = bearing.sin().abs() > 0.7;
            let (bw, bh) = if sideways { (8.0, 46.0) } else { (46.0, 8.0) };
            ctx.ui_rect(
                Rect::new(at.x - bw / 2.0, at.y - bh / 2.0, bw, bh),
                fade(RED, *left),
            );
        }
    }
}

fn text_width_of(text: &str, size: f32) -> f32 {
    ackee::text_width(text, size)
}
