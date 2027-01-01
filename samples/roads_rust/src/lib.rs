//! The roads sample (ABI 1.62) in Rust: building on the island while the game runs. The same as
//! samples/roads_cpp.
//!
//! `Works` builds three roads with [`Context::road_build`]. One leaves the hillside and goes on as
//! a bridge, which the call sees to by itself. [`Context::road_junction_build`] joins them. Then it
//! asks for plots beside the north road ([`Context::terrain_buildable`]) and levels those that are
//! clear ([`Context::terrain_level_area`]).
//!
//! - O shows and hides how steep the ground is ([`Context::overlay_set`]).
//! - The system `measures` finds roads with a query and adds up their length and how much of it is
//!   bridge, which `Works` keeps in globals.

use ackee::prelude::*;

/// Where the roads meet.
const MIDDLE: (f32, f32) = (-290.0, 0.0);
/// The cells of the overlay along a side, and their size in metres.
const CELLS: usize = 40;
const CELL: f32 = 8.0;

/// Green, yellow, red.
const SCALE: [Color; 3] = [
    Color::rgb(0.1, 0.6, 0.2),
    Color::rgb(0.95, 0.8, 0.1),
    Color::rgb(0.85, 0.1, 0.1),
];

#[derive(Component, Debug, Default)]
pub struct Works {
    /// How strongly the overlay shows at the start, 0 to 1.
    #[property]
    overlay: f32,
    roads: bool,
    plots: bool,
}

impl Works {
    /// A road whose ends and middle are `height` over the ground, or at a height of their own.
    fn path(ctx: &Context<'_>, places: &[(f32, f32, Option<f32>)]) -> Option<Vec<RoadPoint>> {
        (places.iter())
            .map(|&(x, z, height)| {
                let ground = ctx.terrain_height_at(x, z)?;
                Some(Vec3::new(x, height.unwrap_or(ground + 0.2), z).into())
            })
            .collect()
    }

    fn build(&mut self, ctx: &mut Context<'_>) -> Option<()> {
        let (x, z) = MIDDLE;
        let level = ctx.terrain_height_at(x, z)? + 0.2;
        let at = |dx: f32, dz: f32, height: Option<f32>| (x + dx, z + dz, height);
        let west = Self::path(
            ctx,
            &[
                at(-16.0, 0.0, Some(level)),
                at(-70.0, 8.0, Some(level)),
                at(-150.0, 50.0, Some(level - 2.0)),
            ],
        )?;
        let east = Self::path(
            ctx,
            &[
                at(16.0, 0.0, Some(level)),
                at(60.0, -6.0, None),
                at(110.0, -30.0, None),
            ],
        )?;
        let north = Self::path(
            ctx,
            &[
                at(0.0, -16.0, Some(level)),
                at(6.0, -70.0, None),
                at(30.0, -130.0, None),
            ],
        )?;
        let profile = RoadProfile::kerbed(8.0, 1.5, 0.15);
        let roads: Vec<Entity> = [west, east, north]
            .iter()
            .filter_map(|path| ctx.road_build(path, &profile))
            .collect();
        ctx.set_global("roads", roads.len() as f64);
        let junction = ctx.road_junction_build(&roads, &[], 0, 0.4, true);
        ctx.set_global("junction", f64::from(u8::from(junction.is_some())));
        Some(())
    }

    /// Levels ground beside the north road, where there is room.
    fn level_plots(&self, ctx: &mut Context<'_>) {
        let (x, z) = MIDDLE;
        // Plots on both sides of the north road, and one on the road itself, which is refused.
        let mut plots = 0;
        for (dx, dz) in [(27.0, -62.0), (-18.0, -62.0), (-10.0, -92.0), (6.0, -70.0)] {
            let size = Vec2::new(16.0, 14.0);
            let mut area = GroundArea::new(Vec3::new(x + dx, 0.0, z + dz), size, 0.1);
            area.max_slope = 0.65;
            let Some(ground) = ctx.terrain_buildable(&area) else {
                continue;
            };
            if ground.is_clear() {
                ctx.terrain_level_area(&area, ground.mean, 5.0, TerrainClear::ALL);
                plots += 1;
            }
        }
        ctx.set_global("plots", f64::from(plots));
        self.survey(ctx);
    }

