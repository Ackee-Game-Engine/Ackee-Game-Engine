//! Level 1, the tutorial: the freighter *Halcyon Drift*.
//!
//! Five sectors in a line along -Z with a door between each pair. Clear a sector and its door
//! unlocks; the Warden that runs the ship's machines lives in the reactor, and the pod bay is
//! behind it. Everything the later levels do differently, this one does plainly: walk, shoot,
//! open the door.

use std::path::Path;

use super::{
    Air, Boss, Built, Door, Level, Objective, Room, Sector, Side, Theme, container, doorway, room,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, BULWARK, CRAWLER, SCOUT, Scene, TURRET, kit_material, kit_plain, textured,
};
use crate::textures::write_sign;

const CORE: V3 = [0.0, 4.5, -142.0];

struct Part {
    name: &'static str,
    half_width: f32,
    z0: f32,
    z1: f32,
    height: f32,
    tint: V3,
}

const PARTS: [Part; 5] = [
    Part {
        name: "Docking Ring",
        half_width: 7.0,
        z0: 6.0,
        z1: -14.0,
        height: 5.0,
        tint: [0.75, 0.85, 1.0],
    },
    Part {
        name: "Cargo Bay",
        half_width: 16.0,
        z0: -15.0,
        z1: -49.0,
        height: 7.0,
        tint: [1.0, 0.72, 0.4],
    },
    Part {
        name: "The Spine",
        half_width: 5.0,
        z0: -50.0,
        z1: -90.0,
        height: 4.5,
        tint: [1.0, 0.25, 0.2],
    },
    Part {
        name: "Crew Deck",
        half_width: 15.0,
        z0: -91.0,
        z1: -123.0,
        height: 6.0,
        tint: [0.6, 1.0, 0.7],
    },
    Part {
        name: "Reactor",
        half_width: 17.0,
        z0: -124.0,
        z1: -160.0,
        height: 10.0,
        tint: [0.35, 0.85, 1.0],
    },
];

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l01");
    let mut level = Level::new(
        "level.ron",
        "Halcyon Drift",
        "Board the freighter. Reach the reactor.",
    );
    level.briefing = vec![
        "The freighter Halcyon Drift stopped answering eleven days ago.",
        "Her machines did not. Board at the docking ring and work aft:",
        "clear a sector and its door console unlocks.",
        "The Warden that runs them is in the reactor. The pod bay is behind it.",
    ];
    level.start = [0.0, 1.0, 3.0, 0.0];
    level.par_seconds = 900.0;
    level.pool = [8, 5, 6, 2, 0, 0, 0, 0, 0];

    // Still polished, since the deck is where the ship's reflections are, but not a mirror from
    // wall to wall: the texture's seams, scuffs and tread roughen it in patches, and those are
    // what make it a floor. 0.4 keeps the clean plate near a roughness of 0.13.
    let theme = Theme {
        deck: textured("deck", [1.0; 3], 0.4, 1.0, ""),
        wall: textured("hull", [1.0; 3], 1.0, 1.0, ""),
        ceiling: textured("ceiling", [1.0; 3], 1.0, 1.0, ""),
        kit: kit_plain(),
        doors: kit_material([1.0; 3], [1.0, 0.6, 0.15], 1.5),
        lamp: 2300.0,
        strips: 1.6,
        frames: true,
        pipes: true,
        rail: true,
    };

    for (index, part) in PARTS.iter().enumerate() {
        let group = format!("Sector{}", index + 1);
        let (lo, hi) = (
            [-part.half_width, 0.0, part.z1],
            [part.half_width, part.height, part.z0],
        );
        let mut shell = Room::new(lo, hi, part.tint).doorway(Side::North, 0.0);
        // Every sector but the first is come into through the one before. The first has the
        // airlock the boarding party came in by, and that is shut: a door on a solid wall.
        if index > 0 {
            shell = shell.doorway(Side::South, 0.0);
        }
        room(&mut scene, &group, &shell, &theme);
        level.sectors.push(Sector {
            name: part.name,
            lo,
            hi,
            entry: [0.0, 1.0, part.z0 - 2.0],
            objective: if index == 4 {
                Objective::Boss
            } else {
                Objective::Clear
            },
            outdoor: false,
        });
    }
    // The airlock the boarding party came in by, shut behind it.
    scene.piece(
        "Sector1",
        &kit::door(),
        [0.0, kit::DOOR_HEIGHT / 2.0, PARTS[0].z0 + 0.12],
        0.0,
        &theme.doors,
    );
    scene.piece(
        "Sector1",
        &kit::door_frame(1.0),
        [0.0, 0.0, PARTS[0].z0 + 0.5],
        0.0,
        &theme.doors,
    );
    write_sign(
        assets,
        "sign_l01_1",
        "01",
        "DOCKING RING",
        "HALCYON DRIFT  //  DECK C",
    );
    scene.sign(
        "Sign0",
        "sign_l01_1",
        [3.7, 2.35, PARTS[0].z1 + 0.03],
        PARTS[0].tint,
        0.0,
    );

    let names = ["CARGO BAY", "THE SPINE", "CREW DECK", "REACTOR", "POD BAY"];
    for (index, part) in PARTS.iter().enumerate() {
        let stem = format!("sign_l01_{}", index + 2);
        write_sign(
            assets,
            &stem,
            &format!("{:02}", index + 2),
            names[index],
            "HALCYON DRIFT  //  DECK C",
        );
        let tint = PARTS
            .get(index + 1)
            .map_or([0.2, 1.0, 0.4], |next| next.tint);
        let door = Door {
            foot: [0.0, 0.0, part.z1 - 0.5],
            along_x: false,
            toward: 1.0,
        };
        doorway(
            &mut scene,
            &mut level,
            &format!("Sector{}", index + 1),
            door,
            &theme,
            Some((&stem, tint)),
        );
    }

    // The pod bay, behind the last door: the way off the ship.
    let pod = Room::new([-3.5, 0.0, -166.5], [3.5, 4.5, -161.0], [0.3, 1.0, 0.5])
        .doorway(Side::South, 0.0);
    let quiet = Theme {
        lamp: 0.0,
        strips: 0.0,
        frames: false,
        pipes: false,
        ..theme.clone()
    };
    room(&mut scene, "Pod", &pod, &quiet);
    scene.glow(
        "Pod",
        [0.0, 2.2, -163.5],
        [2.4, 0.2, 0.2],
        [0.2, 1.0, 0.4],
        6.0,
    );
    scene.light(
        "PodLamp",
        [0.0, 3.8, -164.0],
        [0.3, 1.0, 0.5],
        500.0,
        9.0,
        false,
    );
    level.exit = [0.0, 1.0, -163.5];
    level.exit_radius = 2.2;

    dress(&mut scene, &theme);
    stock(&mut level);

    level.boss = Some(Boss {
        kind: 0,
        core: CORE,
        sector: 4,
        health: 1100.0,
    });
    scene::boss(&mut scene, CORE, [0.3, 0.9, 1.0], [1.0, 0.2, 0.8], 1.0);
    Built {
        scene,
        level,
        air: Air::indoors(2187),
    }
}

