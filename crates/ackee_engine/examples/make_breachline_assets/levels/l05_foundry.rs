//! Level 5: the Foundry.
//!
//! Below the mine is where its ore goes: a smelter the machines have kept running to build more
//! of themselves. Four furnace cores drive it. Put them out and the line stops.
//!
//! What makes it a different place: the floor is against the player. Channels of molten slag
//! run through the casting floor and round the blast furnace, crossed by a few bridges, and the
//! last of it is a tunnel with the slag running across it in gaps that have to be jumped. It is
//! hot orange light and black iron, grating underfoot with the glow coming up through it - and
//! what guards it is armoured: bulwarks, turrets, and the aegis, which has to be got behind.

use std::path::Path;

use super::{
    Air, Built, Door, Hazard, Level, Objective, Room, Side, Theme, doorway, room, sign_stem,
    way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, AEGIS, BOMBARD, BULWARK, CRAWLER, SCOUT, Scene, TURRET, glowing, kit_material, textured,
};

const HEAT: V3 = [1.0, 0.5, 0.18];
const SLAG: V3 = [1.0, 0.45, 0.08];

/// A run of slag let into the floor: something that burns, its glow, and the light off it.
fn slag(
    scene: &mut Scene,
    level: &mut Level,
    group: &str,
    label: &str,
    lo: [f32; 2],
    hi: [f32; 2],
    floor: f32,
) {
    let (centre, size) = (
        [(lo[0] + hi[0]) / 2.0, floor + 0.02, (lo[1] + hi[1]) / 2.0],
        [hi[0] - lo[0], 0.04, hi[1] - lo[1]],
    );
    scene.mass(
        group,
        centre,
        size,
        &glowing("lava", [1.0; 3], 1.0, SLAG, 3.2),
    );
    level.hazards.push(Hazard {
        lo: [lo[0], floor, lo[1]],
        hi: [hi[0], floor + 1.1, hi[1]],
        damage: 45.0,
    });
    let long = size[0].max(size[2]);
    let lights = (long / 9.0).ceil().max(1.0) as i32;
    for k in 0..lights {
        let t = (k as f32 + 0.5) / lights as f32;
        let at = if size[2] > size[0] {
            [centre[0], floor + 1.0, lo[1] + t * size[2]]
        } else {
            [lo[0] + t * size[0], floor + 1.0, centre[2]]
        };
        scene.light(
            &format!("{label}Glow{}", k + 1),
            at,
            SLAG,
            700.0,
            10.0,
            false,
        );
    }
}

