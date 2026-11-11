//! The level designer's tools (Phase 78) on the demo level: blockouts and their cuts, the
//! export to Blender through the live link, splines and what they build, vertex paint, the
//! scatter brush, pivots, and prefabs made from and swapped into the level.

use std::path::{Path, PathBuf};

use ackee_editor_core::level_design::{blockout_glb, blockout_mesh, generated_files};
use ackee_editor_core::placement::ScatterSettings;
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::scene::format::{EntityDesc, MeshDesc, ShapeDesc};
use ackee_engine::scene::level_design::{
    BlockoutShape, SplineInstancesDesc, SplineMeshDesc, VertexPaintDesc,
};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A private copy of the demo assets, and the editor open on its level.
fn open(name: &str) -> (Editor, PathBuf) {
    let dir = root()
        .join("target/ackee-test-scratch/level_design")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(
        &root().join("samples/demo_assets"),
        &dir.join("demo_assets"),
    );
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(dir.join("demo_assets/level.ron")),
            ..Default::default()
        },
    )
    .unwrap_or_else(|e| panic!("{e}"));
    (editor, dir)
}

fn find(editor: &Editor, name: &str) -> Entity {
    editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == name)
        .unwrap_or_else(|| panic!("no entity named {name}"))
        .entity
}

/// The entity with a scene id now. An edit that changes what an entity draws spawns it
/// again, so handles from before an edit are looked up again by id, as the editor does.
fn at(editor: &Editor, id: u64) -> Entity {
    editor
        .entity_with_scene_id(id)
        .expect("the entity is in the scene")
}

fn id_of(editor: &Editor, entity: Entity) -> u64 {
    editor.scene_id(entity).expect("a scene id")
}

fn model_path(desc: &EntityDesc) -> String {
    desc.mesh
        .as_ref()
        .and_then(|m| m.model())
        .expect("a model")
        .to_owned()
}

fn wall_shape() -> BlockoutShape {
    BlockoutShape::Box {
        size: [4.0, 3.0, 0.25],
    }
}

// ----- 78a ---------------------------------------------------------------------------------

#[test]
fn a_blockout_becomes_a_static_mesh_with_collision() {
    let (mut editor, dir) = open("blockout");
    let wall = editor
        .create_blockout(wall_shape(), Vec3::new(10.3, 0.0, 7.8), Some(0.5))
        .unwrap();
    let desc = editor.description(wall).unwrap();
    // Snapped to the grid.
    assert_eq!(desc.transform.translation, [10.5, 0.0, 8.0]);
    let file = model_path(&desc);
    assert!(file.starts_with("generated/blockout/"), "{file}");
    let bytes = std::fs::read(dir.join("demo_assets").join(&file)).unwrap();
    assert_eq!(
        bytes,
        blockout_glb(desc.blockout.as_ref().unwrap()).unwrap()
    );
    match desc.collider.map(|c| c.shape) {
        Some(ShapeDesc::TriMesh { mesh }) => assert_eq!(mesh, file),
        other => panic!("{other:?}"),
    }
    // The model loads as the engine would load it, with UVs.
    let model = ackee_engine::asset::load_gltf(dir.join("demo_assets").join(&file)).unwrap();
    assert_eq!(model.primitives.len(), 1);
    assert!(!model.primitives[0].mesh.uvs.is_empty());

    // The same blockout names the same file; another size, another.
    let twin = editor
        .create_blockout(wall_shape(), Vec3::new(-10.0, 0.0, 8.0), Some(0.5))
        .unwrap();
    assert_eq!(model_path(&editor.description(twin).unwrap()), file);
    let twin = id_of(&editor, twin);
    let mut taller = editor.blockout(at(&editor, twin)).unwrap();
    taller.shape = BlockoutShape::Box {
        size: [4.0, 4.0, 0.25],
    };
    editor
        .set_blockout(at(&editor, twin), taller, None)
        .unwrap();
    let other = model_path(&editor.description(at(&editor, twin)).unwrap());
    assert_ne!(other, file);

    // Undo names the old file again, and a missing file is rebuilt when an edit names it.
    std::fs::remove_file(dir.join("demo_assets").join(&file)).unwrap();
    editor.undo().unwrap();
    assert_eq!(
        model_path(&editor.description(at(&editor, twin)).unwrap()),
        file
    );
    assert!(dir.join("demo_assets").join(&file).is_file());

    // Taking the section off keeps the mesh: the blockout is a static mesh from then on.
    editor
        .modify(at(&editor, twin), "unblock", None, |d| d.blockout = None)
        .unwrap();
    assert_eq!(
        model_path(&editor.description(at(&editor, twin)).unwrap()),
        file
    );
}

