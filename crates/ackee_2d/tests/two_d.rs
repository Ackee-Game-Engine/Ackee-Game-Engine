//! Phase 58's done-when checks for the 2D data: autotiling picks the reference tiles, a
//! skeletal clip matches its reference poses, and a map's chains and grid agree with its tiles.

use ackee_2d::autotile::{self, BLOB_MASKS, E, N, NE, NW, S, SE, SW, W};
use ackee_2d::chains;
use ackee_2d::navgrid::NavGrid;
use ackee_2d::skeleton::Skeleton;
use ackee_2d::tilemap::{TileLayer, Tilemap};
use ackee_2d::tileset::{AutotileRule, Terrain, TileCollision, TileInfo, TileSet};

fn set() -> TileSet {
    let mut set = TileSet {
        sheet: "tiles.png".into(),
        tile_size: [16, 16],
        columns: 16,
        count: 128,
        spacing: 0,
        margin: 0,
        normal_sheet: None,
        tiles: Default::default(),
        terrains: vec![
            Terrain {
                name: "grass".into(),
                rule: AutotileRule::Blob,
                first: 0,
            },
            Terrain {
                name: "water".into(),
                rule: AutotileRule::Wang,
                first: 64,
            },
        ],
    };
    for tile in 0..47 {
        set.tiles.insert(
            tile,
            TileInfo {
                collision: TileCollision::Full,
                ..Default::default()
            },
        );
    }
    set.validate().unwrap();
    set
}

#[test]
fn painting_a_terrain_picks_the_reference_tiles() {
    let set = set();
    let mut layer = TileLayer::new("ground");
    // A 3 × 3 block, painted one cell at a time in a scattered order.
    for (x, y) in [
        (1, 1),
        (0, 0),
        (2, 2),
        (0, 2),
        (2, 0),
        (1, 0),
        (0, 1),
        (2, 1),
        (1, 2),
    ] {
        layer.paint_terrain(&set, "grass", x, y).unwrap();
    }
    let tile = |mask: u8| BLOB_MASKS.iter().position(|&m| m == mask).unwrap() as u16;
    // The reference: each cell's tile is the blob index of its reduced neighbour mask.
    assert_eq!(layer.get(1, 1), 46, "the centre is surrounded");
    assert_eq!(layer.get(0, 0), tile(E | SE | S), "top-left corner");
    assert_eq!(layer.get(1, 0), tile(E | SE | S | SW | W), "top edge");
    assert_eq!(layer.get(2, 2), tile(N | W | NW), "bottom-right corner");
    assert_eq!(layer.get(0, 1), tile(N | NE | E | SE | S), "left edge");
    // Erasing the centre turns its neighbours' inner corners.
    layer.erase(&set, 1, 1);
    assert_eq!(layer.get(1, 0), tile(E | W), "the top edge loses its south");
    assert_eq!(layer.get(0, 0), tile(E | S));
    // Every tile is the one a full re-tile chooses.
    let before = layer.clone();
    layer.retile_all(&set);
    assert_eq!(layer, before);
    // Wang: a plus sign.
    let mut water = TileLayer::new("water");
    for (x, y) in [(5, 4), (4, 5), (5, 5), (6, 5), (5, 6)] {
        water.paint_terrain(&set, "water", x, y).unwrap();
    }
    assert_eq!(water.get(5, 5), 64 + 15);
    assert_eq!(water.get(5, 4), 64 + u16::from(autotile::wang(S)));
    assert_eq!(water.get(4, 5), 64 + u16::from(autotile::wang(E)));
}

