//! Phase 17's GPU-driven rendering sample in Rust: a warehouse of twenty thousand props.
//! `samples/warehouse_cpp` implements the same components in C++20; both run the shared scene
//! in `samples/warehouse_assets` and behave identically.
//!
//! [`Warehouse`] builds the building at begin-play — twelve hundred and fifty bays of racking
//! and twenty thousand crates, barrels and pipe bundles on them — from the prefabs
//! `make_warehouse_assets` wrote. Nothing after that touches them: they are static geometry,
//! which is exactly what the meshlet path is for. What moves is [`Forklift`], three
//! [`Conveyor`] crates and the [`FlyThrough`] camera.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the placement is integer arithmetic and plain floating point, in the order
//! written, and every value that carries across a frame is a property.

use ackee::prelude::*;

/// Prop variants `make_warehouse_assets` wrote, which is how many prefabs there are to place.
const PROPS: u32 = 96;

/// Builds the warehouse once, at begin-play: a bay of racking at every (aisle, bay), and a prop
/// in every slot of every shelf of every bay.
///
/// The prop is chosen by a hash of the slot rather than at random, so the same warehouse is
/// built every run and in both languages — and so neighbouring shelves are not all the same
/// crate, which would make the cone test look better than it is.
#[derive(Component, Debug)]
pub struct Warehouse {
    #[property]
    aisles: f32,
    #[property]
    bays: f32,
    #[property]
    shelves: f32,
    #[property]
    slots: f32,
    /// Metres between aisles, between bays along an aisle, and between props on a shelf.
    #[property]
    aisle_pitch: f32,
    #[property]
    bay_pitch: f32,
    #[property]
    slot_pitch: f32,
    /// The lowest shelf's height and the gap to the next, matching the rack model.
    #[property]
    shelf_base: f32,
    #[property]
    shelf_height: f32,
    /// Whether the building has been put up. Spawning happens once; a component's `on_tick`
    /// runs for as long as the entity exists.
    #[property]
    built: bool,
}

impl Default for Warehouse {
    fn default() -> Self {
        Self {
            aisles: 20.0,
            bays: 50.0,
            shelves: 4.0,
            slots: 5.0,
            aisle_pitch: 7.0,
            bay_pitch: 4.6,
            slot_pitch: 0.85,
            shelf_base: 0.9,
            shelf_height: 1.05,
            built: false,
        }
    }
}

impl Warehouse {
    /// The middle of aisle `a`, along X.
    fn aisle_x(&self, a: u32) -> f32 {
        (a as f32 - (self.aisles - 1.0) * 0.5) * self.aisle_pitch
    }

    /// The middle of bay `b`, along Z.
    fn bay_z(&self, b: u32) -> f32 {
        (b as f32 - (self.bays - 1.0) * 0.5) * self.bay_pitch
    }

    /// Which prop goes in a slot. A cheap integer hash of the three coordinates: the same
    /// answer everywhere, and neighbours that do not march through the variants in order.
    fn prop_at(&self, aisle: u32, bay: u32, shelf: u32, slot: u32) -> u32 {
        let mixed = aisle.wrapping_mul(73_856_093)
            ^ bay.wrapping_mul(19_349_663)
            ^ shelf.wrapping_mul(83_492_791)
            ^ slot.wrapping_mul(2_654_435_761);
        mixed % PROPS
    }
}

impl Behaviour for Warehouse {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if self.built {
            return;
        }
        self.built = true;
        let (aisles, bays) = (self.aisles as u32, self.bays as u32);
        let (shelves, slots) = (self.shelves as u32, self.slots as u32);
        let mut placed = 0u32;
        for aisle in 0..aisles {
            let x = self.aisle_x(aisle);
            for bay in 0..bays {
                let z = self.bay_z(bay);
                ctx.spawn_prefab("prefabs/rack.ron", &Transform::from_xyz(x, 0.0, z));
                for shelf in 0..shelves {
                    let y = self.shelf_base + self.shelf_height * shelf as f32;
                    for slot in 0..slots {
                        // Along the bay, which runs the way the aisle does: the bay is 4.4 m
                        // long and five props stand along it.
                        let offset = (slot as f32 - (self.slots - 1.0) * 0.5) * self.slot_pitch;
                        let prop = self.prop_at(aisle, bay, shelf, slot);
                        ctx.spawn_prefab(
                            &format!("prefabs/prop{prop:02}.ron"),
                            &Transform::from_xyz(x, y, z + offset),
                        );
                        placed += 1;
                    }
                }
            }
        }
        ctx.set_global("props", f64::from(placed));
    }
}

