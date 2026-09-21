//! Level 2: the wreck of the escort frigate *Meridian*.
//!
//! The pod docks with what is left of the Halcyon Drift's escort: cut in two, its power out,
//! its gravity gone. There is no down here. The player drifts, thrusts and brakes through a
//! hangar torn open to the stars, up a spinal shaft that was once a corridor lying on its side,
//! and into the annex where the shuttle is - which will fly if four power cells can be found
//! for it. Scouts are at home in this; mites come out of the wreckage as the cells are taken.
//!
//! What makes it a different place: no gravity, so every room is used in three dimensions and
//! the way on may be overhead; no light but emergency strips, the flashlight and the stars; and
//! wreckage, which here hangs where it was left.

use std::f32::consts::FRAC_PI_2;
use std::path::Path;

use super::{
    Air, Built, Dice, Door, Level, Movement, Objective, Room, Side, Theme, doorway, room, sign_stem,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{self, AEGIS, MITE, SCOUT, Scene, TURRET, kit_material, textured};
use crate::textures;

const RED: V3 = [1.0, 0.18, 0.12];
const COLD: V3 = [0.55, 0.7, 1.0];

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l02");
    let mut level = Level::new(
        "level_02.ron",
        "Meridian",
        "No gravity. No power. Four cells.",
    );
    level.briefing = vec![
        "The pod has docked with the escort frigate Meridian, or with the half of her that is left.",
        "Her gravity plates are dead: thrust along your view, rise and sink, and mind your drift.",
        "The shuttle in the annex will fly if it has power. Find four cells in the wreck.",
        "Her machines were not switched off when she was.",
    ];
    level.movement = Movement::ZeroG;
    level.gravity = 0.0;
    level.item_name = "power cell";
    level.par_seconds = 540.0;

    // The power is all but out: the lamps are the emergency ones, a fifth of what a ship's are
    // and red, and so are the strips. What lights the hangar is the star the wreck is drifting
    // past, in through the breach.
    let mut theme = Theme::of(
        textured("wreck", [0.8; 3], 0.9, 1.0, ""),
        textured("wreck", [1.0; 3], 1.0, 1.0, ""),
        textured("wreck", [0.7; 3], 1.0, 1.0, ""),
    );
    theme.lamp = 1000.0;
    theme.strips = 0.9;
    theme.kit = kit_material([0.8, 0.8, 0.85], RED, 1.2);
    theme.doors = kit_material([0.85; 3], RED, 1.6);

    // The hangar: thirty metres each way and sixteen tall, its east wall gone. What keeps the
    // player in is something to fly into and nothing to see.
    let hangar = Room::new([-15.0, 0.0, -30.0], [15.0, 16.0, 0.0], RED)
        .doorway(Side::North, 0.0)
        .open(Side::East);
    room(&mut scene, "Sector1", &hangar, &theme);
    scene.block("Breach", [15.25, 8.0, -15.0], [0.5, 16.0, 30.0]);
    level.sector(
        "Breached Hangar",
        &hangar,
        [0.0, 3.0, -4.0],
        Objective::Collect(1),
    );
    level.start = [0.0, 2.0, -4.0, 0.0];

    // The spinal shaft: twelve metres square and forty tall. The way on is at the top.
    let shaft = Room::new([-6.0, 0.0, -43.0], [6.0, 40.0, -31.0], RED)
        .doorway(Side::South, 0.0)
        .doorway_at(Side::North, 0.0, 30.0);
    let mut shaft_walls = theme.bare();
    shaft_walls.strips = 0.0;
    room(&mut scene, "Sector2", &shaft, &shaft_walls);
    // Beacons up two corners of it, so that which way is up can be seen from the bottom.
    for k in 0..4 {
        let y = 5.0 + 10.0 * k as f32;
        for (side, x) in [("W", -5.4), ("E", 5.4)] {
            let z = if k % 2 == 0 { -32.0 } else { -42.0 };
            scene.glow("Sector2", [x, y, z], [0.3, 0.9, 0.3], RED, 5.0);
            scene.light(
                &format!("ShaftBeacon{side}{}", k + 1),
                [x * 0.85, y, z],
                RED,
                900.0,
                15.0,
                false,
            );
        }
    }
    level.sector(
        "Spinal Shaft",
        &shaft,
        [0.0, 3.0, -37.0],
        Objective::Collect(2),
    );

    // The annex, at the height of the shaft's top.
    let annex = Room::new([-11.0, 30.0, -66.0], [11.0, 38.0, -44.0], COLD)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector3", &annex, &theme);
    level.sector(
        "Shuttle Annex",
        &annex,
        [0.0, 33.0, -47.0],
        Objective::Collect(1),
    );
    let bay = Room::new([-5.0, 30.0, -76.0], [5.0, 36.0, -67.0], [0.3, 1.0, 0.5])
        .doorway(Side::South, 0.0);
    room(&mut scene, "Bay", &bay, &theme.bare());
    scene.light(
        "BayLamp",
        [0.0, 35.0, -71.0],
        [0.3, 1.0, 0.5],
        900.0,
        12.0,
        false,
    );
    scene.glow(
        "Bay",
        [0.0, 33.0, -75.4],
        [3.0, 0.3, 0.2],
        [0.2, 1.0, 0.4],
        6.0,
    );
    level.exit = [0.0, 32.5, -71.5];
    level.exit_radius = 3.0;

    let subtitle = "ESCORT FRIGATE MERIDIAN";
    let stem = sign_stem(assets, 2, 2, "SPINAL SHAFT", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector1",
        Door {
            foot: [0.0, 0.0, -30.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, RED)),
    );
    let stem = sign_stem(assets, 2, 3, "SHUTTLE ANNEX", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [0.0, 30.0, -43.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, COLD)),
    );
    let stem = sign_stem(assets, 2, 4, "SHUTTLE BAY", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector3",
        Door {
            foot: [0.0, 30.0, -66.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );

    dress(&mut scene, &theme);

    // Cells: one hanging in the hangar's roof space, two up the shaft, one in the annex.
    level.items = vec![
        [-8.0, 12.0, -20.0],
        [3.5, 12.0, -39.5],
        [-3.5, 26.0, -34.5],
        [7.0, 35.5, -60.0],
    ];
    scene::items(&mut scene, &level.items, [0.3, 1.0, 0.6]);
    scene::no_boss(&mut scene);

    // Scouts hang in the hangar at three heights; mites come as the cells go.
    for (at, wave) in [
        ([-6.0, 3.0, -18.0], 0),
        ([7.0, 8.0, -24.0], 0),
        ([0.0, 11.0, -12.0], 0),
        ([9.0, 5.0, -8.0], 1),
        ([-9.0, 10.0, -26.0], 1),
    ] {
        level.spawn_at(0, SCOUT, at, wave);
    }
    for k in 0..5 {
        level.spawn_at(
            1,
            MITE,
            [-3.0 + k as f32 * 1.5, 8.0 + k as f32 * 5.0, -37.0],
            0,
        );
    }
    for k in 0..6 {
        level.spawn_at(
            1,
            MITE,
            [3.0 - k as f32, 34.0 - k as f32 * 4.0, -40.0],
            1 + (k % 2) as u32,
        );
    }
    level.spawn_at(1, SCOUT, [0.0, 20.0, -37.0], 0);
    level.spawn_at(1, SCOUT, [0.0, 33.0, -37.0], 2);
    level.spawn_at(2, TURRET, [-8.0, 30.0, -62.0], 0);
    level.spawn_at(2, TURRET, [8.0, 30.0, -62.0], 0);
    level.spawn_at(2, AEGIS, [0.0, 30.0, -58.0], 0);
    for k in 0..6 {
        level.spawn_at(2, MITE, [-6.0 + k as f32 * 2.4, 34.0, -52.0], 1);
    }
    level.fill_pool(1);

    level.pickups = vec![
        (2, [4.0, 1.2, -8.0]),
        (0, [-12.0, 6.0, -27.0]),
        (1, [12.0, 1.2, -27.0]),
        (0, [-4.5, 18.0, -41.0]),
        (1, [4.5, 22.0, -33.0]),
        (1, [-9.0, 31.2, -46.0]),
        (0, [9.0, 31.2, -46.0]),
    ];
    // Nothing falls here. A crate that is shot goes on going.
    level.crates = vec![
        [-5.0, 4.0, -12.0],
        [6.0, 9.0, -17.0],
        [-10.0, 2.0, -22.0],
        [2.0, 13.0, -25.0],
        [11.0, 6.0, -5.0],
        [-2.0, 7.0, -36.0],
        [4.0, 33.0, -50.0],
    ];
    level.barrels = vec![
        [8.0, 3.0, -14.0],
        [-7.0, 9.0, -9.0],
        [2.0, 15.0, -38.0],
        [-6.0, 33.0, -56.0],
    ];

    let air = Air {
        exposure: 1.6,
        ambient: [0.14, 0.15, 0.2],
        gravity: 0.0,
        skybox: Some("textures/sky_stars.hdr"),
        sun: Some((textures::STAR, [1.0, 0.95, 0.88], 3.0)),
        sky_intensity: 1.4,
        ..Air::indoors(3021)
    };
    Built { scene, level, air }
}

/// Wreckage: girders across the hangar at every angle, plates hanging where they were torn
/// off, tanks, and the cold light that comes in where the wall is gone.
fn dress(scene: &mut Scene, theme: &Theme) {
    let kit = &theme.kit;
    let mut dice = Dice::new(2);
    // Girders across the hangar along all three axes: things to steer round and to push off.
    // They are square to the ship, since those are the ones that can be flown into; the plates
    // below hang at every angle, and are thin enough not to matter.
    for k in 0..10 {
        let long = dice.between(8.0, 15.0);
        let at = [
            dice.between(-9.0, 9.0),
            dice.between(3.0, 13.0),
            dice.between(-25.0, -5.0),
        ];
        let (girder, size) = match k % 3 {
            0 => (kit::girder(long, 0.5), [0.35, 0.5, long]),
            1 => (
                kit::girder(long, 0.5).turned(FRAC_PI_2, 0.0, 0.0),
                [long, 0.5, 0.35],
            ),
            _ => (
                kit::girder(long.min(12.0), 0.5).turned(0.0, FRAC_PI_2, 0.0),
                [0.35, long.min(12.0), 0.5],
            ),
        };
        let at = if k % 3 == 2 { [at[0], 8.0, at[2]] } else { at };
        scene.piece("Sector1", &girder, at, 0.0, kit);
        scene.block(&format!("HangarGirder{}", k + 1), at, size);
    }
    for k in 0..14 {
        let plate = kit::debris(dice.between(1.2, 3.0), k + 1);
        let at = [
            dice.between(-13.0, 13.0),
            dice.between(1.0, 15.0),
            dice.between(-28.0, -2.0),
        ];
        scene.piece("Sector1", &plate, at, dice.between(0.0, 6.2), kit);
    }
    // Things that were bolted down still are: tanks along the west wall, a gantry by the door.
    for (k, z) in [-6.0, -12.0, -24.0].into_iter().enumerate() {
        scene.piece("Sector1", &kit::tank(1.3, 5.0), [-12.5, 0.0, z], 0.0, kit);
        scene.block(
            &format!("HangarTank{}", k + 1),
            [-12.5, 2.5, z],
            [2.6, 5.0, 2.6],
        );
    }
    scene.piece(
        "Sector1",
        &kit::platform([8.0, 3.0]),
        [0.0, 5.0, -27.5],
        0.0,
        kit,
    );
    scene.block("HangarGantry", [0.0, 4.85, -27.5], [8.0, 0.3, 3.0]);
    // The stars light the side that is open to them.
    for (k, z) in [-6.0, -15.0, -24.0].into_iter().enumerate() {
        scene.light(
            &format!("Starlight{}", k + 1),
            [13.0, 9.0, z],
            COLD,
            1500.0,
            26.0,
            k == 1,
        );
    }
    // The torn edge of the hull, where the east wall was: ribs that end in nothing.
    for k in 0..7 {
        let z = -2.0 - k as f32 * 4.5;
        let long = dice.between(2.0, 6.0);
        scene.piece(
            "Sector1",
            &kit::girder(long, 0.7).turned(FRAC_PI_2, dice.between(-0.3, 0.3), 0.0),
            [15.0 - long / 2.0, dice.between(1.0, 15.0), z],
            0.0,
            kit,
        );
    }

    // The shaft: rungs of girder to push off, and wreckage to steer round.
    for k in 0..9 {
        let y = 3.0 + k as f32 * 4.0;
        let across = k % 2 == 0;
        let girder = kit::girder(11.6, 0.4).turned(if across { FRAC_PI_2 } else { 0.0 }, 0.0, 0.0);
        let offset = dice.between(-4.0, 4.0);
        let at = if across {
            [0.0, y, -37.0 + offset]
        } else {
            [offset, y, -37.0]
        };
        scene.piece("Sector2", &girder, at, 0.0, kit);
        scene.block(
            &format!("ShaftRung{}", k + 1),
            at,
            if across {
                [11.6, 0.4, 0.3]
            } else {
                [0.3, 0.4, 11.6]
            },
        );
    }
    for k in 0..8 {
        let at = [
            dice.between(-4.5, 4.5),
            dice.between(4.0, 38.0),
            dice.between(-41.5, -32.5),
        ];
        scene.piece(
            "Sector2",
            &kit::debris(dice.between(1.0, 2.2), 40 + k),
            at,
            dice.between(0.0, 6.2),
            kit,
        );
    }
    for (k, y) in [6.0, 16.0, 26.0, 36.0].into_iter().enumerate() {
        scene.light(
            &format!("ShaftLamp{}", k + 1),
            [if k % 2 == 0 { -5.0 } else { 5.0 }, y, -37.0],
            RED,
            420.0,
            12.0,
            k == 0,
        );
        scene.glow(
            "Sector2",
            [if k % 2 == 0 { -5.9 } else { 5.9 }, y, -37.0],
            [0.1, 0.5, 2.4],
            RED,
            2.2,
        );
    }

    // The annex still has a little power: cold work lights, and the shuttle's cradle.
    for (k, x) in [-7.0, 7.0].into_iter().enumerate() {
        scene.light(
            &format!("AnnexLamp{}", k + 1),
            [x, 36.5, -55.0],
            COLD,
            1400.0,
            16.0,
            k == 0,
        );
        scene.glow("Sector3", [x, 37.7, -55.0], [2.4, 0.12, 1.0], COLD, 2.0);
        scene.piece("Sector3", &kit::lamp(), [x, 37.84, -55.0], 0.0, kit);
    }
    for (k, (x, z)) in [(-5.0, -52.0), (5.0, -52.0), (-5.0, -60.0), (5.0, -60.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector3", &kit::cover([3.2, 0.8]), [x, 30.65, z], 0.0, kit);
        scene.block(
            &format!("AnnexCover{}", k + 1),
            [x, 30.65, z],
            [3.2, 1.3, 0.8],
        );
    }
    for k in 0..6 {
        let at = [
            dice.between(-9.0, 9.0),
            dice.between(32.0, 37.0),
            dice.between(-64.0, -46.0),
        ];
        scene.piece(
            "Sector3",
            &kit::debris(dice.between(1.0, 2.0), 80 + k),
            at,
            dice.between(0.0, 6.2),
            kit,
        );
    }
}
