//! Level 9: the dreadnought *Basilisk*.
//!
//! With the Spire blind the fleet is down, and what is left of the machines' own is one ship in
//! orbit. The boarding party brings three demolition charges: two for her magazine, one for the
//! engine core. Then it is a matter of getting off her again.
//!
//! What makes it a different place: it is played twice. The way in is a fight through a
//! warship - black armour, red light, every kind of machine the campaign has shown - and the
//! moment the last charge is set, the way in becomes the way out against a clock, with every
//! door thrown open, the alarms going and the hangar a hundred metres behind.

use std::path::Path;

use super::{
    Air, Built, Door, Level, Objective, Room, Side, Theme, console, container, doorway, room,
    sign_stem,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, AEGIS, BOMBARD, BULWARK, CRAWLER, LANCER, MITE, SCOUT, STALKER, Scene, TURRET,
    kit_material, textured,
};

const ALERT: V3 = [1.0, 0.16, 0.1];
const ENGINE: V3 = [1.0, 0.4, 0.75];

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l09");
    let mut level = Level::new("level_09.ron", "Basilisk", "Three charges. Then run.");
    level.briefing = vec![
        "The dreadnought Basilisk is the last of their fleet, and she is too big to fight. She can be scuttled.",
        "Set two charges in the magazine and one on the engine core: hold at each until it is armed.",
        "The last charge starts the clock. You will have eighty seconds to get back here to the shuttle.",
        "Every door will open when it does. Remember the way.",
    ];
    level.console_name = "charge";
    level.console_seconds = 4.0;
    level.escape_seconds = 80.0;
    level.par_seconds = 640.0;
    level.start = [0.0, 1.0, -3.0, 0.0];
    // The way out is the way in: the shuttle, behind where the player starts.
    level.exit = [0.0, 1.0, 1.5];
    level.exit_radius = 3.0;

    let mut theme = Theme::of(
        textured("deck", [0.85, 0.75, 0.75], 0.7, 1.0, ""),
        textured("dread", [1.0; 3], 1.0, 1.0, ""),
        textured("dread", [0.7; 3], 1.0, 1.0, ""),
    );
    theme.kit = kit_material([0.5, 0.46, 0.46], ALERT, 2.2);
    theme.doors = kit_material([0.55, 0.5, 0.5], ALERT, 2.4);
    theme.lamp = 3400.0;
    theme.strips = 1.1;

    let hangar = Room::new([-16.0, 0.0, -36.0], [16.0, 10.0, 4.0], ALERT).doorway(Side::North, 0.0);
    room(&mut scene, "Sector1", &hangar, &theme);
    level.sector("Hangar Deck", &hangar, [0.0, 1.0, -3.0], Objective::Clear);

    let magazine = Room::new([-12.0, 0.0, -68.0], [12.0, 6.0, -37.0], ALERT)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector2", &magazine, &theme);
    level.sector(
        "Magazine",
        &magazine,
        [0.0, 1.0, -39.0],
        Objective::Activate(2),
    );

    let core = Room::new([-14.0, 0.0, -102.0], [14.0, 12.0, -69.0], ENGINE)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector3", &core, &theme);
    level.sector(
        "Engine Core",
        &core,
        [0.0, 1.0, -71.0],
        Objective::Activate(1),
    );

    // Behind the engine: a locker of what a boarding party would want, and nothing else. The
    // level does not end here.
    let locker =
        Room::new([-4.0, 0.0, -110.0], [4.0, 4.5, -103.0], ENGINE).doorway(Side::South, 0.0);
    room(&mut scene, "Locker", &locker, &theme.bare());
    scene.light("LockerLamp", [0.0, 3.8, -106.5], ENGINE, 500.0, 9.0, false);

    let subtitle = "DREADNOUGHT BASILISK";
    for (index, (z, title, tint)) in [
        (-36.5, "MAGAZINE", ALERT),
        (-68.5, "ENGINE CORE", ENGINE),
        (-102.5, "ARMS LOCKER", ENGINE),
    ]
    .into_iter()
    .enumerate()
    {
        let stem = sign_stem(assets, 9, index + 2, title, subtitle);
        doorway(
            &mut scene,
            &mut level,
            &format!("Sector{}", index + 1),
            Door {
                foot: [0.0, 0.0, z],
                along_x: false,
                toward: 1.0,
            },
            &theme,
            Some((&stem, tint)),
        );
    }

    // The hangar: the shuttle's cradle behind the player, the machines' own craft in theirs.
    let kit = theme.kit.clone();
    scene.piece(
        "Sector1",
        &kit::platform([7.0, 5.0]),
        [0.0, 0.32, 1.0],
        0.0,
        &kit_material([1.0; 3], [0.2, 1.0, 0.4], 3.0),
    );
    scene.block("ShuttlePad", [0.0, 0.17, 1.0], [7.0, 0.3, 5.0]);
    scene.light(
        "ShuttleLamp",
        [0.0, 4.0, 1.0],
        [0.3, 1.0, 0.5],
        900.0,
        12.0,
        false,
    );
    for (k, (x, z)) in [(-10.0, -10.0), (10.0, -14.0), (-10.0, -26.0), (10.0, -30.0)]
        .into_iter()
        .enumerate()
    {
        container(
            &mut scene,
            "Sector1",
            &format!("HangarStore{}", k + 1),
            [x, 1.3, z],
            k % 2 == 0,
            [0.16, 0.13, 0.13],
            &kit,
        );
    }
    for (k, (x, z)) in [(-3.0, -12.0), (3.0, -22.0), (0.0, -31.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector1", &kit::barrier(4.4), [x, 0.7, z], 0.0, &kit);
        scene.block(
            &format!("HangarBarrier{}", k + 1),
            [x, 0.7, z],
            [4.4, 1.4, 0.7],
        );
    }

    // The magazine: racks of shells either side, and where the charges go.
    for (k, z) in [-42.0, -48.0, -54.0, -60.0].into_iter().enumerate() {
        for (side, x) in [-8.5f32, 8.5].into_iter().enumerate() {
            scene.piece("Sector2", &kit::rack(5.0), [x, 0.0, z], 0.0, &kit);
            scene.block(
                &format!("ShellRack{}_{}", k + 1, side + 1),
                [x, 1.3, z],
                [5.0, 2.6, 1.1],
            );
        }
    }
    // The engine core: the thing itself, a tower of plate with the drive's light coming out of
    // it, and the last charge at its foot.
    scene.piece(
        "Sector3",
        &kit::tank(4.0, 11.5),
        [0.0, 0.0, -88.0],
        0.0,
        &kit_material([0.4, 0.36, 0.38], ENGINE, 4.0),
    );
    scene.block("Engine", [0.0, 5.75, -88.0], [8.0, 11.5, 8.0]);
    scene.light("EngineHeart", [0.0, 6.0, -82.5], ENGINE, 3200.0, 24.0, true);
    for (k, (x, z)) in [(-9.0, -76.0), (9.0, -76.0), (-9.0, -96.0), (9.0, -96.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector3", &kit::cover([3.2, 0.8]), [x, 0.65, z], 0.0, &kit);
        scene.block(
            &format!("EngineCover{}", k + 1),
            [x, 0.65, z],
            [3.2, 1.3, 0.8],
        );
    }
    level.consoles = vec![[-10.0, 0.0, -64.0], [10.0, 0.0, -64.0], [0.0, 0.0, -82.0]];
    for (k, at) in level.consoles.clone().into_iter().enumerate() {
        console(
            &mut scene,
            if k < 2 { "Sector2" } else { "Sector3" },
            &format!("Charge{}", k + 1),
            at,
            0.0,
            &kit_material([1.0; 3], [1.0, 0.8, 0.1], 4.0),
        );
    }
    scene::no_boss(&mut scene);

    // The way in has everything the campaign has shown, a room at a time.
    for (x, z, kind, wave) in [
        (-8.0, -20.0, BULWARK, 0),
        (8.0, -32.0, TURRET, 0),
        (-8.0, -34.0, TURRET, 0),
        (-2.0, -16.0, CRAWLER, 0),
        (2.0, -18.0, CRAWLER, 0),
        (0.0, -26.0, AEGIS, 1),
        (12.0, -6.0, STALKER, 1),
    ] {
        level.spawn(0, kind, x, z, wave);
    }
    for (x, y, z) in [(-6.0, 5.0, -14.0), (6.0, 6.0, -24.0), (0.0, 7.0, -30.0)] {
        level.spawn_at(0, SCOUT, [x, y, z], 0);
    }
    for (x, z, kind, wave) in [
        (0.0, -66.0, LANCER, 0),
        (-4.0, -50.0, STALKER, 0),
        (4.0, -56.0, STALKER, 0),
        (0.0, -44.0, AEGIS, 1),
        (-6.0, -40.0, CRAWLER, 1),
        (6.0, -40.0, CRAWLER, 1),
        (0.0, -52.0, BULWARK, 2),
    ] {
        level.spawn(1, kind, x, z, wave);
    }
    for k in 0..6 {
        level.spawn_at(1, MITE, [-8.0 + k as f32 * 3.2, 4.0, -58.0], 2);
    }
    for (x, z, kind) in [
        (-11.0, -99.0, TURRET),
        (11.0, -99.0, TURRET),
        (0.0, -98.0, BOMBARD),
        (-6.0, -78.0, AEGIS),
        (6.0, -78.0, AEGIS),
    ] {
        level.spawn(2, kind, x, z, 0);
    }
    // And when the clock starts, what is left aboard comes to see the player off.
    for (x, z) in [(-10.0, -72.0), (10.0, -72.0), (0.0, -74.0), (-5.0, -100.0)] {
        level.spawn(2, CRAWLER, x, z, 1);
    }
    for k in 0..5 {
        level.spawn_at(2, MITE, [-8.0 + k as f32 * 4.0, 6.0, -76.0], 1);
    }
    level.fill_pool(1);

    level.pickups = vec![
        (2, [-4.0, 0.9, -5.0]),
        (3, [4.0, 0.9, -5.0]),
        (1, [-14.0, 0.9, -34.0]),
        (0, [14.0, 0.9, -34.0]),
        (0, [-10.0, 0.9, -39.0]),
        (1, [10.0, 0.9, -39.0]),
        (1, [0.0, 0.9, -60.0]),
        (0, [-12.0, 0.9, -71.0]),
        (1, [12.0, 0.9, -71.0]),
        (0, [-2.5, 0.9, -106.5]),
        (1, [2.5, 0.9, -106.5]),
        (1, [0.0, 0.9, -108.5]),
    ];
    level.barrels = vec![
        [-13.0, 0.6, -18.0],
        [13.0, 0.6, -22.0],
        [-10.0, 0.6, -45.0],
        [10.0, 0.6, -57.0],
        [-11.0, 0.6, -88.0],
        [11.0, 0.6, -88.0],
    ];
    level.crates = vec![
        [-5.0, 0.4, -8.0],
        [-4.2, 0.4, -8.5],
        [5.0, 0.4, -9.0],
        [-9.0, 0.4, -72.0],
    ];

    let air = Air {
        exposure: 1.5,
        ambient: [0.17, 0.09, 0.09],
        fog: Some((0.008, 0.0, 0.1, [0.4, 0.12, 0.1])),
        ..Air::indoors(10211)
    };
    Built { scene, level, air }
}