#[test]
fn a_doorway_and_a_subtraction_cut_the_wall() {
    let (mut editor, _dir) = open("doorway");
    let wall = editor
        .create_blockout(wall_shape(), Vec3::ZERO, None)
        .unwrap();
    let wall = id_of(&editor, wall);
    let solid = blockout_mesh(&editor.blockout(at(&editor, wall)).unwrap())
        .unwrap()
        .volume();
    editor.cut_doorway(at(&editor, wall)).unwrap();
    let cut = editor.blockout(at(&editor, wall)).unwrap();
    assert_eq!(cut.cuts.len(), 1);
    let volume = blockout_mesh(&cut).unwrap().volume();
    assert!(
        (solid - volume - 1.0 * 2.1 * 0.25).abs() < 1e-3,
        "{solid} {volume}"
    );

    // A window: a second blockout placed in the wall, taken away from it.
    let window = editor
        .create_blockout(
            BlockoutShape::Box {
                size: [0.8, 0.8, 1.0],
            },
            Vec3::new(1.4, 1.2, 0.0),
            None,
        )
        .unwrap();
    let entities = editor.hierarchy().len();
    editor.set_selection(vec![window, at(&editor, wall)]);
    assert_eq!(editor.subtract_selection().unwrap(), 1);
    assert_eq!(editor.hierarchy().len(), entities - 1);
    let wall = find(&editor, "Blockout Box");
    let cuts = editor.blockout(wall).unwrap().cuts;
    assert_eq!(cuts.len(), 2);
    assert_eq!(cuts[1].offset, [1.4, 1.2, 0.0]);
    let after = blockout_mesh(&editor.blockout(wall).unwrap())
        .unwrap()
        .volume();
    assert!((volume - after - 0.8 * 0.8 * 0.25).abs() < 1e-3);
    // One undo step brings the window back.
    editor.undo().unwrap();
    assert_eq!(editor.hierarchy().len(), entities);
}

#[test]
fn blockouts_go_to_blender_through_the_live_link() {
    let (mut editor, dir) = open("blender");
    let a = editor
        .create_blockout(wall_shape(), Vec3::ZERO, None)
        .unwrap();
    let b = editor
        .create_blockout(
            BlockoutShape::Stairs {
                size: [1.5, 2.0, 3.0],
                steps: 8,
            },
            Vec3::new(3.0, 0.0, 0.0),
            None,
        )
        .unwrap();
    let import = editor
        .export_blockouts_to_blender(&[a, b], "Courtyard", "models/blockout", true)
        .unwrap();
    assert!(!import.reimported);
    assert_eq!(import.model_reference, "models/blockout/Courtyard.glb");
    // What Blender opens, and what the live link imported.
    assert!(
        dir.join(".ackee/livelink/Courtyard/Courtyard.glb")
            .is_file()
    );
    assert!(
        dir.join("demo_assets/models/blockout/Courtyard.glb")
            .is_file()
    );
    // The first blockout now draws the model; the second is gone.
    let first = find(&editor, "Blockout Box");
    let desc = editor.description(first).unwrap();
    assert!(desc.blockout.is_none());
    assert_eq!(model_path(&desc), "models/blockout/Courtyard.glb");
    assert!(
        editor
            .hierarchy()
            .iter()
            .all(|row| row.label != "Blockout Stairs")
    );
    // Final art sent back under the same name is a reimport, and the entity keeps it.
    let send = ackee_editor_core::live_link::LiveLinkSend {
        name: "Courtyard".into(),
        folder: "models/blockout".into(),
        place: false,
        files: vec![(
            "Courtyard.glb".into(),
            std::fs::read(dir.join(".ackee/livelink/Courtyard/Courtyard.glb")).unwrap(),
        )],
    };
    let again = editor.receive_live_link(&dir, &send).unwrap();
    assert!(again.reimported);
    // One undo step took the blockouts to the model.
    editor.undo().unwrap();
    editor.undo().unwrap();
    assert!(editor.blockout(find(&editor, "Blockout Box")).is_some());
    assert!(
        editor
            .hierarchy()
            .iter()
            .any(|row| row.label == "Blockout Stairs")
    );
}

