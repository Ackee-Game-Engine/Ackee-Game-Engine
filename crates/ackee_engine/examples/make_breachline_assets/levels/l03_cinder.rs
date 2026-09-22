//! Level 3: Cinder Plain, on the surface of Tessaly IV.
//!
//! The shuttle comes down on a volcanic plain under a low orange sun, with the machines' relay
//! bunker dug in at the far end of it. Three dishes out on the plain are how the machines talk
//! to the fleet overhead, and they come down first; then the bunker's door opens.
//!
//! What makes it a different place: it is out of doors. The ground is terrain, not deck - ash,
//! basalt and rock, rising and falling, with a sky over it and haze in the distance - and the
//! fighting is at ranges no ship's corridor has. Lancers hold the high ground and are seen by
//! the thread of light they aim along; bombards lob shells that are marked on the ground before
//! they land, and have to be walked out from under.

use std::path::Path;

use super::{
    Air, Built, Dice, Door, Level, Objective, Room, Sector, Side, Theme, doorway, room, sign_stem,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, BOMBARD, BULWARK, CRAWLER, LANCER, PAINTED, SCOUT, Scene, TURRET, kit_painted,
    kit_plain_painted, textured,
};
use crate::terrain::{Ground, fbm, smoothstep};

/// The height of the plain where it is flat: the landing ground, the dishes' pads, the bunker.
const PLAIN: f32 = 10.0;
const SIZE: f32 = 320.0;
const START: [f32; 2] = [0.0, 104.0];
const DISHES: [[f32; 2]; 3] = [[-72.0, 34.0], [76.0, 6.0], [-12.0, -58.0]];
const BUNKER: [f32; 2] = [0.0, -130.0];
const SUN: V3 = [1.0, 0.62, 0.38];
const SUN_PITCH: f32 = -42.0;
const SUN_YAW: f32 = 38.0;

/// How flat the ground is made at a place: 1 on a pad, 0 well away from all of them.
fn levelled(x: f32, z: f32) -> f32 {
    let near = |centre: [f32; 2], inner: f32, outer: f32| {
        let distance = ((x - centre[0]).powi(2) + (z - centre[1]).powi(2)).sqrt();
        smoothstep(outer, inner, distance)
    };
    let mut flat = near(START, 14.0, 30.0).max(near(BUNKER, 24.0, 38.0));
    for dish in DISHES {
        flat = flat.max(near(dish, 9.0, 22.0));
    }
    // And a road of sorts from the landing ground to the bunker, so that there is a way to go
    // that is not a climb.
    let road = smoothstep(9.0, 3.0, (x - 6.0 * (z * 0.03).sin()).abs())
        * smoothstep(-140.0, -120.0, z)
        * smoothstep(110.0, 95.0, z);
    flat.max(road * 0.85)
}

/// Metres above the terrain's base.
fn height(x: f32, z: f32) -> f32 {
    let dunes = 9.0 * (fbm(31, x * 0.018, z * 0.018, 4) - 0.45)
        + 2.0 * (fbm(32, x * 0.09, z * 0.09, 3) - 0.5);
    // Ridges of basalt running across the plain, which is where the lancers are.
    let ridge = 11.0 * smoothstep(0.62, 0.8, fbm(33, x * 0.011 + 40.0, z * 0.02, 3));
    // Mountains round the edge: what the level ends at.
    let out = (x * x + z * z).sqrt();
    let rim = 60.0 * smoothstep(128.0, 160.0, out.max(x.abs() * 1.05).max(z.abs() * 1.05));
    let wild = (dunes + ridge).max(-4.0);
    // The bunker is let into the foot of the mountains, so they give way to it as the dunes do.
    PLAIN + (wild + rim) * (1.0 - levelled(x, z))
}

fn slope(x: f32, z: f32) -> f32 {
    let dx = (height(x + 1.0, z) - height(x - 1.0, z)) / 2.0;
    let dz = (height(x, z + 1.0) - height(x, z - 1.0)) / 2.0;
    (dx * dx + dz * dz).sqrt().atan().to_degrees()
}

