//! Breachline's own tests (Phase 44d), which `ackee test samples/breachline_rust` runs: each
//! loads the level headless, plays it (with a recording, if it names one) and checks the world.
//! The test's entity is not part of the scene, so it outlives New Game's reload of it.

use ackee::prelude::*;

/// Where the player is along the ring.
fn player_z(ctx: &Context<'_>) -> Option<f32> {
    let player = ctx.find_entity("Player")?;
    ctx.transform_of(player).map(|t| t.translation.z)
}

/// The game starts at the main menu: W walks nowhere and nothing is unlocked.
#[ackee::test(scene = "level.ron", frames = 90)]
#[derive(Component, Debug, Default)]
pub struct StartsAtTheMenu {
    ticks: u32,
    start: f32,
}

impl Behaviour for StartsAtTheMenu {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        let Some(z) = player_z(ctx) else {
            ctx.test_fail("the level has no Player");
            return;
        };
        if self.ticks == 1 {
            self.start = z;
        }
        if self.ticks == 80 {
            ctx.check(
                (z - self.start).abs() < 1e-3,
                "the player moved at the main menu",
            );
            ctx.check(
                !ctx.achievement_unlocked("first_kill"),
                "an achievement before anyone played",
            );
            ctx.test_pass();
        }
    }
}

/// The controls menu's bindings are the engine's input context's (Phase 54d, ABI 1.49): a key
/// bound to Fire is taken from Flashlight, which had it, both reach the engine, and Reset puts
/// `input.ron`'s back.
#[ackee::test(scene = "level.ron", frames = 10)]
#[derive(Component, Debug, Default)]
pub struct RebindsOnTheContext {
    ticks: u32,
}

impl Behaviour for RebindsOnTheContext {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        use crate::settings::{Action, Binding, CONTEXT, Settings};
        use ackee::InputBinding;
        self.ticks += 1;
        if self.ticks != 2 {
            return;
        }
        let mut settings = Settings::load(ctx);
        ctx.check(
            settings.key_name(Action::Fire) == "Mouse 1"
                && settings.key_name(Action::Flashlight) == "F",
            "the menu shows input.ron's bindings",
        );
        let f = settings.bindings[Action::Flashlight as usize][0];
        settings.bind(Action::Fire as usize, 0, f);
        settings.apply_bindings(ctx);
        ctx.check(
            ctx.input_bindings(CONTEXT, "fire")
                == [
                    InputBinding::Key(Key::F),
                    InputBinding::Key(Key::ControlLeft),
                ],
            "fire is F and left Ctrl",
        );
        ctx.check(
            ctx.input_bindings(CONTEXT, "flashlight").is_empty(),
            "the flashlight let F go",
        );
        let again = Settings::load(ctx);
        ctx.check(
            again.bindings[Action::Fire as usize] == settings.bindings[Action::Fire as usize]
                && again.bindings[Action::Flashlight as usize] == [Binding::NONE; 2],
            "the menu reads back what it set",
        );
        settings.reset_bindings();
        settings.apply_bindings(ctx);
        ctx.check(
            ctx.input_bindings(CONTEXT, "fire")
                == [
                    InputBinding::Mouse(MouseButton::Left),
                    InputBinding::Key(Key::ControlLeft),
                ]
                && ctx.input_bindings(CONTEXT, "flashlight") == [InputBinding::Key(Key::F)],
            "Reset puts input.ron's back",
        );
        ctx.test_pass();
    }
}

/// The scripted run through the docking ring: New Game, clear the ring with the carbine, open
/// the door into the cargo bay. The first kill and the breach are unlocked, the kills stat
/// counts the ring's two machines, and the presence says where the player is.
///
/// The recording is keys alone and cannot aim, so like every replay it is played in dev mode
/// (shots aim themselves, nothing hurts), turned on before the recording presses New Game.
#[ackee::test(scene = "level.ron", replay = "replays/clear_ring.ron", frames = 1600)]
#[derive(Component, Debug, Default)]
pub struct ClearsTheRing {
    ticks: u32,
}

impl Behaviour for ClearsTheRing {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks == 1 {
            ctx.set_global(crate::DEV_REPLAY, 1.0);
        }
        if self.ticks < 1580 {
            return;
        }
        ctx.check(ctx.achievement_unlocked("first_kill"), "no first kill");
        ctx.check(
            ctx.achievement_unlocked("breach"),
            "never left the docking ring",
        );
        ctx.check(
            !ctx.achievement_unlocked("warden"),
            "the Warden is four sectors away",
        );
        let kills = ctx.stat("kills").unwrap_or(0.0);
        ctx.check(kills >= 2.0, &format!("only {kills} kills on the ring"));
        ctx.test_pass();
    }
}
