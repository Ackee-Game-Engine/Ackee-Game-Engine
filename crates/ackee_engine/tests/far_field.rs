//! Phase 77b: a scene's partition and HLOD, built and cooked. The partition is a pure function
//! of the scene (built twice, the same bytes), the HLOD proxy merges and simplifies the cell's
//! meshes into one primitive with a baked swatch texture, its props with impostors become its
//! impostor layer, and two cooks of the same directory are the same pack to the byte. With a
//! GPU, a cell crosses from its HLOD to its content by complementary dithers and the HLOD goes.

use std::path::{Path, PathBuf};

use ackee_engine::Simulation;
use ackee_engine::cook::{CookOptions, cook};
use ackee_engine::far_field_build::{build_partition, write_partition};
use ackee_engine::game::{GameAssets, GamePlugin};
use ackee_engine::prelude::*;
use ackee_engine::render::Appearance;
use ackee_engine::scene::Name;
use ackee_engine::scene::far_field::{GridLayerDesc, HlodDesc, WorldPartitionDesc};
use ackee_engine::scene::format::{EntityDesc, MaterialDesc, MeshDesc, SceneFile};
use ackee_engine::scene::render_extras::ImpostorDesc;
use ackee_engine::world_grid::{Hlod, WorldGrid, crossing_appearances};

fn at(x: f32, z: f32, scale: f32) -> EntityDesc {
    let mut e = EntityDesc::default();
    e.transform.translation = [x, scale * 0.5, z];
    e.transform.scale = [scale; 3];
    e
}

