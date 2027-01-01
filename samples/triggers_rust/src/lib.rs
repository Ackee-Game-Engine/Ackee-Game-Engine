//! The triggers sample (ABI 1.58) in Rust: systems that run when something happens.
//!
//! A system with a trigger costs nothing until it fires (ADR 0158). This game is four systems and
//! no behaviour:
//!
//! 1. `prepare` runs when a light is added (`on_added`), and turns it down to [`RESTING`].
//! 2. `landed` runs when two colliders meet (`on_event`, the engine's `physics.CollisionBegin`),
//!    in the fixed update. It reads which body hit what from its [`Events`] and raises the game's
//!    own event, `lamp.flash`, with a brightness.
//! 3. `flash` runs when `lamp.flash` was raised, and sets the lamp to what the event carries.
//! 4. `fade` has no trigger: it runs every frame and takes the lamp back down.

use ackee::prelude::*;

/// The lamp's brightness when nothing happens, in lumens.
pub const RESTING: f32 = 200.0;
/// What a landing lights it to.
pub const FLASH: f32 = 2400.0;
/// How much of what is above resting is left after a second.
pub const KEPT_PER_SECOND: f32 = 0.2;

/// A body whose landings count, and how many it has had.
#[derive(Data, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Ball {
    #[property]
    pub landings: u32,
}

/// What `lamp.flash` carries.
#[derive(Data, Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Flash {
    pub lumens: f32,
}

/// The lamp's brightness `dt` seconds later.
pub fn faded(lumens: f32, dt: f32) -> f32 {
    RESTING + (lumens - RESTING) * KEPT_PER_SECOND.powf(dt)
}

#[system(stage = update, on_added = PointLight)]
fn prepare(mut lamps: Query<&mut PointLight, Added<PointLight>>) {
    for lamp in lamps.iter() {
        lamp.intensity = RESTING;
    }
}

/// A collision is raised on both bodies; the ones that count are the balls.
#[system(stage = fixed_update, after = "physics", on_event = "physics.CollisionBegin")]
fn landed(
    ctx: &SystemCtx,
    events: Events,
    mut balls: Query<(Entity, &mut Ball)>,
    mut commands: Commands,
) {
    for event in events.iter() {
        let Some(hit) = event.data::<PhysicsEvent>() else {
            continue;
        };
        let Some((_, ball)) = balls.iter().find(|(e, _)| Some(*e) == event.entity()) else {
            continue;
        };
        ball.landings += 1;
        ctx.engine().log(
            LogLevel::Info,
            format!("a ball landed on entity {}", hit.other.index()),
        );
        commands.send_event(None, "lamp.flash", &Flash { lumens: FLASH });
    }
}

#[system(stage = update, after = "prepare", on_event = "lamp.flash")]
fn flash(ctx: &SystemCtx, events: Events, mut lamps: Query<&mut PointLight>) {
    let Some(flash) = events.iter().filter_map(|e| e.data::<Flash>()).last() else {
        return;
    };
    for lamp in lamps.iter() {
        ctx.engine().log(
            LogLevel::Info,
            format!("flash: {:.0} to {:.0} lm", lamp.intensity, flash.lumens),
        );
        lamp.intensity = flash.lumens;
    }
}

#[system(stage = update, after = "flash", parallel)]
fn fade(ctx: &SystemCtx, mut lamps: Query<&mut PointLight>) {
    let dt = ctx.delta_seconds();
    for lamp in lamps.iter() {
        lamp.intensity = faded(lamp.intensity, dt);
    }
}

ackee::module!(
    "triggers_rust",
    [],
    data: [Ball],
    systems: [prepare, landed, flash, fade],
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flash_fades_to_resting() {
        let mut lumens = FLASH;
        for _ in 0..60 {
            lumens = faded(lumens, 1.0 / 60.0);
        }
        let expected = RESTING + (FLASH - RESTING) * KEPT_PER_SECOND;
        assert!((lumens - expected).abs() < 1.0, "{lumens}");
        assert!((faded(RESTING, 1.0) - RESTING).abs() < 1e-3);
    }
}
