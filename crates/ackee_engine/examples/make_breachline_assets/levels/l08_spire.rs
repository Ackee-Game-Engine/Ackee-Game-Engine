//! Level 8: the Spire, an orbital elevator's station a third of the way up its cable.
//!
//! The fleet cannot come down while the Spire's guns can see it. The guns are aimed from the
//! apex, two cores in a room at the top of a climbing shaft that was never meant to be climbed
//! on foot.
//!
//! What makes it a different place: it goes up. Gravity here is a third of a deck's, so a jump
//! is a long slow arc and a fall is a nuisance rather than a death, and the middle of the level
//! is a shaft fifty metres tall crossed by ledges, with pads that throw the player from one to
//! the next while turrets and lancers on the ledges above shoot down. It is white, clean and
//! bright where everything before it was dark, and at the top the walls are windows.

use std::path::Path;

use super::{
    Air, Built, Door, Level, Objective, Pad, Room, Side, Theme, doorway, room, sign_stem, way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{self, AEGIS, LANCER, MITE, SCOUT, Scene, TURRET, kit_material, textured};

const WHITE: V3 = [0.85, 0.93, 1.0];
const TOP: f32 = 44.0;

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l08");
    let mut level = Level::new("level_08.ron", "The Spire", "Climb. Blind the guns.");
    level.briefing = vec![
        "The Spire: a station on the elevator cable, and the guns that keep the fleet off the planet.",
        "Two fire-control cores aim them, in the apex at the top of the service shaft. Destroy both.",
        "Gravity is a third of what you are used to. You jump high, fall slowly, and the pads throw you higher.",
        "The shaft is fifty metres of ledges, and everything on the ledges above you can see you coming.",
    ];
    level.gravity = 5.0;
    level.target_name = "fire-control core";
    level.target_health = 450.0;
    level.par_seconds = 600.0;
    level.start = [0.0, 1.0, -2.0, 0.0];

    let mut theme = Theme::of(
        textured("spire", [0.8, 0.84, 0.9], 0.8, 1.0, ""),
        textured("spire", [1.0; 3], 1.0, 1.0, ""),
        textured("spire", [0.9; 3], 1.0, 1.0, ""),
    );
    theme.kit = kit_material([1.0; 3], WHITE, 2.4);
    theme.doors = kit_material([1.0; 3], [0.4, 0.8, 1.0], 2.2);
    theme.lamp = 3000.0;
    theme.strips = 2.0;
    theme.pipes = false;

    let ring = Room::new([-14.0, 0.0, -28.0], [14.0, 8.0, 0.0], WHITE).doorway(Side::North, 0.0);
    room(&mut scene, "Sector1", &ring, &theme);
    level.sector("Base Ring", &ring, [0.0, 1.0, -2.0], Objective::Clear);

    let shaft = Room::new([-12.0, 0.0, -54.0], [12.0, TOP + 8.0, -29.0], WHITE)
        .doorway(Side::South, 0.0)
        .doorway_at(Side::North, 0.0, TOP);
    let mut shaft_theme = theme.bare();
    shaft_theme.lamp = 0.0;
    room(&mut scene, "Sector2", &shaft, &shaft_theme);
    // Light up the side walls, which the ledges' own lamps are hidden from below by the ledges.
    for k in 0..4 {
        let y = 5.0 + 12.0 * k as f32;
        for (side, x) in [("W", -11.4), ("E", 11.4)] {
            scene.glow("Sector2", [x, y, -41.5], [0.2, 3.0, 0.5], WHITE, 6.0);
            scene.light(
                &format!("ShaftWall{side}{}", k + 1),
                [x * 0.9, y, -41.5],
                WHITE,
                2200.0,
                20.0,
                false,
            );
        }
    }
    level.sector("The Climb", &shaft, [0.0, 1.0, -31.0], Objective::Reach);

    // The apex: its side walls are windows, which here means nothing to see and something to
    // walk into, with the stars behind.
    let apex = Room::new([-14.0, TOP, -84.0], [14.0, TOP + 9.0, -55.0], WHITE)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0)
        .open(Side::East)
        .open(Side::West);
    room(&mut scene, "Sector3", &apex, &theme);
    level.sector(
        "The Apex",
        &apex,
        [0.0, TOP + 1.0, -57.0],
        Objective::Destroy(2),
    );
    for (k, x) in [-14.25f32, 14.25].into_iter().enumerate() {
        scene.block(
            &format!("ApexWindow{}", k + 1),
            [x, TOP + 4.5, -69.5],
            [0.5, 9.0, 29.0],
        );
        // Mullions, so that a window reads as a window and not as a missing wall.
        for m in 0..7 {
            scene.trim(
                "Sector3",
                [x, TOP + 4.5, -56.5 - m as f32 * 4.3],
                [0.3, 9.0, 0.3],
                "dark",
                &theme.kit,
                0.04,
            );
        }
        scene.trim(
            "Sector3",
            [x, TOP + 1.0, -69.5],
            [0.3, 0.3, 29.0],
            "dark",
            &theme.kit,
            0.04,
        );
    }

    let car =
        Room::new([-4.0, TOP, -92.0], [4.0, TOP + 4.5, -85.0], WHITE).doorway(Side::South, 0.0);
    way_out(&mut scene, &mut level, "Car", &car, &theme);

    let subtitle = "TESSALY ELEVATOR  //  SPIRE STATION";
    let stem = sign_stem(assets, 8, 2, "SERVICE SHAFT", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector1",
        Door {
            foot: [0.0, 0.0, -28.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, WHITE)),
    );
    let stem = sign_stem(assets, 8, 3, "THE APEX", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [0.0, TOP, -54.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, WHITE)),
    );
    let stem = sign_stem(assets, 8, 4, "CABLE CAR", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector3",
        Door {
            foot: [0.0, TOP, -84.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );

    // The base ring: consoles and cover, a ring of light in the floor.
    let kit = theme.kit.clone();
    for (k, (x, z)) in [(-8.0, -9.0), (8.0, -9.0), (-8.0, -20.0), (8.0, -20.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector1", &kit::cover([3.2, 0.8]), [x, 0.65, z], 0.0, &kit);
        scene.block(
            &format!("RingCover{}", k + 1),
            [x, 0.65, z],
            [3.2, 1.3, 0.8],
        );
    }
    scene.piece(
        "Sector1",
        &kit::pillar(8.0),
        [0.0, 4.0, -14.0],
        0.0,
        &kit_material([1.0; 3], WHITE, 0.6),
    );
    scene.block("RingColumn", [0.0, 4.0, -14.0], [1.5, 8.0, 1.5]);

    // The climb. Ledges zig-zag up the shaft, each with a pad that throws the player to the
    // next: under this gravity a pad's 9 m/s is eight metres of height, and a ledge is six above
    // the last. The top one runs the width of the shaft, level with the door's threshold.
    let ledges = 7;
    for k in 0..ledges {
        let y = 8.0 + k as f32 * 6.0;
        let (x, z) = (
            if k % 2 == 0 { -6.5 } else { 6.5 },
            -36.0 - (k % 3) as f32 * 5.0,
        );
        let last = k == ledges - 1;
        let (centre, size) = if last {
            ([0.0, y, -50.5], [24.0, 7.0])
        } else {
            ([x, y, z], [9.0, 7.0])
        };
        scene.piece("Sector2", &kit::platform(size), centre, 0.0, &kit);
        scene.block(
            &format!("Ledge{}", k + 1),
            [centre[0], centre[1] - 0.15, centre[2]],
            [size[0], 0.3, size[1]],
        );
        scene.light(
            &format!("LedgeLamp{}", k + 1),
            [centre[0], y + 3.5, centre[2]],
            WHITE,
            2800.0,
            22.0,
            k == 0,
        );
        if !last {
            // The pad on this ledge is at the end nearer the next one.
            let next_x = if (k + 1) % 2 == 0 { -6.5 } else { 6.5 };
            let pad = [x + (next_x - x).signum() * 2.5, y, z];
            scene.piece("Sector2", &kit::jump_pad(), pad, 0.0, &kit);
            level.pads.push(Pad {
                at: pad,
                boost: 9.5,
            });
        }
    }
    // And one on the floor, to get onto the first.
    let first = [-3.0, 0.0, -36.0];
    scene.piece("Sector2", &kit::jump_pad(), first, 0.0, &kit);
    level.pads.push(Pad {
        at: first,
        boost: 9.5,
    });
    assert!(
        (8.0 + (ledges - 1) as f32 * 6.0 - TOP).abs() < 0.01,
        "the top ledge meets the door"
    );

    // The apex: the two cores, either side, and cover down the middle.
    let half = [0.75, 1.5, 0.75];
    level.targets = vec![[-9.0, TOP + half[1], -76.0], [9.0, TOP + half[1], -76.0]];
    scene::targets(
        &mut scene,
        &level.targets,
        &kit::core(3.0),
        "target_firecontrol",
        half,
        [0.4, 0.8, 1.0],
    );
    for (k, z) in [-62.0, -70.0, -78.0].into_iter().enumerate() {
        scene.piece(
            "Sector3",
            &kit::cover([0.8, 3.2]),
            [0.0, TOP + 0.65, z],
            0.0,
            &kit,
        );
        scene.block(
            &format!("ApexCover{}", k + 1),
            [0.0, TOP + 0.65, z],
            [0.8, 1.3, 3.2],
        );
    }
    scene::no_boss(&mut scene);

    for (x, z, kind) in [
        (-10.0, -24.0, TURRET),
        (10.0, -24.0, TURRET),
        (0.0, -26.0, TURRET),
    ] {
        level.spawn(0, kind, x, z, 0);
    }
    for (x, y, z) in [(-6.0, 3.0, -12.0), (6.0, 4.0, -16.0), (0.0, 3.5, -22.0)] {
        level.spawn_at(0, SCOUT, [x, y, z], 0);
    }
    // On the ledges: a turret on every other one, lancers at the top looking down the shaft.
    for k in [1, 3, 5] {
        let y = 8.0 + k as f32 * 6.0;
        level.spawn_at(
            1,
            TURRET,
            [
                if k % 2 == 0 { -8.5 } else { 8.5 },
                y,
                -36.0 - (k % 3) as f32 * 5.0,
            ],
            0,
        );
    }
    level.spawn_at(1, LANCER, [-9.0, TOP, -51.0], 0);
    level.spawn_at(1, LANCER, [9.0, TOP, -51.0], 0);
    for (y, z) in [(14.0, -42.0), (26.0, -38.0), (36.0, -44.0)] {
        level.spawn_at(1, SCOUT, [0.0, y, z], 0);
    }
    level.spawn(2, AEGIS, -5.0, -72.0, 0);
    level.spawn(2, AEGIS, 5.0, -72.0, 0);
    level.spawn(2, TURRET, 0.0, -82.0, 0);
    for k in 0..6 {
        level.spawn_at(2, MITE, [-10.0 + k as f32 * 4.0, TOP + 5.0, -66.0], 1);
    }
    level.fill_pool(1);

    level.pickups = vec![
        (2, [-11.0, 0.9, -3.0]),
        (1, [11.0, 0.9, -3.0]),
        (3, [0.0, 0.9, -32.0]),
        (0, [-10.0, 0.9, -52.0]),
        (1, [10.0, 0.9, -52.0]),
        (0, [6.5, 14.9, -41.0]),
        (1, [-6.5, 20.9, -46.0]),
        (0, [10.0, TOP + 0.9, -50.5]),
        (1, [-10.0, TOP + 0.9, -50.5]),
        (0, [-12.0, TOP + 0.9, -57.0]),
        (1, [12.0, TOP + 0.9, -57.0]),
    ];
    level.barrels = vec![
        [-4.0, 0.6, -24.0],
        [4.0, 0.6, -24.0],
        [0.0, TOP + 0.6, -66.0],
    ];
    level.crates = vec![[-3.0, 0.4, -5.0], [3.0, 0.4, -5.5], [9.0, 0.4, -33.0]];

    let air = Air {
        exposure: 1.1,
        ambient: [0.1, 0.11, 0.13],
        skybox: Some("textures/sky_stars.hdr"),
        sky_intensity: 1.2,
        ..Air::indoors(9203)
    };
    Built { scene, level, air }
}