/// What is in the rooms: containers, barricades, columns, the reactor's furniture.
fn dress(scene: &mut Scene, theme: &Theme) {
    let kit = &theme.kit;
    let colours: [V3; 3] = [[0.6, 0.2, 0.1], [0.1, 0.42, 0.45], [0.42, 0.43, 0.46]];
    let containers = [
        (-9.0, -22.0, true, 0),
        (-4.0, -24.0, false, 1),
        (6.0, -21.0, true, 2),
        (11.0, -27.0, false, 0),
        (-11.0, -32.0, false, 2),
        (-2.0, -33.0, true, 0),
        (5.0, -35.0, true, 1),
        (11.0, -38.0, true, 2),
        (-8.0, -41.0, true, 1),
        (0.0, -44.0, false, 2),
        (7.0, -45.0, false, 0),
    ];
    for (i, (x, z, along_z, colour)) in containers.into_iter().enumerate() {
        container(
            scene,
            "Sector2",
            &format!("Container{:02}", i + 1),
            [x, 1.3, z],
            along_z,
            colours[colour],
            kit,
        );
    }
    // Two are stacked, for height.
    container(
        scene,
        "Sector2",
        "ContainerTop1",
        [-9.0, 3.9, -22.0],
        true,
        colours[2],
        kit,
    );
    container(
        scene,
        "Sector2",
        "ContainerTop2",
        [11.0, 3.9, -38.0],
        true,
        colours[0],
        kit,
    );

    // The Spine: barricades that alternate sides, and conduits overhead.
    for (i, (x, z)) in [
        (-2.6, -58.0),
        (2.6, -64.0),
        (-2.6, -72.0),
        (2.6, -80.0),
        (-2.6, -86.0),
    ]
    .into_iter()
    .enumerate()
    {
        scene.piece("Sector3", &kit::barrier(4.4), [x, 0.7, z], 0.0, kit);
        scene.block(&format!("Barrier{}", i + 1), [x, 0.7, z], [4.4, 1.4, 0.7]);
    }
    for x in [-3.6, 3.6] {
        scene.trim(
            "Sector3",
            [x, 4.05, -70.0],
            [0.5, 0.5, 38.0],
            "vent",
            kit,
            0.06,
        );
    }

    // Crew deck: two rows of columns, planters glowing green, a low dais in the middle.
    let columns = kit_material([1.0; 3], PARTS[3].tint, 0.45);
    let mut k = 0;
    for x in [-8.0, 8.0] {
        for z in [-98.0, -107.0, -116.0] {
            k += 1;
            scene.piece("Sector4", &kit::pillar(6.0), [x, 3.0, z], 0.0, &columns);
            scene.block(&format!("Pillar{k}"), [x, 3.0, z], [1.5, 6.0, 1.5]);
        }
    }
    for (i, (x, z)) in [
        (-12.5, -102.0),
        (12.5, -102.0),
        (-12.5, -112.0),
        (12.5, -112.0),
        (0.0, -95.5),
    ]
    .into_iter()
    .enumerate()
    {
        scene.piece("Sector4", &kit::planter(), [x, 0.45, z], 0.0, kit);
        scene.block(&format!("Planter{}", i + 1), [x, 0.45, z], [3.0, 0.9, 1.4]);
        scene.glow(
            "Sector4",
            [x, 0.93, z],
            [2.7, 0.06, 1.1],
            [0.2, 1.0, 0.35],
            1.6,
        );
    }
    scene.trim_solid(
        "Sector4",
        "Dais",
        [0.0, 0.15, -107.0],
        [7.0, 0.3, 7.0],
        "panel",
        kit,
        0.06,
    );
    scene.trim(
        "Sector4",
        [0.0, 0.05, -107.0],
        [7.3, 0.1, 7.3],
        "hazard",
        kit,
        0.03,
    );

    // Reactor: a plinth under the core, a ring of low cover, four pylons.
    scene.trim_solid(
        "Sector5",
        "CorePlinth",
        [CORE[0], 0.5, CORE[2]],
        [4.0, 1.0, 4.0],
        "dark",
        kit,
        0.12,
    );
    scene.trim(
        "Sector5",
        [CORE[0], 0.1, CORE[2]],
        [4.6, 0.2, 4.6],
        "hazard",
        kit,
        0.05,
    );
    scene.glow(
        "Sector5",
        [CORE[0], 1.03, CORE[2]],
        [3.4, 0.06, 3.4],
        [0.35, 0.85, 1.0],
        4.0,
    );
    let ring = [
        (9.0, 0.0),
        (-9.0, 0.0),
        (0.0, 9.0),
        (0.0, -9.0),
        (6.4, 6.4),
        (-6.4, 6.4),
        (6.4, -6.4),
        (-6.4, -6.4),
    ];
    for (i, (dx, dz)) in ring.into_iter().enumerate() {
        let wide = f32::abs(dx) < f32::abs(dz) || (dx != 0.0 && dz != 0.0 && i % 2 == 0);
        let size = if wide { [3.2, 0.8] } else { [0.8, 3.2] };
        let at = [CORE[0] + dx, 0.65, CORE[2] + dz];
        scene.piece("Sector5", &kit::cover(size), at, 0.0, kit);
        scene.block(
            &format!("ReactorCover{}", i + 1),
            at,
            [size[0], 1.3, size[1]],
        );
    }
    for (i, (dx, dz)) in [(13.0, 13.0), (-13.0, 13.0), (13.0, -13.0), (-13.0, -13.0)]
        .into_iter()
        .enumerate()
    {
        let at = [CORE[0] + dx, 5.0, CORE[2] + dz];
        scene.trim_solid(
            "Sector5",
            &format!("Pylon{}", i + 1),
            at,
            [1.6, 10.0, 1.6],
            "dark",
            kit,
            0.15,
        );
        scene.trim(
            "Sector5",
            [at[0], 0.4, at[2]],
            [2.1, 0.8, 2.1],
            "hazard",
            kit,
            0.08,
        );
        scene.glow("Sector5", at, [1.7, 9.0, 0.2], [0.35, 0.85, 1.0], 2.5);
    }

    // Stains on the decks: a ship that has been worked in. The engine draws sixteen decals at
    // most and every one is looked at for every pixel, so there are a few, not a lot.
    for (i, (x, z, size, turn)) in [
        (-6.0, -30.0, 2.6, 40.0),
        (9.0, -40.0, 3.2, 130.0),
        (1.5, -68.0, 2.0, 200.0),
        (-7.0, -104.0, 3.0, 75.0),
        (6.0, -118.0, 2.4, 300.0),
        (-9.0, -150.0, 3.3, 15.0),
    ]
    .into_iter()
    .enumerate()
    {
        scene.decal(
            &format!("Stain{:02}", i + 1),
            [x, 0.0, z],
            [size, size * 0.8, 0.5],
            "stain",
            [-90.0, turn, 0.0],
            [0.25, 0.22, 0.2, 0.85],
            0.25,
            0.6,
        );
    }
}

