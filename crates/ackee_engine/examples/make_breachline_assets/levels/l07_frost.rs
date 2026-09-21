//! Level 7: the Frost Shelf, at Tessaly IV's pole.
//!
//! The fleet's probes came down on the ice and never reported. Three of them hold what they
//! saw on the way in; the machines' polar relay is dug in on the far shore of a frozen lake.
//! Get the cores, get to the hut, get out.
//!
//! What makes it a different place: the ground will not hold the player. It is ice and packed
//! snow, and speed builds slowly and sheds slowly - a turn has to be started early, and
//! stopping is a decision. And nothing can be seen: a blizzard takes everything past forty
//! metres, so the lancers out on the ice are found by the violet thread of their aim coming out
//! of the white, and a probe is found by the beacon over it.

use std::path::Path;

use super::{
    Air, Built, Dice, Door, Level, Movement, Objective, Room, Sector, Side, Theme, doorway, room,
    sign_stem, way_out,
};
use crate::kit;
use crate::mesh::V3;
use crate::scene::{self, LANCER, MITE, SCOUT, STALKER, Scene, TURRET, kit_material, textured};
use crate::terrain::{Ground, fbm, smoothstep};
use crate::textures::{self, Sky};

const SHELF: f32 = 8.0;
const SIZE: f32 = 300.0;
const START: [f32; 2] = [0.0, 100.0];
const PROBES: [[f32; 2]; 3] = [[-62.0, 52.0], [58.0, -4.0], [-34.0, -62.0]];
const HUT: [f32; 2] = [20.0, -118.0];
const BEACON: V3 = [1.0, 0.55, 0.15];

/// How much of the ground at a place is the frozen lake: 1 out on it, 0 ashore.
fn lake(x: f32, z: f32) -> f32 {
    let wobble = 18.0 * (fbm(71, x * 0.012, z * 0.012, 3) - 0.5);
    smoothstep(
        64.0 + wobble,
        48.0 + wobble,
        ((x * 0.8).powi(2) + (z - 10.0).powi(2)).sqrt(),
    )
}

fn levelled(x: f32, z: f32) -> f32 {
    let near = |centre: [f32; 2], inner: f32, outer: f32| {
        smoothstep(
            outer,
            inner,
            ((x - centre[0]).powi(2) + (z - centre[1]).powi(2)).sqrt(),
        )
    };
    let mut flat = near(START, 10.0, 24.0)
        .max(near(HUT, 20.0, 34.0))
        .max(lake(x, z));
    for probe in PROBES {
        flat = flat.max(near(probe, 6.0, 16.0));
    }
    flat
}

fn height(x: f32, z: f32) -> f32 {
    let drifts = 7.0 * (fbm(72, x * 0.02, z * 0.02, 4) - 0.42)
        + 1.2 * (fbm(73, x * 0.11, z * 0.11, 2) - 0.5);
    let rim = 55.0
        * smoothstep(
            120.0,
            150.0,
            (x * x + z * z)
                .sqrt()
                .max(x.abs() * 1.05)
                .max(z.abs() * 1.05),
        );
    // The lake is a little lower than its shores, so that it reads as a lake.
    SHELF - 1.2 * lake(x, z) + (drifts.max(-2.0) + rim) * (1.0 - levelled(x, z))
}

fn slope(x: f32, z: f32) -> f32 {
    let dx = (height(x + 1.0, z) - height(x - 1.0, z)) / 2.0;
    let dz = (height(x, z + 1.0) - height(x, z - 1.0)) / 2.0;
    (dx * dx + dz * dz).sqrt().atan().to_degrees()
}

/// Snow ashore, ice on the lake, rock where it is too steep for snow to lie.
fn paint(x: f32, z: f32) -> Vec<f32> {
    let steep = smoothstep(26.0, 40.0, slope(x, z));
    let ice = lake(x, z) * (0.75 + 0.25 * fbm(74, x * 0.05, z * 0.05, 2));
    vec![(1.0 - steep - ice).max(0.0), ice, steep]
}

fn ground(x: f32, z: f32) -> V3 {
    [x, height(x, z), z]
}

