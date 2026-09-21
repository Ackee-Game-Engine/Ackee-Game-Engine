//! The kit: every model the levels are dressed with, each a function that hands back a mesh.
//!
//! Almost all of it is mapped onto the one kit sheet, so that a level's dressing is a material
//! or two however much of it there is. A level merges what stands still into a mesh a sector
//! ([`crate::scene::Scene::piece`]); only what the game moves - doors, crates, drums, the things
//! an objective has the player collect or destroy - is written as a model of its own.
//!
//! Sizes are in metres and a model is centred on its own origin unless it says otherwise, since
//! that is what a box collider round it wants.

use std::f32::consts::TAU;

use crate::mesh::{Axis, Mesh, V3};

pub const DOOR_WIDTH: f32 = 3.5;
pub const DOOR_HEIGHT: f32 = 3.4;
pub const DOOR_DEPTH: f32 = 0.5;

/// A blast shutter: a dark core with armoured slats bolted across both faces, a hazard sill
/// along the bottom edge that is the first thing through the gap as it lifts, a lit slot at eye
/// height, and a spine down the middle.
pub fn door() -> Mesh {
    let mut mesh = Mesh::new();
    let (w, h, d) = (DOOR_WIDTH, DOOR_HEIGHT, DOOR_DEPTH);
    mesh.kit([0.0; 3], [w, h, d * 0.6], "dark", 0.02);
    let slats = [
        (-h / 2.0 + 0.62, 0.5),
        (-h / 2.0 + 1.2, 0.5),
        (h / 2.0 - 1.18, 0.62),
        (h / 2.0 - 0.42, 0.66),
    ];
    for side in [-1.0f32, 1.0] {
        let z = side * d * 0.36;
        for (y, tall) in slats {
            for x in [-w / 4.0 - 0.04, w / 4.0 + 0.04] {
                mesh.kit([x, y, z], [w / 2.0 - 0.22, tall, d * 0.28], "panel", 0.035);
            }
        }
        mesh.kit(
            [0.0, -h / 2.0 + 0.17, z],
            [w - 0.04, 0.3, d * 0.3],
            "hazard",
            0.03,
        );
        mesh.kit(
            [0.0, 0.08, z * 1.05],
            [0.26, h - 0.5, d * 0.26],
            "dark",
            0.04,
        );
        for x in [-w / 4.0 - 0.04, w / 4.0 + 0.04] {
            mesh.kit(
                [x, -h / 2.0 + 1.63, side * d * 0.31],
                [w / 2.0 - 0.5, 0.1, 0.04],
                "light",
                0.0,
            );
            mesh.kit(
                [x, -h / 2.0 + 1.63, side * d * 0.3],
                [w / 2.0 - 0.3, 0.24, 0.05],
                "rubber",
                0.02,
            );
        }
    }
    mesh
}

/// What the shutter runs in: two jambs and a header standing proud of a bulkhead `wall` thick
/// on both sides, striped where they face the opening, with a pair of rams beside each jamb and
/// a threshold. Centred on the doorway, at deck level, facing along Z.
pub fn door_frame(wall: f32) -> Mesh {
    let mut mesh = Mesh::new();
    let (half, h) = (DOOR_WIDTH / 2.0, DOOR_HEIGHT);
    let deep = wall + 0.36;
    for side in [-1.0f32, 1.0] {
        let x = side * (half + 0.27);
        mesh.kit([x, h / 2.0 + 0.1, 0.0], [0.54, h + 0.2, deep], "dark", 0.05);
        mesh.kit(
            [side * (half + 0.015), h / 2.0, 0.0],
            [0.03, h - 0.1, deep - 0.2],
            "hazard",
            0.0,
        );
        for z in [-1.0f32, 1.0] {
            mesh.kit(
                [x, h / 2.0 + 0.1, z * (deep / 2.0 + 0.01)],
                [0.34, h - 0.3, 0.04],
                "panel",
                0.015,
            );
            let ram = [side * (half + 0.66), 0.0, z * (deep / 2.0 - 0.12)];
            mesh.tube(
                [ram[0], 0.3, ram[2]],
                (0.07, 0.07),
                h - 0.2,
                "edge",
                Axis::Y,
                12,
                Some("dark"),
            );
            mesh.cylinder(ram, 0.1, 1.5, "dark", Axis::Y, 12);
        }
    }
    mesh.kit(
        [0.0, h + 0.38, 0.0],
        [DOOR_WIDTH + 1.4, 0.56, deep],
        "dark",
        0.05,
    );
    for z in [-1.0f32, 1.0] {
        mesh.kit(
            [0.0, h + 0.38, z * (deep / 2.0 + 0.01)],
            [DOOR_WIDTH + 0.9, 0.3, 0.04],
            "hazard",
            0.01,
        );
        mesh.kit(
            [0.0, h + 0.05, z * (deep / 2.0 - 0.06)],
            [DOOR_WIDTH, 0.06, 0.05],
            "light",
            0.0,
        );
    }
    mesh.kit([0.0, 0.015, 0.0], [DOOR_WIDTH, 0.03, deep], "edge", 0.01);
    mesh
}

