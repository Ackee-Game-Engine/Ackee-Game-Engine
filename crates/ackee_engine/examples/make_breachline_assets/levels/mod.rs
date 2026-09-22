//! The campaign: what a level is, the architecture levels share, and the tables the game reads.
//!
//! A level is described once and written twice - as a scene file, which is what the engine
//! loads, and as a row of `layout.rs`, which is what the game's code reads to know where things
//! start - so that the two cannot disagree. A level is sectors in an order: each has an
//! objective, meeting it unlocks the door out, and the last door leads to the way out.
//!
//! What makes ten levels ten different places is mostly not here. This module is the grammar -
//! a room with walls and doorways, the frames and lamps a ship's room has - and each level's
//! own file is what it says with it: its materials, its props, its light, what it asks of the
//! player and what it sends against them.

use std::f32::consts::FRAC_PI_2;
use std::fmt::Write as _;
use std::path::Path;

use crate::kit;
use crate::mesh::{Axis, V3};
use crate::scene::{self, KINDS, Scene, num, vec};

mod l01_halcyon;
mod l02_meridian;
mod l03_cinder;
mod l04_deepcore;
mod l05_foundry;
mod l06_arcadia;
mod l07_frost;
mod l08_spire;
mod l09_basilisk;
mod l10_nexus;

/// What a sector asks of the player before its door unlocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Objective {
    /// Destroy every machine in it.
    Clear,
    /// Carry off this many of the level's items.
    Collect(u32),
    /// Destroy this many of the level's targets.
    Destroy(u32),
    /// Work this many of the level's consoles, each of which takes holding Interact.
    Activate(u32),
    /// Stay alive in it for this many seconds.
    Hold(f32),
    /// Kill the level's boss.
    Boss,
    /// Just get across it.
    Reach,
}

#[derive(Debug, Clone)]
pub struct Sector {
    pub name: &'static str,
    /// The least corner and the greatest: deck to ceiling, wall to wall.
    pub lo: V3,
    pub hi: V3,
    /// Where a player who has fallen out of the level is put back.
    pub entry: V3,
    pub objective: Objective,
    /// Whether its ground is terrain, whose height the game has to ask for.
    pub outdoor: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Door {
    /// The middle of its threshold.
    pub foot: V3,
    /// Whether it is in a wall that faces along X, rather than along Z.
    pub along_x: bool,
    /// Which side the player comes to it from: +1 from the greater Z (or X), -1 from the lesser.
    pub toward: f32,
}

impl Door {
    /// The way from the door to a player walking up to it, along the deck.
    pub fn forward(&self) -> V3 {
        if self.along_x {
            [self.toward, 0.0, 0.0]
        } else {
            [0.0, 0.0, self.toward]
        }
    }