#[test]
fn a_maps_chains_and_grid_follow_its_tiles() {
    let set = set();
    let mut map = Tilemap::new("tiles.tileset.ron");
    let mut ground = TileLayer::new("ground");
    ground.collision = true;
    ground.navigation = true;
    // A floor, a wall and a floating block, on an open map.
    ground.rect((0, 9), (19, 9), 46);
    ground.rect((8, 4), (8, 8), 46);
    ground.rect((14, 3), (15, 4), 46);
    ground.rect((0, 0), (0, 0), 46);
    map.layers.push(ground);
    map.validate(&set).unwrap();
    let layer = map.layer("ground").unwrap();
    let solid = |x: i32, y: i32| *set.collision(layer.get(x, y)) == TileCollision::Full;
    let chains = chains::chains(layer.cells().map(|(x, y, _)| (x, y)), solid);
    assert_eq!(
        chains.len(),
        3,
        "floor and wall are one chain; the block and the corner two more"
    );
    let area: i64 = chains.iter().map(chains::signed_area).sum();
    assert_eq!(area, layer.cells().count() as i64);
    let grid = NavGrid::from_tilemap(&map, &set);
    assert!(!grid.is_walkable(8, 6));
    let path = grid.path((2, 8), (12, 8)).unwrap();
    assert!(
        path.iter().any(|&(x, y)| x == 8 && y < 4),
        "over the wall: {path:?}"
    );
}

/// A DragonBones file with an arm on a shoulder: the arm swings 90° over a second, and the
/// shoulder moves 10 px right.
const ARM: &str = r#"{
    "frameRate": 10,
    "name": "arm",
    "version": "5.5",
    "armature": [{
        "type": "Armature",
        "frameRate": 10,
        "name": "figure",
        "bone": [
            {"name": "root"},
            {"name": "shoulder", "parent": "root", "transform": {"x": 0, "y": -20}},
            {"name": "arm", "parent": "shoulder", "transform": {"x": 10, "y": 0}}
        ],
        "slot": [{"name": "arm_image", "parent": "arm"}],
        "skin": [{"slot": [{"name": "arm_image", "display": [{"name": "arm.png", "transform": {"x": 5}}]}]}],
        "animation": [{
            "duration": 10,
            "playTimes": 0,
            "name": "swing",
            "bone": [
                {"name": "arm", "rotateFrame": [
                    {"duration": 10, "tweenEasing": 0, "rotate": 0},
                    {"duration": 0, "rotate": -90}
                ]},
                {"name": "shoulder", "translateFrame": [
                    {"duration": 5, "x": 0, "y": 0},
                    {"duration": 5, "x": 10, "y": 0}
                ]}
            ]
        }]
    }]
}"#;

fn close(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
}

#[test]
fn a_skeletal_clip_matches_its_reference_poses() {
    let skeleton = Skeleton::from_dragonbones(ARM).unwrap();
    assert_eq!(skeleton.bones.len(), 3);
    let clip = skeleton.clip("swing").unwrap();
    assert!((clip.duration - 1.0).abs() < 1e-6 && clip.looping);
    let arm = skeleton.bone("arm").unwrap();
    let at = |seconds: f32| {
        let world = skeleton.world_pose(&skeleton.local_pose(Some(clip), seconds));
        let m = world[arm];
        // Where the arm bone is, and where the end of its image's offset is.
        let tip = [m[0] * 5.0 + m[4], m[1] * 5.0 + m[5]];
        ([m[4], m[5]], tip)
    };
    // The setup: shoulder 20 px up (DragonBones' -20 y, turned up), arm 10 px right of it.
    let (origin, tip) = at(0.0);
    assert!(close(origin, [10.0, 20.0]), "{origin:?}");
    assert!(close(tip, [15.0, 20.0]), "{tip:?}");
    // Half way: the arm has turned 45° up (DragonBones' -90° is counter-clockwise on
    // screen), and the shoulder has stepped right (a held key, not tweened).
    let (origin, tip) = at(0.5);
    assert!(close(origin, [20.0, 20.0]), "{origin:?}");
    let r = std::f32::consts::FRAC_PI_4;
    assert!(
        close(tip, [20.0 + 5.0 * r.cos(), 20.0 + 5.0 * r.sin()]),
        "{tip:?}"
    );
    // Just short of the end: almost straight up.
    let (_, tip) = at(0.999);
    assert!(
        (tip[0] - 20.0).abs() < 0.02 && (tip[1] - 25.0).abs() < 0.02,
        "{tip:?}"
    );
    // A slot's image is placed on its bone.
    let world = skeleton.world_pose(&skeleton.local_pose(None, 0.0));
    let slots = skeleton.slot_transforms(&world);
    assert_eq!(slots.len(), 1);
    assert_eq!(skeleton.slots[0].image.as_deref(), Some("arm.png"));
    assert!(close([slots[0].1[4], slots[0].1[5]], [15.0, 20.0]));
}