/// A console: a pedestal, a sloped head with a screen in it facing +Z, a keypad under the
/// screen. Stands on its origin.
pub fn console() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.04, 0.0], [0.56, 0.08, 0.46], "dark", 0.02);
    mesh.kit([0.0, 0.5, 0.04], [0.3, 0.9, 0.2], "panel", 0.03);
    mesh.kit([0.0, 1.02, 0.0], [0.6, 0.3, 0.42], "dark", 0.04);
    // The screen leans back. A quad of its own, since a box cannot lean.
    let (v0, v1) = crate::kit_sheet::strip_v("screen");
    let (x, y0, y1, z0, z1) = (0.25, 1.0, 1.2, 0.225, 0.12);
    mesh.quad(
        [[-x, y0, z0], [x, y0, z0], [x, y1, z1], [-x, y1, z1]],
        [[0.0, v1], [0.25, v1], [0.25, v0], [0.0, v0]],
        None,
    );
    mesh.kit([0.0, 0.93, 0.215], [0.4, 0.08, 0.02], "rubber", 0.005);
    mesh
}

/// A cargo crate: plate sides in a frame of angle iron. A metre, which the level scales to the
/// 0.8 its collider is (and so does the game, when a new run puts the crates back).
pub fn crate_box() -> Mesh {
    let mut mesh = Mesh::new();
    let s = 1.0;
    mesh.kit([0.0; 3], [s - 0.07; 3], "panel", 0.01);
    let rail = 0.11;
    let offset = (s - rail) / 2.0;
    for a in [-1.0f32, 1.0] {
        for b in [-1.0f32, 1.0] {
            mesh.kit(
                [a * offset, 0.0, b * offset],
                [rail, s, rail],
                "dark",
                0.015,
            );
            mesh.kit(
                [0.0, a * offset, b * offset],
                [s - rail * 2.0, rail, rail],
                "dark",
                0.015,
            );
            mesh.kit(
                [a * offset, b * offset, 0.0],
                [rail, rail, s - rail * 2.0],
                "dark",
                0.015,
            );
        }
    }
    for z in [-1.0f32, 1.0] {
        mesh.kit(
            [0.0, 0.0, z * (s / 2.0 - 0.03)],
            [0.42, 0.15, 0.02],
            "hazard",
            0.0,
        );
    }
    mesh
}

/// A fuel drum: two rolling hoops, a rim at each end, and a band that glows the colour of
/// what is in it, so that it reads as the thing to shoot from across a room.
pub fn barrel() -> Mesh {
    let mut mesh = Mesh::new();
    let (r, h) = (0.38, 1.2);
    mesh.tube(
        [0.0, -h / 2.0, 0.0],
        (r, r),
        h,
        "white",
        Axis::Y,
        24,
        Some("dark"),
    );
    for y in [-0.22, 0.22] {
        mesh.cylinder([0.0, y - 0.025, 0.0], r + 0.018, 0.05, "edge", Axis::Y, 24);
    }
    for y in [-h / 2.0, h / 2.0 - 0.05] {
        mesh.cylinder([0.0, y, 0.0], r + 0.012, 0.05, "dark", Axis::Y, 24);
    }
    mesh.tube(
        [0.0, -0.05, 0.0],
        (r + 0.006, r + 0.006),
        0.1,
        "light",
        Axis::Y,
        24,
        None,
    );
    mesh.tube(
        [0.0, h / 2.0 - 0.13, 0.0],
        (r + 0.004, r + 0.004),
        0.07,
        "hazard",
        Axis::Y,
        24,
        None,
    );
    mesh
}

pub const CONTAINER: V3 = [2.4, 2.6, 6.0];