    /// Where the lamp over it hangs: red while it is locked and green once it is not.
    pub fn lamp(&self) -> V3 {
        let f = self.forward();
        [
            self.foot[0] + f[0] * 0.9,
            self.foot[1] + kit::DOOR_HEIGHT + 0.3,
            self.foot[2] + f[2] * 0.9,
        ]
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Spawn {
    pub sector: usize,
    pub kind: usize,
    /// Where it starts, at the height of the ground under it.
    pub at: V3,
    /// 0 is there when the sector is entered. Later waves arrive as the objective is met, one
    /// for each step of it; or, in a sector to be held, one every twenty seconds.
    pub wave: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Hazard {
    pub lo: V3,
    pub hi: V3,
    /// Health a second, before the difficulty scales it.
    pub damage: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Pad {
    /// Where it is, on the deck. The game takes a player to be on it by their feet, which are
    /// 0.9 of a metre below where their transform says they are.
    pub at: V3,
    /// The speed it throws the player upwards at.
    pub boost: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct Boss {
    /// 0 the Warden, 1 the Overmind: the same bones, and the second has more to it.
    pub kind: u32,
    pub core: V3,
    pub sector: usize,
    pub health: f32,
}

/// How the player gets about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Walk = 0,
    /// No down: thrust along the view, drift, and brake.
    ZeroG = 1,
    /// Walking on something with no grip: speed builds and sheds slowly.
    Ice = 2,
}

#[derive(Debug, Clone)]
pub struct Level {
    pub file: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub briefing: Vec<&'static str>,
    /// Metres a second squared, downwards, for the player. The ship's decks are 15.
    pub gravity: f32,
    pub movement: Movement,
    /// Which footstep a walk makes: `step`, `step_rock`, `step_snow`.
    pub footstep: &'static str,
    /// Where the player starts, and the way they face, in degrees of yaw.
    pub start: [f32; 4],
    /// Where the level ends, once its last door is open, and how near is near enough.
    pub exit: V3,
    pub exit_radius: f32,
    /// If not zero: once the last objective is met every door opens and the player has this
    /// many seconds to reach the exit.
    pub escape_seconds: f32,
    pub sectors: Vec<Sector>,
    /// One a sector: the door out of it.
    pub doors: Vec<Door>,
    pub spawns: Vec<Spawn>,
    /// 0 health, 1 ammunition, 2 the scattergun, 3 the rail lance.
    pub pickups: Vec<(usize, V3)>,
    pub crates: Vec<V3>,
    pub barrels: Vec<V3>,
    /// What [`Objective::Collect`] collects, and what the HUD calls one of them.
    pub items: Vec<V3>,
    pub item_name: &'static str,
    /// What [`Objective::Destroy`] destroys, what the HUD calls one, and how much it takes.
    pub targets: Vec<V3>,
    pub target_name: &'static str,
    pub target_health: f32,
    /// What [`Objective::Activate`] works, what the HUD calls one, and how long each takes.
    pub consoles: Vec<V3>,
    pub console_name: &'static str,
    pub console_seconds: f32,
    pub hazards: Vec<Hazard>,
    pub hazard_name: &'static str,
    pub pads: Vec<Pad>,
    pub boss: Option<Boss>,
    pub pool: [usize; KINDS],
    /// A finishing time worth a bonus to beat.
    pub par_seconds: f32,
}

impl Level {
    /// A level with nothing in it, for a level's file to fill in what it has.
    pub fn new(file: &'static str, name: &'static str, tagline: &'static str) -> Self {
        Self {
            file,
            name,
            tagline,
            briefing: Vec::new(),
            gravity: 15.0,
            movement: Movement::Walk,
            footstep: "step",
            start: [0.0, 1.0, 0.0, 0.0],
            exit: [0.0; 3],
            exit_radius: 2.5,
            escape_seconds: 0.0,
            sectors: Vec::new(),
            doors: Vec::new(),
            spawns: Vec::new(),
            pickups: Vec::new(),
            crates: Vec::new(),
            barrels: Vec::new(),
            items: Vec::new(),
            item_name: "item",
            targets: Vec::new(),
            target_name: "target",
            target_health: 300.0,
            consoles: Vec::new(),
            console_name: "console",
            console_seconds: 4.0,
            hazards: Vec::new(),
            hazard_name: "DANGER",
            pads: Vec::new(),
            boss: None,
            pool: [0; KINDS],
            par_seconds: 600.0,
        }
    }

    pub fn spawn(&mut self, sector: usize, kind: usize, x: f32, z: f32, wave: u32) {
        let y = self.sectors[sector].lo[1];
        self.spawns.push(Spawn {
            sector,
            kind,
            at: [x, y, z],
            wave,
        });
    }

    /// A machine whose ground is not the sector's deck: one on a platform, on a hillside, or
    /// hanging in a shaft where there is no deck at all.
    pub fn spawn_at(&mut self, sector: usize, kind: usize, at: V3, wave: u32) {
        self.spawns.push(Spawn {
            sector,
            kind,
            at,
            wave,
        });
    }

    /// A sector that is a room: its bounds are the room's.
    pub fn sector(
        &mut self,
        name: &'static str,
        shell: &Room,
        entry: V3,
        objective: Objective,
    ) -> usize {
        self.sectors.push(Sector {
            name,
            lo: shell.lo,
            hi: shell.hi,
            entry,
            objective,
            outdoor: false,
        });
        self.sectors.len() - 1
    }

    /// Makes the pool big enough for what the level's sectors ask of it, and `spare` more of
    /// every kind it uses at all, for what a boss or a wave calls up beyond its spawns.
    pub fn fill_pool(&mut self, spare: usize) {
        for kind in 0..KINDS {
            let most = (0..self.sectors.len())
                .map(|sector| {
                    self.spawns
                        .iter()
                        .filter(|s| s.sector == sector && s.kind == kind)
                        .count()
                })
                .max()
                .unwrap_or(0);
            self.pool[kind] = self.pool[kind].max(if most > 0 { most + spare } else { 0 });
        }
    }

    /// No sector may need more of a kind at once than the level's pool holds. Waves are
    /// counted together, since nothing says the last one is dead when the next arrives.
    fn check(&self) {
        assert_eq!(
            self.doors.len(),
            self.sectors.len(),
            "{}: a door a sector",
            self.name
        );
        for sector in 0..self.sectors.len() {
            for kind in 0..KINDS {
                let wanted = self
                    .spawns
                    .iter()
                    .filter(|s| s.sector == sector && s.kind == kind)
                    .count();
                assert!(
                    wanted <= self.pool[kind],
                    "{}: sector {} wants {wanted} of kind {kind} and the pool has {}",
                    self.name,
                    sector + 1,
                    self.pool[kind]
                );
            }
        }
        let count = |objective: fn(&Objective) -> Option<u32>| {
            self.sectors
                .iter()
                .filter_map(|s| objective(&s.objective))
                .sum::<u32>() as usize
        };
        assert!(
            count(|o| if let Objective::Collect(n) = o {
                Some(*n)
            } else {
                None
            }) <= self.items.len(),
            "{}: items",
            self.name
        );
        assert!(
            count(|o| if let Objective::Destroy(n) = o {
                Some(*n)
            } else {
                None
            }) <= self.targets.len(),
            "{}: targets",
            self.name
        );
        assert!(
            count(|o| if let Objective::Activate(n) = o {
                Some(*n)
            } else {
                None
            }) <= self.consoles.len(),
            "{}: consoles",
            self.name
        );
    }
}

// ----- What a scene is lit and breathed by -----------------------------------------------------

/// A scene's `environment` section, and whether it has a sky.
#[derive(Debug, Clone)]
pub struct Air {
    pub exposure: f32,
    pub ambient: V3,
    /// Physics' gravity, for the crates and drums: not the player's, which is the game's.
    pub gravity: f32,
    /// Density, the height it is quoted at, how fast it thins above that, and its colour.
    pub fog: Option<(f32, f32, f32, V3)>,
    pub skybox: Option<&'static str>,
    pub sky_intensity: f32,
    /// The engine's computed sky instead of a painted one, as the `sky_atmosphere` section's
    /// fields written verbatim. A planet whose weather moves wants this rather than a `skybox`,
    /// because a painted sky cannot follow the clock and draws no cloud deck whatever the
    /// weather says - and because an atmosphere with its own scattering is how a world stops
    /// looking like Earth, which no amount of tinting a cube map manages.
    ///
    /// A raw block for the same reason [`Air::weather`] is one: it is seventeen numbers with
    /// good defaults, of which a planet changes five.
    pub atmosphere: Option<String>,
    /// The cloud deck over an atmosphere: its base, its top and how dense a metre of it is.
    /// How *much* cloud there is at any moment is the weather's `cloud_cover`, so this is set
    /// once and the storm presets do the rest.
    pub clouds: Option<(f32, f32, f32)>,
    /// The scene's `weather` section, written verbatim between its `Some((` and `))`, already
    /// indented for the environment. A raw block rather than a field per field: the section is
    /// a dozen numbers that two levels out of ten set, and a struct mirroring `WeatherDesc`
    /// here would be a second copy of the engine's defaults to keep in step.
    pub weather: Option<String>,
    /// Out of doors: a sun, given as its rotation in degrees, its colour and its strength. The
    /// sky it shines out of is the `skybox`, which `textures::write_sky` paints to match, or
    /// the `atmosphere`. Where there is `weather` the rotation is only what the light has
    /// before the first fixed step: from then on the clock owns it.
    pub sun: Option<(V3, V3, f32)>,
    /// Whether the sun casts shadows. Overcast light comes from the whole sky and casts none
    /// worth the name, and a sun a few degrees up puts the whole plain in the shadow of the rim.
    pub sun_shadows: bool,
    pub seed: u32,
}

impl Air {
    pub fn indoors(seed: u32) -> Self {
        Self {
            exposure: 1.35,
            ambient: [0.06, 0.066, 0.085],
            gravity: -9.81,
            fog: None,
            skybox: None,
            sky_intensity: 1.0,
            atmosphere: None,
            clouds: None,
            weather: None,
            sun: None,
            sun_shadows: true,
            seed,
        }
    }

    fn environment(&self) -> String {
        let mut text = String::new();
        let pad = "        ";
        let _ = writeln!(text, "{pad}exposure: {},", num(self.exposure));
        let _ = writeln!(
            text,
            "{pad}bloom_threshold: 1.0,\n{pad}bloom_intensity: 0.3,"
        );
        let _ = writeln!(
            text,
            "{pad}ambient_occlusion: Some((radius: 0.6, intensity: 1.1)),\n{pad}anti_aliasing: Taa,\n{pad}dynamic_gi: true,"
        );
        let _ = writeln!(
            text,
            "{pad}reflections: Some((mode: Auto, resolution: Half, distance: 60.0, max_roughness: 0.45)),"
        );
        let _ = writeln!(text, "{pad}gravity: {},", vec(&[0.0, self.gravity, 0.0]));
        if let Some((density, height, falloff, albedo)) = self.fog {
            let _ = writeln!(
                text,
                "{pad}fog: (density: {}, height: {}, falloff: {}, albedo: {}),",
                num(density),
                num(height),
                num(falloff),
                vec(&albedo)
            );
        }
        if let Some(skybox) = self.skybox {
            let _ = writeln!(
                text,
                "{pad}skybox: Some(\"{skybox}\"),\n{pad}sky_intensity: {},",
                num(self.sky_intensity)
            );
        }
        if let Some((bottom, top, density)) = self.clouds {
            let _ = writeln!(
                text,
                "{pad}volumetric_clouds: Some((bottom: {}, top: {}, density: {})),",
                num(bottom),
                num(top),
                num(density)
            );
        }
        if let Some(weather) = &self.weather {
            let _ = writeln!(text, "{pad}weather: Some((\n{weather}{pad})),");
        }
        let _ = writeln!(text, "{pad}seed: {},", self.seed);
        text
    }

    /// The entities the air is lit by: indoors a fill that is only the ambient term, since no
    /// sun reaches the inside of a ship; outdoors the sun, and on a planet whose weather moves
    /// the atmosphere the sun shines through, which is the ambient light and the sky the cloud
    /// deck hangs in as well as the thing overhead.
    fn lights(&self, scene: &mut Scene) {
        if let Some(atmosphere) = &self.atmosphere {
            scene.add(scene::entity(
                &[
                    "name: Some(\"Sky\")".into(),
                    format!("sky_atmosphere: Some(({atmosphere}))"),
                ],
                2,
            ));
        }
        match self.sun {
            None => scene.add(scene::entity(&[
                "name: Some(\"Fill\")".into(),
                "transform: (rotation: (-60.0, 20.0, 0.0))".into(),
                format!("directional_light: Some((color: (0.6, 0.7, 1.0), intensity: 0.0, ambient: {}))", vec(&self.ambient)),
            ], 2)),
            Some((rotation, colour, intensity)) => {
                // The clock owns a sun only where there is weather for it to keep: elsewhere
                // the flag would hand a hand-placed light to a clock that never ticks.
                let clock = if self.weather.is_some() {
                    ", sun: true"
                } else {
                    ""
                };
                scene.add(scene::entity(&[
                    "name: Some(\"Sun\")".into(),
                    format!("transform: (rotation: {})", vec(&rotation)),
                    format!("directional_light: Some((color: {}, intensity: {}, ambient: {}, shadows: {}{clock}))", vec(&colour), num(intensity), vec(&self.ambient), self.sun_shadows),
                ], 2));
            }
        }
    }
}

// ----- The architecture levels share ------------------------------------------------------------

/// What a level's rooms are made of and lit by.
#[derive(Debug, Clone)]
pub struct Theme {
    pub deck: String,
    pub wall: String,
    pub ceiling: String,
    /// The kit sheet for this level's dressing, and the kit sheet lit in the room's colour.
    pub kit: String,
    pub doors: String,
    /// The strength of a lamp under a five-metre ceiling; taller rooms' are brighter by the
    /// square of their height. Nothing, for a room whose power is out.
    pub lamp: f32,
    /// Light panels along the walls, and how bright.
    pub strips: f32,
    pub frames: bool,
    pub pipes: bool,
    pub rail: bool,
}

impl Theme {
    /// A theme out of three texture sets and the kit, everything a ship's room has switched on.
    pub fn of(deck: String, wall: String, ceiling: String) -> Self {
        Self {
            deck,
            wall,
            ceiling,
            kit: scene::kit_plain(),
            doors: scene::kit_material([1.0; 3], [1.0, 0.6, 0.15], 1.5),
            lamp: 2300.0,
            strips: 1.6,
            frames: true,
            pipes: true,
            rail: true,
        }
    }

    /// The same place with nothing on the walls: a cave, a shaft, a room a level dresses itself.
    pub fn bare(&self) -> Self {
        Self {
            frames: false,
            pipes: false,
            rail: false,
            ..self.clone()
        }
    }
}

/// Numbers out of a seed, for scattering rocks and wreckage: the same ones on every machine.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// From 0 up to, not including, 1.
    pub fn roll(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) & 0xFF_FFFF) as f32 / 0x100_0000 as f32
    }

    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.roll()
    }
}

/// A sign's texture, written, and the stem a scene names it by.
pub fn sign_stem(assets: &Path, level: usize, index: usize, title: &str, subtitle: &str) -> String {
    let stem = format!("sign_l{level:02}_{index}");
    crate::textures::write_sign(assets, &stem, &format!("{index:02}"), title, subtitle);
    stem
}

/// Which wall of a room: toward -Z, +Z, -X or +X.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    North,
    South,
    West,
    East,
}

