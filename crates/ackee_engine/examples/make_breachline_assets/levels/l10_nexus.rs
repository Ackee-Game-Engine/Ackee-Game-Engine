//! Level 10: the Nexus.
//!
//! The Basilisk was carrying something, and the shuttle follows where it fell: a structure
//! under the ice that nobody built for people. In the middle of it is what the Warden was a
//! small copy of.
//!
//! What makes it a different place: it is one fight. An antechamber of the machines' best, and
//! then an arena fifty metres across round the Overmind - which has more health than anything
//! before it, calls every kind of machine to it, and fills the floor with rings that have to be
//! jumped, which is what the pads in the corners are for. It looks like nothing else: black
//! glass walls with light running through them in lines.

use std::f32::consts::TAU;
use std::path::Path;

use super::{
    Air, Boss, Built, Door, Hazard, Level, Objective, Pad, Room, Side, Theme, doorway, room,
    sign_stem, way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, AEGIS, BOMBARD, LANCER, MITE, SCOUT, STALKER, Scene, glowing, kit_material,
};

const TRACE: V3 = [0.75, 0.35, 1.0];
const HEART: V3 = [1.0, 0.25, 0.3];
const CORE: V3 = [0.0, 8.0, -62.0];

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l10");
    let mut level = Level::new("level_10.ron", "The Nexus", "End it.");
    level.briefing = vec![
        "Under the ice, where the Basilisk's cargo fell: a place the machines made for themselves.",
        "What runs them all is here. The Warden was a copy of it, and a small one.",
        "Break its nodes to open its shell, as before. It has more of everything, and it will call for help.",
        "Its rings fill the floor. The pads in the corners will put you over them.",
    ];
    level.hazard_name = "CORE DISCHARGE";
    level.par_seconds = 540.0;
    level.start = [0.0, 1.0, -2.0, 0.0];

    // Walls of black glass with lines of light in them; the floor is the same, and dimmer.
    let mut theme = Theme::of(
        glowing("nexus", [1.0; 3], 0.7, TRACE, 0.22),
        glowing("nexus", [1.0; 3], 1.0, TRACE, 0.3),
        glowing("nexus", [0.7; 3], 1.0, TRACE, 0.28),
    );
    theme.kit = kit_material([0.35, 0.33, 0.4], TRACE, 3.0);
    theme.doors = kit_material([0.4, 0.38, 0.45], HEART, 2.6);
    theme.lamp = 1200.0;
    theme.strips = 0.0;
    theme.pipes = false;
    theme.rail = false;

    let threshold =
        Room::new([-12.0, 0.0, -30.0], [12.0, 7.0, 0.0], TRACE).doorway(Side::North, 0.0);
    room(&mut scene, "Sector1", &threshold, &theme);
    level.sector("Threshold", &threshold, [0.0, 1.0, -2.0], Objective::Clear);

    let arena = Room::new([-26.0, 0.0, -93.0], [26.0, 20.0, -31.0], HEART)
        .doorway(Side::South, 0.0)
        .doorway(Side::North, 0.0);
    let mut open = theme.clone();
    open.frames = false;
    room(&mut scene, "Sector2", &arena, &open);
    level.sector("The Nexus", &arena, [0.0, 1.0, -33.0], Objective::Boss);

    let tap = Room::new([-4.0, 0.0, -101.0], [4.0, 4.5, -94.0], TRACE).doorway(Side::South, 0.0);
    way_out(&mut scene, &mut level, "Tap", &tap, &theme);

    let subtitle = "STRUCTURE UNDER THE ICE";
    let stem = sign_stem(assets, 10, 2, "THE NEXUS", subtitle);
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
        Some((&stem, HEART)),
    );
    let stem = sign_stem(assets, 10, 3, "THE WAY OUT", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [0.0, 0.0, -93.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );

    // The threshold: a hall of columns, each with a line of light up it.
    let kit = theme.kit.clone();
    let columns = kit_material([0.3, 0.28, 0.36], TRACE, 1.4);
    let mut k = 0;
    for z in [-7.0, -15.0, -23.0] {
        for x in [-6.5, 6.5] {
            k += 1;
            scene.piece("Sector1", &kit::pillar(7.0), [x, 3.5, z], 0.0, &columns);
            scene.block(&format!("ThresholdColumn{k}"), [x, 3.5, z], [1.5, 7.0, 1.5]);
        }
    }

    // The arena. The core hangs over a plinth in the middle, with a discharge under it that is
    // not to be stood in; a ring of cover at nine metres; pylons at the corners of an inner
    // square; and a pad in each corner of the room.
    scene.trim_solid(
        "Sector2",
        "NexusPlinth",
        [CORE[0], 0.75, CORE[2]],
        [5.0, 1.5, 5.0],
        "dark",
        &kit,
        0.15,
    );
    scene.trim(
        "Sector2",
        [CORE[0], 0.1, CORE[2]],
        [6.0, 0.2, 6.0],
        "hazard",
        &kit,
        0.05,
    );
    scene.glow(
        "Sector2",
        [CORE[0], 1.53, CORE[2]],
        [4.2, 0.06, 4.2],
        HEART,
        4.5,
    );
    level.hazards.push(Hazard {
        lo: [CORE[0] - 4.5, 0.0, CORE[2] - 4.5],
        hi: [CORE[0] + 4.5, 3.0, CORE[2] + 4.5],
        damage: 25.0,
    });
    scene.glow(
        "Sector2",
        [CORE[0], 0.03, CORE[2]],
        [9.0, 0.05, 9.0],
        HEART,
        1.2,
    );
    for n in 0..10 {
        let angle = TAU * n as f32 / 10.0;
        let (x, z) = (CORE[0] + angle.cos() * 12.0, CORE[2] + angle.sin() * 12.0);
        let wide = angle.sin().abs() > 0.7;
        let size = if wide { [3.2, 0.8] } else { [0.8, 3.2] };
        scene.piece("Sector2", &kit::cover(size), [x, 0.65, z], 0.0, &kit);
        scene.block(
            &format!("NexusCover{}", n + 1),
            [x, 0.65, z],
            [size[0], 1.3, size[1]],
        );
    }
    for (n, (dx, dz)) in [(18.0, 18.0), (-18.0, 18.0), (18.0, -18.0), (-18.0, -18.0)]
        .into_iter()
        .enumerate()
    {
        let at = [CORE[0] + dx, 10.0, CORE[2] + dz];
        scene.trim_solid(
            "Sector2",
            &format!("NexusPylon{}", n + 1),
            at,
            [1.8, 20.0, 1.8],
            "dark",
            &kit,
            0.18,
        );
        scene.glow("Sector2", at, [1.9, 18.0, 0.2], TRACE, 3.0);
        scene.glow("Sector2", at, [0.2, 18.0, 1.9], TRACE, 3.0);
    }
    for (dx, dz) in [(23.0, 28.0), (-23.0, 28.0), (23.0, -28.0), (-23.0, -28.0)] {
        let at = [CORE[0] + dx, 0.0, CORE[2] + dz];
        scene.piece(
            "Sector2",
            &kit::jump_pad(),
            at,
            0.0,
            &kit_material([1.0; 3], [0.3, 1.0, 0.6], 3.5),
        );
        level.pads.push(Pad { at, boost: 10.5 });
    }

    level.boss = Some(Boss {
        kind: 1,
        core: CORE,
        sector: 1,
        health: 2400.0,
    });
    scene::boss(&mut scene, CORE, HEART, [1.0, 0.8, 0.2], 1.35);

    // The threshold holds the best the machines have; what the Overmind calls up comes out of
    // the pool, so the pool is deeper than its spawns.
    for (x, z, kind, wave) in [
        (-8.0, -24.0, AEGIS, 0),
        (8.0, -24.0, AEGIS, 0),
        (0.0, -28.0, LANCER, 0),
        (-4.0, -12.0, STALKER, 0),
        (4.0, -12.0, STALKER, 0),
        (0.0, -20.0, BOMBARD, 1),
    ] {
        level.spawn(0, kind, x, z, wave);
    }
    for n in 0..6 {
        level.spawn_at(0, MITE, [-10.0 + n as f32 * 4.0, 4.0, -18.0], 1);
    }
    level.fill_pool(0);
    level.pool[SCOUT] = 6;
    level.pool[scene::CRAWLER] = 4;
    level.pool[MITE] = level.pool[MITE].max(8);
    level.pool[AEGIS] += 1;
    level.pool[STALKER] += 1;

    level.pickups = vec![
        (2, [-3.0, 0.9, -4.0]),
        (3, [3.0, 0.9, -4.0]),
        (0, [-10.0, 0.9, -28.0]),
        (1, [10.0, 0.9, -28.0]),
        (0, [-24.0, 0.9, -33.0]),
        (1, [24.0, 0.9, -33.0]),
        (0, [24.0, 0.9, -91.0]),
        (1, [-24.0, 0.9, -91.0]),
        (1, [-24.0, 0.9, -62.0]),
        (0, [24.0, 0.9, -62.0]),
        (1, [0.0, 0.9, -40.0]),
        (0, [0.0, 0.9, -84.0]),
        (1, [-12.0, 0.9, -80.0]),
        (1, [12.0, 0.9, -44.0]),
    ];
    level.barrels = vec![
        [-16.0, 0.6, -46.0],
        [16.0, 0.6, -46.0],
        [-16.0, 0.6, -78.0],
        [16.0, 0.6, -78.0],
    ];

    let air = Air {
        exposure: 1.4,
        ambient: [0.035, 0.025, 0.05],
        fog: Some((0.006, 0.0, 0.1, [0.3, 0.15, 0.4])),
        ..Air::indoors(11213)
    };
    Built { scene, level, air }
}