/// A DragonBones file with a leg reaching for a target by two-bone IK, a head pointing at it
/// by one-bone IK, a tail turned along a curve and eased, a flag mesh that waves by deform
/// frames, a skinned mesh over the leg, and events (Phase 58d). Coordinates are DragonBones':
/// y down.
const LEG: &str = r#"{
    "frameRate": 10,
    "name": "leg",
    "version": "5.5",
    "armature": [{
        "type": "Armature",
        "frameRate": 10,
        "name": "creature",
        "bone": [
            {"name": "root"},
            {"name": "thigh", "parent": "root", "length": 10},
            {"name": "shin", "parent": "thigh", "length": 10, "transform": {"x": 10}},
            {"name": "target", "parent": "root", "transform": {"x": 10, "y": -10}},
            {"name": "head", "parent": "root", "transform": {"x": -10}},
            {"name": "tail", "parent": "root", "transform": {"x": -20}}
        ],
        "slot": [
            {"name": "flag", "parent": "root"},
            {"name": "skin", "parent": "thigh"}
        ],
        "ik": [
            {"name": "leg", "bone": "shin", "target": "target", "chain": 1, "bendPositive": true},
            {"name": "look", "bone": "head", "target": "target"}
        ],
        "skin": [{"slot": [
            {"name": "flag", "display": [{
                "type": "mesh", "name": "flag", "transform": {"x": 5},
                "vertices": [0, 0, 10, 0, 10, -10, 0, -10],
                "uvs": [0, 1, 1, 1, 1, 0, 0, 0],
                "triangles": [0, 1, 2, 0, 2, 3]
            }]},
            {"name": "skin", "display": [{
                "type": "mesh", "name": "skin",
                "vertices": [0, 0, 10, 0, 20, 0],
                "uvs": [0, 0, 0.5, 0, 1, 0],
                "triangles": [0, 1, 2],
                "slotPose": [1, 0, 0, 1, 0, 0],
                "bonePose": [1, 1, 0, 0, 1, 0, 0, 2, 1, 0, 0, 1, 10, 0],
                "weights": [1, 1, 1.0, 2, 1, 0.5, 2, 0.5, 1, 2, 1.0]
            }]}
        ]}],
        "animation": [
            {
                "duration": 10, "playTimes": 1, "name": "reach",
                "bone": [
                    {"name": "target", "translateFrame": [
                        {"duration": 10, "tweenEasing": 0, "x": 0, "y": 0},
                        {"duration": 0, "x": 20, "y": 10}
                    ]},
                    {"name": "tail", "rotateFrame": [
                        {"duration": 10, "curve": [0.5, 0, 0.5, 1], "rotate": 0},
                        {"duration": 0, "rotate": -90}
                    ], "scaleFrame": [
                        {"duration": 10, "tweenEasing": 1, "x": 1, "y": 1},
                        {"duration": 0, "x": 3, "y": 1}
                    ]}
                ],
                "frame": [
                    {"duration": 5},
                    {"duration": 5, "events": [{"name": "step", "ints": [3], "bone": "shin"}], "sound": "thud"}
                ]
            },
            {
                "duration": 10, "playTimes": 0, "name": "wave",
                "ffd": [{"name": "flag", "slot": "flag", "frame": [
                    {"duration": 10, "tweenEasing": 0},
                    {"duration": 0, "offset": 4, "vertices": [0, -5]}
                ]}],
                "frame": [{"duration": 10, "event": "flap"}]
            }
        ]
    }]
}"#;

/// Where a bone is and where its x axis points (degrees, counter-clockwise).
fn bone_at(world: &[ackee_2d::skeleton::Affine], bone: usize) -> ([f32; 2], f32) {
    let m = world[bone];
    ([m[4], m[5]], m[1].atan2(m[0]).to_degrees())
}

