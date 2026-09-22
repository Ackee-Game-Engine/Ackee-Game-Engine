//! A level's scene file, written as RON: what a level is built into before it is a file.
//!
//! Everything that moves in a level is in its scene from the start, named and parked below the
//! deck: the game places machines, bolts, tracers and effects by name and never spawns
//! anything, so a save is just where things are plus a few dozen globals. This module writes
//! the parts every level has - the player, the machines' pools, the effects - and gives a level
//! the verbs it is built with: a slab, a piece of the kit, a light, a door.
//!
//! What stands still and shares a material is merged, a group at a time ([`Scene::piece`],
//! [`Scene::trim`], [`Scene::glow`]). A rib, a beam and a skirting drawn one at a time cost far
//! more than their triangles do - three hundred of them were a third of a frame - and nothing in
//! the game ever asks for one of them by name.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::kit;
use crate::mesh::{Mesh, V3};

pub const PARK_Y: f32 = -50.0;

/// Machine kinds, as the game numbers them.
pub const SCOUT: usize = 0;
pub const TURRET: usize = 1;
pub const CRAWLER: usize = 2;
pub const BULWARK: usize = 3;
pub const MITE: usize = 4;
pub const LANCER: usize = 5;
pub const BOMBARD: usize = 6;
pub const STALKER: usize = 7;
pub const AEGIS: usize = 8;
pub const KINDS: usize = 9;
pub const KIND_NAMES: [&str; KINDS] = [
    "Scout", "Turret", "Crawler", "Bulwark", "Mite", "Lancer", "Bombard", "Stalker", "Aegis",
];
/// The glowing part of each kind: its name after the machine's, and where it is in the machine.
/// A turret's is in its head, which sits [`HEAD_HEIGHT`] up and is the part that turns.
pub const EYE_NAMES: [&str; KINDS] = [
    "Eye", "Eye", "Charge", "Visor", "Eye", "Eye", "Eye", "Eye", "Eye",
];
pub const EYES: [V3; KINDS] = [
    [0.0, 0.0, -0.4],
    [0.0, 0.17, -0.34],
    [0.0, 0.18, 0.05],
    [0.0, 1.17, -0.24],
    [0.0, 0.0, -0.22],
    [0.0, 0.55, -0.3],
    [0.0, 0.42, -0.38],
    [0.0, 0.34, -0.78],
    [0.0, 0.88, -0.14],
];
pub const HEAD_HEIGHT: f32 = 0.3;

pub const BOLTS: usize = 56;
pub const TRACERS: usize = 8;
pub const SPARKS: usize = 8;
pub const BOOMS: usize = 5;
pub const BOOM_LIGHTS: usize = 3;
pub const DROPS: usize = 6;
/// Shells a bombard has in the air at once, across all of them, and the rings that warn of them.
pub const SHELLS: usize = 8;

// ----- Numbers and materials ------------------------------------------------------------------

pub fn num(value: f32) -> String {
    let value = if value == 0.0 { 0.0 } else { value };
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0');
    if text.ends_with('.') {
        format!("{text}0")
    } else {
        text.to_owned()
    }
}

pub fn vec(values: &[f32]) -> String {
    let parts: Vec<String> = values.iter().map(|v| num(*v)).collect();
    format!("({})", parts.join(", "))
}

/// A material that is mostly light.
pub fn emissive(colour: V3, strength: f32) -> String {
    format!(
        "(base_color: {}, roughness: 0.6, emissive: {})",
        vec(&[colour[0], colour[1], colour[2], 1.0]),
        vec(&colour.map(|c| c * strength))
    )
}

/// A material from one of the texture sets. The maps carry the roughness and the metal, and
/// the two numbers only scale them.
pub fn textured(set: &str, base: V3, roughness: f32, metallic: f32, extra: &str) -> String {
    format!(
        "(base_color: {}, roughness: {}, metallic: {}, texture: Some(\"textures/{set}_color.png\"), \
         normal_map: Some(\"textures/{set}_normal.png\"), metallic_roughness_map: Some(\"textures/{set}_orm.png\"), \
         occlusion_map: Some(\"textures/{set}_orm.png\"){extra})",
        vec(&[base[0], base[1], base[2], 1.0]),
        num(roughness),
        num(metallic),
    )
}

/// A texture set whose `_emissive` map glows in `glow`.
pub fn glowing(set: &str, base: V3, roughness: f32, glow: V3, strength: f32) -> String {
    glowing_extra(set, base, roughness, glow, strength, "")
}

/// The same with something more said about the material: [`PAINTED`], for the sets that stand
/// out in the weather.
pub fn glowing_extra(
    set: &str,
    base: V3,
    roughness: f32,
    glow: V3,
    strength: f32,
    extra: &str,
) -> String {
    let more = format!(
        ", emissive: {}, emissive_map: Some(\"textures/{set}_emissive.png\"){extra}",
        vec(&glow.map(|c| c * strength))
    );
    textured(set, base, roughness, 1.0, &more)
}

/// Painted metal, for the levels whose weather moves: hull plate, deck plate and the kit out
/// on a planet's surface. Water has nowhere to soak into paint, so a shower makes it glossy
/// without making it dark, where the engine's default of half is stone, soil and cloth.
pub const PAINTED: &str = ", porosity: 0.15";

/// The kit sheet, with what glows on it - light strips, screens - in a colour of its own.
pub fn kit_material(base: V3, glow: V3, strength: f32) -> String {
    glowing("kit", base, 1.0, glow, strength)
}

/// The kit sheet as [`PAINTED`] metal: the same sheet, out where the rain and the snow reach.
pub fn kit_painted(base: V3, glow: V3, strength: f32) -> String {
    glowing_extra("kit", base, 1.0, glow, strength, PAINTED)
}

pub fn kit_plain() -> String {
    kit_material([1.0; 3], [0.5, 0.9, 1.0], 2.0)
}

/// [`kit_plain`] out of doors.
pub fn kit_plain_painted() -> String {
    kit_painted([1.0; 3], [0.5, 0.9, 1.0], 2.0)
}

