//! Writes the terrain sample's 4 × 4 km world (Phase 77): `samples/terrain_assets/far_field.ron`
//! and its painted palms and bushes, `far_field.painted.ron`.
//!
//! ```text
//! cargo run -p ackee_engine --example make_far_field
//! ```
//!
//! The world reuses the island's CC0 Blender art (`LICENSES.md`): 256 cells of 256 m, each a
//! ground square of sand, grass or dirt with a few cliffs, rocks (which carry an impostor, so
//! far away they are the HLOD's impostor layer) and boulders, a lighthouse in every fifth cell
//! with its lamp on the `night` data layer, and palms and bushes painted as instanced foliage
//! (not entities). The ground, cliffs, rocks and lighthouses stream in the `main` grid layer,
//! kept within 640 m; the boulders in `detail`, within 192 m; everything farther is drawn as
//! the cells' HLOD. Every position comes from a hash of the cell and the prop's number, so the
//! files are the same each time this runs.

use std::path::PathBuf;

use ackee_engine::scene::far_field::{
    BookmarkDesc, DataLayerDesc, GridLayerDesc, HlodDesc, WorldPartitionDesc,
};
use ackee_engine::scene::foliage_paint::{
    FoliageTypeDesc, PaintedFoliage, PaintedFoliageDesc, PaintedInstance, lattice_hash, unit,
};
use ackee_engine::scene::format::{EntityDesc, MaterialDesc, MeshDesc, SceneFile};
use ackee_engine::scene::render_extras::ImpostorDesc;

const SIDE: f32 = 4096.0;
const CELL: f32 = 256.0;

fn at(name: Option<String>, x: f32, y: f32, z: f32, yaw: f32, scale: f32) -> EntityDesc {
    let mut e = EntityDesc {
        name,
        ..Default::default()
    };
    e.transform.translation = [x, y, z];
    e.transform.rotation = [0.0, yaw, 0.0];
    e.transform.scale = [scale; 3];
    e
}

