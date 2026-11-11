//! The ABI 1.39 check both probes run (Phase 58): every 2D call from gameplay code against
//! a world with 2D physics, a tilemap, a 2D skeleton and a 2D light on the probe's entity.

use ackee_2d::skeleton::{Bone, Clip, Local, Skeleton};
use ackee_2d::tilemap::{TileLayer, Tilemap};
use ackee_2d::tileset::{AutotileRule, Terrain, TileSet};
use ackee_ecs::World;
use ackee_physics2d::{
    Body2dDesc, Collider2d, Collider2dDesc, Physics2d, RigidBody2d, Shape2dDesc,
};
use ackee_reflect::PropertyValue;
use ackee_render::two_d::{Light2d, Skeleton2d, Tilemap2d};
use ackee_scene::Transform;
use ackee_script_host::ScriptHost;

/// A floor at y = 0 owned by its own entity, and the probe's entity at (5, 2): a dynamic 2D
/// body with a box, a tilemap whose (0, 0) is tile 1, a skeleton with a `walk` clip and a 2D
/// light. `type_name`'s `play` makes every 1.39 call; both probes must report the same.
pub fn check_two_d(host: &mut ScriptHost, world: &mut World, type_name: &str) {
    let mut physics = Physics2d::default();
    let floor = world.spawn_bundle((Transform::default(),));
    physics.set_static_chains(
        floor,
        &[vec![[-50.0, -1.0], [50.0, -1.0], [50.0, 0.0], [-50.0, 0.0]]],
    );
    world.insert_resource(physics);
    let set = TileSet {
        sheet: "tiles.png".into(),
        tile_size: [16, 16],
        columns: 8,
        count: 32,
        spacing: 0,
        margin: 0,
        normal_sheet: None,
        tiles: Default::default(),
        terrains: vec![Terrain {
            name: "water".into(),
            rule: AutotileRule::Wang,
            first: 16,
        }],
    };
    let mut map = Tilemap::new("tiles.tileset.ron");
    let mut layer = TileLayer::new("ground");
    layer.set(0, 0, 1);
    map.layers.push(layer);
    let skeleton = Skeleton {
        name: "figure".into(),
        bones: vec![Bone {
            name: "root".into(),
            parent: None,
            setup: Local::default(),
            length: 0.0,
        }],
        slots: Vec::new(),
        clips: vec![Clip {
            name: "walk".into(),
            duration: 1.0,
            looping: true,
            tracks: Vec::new(),
            deforms: Vec::new(),
            events: Vec::new(),
        }],
        ik: Vec::new(),
    };
    let entity = world.spawn_bundle((
        Transform::from_xyz(5.0, 2.0, 0.0),
        RigidBody2d(Body2dDesc::default()),
        Collider2d(Collider2dDesc {
            shape: Shape2dDesc::Box {
                half_extents: [0.5, 0.5],
            },
            ..Default::default()
        }),
        Tilemap2d::new(map, set, [128, 64], None),
        Skeleton2d {
            skeleton,
            clip: None,
            seconds: 0.0,
            speed: 1.0,
            slots: Vec::new(),
            scale: 0.01,
            fired: Vec::new(),
        },
        Light2d::default(),
    ));
    // One step, so the body exists and rays see the floor.
    world.resource_scope::<Physics2d, _>(|world, physics| physics.step(world, 1.0 / 60.0));
    if let Some(state) = world.get_mut::<Tilemap2d>(entity) {
        state.dirty = false;
    }
    host.add_script(world, entity, type_name).unwrap();
    host.call_function(world, entity, type_name, "play", &[])
        .unwrap_or_else(|error| panic!("{type_name}.play: {error}"));
    let get = |name: &str| {
        host.get_property(world, entity, type_name, name)
            .unwrap_or_else(|| panic!("{type_name}.{name} missing"))
    };
    assert_eq!(get("found"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("speed"), PropertyValue::F32(3.0), "{type_name}");
    assert_eq!(get("pushed"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(
        get("hit_distance"),
        PropertyValue::F32(10.0),
        "{type_name}: down to the floor's top"
    );
    assert_eq!(
        get("hit_other"),
        PropertyValue::Bool(true),
        "{type_name}: the floor's owner"
    );
    assert_eq!(
        get("moved"),
        PropertyValue::Bool(false),
        "{type_name}: not a 2D character"
    );
    assert_eq!(get("tile"), PropertyValue::I32(1), "{type_name}");
    assert_eq!(get("empty"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("tile_set"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(
        get("terrain"),
        PropertyValue::I32(16),
        "{type_name}: a lone water cell"
    );
    assert_eq!(get("played"), PropertyValue::Bool(true), "{type_name}");
    assert_eq!(get("lit"), PropertyValue::Bool(true), "{type_name}");
    let state = world.get::<Tilemap2d>(entity).unwrap();
    assert_eq!(state.map.layer("ground").unwrap().get(1, 0), 2);
    assert!(state.changed(), "{type_name}: the map is drawn again");
    assert_eq!(
        world.get::<Skeleton2d>(entity).unwrap().clip.as_deref(),
        Some("walk")
    );
    assert_eq!(world.get::<Light2d>(entity).unwrap().radius, 7.0);
}
