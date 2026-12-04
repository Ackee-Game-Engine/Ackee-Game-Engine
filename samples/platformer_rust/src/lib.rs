//! The platformer, Phase 58's 2D sample, with gameplay written in Rust.
//! `samples/platformer_cpp` implements the same components in C++20; both play the shared
//! scene in `samples/platformer_assets` identically.
//!
//! The hero is a 2D character with a skeleton: arrows or A/D to run, Space to jump; a pad's
//! left stick or d-pad and its bottom face button; or, on a phone, the on-screen stick and
//! jump button its input map declares. Coins are tiles of the level's `pickups` layer, taken
//! by emptying their cell.

use ackee::prelude::*;

/// How fast the hero runs, jumps and falls.
const RUN_SPEED: f32 = 6.0;
const JUMP_SPEED: f32 = 12.0;
const GRAVITY: f32 = 22.0;
/// Below this the hero has fallen into the pit and starts again.
const FALL_LIMIT: f32 = -12.0;
const START: Vec3 = Vec3::new(3.0, -3.4, 0.0);
/// The coin tiles: three frames of one animation.
const COIN_FIRST: u32 = 48;
const COIN_LAST: u32 = 50;
/// The level's map sits with its first row's top at this height.
const MAP_TOP: f32 = 10.0;

/// The hero: runs and jumps as a 2D character, plays its clips, takes coins.
#[derive(Component, Debug, Default)]
pub struct Hero {
    #[property]
    fall_speed: f32,
    #[property]
    grounded: bool,
    #[property]
    jump_held: bool,
    /// 0 idle, 1 walk, 2 jump: the clip playing.
    #[property]
    clip: i32,
    #[property]
    facing: f32,
}

impl Behaviour for Hero {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, step: f32) {
        let me = ctx.entity();
        let run = ctx.axis("MoveRight") * RUN_SPEED;
        let jump = ctx.action_down("Jump");
        if jump && !self.jump_held && self.grounded {
            self.fall_speed = JUMP_SPEED;
        }
        self.jump_held = jump;
        self.fall_speed -= GRAVITY * step;
        let moved = ctx.move_character_2d(me, Vec2::new(run * step, self.fall_speed * step));
        self.grounded = moved.grounded;
        if self.grounded && self.fall_speed < 0.0 {
            self.fall_speed = 0.0;
        }

        let clip = match (self.grounded, run.abs() > 0.1) {
            (false, _) => 2,
            (true, true) => 1,
            (true, false) => 0,
        };
        if clip != self.clip {
            self.clip = clip;
            ctx.play_skeleton_2d(me, ["idle", "walk", "jump"][clip as usize]);
        }

        let mut transform = ctx.transform();
        if run.abs() > 0.1 {
            self.facing = run.signum();
        }
        if self.facing != 0.0 {
            transform.scale.x = self.facing;
        }
        if transform.translation.y < FALL_LIMIT {
            transform.translation = START;
            self.fall_speed = 0.0;
        }
        ctx.set_transform(&transform);

        // A coin in the cell the hero's middle is in.
        if let Some(level) = ctx.find_entity("Level") {
            let at = transform.translation;
            let (x, y) = (at.x.floor() as i32, (MAP_TOP - at.y).floor() as i32);
            if ctx
                .tile(level, "pickups", x, y)
                .is_some_and(|t| (COIN_FIRST..=COIN_LAST).contains(&t))
            {
                ctx.set_tile(level, "pickups", x, y, None);
                let coins = ctx.global("coins");
                ctx.set_global("coins", coins + 1.0);
            }
        }

        // The camera follows, inside the level.
        if let Some(camera) = ctx.find_entity("Camera") {
            let x = transform.translation.x.clamp(8.0, 56.0);
            ctx.set_transform_of(camera, &Transform::from_xyz(x, -2.0, 10.0));
        }
    }
}

/// The coins taken, on screen.
#[derive(Component, Debug, Default)]
pub struct CoinCounter {}

impl Behaviour for CoinCounter {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let coins = ctx.global("coins") as i32;
        // Inside the safe area: clear of a phone's notch and rounded corners.
        let safe = ctx.safe_area();
        ctx.ui_text(
            Vec2::new(28.0 + safe.left, 20.0 + safe.top),
            32.0,
            &format!("COINS {coins:02}"),
            Color::rgba(1.0, 0.85, 0.3, 1.0),
            Align::Left,
        );
    }
}

ackee::module!("platformer_rust", [Hero, CoinCounter]);