    /// How steep the ground is, as an overlay: a rise over a run to a cell.
    fn survey(&self, ctx: &mut Context<'_>) {
        let side = CELLS as f32 * CELL;
        let origin = Vec3::new(MIDDLE.0 - side * 0.5, 0.0, MIDDLE.1 - side * 0.5);
        let mut values = Vec::with_capacity(CELLS * CELLS);
        for row in 0..CELLS {
            for column in 0..CELLS {
                let x = origin.x + (column as f32 + 0.5) * CELL;
                let z = origin.z + (row as f32 + 0.5) * CELL;
                let rise = |dx: f32, dz: f32| {
                    let a = ctx.terrain_height_at(x - dx, z - dz)?;
                    Some((ctx.terrain_height_at(x + dx, z + dz)? - a).abs() / CELL)
                };
                let along = rise(CELL * 0.5, 0.0).unwrap_or(f32::NAN);
                values.push(along.max(rise(0.0, CELL * 0.5).unwrap_or(f32::NAN)));
            }
        }
        let grid = OverlayGrid {
            columns: CELLS as u32,
            rows: CELLS as u32,
            origin,
            cell: CELL,
            values: &values,
            colors: &SCALE,
            low: 0.0,
            high: 0.6,
            smooth: false,
            heights: None,
        };
        ctx.overlay_set("slope", &grid);
        self.show(ctx);
    }

    fn show(&self, ctx: &mut Context<'_>) {
        ctx.overlay_show((self.overlay > 0.0).then_some("slope"), self.overlay);
    }
}

impl Behaviour for Works {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if !ctx.has_world_building() {
            return;
        }
        if !self.roads {
            // The ground streams in over the first frames.
            self.roads = self.build(ctx).is_some();
            return;
        }
        if !self.plots {
            // A tick later: a new road stands in the way of things from the next one on.
            self.level_plots(ctx);
            self.plots = true;
        }
        // The bridge's deck and the ground a long way under it.
        let (x, z) = (MIDDLE.0 - 110.0, MIDDLE.1 + 25.0);
        let down = ctx.raycast(Vec3::new(x, 200.0, z), -Vec3::Y, 300.0, None);
        let ground = ctx.terrain_height_at(x, z);
        if let (Some(deck), Some(ground)) = (down, ground) {
            ctx.set_global(
                "deck_over_ground",
                f64::from(200.0 - deck.distance - ground),
            );
        }
        if let Some(tally) = ctx.resource::<Tally>().copied() {
            ctx.set_global("road_metres", f64::from(tally.metres));
            ctx.set_global("bridge_metres", f64::from(tally.raised));
        }
        if ctx.key_pressed(Key::O) {
            self.overlay = if self.overlay > 0.0 { 0.0 } else { 0.6 };
            self.show(ctx);
        }
        if self.overlay > 0.0 {
            let size = ctx.ui_screen_size();
            let bar = Rect::new(size.x - 260.0, size.y - 60.0, 220.0, 16.0);
            ctx.overlay_legend(bar, &SCALE, "flat", "steep");
        }
    }
}

/// How much road there is.
#[repr(C)]
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct Tally {
    metres: f32,
    raised: f32,
}

/// Adds the roads up, from their components.
#[system(stage = update)]
fn measures(mut tally: ResMut<Tally>, mut roads: Query<&Road>) {
    *tally = Tally::default();
    for road in roads.iter() {
        tally.metres += road.length;
        tally.raised += road.raised;
    }
}

ackee::module!("roads_rust", [Works], resources: [Tally], systems: [measures]);