/// A room: a box of air with a deck, a ceiling and four walls, and doorways in them.
#[derive(Debug, Clone)]
pub struct Room {
    pub lo: V3,
    pub hi: V3,
    pub tint: V3,
    /// Doorways: the wall, where along it the middle of the doorway is (an X for the north and
    /// south walls, a Z for the others), and the height of its threshold.
    pub doorways: Vec<(Side, f32, f32)>,
    /// Walls left out altogether, where two rooms are one space or a level builds its own.
    pub open: Vec<Side>,
    pub roofed: bool,
}

impl Room {
    pub fn new(lo: V3, hi: V3, tint: V3) -> Self {
        Self {
            lo,
            hi,
            tint,
            doorways: Vec::new(),
            open: Vec::new(),
            roofed: true,
        }
    }

    /// A doorway at deck level.
    pub fn doorway(mut self, side: Side, along: f32) -> Self {
        self.doorways.push((side, along, self.lo[1]));
        self
    }

    /// A doorway part of the way up a wall, where there is no down to say it should not be.
    pub fn doorway_at(mut self, side: Side, along: f32, threshold: f32) -> Self {
        self.doorways.push((side, along, threshold));
        self
    }

    pub fn open(mut self, side: Side) -> Self {
        self.open.push(side);
        self
    }
}