fn scene() -> SceneFile {
    let mut scene = SceneFile::default();
    scene.entities.push(EntityDesc {
        name: Some("World".into()),
        world_partition: Some(WorldPartitionDesc {
            cell_size: 100.0,
            layers: vec![GridLayerDesc {
                name: "main".into(),
                range: 150.0,
            }],
            prefetch: 30.0,
            hlod: Some(HlodDesc {
                triangles: 200,
                fade: 40.0,
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    });
    let mut camera = at(50.0, 50.0, 1.0);
    camera.name = Some("Camera".into());
    camera.camera = Some(Default::default());
    scene.entities.push(camera);
    let mut sun = at(0.0, 0.0, 1.0);
    sun.directional_light = Some(Default::default());
    scene.entities.push(sun);
    let colours = [
        [0.8, 0.2, 0.1, 1.0],
        [0.1, 0.6, 0.2, 1.0],
        [0.2, 0.3, 0.9, 1.0],
    ];
    for cx in 0..4 {
        for cz in 0..2 {
            for k in 0..6 {
                let x = cx as f32 * 100.0 + 15.0 + k as f32 * 13.0;
                let z = cz as f32 * 100.0 + 20.0 + (k % 3) as f32 * 25.0;
                scene.entities.push(EntityDesc {
                    name: Some(format!("block {cx} {cz} {k}")),
                    grid_layer: Some("main".into()),
                    mesh: Some(if k % 2 == 0 {
                        MeshDesc::Sphere
                    } else {
                        MeshDesc::Cube
                    }),
                    material: Some(MaterialDesc {
                        base_color: colours[k % 3],
                        ..Default::default()
                    }),
                    ..at(x, z, 2.0 + k as f32)
                });
            }
            scene.entities.push(EntityDesc {
                name: Some(format!("robot {cx} {cz}")),
                grid_layer: Some("main".into()),
                mesh: Some(MeshDesc::Gltf("models/robot.gltf".into())),
                impostor: Some(ImpostorDesc::default()),
                ..at(cx as f32 * 100.0 + 50.0, cz as f32 * 100.0 + 80.0, 1.0)
            });
        }
    }
    scene
}

fn assets(name: &str) -> PathBuf {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = repository
        .join("target/ackee-test-scratch/far_field")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    std::fs::copy(
        repository.join("samples/demo_assets/models/robot.gltf"),
        dir.join("models/robot.gltf"),
    )
    .unwrap();
    std::fs::write(dir.join("world.ron"), scene().to_ron()).unwrap();
    dir
}

#[test]
fn a_partition_builds_the_same_bytes_twice_with_hlod_for_every_cell() {
    let dir = assets("build");
    let a = build_partition(&dir, "world.ron").unwrap().unwrap();
    let b = build_partition(&dir, "world.ron").unwrap().unwrap();
    assert_eq!(a, b, "the same scene, the same files");
    assert_eq!(a.index.cells.len(), 8);
    for cell in &a.index.cells {
        assert_eq!(cell.roots, 7, "six blocks and a robot");
        assert!(cell.triangles > 1000, "{cell:?}");
        assert!(cell.memory > 0);
        let hlod = cell
            .hlod
            .as_deref()
            .expect("every cell of the layer has HLOD");
        assert_eq!(cell.hlod_impostors, 1, "the robot is the impostor layer");
        // Simplified to (about) its share of the budget: the spheres were 960 triangles each.
        assert!(
            cell.hlod_triangles > 12 && cell.hlod_triangles <= 260,
            "{} proxy triangles",
            cell.hlod_triangles
        );
        let scene = SceneFile::parse(
            std::str::from_utf8(&a.files[hlod]).unwrap(),
            Path::new(hlod),
        )
        .unwrap();
        assert_eq!(scene.entities.len(), 2, "a proxy and an impostor");
        assert_eq!(scene.entities[0].name.as_deref(), Some("HLOD proxy"));
        let robot = &scene.entities[1];
        assert_eq!(robot.impostor.map(|i| i.distance), Some(0.0));
        assert_eq!(robot.mesh, Some(MeshDesc::Gltf("models/robot.gltf".into())));
        // The proxy: one primitive, its UVs inside the swatch texture, which holds the three
        // colours the blocks wear.
        let model_path = scene.entities[0].mesh.as_ref().unwrap().model().unwrap();
        let model = ackee_engine::asset::load_gltf_slice(model_path, &a.files[model_path]).unwrap();
        assert_eq!(model.primitives.len(), 1);
        let ackee_engine::asset::TextureData::Image(image) = &model.images[0] else {
            panic!("an embedded image");
        };
        assert_eq!((image.width, image.height), (16, 16), "three swatches of 8");
        assert!(
            model.primitives[0]
                .mesh
                .uvs
                .iter()
                .all(|uv| (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1]))
        );
    }
    // Written beside the scene, then read back by a run as the grid's source.
    let index = write_partition(&dir, "world.ron").unwrap().unwrap();
    assert_eq!(index, a.index);
    assert!(dir.join("world.cells/index.ron").is_file());
    assert!(dir.join("world.cells/hlod/0_0.glb").is_file());
}

#[test]
fn two_cooks_of_a_partitioned_scene_are_the_same_pack() {
    let dir = assets("cook");
    // A partition the editor left beside the scene is not cooked as a source.
    write_partition(&dir, "world.ron").unwrap();
    let options = CookOptions {
        root: dir.clone(),
        compress_textures: false,
        ..Default::default()
    };
    let (first, report) = cook(&options).unwrap();
    let (second, _) = cook(&options).unwrap();
    assert_eq!(first.to_bytes(), second.to_bytes(), "byte-identical cooks");
    assert!(
        report
            .skipped
            .iter()
            .any(|(name, why)| name.starts_with("world.cells") && why.contains("partitions"))
    );
    let names: Vec<&str> = report.files.iter().map(|f| f.name.as_str()).collect();
    for wanted in [
        "world.cells/index.ron",
        "world.cells/main/0_0.ron",
        "world.cells/hlod/3_1.ron",
        "world.cells/hlod/3_1.glb",
    ] {
        assert!(
            names.contains(&wanted),
            "{wanted} is in the pack: {names:?}"
        );
    }
}

/// With a GPU: the far cells draw their HLOD; walking into one, its content dithers in as the
/// proxy dithers out with the complementary cells, and once the crossing is over the HLOD goes.
#[test]
fn a_cell_crosses_from_its_hlod_to_its_content() {
    let Some(renderer) = pollster::block_on(Renderer::headless(320, 180)).ok() else {
        eprintln!("skipped: no GPU adapter");
        return;
    };
    let dir = assets("crossing");
    write_partition(&dir, "world.ron").unwrap();
    let mut app = App::new();
    ackee_engine::render::insert_renderer(app.world_mut(), renderer);
    app.world_mut()
        .insert_resource(ackee_engine::preload::BackgroundPreloads);
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("world.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().unwrap();
    let camera = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "Camera")
        .map(|(e, _)| e)
        .unwrap();
    // The HLOD of cell (x, 0), which the camera (at z 50) faces square on.
    let hlods = |sim: &Simulation, x: i32| -> Vec<Entity> {
        sim.world()
            .query_ref::<(Entity, &Hlod)>()
            .filter(|(_, h)| h.0.x == x && h.0.z == 0)
            .map(|(e, _)| e)
            .collect()
    };
    let settle = |sim: &mut Simulation, x: f32| {
        sim.world_mut()
            .insert(camera, Transform::from_xyz(x, 10.0, 50.0))
            .unwrap();
        for _ in 0..600 {
            sim.step().unwrap();
            let grid = sim.world().resource::<WorldGrid>().unwrap();
            if !grid.stats.held && !ackee_engine::preload::preloads_in_flight(sim.world()) {
                break;
            }
        }
        for _ in 0..30 {
            sim.step().unwrap();
        }
    };
    // At x 50 cell column 3 (x 300..400) is 250 m away: past the range, so HLOD.
    settle(&mut sim, 50.0);
    assert!(!hlods(&sim, 3).is_empty(), "the far column draws its HLOD");
    assert!(hlods(&sim, 0).is_empty(), "the near column draws itself");
    // At x 155 column 3 is 145 m away: inside the 150 m range by 5 of the 40 m fade.
    settle(&mut sim, 155.0);
    let proxies = hlods(&sim, 3);
    assert!(!proxies.is_empty(), "still crossing");
    let look = sim.world().get::<Appearance>(proxies[0]).copied().unwrap();
    let (content, hlod) = crossing_appearances(2);
    assert_eq!(
        look, hlod,
        "an eighth of the way: the proxy keeps 14 sixteenths"
    );
    let block = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "block 3 0 0")
        .map(|(e, _)| e)
        .expect("the cell's content is in");
    assert_eq!(sim.world().get::<Appearance>(block).copied(), Some(content));
    // Well inside: the crossing is over.
    settle(&mut sim, 240.0);
    assert!(hlods(&sim, 3).is_empty(), "the HLOD has gone");
    let block = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "block 3 0 0")
        .map(|(e, _)| e)
        .unwrap();
    assert_eq!(
        sim.world().get::<Appearance>(block),
        None,
        "drawn plain again"
    );
}

/// With a GPU: painted foliage is drawn from its file in instanced patches, never as entities,
/// its type's far LOD an impostor baked through the tool jobs (77a) where the world asks; and a
/// brush's write to the file puts it up again.
#[test]
fn painted_foliage_is_drawn_without_entities_with_its_impostor() {
    let Some(renderer) = pollster::block_on(Renderer::headless(320, 180)).ok() else {
        eprintln!("skipped: no GPU adapter");
        return;
    };
    let dir = assets("painted");
    std::fs::create_dir_all(dir.join("foliage")).unwrap();
    std::fs::write(
        dir.join("foliage/robots.foliage.ron"),
        r#"(version: 1, lods: [(mesh: "models/robot.gltf", distance: 40.0)], cull_distance: 300.0,
            impostor: Some((distance: 30.0, fade: 5.0, frames: 4, resolution: 32)))"#,
    )
    .unwrap();
    let mut painted = ackee_engine::scene::foliage_paint::PaintedFoliage {
        types: vec![ackee_engine::scene::foliage_paint::FoliageTypeDesc {
            name: "robot".into(),
            foliage: "foliage/robots.foliage.ron".into(),
            ..Default::default()
        }],
        instances: Vec::new(),
    };
    for k in 0..200 {
        painted
            .instances
            .push(ackee_engine::scene::foliage_paint::PaintedInstance {
                kind: 0,
                position: [(k % 20) as f32 * 7.0, 0.0, (k / 20) as f32 * 9.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: 1.0,
                volume: 0,
            });
    }
    std::fs::write(dir.join("plants.painted.ron"), painted.to_ron()).unwrap();
    let mut level = SceneFile::default();
    let mut camera = at(0.0, -20.0, 1.0);
    camera.camera = Some(Default::default());
    level.entities.push(camera);
    level.entities.push(EntityDesc {
        name: Some("Plants".into()),
        painted_foliage: Some(ackee_engine::scene::foliage_paint::PaintedFoliageDesc {
            file: "plants.painted.ron".into(),
        }),
        ..Default::default()
    });
    std::fs::write(dir.join("level.ron"), level.to_ron()).unwrap();
    let mut app = App::new();
    ackee_engine::render::insert_renderer(app.world_mut(), renderer);
    app.world_mut()
        .insert_resource(ackee_engine::impostors::ImpostorBaking {
            device: ackee_gpu_jobs::ToolDevice::Cpu,
            verify: false,
        });
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    let mut sim = app.into_simulation().unwrap();
    let before = sim.world().entity_count();
    for _ in 0..3 {
        sim.step().unwrap();
    }
    let plants = sim
        .world()
        .query_ref::<(Entity, &Name)>()
        .find(|(_, n)| n.0 == "Plants")
        .map(|(e, _)| e)
        .unwrap();
    let drawn = sim
        .world()
        .get::<ackee_engine::painted_foliage::PaintedFoliageDrawn>(plants)
        .cloned()
        .expect("put up");
    assert_eq!(drawn.counts, [200]);
    // 140 by 90 metres: three patches of 64 m across and two deep.
    assert_eq!(drawn.patches.len(), 6);
    assert!(
        sim.world().entity_count() <= before + 2,
        "no entity a plant"
    );
    let foliage = sim
        .world()
        .get::<ackee_engine::terrain_foliage::TerrainFoliage>(plants)
        .unwrap();
    assert_eq!(foliage.trees.len(), 1);
    assert_eq!(foliage.impostor_count(), 1, "the type's far LOD");
    // The brush writes the file: a quarter of the robots erased, the set put up again.
    painted.instances.truncate(150);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(dir.join("plants.painted.ron"), painted.to_ron()).unwrap();
    sim.step().unwrap();
    let drawn = sim
        .world()
        .get::<ackee_engine::painted_foliage::PaintedFoliageDrawn>(plants)
        .cloned()
        .unwrap();
    assert_eq!(drawn.counts, [150]);
}