// ----- RON ------------------------------------------------------------------------------------

pub fn entity(parts: &[String], indent: usize) -> String {
    let pad = "    ".repeat(indent);
    let mut text = format!("{pad}(\n");
    for part in parts {
        let _ = writeln!(text, "{pad}    {part},");
    }
    let _ = writeln!(text, "{pad}),");
    text
}

pub fn children(items: &[String], indent: usize) -> String {
    let pad = "    ".repeat(indent);
    format!("children: [\n{}{pad}]", items.concat())
}

fn name(text: &str) -> String {
    format!("name: Some(\"{text}\")")
}

fn at(position: V3) -> String {
    format!("transform: (translation: {})", vec(&position))
}

/// A child with a mesh: `mesh` is RON for the mesh (`Cube`, `Sphere`, `Gltf("...")`).
pub fn mesh_child(
    label: &str,
    mesh: &str,
    material: &str,
    position: V3,
    scale: V3,
    indent: usize,
) -> String {
    entity(
        &[
            name(label),
            format!("mesh: Some({mesh})"),
            format!("material: Some({material})"),
            format!(
                "transform: (translation: {}, scale: {})",
                vec(&position),
                vec(&scale)
            ),
        ],
        indent,
    )
}

fn light_child(
    label: &str,
    position: V3,
    colour: V3,
    intensity: f32,
    range: f32,
    indent: usize,
) -> String {
    entity(
        &[
            name(label),
            at(position),
            format!(
                "point_light: Some((color: {}, intensity: {}, range: {}))",
                vec(&colour),
                num(intensity),
                num(range)
            ),
        ],
        indent,
    )
}

// ----- The scene ------------------------------------------------------------------------------

pub struct Scene {
    assets: PathBuf,
    /// What this level's own models are called after: `l03`.
    tag: String,
    lines: Vec<String>,
    /// `(group, material)` to the mesh it has become so far, in the order they were first used,
    /// so that a rerun writes the same files.
    batches: Vec<((String, String), Mesh)>,
    /// Models this run has written, so that the ones it has not can be cleared out.
    pub written: BTreeSet<String>,
    /// Every fixed box that can be walked into, as its centre and size: what a level is
    /// checked against, so that nothing is stood inside one.
    solids: Vec<(V3, V3)>,
}

impl Scene {
    pub fn new(assets: &Path, tag: &str) -> Self {
        Self {
            assets: assets.to_owned(),
            tag: tag.to_owned(),
            lines: Vec::new(),
            batches: Vec::new(),
            written: BTreeSet::new(),
            solids: Vec::new(),
        }
    }

    /// Whether a point is inside something solid, or within `margin` of its sides.
    pub fn solid_at(&self, point: V3, margin: f32) -> bool {
        self.solids.iter().any(|(centre, size)| {
            (0..3).all(|axis| {
                let reach = size[axis] / 2.0 + if axis == 1 { 0.0 } else { margin };
                (point[axis] - centre[axis]).abs() < reach
            })
        })
    }

    pub fn add(&mut self, text: String) {
        self.lines.push(text);
    }

    /// Writes a mesh as a model and hands back the path a scene names it by.
    pub fn model(&mut self, stem: &str, mesh: &Mesh) -> String {
        let file = format!("{stem}.glb");
        if self.written.insert(file.clone()) {
            mesh.write(&self.assets.join("models").join(&file), stem);
        }
        format!("models/{file}")
    }

    fn collider(size: V3, layer: Option<&str>) -> [String; 2] {
        let layer = layer.map_or(String::new(), |l| format!(", layer: \"{l}\""));
        [
            "rigid_body: Some((kind: Fixed))".into(),
            format!(
                "collider: Some((shape: Cuboid(half_extents: {}){layer}))",
                vec(&size.map(|s| s / 2.0))
            ),
        ]
    }

    /// Something to walk into, and nothing to see: the collider of a thing a batch draws.
    pub fn block(&mut self, label: &str, centre: V3, size: V3) {
        self.solids.push((centre, size));
        let mut parts = vec![name(label), at(centre)];
        parts.extend(Self::collider(size, None));
        self.add(entity(&parts, 2));
    }

    /// A box with a tiling texture on it, its UVs in metres from its foot, and a fixed collider
    /// the same size. A level's structure: decks, walls, ceilings, bulkheads. The same size
    /// twice is the same model, whichever level asks.
    pub fn slab(&mut self, label: &str, centre: V3, size: V3, material: &str, collide: bool) {
        let stem = format!(
            "slab_{}",
            size.map(|v| format!("{}", (v * 100.0).round() as i32))
                .join("x")
        );
        let mut mesh = Mesh::tiled(2.0, [0.0, -size[1] / 2.0, 0.0]);
        mesh.block([0.0; 3], size, None, 0.0, "edge");
        let path = self.model(&stem, &mesh);
        let mut parts = vec![
            name(label),
            format!("mesh: Some(Gltf(\"{path}\"))"),
            format!("material: Some({material})"),
            at(centre),
        ];
        if collide {
            self.solids.push((centre, size));
            parts.extend(Self::collider(size, None));
        }
        self.add(entity(&parts, 2));
    }

    fn batch(&mut self, group: &str, material: &str) -> &mut Mesh {
        let key = (group.to_owned(), material.to_owned());
        let index = match self.batches.iter().position(|(k, _)| *k == key) {
            Some(index) => index,
            None => {
                self.batches.push((key, Mesh::new()));
                self.batches.len() - 1
            }
        };
        &mut self.batches[index].1
    }

    /// A chamfered box off the kit sheet, merged into its group: a beam, a rib, a housing.
    pub fn trim(
        &mut self,
        group: &str,
        centre: V3,
        size: V3,
        strip: &str,
        material: &str,
        bevel: f32,
    ) {
        self.batch(group, material).kit(centre, size, strip, bevel);
    }