const WALL: f32 = 0.5;

/// Builds a room's shell - deck, ceiling, walls with their doorways - and, as the theme asks,
/// the things a ship's room has: light panels in housings along its long walls, skirting and
/// coving, a lit rail at waist height in the room's colour, pipes, a rib up each wall and a
/// beam across every few metres, and lamps down the middle.
pub fn room(scene: &mut Scene, group: &str, room: &Room, theme: &Theme) {
    let (lo, hi) = (room.lo, room.hi);
    let (w, h, d) = (hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
    let (cx, cz) = ((lo[0] + hi[0]) / 2.0, (lo[2] + hi[2]) / 2.0);
    scene.slab(
        &format!("{group}Deck"),
        [cx, lo[1] - 0.5, cz],
        [w + WALL * 2.0, 1.0, d + WALL * 2.0],
        &theme.deck,
        true,
    );
    if room.roofed {
        scene.slab(
            &format!("{group}Ceiling"),
            [cx, hi[1] + 0.5, cz],
            [w + WALL * 2.0, 1.0, d + WALL * 2.0],
            &theme.ceiling,
            true,
        );
    }
    for side in [Side::North, Side::South, Side::West, Side::East] {
        if room.open.contains(&side) {
            continue;
        }
        let along_x = matches!(side, Side::North | Side::South);
        // The wall runs from `from` to `to` along its own length, at `across` on the other axis.
        let (from, to) = if along_x {
            (lo[0] - WALL, hi[0] + WALL)
        } else {
            (lo[2], hi[2])
        };
        let across = match side {
            Side::North => lo[2] - WALL / 2.0,
            Side::South => hi[2] + WALL / 2.0,
            Side::West => lo[0] - WALL / 2.0,
            Side::East => hi[0] + WALL / 2.0,
        };
        let mut gaps: Vec<(f32, f32)> = room
            .doorways
            .iter()
            .filter(|(s, _, _)| *s == side)
            .map(|(_, a, y)| (*a, *y))
            .collect();
        gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
        let half = kit::DOOR_WIDTH / 2.0;
        let mut piece = |label: String, a: f32, b: f32, y0: f32, y1: f32| {
            if b - a < 0.01 || y1 - y0 < 0.01 {
                return;
            }
            let (centre, size) = if along_x {
                (
                    [(a + b) / 2.0, (y0 + y1) / 2.0, across],
                    [b - a, y1 - y0, WALL],
                )
            } else {
                (
                    [across, (y0 + y1) / 2.0, (a + b) / 2.0],
                    [WALL, y1 - y0, b - a],
                )
            };
            scene.slab(&label, centre, size, &theme.wall, true);
        };
        let mut start = from;
        for (k, (gap, threshold)) in gaps.iter().enumerate() {
            piece(
                format!("{group}Wall{side:?}{}", k + 1),
                start,
                gap - half,
                lo[1],
                hi[1],
            );
            piece(
                format!("{group}Sill{side:?}{}", k + 1),
                gap - half,
                gap + half,
                lo[1],
                *threshold,
            );
            piece(
                format!("{group}Lintel{side:?}{}", k + 1),
                gap - half,
                gap + half,
                threshold + kit::DOOR_HEIGHT,
                hi[1],
            );
            start = gap + half;
        }
        piece(
            format!("{group}Wall{side:?}{}", gaps.len() + 1),
            start,
            to,
            lo[1],
            hi[1],
        );
    }

    // Dressing runs along the room's longer axis. `place` turns along-and-across into X and Z.
    let long_z = d >= w;
    let (long, wide) = if long_z { (d, w) } else { (w, d) };
    let place = |along: f32, across: f32, y: f32| {
        if long_z {
            [cx + across, y, cz + along]
        } else {
            [cx + along, y, cz + across]
        }
    };
    let shape = |along: f32, across: f32, tall: f32| {
        if long_z {
            [across, tall, along]
        } else {
            [along, tall, across]
        }
    };
    let lit = scene::kit_material([1.0; 3], room.tint, 1.3);
    let inner = long - 1.0;
    for side in [-1.0f32, 1.0] {
        // Whether this long wall is there at all: a wall left open has nothing to hang things on.
        let wall = match (long_z, side < 0.0) {
            (true, true) => Side::West,
            (true, false) => Side::East,
            (false, true) => Side::North,
            (false, false) => Side::South,
        };
        if room.open.contains(&wall) {
            continue;
        }
        let edge = side * wide / 2.0;
        let inward = -side;
        // The long thin things along a wall are square-edged: a chamfer on a skirting is four
        // times the vertices for a highlight nobody is ever near enough to see.
        if theme.strips > 0.0 {
            scene.glow(
                group,
                place(0.0, edge + inward * 0.1, hi[1] - 0.75),
                shape(long - 3.0, 0.1, 0.45),
                room.tint,
                theme.strips,
            );
            scene.trim(
                group,
                place(0.0, edge + inward * 0.04, hi[1] - 0.75),
                shape(long - 2.6, 0.14, 0.7),
                "dark",
                &theme.kit,
                0.0,
            );
        }
        scene.trim(
            group,
            place(0.0, edge + inward * 0.06, lo[1] + 0.14),
            shape(inner, 0.12, 0.28),
            "dark",
            &theme.kit,
            0.0,
        );
        scene.trim(
            group,
            place(0.0, edge + inward * 0.2, hi[1] - 0.12),
            shape(inner, 0.4, 0.24),
            "vent",
            &theme.kit,
            0.0,
        );
        if theme.rail {
            scene.trim(
                group,
                place(0.0, edge + inward * 0.05, lo[1] + 1.1),
                shape(inner, 0.1, 0.16),
                "dark",
                &theme.kit,
                0.0,
            );
            scene.trim(
                group,
                place(0.0, edge + inward * 0.105, lo[1] + 1.1),
                shape(inner, 0.02, 0.05),
                "light",
                &lit,
                0.0,
            );
        }
        // A tall wall is a lot of the same plate: a ledge at the height of the doors' heads
        // gives it a second storey to be.
        if h > 5.5 {
            scene.trim(
                group,
                place(0.0, edge + inward * 0.17, lo[1] + kit::DOOR_HEIGHT + 0.5),
                shape(inner, 0.34, 0.3),
                "dark",
                &theme.kit,
                0.0,
            );
            scene.trim(
                group,
                place(0.0, edge + inward * 0.35, lo[1] + kit::DOOR_HEIGHT + 0.5),
                shape(inner, 0.03, 0.18),
                "hazard",
                &theme.kit,
                0.0,
            );
        }
        if theme.pipes && side < 0.0 {
            for (k, (drop, radius)) in [(1.35, 0.09), (1.62, 0.06)].into_iter().enumerate() {
                let pipe = kit::pipe(radius, inner - 1.0, if long_z { Axis::Z } else { Axis::X });
                scene.piece(
                    group,
                    &pipe,
                    place(0.0, edge + inward * (0.16 + k as f32 * 0.05), hi[1] - drop),
                    0.0,
                    &theme.kit,
                );
            }
        }
    }
    if theme.frames {
        // The ship's frames: a rib up each wall and a beam across between them, every few
        // metres, which is what gives a long room its rhythm and a wall its depth.
        let frames = (inner / 5.0).round().max(2.0) as i32;
        for k in 0..=frames {
            let along = -(inner - 1.0) / 2.0 + k as f32 * (inner - 1.0) / frames as f32;
            if room.roofed {
                scene.trim(
                    group,
                    place(along, 0.0, hi[1] - 0.2),
                    shape(0.5, wide, 0.4),
                    "dark",
                    &theme.kit,
                    0.05,
                );
            }
            for side in [-1.0f32, 1.0] {
                let edge = side * wide / 2.0;
                scene.trim(
                    group,
                    place(along, edge - side * 0.14, lo[1] + (h - 0.4) / 2.0),
                    shape(0.5, 0.28, h - 0.4),
                    "panel",
                    &theme.kit,
                    0.06,
                );
                scene.trim(
                    group,
                    place(along, edge - side * 0.19, lo[1] + 0.3),
                    shape(0.66, 0.38, 0.6),
                    "dark",
                    &theme.kit,
                    0.0,
                );
            }
        }
    }
    if theme.lamp > 0.0 && room.roofed {
        // A lamp twice as far from the deck lights it a quarter as well, so the lamps of a tall
        // room are brighter by the square of how tall it is. The first casts shadows.
        let reach = (h / 5.0).powi(2);
        let count = ((long + 1.0) / 10.0).floor().max(2.0) as i32;
        let rows: &[f32] = if wide > 20.0 {
            &[0.0, -0.25, 0.25]
        } else {
            &[0.0]
        };
        for k in 0..count {
            let along = -long / 2.0 + (k as f32 + 0.5) * long / count as f32;
            for (r, row) in rows.iter().enumerate() {
                let strength = if r == 0 {
                    theme.lamp
                } else {
                    theme.lamp * 0.65
                };
                let position = place(along, row * wide, hi[1] - 0.9);
                scene.light(
                    &format!("{group}Lamp{}_{}", k + 1, r + 1),
                    position,
                    room.tint,
                    strength * reach,
                    12.0 + h * 1.5,
                    k == 0 && r == 0,
                );
                scene.glow(
                    group,
                    place(along, row * wide, hi[1] - 0.2),
                    shape(1.0, 2.4, 0.12),
                    room.tint,
                    if r == 0 { 2.2 } else { 1.6 },
                );
                scene.piece(
                    group,
                    &kit::lamp(),
                    place(along, row * wide, hi[1] - 0.16),
                    if long_z { 0.0 } else { FRAC_PI_2 },
                    &theme.kit,
                );
            }
        }
    }
}

/// A door out of a sector, and what goes with one: the shutter in its frame, the lamp over it,
/// a console to the right of whoever walks up to it, chevrons on the deck in front, and - if the
/// level says what is through it - a lit plate to the left naming it. The door is the level's
/// next: doors are numbered in the order they are made.
pub fn doorway(
    scene: &mut Scene,
    level: &mut Level,
    group: &str,
    door: Door,
    theme: &Theme,
    sign: Option<(&str, V3)>,
) {
    let index = level.doors.len();
    let (f, foot) = (door.forward(), door.foot);
    let right = [f[2], 0.0, -f[0]];
    let yaw = f[0].atan2(f[2]);
    let reach = |along: f32, across: f32, up: f32| {
        [
            foot[0] + f[0] * along + right[0] * across,
            foot[1] + up,
            foot[2] + f[2] * along + right[2] * across,
        ]
    };
    scene::door(
        scene,
        group,
        index,
        foot,
        door.along_x,
        door.lamp(),
        &theme.doors,
    );
    console(
        scene,
        group,
        &format!("Console{}", index + 1),
        reach(0.95, 2.75, 0.0),
        yaw,
        &theme.kit,
    );
    scene.decal(
        &format!("Chevrons{}", index + 1),
        reach(1.25, 0.0, 0.0),
        [3.4, 0.9, 0.5],
        "chevrons",
        [-90.0, yaw.to_degrees(), 0.0],
        [1.0; 4],
        0.55,
        1.0,
    );
    if let Some((stem, tint)) = sign {
        scene.sign(
            &format!("Sign{}", index + 1),
            stem,
            reach(0.53, -3.7, 2.35),
            tint,
            yaw.to_degrees(),
        );
    }
    level.doors.push(door);
}

/// The way out: a small room lit green with a beacon in it, which is where a level ends. Every
/// level has one, so that the last thing a player looks for is always the same thing.
pub fn way_out(scene: &mut Scene, level: &mut Level, group: &str, shell: &Room, theme: &Theme) {
    let green = [0.3, 1.0, 0.5];
    let quiet = Theme {
        lamp: 0.0,
        strips: 0.0,
        frames: false,
        pipes: false,
        rail: false,
        ..theme.clone()
    };
    room(
        scene,
        group,
        &Room {
            tint: green,
            ..shell.clone()
        },
        &quiet,
    );
    let (cx, cz) = (
        (shell.lo[0] + shell.hi[0]) / 2.0,
        (shell.lo[2] + shell.hi[2]) / 2.0,
    );
    scene.light(
        &format!("{group}Lamp"),
        [cx, shell.hi[1] - 0.7, cz],
        green,
        600.0,
        10.0,
        false,
    );
    scene.piece(
        group,
        &kit::jump_pad(),
        [cx, shell.lo[1], cz],
        0.0,
        &scene::kit_material([1.0; 3], [0.2, 1.0, 0.4], 3.0),
    );
    level.exit = [cx, shell.lo[1] + 1.0, cz];
    level.exit_radius = 2.2;
}

/// A shipping container: something to walk into, and in the group's batches its corrugated
/// skin, in its own colour, and its frame.
pub fn container(
    scene: &mut Scene,
    group: &str,
    label: &str,
    at: V3,
    along_z: bool,
    colour: V3,
    kit_material: &str,
) {
    let (skin, frame) = kit::container();
    let [w, h, l] = kit::CONTAINER;
    let yaw = if along_z { 0.0 } else { FRAC_PI_2 };
    scene.block(label, at, if along_z { [w, h, l] } else { [l, h, w] });
    scene.piece(
        group,
        &skin,
        at,
        yaw,
        &scene::textured("container", colour, 1.0, 1.0, ""),
    );
    scene.piece(group, &frame, at, yaw, kit_material);
}

/// A console beside a doorway or on its own, facing `yaw` radians round from +Z: the model in
/// the level's dressing, and something to walk into.
pub fn console(scene: &mut Scene, group: &str, label: &str, foot: V3, yaw: f32, material: &str) {
    scene.piece(group, &kit::console(), foot, yaw, material);
    scene.block(label, [foot[0], foot[1] + 0.6, foot[2]], [0.56, 1.2, 0.56]);
}

// ----- Writing it all -------------------------------------------------------------------------

/// What building a level hands back: the scene it was built into, what the game needs to know
/// of it, and the air it is under.
pub struct Built {
    pub scene: Scene,
    pub level: Level,
    pub air: Air,
}

/// Builds every level, writes its scene, and writes the game's tables. Returns the models
/// written, so that the ones that were not can be cleared out.
pub fn write_all(assets: &Path, layout: &Path) -> std::collections::BTreeSet<String> {
    let builders: [fn(&Path) -> Built; 10] = [
        l01_halcyon::build,
        l02_meridian::build,
        l03_cinder::build,
        l04_deepcore::build,
        l05_foundry::build,
        l06_arcadia::build,
        l07_frost::build,
        l08_spire::build,
        l09_basilisk::build,
        l10_nexus::build,
    ];
    let mut written = std::collections::BTreeSet::new();
    let mut levels = Vec::new();
    let mut buried: Vec<String> = Vec::new();
    for (index, build) in builders.iter().enumerate() {
        let Built {
            mut scene,
            level,
            air,
        } = build(assets);
        level.check();
        // A machine stood inside a barricade cannot move, cannot be seen and cannot be shot,
        // and a sector that has to be cleared of it cannot be. The first level shipped with
        // one for as long as nobody had played that far.
        for spawn in &level.spawns {
            let body = [spawn.at[0], spawn.at[1] + 0.5, spawn.at[2]];
            if scene.solid_at(body, 0.3) {
                buried.push(format!(
                    "{}: a machine of kind {} at {:?}",
                    level.name, spawn.kind, spawn.at
                ));
            }
        }
        for item in &level.items {
            if scene.solid_at(*item, 0.2) {
                buried.push(format!("{}: something to collect at {item:?}", level.name));
            }
        }
        // What every level has, after what is its own.
        scene::player(
            &mut scene,
            [level.start[0], level.start[1], level.start[2]],
            if level.movement == Movement::ZeroG {
                0.0
            } else {
                0.3
            },
        );
        scene::machines(&mut scene, level.pool);
        scene::effects(&mut scene);
        scene::pickups(&mut scene, &level.pickups);
        scene::debris(&mut scene, &level.crates, &level.barrels);
        air.lights(&mut scene);
        // The dev scene is the same level with `dev_mode` set: every shot is aimed for the
        // player and nothing hurts, which is what a replay - keys alone, which cannot aim - is
        // played against. It is not checked in.
        let environment = air.environment();
        for (dev, file) in [
            (false, level.file.to_owned()),
            (true, level.file.replace(".ron", "_dev.ron")),
        ] {
            let globals = format!(
                "\"saved\": 0.0, \"base_exposure\": {}, \"dev_mode\": {}, \"level\": {index}.0",
                num(air.exposure),
                if dev { "1.0" } else { "0.0" }
            );
            scene.save(&file, &globals, &environment);
        }
        written.extend(scene.written);
        levels.push(level);
    }
    assert!(
        buried.is_empty(),
        "stood inside something solid:
{}",
        buried.join(
            "
"
        )
    );
    write_layout(layout, &levels);
    written
}

fn list<T>(items: &[T], render: impl Fn(&T) -> String) -> String {
    if items.is_empty() {
        return "&[]".into();
    }
    let rows: Vec<String> = items
        .iter()
        .map(|item| format!("        {},\n", render(item)))
        .collect();
    format!("&[\n{}    ]", rows.concat())
}

fn v3(v: V3) -> String {
    format!("[{}, {}, {}]", num(v[0]), num(v[1]), num(v[2]))
}

fn write_layout(path: &Path, levels: &[Level]) {
    let mut text = String::from(LAYOUT_HEADER);
    let _ = writeln!(text, "pub const PARK_Y: f32 = {};", num(scene::PARK_Y));
    let _ = writeln!(
        text,
        "pub const DOOR_HEIGHT: f32 = {};",
        num(kit::DOOR_HEIGHT)
    );
    let _ = writeln!(text, "pub const KINDS: usize = {KINDS};");
    let _ = writeln!(
        text,
        "pub const KIND_NAMES: [&str; KINDS] = {:?};",
        scene::KIND_NAMES
    );
    let _ = writeln!(
        text,
        "/// The glowing part of each kind: its name after the machine's, and where it is in the machine.\n/// A turret's is in its head, which sits `HEAD_HEIGHT` up and is the part that turns."
    );
    let _ = writeln!(
        text,
        "pub const EYE_NAMES: [&str; KINDS] = {:?};",
        scene::EYE_NAMES
    );
    let eyes: Vec<String> = scene::EYES.iter().map(|e| v3(*e)).collect();
    let _ = writeln!(
        text,
        "pub const EYES: [[f32; 3]; KINDS] = [{}];",
        eyes.join(", ")
    );
    let _ = writeln!(
        text,
        "pub const HEAD_HEIGHT: f32 = {};",
        num(scene::HEAD_HEIGHT)
    );
    for (label, value) in [
        ("BOLTS", scene::BOLTS),
        ("SHELLS", scene::SHELLS),
        ("TRACERS", scene::TRACERS),
        ("SPARKS", scene::SPARKS),
        ("BOOMS", scene::BOOMS),
        ("BOOM_LIGHTS", scene::BOOM_LIGHTS),
        ("DROPS", scene::DROPS),
    ] {
        let _ = writeln!(text, "pub const {label}: usize = {value};");
    }
    let _ = writeln!(text, "\npub static LEVELS: [Level; {}] = [", levels.len());
    for level in levels {
        let objective = |o: &Objective| match o {
            Objective::Clear => "Objective::Clear".to_owned(),
            Objective::Collect(n) => format!("Objective::Collect({n})"),
            Objective::Destroy(n) => format!("Objective::Destroy({n})"),
            Objective::Activate(n) => format!("Objective::Activate({n})"),
            Objective::Hold(s) => format!("Objective::Hold({})", num(*s)),
            Objective::Boss => "Objective::Boss".to_owned(),
            Objective::Reach => "Objective::Reach".to_owned(),
        };
        let _ = writeln!(text, "    Level {{");
        let _ = writeln!(
            text,
            "    scene: {:?},\n    name: {:?},\n    tagline: {:?},",
            level.file, level.name, level.tagline
        );
        let _ = writeln!(
            text,
            "    briefing: {},",
            list(&level.briefing, |line| format!("{line:?}"))
        );
        let _ = writeln!(
            text,
            "    gravity: {},\n    movement: Movement::{:?},\n    footstep: {:?},",
            num(level.gravity),
            level.movement,
            level.footstep
        );
        let _ = writeln!(
            text,
            "    start: [{}, {}, {}, {}],",
            num(level.start[0]),
            num(level.start[1]),
            num(level.start[2]),
            num(level.start[3])
        );
        let _ = writeln!(
            text,
            "    exit: {},\n    exit_radius: {},\n    escape_seconds: {},",
            v3(level.exit),
            num(level.exit_radius),
            num(level.escape_seconds)
        );
        let _ = writeln!(
            text,
            "    sectors: {},",
            list(&level.sectors, |s| format!(
                "Sector {{ name: {:?}, lo: {}, hi: {}, entry: {}, objective: {}, outdoor: {} }}",
                s.name,
                v3(s.lo),
                v3(s.hi),
                v3(s.entry),
                objective(&s.objective),
                s.outdoor
            ))
        );
        let _ = writeln!(
            text,
            "    doors: {},",
            list(&level.doors, |d| format!(
                "Door {{ foot: {}, along_x: {}, lamp: {} }}",
                v3(d.foot),
                d.along_x,
                v3(d.lamp())
            ))
        );
        let _ = writeln!(
            text,
            "    spawns: {},",
            list(&level.spawns, |s| format!(
                "Spawn {{ sector: {}, kind: {}, at: {}, wave: {} }}",
                s.sector,
                s.kind,
                v3(s.at),
                s.wave
            ))
        );
        let _ = writeln!(
            text,
            "    pickups: {},",
            list(&level.pickups, |(kind, at)| format!(
                "PickupSpot {{ kind: {kind}, at: {} }}",
                v3(*at)
            ))
        );
        let _ = writeln!(
            text,
            "    crates: {},\n    barrels: {},",
            list(&level.crates, |c| v3(*c)),
            list(&level.barrels, |b| v3(*b))
        );
        let _ = writeln!(
            text,
            "    items: {},\n    item_name: {:?},",
            list(&level.items, |i| v3(*i)),
            level.item_name
        );
        let _ = writeln!(
            text,
            "    targets: {},\n    target_name: {:?},\n    target_health: {},",
            list(&level.targets, |t| v3(*t)),
            level.target_name,
            num(level.target_health)
        );
        let _ = writeln!(
            text,
            "    consoles: {},\n    console_name: {:?},\n    console_seconds: {},",
            list(&level.consoles, |c| v3(*c)),
            level.console_name,
            num(level.console_seconds)
        );
        let _ = writeln!(
            text,
            "    hazards: {},\n    hazard_name: {:?},",
            list(&level.hazards, |h| format!(
                "Hazard {{ lo: {}, hi: {}, damage: {} }}",
                v3(h.lo),
                v3(h.hi),
                num(h.damage)
            )),
            level.hazard_name
        );
        let _ = writeln!(
            text,
            "    pads: {},",
            list(&level.pads, |p| format!(
                "Pad {{ at: {}, boost: {} }}",
                v3(p.at),
                num(p.boost)
            ))
        );
        let boss = level.boss.map_or("None".to_owned(), |b| {
            format!(
                "Some(Boss {{ kind: {}, core: {}, sector: {}, health: {} }})",
                b.kind,
                v3(b.core),
                b.sector,
                num(b.health)
            )
        });
        let _ = writeln!(
            text,
            "    boss: {boss},\n    pool: {:?},\n    par_seconds: {},",
            level.pool,
            num(level.par_seconds)
        );
        let _ = writeln!(text, "    }},");
    }
    let _ = writeln!(text, "];");
    std::fs::write(path, text).expect("the layout can be written");
}

const LAYOUT_HEADER: &str = r#"//! Where things start, level by level. Generated with the scenes by
//! `cargo run -p ackee_engine --example make_breachline_assets`, so the two cannot disagree -
//! change that, not this.

/// What a sector asks of the player before its door unlocks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Objective {
    /// Destroy every machine in it.
    Clear,
    /// Carry off this many of the level's items.
    Collect(u32),
    /// Destroy this many of the level's targets.
    Destroy(u32),
    /// Work this many of the level's consoles, each of which takes holding Interact.
    Activate(u32),
    /// Stay alive in it for this many seconds.
    Hold(f32),
    /// Kill the level's boss.
    Boss,
    /// Just get across it.
    Reach,
}