/// A shipping container, long along Z. Two meshes, since it is two materials: the corrugated
/// skin in metres for the tiling texture - one tile is its height, so the rust is along the
/// bottom and nowhere else - and over it the frame, corner castings and door furniture.
pub fn container() -> (Mesh, Mesh) {
    let [w, h, l] = CONTAINER;
    let mut skin = Mesh::tiled(h - 0.08, [0.0, -(h - 0.08) / 2.0, 0.0]);
    skin.block([0.0; 3], [w - 0.08, h - 0.08, l - 0.08], None, 0.0, "edge");
    let mut frame = Mesh::new();
    let post = 0.14;
    for a in [-1.0f32, 1.0] {
        for b in [-1.0f32, 1.0] {
            frame.kit(
                [a * (w - post) / 2.0, 0.0, b * (l - post) / 2.0],
                [post, h, post],
                "dark",
                0.0,
            );
            frame.kit(
                [a * (w - post) / 2.0, b * (h - post) / 2.0, 0.0],
                [post, post, l - post * 2.0],
                "dark",
                0.0,
            );
            frame.kit(
                [0.0, a * (h - post) / 2.0, b * (l - post) / 2.0],
                [w - post * 2.0, post, post],
                "dark",
                0.0,
            );
            for c in [-1.0f32, 1.0] {
                frame.kit(
                    [
                        a * (w - 0.17) / 2.0,
                        c * (h - 0.17) / 2.0,
                        b * (l - 0.17) / 2.0,
                    ],
                    [0.19; 3],
                    "edge",
                    0.025,
                );
            }
        }
    }
    let z = l / 2.0;
    frame.kit(
        [0.0, 0.0, z - 0.02],
        [0.05, h - post * 2.0, 0.05],
        "rubber",
        0.0,
    );
    for x in [-0.85, -0.35, 0.35, 0.85] {
        frame.tube(
            [x, -h / 2.0 + post, z + 0.02],
            (0.025, 0.025),
            h - post * 2.0,
            "edge",
            Axis::Y,
            8,
            None,
        );
        frame.kit([x, -0.25, z + 0.03], [0.22, 0.06, 0.05], "dark", 0.0);
    }
    (skin, frame)
}

/// A column: eight-sided, on a plinth, a collar where it meets the ceiling, a lit strip up
/// each face. Centred, `height` tall.
pub fn pillar(height: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit(
        [0.0, -height / 2.0 + 0.2, 0.0],
        [1.5, 0.4, 1.5],
        "dark",
        0.06,
    );
    mesh.kit(
        [0.0, height / 2.0 - 0.2, 0.0],
        [1.5, 0.4, 1.5],
        "dark",
        0.06,
    );
    mesh.block(
        [0.0; 3],
        [1.2, height - 0.8, 1.2],
        Some("panel"),
        0.2,
        "panel",
    );
    mesh.block(
        [0.0, -height / 2.0 + 1.3, 0.0],
        [1.26, 0.22, 1.26],
        Some("hazard"),
        0.2,
        "hazard",
    );
    for (sx, sz) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
        let size = [
            if sx != 0.0 { 0.08 } else { 0.3 },
            2.2,
            if sz != 0.0 { 0.08 } else { 0.3 },
        ];
        mesh.kit(
            [sx * 0.61, 0.6 - (6.0 - height) / 2.0, sz * 0.61],
            size,
            "light",
            0.0,
        );
    }
    mesh
}

/// A barricade: a low armoured wall, thicker at the foot, striped along the top. `long` along X.
pub fn barrier(long: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, -0.45, 0.0], [long, 0.5, 0.7], "dark", 0.05);
    mesh.kit([0.0, 0.1, 0.0], [long - 0.1, 0.7, 0.46], "panel", 0.05);
    mesh.kit([0.0, 0.575, 0.0], [long, 0.25, 0.56], "hazard", 0.04);
    let posts = (long / 1.6).floor().max(1.0) as i32;
    for k in 0..posts {
        let x = (k as f32 - (posts - 1) as f32 / 2.0) * 1.6;
        mesh.kit([x, 0.05, 0.0], [0.18, 0.9, 0.62], "dark", 0.03);
    }
    mesh
}

