//! The canal sample (ABI 1.61) in Rust: a dock dug at the island's shore and filled from the sea.
//!
//! `Works` keeps the sea off the ground it means to dig ([`Context::water_keep_out`]), levels a
//! canal and a dock below sea level, stands crates on the dry floor and lets water in at the
//! seaward end ([`Context::water_fill`]). The water runs down the canal and rises in the dock
//! until it is level with the sea; the crates float up with it.
//!
//! - F drains the dock and fills it again ([`Context::water_set_level`]).
//! - M muddies the water and clears it ([`Context::water_set_look`]).
//! - The system `splash` runs when something enters water, and `gauge` reads every body of water
//!   with a query, as any system may.

use ackee::prelude::*;

/// The bottom of the canal and the dock, and the sea, in metres.
const FLOOR: f32 = 5.0;
const SEA: f32 = 12.0;

/// Digs the canal and lets the water in.
#[derive(Component, Debug)]
pub struct Works {
    /// The canal's seaward end, and the middle of the dock at the other.
    #[property]
    from: Vec3,
    #[property]
    to: Vec3,
    /// Metres across the canal's floor, and the dock's.
    #[property]
    canal: f32,
    #[property]
    dock: f32,
    /// How fast the water rises and falls, in metres a second.
    #[property]
    rate: f32,
    /// Seconds the works stay dry for before the water is let in.
    #[property]
    dry_for: f32,
    dug: Option<f32>,
    water: Option<Entity>,
    drained: bool,
    muddy: bool,
}

impl Default for Works {
    fn default() -> Self {
        Self {
            from: Vec3::new(-790.0, FLOOR, 0.0),
            to: Vec3::new(-735.0, FLOOR, 0.0),
            canal: 8.0,
            dock: 34.0,
            rate: 1.0,
            dry_for: 0.5,
            dug: None,
            water: None,
            drained: false,
            muddy: false,
        }
    }
}

impl Works {
    /// Keeps the sea out and digs: the canal, then the dock at its end.
    fn dig(&self, ctx: &mut Context<'_>) -> bool {
        let canal = [self.from, self.to];
        // The sea stays off the slopes too, not only the floor.
        ctx.water_keep_out(&canal, self.canal + 24.0, true);
        ctx.water_keep_out(&[self.to], self.dock + 40.0, true);
        ctx.terrain_flatten_path(&canal, self.canal, 7.0, TerrainClear::ALL)
            && ctx.terrain_flatten_path(&[self.to], self.dock, 14.0, TerrainClear::ALL)
    }

    fn stand_crates(&self, ctx: &mut Context<'_>) {
        for (x, z) in [(-6.0, -5.0), (3.0, 4.0), (8.0, -7.0)] {
            let at = Transform::from_translation(self.to + Vec3::new(x, 1.2, z));
            ctx.spawn_prefab("prefabs/float_crate.ron", &at);
        }
    }

    /// Lets the sea in: water from the canal's seaward end, and the look of it pouring there.
    fn let_in(&mut self, ctx: &mut Context<'_>) {
        let along = (self.to - self.from).normalize();
        self.water = ctx.water_fill(self.from + along * 3.0, SEA, self.rate);
        let Some(water) = self.water else {
            ctx.log(LogLevel::Warn, "nothing to fill");
            return;
        };
        let sluice = Vec3::new(self.from.x, SEA + 0.4, self.from.z);
        ctx.water_add_inflow(water, sluice, along, 4.0, self.canal * 0.8);
    }

    fn measure(&self, ctx: &mut Context<'_>) {
        let depth = ctx.water_height_at(self.to).map_or(0.0, |h| h - FLOOR);
        ctx.set_global("dock_depth", f64::from(depth));
        let here = ctx.water_body_at(self.to.x, self.to.z);
        ctx.set_global(
            "dock_is_ours",
            f64::from(u8::from(here.is_some() && here == self.water)),
        );
    }
}

impl Behaviour for Works {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !ctx.has_water_bodies() {
            return;
        }
        let Some(dry) = self.dug else {
            // The ground streams in over the first frames.
            if ctx.terrain_height_at(self.to.x, self.to.z).is_some() && self.dig(ctx) {
                self.dug = Some(0.0);
                self.stand_crates(ctx);
            }
            return;
        };
        self.dug = Some(dry + dt);
        if self.water.is_none() && dry >= self.dry_for {
            self.let_in(ctx);
        }
        self.measure(ctx);
        let Some(water) = self.water else {
            return;
        };
        if ctx.key_pressed(Key::F) {
            self.drained = !self.drained;
            let level = if self.drained { FLOOR - 1.0 } else { SEA };
            ctx.water_set_level(water, level, self.rate);
        }
        if ctx.key_pressed(Key::M) {
            self.muddy = !self.muddy;
            let (color, clarity) = match self.muddy {
                true => (Color::rgb(0.42, 0.27, 0.12), 1.5),
                false => (Color::rgb(0.1, 0.3, 0.3), 12.0),
            };
            ctx.water_set_look(water, color, clarity);
        }
    }
}

/// Counts what goes into water.
#[system(stage = update, on_event = "water.Enter", main_thread)]
fn splash(ctx: &SystemCtx, events: Events) {
    let mut engine = ctx.engine();
    let entered = events
        .iter()
        .filter(|event| event.data::<WaterEvent>().is_some())
        .count();
    let so_far = engine.global("splashes");
    engine.set_global("splashes", so_far + entered as f64);
}

/// How much poured water there is, and how deep the deepest thing in it sits.
#[system(stage = update, main_thread)]
fn gauge(ctx: &SystemCtx, mut water: Query<&WaterBody>, mut wet: Query<&InWater>) {
    let area: f32 = water.iter().map(|body| body.area).sum();
    let afloat = wet.iter().filter(|it| it.submerged < 1.0).count();
    let mut engine = ctx.engine();
    engine.set_global("water_area", f64::from(area));
    engine.set_global("afloat", afloat as f64);
}

ackee::module!("canal_rust", [Works], systems: [splash, gauge]);