/// How the player gets about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Walk,
    /// No down: thrust along the view, drift, and brake.
    ZeroG,
    /// Walking on something with no grip: speed builds and sheds slowly.
    Ice,
}

pub struct Sector {
    pub name: &'static str,
    /// The least corner and the greatest: deck to ceiling, wall to wall.
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// Where a player who has fallen out of the level is put back.
    pub entry: [f32; 3],
    pub objective: Objective,
    /// Whether its ground is terrain, whose height has to be asked for.
    pub outdoor: bool,
}

pub struct Door {
    /// The middle of its threshold.
    pub foot: [f32; 3],
    /// Whether it is in a wall that faces along X, rather than along Z.
    pub along_x: bool,
    /// Where the lamp over it hangs: red while it is locked and green once it is not.
    pub lamp: [f32; 3],
}

pub struct Spawn {
    pub sector: usize,
    pub kind: usize,
    pub at: [f32; 3],
    /// 0 is there when the sector is entered. Later waves arrive as the objective is met, one
    /// for each step of it; or, in a sector to be held, one every twenty seconds.
    pub wave: u32,
}

pub struct PickupSpot {
    /// 0 health, 1 ammunition, 2 the scattergun, 3 the rail lance.
    pub kind: usize,
    pub at: [f32; 3],
}