    /// The same, and something to walk into.
    #[allow(clippy::too_many_arguments)]
    pub fn trim_solid(
        &mut self,
        group: &str,
        label: &str,
        centre: V3,
        size: V3,
        strip: &str,
        material: &str,
        bevel: f32,
    ) {
        self.trim(group, centre, size, strip, material, bevel);
        self.block(label, centre, size);
    }

    /// A box in metres merged into its group, for a tiling material: rock, a catwalk's grating.
    pub fn mass(&mut self, group: &str, centre: V3, size: V3, material: &str) {
        let mut mesh = Mesh::tiled(2.0, [0.0; 3]);
        mesh.block(centre, size, None, 0.0, "edge");
        self.batch(group, material).merge(&mesh, [0.0; 3], 0.0);
    }

    /// One of the kit's meshes, merged into its group where it stands, turned by `yaw` radians.
    pub fn piece(&mut self, group: &str, mesh: &Mesh, position: V3, yaw: f32, material: &str) {
        self.batch(group, material).merge(mesh, position, yaw);
    }

    /// A box that is nothing but light: a panel, a strip, a planter's bed.
    pub fn glow(&mut self, group: &str, centre: V3, size: V3, colour: V3, strength: f32) {
        let material = emissive(colour, strength);
        let mut mesh = Mesh::new();
        mesh.block(centre, size, None, 0.0, "edge");
        self.batch(group, &material).merge(&mesh, [0.0; 3], 0.0);
    }

    pub fn light(
        &mut self,
        label: &str,
        position: V3,
        colour: V3,
        intensity: f32,
        range: f32,
        shadows: bool,
    ) {
        let shadow = if shadows { ", shadows: true" } else { "" };
        self.add(entity(
            &[
                name(label),
                at(position),
                format!(
                    "point_light: Some((color: {}, intensity: {}, range: {}{shadow}))",
                    vec(&colour),
                    num(intensity),
                    num(range)
                ),
            ],
            2,
        ));
    }

    /// A decal projects along its own -Z: a `rotation` of (-90, yaw, 0) looks down at a deck.
    #[allow(clippy::too_many_arguments)]
    pub fn decal(
        &mut self,
        label: &str,
        position: V3,
        size: V3,
        image: &str,
        rotation: V3,
        colour: [f32; 4],
        roughness: f32,
        colour_blend: f32,
    ) {
        self.add(entity(
            &[
                name(label),
                format!("transform: (translation: {}, rotation: {}, scale: {})", vec(&position), vec(&rotation), vec(&size)),
                format!(
                    "decal: Some((image: Some(\"decals/{image}.png\"), base_color: {}, roughness: {}, color_blend: {}, surface_blend: 1.0, edge_fade: 0.04))",
                    vec(&colour),
                    num(roughness),
                    num(colour_blend)
                ),
            ],
            2,
        ));
    }