// ----- 78b ---------------------------------------------------------------------------------

/// A spline of three points with a bent cube and crates on it, by scene id.
fn fence(editor: &mut Editor) -> u64 {
    let spline = editor.create_spline(Vec3::new(-12.0, 0.0, 12.0)).unwrap();
    let spline = id_of(editor, spline);
    editor
        .add_spline_point(at(editor, spline), Vec3::new(-6.0, 0.0, 4.0), None)
        .unwrap();
    let mut desc = editor.spline(at(editor, spline)).unwrap();
    desc.mesh = Some(SplineMeshDesc {
        mesh: "models/cube.gltf".into(),
        collision: true,
        ..Default::default()
    });
    desc.instances = Some(SplineInstancesDesc {
        asset: "prefabs/crate.ron".into(),
        spacing: 2.0,
        yaw_jitter: 20.0,
        scale: [0.9, 1.1],
        seed: 7,
        ..Default::default()
    });
    editor.set_spline(at(editor, spline), desc, None).unwrap();
    // The app ends an interaction every frame the mouse is up.
    editor.end_interaction();
    spline
}

#[test]
fn a_spline_bends_a_mesh_and_places_instances() {
    let (mut editor, dir) = open("spline");
    let spline = fence(&mut editor);
    let desc = editor.description(at(&editor, spline)).unwrap();
    let file = model_path(&desc);
    assert!(file.starts_with("generated/spline/"), "{file}");
    assert!(matches!(
        desc.collider.as_ref().map(|c| &c.shape),
        Some(ShapeDesc::TriMesh { mesh }) if *mesh == file
    ));

    // The bent mesh is the source bent by the CPU builder: the same positions.
    let assets = dir.join("demo_assets");
    let source = ackee_engine::asset::load_gltf(assets.join("models/cube.gltf")).unwrap();
    let bent = ackee_engine::asset::load_gltf(assets.join(&file)).unwrap();
    let curve =
        ackee_editor_core::level_design::spline_curve(desc.spline.as_ref().unwrap()).unwrap();
    let first = &source.primitives[0].mesh;
    let reference = ackee_geometry::spline::deform(
        &ackee_geometry::blockout::TriangleMesh {
            positions: first.positions.clone(),
            normals: first.normals.clone(),
            uvs: first.uvs.clone(),
            indices: first.indices.clone(),
        },
        &curve,
        Default::default(),
    )
    .unwrap();
    assert_eq!(bent.primitives[0].mesh.positions, reference.positions);
    assert_eq!(bent.primitives[0].mesh.indices, reference.indices);

    // Instances every two metres, named as the spline's, in its space.
    let children = editor.children_of(at(&editor, spline));
    let length = curve.length();
    assert_eq!(children.len(), (length / 2.0).floor() as usize + 1);
    for (i, child) in children.iter().enumerate() {
        let d = editor.description(*child).unwrap();
        assert_eq!(
            d.name.as_deref(),
            Some(format!("Spline Instance {}", i + 1).as_str())
        );
    }
    let world = editor.world_transform(children[1]).unwrap().translation;
    let (_, matrix) = editor.spline_world(at(&editor, spline)).unwrap();
    let on = matrix.transform_point3(curve.at_distance(2.0).position.as_vec3());
    assert!(world.distance(on) < 1e-3, "{world} vs {on}");
}