/// What is in the rooms that the game keeps track of: machines, pickups, crates and drums.
fn stock(level: &mut Level) {
    let spawns = [
        (0, SCOUT, -3.0, -8.0),
        (0, SCOUT, 3.5, -11.0),
        (1, SCOUT, -9.0, -26.0),
        (1, SCOUT, 8.0, -30.0),
        (1, SCOUT, 0.0, -42.0),
        (1, SCOUT, -11.0, -44.0),
        (1, TURRET, 12.5, -45.0),
        (1, TURRET, -12.5, -36.0),
        (1, CRAWLER, 4.0, -38.0),
        (2, CRAWLER, -2.0, -62.0),
        (2, CRAWLER, 2.0, -70.0),
        (2, CRAWLER, 0.0, -78.0),
        (2, CRAWLER, -2.5, -86.0),
        (2, TURRET, 3.0, -76.0),
        (2, TURRET, -3.0, -87.5),
        (2, SCOUT, 0.0, -66.0),
        (3, SCOUT, -8.0, -100.0),
        (3, SCOUT, 8.0, -103.0),
        (3, SCOUT, 0.0, -112.0),
        (3, SCOUT, -10.0, -118.0),
        (3, SCOUT, 10.0, -119.0),
        (3, CRAWLER, -4.0, -108.0),
        (3, CRAWLER, 4.0, -114.0),
        (3, CRAWLER, 0.0, -120.0),
        (3, BULWARK, 0.0, -117.0),
        (3, TURRET, 12.0, -121.0),
        (4, TURRET, -14.0, -157.0),
        (4, TURRET, 14.0, -157.0),
    ];
    for (sector, kind, x, z) in spawns {
        level.spawn(sector, kind, x, z, 0);
    }
    let pickups = [
        (0, -5.0, -12.0),
        (1, 5.0, -12.0),
        (2, 0.0, -46.5),
        (0, -14.0, -20.0),
        (1, 14.0, -20.0),
        (0, 13.0, -47.0),
        (1, -13.0, -47.0),
        (3, 0.0, -71.0),
        (0, -3.5, -58.5),
        (1, 3.5, -83.0),
        (0, 3.5, -88.0),
        (0, -13.0, -93.0),
        (1, 13.0, -93.0),
        (0, 13.0, -121.5),
        (1, -13.0, -121.5),
        (0, -15.0, -126.0),
        (1, 15.0, -126.0),
        (0, -15.0, -158.0),
        (1, 15.0, -158.0),
        (1, 0.0, -127.0),
    ];
    level.pickups = pickups
        .into_iter()
        .map(|(kind, x, z)| (kind, [x, 0.9, z]))
        .collect();
    let crates = [
        (-6.0, -19.0),
        (-5.2, -19.3),
        (-5.6, -19.1),
        (2.0, -28.0),
        (2.7, -28.4),
        (9.0, -33.0),
        (-13.0, -27.0),
        (-3.0, -39.0),
        (3.5, -41.0),
        (13.0, -42.0),
    ];
    level.crates = crates.into_iter().map(|(x, z)| [x, 0.4, z]).collect();
    let barrels = [
        (-7.0, -28.0),
        (8.5, -24.0),
        (2.0, -40.0),
        (-3.5, -64.0),
        (3.5, -80.0),
        (-9.0, -105.0),
        (9.0, -110.0),
        (0.0, -100.0),
    ];
    level.barrels = barrels.into_iter().map(|(x, z)| [x, 0.6, z]).collect();
}