#[test]
fn ik_bends_a_leg_to_its_target_and_points_a_head_at_it() {
    let skeleton = Skeleton::from_dragonbones(LEG).unwrap();
    let [thigh, shin, target, head] =
        ["thigh", "shin", "target", "head"].map(|b| skeleton.bone(b).unwrap());
    assert_eq!(skeleton.ik.len(), 2);
    assert_eq!(skeleton.bones[shin].length, 10.0);
    // The target is 10 px up and 10 right of the hip, and the leg is two bones of 10: bent
    // clockwise, the thigh stays level and the shin points straight up, its tip on the target.
    let world = skeleton.pose(None, 0.0);
    assert!(close(bone_at(&world, target).0, [10.0, 10.0]));
    let (hip, thigh_angle) = bone_at(&world, thigh);
    assert!(
        close(hip, [0.0, 0.0]) && thigh_angle.abs() < 1e-3,
        "{thigh_angle}"
    );
    let (knee, shin_angle) = bone_at(&world, shin);
    assert!(close(knee, [10.0, 0.0]), "{knee:?}");
    assert!((shin_angle - 90.0).abs() < 1e-3, "{shin_angle}");
    let m = world[shin];
    assert!(close(
        [m[0] * 10.0 + m[4], m[1] * 10.0 + m[5]],
        [10.0, 10.0]
    ));
    // The head, 10 px left of the hip, points at the target: atan2(10, 20).
    let (_, head_angle) = bone_at(&world, head);
    assert!(
        (head_angle - 10f32.atan2(20.0).to_degrees()).abs() < 1e-3,
        "{head_angle}"
    );

    // Bent the other way, the knee is above the hip and the shin level.
    let mut other = skeleton.clone();
    other.ik[0].bend_positive = false;
    let world = other.pose(None, 0.0);
    let (knee, shin_angle) = bone_at(&world, shin);
    assert!(close(knee, [0.0, 10.0]), "{knee:?}");
    assert!(shin_angle.abs() < 1e-3, "{shin_angle}");

    // At the clip's end the target is out of reach (30 px right, level with the hip): the
    // leg lies straight toward it.
    let clip = skeleton.clip("reach").unwrap();
    assert!(!clip.looping);
    let world = skeleton.pose(Some(clip), 1.0);
    assert!(close(bone_at(&world, target).0, [30.0, 0.0]));
    assert!(bone_at(&world, thigh).1.abs() < 1e-3);
    let (knee, shin_angle) = bone_at(&world, shin);
    assert!(close(knee, [10.0, 0.0]) && shin_angle.abs() < 1e-3);

    // Half the weight takes half the turn of a lone bone.
    let mut half = skeleton.clone();
    half.ik[1].weight = 0.5;
    let (_, angle) = bone_at(&half.pose(None, 0.0), head);
    assert!(
        (angle - 0.5 * 10f32.atan2(20.0).to_degrees()).abs() < 1e-3,
        "{angle}"
    );
}