pub fn build(assets: &Path) -> Built {
    // Overcast from edge to edge: no disc, only where the cloud is thinner.
    textures::write_sky(
        assets,
        "sky_frost",
        &Sky {
            zenith: [0.5, 0.58, 0.7],
            horizon: [0.86, 0.9, 0.96],
            ground: [0.7, 0.75, 0.82],
            sun: None,
            cloud: 0.85,
            cloud_colour: [0.78, 0.82, 0.88],
            seed: 8191,
        },
    );
    let mut scene = Scene::new(assets, "l07");
    let mut level = Level::new(
        "level_07.ron",
        "Frost Shelf",
        "Three probes, somewhere in the white.",
    );
    level.briefing = vec![
        "The pole. Three fleet probes came down on this shelf, and their data cores are still in them.",
        "A beacon burns over each. You will not see anything else: the blizzard takes it all at forty metres.",
        "The ground is ice. You will not stop when you want to - start your turns early.",
        "Lancers are out on the lake. The violet thread in the white is one taking aim at you.",
    ];
    level.movement = Movement::Ice;
    level.footstep = "step_snow";
    level.item_name = "data core";
    level.par_seconds = 600.0;
    level.start = [START[0], height(START[0], START[1]) + 1.0, START[1], 0.0];

    Ground {
        name: "frost",
        size: SIZE,
        height_scale: 70.0,
        layers: &[("snow", 6.0), ("ice", 8.0), ("rock", 9.0)],
        height: &height,
        paint: &paint,
    }
    .write(assets, &mut scene, 0.0);
    level.sectors.push(Sector {
        name: "Frost Shelf",
        lo: [-135.0, 0.0, -107.0],
        hi: [135.0, 60.0, 118.0],
        entry: [START[0], SHELF + 1.5, START[1]],
        objective: Objective::Collect(3),
        outdoor: true,
    });
    for (k, (centre, size)) in [
        ([0.0, 30.0, 120.0], [290.0, 60.0, 2.0]),
        ([-137.0, 30.0, 0.0], [2.0, 60.0, 250.0]),
        ([137.0, 30.0, 0.0], [2.0, 60.0, 250.0]),
    ]
    .into_iter()
    .enumerate()
    {
        scene.block(&format!("ShelfEdge{}", k + 1), centre, size);
    }

    // The relay hut: warm light in a cold place, which is the only thing that says "here".
    let mut theme = Theme::of(
        textured("deck", [0.9, 0.95, 1.0], 0.7, 1.0, ""),
        textured("spire", [0.85, 0.9, 0.95], 1.0, 1.0, ""),
        textured("ceiling", [1.0; 3], 1.0, 1.0, ""),
    );
    theme.pipes = false;
    theme.doors = kit_material([0.9, 0.95, 1.0], BEACON, 2.0);
    let floor = SHELF + 0.05;
    let warm = [1.0, 0.8, 0.55];
    let hut = Room::new(
        [HUT[0] - 8.0, floor, HUT[1] - 9.0],
        [HUT[0] + 8.0, floor + 5.0, HUT[1] + 9.0],
        warm,
    )
    .doorway(Side::South, HUT[0])
    .doorway(Side::North, HUT[0]);
    room(&mut scene, "Sector2", &hut, &theme);
    level.sector(
        "Relay Hut",
        &hut,
        [HUT[0], floor + 1.0, HUT[1] + 7.0],
        Objective::Clear,
    );
    let pad = Room::new(
        [HUT[0] - 4.0, floor, HUT[1] - 17.0],
        [HUT[0] + 4.0, floor + 4.5, HUT[1] - 10.0],
        warm,
    )
    .doorway(Side::South, HUT[0]);
    way_out(&mut scene, &mut level, "Pad", &pad, &theme);

    let subtitle = "TESSALY IV  //  POLAR RELAY";
    let stem = sign_stem(assets, 7, 2, "RELAY HUT", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [HUT[0], floor, HUT[1] + 9.25],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, warm)),
    );
    let stem = sign_stem(assets, 7, 3, "LANDING PAD", subtitle);
    doorway(
        &mut scene,
        &mut level,
        "Sector2",
        Door {
            foot: [HUT[0], floor, HUT[1] - 9.5],
            along_x: false,
            toward: 1.0,
        },
        &theme,
        Some((&stem, [0.3, 1.0, 0.5])),
    );
    // A light over the hut's door that carries further than anything else on the shelf.
    scene.piece(
        "Sector1",
        &kit::mast(12.0),
        ground(HUT[0] + 11.0, HUT[1] + 12.0),
        0.0,
        &theme.kit,
    );
    scene.light(
        "HutBeacon",
        [
            HUT[0] + 11.0,
            height(HUT[0] + 11.0, HUT[1] + 12.0) + 11.8,
            HUT[1] + 12.0,
        ],
        warm,
        9000.0,
        60.0,
        false,
    );

    // The probes, each where it ploughed in, with a beacon over it and its core beside it.
    let kit_plain = theme.kit.clone();
    level.items = PROBES
        .iter()
        .map(|p| [p[0] + 2.5, height(p[0] + 2.5, p[1]) + 1.2, p[1]])
        .collect();
    scene::items(&mut scene, &level.items, BEACON);
    for (k, probe) in PROBES.iter().enumerate() {
        scene.piece(
            "Sector1",
            &kit::probe(),
            ground(probe[0], probe[1]),
            k as f32 * 1.3,
            &kit_plain,
        );
        scene.block(
            &format!("Probe{}", k + 1),
            [probe[0], height(probe[0], probe[1]) + 0.8, probe[1]],
            [2.6, 1.6, 3.4],
        );
        scene.piece(
            "Sector1",
            &kit::mast(10.0),
            ground(probe[0] - 3.0, probe[1] + 2.0),
            0.0,
            &kit_plain,
        );
        scene.light(
            &format!("ProbeBeacon{}", k + 1),
            [
                probe[0] - 3.0,
                height(probe[0] - 3.0, probe[1] + 2.0) + 9.8,
                probe[1] + 2.0,
            ],
            BEACON,
            7000.0,
            55.0,
            false,
        );
    }

    // Ice: spikes of it heaved up along the shore, and boulders the snow has half buried.
    let ice = textured("ice", [0.9, 0.97, 1.0], 1.0, 0.0, "");
    let rock = textured("rock", [0.9, 0.92, 0.95], 1.0, 0.0, "");
    let mut dice = Dice::new(7);
    let mut placed = 0;
    while placed < 40 {
        let (x, z) = (dice.between(-120.0, 120.0), dice.between(-100.0, 110.0));
        if levelled(x, z) > 0.3 {
            continue;
        }
        placed += 1;
        let size = [
            dice.between(2.0, 5.0),
            dice.between(1.6, 3.6),
            dice.between(2.0, 5.0),
        ];
        if placed % 2 == 0 {
            scene.piece(
                "Sector1",
                &kit::spikes(5, size[0] * 0.3, size[1] * 2.0, 700 + placed),
                ground(x, z),
                dice.between(0.0, 6.2),
                &ice,
            );
        } else {
            scene.piece(
                "Sector1",
                &kit::boulder(size, 700 + placed),
                ground(x, z),
                dice.between(0.0, 6.2),
                &rock,
            );
        }
        scene.block(
            &format!("Ice{placed:02}"),
            [x, height(x, z) + size[1] * 0.3, z],
            [size[0] * 0.7, size[1] * 0.8, size[2] * 0.7],
        );
    }

    scene::no_boss(&mut scene);

    // Lancers out on the lake, where there is nothing to hide behind; scouts in the white.
    for (k, (x, z)) in [(-20.0, 30.0), (30.0, 20.0), (0.0, -20.0), (-40.0, -10.0)]
        .into_iter()
        .enumerate()
    {
        level.spawn_at(
            0,
            LANCER,
            ground(x, z),
            if k < 2 { 0 } else { k as u32 - 1 },
        );
    }
    for (k, (x, z)) in [
        (-40.0, 70.0),
        (30.0, 60.0),
        (70.0, 10.0),
        (-70.0, 20.0),
        (-20.0, -50.0),
        (40.0, -60.0),
        (0.0, -90.0),
    ]
    .into_iter()
    .enumerate()
    {
        level.spawn_at(0, SCOUT, ground(x, z), (k as u32 / 2).min(3));
    }
    for probe in PROBES.iter().skip(1) {
        for k in 0..4 {
            level.spawn_at(
                0,
                MITE,
                [
                    probe[0] - 6.0 + k as f32 * 4.0,
                    height(probe[0], probe[1]) + 2.5,
                    probe[1] - 8.0,
                ],
                1,
            );
        }
    }
    level.spawn(1, TURRET, HUT[0], HUT[1] - 7.0, 0);
    level.spawn(1, STALKER, HUT[0] - 5.0, HUT[1] - 4.0, 0);
    level.spawn(1, STALKER, HUT[0] + 5.0, HUT[1] - 4.0, 0);
    level.fill_pool(1);

    let up = |x: f32, z: f32| [x, height(x, z) + 0.9, z];
    level.pickups = vec![
        (2, up(3.0, 92.0)),
        (1, up(-3.0, 92.0)),
        (3, up(-58.0, 56.0)),
        (0, up(-66.0, 46.0)),
        (1, up(62.0, 2.0)),
        (0, up(54.0, -10.0)),
        (0, up(-30.0, -56.0)),
        (1, up(-38.0, -68.0)),
        (0, up(16.0, -104.0)),
        (1, up(24.0, -104.0)),
    ];
    level.barrels = vec![
        [-60.0, height(-60.0, 58.0) + 0.6, 58.0],
        [60.0, height(60.0, -8.0) + 0.6, -8.0],
        [HUT[0] - 6.0, floor + 0.6, HUT[1] - 6.0],
    ];
    level.crates = vec![
        [2.0, height(2.0, 96.0) + 0.4, 96.0],
        [-36.0, height(-36.0, -58.0) + 0.4, -58.0],
    ];

    let air = Air {
        exposure: 0.9,
        ambient: [0.32, 0.36, 0.42],
        fog: Some((0.045, SHELF, 0.02, [0.82, 0.88, 0.95])),
        sun: Some(([-14.0, -60.0, 0.0], [0.8, 0.88, 1.0], 1.6)),
        skybox: Some("textures/sky_frost.hdr"),
        sky_intensity: 1.0,
        // A blizzard's light comes from everywhere, and this sun is low.
        sun_shadows: false,
        ..Air::indoors(8191)
    };
    Built { scene, level, air }
}