/// Low cover, the barricade's cousin: `size` is its footprint, and it is 1.3 tall.
pub fn cover(size: [f32; 2]) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, -0.4, 0.0], [size[0], 0.5, size[1]], "dark", 0.05);
    mesh.kit(
        [0.0, 0.12, 0.0],
        [size[0] - 0.14, 0.6, size[1] - 0.14],
        "panel",
        0.05,
    );
    mesh.kit([0.0, 0.53, 0.0], [size[0], 0.24, size[1]], "hazard", 0.04);
    mesh
}

/// A trough with a lip, for the glowing bed a level puts in it.
pub fn planter() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, -0.05, 0.0], [3.0, 0.8, 1.4], "panel", 0.06);
    mesh.kit([0.0, 0.4, 0.0], [3.1, 0.1, 1.5], "dark", 0.03);
    mesh.kit([0.0, -0.41, 0.0], [3.06, 0.08, 1.46], "dark", 0.02);
    mesh
}

/// A ceiling fixture: a housing with a lip, for the glowing panel a level hangs in it.
pub fn lamp() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.06, 0.0], [2.8, 0.2, 1.4], "dark", 0.04);
    for x in [-1.32, 1.32] {
        mesh.kit([x, -0.06, 0.0], [0.12, 0.16, 1.3], "vent", 0.02);
    }
    for z in [-0.62, 0.62] {
        mesh.kit([0.0, -0.06, z], [2.5, 0.16, 0.1], "edge", 0.02);
    }
    mesh
}

/// A run of pipe, centred, with a collar every couple of metres where lengths are joined.
pub fn pipe(radius: f32, long: f32, axis: Axis) -> Mesh {
    let mut mesh = Mesh::new();
    let along = |a: f32| match axis {
        Axis::X => [a, 0.0, 0.0],
        Axis::Y => [0.0, a, 0.0],
        Axis::Z => [0.0, 0.0, a],
    };
    mesh.tube(
        along(-long / 2.0),
        (radius, radius),
        long,
        "dark",
        axis,
        12,
        None,
    );
    let count = (long / 2.5).floor().max(1.0) as i32;
    for k in 0..count {
        let at = -long / 2.0 + (k as f32 + 0.5) * long / count as f32;
        mesh.tube(
            along(at - 0.06),
            (radius * 1.35, radius * 1.35),
            0.12,
            "edge",
            axis,
            12,
            Some("dark"),
        );
    }
    mesh
}

// ----- What the new levels are dressed with ---------------------------------------------------

/// A girder: an I-beam, `long` along Z, centred. What a wreck is full of and a foundry is held
/// up by.
pub fn girder(long: f32, tall: f32) -> Mesh {
    let mut mesh = Mesh::new();
    let flange = tall * 0.7;
    mesh.kit(
        [0.0, tall / 2.0 - 0.04, 0.0],
        [flange, 0.08, long],
        "dark",
        0.01,
    );
    mesh.kit(
        [0.0, -tall / 2.0 + 0.04, 0.0],
        [flange, 0.08, long],
        "dark",
        0.01,
    );
    mesh.kit([0.0, 0.0, 0.0], [0.07, tall - 0.16, long], "edge", 0.0);
    mesh
}

/// A plate torn off something, buckled in the middle: three panels that do not quite line up.
/// Centred; roughly `size` across. Seeded, so that a wreck's debris is not one plate many times.
pub fn debris(size: f32, seed: u32) -> Mesh {
    let mut mesh = Mesh::new();
    let wobble = |k: u32| {
        ((seed.wrapping_mul(2_654_435_761).wrapping_add(k * 97) >> 8) % 1000) as f32 / 1000.0 - 0.5
    };
    for k in 0..3u32 {
        let mut part = Mesh::new();
        let strip = ["panel", "dark", "panel"][k as usize];
        part.kit(
            [0.0; 3],
            [
                size * (0.5 + wobble(k).abs()),
                0.06,
                size * (0.4 + wobble(k + 3).abs() * 0.6),
            ],
            strip,
            0.015,
        );
        let turned = part.turned(
            wobble(k + 6) * 2.0,
            wobble(k + 9) * 1.2,
            wobble(k + 12) * 1.2,
        );
        mesh.merge(
            &turned,
            [
                wobble(k + 15) * size * 0.6,
                wobble(k + 18) * size * 0.3,
                wobble(k + 21) * size * 0.6,
            ],
            0.0,
        );
    }
    mesh
}