/// Ash on the flats, basalt where it is broken, rock where it is steep.
fn paint(x: f32, z: f32) -> Vec<f32> {
    let steep = smoothstep(22.0, 38.0, slope(x, z));
    let broken = smoothstep(0.5, 0.7, fbm(34, x * 0.03, z * 0.03, 3)) * (1.0 - steep);
    vec![(1.0 - steep - broken * 0.8).max(0.0), broken, steep]
}

fn ground(x: f32, z: f32) -> V3 {
    [x, height(x, z), z]
}

/// Mid-afternoon on the plain, and the clock running towards dusk.
///
/// A game day of two hours puts the twelve-minute mission over a fifth of an afternoon: the
/// player starts at half past three with the sun forty degrees up and finishes a little before
/// six with it five degrees off the rim and the shadows out across the dust, which is the whole
/// reason the clock is wound here rather than the sun being nailed where the level was lit.
/// Twelve degrees north near day 200 is a high sun that then falls fast, which is what a low
/// latitude buys. A shorter day - forty minutes, which is the first thing to reach for - runs
/// the same twelve minutes through seven game hours and leaves the last third of the mission
/// in the dark.
///
/// The wind is dry and light and blows towards the north-west, and the level opens under
/// `cinder_clear`; the game brings `cinder_storm` in behind it. The bolt settings are the
/// storm's, set here because a cloud base is read at the instant a bolt is built and there is
/// nothing in it for a preset to walk.
const CINDER_WEATHER: &str = "            time_of_day: 15.5,
            day_length: 7200.0,
            advance_time: true,
            latitude: 12.0,
            date: 200,
            wind: (direction: 300.0, speed: 6.0, gustiness: 0.5),
            temperature: 31.0,
            cloud_base: 1200.0,
            bolt_frames: 6,
            flash_frames: 3,
            thunder: Some(\"sounds/thunder.wav\"),
            preset: Some(\"content/weather/cinder_clear.weather.ron\"),
";

/// Tessaly IV's air, which is not Earth's.
///
/// Dust is the whole of this planet, and it is the dust that makes the sky rather than the air:
/// a Mie term twice a clear day's, lofted to two and a half kilometres instead of the one the
/// Earth's aerosols sit under, and absorbing about as much as it scatters, which is what keeps
/// a dust sky dull rather than letting it glare. The Rayleigh terms are turned towards the red
/// end and flattened - thin air with iron in it does not sort the spectrum the way Earth's
/// does, and a sky that came out blue would say "Earth at dusk" however orange the ground is.
/// There is next to no ozone, so evening goes brown instead of staying blue. And the ground
/// albedo is the regolith's own: the plain lights its own sky from underneath, which is a
/// third of why the horizon is butterscotch.
const CINDER_AIR: &str = concat!(
    "mie: 8.0e-3, mie_absorption: 7.0e-3, mie_height: 2.5, mie_anisotropy: 0.76, ",
    "rayleigh: (13.0e-3, 9.5e-3, 8.0e-3), rayleigh_height: 11.0, ",
    "ozone: (0.05e-3, 0.08e-3, 0.02e-3), ground_albedo: (0.42, 0.26, 0.16), ",
    "sun_angular_diameter: 0.6"
);

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l03");
    let mut level = Level::new(
        "level_03.ron",
        "Cinder Plain",
        "Bring down the dishes. Breach the bunker.",
    );
    level.briefing = vec![
        "Tessaly IV. The machines' fleet is talking to something dug in under this plain.",
        "Three relay dishes carry the signal. Bring them down and the bunker is deaf - and its door unlocks.",
        "Lancers hold the ridges: the violet thread is their aim, and it is on you before they fire.",
        "Bombards mark the ground where a shell will land. Do not be standing on the mark.",
    ];
    level.footstep = "step_rock";
    level.target_name = "relay dish";
    level.target_health = 420.0;
    level.par_seconds = 720.0;
    level.start = [START[0], height(START[0], START[1]) + 1.0, START[1], 0.0];

    Ground {
        name: "cinder",
        size: SIZE,
        height_scale: 80.0,
        layers: &[("regolith", 5.0), ("basalt", 7.0), ("rock", 9.0)],
        height: &height,
        paint: &paint,
    }
    .write(assets, &mut scene, 0.0);

    level.sectors.push(Sector {
        name: "Cinder Plain",
        lo: [-140.0, 0.0, -119.0],
        hi: [140.0, 70.0, 124.0],
        entry: [START[0], PLAIN + 1.5, START[1]],
        objective: Objective::Destroy(3),
        outdoor: true,
    });
    // The mountains are steep enough to stop anyone, and these are for whoever finds where
    // they are not.
    for (k, (centre, size)) in [
        ([0.0, 35.0, 126.0], [300.0, 70.0, 2.0]),
        ([-142.0, 35.0, 0.0], [2.0, 70.0, 260.0]),
        ([142.0, 35.0, 0.0], [2.0, 70.0, 260.0]),
    ]
    .into_iter()
    .enumerate()
    {
        scene.block(&format!("PlainEdge{}", k + 1), centre, size);
    }

    // The bunker: a concrete-grey box let into the hillside, lit inside, a lift behind it.
    let mut theme = Theme::of(
        textured("deck", [0.8; 3], 0.9, 1.0, PAINTED),
        textured("foundry", [0.9, 0.88, 0.85], 1.0, 1.0, PAINTED),
        textured("ceiling", [1.0; 3], 1.0, 1.0, PAINTED),
    );
    theme.kit = kit_plain_painted();
    theme.pipes = false;
    theme.doors = kit_painted([0.9, 0.85, 0.8], [1.0, 0.45, 0.1], 1.8);
    let floor = PLAIN + 0.05;
    let amber = [1.0, 0.7, 0.4];
    let bunker = Room::new([-10.0, floor, -144.0], [10.0, floor + 6.0, -121.0], amber)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector2", &bunker, &theme);
    level.sector(
        "Relay Bunker",
        &bunker,
        [0.0, floor + 1.0, -123.0],
        Objective::Clear,
    );
    let lift = Room::new(
        [-4.0, floor, -152.0],
        [4.0, floor + 4.5, -145.0],
        [0.3, 1.0, 0.5],
    )
    .doorway(Side::South, 0.0);
    room(&mut scene, "Lift", &lift, &theme.bare());
    scene.light(
        "LiftLamp",
        [0.0, floor + 3.8, -148.5],
        [0.3, 1.0, 0.5],
        500.0,
        9.0,
        false,
    );
    scene.glow(
        "Lift",
        [0.0, floor + 2.4, -151.4],
        [2.4, 0.2, 0.2],
        [0.2, 1.0, 0.4],
        6.0,
    );
    level.exit = [0.0, floor + 1.0, -148.5];
    // The bunker's face: a slab either side of the door and one over it, proud of the hill.
    for (k, x) in [-14.0, 14.0].into_iter().enumerate() {
        scene.slab(
            &format!("BunkerWing{}", k + 1),
            [x, floor + 4.0, -122.5],
            [8.0, 8.0, 5.0],
            &theme.wall,
            true,
        );
    }
    scene.slab(
        "BunkerBrow",
        [0.0, floor + 7.5, -122.0],
        [36.0, 3.0, 6.0],
        &theme.wall,
        true,
    );

    let stem = sign_stem(assets, 3, 2, "RELAY BUNKER", "TESSALY IV  //  SITE 9");
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [0.0, floor, -120.75],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, amber)),
    );
    let stem = sign_stem(assets, 3, 3, "LIFT", "TESSALY IV  //  SITE 9");
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [0.0, floor, -144.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );

    // The dishes, each on its pad with a mast beside it and a fence half round it.
    let half = [1.2, 2.2, 1.2];
    level.targets = DISHES
        .iter()
        .map(|d| [d[0], height(d[0], d[1]) + half[1], d[1]])
        .collect();
    scene::targets(
        &mut scene,
        &level.targets,
        &kit::dish(),
        "target_dish",
        half,
        [1.0, 0.45, 0.1],
    );
    let kit_plain = theme.kit.clone();
    for (k, dish) in DISHES.iter().enumerate() {
        let group = "Sector1";
        scene.piece(
            group,
            &kit::mast(9.0),
            ground(dish[0] + 5.0, dish[1] - 4.0),
            0.0,
            &kit_plain,
        );
        scene.piece(
            group,
            &kit::fence(12.0),
            ground(dish[0], dish[1] - 7.5),
            0.0,
            &kit_plain,
        );
        scene.block(
            &format!("DishFence{}", k + 1),
            [dish[0], height(dish[0], dish[1] - 7.5) + 1.5, dish[1] - 7.5],
            [12.0, 3.0, 0.3],
        );
        scene.light(
            &format!("DishLamp{}", k + 1),
            [
                dish[0] + 5.0,
                height(dish[0] + 5.0, dish[1] - 4.0) + 8.8,
                dish[1] - 4.0,
            ],
            [1.0, 0.4, 0.15],
            1800.0,
            22.0,
            false,
        );
    }
    // What the player came down in, and a beacon to find the bunker by.
    scene.piece(
        "Sector1",
        &kit::probe(),
        ground(START[0] - 6.0, START[1] + 6.0),
        0.6,
        &kit_plain,
    );
    scene.block(
        "Lander",
        [START[0] - 6.0, PLAIN + 0.8, START[1] + 6.0],
        [3.0, 1.6, 4.0],
    );
    scene.piece(
        "Sector1",
        &kit::mast(14.0),
        ground(12.0, -112.0),
        0.0,
        &kit_plain,
    );
    scene.light(
        "BunkerBeacon",
        [12.0, height(12.0, -112.0) + 13.8, -112.0],
        [1.0, 0.3, 0.1],
        5000.0,
        40.0,
        false,
    );

    // Rock: boulders for cover, and spikes of basalt along the ridges.
    let rock = textured("rock", [0.85, 0.8, 0.78], 1.0, 0.0, "");
    let basalt = textured("basalt", [1.0; 3], 1.0, 0.0, "");
    let mut dice = Dice::new(3);
    let mut placed = 0;
    while placed < 46 {
        let (x, z) = (dice.between(-125.0, 125.0), dice.between(-112.0, 112.0));
        if levelled(x, z) > 0.4 {
            continue;
        }
        placed += 1;
        let size = [
            dice.between(2.0, 6.0),
            dice.between(1.6, 4.0),
            dice.between(2.0, 6.0),
        ];
        if placed % 3 == 0 {
            scene.piece(
                "Sector1",
                &kit::spikes(4, size[0] * 0.3, size[1] * 1.6, placed),
                ground(x, z),
                dice.between(0.0, 6.2),
                &basalt,
            );
        } else {
            scene.piece(
                "Sector1",
                &kit::boulder(size, placed),
                ground(x, z),
                dice.between(0.0, 6.2),
                &rock,
            );
        }
        scene.block(
            &format!("Rock{placed:02}"),
            [x, height(x, z) + size[1] * 0.3, z],
            [size[0] * 0.7, size[1] * 0.75, size[2] * 0.7],
        );
    }

    scene::no_boss(&mut scene);
    stock(&mut level);

    let air = Air {
        exposure: 1.25,
        // Nearly nothing: the atmosphere is the ambient light here. See `l07_frost`, where
        // leaving the painted sky's fill in place put the ground brighter than the sky.
        ambient: [0.02, 0.016, 0.014],
        fog: Some((0.006, PLAIN, 0.045, [0.62, 0.43, 0.33])),
        // Where the sun is before the first fixed step. From then on the clock below owns it:
        // what stays this level's is the ember colour and the strength.
        sun: Some(([SUN_PITCH, SUN_YAW, 0.0], SUN, 3.2)),
        atmosphere: Some(CINDER_AIR.into()),
        // A thin deck, over a plain where the weather is dust rather than water. The base is
        // the `cloud_base` below, so a bolt does not stop short of the cloud it came out of,
        // and the kilometre of cloud over it is kept light enough that the afternoon sun still
        // gets through it when `cinder_storm` closes the cover to nine tenths.
        clouds: Some((1200.0, 2200.0, 0.003)),
        weather: Some(CINDER_WEATHER.into()),
        ..Air::indoors(4107)
    };
    Built { scene, level, air }
}