#[test]
fn curves_and_easing_shape_a_tween() {
    let skeleton = Skeleton::from_dragonbones(LEG).unwrap();
    let clip = skeleton.clip("reach").unwrap();
    let tail = skeleton.bone("tail").unwrap();
    // The reference: the curve (0,0) (0.5,0) (0.5,1) (1,1) solved for x in f64.
    let reference = |x: f64| {
        let curve = |t: f64| {
            let u = 1.0 - t;
            (
                1.5 * u * u * t + 1.5 * u * t * t + t * t * t,
                3.0 * u * t * t + t * t * t,
            )
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..60 {
            let mid = 0.5 * (low + high);
            if curve(mid).0 < x {
                low = mid;
            } else {
                high = mid;
            }
        }
        curve(low).1
    };
    for seconds in [0.0f32, 0.1, 0.25, 0.5, 0.8, 0.95] {
        let local = skeleton.local_pose(Some(clip), seconds)[tail];
        let expected = 90.0 * reference(f64::from(seconds)) as f32;
        assert!(
            (local.rotation.to_degrees() - expected).abs() < 1e-3,
            "at {seconds}: {} against {expected}",
            local.rotation.to_degrees()
        );
        // `tweenEasing: 1` eases out fully: 1 - (1 - p)^2 of the way.
        let p = seconds;
        let eased = 1.0 + 2.0 * (1.0 - (1.0 - p) * (1.0 - p));
        assert!((local.scale[0] - eased).abs() < 1e-4, "at {seconds}");
    }
    // Symmetric, so half way is half the turn; a quarter of the time is well short of it.
    let at = |s: f32| {
        skeleton.local_pose(Some(clip), s)[tail]
            .rotation
            .to_degrees()
    };
    assert!((at(0.5) - 45.0).abs() < 1e-3);
    assert!(at(0.25) < 10.0, "{}", at(0.25));
}

#[test]
fn meshes_follow_their_slots_bones_and_deform_frames() {
    let skeleton = Skeleton::from_dragonbones(LEG).unwrap();
    let flag = skeleton
        .slots
        .iter()
        .position(|s| s.name == "flag")
        .unwrap();
    let skin = skeleton
        .slots
        .iter()
        .position(|s| s.name == "skin")
        .unwrap();
    let mesh = skeleton.slots[flag].mesh.as_ref().unwrap();
    assert_eq!((mesh.vertices.len(), mesh.triangles.len()), (4, 6));
    assert_eq!(mesh.uvs[2], [1.0, 0.0]);
    assert_eq!(skeleton.slots[flag].image.as_deref(), Some("flag"));

    // The flag, on the root, offset 5 right by its display: a square above the hip.
    let setup = skeleton.world_pose(&skeleton.local_pose(None, 0.0));
    let square = skeleton.mesh_vertices(flag, &setup, None).unwrap();
    let expected = [[5.0, 0.0], [15.0, 0.0], [15.0, 10.0], [5.0, 10.0]];
    for (got, want) in square.iter().zip(expected) {
        assert!(close(*got, want), "{got:?} against {want:?}");
    }
    // Waving: its third vertex rises 5 px over the clip, linearly.
    let wave = skeleton.clip("wave").unwrap();
    let deform = skeleton.deform(Some(wave), 0.5, flag).unwrap();
    assert_eq!(deform.len(), 8);
    let bent = skeleton.mesh_vertices(flag, &setup, Some(&deform)).unwrap();
    assert!(close(bent[2], [15.0, 12.5]), "{:?}", bent[2]);
    assert!(close(bent[0], [5.0, 0.0]));
    assert_eq!(skeleton.deform(Some(wave), 0.5, skin), None);

    // The skinned mesh: at the setup pose (no IK) it lies along the leg as authored.
    let skinned = skeleton.mesh_vertices(skin, &setup, None).unwrap();
    for (got, want) in skinned.iter().zip([[0.0, 0.0], [10.0, 0.0], [20.0, 0.0]]) {
        assert!(close(*got, want), "{got:?} against {want:?}");
    }
    // Posed by IK, its last vertex goes with the shin, up to the target, and the middle one,
    // half on each bone, stays at the knee.
    let posed = skeleton.pose(None, 0.0);
    let skinned = skeleton.mesh_vertices(skin, &posed, None).unwrap();
    assert!(close(skinned[2], [10.0, 10.0]), "{:?}", skinned[2]);
    assert!(close(skinned[1], [10.0, 0.0]), "{:?}", skinned[1]);
}

#[test]
fn clip_events_fire_once_each_time_they_pass() {
    use ackee_2d::skeleton::EventKind;
    let skeleton = Skeleton::from_dragonbones(LEG).unwrap();
    let reach = skeleton.clip("reach").unwrap();
    assert!(reach.events_between(0.0, 0.5).is_empty());
    let names: Vec<(&str, EventKind)> = reach
        .events_between(0.4, 0.6)
        .iter()
        .map(|e| (e.name.as_str(), e.kind))
        .collect();
    assert_eq!(
        names,
        [("step", EventKind::Event), ("thud", EventKind::Sound)]
    );
    let step = &reach.events[0];
    assert_eq!((step.time, step.ints.as_slice()), (0.5, &[3][..]));
    assert_eq!(step.bone, skeleton.bone("shin"));
    // A clip that does not loop passes them once.
    assert!(reach.events_between(0.6, 5.0).is_empty());
    // A looping clip's event comes round every loop: at 0, then at 1 and 2 seconds.
    let wave = skeleton.clip("wave").unwrap();
    assert_eq!(wave.events_between(0.0, 0.1).len(), 1);
    assert_eq!(wave.events_between(0.1, 0.9).len(), 0);
    assert_eq!(wave.events_between(0.95, 2.05).len(), 2);
}