/// A storage tank: a drum on end with bands and a domed cap, standing on its origin.
pub fn tank(radius: f32, tall: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.cylinder([0.0, 0.0, 0.0], radius + 0.12, 0.3, "dark", Axis::Y, 20);
    mesh.tube(
        [0.0, 0.3, 0.0],
        (radius, radius),
        tall - 0.9,
        "white",
        Axis::Y,
        20,
        None,
    );
    mesh.tube(
        [0.0, tall - 0.6, 0.0],
        (radius, radius * 0.45),
        0.6,
        "panel",
        Axis::Y,
        20,
        Some("dark"),
    );
    let bands = (tall / 1.4).floor().max(1.0) as i32;
    for k in 0..bands {
        let y = 0.6 + k as f32 * (tall - 1.6) / bands as f32;
        mesh.tube(
            [0.0, y, 0.0],
            (radius + 0.03, radius + 0.03),
            0.12,
            "edge",
            Axis::Y,
            20,
            None,
        );
    }
    mesh.tube(
        [0.0, tall * 0.45, 0.0],
        (radius + 0.015, radius + 0.015),
        0.1,
        "light",
        Axis::Y,
        20,
        None,
    );
    mesh
}

/// A communications dish on a mast: what Cinder Plain's objective has the player bring down.
/// Stands on its origin, about four metres tall, looking up and along -Z.
pub fn dish() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.2, 0.0], [1.8, 0.4, 1.8], "dark", 0.06);
    mesh.kit([0.0, 0.5, 0.0], [1.3, 0.2, 1.3], "hazard", 0.04);
    mesh.tube(
        [0.0, 0.6, 0.0],
        (0.22, 0.16),
        2.2,
        "panel",
        Axis::Y,
        12,
        None,
    );
    mesh.kit([0.0, 1.5, 0.35], [0.5, 0.7, 0.4], "vent", 0.04);
    // The bowl: a shallow frustum tipped back, and the feed horn on its arm.
    let mut bowl = Mesh::new();
    bowl.tube(
        [0.0, 0.0, 0.0],
        (0.35, 1.5),
        0.55,
        "white",
        Axis::Y,
        20,
        Some("dark"),
    );
    bowl.tube([0.0, 0.0, 0.0], (0.06, 0.04), 1.3, "edge", Axis::Y, 8, None);
    bowl.kit([0.0, 1.3, 0.0], [0.22, 0.22, 0.22], "light", 0.03);
    mesh.merge(&bowl.turned(0.0, -0.75, 0.0), [0.0, 2.9, 0.0], 0.0);
    mesh
}

/// Something to destroy: a core in a cage, lit so that it reads as the objective from across a
/// room. A furnace's heart, a relay, a nest's pump - the level's material says which. Stands
/// on its origin, `tall` high.
pub fn core(tall: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.15, 0.0], [1.5, 0.3, 1.5], "dark", 0.05);
    mesh.kit([0.0, tall - 0.12, 0.0], [1.3, 0.24, 1.3], "dark", 0.05);
    mesh.tube(
        [0.0, 0.3, 0.0],
        (0.42, 0.42),
        tall - 0.54,
        "light",
        Axis::Y,
        16,
        None,
    );
    for k in 0..4 {
        let angle = TAU * (k as f32 + 0.5) / 4.0;
        mesh.kit(
            [angle.cos() * 0.62, tall / 2.0, angle.sin() * 0.62],
            [0.12, tall - 0.5, 0.12],
            "edge",
            0.02,
        );
    }
    for y in [tall * 0.33, tall * 0.66] {
        mesh.tube(
            [0.0, y, 0.0],
            (0.66, 0.66),
            0.08,
            "hazard",
            Axis::Y,
            16,
            None,
        );
    }
    mesh
}

/// Something to carry off: a power cell, or a data core. A lit cylinder in end caps with a
/// handle, the size of a lunchbox. Centred.
pub fn cell() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.tube(
        [0.0, -0.22, 0.0],
        (0.14, 0.14),
        0.44,
        "light",
        Axis::Y,
        12,
        None,
    );
    for y in [-0.3, 0.22] {
        mesh.cylinder([0.0, y, 0.0], 0.18, 0.08, "dark", Axis::Y, 12);
    }
    mesh.kit([0.0, 0.36, 0.0], [0.22, 0.04, 0.05], "edge", 0.01);
    for x in [-0.1, 0.1] {
        mesh.kit([x, 0.33, 0.0], [0.03, 0.08, 0.05], "edge", 0.0);
    }
    mesh
}