pub struct Hazard {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// Health a second, before the difficulty scales it.
    pub damage: f32,
}

pub struct Pad {
    pub at: [f32; 3],
    /// The speed it throws the player upwards at.
    pub boost: f32,
}

pub struct Boss {
    /// 0 the Warden, 1 the Overmind.
    pub kind: u32,
    pub core: [f32; 3],
    pub sector: usize,
    pub health: f32,
}

pub struct Level {
    pub scene: &'static str,
    pub name: &'static str,
    pub tagline: &'static str,
    pub briefing: &'static [&'static str],
    /// Metres a second squared, downwards, for the player.
    pub gravity: f32,
    pub movement: Movement,
    pub footstep: &'static str,
    /// Where the player starts, and the way they face, in degrees of yaw.
    pub start: [f32; 4],
    pub exit: [f32; 3],
    pub exit_radius: f32,
    /// If not zero: once the last objective is met every door opens and the player has this
    /// many seconds to reach the exit.
    pub escape_seconds: f32,
    pub sectors: &'static [Sector],
    /// One a sector: the door out of it.
    pub doors: &'static [Door],
    pub spawns: &'static [Spawn],
    pub pickups: &'static [PickupSpot],
    pub crates: &'static [[f32; 3]],
    pub barrels: &'static [[f32; 3]],
    pub items: &'static [[f32; 3]],
    pub item_name: &'static str,
    pub targets: &'static [[f32; 3]],
    pub target_name: &'static str,
    pub target_health: f32,
    pub consoles: &'static [[f32; 3]],
    pub console_name: &'static str,
    pub console_seconds: f32,
    pub hazards: &'static [Hazard],
    pub hazard_name: &'static str,
    pub pads: &'static [Pad],
    pub boss: Option<Boss>,
    /// How many of each kind of machine the scene holds.
    pub pool: [usize; KINDS],
    pub par_seconds: f32,
}

"#;
