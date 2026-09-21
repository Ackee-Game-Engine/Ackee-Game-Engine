//! Level 6: Arcadia, the colony's biodome.
//!
//! The freight lift comes up inside the dome the colonists grew their food in. Nobody has
//! tended it for a long time and it has not minded. In the atrium is an uplink that can call
//! the fleet down - if it can be kept running for a minute and a half, with everything in the
//! dome coming to stop it.
//!
//! What makes it a different place: it is a siege, not an advance. The middle of the level is
//! one room to be held against waves that come from every side and get worse, and the player
//! chooses where to stand. It is green and humid and overgrown - soil underfoot, racks of
//! plants under grow-lights, haze in the air - and what lives in it is small and fast and comes
//! in swarms.

use std::path::Path;

use super::{
    Air, Built, Door, Level, Objective, Room, Side, Theme, console, doorway, room, sign_stem,
    way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, AEGIS, CRAWLER, MITE, SCOUT, STALKER, Scene, TURRET, kit_material, textured,
};

const LEAF: V3 = [0.7, 1.0, 0.75];
const GROW: V3 = [0.85, 0.45, 1.0];
const BED: V3 = [0.2, 1.0, 0.35];

/// A rack of plants under its own grow-light, `long` along X.
fn planted_rack(
    scene: &mut Scene,
    group: &str,
    label: &str,
    foot: V3,
    long: f32,
    kit_material: &str,
) {
    scene.piece(group, &kit::rack(long), foot, 0.0, kit_material);
    scene.block(label, [foot[0], foot[1] + 1.3, foot[2]], [long, 2.6, 1.1]);
    for y in [0.62, 1.42, 2.22] {
        scene.glow(
            group,
            [foot[0], foot[1] + y, foot[2]],
            [long - 0.3, 0.05, 0.9],
            BED,
            1.1,
        );
    }
}

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l06");
    let mut level = Level::new(
        "level_06.ron",
        "Arcadia",
        "Hold the uplink for ninety seconds.",
    );
    level.briefing = vec![
        "The lift comes up inside Arcadia, the dome the colony grew its food in. It has gone wild.",
        "The uplink in the atrium can call the fleet down. It needs ninety seconds, and it is not quiet.",
        "Everything in the dome will come for it. Pick your ground, watch every side, and stay alive.",
        "Mites come in swarms and die to a shot each. Do not let them gather.",
    ];
    level.footstep = "step_rock";
    level.item_name = "seed core";
    level.par_seconds = 480.0;
    level.start = [0.0, 1.0, -2.0, 0.0];

    let soil = textured("soil", [1.0; 3], 1.0, 0.0, "");
    let mut theme = Theme::of(
        soil.clone(),
        textured("biodome", [1.0; 3], 1.0, 1.0, ""),
        textured("biodome", [0.8; 3], 1.0, 1.0, ""),
    );
    theme.kit = kit_material([0.85, 0.95, 0.88], LEAF, 1.8);
    theme.doors = kit_material([0.85, 0.95, 0.88], [0.4, 1.0, 0.5], 1.8);
    theme.lamp = 2000.0;
    theme.pipes = false;

    let nursery = Room::new([-12.0, 0.0, -30.0], [12.0, 6.0, 0.0], LEAF).doorway(Side::North, 0.0);
    room(&mut scene, "Sector1", &nursery, &theme);
    level.sector("Nursery", &nursery, [0.0, 1.0, -2.0], Objective::Clear);

    let atrium = Room::new([-20.0, 0.0, -72.0], [20.0, 16.0, -31.0], LEAF)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector2", &atrium, &theme);
    level.sector(
        "The Atrium",
        &atrium,
        [0.0, 1.0, -33.0],
        Objective::Hold(90.0),
    );

    let mut vault_theme = Theme::of(
        textured("deck", [0.85, 1.0, 0.9], 0.6, 1.0, ""),
        theme.wall.clone(),
        theme.ceiling.clone(),
    );
    vault_theme.kit = theme.kit.clone();
    vault_theme.doors = theme.doors.clone();
    let vault = Room::new([-9.0, 0.0, -98.0], [9.0, 5.0, -73.0], [0.6, 0.9, 1.0])
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    room(&mut scene, "Sector3", &vault, &vault_theme);
    level.sector(
        "Seed Vault",
        &vault,
        [0.0, 1.0, -75.0],
        Objective::Collect(2),
    );

    let pad = Room::new([-4.0, 0.0, -106.0], [4.0, 4.5, -99.0], LEAF).doorway(Side::South, 0.0);
    way_out(&mut scene, &mut level, "Pad", &pad, &vault_theme);

    let subtitle = "ARCADIA AGRICULTURAL DOME";
    for (index, (z, title, tint)) in [
        (-30.5, "THE ATRIUM", LEAF),
        (-72.5, "SEED VAULT", [0.6, 0.9, 1.0]),
        (-98.5, "LANDING PAD", [0.3, 1.0, 0.5]),
    ]
    .into_iter()
    .enumerate()
    {
        let stem = sign_stem(assets, 6, index + 2, title, subtitle);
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

    // The nursery: rows of racks under violet grow-lights, with aisles between to fight down.
    let kit = theme.kit.clone();
    let mut n = 0;
    for z in [-7.0, -13.0, -19.0, -25.0] {
        for x in [-6.5, 6.5] {
            n += 1;
            planted_rack(
                &mut scene,
                "Sector1",
                &format!("NurseryRack{n}"),
                [x, 0.0, z],
                7.0,
                &kit,
            );
        }
        scene.light(
            &format!("NurseryGrow{n}"),
            [0.0, 4.6, z],
            GROW,
            520.0,
            9.0,
            false,
        );
    }

    // The atrium: the uplink on a dais in the middle, four columns round it, planters for
    // cover, racks along the walls, and a gallery of grow-lights sixteen metres up.
    let (ux, uz) = (0.0, -51.5);
    scene.trim_solid(
        "Sector2",
        "UplinkDais",
        [ux, 0.15, uz],
        [8.0, 0.3, 8.0],
        "panel",
        &kit,
        0.06,
    );
    scene.trim(
        "Sector2",
        [ux, 0.05, uz],
        [8.4, 0.1, 8.4],
        "hazard",
        &kit,
        0.03,
    );
    console(
        &mut scene,
        "Sector2",
        "Uplink",
        [ux, 0.3, uz],
        0.0,
        &kit_material([1.0; 3], [0.3, 1.0, 0.6], 4.0),
    );
    scene.piece("Sector2", &kit::mast(11.0), [ux, 0.3, uz - 1.6], 0.0, &kit);
    scene.light(
        "UplinkBeacon",
        [ux, 10.8, uz - 1.6],
        [0.3, 1.0, 0.6],
        2600.0,
        24.0,
        false,
    );
    let columns = kit_material([0.9, 1.0, 0.92], LEAF, 0.5);
    for (k, (x, z)) in [(-9.0, -42.0), (9.0, -42.0), (-9.0, -61.0), (9.0, -61.0)]
        .into_iter()
        .enumerate()
    {
        scene.piece("Sector2", &kit::pillar(16.0), [x, 8.0, z], 0.0, &columns);
        scene.block(
            &format!("AtriumColumn{}", k + 1),
            [x, 8.0, z],
            [1.5, 16.0, 1.5],
        );
    }
    for (k, (x, z)) in [
        (-5.5, -45.0),
        (5.5, -45.0),
        (-5.5, -58.0),
        (5.5, -58.0),
        (-14.0, -51.5),
        (14.0, -51.5),
    ]
    .into_iter()
    .enumerate()
    {
        scene.piece("Sector2", &kit::planter(), [x, 0.45, z], 0.0, &kit);
        scene.block(
            &format!("AtriumPlanter{}", k + 1),
            [x, 0.45, z],
            [3.0, 0.9, 1.4],
        );
        scene.glow("Sector2", [x, 0.93, z], [2.7, 0.06, 1.1], BED, 1.4);
    }
    for (k, z) in [-38.0, -46.0, -57.0, -65.0].into_iter().enumerate() {
        for (side, x) in [-16.5f32, 16.5].into_iter().enumerate() {
            planted_rack(
                &mut scene,
                "Sector2",
                &format!("AtriumRack{}_{}", k + 1, side + 1),
                [x, 0.0, z],
                5.0,
                &kit,
            );
        }
    }
    for (k, (x, z)) in [(-10.0, -40.0), (10.0, -40.0), (-10.0, -63.0), (10.0, -63.0)]
        .into_iter()
        .enumerate()
    {
        scene.light(
            &format!("AtriumGrow{}", k + 1),
            [x, 9.0, z],
            GROW,
            1500.0,
            18.0,
            false,
        );
    }

    // The vault: cold, clean and dry. Two cores in cradles at the far end.
    level.items = vec![[-5.5, 1.3, -94.0], [5.5, 1.3, -94.0]];
    scene::items(&mut scene, &level.items, [0.6, 1.0, 0.4]);
    for (k, x) in [-5.5, 5.5].into_iter().enumerate() {
        scene.trim_solid(
            "Sector3",
            &format!("Cradle{}", k + 1),
            [x, 0.4, -94.0],
            [1.4, 0.8, 1.4],
            "dark",
            &kit,
            0.05,
        );
        scene.piece(
            "Sector3",
            &kit::tank(0.9, 3.4),
            [x * 1.3, 0.0, -84.0],
            0.0,
            &kit,
        );
        scene.block(
            &format!("VaultTank{}", k + 1),
            [x * 1.3, 1.7, -84.0],
            [1.8, 3.4, 1.8],
        );
    }
    scene::no_boss(&mut scene);

    // The nursery is the first the player sees of mites: a lot of them, not all at once.
    for k in 0..6 {
        level.spawn_at(
            0,
            MITE,
            [-9.0 + k as f32 * 3.6, 3.0, -16.0 - (k % 2) as f32 * 8.0],
            0,
        );
    }
    for k in 0..6 {
        level.spawn_at(0, MITE, [9.0 - k as f32 * 3.6, 3.5, -26.0], 1);
    }
    level.spawn(0, CRAWLER, -3.0, -27.0, 1);
    level.spawn(0, CRAWLER, 3.0, -27.0, 1);
    // The atrium: a wave every twenty seconds, from a different side each time, each worse.
    for k in 0..6 {
        level.spawn_at(1, MITE, [-17.0 + k as f32 * 1.2, 5.0, -36.0], 0);
    }
    for k in 0..4 {
        level.spawn(1, CRAWLER, 17.0, -40.0 - k as f32 * 7.0, 1);
    }
    for k in 0..4 {
        level.spawn_at(1, SCOUT, [-12.0 + k as f32 * 8.0, 7.0, -69.0], 2);
    }
    for k in 0..6 {
        level.spawn_at(1, MITE, [17.0 - k as f32 * 1.2, 6.0, -66.0], 2);
    }
    level.spawn(1, STALKER, -17.0, -68.0, 3);
    level.spawn(1, STALKER, 17.0, -35.0, 3);
    for k in 0..3 {
        level.spawn(1, CRAWLER, -17.0, -44.0 - k as f32 * 8.0, 3);
    }
    level.spawn(1, AEGIS, 0.0, -69.0, 4);
    for k in 0..6 {
        level.spawn_at(1, MITE, [-8.0 + k as f32 * 3.2, 8.0, -34.0], 4);
    }
    level.spawn(2, AEGIS, 0.0, -90.0, 0);
    level.spawn(2, TURRET, -7.0, -96.0, 0);
    level.spawn(2, TURRET, 7.0, -96.0, 0);
    level.spawn(2, STALKER, 0.0, -80.0, 1);
    level.fill_pool(0);

    level.pickups = vec![
        (2, [-10.0, 0.9, -3.0]),
        (1, [10.0, 0.9, -3.0]),
        (0, [0.0, 0.9, -28.0]),
        (3, [0.0, 0.9, -46.0]),
        (0, [-18.0, 0.9, -33.0]),
        (1, [18.0, 0.9, -33.0]),
        (0, [18.0, 0.9, -70.0]),
        (1, [-18.0, 0.9, -70.0]),
        (1, [3.0, 0.9, -51.5]),
        (0, [-3.0, 0.9, -51.5]),
        (1, [-7.0, 0.9, -75.0]),
        (0, [7.0, 0.9, -75.0]),
    ];
    level.barrels = vec![
        [-12.0, 0.6, -36.0],
        [12.0, 0.6, -36.0],
        [-12.0, 0.6, -67.0],
        [12.0, 0.6, -67.0],
        [0.0, 0.6, -62.0],
    ];
    level.crates = vec![
        [-2.0, 0.4, -4.0],
        [2.0, 0.4, -4.5],
        [-3.0, 0.7, -49.0],
        [3.0, 0.7, -54.0],
    ];

    let air = Air {
        exposure: 1.25,
        ambient: [0.06, 0.09, 0.065],
        fog: Some((0.016, 0.0, 0.07, [0.5, 0.72, 0.52])),
        ..Air::indoors(7177)
    };
    Built { scene, level, air }
}