/// A probe that came down hard: a body half buried, fins, a snapped mast. Lies on its origin.
pub fn probe() -> Mesh {
    let mut mesh = Mesh::new();
    let mut body = Mesh::new();
    body.tube(
        [0.0, 0.0, -1.6],
        (0.7, 0.7),
        2.6,
        "white",
        Axis::Z,
        14,
        Some("dark"),
    );
    body.tube(
        [0.0, 0.0, 1.0],
        (0.7, 0.2),
        0.9,
        "panel",
        Axis::Z,
        14,
        Some("dark"),
    );
    body.tube(
        [0.0, 0.0, -0.4],
        (0.72, 0.72),
        0.3,
        "hazard",
        Axis::Z,
        14,
        None,
    );
    for k in 0..3 {
        let angle = TAU * k as f32 / 3.0 + 0.4;
        body.kit(
            [angle.cos() * 1.0, angle.sin() * 1.0, -1.3],
            [
                0.08 + 0.6 * angle.cos().abs(),
                0.08 + 0.6 * angle.sin().abs(),
                0.9,
            ],
            "dark",
            0.02,
        );
    }
    mesh.merge(&body.turned(0.5, 0.3, 0.15), [0.0, 0.35, 0.0], 0.0);
    mesh.kit([1.4, 0.1, -0.8], [0.9, 0.05, 0.6], "panel", 0.01);
    mesh
}

/// A hydroponic rack: a frame with three trays, for the glowing beds a level puts in them.
/// Stands on its origin, `long` along X.
pub fn rack(long: f32) -> Mesh {
    let mut mesh = Mesh::new();
    for x in [-long / 2.0 + 0.06, long / 2.0 - 0.06] {
        for z in [-0.5, 0.5] {
            mesh.kit([x, 1.3, z], [0.1, 2.6, 0.1], "dark", 0.015);
        }
    }
    for y in [0.5, 1.3, 2.1] {
        mesh.kit([0.0, y, 0.0], [long, 0.16, 1.1], "white", 0.03);
        mesh.kit([0.0, y + 0.1, 0.0], [long - 0.1, 0.04, 1.0], "rubber", 0.0);
    }
    mesh.tube(
        [-long / 2.0 + 0.2, 2.5, 0.0],
        (0.04, 0.04),
        long - 0.4,
        "edge",
        Axis::X,
        8,
        None,
    );
    mesh
}

/// A crucible: a squat pot of plate with a lip and a pouring spout, for the glowing surface a
/// level puts in it. Stands on its origin.
pub fn crucible(radius: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.cylinder([0.0, 0.0, 0.0], radius * 0.7, 0.4, "dark", Axis::Y, 18);
    mesh.tube(
        [0.0, 0.4, 0.0],
        (radius * 0.75, radius),
        1.4,
        "dark",
        Axis::Y,
        18,
        None,
    );
    mesh.tube(
        [0.0, 1.8, 0.0],
        (radius + 0.08, radius + 0.08),
        0.18,
        "edge",
        Axis::Y,
        18,
        Some("dark"),
    );
    mesh.kit([radius + 0.2, 1.75, 0.0], [0.6, 0.2, 0.5], "edge", 0.04);
    mesh
}

/// A conveyor: rollers between two rails on legs, `long` along Z, standing on its origin.
pub fn conveyor(long: f32) -> Mesh {
    let mut mesh = Mesh::new();
    for x in [-0.7, 0.7] {
        mesh.kit([x, 0.85, 0.0], [0.12, 0.2, long], "hazard", 0.02);
    }
    let rollers = (long / 0.5).floor() as i32;
    for k in 0..rollers {
        let z = -long / 2.0 + 0.25 + k as f32 * 0.5;
        mesh.tube(
            [-0.64, 0.85, z],
            (0.09, 0.09),
            1.28,
            "edge",
            Axis::X,
            8,
            None,
        );
    }
    let legs = (long / 3.0).ceil() as i32 + 1;
    for k in 0..legs {
        let z = -long / 2.0 + 0.2 + k as f32 * (long - 0.4) / (legs - 1).max(1) as f32;
        for x in [-0.7, 0.7] {
            mesh.kit([x, 0.38, z], [0.1, 0.76, 0.1], "dark", 0.01);
        }
    }
    mesh
}

