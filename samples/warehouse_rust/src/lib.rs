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
            aisle_pitch: 4.6,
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
                        // Along the bay, which runs across the aisle: the rack is 4.4 m wide
                        // and five props sit along it.
                        let offset = (slot as f32 - (self.slots - 1.0) * 0.5) * self.slot_pitch;
                        let prop = self.prop_at(aisle, bay, shelf, slot);
                        ctx.spawn_prefab(
                            &format!("prefabs/prop{prop:02}.ron"),
                            &Transform::from_xyz(x + offset, y, z),
                        );
                        placed += 1;
                    }
                }
            }
        }
        ctx.set_global("props", f64::from(placed));
    }
}

/// Flies the camera down the middle aisle, then across the ends of the others, then back.
///
/// The two halves are what the sample is measuring. Down an aisle almost nothing is visible and
/// almost everything is behind something, which is the depth pyramid's case. Across the ends
/// every aisle opens up one after another, which is the case a single-phase occlusion test gets
/// wrong — what was hidden a frame ago is in full view now.
#[derive(Component, Debug)]
pub struct FlyThrough {
    /// Seconds spent flying down the aisle, and seconds crossing the ends.
    #[property]
    aisle_seconds: f32,
    #[property]
    cross_seconds: f32,
    #[property]
    speed: f32,
    #[property]
    height: f32,
}

impl Default for FlyThrough {
    fn default() -> Self {
        Self {
            aisle_seconds: 9.0,
            cross_seconds: 6.0,
            speed: 13.0,
            height: 1.8,
        }
    }
}

impl FlyThrough {
    /// Where the camera is and what it looks at, at `elapsed` seconds. One function of time and
    /// nothing else, so the path is the same however the frames fall.
    fn at(&self, elapsed: f32) -> (Vec3, Vec3) {
        let aisle = self.aisle_seconds.max(0.5);
        let cross = self.cross_seconds.max(0.5);
        let cycle = 2.0 * (aisle + cross);
        let t = elapsed - (elapsed / cycle).floor() * cycle;
        let half = aisle + cross;
        // The second half is the first run backwards, so the loop closes without a jump.
        let (t, back) = if t < half {
            (t, false)
        } else {
            (t - half, true)
        };
        let (position, target) = if t < aisle {
            // Down the aisle: Z falls, looking the way it is going.
            let z = 100.0 - self.speed * t;
            (
                Vec3::new(0.0, self.height, z),
                Vec3::new(0.0, self.height, z - 20.0),
            )
        } else {
            // Across the ends: X rises, looking down the aisles it passes.
            let s = t - aisle;
            let x = -44.0 + self.speed * s;
            (
                Vec3::new(x, self.height, 100.0 - self.speed * aisle),
                Vec3::new(x, self.height, 20.0),
            )
        };
        if back {
            (
                Vec3::new(-position.x, position.y, -position.z),
                Vec3::new(-target.x, target.y, -target.z),
            )
        } else {
            (position, target)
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