#[test]
fn spline_edits_replay() {
    let (mut editor, dir) = open("spline_replay");
    let spline = fence(&mut editor);
    // A child of the designer's own, which rebuilding keeps.
    let lamp = editor
        .create_in(
            Some(at(&editor, spline)),
            EntityDesc {
                name: Some("Lamp".into()),
                ..Default::default()
            },
            "lamp",
        )
        .unwrap();
    let _ = lamp;
    editor
        .move_spline_point(
            at(&editor, spline),
            1,
            Vec3::new(-12.0, 0.0, 4.0),
            Some("drag".into()),
        )
        .unwrap();
    editor
        .move_spline_point(
            at(&editor, spline),
            1,
            Vec3::new(-14.0, 0.5, 3.0),
            Some("drag".into()),
        )
        .unwrap();
    editor.end_interaction();
    editor
        .set_spline_handle(
            at(&editor, spline),
            2,
            Some(Vec3::new(-4.0, 0.0, 6.0)),
            None,
        )
        .unwrap();
    let built = editor.document().clone();
    let entity = editor.description(find(&editor, "Spline")).unwrap();
    assert!(entity.spline.is_some());
    let lamps = |editor: &Editor| {
        editor
            .hierarchy()
            .iter()
            .filter(|row| row.label == "Lamp")
            .count()
    };
    assert_eq!(lamps(&editor), 1);

    // Undo everything, redo everything: the same scene, the same files.
    for _ in 0..6 {
        editor.undo().unwrap();
    }
    for _ in 0..6 {
        editor.redo().unwrap();
    }
    assert_eq!(*editor.document(), built);
    assert_eq!(lamps(&editor), 1);

    // Saved and opened again, then rebuilt: nothing changes.
    let path = editor.save().unwrap();
    let mut again = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(path),
            ..Default::default()
        },
    )
    .unwrap();
    let spline = find(&again, "Spline");
    again.rebuild_spline(spline, None).unwrap();
    assert_eq!(again.document().entities, built.entities);
    assert!(!again.is_dirty());
    let files = generated_files(&EntityDesc {
        children: built.entities.clone(),
        ..Default::default()
    });
    for file in files.keys() {
        assert!(dir.join("demo_assets").join(file).is_file(), "{file}");
    }
}

#[test]
fn a_deferred_drag_builds_once_and_cleans_up() {
    let (mut editor, dir) = open("spline_drag");
    let spline = fence(&mut editor);
    let before = model_path(&editor.description(at(&editor, spline)).unwrap());
    editor.set_defer_splines(true);
    for step in 0..5 {
        editor
            .move_spline_point(
                at(&editor, spline),
                1,
                Vec3::new(-12.0 + step as f32, 0.0, 4.0),
                Some("drag".into()),
            )
            .unwrap();
        // While deferred the bend waits.
        assert_eq!(
            model_path(&editor.description(at(&editor, spline)).unwrap()),
            before
        );
    }
    editor
        .rebuild_spline(at(&editor, spline), Some("drag".into()))
        .unwrap();
    editor.end_interaction();
    let after = model_path(&editor.description(at(&editor, spline)).unwrap());
    assert_ne!(after, before);
    let bends: Vec<_> = std::fs::read_dir(dir.join("demo_assets/generated/spline"))
        .unwrap()
        .collect();
    // The first build and the last: nothing for the frames between.
    assert_eq!(bends.len(), 2);
    // One undo step for the whole drag.
    editor.undo().unwrap();
    assert_eq!(
        model_path(&editor.description(at(&editor, spline)).unwrap()),
        before
    );
}

// ----- 78c ---------------------------------------------------------------------------------

#[test]
fn vertex_paint_is_per_instance() {
    let (mut editor, dir) = open("paint");
    let a = editor
        .instantiate(
            &dir.join("demo_assets/models/cube.gltf"),
            Vec3::new(-12.0, 0.5, -12.0),
        )
        .unwrap();
    let a = id_of(&editor, a);
    let b = editor
        .instantiate(
            &dir.join("demo_assets/models/cube.gltf"),
            Vec3::new(-14.0, 0.5, -12.0),
        )
        .unwrap();
    let mut stroke = editor.begin_vertex_paint(at(&editor, a)).unwrap();
    // One top corner of the cube, and none of the others.
    let painted = stroke.dab(Vec3::new(-11.5, 1.0, -11.5), 0.9, [255, 0, 0, 255], 1.0);
    assert!(painted > 0);
    editor.commit_vertex_paint(&stroke).unwrap();

    let desc = editor.description(at(&editor, a)).unwrap();
    let paint: VertexPaintDesc = desc.vertex_paint.clone().unwrap();
    assert_eq!(paint.source, "models/cube.gltf");
    let file = model_path(&desc);
    assert!(file.starts_with("generated/paint/"), "{file}");
    let model = ackee_engine::asset::load_gltf(dir.join("demo_assets").join(&file)).unwrap();
    let colors = &model.primitives[0].mesh.colors;
    assert_eq!(colors.len(), paint.vertices as usize);
    assert!(colors.iter().any(|c| c[1] < 0.5), "some vertices went red");
    assert!(colors.iter().any(|c| c[1] > 0.99), "some stayed white");
    // The other instance of the model is untouched.
    assert_eq!(
        editor.description(b).unwrap().mesh,
        Some(MeshDesc::Gltf("models/cube.gltf".into()))
    );
    // A second stroke starts from the first's colours.
    let again = editor.begin_vertex_paint(at(&editor, a)).unwrap();
    assert_eq!(again.colors(), paint.colors().unwrap().as_slice());
    // Clearing brings the model back; undo brings the paint back.
    editor.clear_vertex_paint(at(&editor, a)).unwrap();
    assert_eq!(
        editor.description(at(&editor, a)).unwrap().mesh,
        Some(MeshDesc::Gltf("models/cube.gltf".into()))
    );
    editor.undo().unwrap();
    assert_eq!(
        model_path(&editor.description(at(&editor, a)).unwrap()),
        file
    );
    // Blockouts are rebuilt from their sections and are not painted.
    let wall = editor
        .create_blockout(wall_shape(), Vec3::ZERO, None)
        .unwrap();
    assert!(editor.begin_vertex_paint(wall).is_err());
}

