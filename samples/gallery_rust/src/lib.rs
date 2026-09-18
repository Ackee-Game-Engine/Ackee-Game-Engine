//! Phase 18's virtual geometry sample in Rust: a gallery of statues nobody could draw whole.
//! `samples/gallery_cpp` implements the same components in C++20; both run the shared scene in
//! `samples/gallery_assets` and behave identically.
//!
//! [`Gallery`] places the statues at begin-play — a pedestal and a statue at every plinth of two
//! rows — from the prefabs `make_gallery_assets` wrote. Each statue is a single surface of a
//! quarter of a million triangles, and the scene holds several times that; what reaches the
//! rasterizer is a few thousand clusters, chosen per frame from how large each one would be on
//! the screen.
//!
//! What the sample is *for* is the thing a warehouse cannot show. There, culling decides whether
//! a crate is drawn at all, and a crate is forty triangles either way. Here nothing is hidden —
//! the hall is open and every statue is in frame — and the only question is how much of each one
//! this frame needs. [`Curator`] walks the hall so the answer keeps changing: the statue the
//! camera is beside is streamed to its finest clusters while the one at the far end is four.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares them),
//! so the placement is integer arithmetic and plain floating point, in the order written, and
//! every value that carries across a frame is a property.

use ackee::prelude::*;

/// Statue models `make_gallery_assets` wrote, and pedestal models.
const STATUES: u32 = 5;
const PEDESTALS: u32 = 3;

/// Builds the gallery once, at begin-play: a pedestal and a statue at every plinth of two rows
/// down a hall.
///
/// Which statue goes where is a hash of the plinth rather than a walk through the variants, so
/// neighbours differ and the same gallery is built every run and in both languages.
#[derive(Component, Debug)]
pub struct Gallery {
    /// Plinths down each side of the hall.
    #[property]
    plinths: f32,
    /// Metres between plinths along the hall, and across it between the two rows.
    #[property]
    pitch: f32,
    #[property]
    span: f32,
    /// Whether the gallery has been put up. Spawning happens once; a component's `on_tick` runs
    /// for as long as the entity exists.
    #[property]
    built: bool,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            plinths: 8.0,
            pitch: 9.0,
            span: 11.0,
            built: false,
        }
    }
}

impl Gallery {
    /// Where plinth `index` of `side` stands.
    fn plinth(&self, index: u32, side: u32) -> (f32, f32) {
        let z = (index as f32 - (self.plinths - 1.0) * 0.5) * self.pitch;
        let x = if side == 0 { -self.span } else { self.span } * 0.5;
        (x, z)
    }

    /// Which model stands at a plinth. A cheap integer hash, so neighbours differ and the
    /// answer is the same everywhere.
    fn model_at(index: u32, side: u32, count: u32) -> u32 {
        let mixed = index.wrapping_mul(73_856_093) ^ side.wrapping_mul(19_349_663);
        mixed % count
    }
}

impl Behaviour for Gallery {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        if self.built {
            return;
        }
        self.built = true;
        let plinths = self.plinths as u32;
        let mut placed = 0u32;
        for index in 0..plinths {
            for side in 0..2u32 {
                let (x, z) = self.plinth(index, side);
                let pedestal = Self::model_at(index, side, PEDESTALS);
                ctx.spawn_prefab(
                    &format!("prefabs/pedestal{pedestal}.ron"),
                    &Transform::from_xyz(x, 0.0, z),
                );
                // The statue stands on top of its pedestal. A pedestal is 0.7 m of stacked
                // blocks and the displaced sphere reaches about 0.53 m below its own origin at
                // its deepest, so 1.25 m puts the deepest fold on the top step. Lower and the
                // statue sits in its plinth.
                let statue = Self::model_at(index, side, STATUES);
                ctx.spawn_prefab(
                    &format!("prefabs/statue{statue}.ron"),
                    &Transform::from_xyz(x, 1.25, z),
                );
                placed += 1;
            }
        }
        ctx.set_global("statues", f64::from(placed));
    }
}

/// Turns a statue on its pedestal, so the camera sees every side of one as it passes.
///
/// A rotating statue is also what makes the cut visibly *chosen* rather than baked: the clusters
/// facing away are dropped and the ones coming round are expanded, frame by frame, with the
/// camera standing still.
#[derive(Component, Debug, Default)]
pub struct Turntable {
    /// Turns a second.
    #[property]
    speed: f32,
    /// The angle so far, in turns. A property, so it survives a hot reload and a save.
    #[property]
    angle: f32,
}