/// A bridge over the slag: low enough to step onto, high enough to be out of it.
fn bridge(
    scene: &mut Scene,
    group: &str,
    label: &str,
    centre: [f32; 2],
    size: [f32; 2],
    floor: f32,
    kit_material: &str,
) {
    scene.piece(
        group,
        &kit::platform(size),
        [centre[0], floor + 0.32, centre[1]],
        0.0,
        kit_material,
    );
    scene.block(
        label,
        [centre[0], floor + 0.17, centre[1]],
        [size[0], 0.3, size[1]],
    );
}

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l05");
    let mut level = Level::new(
        "level_05.ron",
        "The Foundry",
        "Four furnace cores. Put them out.",
    );
    level.briefing = vec![
        "Under the mine, a smelter. The machines have kept it running, and what it casts is more machines.",
        "Four furnace cores drive the line: two on the casting floor, two at the blast furnace. Destroy them.",
        "The slag channels will kill you in seconds. Use the bridges, and mind your footing in a fight.",
        "An aegis turns away anything that hits its shield. Get round it, or put a lance through its eye.",
    ];
    level.target_name = "furnace core";
    level.target_health = 380.0;
    level.hazard_name = "MOLTEN SLAG";
    level.par_seconds = 700.0;
    level.start = [0.0, 1.0, -2.0, 0.0];

    let mut theme = Theme::of(
        textured("grate", [1.0; 3], 1.0, 1.0, ""),
        textured("foundry", [1.0; 3], 1.0, 1.0, ""),
        textured("foundry", [0.55; 3], 1.0, 1.0, ""),
    );
    theme.kit = kit_material([0.7, 0.62, 0.55], HEAT, 2.2);
    theme.doors = kit_material([0.75, 0.65, 0.55], HEAT, 2.0);
    theme.lamp = 1700.0;
    theme.strips = 1.2;

    let casting = Room::new([-16.0, 0.0, -36.0], [16.0, 9.0, 0.0], HEAT).doorway(Side::North, 0.0);
    room(&mut scene, "Sector1", &casting, &theme);
    level.sector(
        "Casting Floor",
        &casting,
        [0.0, 1.0, -2.0],
        Objective::Destroy(2),
    );

    let furnace = Room::new([-15.0, 0.0, -72.0], [15.0, 13.0, -37.0], HEAT)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector2", &furnace, &theme);
    level.sector(
        "Blast Furnace",
        &furnace,
        [0.0, 1.0, -39.0],
        Objective::Destroy(2),
    );

    let tunnel = Room::new([-5.0, 0.0, -112.0], [5.0, 5.0, -73.0], SLAG)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    let mut narrow = theme.clone();
    narrow.frames = false;
    narrow.lamp = 900.0;
    room(&mut scene, "Sector3", &tunnel, &narrow);
    level.sector("Slag Tunnel", &tunnel, [0.0, 1.0, -75.0], Objective::Reach);

    let lift = Room::new([-4.0, 0.0, -120.0], [4.0, 4.5, -113.0], HEAT).doorway(Side::South, 0.0);
    way_out(&mut scene, &mut level, "Lift", &lift, &theme);

    let subtitle = "DEEPCORE SMELTER  //  LINE 2";
    for (index, (z, title, tint)) in [
        (-36.5, "BLAST FURNACE", HEAT),
        (-72.5, "SLAG TUNNEL", SLAG),
        (-112.5, "FREIGHT LIFT", [0.3, 1.0, 0.5]),
    ]
    .into_iter()
    .enumerate()
    {
        let stem = sign_stem(assets, 5, index + 2, title, subtitle);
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

    // The casting floor: two channels down its length, a bridge at each third, crucibles over
    // them, a conveyor down the middle carrying nothing any more.
    let kit = theme.kit.clone();
    for (k, x) in [-7.5f32, 7.5].into_iter().enumerate() {
        slag(
            &mut scene,
            &mut level,
            "Sector1",
            &format!("Channel{}", k + 1),
            [x - 1.5, -31.0],
            [x + 1.5, -7.0],
            0.0,
        );
        for (b, z) in [-13.0, -25.0].into_iter().enumerate() {
            bridge(
                &mut scene,
                "Sector1",
                &format!("Bridge{}_{}", k + 1, b + 1),
                [x, z],
                [4.4, 3.0],
                0.0,
                &kit,
            );
        }
        scene.piece("Sector1", &kit::crucible(1.6), [x, 3.2, -19.0], 0.0, &kit);
        scene.glow("Sector1", [x, 5.0, -19.0], [2.2, 0.08, 2.2], SLAG, 4.0);
        scene.trim(
            "Sector1",
            [x, 7.0, -19.0],
            [0.3, 4.0, 0.3],
            "dark",
            &kit,
            0.03,
        );
    }
    scene.piece(
        "Sector1",
        &kit::conveyor(22.0),
        [0.0, 0.0, -18.0],
        0.0,
        &kit,
    );
    scene.block("Conveyor", [0.0, 0.5, -18.0], [1.6, 1.0, 22.0]);
    for (k, (x, z)) in [(-13.5, -4.0), (13.5, -4.0), (-13.5, -33.0), (13.5, -33.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector1", &kit::tank(1.4, 6.0), [x, 0.0, z], 0.0, &kit);
        scene.block(
            &format!("CastingTank{}", k + 1),
            [x, 3.0, z],
            [2.8, 6.0, 2.8],
        );
    }

    // The blast furnace: a tower of iron in the middle of the room with slag all round it and
    // four ways across.
    let (fx, fz) = (0.0, -54.5);
    scene.piece(
        "Sector2",
        &kit::tank(4.2, 12.5),
        [fx, 0.0, fz],
        0.0,
        &kit_material([0.45, 0.4, 0.38], SLAG, 3.0),
    );
    scene.block("Furnace", [fx, 6.0, fz], [8.4, 12.0, 8.4]);
    scene.light(
        "FurnaceHeart",
        [fx, 7.0, fz + 5.0],
        SLAG,
        3000.0,
        22.0,
        true,
    );
    for (k, (lo, hi)) in [
        ([-9.0, fz - 9.0], [9.0, fz - 6.5]),
        ([-9.0, fz + 6.5], [9.0, fz + 9.0]),
        ([-9.0, fz - 6.5], [-6.5, fz + 6.5]),
        ([6.5, fz - 6.5], [9.0, fz + 6.5]),
    ]
    .into_iter()
    .enumerate()
    {
        slag(
            &mut scene,
            &mut level,
            "Sector2",
            &format!("Moat{}", k + 1),
            lo,
            hi,
            0.0,
        );
    }
    for (k, (x, z, size)) in [
        (0.0, fz + 7.75, [3.0, 3.6]),
        (0.0, fz - 7.75, [3.0, 3.6]),
        (-7.75, fz, [3.6, 3.0]),
        (7.75, fz, [3.6, 3.0]),
    ]
    .into_iter()
    .enumerate()
    {
        bridge(
            &mut scene,
            "Sector2",
            &format!("MoatBridge{}", k + 1),
            [x, z],
            size,
            0.0,
            &kit,
        );
    }
    for (k, (x, z)) in [(-12.0, -40.0), (12.0, -40.0), (-12.0, -69.0), (12.0, -69.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector2", &kit::cover([3.2, 0.8]), [x, 0.65, z], 0.0, &kit);
        scene.block(
            &format!("FurnaceCover{}", k + 1),
            [x, 0.65, z],
            [3.2, 1.3, 0.8],
        );
    }

    // The tunnel: the slag crosses it three times, and there is no bridge.
    for (k, (z0, z1)) in [(-83.0, -80.0), (-93.5, -90.0), (-104.0, -100.5)]
        .into_iter()
        .enumerate()
    {
        slag(
            &mut scene,
            &mut level,
            "Sector3",
            &format!("Gap{}", k + 1),
            [-5.0, z0],
            [5.0, z1],
            0.0,
        );
    }

    // The cores: two a room, against the side walls. On the casting floor that is the far side
    // of a channel; round the furnace they are outside the moat, and it is the fight that
    // drives the player across it.
    let half = [0.75, 1.4, 0.75];
    level.targets = vec![
        [-13.0, half[1], -18.0],
        [13.0, half[1], -18.0],
        [-12.5, half[1], fz],
        [12.5, half[1], fz],
    ];
    scene::targets(
        &mut scene,
        &level.targets,
        &kit::core(2.8),
        "target_furnace",
        half,
        SLAG,
    );
    scene::no_boss(&mut scene);

    for (x, z, kind, wave) in [
        (0.0, -30.0, BULWARK, 0),
        (-12.0, -10.0, TURRET, 0),
        (12.0, -28.0, TURRET, 0),
        (-3.0, -22.0, CRAWLER, 0),
        (3.0, -26.0, CRAWLER, 0),
        (0.0, -8.0, AEGIS, 1),
        (-12.0, -30.0, CRAWLER, 1),
        (12.0, -8.0, CRAWLER, 1),
    ] {
        level.spawn(0, kind, x, z, wave);
    }
    for (x, z, kind, wave) in [
        (-11.0, -66.0, TURRET, 0),
        (11.0, -66.0, TURRET, 0),
        (0.0, -42.0, AEGIS, 0),
        (0.0, -68.0, BOMBARD, 0),
        (-12.0, -48.0, BULWARK, 1),
        (12.0, -60.0, AEGIS, 1),
        (-4.0, -42.0, CRAWLER, 1),
        (4.0, -42.0, CRAWLER, 1),
    ] {
        level.spawn(1, kind, x, z, wave);
    }
    level.spawn_at(1, SCOUT, [-10.0, 5.0, -58.0], 0);
    level.spawn_at(1, SCOUT, [10.0, 5.0, -50.0], 1);
    // Nothing has to die in the tunnel, but something is coming down it behind the player.
    for (x, z) in [(-2.0, -76.0), (2.0, -76.0), (0.0, -78.0)] {
        level.spawn(2, CRAWLER, x, z, 0);
    }
    level.spawn(2, TURRET, 0.0, -110.0, 0);
    level.fill_pool(1);

    level.pickups = vec![
        (2, [-3.0, 0.9, -4.0]),
        (1, [3.0, 0.9, -4.0]),
        (0, [-14.0, 0.9, -12.0]),
        (1, [14.0, 0.9, -24.0]),
        (3, [0.0, 0.9, -34.0]),
        (0, [-13.0, 0.9, -39.0]),
        (1, [13.0, 0.9, -39.0]),
        (0, [13.0, 0.9, -70.0]),
        (1, [-13.0, 0.9, -70.0]),
        (0, [-3.5, 0.9, -86.0]),
        (1, [3.5, 0.9, -97.0]),
    ];
    level.barrels = vec![
        [-11.0, 0.6, -24.0],
        [11.0, 0.6, -12.0],
        [-11.0, 0.6, -44.0],
        [11.0, 0.6, -64.0],
        [3.0, 0.6, -108.0],
    ];
    level.crates = vec![
        [-2.5, 0.4, -6.0],
        [2.5, 0.4, -6.4],
        [-13.0, 0.4, -56.0],
        [13.0, 0.4, -52.0],
    ];

    let air = Air {
        exposure: 1.2,
        ambient: [0.09, 0.05, 0.035],
        fog: Some((0.012, 0.0, 0.1, [0.55, 0.28, 0.12])),
        ..Air::indoors(6151)
    };
    Built { scene, level, air }
}