    /// A backlit plate, 2.4 by 0.6 metres, showing `textures/<stem>.png` and lit in `tint`.
    /// It faces +Z unless turned.
    pub fn sign(&mut self, label: &str, stem: &str, position: V3, tint: V3, yaw_degrees: f32) {
        let size = [2.4, 0.6, 0.05];
        let mut mesh = Mesh::new();
        mesh.kit(
            [0.0, 0.0, -0.005],
            [size[0], size[1], size[2] - 0.01],
            "dark",
            0.0,
        );
        let (hx, hy, hz) = (size[0] / 2.0, size[1] / 2.0, size[2] / 2.0);
        mesh.quad(
            [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
            [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            None,
        );
        let path = self.model("plate_sign", &mesh);
        let material = format!(
            "(base_color: (1.0, 1.0, 1.0, 1.0), roughness: 0.45, metallic: 0.0, texture: Some(\"textures/{stem}.png\"), emissive: {}, emissive_map: Some(\"textures/{stem}.png\"))",
            vec(&tint.map(|c| c * 1.6))
        );
        self.add(entity(
            &[
                name(label),
                format!("mesh: Some(Gltf(\"{path}\"))"),
                format!("material: Some({material})"),
                format!(
                    "transform: (translation: {}, rotation: {})",
                    vec(&position),
                    vec(&[0.0, yaw_degrees, 0.0])
                ),
            ],
            2,
        ));
    }

    /// Writes each batch as a model and puts it in the scene where it was built: at the origin.
    pub fn flush(&mut self) {
        let batches = std::mem::take(&mut self.batches);
        let mut counts: Vec<(String, u32)> = Vec::new();
        for ((group, material), mesh) in batches {
            let count = match counts.iter_mut().find(|(g, _)| *g == group) {
                Some((_, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    counts.push((group.clone(), 1));
                    1
                }
            };
            let label = format!("{group}Dressing{count}");
            let path = self.model(&format!("{}_{label}", self.tag), &mesh);
            self.add(entity(
                &[
                    name(&label),
                    format!("mesh: Some(Gltf(\"{path}\"))"),
                    format!("material: Some({material})"),
                ],
                2,
            ));
        }
    }

    /// Writes the scene file: its globals, its environment, and everything added so far. It can
    /// be written more than once, since a level's dev scene is the same level with one global
    /// different.
    pub fn save(&mut self, file: &str, globals: &str, environment: &str) {
        self.flush();
        let text = format!(
            "// Breachline. Generated by `cargo run -p ackee_engine --example make_breachline_assets` -
// change that, not this.
(
    globals: {{ {globals} }},
    environment: (
{environment}    ),
    entities: [
{}    ],
)
",
            self.lines.concat()
        );
        std::fs::write(self.assets.join(file), text).expect("the scene can be written");
    }
}

// ----- What every level has ---------------------------------------------------------------------

const GUNMETAL: &str = "(base_color: (0.2, 0.21, 0.24, 1.0), roughness: 0.6, metallic: 0.5)";
const DARK: &str = "(base_color: (0.07, 0.07, 0.08, 1.0), roughness: 0.55, metallic: 0.85)";
const PLATE: &str = "(base_color: (0.2, 0.21, 0.24, 1.0), roughness: 0.3, metallic: 0.9)";

/// The player: a capsule, a camera, a flashlight, a muzzle flash and the three guns.
/// `snap` is how far the controller reaches down for the deck: nothing, where there is no down.
pub fn player(scene: &mut Scene, start: V3, snap: f32) {
    let part = |label: &str, material: &str, position: V3, scale: V3| {
        mesh_child(label, "Cube", material, position, scale, 6)
    };
    let gun = |label: &str, parts: &[String]| {
        entity(
            &[name(label), at([0.0, -100.0, 0.0]), children(parts, 6)],
            5,
        )
    };
    let (cyan, amber, violet) = ([0.2, 0.9, 1.0], [1.0, 0.6, 0.1], [0.8, 0.3, 1.0]);
    let guns = [
        gun(
            "GunCarbine",
            &[
                part("CarbineBody", GUNMETAL, [0.0, 0.0, 0.0], [0.045, 0.07, 0.4]),
                part(
                    "CarbineBarrel",
                    DARK,
                    [0.0, 0.015, -0.3],
                    [0.03, 0.03, 0.22],
                ),
                part(
                    "CarbineCell",
                    &emissive(cyan, 1.4),
                    [0.0, 0.038, 0.02],
                    [0.02, 0.008, 0.18],
                ),
                part("CarbineGrip", DARK, [0.0, -0.08, 0.1], [0.045, 0.1, 0.06]),
            ],
        ),
        gun(
            "GunScatter",
            &[
                part(
                    "ScatterBody",
                    GUNMETAL,
                    [0.0, 0.0, 0.0],
                    [0.075, 0.08, 0.36],
                ),
                part(
                    "ScatterBarrelL",
                    DARK,
                    [-0.022, 0.01, -0.28],
                    [0.04, 0.04, 0.24],
                ),
                part(
                    "ScatterBarrelR",
                    DARK,
                    [0.022, 0.01, -0.28],
                    [0.04, 0.04, 0.24],
                ),
                part(
                    "ScatterCell",
                    &emissive(amber, 1.4),
                    [0.0, 0.043, 0.04],
                    [0.03, 0.008, 0.14],
                ),
                part("ScatterGrip", DARK, [0.0, -0.085, 0.1], [0.05, 0.1, 0.06]),
            ],
        ),
        gun(
            "GunLance",
            &[
                part("LanceBody", GUNMETAL, [0.0, 0.0, 0.0], [0.05, 0.065, 0.5]),
                part(
                    "LanceRailTop",
                    DARK,
                    [0.0, 0.04, -0.42],
                    [0.018, 0.018, 0.5],
                ),
                part(
                    "LanceRailLow",
                    DARK,
                    [0.0, -0.02, -0.42],
                    [0.018, 0.018, 0.5],
                ),
                part(
                    "LanceCell",
                    &emissive(violet, 2.0),
                    [0.0, 0.01, -0.42],
                    [0.008, 0.02, 0.46],
                ),
                part("LanceGrip", DARK, [0.0, -0.08, 0.14], [0.045, 0.1, 0.06]),
            ],
        ),
    ];
    let mut rig = vec![
        entity(&[
            name("Flashlight"),
            at([-0.22, -0.05, -0.3]),
            "spot_light: Some((color: (0.9, 0.95, 1.0), intensity: 3600.0, range: 34.0, inner_angle: 14.0, outer_angle: 28.0, shadows: true))".into(),
        ], 5),
        entity(&[
            name("MuzzleFlash"),
            at([0.0, -100.0, 0.0]),
            "point_light: Some((color: (0.5, 0.85, 1.0), intensity: 1400.0, range: 11.0))".into(),
        ], 5),
    ];
    rig.extend(guns);
    let camera = entity(&[
        name("Camera"),
        at([0.0, 0.7, 0.0]),
        "camera: Some((fov_degrees: 78.0, near: 0.05, clear_color: (0.004, 0.005, 0.008, 1.0)))".into(),
        children(&rig, 4),
    ], 4);
    scene.add(entity(&[
        name("Player"),
        at(start),
        "collider: Some((shape: Capsule(half_height: 0.5, radius: 0.4), layer: \"player\"))".into(),
        format!("character_controller: Some((step_height: 0.35, max_slope_degrees: 50.0, snap_to_ground: {}))", num(snap)),
        "components: [(type: \"Game\")]".into(),
        children(&[camera], 3),
    ], 2));
}

fn machine_root(label: &str, shape: &str, parts: &[String]) -> String {
    entity(
        &[
            name(label),
            at([0.0, PARK_Y, 0.0]),
            "rigid_body: Some((kind: Kinematic))".into(),
            format!("collider: Some((shape: {shape}, layer: \"enemy\"))"),
            children(parts, 3),
        ],
        2,
    )
}

/// The machines a level can field: `pool[kind]` of each, parked until the game wants them.
pub fn machines(scene: &mut Scene, pool: [usize; KINDS]) {
    let (red, orange, yellow, violet) = (
        [1.0, 0.12, 0.08],
        [1.0, 0.45, 0.08],
        [1.0, 0.8, 0.1],
        [0.75, 0.3, 1.0],
    );
    let eye = |label: &str, kind: usize, mesh: &str, colour: V3, scale: V3| {
        mesh_child(
            &format!("{label}{}", EYE_NAMES[kind]),
            mesh,
            &emissive(colour, 6.0),
            EYES[kind],
            scale,
            4,
        )
    };
    let kit = kit_material([0.75, 0.78, 0.85], red, 2.5);
    for i in 0..pool[SCOUT] {
        let n = format!("Scout{:02}", i + 1);
        scene.add(machine_root(
            &n,
            "Ball(radius: 0.55)",
            &[
                mesh_child(
                    &format!("{n}Hull"),
                    "Sphere",
                    PLATE,
                    [0.0; 3],
                    [1.0, 0.8, 1.0],
                    4,
                ),
                eye(&n, SCOUT, "Sphere", red, [0.34; 3]),
                mesh_child(
                    &format!("{n}Wing"),
                    "Cube",
                    DARK,
                    [0.0, 0.0, 0.05],
                    [1.7, 0.05, 0.4],
                    4,
                ),
                mesh_child(
                    &format!("{n}Fin"),
                    "Cube",
                    DARK,
                    [0.0, 0.3, 0.25],
                    [0.05, 0.5, 0.4],
                    4,
                ),
                light_child(
                    &format!("{n}Light"),
                    [0.0, 0.0, -0.7],
                    [1.0, 0.2, 0.12],
                    45.0,
                    4.0,
                    4,
                ),
            ],
        ));
    }
    for i in 0..pool[TURRET] {
        let n = format!("Turret{:02}", i + 1);
        let head = entity(
            &[
                name(&format!("{n}Head")),
                at([0.0, HEAD_HEIGHT, 0.0]),
                children(
                    &[
                        entity(
                            &[
                                name(&format!("{n}Dome")),
                                "mesh: Some(Sphere)".into(),
                                format!("material: Some({PLATE})"),
                                "transform: (scale: (0.85, 0.7, 0.85))".into(),
                            ],
                            5,
                        ),
                        mesh_child(
                            &format!("{n}Barrel"),
                            "Cube",
                            DARK,
                            [0.0, 0.0, -0.62],
                            [0.16, 0.16, 0.8],
                            5,
                        ),
                        mesh_child(
                            &format!("{n}Eye"),
                            "Cube",
                            &emissive(orange, 6.0),
                            EYES[TURRET],
                            [0.3, 0.07, 0.12],
                            5,
                        ),
                    ],
                    4,
                ),
            ],
            4,
        );
        scene.add(machine_root(
            &n,
            "Capsule(half_height: 0.5, radius: 0.5)",
            &[
                mesh_child(
                    &format!("{n}Base"),
                    "Cube",
                    DARK,
                    [0.0, -0.55, 0.0],
                    [1.0, 0.9, 1.0],
                    4,
                ),
                mesh_child(
                    &format!("{n}Collar"),
                    "Cube",
                    &emissive(orange, 1.5),
                    [0.0, -0.08, 0.0],
                    [0.7, 0.06, 0.7],
                    4,
                ),
                head,
            ],
        ));
    }
    for i in 0..pool[CRAWLER] {
        let n = format!("Crawler{:02}", i + 1);
        scene.add(machine_root(
            &n,
            "Ball(radius: 0.45)",
            &[
                mesh_child(
                    &format!("{n}Body"),
                    "Cube",
                    PLATE,
                    [0.0, -0.1, 0.0],
                    [0.95, 0.4, 1.15],
                    4,
                ),
                eye(&n, CRAWLER, "Sphere", yellow, [0.5; 3]),
                mesh_child(
                    &format!("{n}LegsFront"),
                    "Cube",
                    DARK,
                    [0.0, -0.3, -0.35],
                    [1.3, 0.12, 0.14],
                    4,
                ),
                mesh_child(
                    &format!("{n}LegsBack"),
                    "Cube",
                    DARK,
                    [0.0, -0.3, 0.35],
                    [1.3, 0.12, 0.14],
                    4,
                ),
                light_child(
                    &format!("{n}Light"),
                    [0.0, 0.5, 0.0],
                    [1.0, 0.7, 0.1],
                    70.0,
                    4.5,
                    4,
                ),
            ],
        ));
    }
    for i in 0..pool[BULWARK] {
        let n = format!("Bulwark{:02}", i + 1);
        scene.add(machine_root(
            &n,
            "Capsule(half_height: 0.7, radius: 0.7)",
            &[
                mesh_child(
                    &format!("{n}Torso"),
                    "Cube",
                    PLATE,
                    [0.0, 0.25, 0.0],
                    [1.35, 1.3, 0.9],
                    4,
                ),
                mesh_child(
                    &format!("{n}Head"),
                    "Sphere",
                    DARK,
                    [0.0, 1.15, 0.0],
                    [0.55, 0.5, 0.55],
                    4,
                ),
                eye(&n, BULWARK, "Cube", red, [0.36, 0.08, 0.1]),
                mesh_child(
                    &format!("{n}ArmL"),
                    "Cube",
                    DARK,
                    [-0.95, 0.3, -0.15],
                    [0.4, 0.45, 1.1],
                    4,
                ),
                mesh_child(
                    &format!("{n}ArmR"),
                    "Cube",
                    DARK,
                    [0.95, 0.3, -0.15],
                    [0.4, 0.45, 1.1],
                    4,
                ),
                mesh_child(
                    &format!("{n}LegL"),
                    "Cube",
                    DARK,
                    [-0.4, -0.9, 0.0],
                    [0.45, 1.0, 0.55],
                    4,
                ),
                mesh_child(
                    &format!("{n}LegR"),
                    "Cube",
                    DARK,
                    [0.4, -0.9, 0.0],
                    [0.45, 1.0, 0.55],
                    4,
                ),
                mesh_child(
                    &format!("{n}Reactor"),
                    "Cube",
                    &emissive(orange, 4.0),
                    [0.0, 0.3, 0.46],
                    [0.5, 0.5, 0.06],
                    4,
                ),
            ],
        ));
    }
    // The machines the later levels bring are kit models: a body, and an eye of its own.
    let body = |scene: &mut Scene, stem: &str, mesh: &Mesh| {
        format!("Gltf(\"{}\")", scene.model(stem, mesh))
    };
    if pool[MITE] > 0 {
        let model = body(scene, "machine_mite", &kit::mite());
        for i in 0..pool[MITE] {
            let n = format!("Mite{:02}", i + 1);
            scene.add(machine_root(
                &n,
                "Ball(radius: 0.32)",
                &[
                    mesh_child(&format!("{n}Body"), &model, &kit, [0.0; 3], [1.0; 3], 4),
                    eye(&n, MITE, "Sphere", yellow, [0.16; 3]),
                ],
            ));
        }
    }
    if pool[LANCER] > 0 {
        let model = body(scene, "machine_lancer", &kit::lancer());
        for i in 0..pool[LANCER] {
            let n = format!("Lancer{:02}", i + 1);
            scene.add(machine_root(
                &n,
                "Capsule(half_height: 0.45, radius: 0.45)",
                &[
                    mesh_child(&format!("{n}Body"), &model, &kit, [0.0; 3], [1.0; 3], 4),
                    eye(&n, LANCER, "Sphere", violet, [0.22; 3]),
                    // The sight: a thread of light along the barrel's line, which the game stretches
                    // to whatever it is aimed at while it charges. The warning, and a fair one.
                    mesh_child(
                        &format!("{n}Sight"),
                        "Cube",
                        &emissive(violet, 8.0),
                        [0.0, PARK_Y, 0.0],
                        [0.02, 0.02, 1.0],
                        4,
                    ),
                ],
            ));
        }
    }
    if pool[BOMBARD] > 0 {
        let model = body(scene, "machine_bombard", &kit::bombard());
        for i in 0..pool[BOMBARD] {
            let n = format!("Bombard{:02}", i + 1);
            scene.add(machine_root(
                &n,
                "Cuboid(half_extents: (0.95, 0.7, 1.05))",
                &[
                    mesh_child(&format!("{n}Body"), &model, &kit, [0.0; 3], [1.0; 3], 4),
                    eye(&n, BOMBARD, "Cube", orange, [0.5, 0.12, 0.1]),
                ],
            ));
        }
    }
    if pool[STALKER] > 0 {
        let model = body(scene, "machine_stalker", &kit::stalker());
        for i in 0..pool[STALKER] {
            let n = format!("Stalker{:02}", i + 1);
            scene.add(machine_root(
                &n,
                "Capsule(half_height: 0.3, radius: 0.5)",
                &[
                    mesh_child(&format!("{n}Body"), &model, &kit, [0.0; 3], [1.0; 3], 4),
                    eye(&n, STALKER, "Cube", red, [0.3, 0.06, 0.08]),
                ],
            ));
        }
    }
    if pool[AEGIS] > 0 {
        let (walker, slab) = kit::aegis();
        let (model, shield) = (
            body(scene, "machine_aegis", &walker),
            body(scene, "machine_aegis_shield", &slab),
        );
        for i in 0..pool[AEGIS] {
            let n = format!("Aegis{:02}", i + 1);
            scene.add(machine_root(
                &n,
                "Capsule(half_height: 0.6, radius: 0.6)",
                &[
                    mesh_child(&format!("{n}Body"), &model, &kit, [0.0; 3], [1.0; 3], 4),
                    mesh_child(
                        &format!("{n}Shield"),
                        &shield,
                        &kit_material([0.8, 0.85, 1.0], [0.4, 0.7, 1.0], 3.0),
                        [0.0; 3],
                        [1.0; 3],
                        4,
                    ),
                    eye(&n, AEGIS, "Cube", red, [0.3, 0.07, 0.08]),
                ],
            ));
        }
    }
}

/// A boss: a core in a shell that `nodes` keep shut. `label` is `Warden` in every level that
/// has one, since that is what the game looks for; what it looks like is the level's.
pub fn boss(scene: &mut Scene, core: V3, glow: V3, node_glow: V3, scale: f32) {
    scene.add(entity(&[
        name("Warden"),
        at(core),
        "rigid_body: Some((kind: Kinematic))".into(),
        format!("collider: Some((shape: Ball(radius: {}), layer: \"enemy\"))", num(1.7 * scale)),
        children(&[
            mesh_child("WardenCore", "Sphere", &emissive(glow, 7.0), [0.0; 3], [2.6 * scale; 3], 4),
            mesh_child("WardenShell", "Sphere", "(base_color: (0.05, 0.055, 0.07, 1.0), roughness: 0.18, metallic: 1.0)", [0.0; 3], [3.4 * scale; 3], 4),
            mesh_child("WardenBandA", "Cube", &emissive(glow, 3.0), [0.0; 3], [3.6 * scale, 0.12, 3.6 * scale], 4),
            mesh_child("WardenBandB", "Cube", &emissive(glow, 3.0), [0.0; 3], [0.12, 3.6 * scale, 3.6 * scale], 4),
            entity(&[name("WardenLight"), at([0.0; 3]), format!("point_light: Some((color: {}, intensity: 2600.0, range: 30.0, shadows: true))", vec(&glow))], 4),
        ], 3),
    ], 2));
    for i in 0..4 {
        let n = format!("WardenNode{}", i + 1);
        scene.add(entity(&[
            name(&n),
            at([core[0], PARK_Y, core[2]]),
            "rigid_body: Some((kind: Kinematic))".into(),
            "collider: Some((shape: Cuboid(half_extents: (0.55, 0.55, 0.55)), layer: \"enemy\"))".into(),
            children(&[
                mesh_child(&format!("{n}Cube"), "Cube", &emissive(node_glow, 5.0), [0.0; 3], [0.9; 3], 4),
                mesh_child(&format!("{n}Cage"), "Cube", DARK, [0.0; 3], [1.1, 0.2, 1.1], 4),
                light_child(&format!("{n}Light"), [0.0; 3], node_glow, 220.0, 7.0, 4),
            ], 3),
        ], 2));
    }
}

/// A level with no boss still has the entities the game looks up, parked for good.
pub fn no_boss(scene: &mut Scene) {
    for label in [
        "Warden",
        "WardenShell",
        "WardenNode1",
        "WardenNode2",
        "WardenNode3",
        "WardenNode4",
    ] {
        scene.add(entity(&[name(label), at([0.0, PARK_Y - 20.0, 0.0])], 2));
    }
}

/// Bolts, shells, tracers, sparks, explosions and the lights that go with them.
pub fn effects(scene: &mut Scene) {
    let orange = [1.0, 0.42, 0.08];
    for i in 0..BOLTS {
        let mut parts = vec![
            name(&format!("Bolt{:02}", i + 1)),
            format!(
                "transform: (translation: {}, scale: (0.24, 0.24, 0.24))",
                vec(&[0.0, PARK_Y, 0.0])
            ),
            "mesh: Some(Sphere)".into(),
            format!("material: Some({})", emissive(orange, 9.0)),
        ];
        if i < 16 {
            parts.push(
                "point_light: Some((color: (1.0, 0.45, 0.12), intensity: 90.0, range: 4.5))".into(),
            );
        }
        scene.add(entity(&parts, 2));
    }
    for i in 0..SHELLS {
        scene.add(entity(
            &[
                name(&format!("Shell{:02}", i + 1)),
                format!(
                    "transform: (translation: {}, scale: (0.4, 0.4, 0.4))",
                    vec(&[0.0, PARK_Y, 0.0])
                ),
                "mesh: Some(Sphere)".into(),
                format!("material: Some({})", emissive([1.0, 0.25, 0.05], 8.0)),
                "point_light: Some((color: (1.0, 0.3, 0.08), intensity: 140.0, range: 6.0))".into(),
            ],
            2,
        ));
        // Where it will land, drawn on the ground from the moment it is fired.
        scene.add(entity(
            &[
                name(&format!("ShellMark{:02}", i + 1)),
                format!(
                    "transform: (translation: {}, scale: (1.0, 0.03, 1.0))",
                    vec(&[0.0, PARK_Y, 0.0])
                ),
                "mesh: Some(Sphere)".into(),
                format!("material: Some({})", emissive([1.0, 0.15, 0.05], 3.0)),
            ],
            2,
        ));
    }
    for i in 0..TRACERS {
        scene.add(entity(
            &[
                name(&format!("Tracer{:02}", i + 1)),
                format!(
                    "transform: (translation: {}, scale: (0.02, 0.02, 1.0))",
                    vec(&[0.0, PARK_Y, 0.0])
                ),
                "mesh: Some(Cube)".into(),
                format!("material: Some({})", emissive([0.5, 0.9, 1.0], 10.0)),
            ],
            2,
        ));
    }
    let spark = "particles: Some((rate: 0.0, burst: 0, max_particles: 60, lifetime: (0.15, 0.45), speed: (2.0, 7.0), direction: (0.0, 1.0, 0.0), spread_degrees: 180.0, gravity: (0.0, -9.0, 0.0), drag: 1.5, size: (0.07, 0.0), color_start: (1.0, 0.75, 0.35, 1.0), color_end: (1.0, 0.25, 0.05, 0.0), additive: true, emitting: false))";
    let boom = "particles: Some((rate: 0.0, burst: 0, max_particles: 160, lifetime: (0.35, 0.9), speed: (1.5, 9.0), direction: (0.0, 1.0, 0.0), spread_degrees: 180.0, gravity: (0.0, 1.5, 0.0), drag: 2.5, size: (0.55, 0.05), color_start: (1.0, 0.7, 0.3, 1.0), color_end: (0.9, 0.15, 0.02, 0.0), additive: true, emitting: false))";
    for i in 0..SPARKS {
        scene.add(entity(
            &[
                name(&format!("FxSpark{:02}", i + 1)),
                at([0.0, PARK_Y, 0.0]),
                spark.into(),
            ],
            2,
        ));
    }
    for i in 0..BOOMS {
        scene.add(entity(
            &[
                name(&format!("FxBoom{:02}", i + 1)),
                at([0.0, PARK_Y, 0.0]),
                boom.into(),
            ],
            2,
        ));
    }
    for i in 0..BOOM_LIGHTS {
        scene.light(
            &format!("BoomLight{}", i + 1),
            [0.0, PARK_Y, 0.0],
            [1.0, 0.55, 0.2],
            5200.0,
            16.0,
            false,
        );
    }
}

/// What a pickup of each kind looks like: its colour, and the two boxes it is made of.
fn pickup_look(kind: usize) -> (V3, [V3; 2]) {
    match kind {
        0 => ([0.15, 1.0, 0.3], [[0.5, 0.16, 0.16], [0.16, 0.5, 0.16]]),
        1 => ([0.2, 0.55, 1.0], [[0.42, 0.28, 0.28], [0.46, 0.06, 0.32]]),
        2 => ([1.0, 0.6, 0.1], [[0.75, 0.12, 0.14], [0.2, 0.22, 0.1]]),
        _ => ([0.8, 0.3, 1.0], [[0.95, 0.08, 0.1], [0.2, 0.2, 0.1]]),
    }
}

/// Pickups where a level puts them - 0 health, 1 ammunition, 2 the scattergun, 3 the rail lance
/// - and the smaller ones machines leave behind, parked until something dies.
pub fn pickups(scene: &mut Scene, spots: &[(usize, V3)]) {
    let build = |label: &str,
                 kind: usize,
                 position: V3,
                 size: f32,
                 strength: f32,
                 lit: Option<(f32, f32)>| {
        let (colour, shapes) = pickup_look(kind);
        let mut parts: Vec<String> = shapes
            .iter()
            .enumerate()
            .map(|(k, scale)| {
                mesh_child(
                    &format!("{label}Part{}", k + 1),
                    "Cube",
                    &emissive(colour, strength),
                    [0.0; 3],
                    scale.map(|v| v * size),
                    4,
                )
            })
            .collect();
        if let Some((intensity, range)) = lit {
            parts.push(light_child(
                &format!("{label}Light"),
                [0.0; 3],
                colour,
                intensity,
                range,
                4,
            ));
        }
        entity(&[name(label), at(position), children(&parts, 3)], 2)
    };
    for (i, (kind, position)) in spots.iter().enumerate() {
        scene.add(build(
            &format!("Pickup{:02}", i + 1),
            *kind,
            *position,
            1.0,
            3.0,
            Some((60.0, 3.5)),
        ));
    }
    for (kind, prefix) in [(0, "DropHealth"), (1, "DropAmmo")] {
        for i in 0..DROPS {
            let lit = (i < 3).then_some((30.0, 2.5));
            scene.add(build(
                &format!("{prefix}{:02}", i + 1),
                kind,
                [0.0, PARK_Y, 0.0],
                0.55,
                3.5,
                lit,
            ));
        }
    }
}

/// Crates to knock about and drums to set off, where a level puts them.
pub fn debris(scene: &mut Scene, crates: &[V3], barrels: &[V3]) {
    let crate_model = scene.model("crate", &kit::crate_box());
    let barrel_model = scene.model("barrel", &kit::barrel());
    let crate_material = kit_material([0.95, 0.82, 0.55], [0.5, 0.9, 1.0], 2.0);
    let barrel_material = kit_material([0.8, 0.13, 0.08], [1.0, 0.5, 0.05], 3.0);
    for (i, position) in crates.iter().enumerate() {
        scene.add(entity(
            &[
                name(&format!("Crate{:02}", i + 1)),
                format!("mesh: Some(Gltf(\"{crate_model}\"))"),
                format!("material: Some({crate_material})"),
                format!(
                    "transform: (translation: {}, scale: (0.8, 0.8, 0.8))",
                    vec(position)
                ),
                "rigid_body: Some((mass: Some(14.0)))".into(),
                "collider: Some((shape: Cuboid(half_extents: (0.4, 0.4, 0.4)), layer: \"debris\"))"
                    .into(),
            ],
            2,
        ));
    }
    for (i, position) in barrels.iter().enumerate() {
        scene.add(entity(&[
            name(&format!("Barrel{:02}", i + 1)),
            format!("mesh: Some(Gltf(\"{barrel_model}\"))"),
            format!("material: Some({barrel_material})"),
            at(*position),
            "rigid_body: Some((mass: Some(30.0)))".into(),
            "collider: Some((shape: Cylinder(half_height: 0.6, radius: 0.38), layer: \"debris\"))".into(),
        ], 2));
    }
}

/// A door: the shutter, which the game slides, and in the level's dressing the frame it runs
/// in. `along_x` turns both a quarter, for a doorway in a wall that faces along X.
pub fn door(
    scene: &mut Scene,
    group: &str,
    index: usize,
    foot: V3,
    along_x: bool,
    lamp: V3,
    material: &str,
) {
    let model = scene.model("door", &kit::door());
    let (yaw, half) = if along_x {
        (90.0, [0.25, kit::DOOR_HEIGHT / 2.0, kit::DOOR_WIDTH / 2.0])
    } else {
        (0.0, [kit::DOOR_WIDTH / 2.0, kit::DOOR_HEIGHT / 2.0, 0.25])
    };
    scene.add(entity(
        &[
            name(&format!("Door{}", index + 1)),
            format!("mesh: Some(Gltf(\"{model}\"))"),
            format!("material: Some({material})"),
            format!(
                "transform: (translation: {}, rotation: {})",
                vec(&[foot[0], foot[1] + kit::DOOR_HEIGHT / 2.0, foot[2]]),
                vec(&[0.0, yaw, 0.0])
            ),
            "rigid_body: Some((kind: Kinematic))".into(),
            format!(
                "collider: Some((shape: Cuboid(half_extents: {})))",
                vec(&half)
            ),
        ],
        2,
    ));
    scene.piece(
        group,
        &kit::door_frame(1.0),
        foot,
        yaw.to_radians(),
        material,
    );
    // The lamp over it, which the game turns from red to green by swapping which is parked.
    scene.light(
        &format!("DoorLocked{}", index + 1),
        lamp,
        [1.0, 0.15, 0.1],
        160.0,
        6.0,
        false,
    );
    scene.light(
        &format!("DoorOpen{}", index + 1),
        [index as f32 * 2.0, PARK_Y, 30.0],
        [0.2, 1.0, 0.35],
        160.0,
        6.0,
        false,
    );
}

/// Things to carry off, where a level puts them: each an entity, since the game parks it when
/// it is taken.
pub fn items(scene: &mut Scene, spots: &[V3], glow: V3) {
    if spots.is_empty() {
        return;
    }
    let model = scene.model("item_cell", &kit::cell());
    let material = kit_material([1.0; 3], glow, 4.0);
    for (i, position) in spots.iter().enumerate() {
        let n = format!("Item{:02}", i + 1);
        scene.add(entity(
            &[
                name(&n),
                at(*position),
                children(
                    &[
                        mesh_child(
                            &format!("{n}Cell"),
                            &format!("Gltf(\"{model}\")"),
                            &material,
                            [0.0; 3],
                            [1.6; 3],
                            4,
                        ),
                        light_child(&format!("{n}Light"), [0.0, 0.2, 0.0], glow, 120.0, 5.0, 4),
                    ],
                    3,
                ),
            ],
            2,
        ));
    }
}

/// Things to destroy, where a level puts them. Each is on the machines' layer so that a shot
/// finds it, and an entity so that the game can park it when it goes.
pub fn targets(scene: &mut Scene, spots: &[V3], mesh: &Mesh, stem: &str, half: V3, glow: V3) {
    if spots.is_empty() {
        return;
    }
    let model = scene.model(stem, mesh);
    let material = kit_material([1.0; 3], glow, 3.5);
    for (i, position) in spots.iter().enumerate() {
        let n = format!("Target{:02}", i + 1);
        scene.add(entity(
            &[
                name(&n),
                at(*position),
                "rigid_body: Some((kind: Kinematic))".into(),
                format!(
                    "collider: Some((shape: Cuboid(half_extents: {}), layer: \"enemy\"))",
                    vec(&half)
                ),
                children(
                    &[
                        mesh_child(
                            &format!("{n}Body"),
                            &format!("Gltf(\"{model}\")"),
                            &material,
                            [0.0, -half[1], 0.0],
                            [1.0; 3],
                            4,
                        ),
                        light_child(&format!("{n}Light"), [0.0, 0.3, 0.0], glow, 260.0, 8.0, 4),
                    ],
                    3,
                ),
            ],
            2,
        ));
    }
}