/// Who is out on the plain, and what has been left lying on it.
fn stock(level: &mut Level) {
    // Lancers on the ridges overlooking each dish; they do not move, so where they start is
    // where they are, and it should be somewhere with a view.
    for (k, dish) in DISHES.iter().enumerate() {
        let (x, z) = (dish[0] + 16.0, dish[1] - 18.0);
        level.spawn_at(0, LANCER, ground(x, z), 0);
        level.spawn_at(
            0,
            BOMBARD,
            ground(dish[0] - 14.0, dish[1] - 12.0),
            if k == 0 { 0 } else { k as u32 },
        );
        for c in 0..3 {
            level.spawn_at(
                0,
                CRAWLER,
                ground(dish[0] - 6.0 + c as f32 * 6.0, dish[1] + 10.0),
                k as u32,
            );
        }
    }
    for (x, z, wave) in [
        (-30.0, 70.0, 0),
        (34.0, 60.0, 0),
        (-50.0, -20.0, 1),
        (50.0, -30.0, 2),
        (0.0, -90.0, 3),
        (-20.0, -96.0, 3),
    ] {
        level.spawn_at(0, SCOUT, ground(x, z), wave);
    }
    level.spawn(1, BULWARK, 0.0, -138.0, 0);
    level.spawn(1, TURRET, -8.0, -141.0, 0);
    level.spawn(1, TURRET, 8.0, -141.0, 0);
    level.spawn(1, CRAWLER, -5.0, -132.0, 0);
    level.spawn(1, CRAWLER, 5.0, -132.0, 0);
    level.fill_pool(1);

    let up = |x: f32, z: f32, lift: f32| [x, height(x, z) + lift, z];
    level.pickups = vec![
        (2, up(4.0, 92.0, 0.9)),
        (1, up(-4.0, 92.0, 0.9)),
        (3, up(-66.0, 40.0, 0.9)),
        (0, up(-78.0, 28.0, 0.9)),
        (1, up(70.0, 12.0, 0.9)),
        (0, up(82.0, 0.0, 0.9)),
        (1, up(-6.0, -52.0, 0.9)),
        (0, up(-18.0, -64.0, 0.9)),
        (0, up(6.0, -112.0, 0.9)),
        (1, up(-6.0, -112.0, 0.9)),
        (0, [-8.0, PLAIN + 0.95, -124.0]),
        (1, [8.0, PLAIN + 0.95, -124.0]),
    ];
    level.barrels = vec![
        up(-68.0, 30.0, 0.6),
        up(80.0, 10.0, 0.6),
        up(-8.0, -62.0, 0.6),
        up(-16.0, -54.0, 0.6),
        [-6.0, PLAIN + 0.65, -136.0],
        [6.0, PLAIN + 0.65, -136.0],
    ];
    level.crates = vec![
        up(2.0, 98.0, 0.4),
        up(3.0, 99.0, 0.4),
        up(-74.0, 38.0, 0.4),
        up(74.0, 2.0, 0.4),
    ];
}
