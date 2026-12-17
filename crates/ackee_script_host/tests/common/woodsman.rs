//! Painted trees from gameplay code (`Woodsman` in the Rust probe, `CppWoodsman` in the C++
//! one): ABI 1.57, ADR 0156.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;
use ackee_terrain::foliage::{FoliageCollider, FoliageFell};
use ackee_terrain::{
    FoliageLayer, StreamingRequest, StreamingSettings, Terrain, TerrainAsset, TerrainLayer,
    TerrainStream, TerrainStreamer, TerrainTrees, TreeInstance,
};

/// A 64 m terrain at y = 2 with two trees, at (0, 0) and (8, 0), that fall to 100 kg·m/s; the
/// probe looks at one, fails to fell it with 50, fells it with 150 and is told of it.
pub fn check_woodsman(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let dir = super::workspace_root()
        .join("target/ackee-test-scratch/woodsman")
        .join(type_name.replace('.', "_"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("wood.terrain.ron");
    let tree = |x: f32| TreeInstance {
        column: 128.0 + x * 4.0,
        row: 128.0,
        yaw: 0.0,
        scale: 1.0,
        layer: 0,
    };
    let mut asset = TerrainAsset::from_heights((1, 1), vec![TerrainLayer::new("moss")], |_, _| 0);
    asset.tile_mut(0, 0).set_trees(vec![tree(0.0), tree(8.0)]);
    asset.save(&path).unwrap();
    let terrain = Terrain {
        asset: path.clone(),
        world_size: 64.0,
        height_scale: 10.0,
        layer: "default".into(),
        friction: 0.7,
        layer_friction: Vec::new(),
        load_radius: 100.0,
        tile_budget: 1,
    };
    let layout = terrain.layout(&asset.manifest);
    let settings = StreamingSettings::default();
    let mut streamer = TerrainStreamer::new(&path, asset.manifest.clone(), layout, settings);
    streamer.update(&[StreamingRequest {
        position: Vec3::ZERO,
        reach: 100.0,
        required: 100.0,
    }]);
    let mut layer = FoliageLayer::new("tree.glb");
    layer.collider = Some(FoliageCollider {
        radius: 0.25,
        height: 8.0,
    });
    layer.fell = Some(FoliageFell {
        momentum: 100.0,
        loss: None,
    });
    let ground = world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 2.0, 0.0)),
        terrain,
        TerrainStream(streamer),
        TerrainTrees::new(vec![Some(layer)]),
    ));
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "work", &[])
        .unwrap_or_else(|error| panic!("{type_name}.work: {error}"));
    let get = |name: &str| host.get_property(world, entity, type_name, name);
    for (name, value) in [
        ("has_trees", PropertyValue::Bool(true)),
        ("found", PropertyValue::I32(1)),
        ("beside", PropertyValue::Bool(false)),
        ("stands", PropertyValue::I32(0)),
        ("fell", PropertyValue::I32(1)),
        ("told", PropertyValue::I32(1)),
        ("gone", PropertyValue::Bool(true)),
        ("at", PropertyValue::Vec3([8.0, 2.0, 0.0])),
    ] {
        assert_eq!(get(name), Some(value), "{type_name}.{name}");
    }
    let Some(PropertyValue::Vec3([x, y, z])) = get("way") else {
        panic!("{type_name}.way");
    };
    assert!(
        z > 0.999 && x.abs() < 0.03 && y == 0.0,
        "{type_name}: ({x}, {y}, {z})"
    );
    let trees = world.get::<TerrainTrees>(ground).unwrap();
    assert_eq!(trees.felled().count(), 1, "{type_name}");
}