// ----- 78d ---------------------------------------------------------------------------------

fn scatter_strokes(editor: &mut Editor) -> Vec<[f32; 3]> {
    let settings = ScatterSettings {
        asset: "models/cube.gltf".into(),
        radius: 3.0,
        count: 8,
        spacing: 0.8,
        seed: 11,
        ..Default::default()
    };
    let group = editor.scatter_group(&settings.asset).unwrap();
    let group = id_of(editor, group);
    for (dab, x) in [-14.0f32, -13.0, -12.0].into_iter().enumerate() {
        editor
            .scatter_dab(
                at(editor, group),
                Vec3::new(x, 0.0, -12.0),
                &settings,
                dab as u64,
                Some("scatter".into()),
            )
            .unwrap();
    }
    editor.end_interaction();
    let group = find(editor, "Scatter: cube");
    editor
        .children_of(group)
        .iter()
        .map(|&c| editor.description(c).unwrap().transform.translation)
        .collect()
}

#[test]
fn the_scatter_brush_lands_on_surfaces_and_replays() {
    let (mut editor, _dir) = open("scatter");
    let placed = scatter_strokes(&mut editor);
    assert!(placed.len() >= 6, "{}", placed.len());
    for p in &placed {
        // On the floor, inside the brush's reach.
        assert!(p[1].abs() < 1e-3, "{p:?}");
        assert!((p[2] + 12.0).abs() <= 3.0);
    }
    for (i, a) in placed.iter().enumerate() {
        for b in &placed[i + 1..] {
            let d = Vec3::from(*a).distance(Vec3::from(*b));
            assert!(d >= 0.8 - 1e-4, "{a:?} and {b:?} are {d} m apart");
        }
    }
    // The same strokes in a fresh editor place the same instances.
    let (mut other, _dir) = open("scatter_again");
    assert_eq!(scatter_strokes(&mut other), placed);
    // The stroke was one undo step after the group was made.
    let group = find(&editor, "Scatter: cube");
    editor
        .erase_scatter(group, Vec3::new(-13.0, 0.0, -12.0), 1.5, None)
        .unwrap();
    let left = editor.children_of(find(&editor, "Scatter: cube")).len();
    assert!(left < placed.len());
    editor.undo().unwrap();
    assert_eq!(
        editor.children_of(find(&editor, "Scatter: cube")).len(),
        placed.len()
    );
    editor.undo().unwrap();
    assert!(
        editor
            .children_of(find(&editor, "Scatter: cube"))
            .is_empty()
    );
}

#[test]
fn moving_a_pivot_keeps_the_children_in_place() {
    let (mut editor, _dir) = open("pivot");
    let crates = [find(&editor, "Crate1"), find(&editor, "Crate2")];
    editor.set_selection(crates.to_vec());
    let group = editor.group_selection().unwrap().unwrap();
    let world = |editor: &Editor| {
        editor
            .children_of(find(editor, "Group"))
            .iter()
            .map(|&c| editor.world_transform(c).unwrap().translation)
            .collect::<Vec<_>>()
    };
    let before = world(&editor);
    editor
        .move_pivot(group, Vec3::new(10.0, 2.0, -3.0))
        .unwrap();
    let group = find(&editor, "Group");
    assert_eq!(
        editor.world_transform(group).unwrap().translation,
        Vec3::new(10.0, 2.0, -3.0)
    );
    for (a, b) in before.iter().zip(world(&editor)) {
        assert!(a.distance(b) < 1e-3, "{a} vs {b}");
    }
    // A mesh's origin is its model's.
    assert!(
        editor
            .move_pivot(find(&editor, "Floor"), Vec3::ZERO)
            .is_err()
    );
}