/// A jump pad: a ring of light in a plate, on the deck.
pub fn jump_pad() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.cylinder([0.0, 0.0, 0.0], 1.1, 0.12, "dark", Axis::Y, 24);
    mesh.tube(
        [0.0, 0.12, 0.0],
        (0.95, 0.95),
        0.04,
        "hazard",
        Axis::Y,
        24,
        Some("hazard"),
    );
    mesh.cylinder([0.0, 0.16, 0.0], 0.7, 0.03, "light", Axis::Y, 24);
    mesh
}

/// A platform: a slab with a striped edge and a rail round three sides. Centred on its top
/// surface, so that what stands on it stands at the origin's height.
pub fn platform(size: [f32; 2]) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, -0.15, 0.0], [size[0], 0.3, size[1]], "panel", 0.04);
    mesh.kit(
        [0.0, -0.34, 0.0],
        [size[0] + 0.1, 0.1, size[1] + 0.1],
        "hazard",
        0.02,
    );
    mesh
}

/// A length of perimeter fence, `long` along X: posts, rails and a striped top. Outdoors.
pub fn fence(long: f32) -> Mesh {
    let mut mesh = Mesh::new();
    let posts = (long / 3.0).ceil() as i32 + 1;
    for k in 0..posts {
        let x = -long / 2.0 + k as f32 * long / (posts - 1).max(1) as f32;
        mesh.kit([x, 1.5, 0.0], [0.18, 3.0, 0.18], "dark", 0.02);
    }
    for y in [0.4, 1.2, 2.0] {
        mesh.kit([0.0, y, 0.0], [long, 0.5, 0.05], "vent", 0.0);
    }
    mesh.kit([0.0, 2.85, 0.0], [long, 0.16, 0.12], "hazard", 0.02);
    mesh
}

/// A mast with a beacon on top: something tall to steer by across open ground.
pub fn mast(tall: f32) -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.2, 0.0], [1.0, 0.4, 1.0], "dark", 0.05);
    mesh.tube(
        [0.0, 0.4, 0.0],
        (0.14, 0.07),
        tall - 0.7,
        "panel",
        Axis::Y,
        10,
        None,
    );
    mesh.kit([0.0, tall - 0.2, 0.0], [0.3, 0.3, 0.3], "light", 0.04);
    for (k, y) in [tall * 0.35, tall * 0.6].into_iter().enumerate() {
        mesh.tube(
            [-0.6, y, 0.0],
            (0.025, 0.025),
            1.2,
            "edge",
            if k == 0 { Axis::X } else { Axis::Z },
            6,
            None,
        );
    }
    mesh
}

/// A boulder, in metres for a ground texture, sitting on its origin.
pub fn boulder(size: V3, seed: u32) -> Mesh {
    let mut mesh = Mesh::tiled(2.0, [0.0; 3]);
    mesh.rock([0.0, size[1] * 0.3, 0.0], size, seed, 0.55, true);
    mesh
}

/// A cluster of spikes - stalagmites, ice, crystal - in metres, standing on its origin.
pub fn spikes(count: u32, radius: f32, tall: f32, seed: u32) -> Mesh {
    let mut mesh = Mesh::tiled(2.0, [0.0; 3]);
    for k in 0..count {
        let spread = if k == 0 { 0.0 } else { radius * 1.6 };
        let angle = TAU * k as f32 / count.max(2) as f32 + seed as f32;
        let scale = if k == 0 {
            1.0
        } else {
            0.45 + 0.4 * ((seed + k * 13) % 7) as f32 / 7.0
        };
        mesh.spike(
            [angle.cos() * spread, -0.05, angle.sin() * spread],
            radius * scale,
            tall * scale,
            seed + k,
            6,
        );
    }
    mesh
}

// ----- The machines the new levels bring --------------------------------------------------------
//
// Bodies only: a machine's eye is an entity of its own, because the game swells it before a
// shot and a shot that lands on it counts double. All face -Z, centred on their collider.

/// A mite: a palm-sized drone, all rotor guard and sting.
pub fn mite() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0; 3], [0.34, 0.16, 0.4], "dark", 0.04);
    for x in [-0.3, 0.3] {
        mesh.tube(
            [x, 0.02, 0.0],
            (0.2, 0.2),
            0.05,
            "edge",
            Axis::Y,
            10,
            Some("dark"),
        );
    }
    mesh.tube(
        [0.0, -0.02, -0.42],
        (0.0, 0.05),
        0.22,
        "hazard",
        Axis::Z,
        6,
        None,
    );
    mesh
}

