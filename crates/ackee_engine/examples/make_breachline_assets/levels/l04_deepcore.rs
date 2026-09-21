//! Level 4: Deepcore, the mine under Cinder Plain.
//!
//! The bunker's lift goes down a long way. What the machines were talking to is at the bottom
//! of a mine, and the mine is flooding: three pumps have to be started before the lower
//! workings can be reached, and each takes standing at its console while it spins up.
//!
//! What makes it a different place: it is dark. There are no lamps down here but a few work
//! lights and what the crystal in the rock gives off, so the flashlight is how the player
//! sees, and the stalkers that live here are cloaked until they are close. It is rock, not
//! plate: rough walls, a rough floor, rubble, and pools of run-off that are not to be stood in.
//! And the way through it turns corners, which no level before it has.

use std::path::Path;

use super::{
    Air, Built, Dice, Door, Hazard, Level, Objective, Room, Side, Theme, console, doorway, room,
    sign_stem, way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{
    self, BULWARK, CRAWLER, MITE, STALKER, Scene, TURRET, emissive, glowing, kit_material, textured,
};

const WORK: V3 = [1.0, 0.75, 0.45];
const CRYSTAL: V3 = [0.35, 0.95, 0.9];
const SUMP: V3 = [0.45, 1.0, 0.25];
/// What the slag texture's glow is multiplied by to come out the sump's green: the map is orange.
const SUMP_GLOW: V3 = [0.15, 1.6, 0.7];

pub fn build(assets: &Path) -> Built {
    let mut scene = Scene::new(assets, "l04");
    let mut level = Level::new("level_04.ron", "Deepcore", "Start the pumps. Go deeper.");
    level.briefing = vec![
        "The bunker's lift goes down four hundred metres into the Deepcore workings.",
        "The lower galleries are flooded. Three pumps will clear them: hold at each console until it runs.",
        "Keep your light on. Stalkers hunt down here, and you will not see one until it is on you.",
        "The green pools are run-off from the ore. Do not stand in them.",
    ];
    level.footstep = "step_rock";
    level.console_name = "pump";
    level.console_seconds = 5.0;
    level.hazard_name = "TOXIC RUN-OFF";
    level.par_seconds = 660.0;
    level.start = [0.0, 1.0, -2.0, 0.0];

    // Rock all round, and steel the colour of rust holding it up.
    let rock = textured("rock", [0.8, 0.78, 0.75], 1.0, 0.0, "");
    let mut theme = Theme::of(
        textured("rock", [0.6, 0.57, 0.54], 1.0, 0.0, ""),
        rock.clone(),
        textured("rock", [0.5, 0.48, 0.46], 1.0, 0.0, ""),
    );
    theme.kit = kit_material([0.75, 0.58, 0.42], WORK, 2.0);
    theme.doors = kit_material([0.8, 0.62, 0.45], [1.0, 0.5, 0.1], 1.8);
    theme.lamp = 0.0;
    theme.strips = 0.0;
    theme.pipes = false;
    theme.rail = false;

    let station = Room::new([-8.0, 0.0, -18.0], [8.0, 5.0, 2.0], WORK).doorway(Side::East, -10.0);
    room(&mut scene, "Sector1", &station, &theme);
    level.sector("Lift Station", &station, [0.0, 1.0, -2.0], Objective::Clear);

    let gallery = Room::new([9.0, 0.0, -40.0], [45.0, 9.0, 0.0], CRYSTAL)
        .doorway(Side::West, -10.0)
        .doorway(Side::North, 30.0);
    room(&mut scene, "Sector2", &gallery, &theme);
    level.sector(
        "The Gallery",
        &gallery,
        [11.0, 1.0, -10.0],
        Objective::Activate(2),
    );

    let pump = Room::new([18.0, 0.0, -64.0], [42.0, 7.0, -41.0], CRYSTAL)
        .doorway(Side::South, 30.0)
        .doorway(Side::West, -54.0);
    room(&mut scene, "Sector3", &pump, &theme);
    level.sector(
        "Deep Pump",
        &pump,
        [30.0, 1.0, -43.0],
        Objective::Activate(1),
    );

    let shaft = Room::new([8.0, 0.0, -58.0], [17.0, 4.5, -50.0], WORK).doorway(Side::East, -54.0);
    way_out(&mut scene, &mut level, "Lift", &shaft, &theme);

    let subtitle = "DEEPCORE  //  LEVEL 40";
    let stem = sign_stem(assets, 4, 2, "THE GALLERY", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector1",
        Door {
            foot: [8.5, 0.0, -10.0],
            along_x: true,
            toward: -1.0,
        },
        &theme,
        Some((&stem, CRYSTAL)),
    );
    let stem = sign_stem(assets, 4, 3, "DEEP PUMP", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [30.0, 0.0, -40.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, CRYSTAL)),
    );
    let stem = sign_stem(assets, 4, 4, "LOWER LIFT", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector3",
        Door {
            foot: [17.5, 0.0, -54.0],
            along_x: true,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );

    dress(&mut scene, &mut level, &theme, &rock);
    scene::no_boss(&mut scene);

    for (x, z) in [(-4.0, -12.0), (4.0, -14.0), (0.0, -16.0), (-5.0, -6.0)] {
        level.spawn(0, CRAWLER, x, z, 0);
    }
    // The gallery is quiet until a pump is started; then what lives in it comes.
    for (x, z, wave) in [
        (38.0, -30.0, 0),
        (20.0, -34.0, 0),
        (40.0, -8.0, 1),
        (14.0, -36.0, 1),
        (42.0, -36.0, 2),
        (12.0, -4.0, 2),
        (28.0, -38.0, 2),
    ] {
        level.spawn(1, STALKER, x, z, wave);
    }
    for k in 0..6 {
        level.spawn_at(
            1,
            MITE,
            [14.0 + k as f32 * 5.0, 5.5, -20.0],
            1 + (k % 2) as u32,
        );
    }
    level.spawn(2, BULWARK, 30.0, -58.0, 0);
    level.spawn(2, TURRET, 20.0, -62.0, 0);
    level.spawn(2, TURRET, 40.0, -62.0, 0);
    for (x, z) in [(22.0, -48.0), (38.0, -48.0), (30.0, -62.0)] {
        level.spawn(2, STALKER, x, z, 1);
    }
    level.fill_pool(1);

    level.pickups = vec![
        (2, [-5.0, 0.9, -3.0]),
        (1, [5.0, 0.9, -3.0]),
        (0, [12.0, 0.9, -2.0]),
        (3, [43.0, 0.9, -2.0]),
        (1, [43.0, 0.9, -38.0]),
        (0, [11.0, 0.9, -38.0]),
        (1, [27.0, 0.9, -20.0]),
        (0, [20.0, 0.9, -43.0]),
        (1, [40.0, 0.9, -43.0]),
        (0, [40.0, 0.9, -56.0]),
    ];
    level.barrels = vec![
        [6.0, 0.6, -16.0],
        [24.0, 0.6, -12.0],
        [36.0, 0.6, -26.0],
        [24.0, 0.6, -52.0],
        [36.0, 0.6, -60.0],
    ];
    level.crates = vec![
        [-6.0, 0.4, -15.0],
        [-5.2, 0.4, -15.4],
        [16.0, 0.4, -18.0],
        [33.0, 0.4, -45.0],
    ];

    let air = Air {
        exposure: 2.0,
        ambient: [0.15, 0.17, 0.17],
        fog: Some((0.022, 0.0, 0.12, [0.3, 0.38, 0.33])),
        ..Air::indoors(5113)
    };
    Built { scene, level, air }
}

/// A work light on a stand: the only lamps the mine has.
fn work_light(scene: &mut Scene, group: &str, label: &str, foot: V3, theme: &Theme) {
    scene.piece(group, &kit::mast(3.2), foot, 0.0, &theme.kit);
    scene.light(
        label,
        [foot[0], foot[1] + 3.0, foot[2]],
        WORK,
        1700.0,
        17.0,
        false,
    );
}

/// A seam of crystal: spikes that glow, and the light they give.
fn crystal(scene: &mut Scene, group: &str, label: &str, foot: V3, seed: u32, colour: V3) {
    scene.piece(
        group,
        &kit::spikes(5, 0.35, 1.6, seed),
        foot,
        seed as f32,
        &emissive(colour, 2.4),
    );
    scene.light(
        label,
        [foot[0], foot[1] + 1.2, foot[2]],
        colour,
        260.0,
        9.0,
        false,
    );
}

fn dress(scene: &mut Scene, level: &mut Level, theme: &Theme, rock: &str) {
    let mut dice = Dice::new(4);
    work_light(scene, "Sector1", "StationLight1", [-6.0, 0.0, -4.0], theme);
    work_light(scene, "Sector1", "StationLight2", [6.0, 0.0, -15.0], theme);
    scene.piece(
        "Sector1",
        &kit::platform([5.0, 5.0]),
        [0.0, 0.3, -1.0],
        0.0,
        &theme.kit,
    );

    // The gallery: columns of rock left to hold the roof up, rubble, crystal, and the sumps.
    for (k, (x, z)) in [
        (18.0, -10.0),
        (34.0, -14.0),
        (22.0, -27.0),
        (38.0, -30.0),
        (28.0, -6.0),
    ]
    .into_iter()
    .enumerate()
    {
        let wide = dice.between(3.0, 4.6);
        scene.mass("Sector2", [x, 4.5, z], [wide, 9.0, wide], rock);
        scene.block(
            &format!("GalleryColumn{}", k + 1),
            [x, 4.5, z],
            [wide, 9.0, wide],
        );
        scene.piece(
            "Sector2",
            &kit::boulder([wide + 2.0, 2.4, wide + 2.0], 60 + k as u32),
            [x, 0.0, z],
            dice.between(0.0, 6.2),
            rock,
        );
    }
    for k in 0..16 {
        let (x, z) = (dice.between(11.0, 43.0), dice.between(-38.0, -2.0));
        let size = [
            dice.between(0.8, 2.2),
            dice.between(0.6, 1.5),
            dice.between(0.8, 2.2),
        ];
        scene.piece(
            "Sector2",
            &kit::boulder(size, 100 + k),
            [x, 0.0, z],
            dice.between(0.0, 6.2),
            rock,
        );
    }
    for k in 0..7 {
        scene.piece(
            "Sector2",
            &kit::spikes(3, 0.3, dice.between(0.8, 2.0), 140 + k),
            [dice.between(11.0, 43.0), 0.0, dice.between(-38.0, -2.0)],
            0.0,
            rock,
        );
    }
    for (k, (x, z, colour)) in [
        (12.0, -20.0, CRYSTAL),
        (43.0, -16.0, CRYSTAL),
        (26.0, -38.0, [0.7, 0.4, 1.0]),
        (40.0, -3.0, [0.7, 0.4, 1.0]),
        (16.0, -2.0, CRYSTAL),
    ]
    .into_iter()
    .enumerate()
    {
        crystal(
            scene,
            "Sector2",
            &format!("GalleryCrystal{}", k + 1),
            [x, 0.0, z],
            200 + k as u32,
            colour,
        );
    }
    for (k, (lo, hi)) in [
        ([24.0, -22.0], [31.0, -15.0]),
        ([12.0, -33.0], [18.0, -28.0]),
        ([36.0, -12.0], [42.0, -6.0]),
    ]
    .into_iter()
    .enumerate()
    {
        level.hazards.push(Hazard {
            lo: [lo[0], 0.0, lo[1]],
            hi: [hi[0], 1.2, hi[1]],
            damage: 18.0,
        });
        let centre = [(lo[0] + hi[0]) / 2.0, 0.02, (lo[1] + hi[1]) / 2.0];
        // The slag's texture in the sump's colour: run-off with a skin on it.
        scene.mass(
            "Sector2",
            centre,
            [hi[0] - lo[0], 0.04, hi[1] - lo[1]],
            &glowing("lava", [0.22, 0.4, 0.18], 1.0, SUMP_GLOW, 1.5),
        );
        scene.light(
            &format!("Sump{}", k + 1),
            [centre[0], 0.8, centre[2]],
            SUMP,
            300.0,
            8.0,
            false,
        );
    }
    work_light(scene, "Sector2", "GalleryLight1", [14.0, 0.0, -12.0], theme);
    work_light(scene, "Sector2", "GalleryLight2", [41.0, 0.0, -24.0], theme);

    // The pumps: a console each, and the pump it starts - a tank and the pipe off it.
    let pumps = [[15.0, 0.0, -25.0], [33.0, 0.0, -36.0], [30.0, 0.0, -61.0]];
    for (k, at) in pumps.into_iter().enumerate() {
        let group = if k < 2 { "Sector2" } else { "Sector3" };
        console(
            scene,
            group,
            &format!("PumpConsole{}", k + 1),
            at,
            0.0,
            &theme.kit,
        );
        scene.piece(
            group,
            &kit::tank(1.2, 3.6),
            [at[0] + 2.4, 0.0, at[2] - 0.4],
            0.0,
            &theme.kit,
        );
        scene.block(
            &format!("PumpTank{}", k + 1),
            [at[0] + 2.4, 1.8, at[2] - 0.4],
            [2.4, 3.6, 2.4],
        );
        scene.light(
            &format!("PumpLamp{}", k + 1),
            [at[0], 2.2, at[2] + 1.0],
            WORK,
            500.0,
            8.0,
            false,
        );
    }
    level.consoles = pumps.to_vec();

    // The deep pump: the water has been here. Wet rock, a catwalk over what is left of it.
    for (k, (x, z)) in [(22.0, -52.0), (38.0, -52.0)].into_iter().enumerate() {
        scene.mass("Sector3", [x, 3.5, z], [3.4, 7.0, 3.4], rock);
        scene.block(
            &format!("PumpColumn{}", k + 1),
            [x, 3.5, z],
            [3.4, 7.0, 3.4],
        );
    }
    level.hazards.push(Hazard {
        lo: [19.0, 0.0, -50.0],
        hi: [41.0, 1.0, -46.0],
        damage: 18.0,
    });
    scene.mass(
        "Sector3",
        [30.0, 0.02, -48.0],
        [22.0, 0.04, 4.0],
        &glowing("lava", [0.22, 0.4, 0.18], 1.0, SUMP_GLOW, 1.5),
    );
    scene.light("DeepSump", [30.0, 0.8, -48.0], SUMP, 500.0, 12.0, false);
    // Low enough to step up onto, and high enough that whoever is on it is out of the sump.
    scene.piece(
        "Sector3",
        &kit::platform([4.0, 5.0]),
        [30.0, 0.32, -48.0],
        0.0,
        &theme.kit,
    );
    scene.block("DeepCatwalk", [30.0, 0.17, -48.0], [4.0, 0.3, 5.0]);
    crystal(
        scene,
        "Sector3",
        "DeepCrystal1",
        [19.5, 0.0, -62.5],
        300,
        CRYSTAL,
    );
    crystal(
        scene,
        "Sector3",
        "DeepCrystal2",
        [40.5, 0.0, -42.5],
        301,
        [0.7, 0.4, 1.0],
    );
    work_light(scene, "Sector3", "DeepLight", [26.0, 0.0, -60.0], theme);
    for k in 0..8 {
        let size = [
            dice.between(0.8, 2.0),
            dice.between(0.6, 1.3),
            dice.between(0.8, 2.0),
        ];
        scene.piece(
            "Sector3",
            &kit::boulder(size, 320 + k),
            [dice.between(19.0, 41.0), 0.0, dice.between(-63.0, -52.0)],
            0.0,
            rock,
        );
    }
}