fn material(asset: &str) -> Option<MaterialDesc> {
    Some(MaterialDesc {
        asset: Some(asset.to_owned()),
        ..Default::default()
    })
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/terrain_assets");
    let mut scene = SceneFile::default();
    scene.entities.push(EntityDesc {
        id: Some(1),
        name: Some("World".into()),
        world_partition: Some(WorldPartitionDesc {
            cell_size: CELL,
            layers: vec![
                GridLayerDesc {
                    name: "main".into(),
                    range: 640.0,
                },
                GridLayerDesc {
                    name: "detail".into(),
                    range: 192.0,
                },
            ],
            prefetch: 128.0,
            hlod: Some(HlodDesc {
                layer: "main".into(),
                fade: 64.0,
                triangles: 6000,
                ..Default::default()
            }),
            data_layers: vec![DataLayerDesc {
                name: "night".into(),
                active: false,
            }],
            bookmarks: vec![
                BookmarkDesc {
                    name: "South-west corner".into(),
                    position: [200.0, 0.0, 200.0],
                    yaw: 45.0,
                    pitch: -20.0,
                },
                BookmarkDesc {
                    name: "The middle".into(),
                    position: [2048.0, 0.0, 2048.0],
                    yaw: 45.0,
                    pitch: -20.0,
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut sun = at(Some("Sun".into()), 0.0, 0.0, 0.0, 0.0, 1.0);
    sun.transform.rotation = [-40.0, 30.0, 0.0];
    sun.directional_light = Some(
        ron::from_str("(color: (1.0, 0.96, 0.88), intensity: 1.3, ambient: (0.22, 0.27, 0.34))")
            .unwrap(),
    );
    scene.entities.push(EntityDesc { id: Some(2), ..sun });
    let mut camera = at(Some("Camera".into()), 120.0, 40.0, 120.0, 0.0, 1.0);
    camera.transform.look_at = Some([400.0, 0.0, 400.0]);
    camera.camera = Some(
        ron::from_str("(fov_degrees: 65.0, far: 6000.0, clear_color: (0.55, 0.72, 0.9, 1.0))")
            .unwrap(),
    );
    scene.entities.push(EntityDesc {
        id: Some(3),
        ..camera
    });
    scene.entities.push(EntityDesc {
        id: Some(4),
        name: Some("Painted foliage".into()),
        painted_foliage: Some(PaintedFoliageDesc {
            file: "far_field.painted.ron".into(),
        }),
        ..Default::default()
    });

    let grounds = [
        ("textures/ground_grass.png", [0.92, 1.0, 0.9, 1.0]),
        ("textures/ground_sand.png", [1.0, 0.98, 0.92, 1.0]),
        ("textures/ground_dirt.png", [1.0, 0.95, 0.88, 1.0]),
    ];
    let cliffs = ["models/cliff_a.glb", "models/cliff_b.glb"];
    let rocks = [
        "models/rock_a.glb",
        "models/rock_b.glb",
        "models/rock_c.glb",
        "models/rock_flat.glb",
    ];
    let cells = (SIDE / CELL) as i64;
    let mut id = 100u64;
    let mut next = || {
        id += 1;
        Some(id)
    };
    let mut painted = PaintedFoliage {
        types: vec![
            FoliageTypeDesc {
                name: "palm".into(),
                foliage: "foliage/palm.foliage.ron".into(),
                density: 0.3,
                spacing: 4.0,
                scale: [0.9, 1.25],
                ..Default::default()
            },
            FoliageTypeDesc {
                name: "bush".into(),
                foliage: "foliage/bush.foliage.ron".into(),
                density: 1.0,
                spacing: 2.0,
                scale: [0.7, 1.4],
                ..Default::default()
            },
        ],
        instances: Vec::new(),
    };
    for cx in 0..cells {
        for cz in 0..cells {
            let seed = lattice_hash(cx, cz, 77);
            let (x0, z0) = (cx as f32 * CELL, cz as f32 * CELL);
            let point = |k: u64| {
                let h = lattice_hash(k as i64, 0, seed);
                (
                    x0 + 8.0 + unit(h, 1) * (CELL - 16.0),
                    z0 + 8.0 + unit(h, 2) * (CELL - 16.0),
                    unit(h, 3) * 360.0,
                    unit(h, 4),
                )
            };
            let (texture, tint) = grounds[(seed % 3) as usize];
            let mut ground = at(
                Some(format!("Ground {cx} {cz}")),
                x0 + CELL * 0.5,
                0.0,
                z0 + CELL * 0.5,
                0.0,
                1.0,
            );
            ground.transform.scale = [CELL, 1.0, CELL];
            scene.entities.push(EntityDesc {
                id: next(),
                grid_layer: Some("main".into()),
                mesh: Some(MeshDesc::Plane { uv_repeat: 48.0 }),
                material: Some(MaterialDesc {
                    texture: Some(texture.into()),
                    base_color: tint,
                    roughness: 0.95,
                    ..Default::default()
                }),
                ..ground
            });
            for k in 0..3 {
                let (x, z, yaw, s) = point(k);
                scene.entities.push(EntityDesc {
                    id: next(),
                    grid_layer: Some("main".into()),
                    mesh: Some(MeshDesc::Gltf(
                        cliffs[(k as usize + cx as usize) % 2].into(),
                    )),
                    material: material("materials/rock.material.ron"),
                    ..at(None, x, -0.5, z, yaw, 1.5 + s * 1.5)
                });
            }
            for k in 10..18 {
                let (x, z, yaw, s) = point(k);
                scene.entities.push(EntityDesc {
                    id: next(),
                    grid_layer: Some("main".into()),
                    mesh: Some(MeshDesc::Gltf(rocks[(k % 4) as usize].into())),
                    material: material("materials/rock.material.ron"),
                    impostor: Some(ImpostorDesc {
                        distance: 150.0,
                        fade: 30.0,
                        ..Default::default()
                    }),
                    ..at(None, x, -0.1, z, yaw, 1.0 + s * 2.0)
                });
            }
            for k in 30..42 {
                let (x, z, yaw, s) = point(k);
                scene.entities.push(EntityDesc {
                    id: next(),
                    grid_layer: Some("detail".into()),
                    mesh: Some(MeshDesc::Gltf("models/boulder.glb".into())),
                    material: material("materials/rock.material.ron"),
                    ..at(None, x, 0.1, z, yaw, 0.8 + s)
                });
            }
            if (cx * 7 + cz * 3) % 5 == 0 {
                let (x, z, yaw, _) = point(90);
                let mut tower = EntityDesc {
                    id: next(),
                    grid_layer: Some("main".into()),
                    mesh: Some(MeshDesc::Gltf("models/lighthouse_tower.glb".into())),
                    material: material("materials/whitewash.material.ron"),
                    ..at(Some(format!("Lighthouse {cx} {cz}")), x, 0.0, z, yaw, 1.0)
                };
                tower.children.push(EntityDesc {
                    id: next(),
                    mesh: Some(MeshDesc::Gltf("models/lighthouse_iron.glb".into())),
                    material: material("materials/iron.material.ron"),
                    ..Default::default()
                });
                tower.children.push(EntityDesc {
                    id: next(),
                    mesh: Some(MeshDesc::Gltf("models/lighthouse_glass.glb".into())),
                    material: material("materials/glass.material.ron"),
                    ..Default::default()
                });
                scene.entities.push(tower);
                let mut lamp = at(Some(format!("Lamp {cx} {cz}")), x, 14.0, z, 0.0, 1.0);
                lamp.point_light = Some(
                    ron::from_str("(color: (1.0, 0.85, 0.6), intensity: 400.0, range: 60.0)")
                        .unwrap(),
                );
                scene.entities.push(EntityDesc {
                    id: next(),
                    grid_layer: Some("main".into()),
                    data_layer: Some("night".into()),
                    ..lamp
                });
            }
            // A grove: palms and bushes around a point of the cell.
            let (gx, gz, _, _) = point(120);
            for k in 0..40u64 {
                let h = lattice_hash(k as i64, 1, seed);
                let r = 6.0 + unit(h, 1) * 40.0;
                let a = unit(h, 2) * std::f32::consts::TAU;
                let kind = u16::from(unit(h, 3) < 0.45);
                let yaw = unit(h, 4) * std::f32::consts::TAU;
                let (s, c) = (yaw * 0.5).sin_cos();
                let desc = &painted.types[usize::from(kind)];
                painted.instances.push(PaintedInstance {
                    kind,
                    position: [
                        (gx + r * a.cos()).clamp(1.0, SIDE - 1.0),
                        0.0,
                        (gz + r * a.sin()).clamp(1.0, SIDE - 1.0),
                    ],
                    rotation: [0.0, s, 0.0, c],
                    scale: desc.scale[0] + (desc.scale[1] - desc.scale[0]) * unit(h, 5),
                    volume: 0,
                });
            }
        }
    }
    let header = "// The terrain sample's far field (Phase 77): 4 × 4 km of 256 m cells, streamed by the\n\
                  // grid with HLOD. Written by `cargo run -p ackee_engine --example make_far_field`;\n\
                  // edit that, not this.\n";
    // One entity a line: thousands of them pretty-printed would be megabytes of indentation.
    let mut text = format!("{header}(\n    entities: [\n");
    for entity in &scene.entities {
        text.push_str("        ");
        text.push_str(&ron::to_string(entity).expect("an entity always serializes"));
        text.push_str(",\n");
    }
    text.push_str("    ],\n)\n");
    let parsed =
        SceneFile::parse(&text, &root.join("far_field.ron")).expect("the scene reads back");
    assert_eq!(parsed.entities, scene.entities);
    std::fs::write(root.join("far_field.ron"), text).expect("the scene is written");
    std::fs::write(root.join("far_field.painted.ron"), painted.to_ron())
        .expect("the painted foliage is written");
    println!(
        "far_field.ron: {} entities; far_field.painted.ron: {} instances",
        scene.entities.len(),
        painted.instances.len()
    );
}