// ----- 78e ---------------------------------------------------------------------------------

#[test]
fn a_selection_becomes_a_prefab() {
    let (mut editor, dir) = open("prefab_new");
    let a = editor
        .create_blockout(wall_shape(), Vec3::ZERO, None)
        .unwrap();
    let b = editor
        .create_blockout(wall_shape(), Vec3::new(0.0, 0.0, 4.0), None)
        .unwrap();
    let count = editor.hierarchy().len();
    editor.set_selection(vec![a, b]);
    let path = dir.join("demo_assets/prefabs/corridor.ron");
    let instance = editor.replace_selection_with_new_prefab(&path).unwrap();
    assert!(path.is_file());
    assert_eq!(
        editor.instance(instance).unwrap().prefab.as_deref(),
        Some("prefabs/corridor.ron")
    );
    // The two walls are now the prefab's children, drawn where they were.
    let walls: Vec<_> = editor.children_of(instance);
    assert_eq!(walls.len(), 2);
    let z: Vec<f32> = walls
        .iter()
        .map(|&w| editor.world_transform(w).unwrap().translation.z)
        .collect();
    assert!(
        (z[0] - 0.0).abs() < 1e-3 && (z[1] - 4.0).abs() < 1e-3,
        "{z:?}"
    );
    // One undo step back to the walls; the file goes too.
    editor.undo().unwrap();
    assert_eq!(editor.hierarchy().len(), count);
    assert!(!path.exists());
}

#[test]
fn entities_are_swapped_for_a_prefab_and_variants_are_edited_in_place() {
    let (mut editor, dir) = open("prefab_swap");
    let pickups = [find(&editor, "PickupPath1"), find(&editor, "PickupPath2")];
    let ids: Vec<_> = pickups.iter().map(|&p| editor.scene_id(p)).collect();
    editor.set_selection(pickups.to_vec());
    let crate_path = dir.join("demo_assets/prefabs/crate.ron");
    let swapped = editor.replace_selection_with_prefab(&crate_path).unwrap();
    assert_eq!(swapped.len(), 2);
    for (entity, id) in swapped.iter().zip(&ids) {
        assert_eq!(editor.scene_id(*entity), *id);
        assert_eq!(
            editor.instance(*entity).unwrap().prefab.as_deref(),
            Some("prefabs/crate.ron")
        );
    }

    // Edit one crate in the scene view, then keep the edit as a variant.
    let crate1 = find(&editor, "Crate1");
    editor
        .modify(crate1, "gold", None, |d| {
            d.material.get_or_insert_with(Default::default).metallic = 1.0;
        })
        .unwrap();
    let crate1 = find(&editor, "Crate1");
    assert!(!editor.prefab_overrides(crate1).unwrap().is_empty());
    let variant = dir.join("demo_assets/prefabs/crate_gold.ron");
    editor.save_as_variant(crate1, &variant).unwrap();
    let crate1 = find(&editor, "Crate1");
    assert!(editor.prefab_overrides(crate1).unwrap().is_empty());
    assert_eq!(
        editor
            .description(crate1)
            .unwrap()
            .material
            .unwrap()
            .metallic,
        1.0
    );
    let family = editor.prefab_variants(crate1);
    assert_eq!(family, vec!["prefabs/crate.ron", "prefabs/crate_gold.ron"]);

    // Another crate switches to the variant, and back.
    let crate2 = find(&editor, "Crate2");
    editor
        .switch_variant(crate2, "prefabs/crate_gold.ron")
        .unwrap();
    let crate2 = find(&editor, "Crate2");
    assert_eq!(
        editor
            .description(crate2)
            .unwrap()
            .material
            .unwrap()
            .metallic,
        1.0
    );
    assert!(editor.switch_variant(crate2, "prefabs/block.ron").is_err());

    // A change made in the viewport goes into the variant for every instance of it.
    editor
        .modify(crate2, "rough", None, |d| {
            d.material.get_or_insert_with(Default::default).roughness = 0.1;
        })
        .unwrap();
    let crate2 = find(&editor, "Crate2");
    assert!(editor.apply_all_overrides(crate2).unwrap() > 0);
    let crate1 = find(&editor, "Crate1");
    assert_eq!(
        editor
            .description(crate1)
            .unwrap()
            .material
            .unwrap()
            .roughness,
        0.1
    );
}