/// A lancer: a sniper on a tripod, most of it barrel.
pub fn lancer() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.2, 0.1], [0.5, 0.5, 0.8], "panel", 0.06);
    mesh.tube(
        [0.0, 0.25, -1.9],
        (0.06, 0.09),
        1.6,
        "dark",
        Axis::Z,
        10,
        Some("dark"),
    );
    mesh.tube(
        [0.0, 0.25, -1.95],
        (0.1, 0.1),
        0.2,
        "edge",
        Axis::Z,
        10,
        Some("dark"),
    );
    mesh.kit([0.0, 0.55, 0.0], [0.2, 0.2, 0.5], "vent", 0.03);
    for k in 0..3 {
        let angle = TAU * k as f32 / 3.0 + 0.5;
        let mut leg = Mesh::new();
        leg.tube(
            [0.0, -1.0, 0.0],
            (0.04, 0.05),
            1.05,
            "dark",
            Axis::Y,
            6,
            None,
        );
        mesh.merge(
            &leg.turned(0.0, 0.0, 0.45),
            [angle.cos() * 0.1, 0.0, angle.sin() * 0.1],
            angle,
        );
    }
    mesh
}

/// A bombard: a mortar on tracks, squat, with its tube at the sky.
pub fn bombard() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, -0.35, 0.0], [1.5, 0.5, 1.9], "dark", 0.08);
    for x in [-0.85, 0.85] {
        mesh.kit([x, -0.45, 0.0], [0.3, 0.6, 2.1], "rubber", 0.1);
    }
    mesh.kit([0.0, 0.1, 0.2], [1.1, 0.5, 1.1], "panel", 0.08);
    let mut tube = Mesh::new();
    tube.tube(
        [0.0, 0.0, 0.0],
        (0.28, 0.24),
        1.3,
        "dark",
        Axis::Y,
        12,
        None,
    );
    tube.tube(
        [0.0, 1.2, 0.0],
        (0.3, 0.3),
        0.14,
        "hazard",
        Axis::Y,
        12,
        None,
    );
    mesh.merge(&tube.turned(0.0, -0.45, 0.0), [0.0, 0.3, -0.1], 0.0);
    mesh
}

/// A stalker: low, long-limbed, built to arrive. Blades for forelimbs.
pub fn stalker() -> Mesh {
    let mut mesh = Mesh::new();
    mesh.kit([0.0, 0.1, 0.0], [0.5, 0.4, 1.1], "dark", 0.1);
    mesh.kit([0.0, 0.3, -0.55], [0.36, 0.3, 0.4], "panel", 0.08);
    for side in [-1.0f32, 1.0] {
        mesh.kit([side * 0.42, -0.25, 0.3], [0.1, 0.9, 0.12], "dark", 0.02);
        mesh.kit([side * 0.42, -0.2, -0.35], [0.1, 0.8, 0.12], "dark", 0.02);
        let mut blade = Mesh::new();
        blade.kit([0.0, 0.0, -0.45], [0.04, 0.16, 0.9], "edge", 0.0);
        mesh.merge(
            &blade.turned(side * 0.25, 0.3, 0.0),
            [side * 0.34, 0.15, -0.6],
            0.0,
        );
    }
    mesh
}

/// An aegis: a walker behind a slab of shield. The slab is a mesh of its own, since a shot
/// that lands on it does nothing and the game has to be able to tell.
pub fn aegis() -> (Mesh, Mesh) {
    let mut body = Mesh::new();
    body.kit([0.0, 0.15, 0.1], [0.9, 1.0, 0.7], "panel", 0.08);
    body.kit([0.0, 0.85, 0.1], [0.45, 0.4, 0.45], "dark", 0.06);
    for side in [-1.0f32, 1.0] {
        body.kit([side * 0.3, -0.75, 0.1], [0.3, 0.9, 0.4], "dark", 0.05);
        body.kit([side * 0.6, 0.2, -0.2], [0.24, 0.3, 0.8], "dark", 0.04);
    }
    let mut shield = Mesh::new();
    shield.kit([0.0, 0.05, -0.75], [1.7, 2.0, 0.1], "dark", 0.06);
    shield.kit([0.0, 0.05, -0.81], [1.4, 1.7, 0.03], "hazard", 0.02);
    shield.kit([0.0, 0.75, -0.83], [0.5, 0.08, 0.02], "light", 0.0);
    (body, shield)
}