impl Behaviour for Turntable {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.angle += self.speed * dt;
        // Wrapped, so the angle stays exact however long a run is: a float that has counted to
        // ten thousand has lost the small turns.
        self.angle -= self.angle.floor();
        let mut transform = ctx.transform();
        transform.rotation = Quat::from_rotation_y(self.angle * std::f32::consts::TAU);
        ctx.set_transform(&transform);
    }
}

/// Sweeps the hall's spot light from one end to the other and back.
///
/// Its job in the sample is the shadows: a moving light means the cascades pick a cut of their
/// own every frame, at their own coarser error, and a statue's shadow has to keep up with the
/// statue.
#[derive(Component, Debug, Default)]
pub struct Spotlight {
    /// Metres a second along the hall.
    #[property]
    speed: f32,
    /// Half the length it sweeps.
    #[property]
    reach: f32,
    #[property]
    elapsed: f32,
}

impl Behaviour for Spotlight {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        // A triangle wave: down the hall and back, at a constant speed, with no trigonometry to
        // disagree about between two languages.
        let length = self.reach * 4.0;
        let along = (self.elapsed * self.speed).rem_euclid(length.max(1e-3));
        let z = if along < length * 0.5 {
            along - self.reach
        } else {
            length * 0.5 - along + self.reach
        };
        let mut transform = ctx.transform();
        transform.translation = Vec3::new(0.0, 7.0, z);
        transform = transform.looking_at(Vec3::new(0.0, 1.2, z), Vec3::Y);
        ctx.set_transform(&transform);
    }
}

/// Walks the camera down the hall, turns at the end, and comes back up the other side.
///
/// Four straight legs at a constant speed, so where the camera is depends on the elapsed time
/// and nothing else: a replay puts it in the same place every run and both languages agree on
/// where that is. A walk rather than a fly, because the interesting distances here are the ones
/// a person stands at — a metre from one statue and thirty from the next.
#[derive(Component, Debug)]
pub struct Curator {
    /// Metres a second.
    #[property]
    speed: f32,
    /// Half the hall's length and half its width.
    #[property]
    length: f32,
    #[property]
    width: f32,
    /// Eye height.
    #[property]
    height: f32,
    #[property]
    elapsed: f32,
}

impl Default for Curator {
    fn default() -> Self {
        Self {
            speed: 5.0,
            length: 34.0,
            width: 3.2,
            height: 1.7,
            elapsed: 0.0,
        }
    }
}

impl Behaviour for Curator {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.elapsed += dt;
        let (along, across) = (self.length * 2.0, self.width * 2.0);
        let lap = (along + across) * 2.0;
        let at = (self.elapsed * self.speed).rem_euclid(lap.max(1e-3));
        // Up one side, across, back down the other, across again.
        let (position, forward) = if at < along {
            (
                Vec3::new(-self.width, self.height, -self.length + at),
                Vec3::new(0.0, 0.0, 1.0),
            )
        } else if at < along + across {
            let step = at - along;
            (
                Vec3::new(-self.width + step, self.height, self.length),
                Vec3::new(1.0, 0.0, 0.0),
            )
        } else if at < along * 2.0 + across {
            let step = at - along - across;
            (
                Vec3::new(self.width, self.height, self.length - step),
                Vec3::new(0.0, 0.0, -1.0),
            )
        } else {
            let step = at - along * 2.0 - across;
            (
                Vec3::new(self.width - step, self.height, -self.length),
                Vec3::new(-1.0, 0.0, 0.0),
            )
        };
        // Looking a little across the hall rather than straight ahead, so a statue is always
        // passing close by on one side and the far row is in the distance on the other.
        let target = position + forward * 6.0 + Vec3::new(-position.x * 0.5, -0.3, 0.0);
        let mut transform = ctx.transform();
        transform.translation = position;
        transform = transform.looking_at(target, Vec3::Y);
        ctx.set_transform(&transform);
        ctx.set_global("camera_z", f64::from(position.z));
    }
}

/// The status line: what the gallery holds and where the camera is in it.
#[derive(Component, Debug, Default)]
pub struct GalleryHud;

impl Behaviour for GalleryHud {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let statues = ctx.global("statues") as i64;
        let z = ctx.global("camera_z");
        ctx.set_status(&format!("{statues} statues | camera z {z:.0} m"));
    }
}

ackee::module!(
    "gallery_rust",
    [Gallery, Turntable, Spotlight, Curator, GalleryHud]
);