/// Flies the camera down one aisle, across the end, back up another, and across again.
///
/// The four legs are what the sample is measuring. Down an aisle almost nothing is visible and
/// almost everything is behind a wall of racking, which is the depth pyramid's case. Across an
/// end every aisle opens up one after another, which is the case a single-phase occlusion test
/// gets wrong: what was hidden a frame ago is in full view now.
///
/// The path is a loop of four straight legs walked at a constant speed, so where the camera is
/// depends on the elapsed time and nothing else — a replay puts it in the same place every run,
/// and both languages agree on where that is.
#[derive(Component, Debug)]
pub struct FlyThrough {
    /// Metres a second, along every leg.
    #[property]
    speed: f32,
    /// Eye height.
    #[property]
    height: f32,
    /// How far down the building the aisle legs run, from `+reach` to `-reach`. The racking
    /// ends a little inside this, so both turns happen in the cross-aisle.
    #[property]
    reach: f32,
    /// How far across the building the cross legs run. A multiple of the aisle pitch, so the
    /// second aisle leg is down an aisle rather than through a rack.
    #[property]
    across: f32,
}

impl Default for FlyThrough {
    fn default() -> Self {
        Self {
            speed: 13.0,
            height: 1.8,
            reach: 118.0,
            across: 42.0,
        }
    }
}

impl FlyThrough {
    /// Where the camera is and what it looks at, at `elapsed` seconds.
    fn at(&self, elapsed: f32) -> (Vec3, Vec3) {
        let reach = self.reach.max(1.0);
        let across = self.across.max(1.0);
        let down = 2.0 * reach;
        let loop_length = 2.0 * (down + across);
        let speed = self.speed.max(0.1);
        let mut d = elapsed * speed;
        d -= (d / loop_length).floor() * loop_length;
        let h = self.height;
        // Leg one: down the first aisle. Leg two: across the far end, looking back down the
        // aisles it passes. Leg three: up the second aisle. Leg four: across the near end.
        if d < down {
            let z = reach - d;
            (Vec3::new(0.0, h, z), Vec3::new(0.0, h, z - 20.0))
        } else if d < down + across {
            let x = -(d - down);
            (Vec3::new(x, h, -reach), Vec3::new(x, h, -reach + 20.0))
        } else if d < 2.0 * down + across {
            let z = -reach + (d - down - across);
            (Vec3::new(-across, h, z), Vec3::new(-across, h, z + 20.0))
        } else {
            let x = -across + (d - 2.0 * down - across);
            (Vec3::new(x, h, reach), Vec3::new(x, h, reach - 20.0))
        }
    }
}

impl Behaviour for FlyThrough {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let (position, target) = self.at(ctx.elapsed() as f32);
        let transform = Transform {
            translation: position,
            ..ctx.transform()
        }
        .looking_at(target, Vec3::Y);
        ctx.set_transform(&transform);
        ctx.set_global("camera_z", f64::from(position.z));
    }
}

/// Drives the forklift up and down an aisle, turning at each end.
#[derive(Component, Debug)]
pub struct Forklift {
    #[property]
    speed: f32,
    #[property]
    from: f32,
    #[property]
    to: f32,
    /// 1 toward `to`, -1 toward `from`.
    #[property]
    heading: f32,
    #[property]
    at: f32,
}

impl Default for Forklift {
    fn default() -> Self {
        Self {
            speed: 7.0,
            from: -95.0,
            to: 95.0,
            heading: -1.0,
            at: 90.0,
        }
    }
}

impl Behaviour for Forklift {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.at += self.speed * self.heading * dt;
        if self.at <= self.from {
            self.at = self.from;
            self.heading = 1.0;
        } else if self.at >= self.to {
            self.at = self.to;
            self.heading = -1.0;
        }
        let mut transform = ctx.transform();
        transform.translation.z = self.at;
        // Facing the way it is going: no quaternion helpers, so both languages agree bit for
        // bit on what "turned around" means.
        let angle = if self.heading > 0.0 {
            0.0
        } else {
            std::f32::consts::PI
        };
        transform.rotation = Quat::from_xyzw(0.0, (angle * 0.5).sin(), 0.0, (angle * 0.5).cos());
        ctx.set_transform(&transform);
        ctx.set_global("forklift", f64::from(self.at));
    }
}

/// A crate riding a belt along the aisle, back to the start when it reaches the end.
#[derive(Component, Debug)]
pub struct Conveyor {
    #[property]
    speed: f32,
    #[property]
    from: f32,
    #[property]
    to: f32,
    #[property]
    at: f32,
}

impl Default for Conveyor {
    fn default() -> Self {
        Self {
            speed: 4.5,
            from: -100.0,
            to: 100.0,
            at: 0.0,
        }
    }
}

impl Behaviour for Conveyor {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.at += self.speed * dt;
        if self.at > self.to {
            self.at = self.from + (self.at - self.to);
        }
        let mut transform = ctx.transform();
        transform.translation.z = self.at;
        ctx.set_transform(&transform);
    }
}

/// The status line: what the warehouse holds and where the camera is in it.
#[derive(Component, Debug, Default)]
pub struct WarehouseHud;

impl Behaviour for WarehouseHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let props = ctx.global("props") as i64;
        let z = ctx.global("camera_z");
        ctx.set_status(&format!("{props} props | camera z {z:.0} m"));
    }
}

ackee::module!(
    "warehouse_rust",
    [Warehouse, FlyThrough, Forklift, Conveyor, WarehouseHud]
);
