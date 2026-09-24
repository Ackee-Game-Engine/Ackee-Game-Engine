//! Wind zones in a running world: what the field answers at a point, and what a cape and a
//! head of hair do when the answer is not the same everywhere.
//!
//! The field itself is arithmetic and is checked as arithmetic -- a box, a sphere, a rotated
//! entity, a fan on top of a gale. The two simulations are checked the way the hair and cloth
//! tests check them: spawn the thing, step it for a couple of seconds and look at where it
//! ended up against the same run in still air. All of it headless, which is the CPU path, which
//! is the path that repeats.

use std::path::{Path, PathBuf};

use ackee_character::ackhair::{self, Groom};
use ackee_engine::asset::test_human::{TestHumanOptions, test_human};
use ackee_engine::asset::{ModelData, export_glb};
use ackee_engine::cloth::ClothSimulation;
use ackee_engine::core::{FixedTime, math::Vec3};
use ackee_engine::game::spawn_scene;
use ackee_engine::hair::{HairSimulation, grooms_of};
use ackee_engine::prelude::*;
use ackee_engine::scene::format::{SceneFile, WindZoneShapeDesc};
use ackee_engine::wind::{WindField, WindZone, update_wind_field, wind_at};

/// The fixed step every test runs at, which is the engine's own.
const STEP: f32 = 1.0 / 60.0;
/// Points a groom's strands are resampled to, as the renderer defines it.
const POINTS: usize = ackee_engine::render::HAIR_POINTS;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/wind")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("hair")).unwrap();
    std::fs::write(dir.join("models/human.glb"), export_glb(&human())).unwrap();
    std::fs::write(dir.join("models/cape.glb"), export_glb(&cape())).unwrap();
    dir
}

/// The figure, coarse: these tests count centimetres, not triangles.
fn human() -> ModelData {
    test_human(TestHumanOptions {
        joints: 150,
        segments: 4,
        ..Default::default()
    })
}

/// A cape: a square metre of cloth with no skeleton, pinned along its top edge and free at the
/// bottom, exactly as `tests/cloth.rs` builds its flag. Nothing but the wind acts on it, which
/// is what makes "it streamed downwind" a statement about the wind.
fn cape() -> ModelData {
    const CELLS: u32 = 8;
    let mut mesh = MeshData::default();
    for row in 0..=CELLS {
        for column in 0..=CELLS {
            let at = |v: u32| v as f32 / CELLS as f32;
            mesh.positions.push([at(column) - 0.5, -at(row), 0.0]);
            mesh.normals.push([0.0, 0.0, 1.0]);
            mesh.uvs.push([at(column), at(row)]);
            mesh.cloth.push(at(row));
        }
    }
    let stride = CELLS + 1;
    for row in 0..CELLS {
        for column in 0..CELLS {
            let a = row * stride + column;
            mesh.indices.extend_from_slice(&[
                a,
                a + 1,
                a + stride,
                a + 1,
                a + stride + 1,
                a + stride,
            ]);
        }
    }
    ModelData {
        primitives: vec![ackee_engine::asset::Primitive {
            mesh,
            material: None,
            transform: Mat4::IDENTITY.to_cols_array_2d(),
            name: Some("Cape".into()),
            variant_materials: Vec::new(),
        }],
        ..Default::default()
    }
}

/// A ring of sixteen strands standing out from the figure's head, as `tests/hair.rs` grows it.
fn ring() -> Groom {
    let skeleton = human().skeleton.expect("the figure is skinned");
    let head = skeleton.joint_index("head").expect("a head joint");
    let centre = skeleton.inverse_bind[head].inverse().w_axis.truncate();
    let mut groom = Groom {
        name: "ring".into(),
        children: 2,
        ..Default::default()
    };
    for strand in 0..16u32 {
        let angle = strand as f32 / 16.0 * std::f32::consts::TAU;
        let out = Vec3::new(angle.cos(), 0.35, angle.sin()).normalize();
        groom.first_point.push(groom.positions.len() as u32);
        for k in 0..POINTS {
            groom
                .positions
                .push((centre + out * (0.1 + k as f32 * 0.03)).to_array());
        }
    }
    groom
}

/// Writes the ring and a character file wearing it.
fn write_hero(dir: &Path) {
    std::fs::write(dir.join("hair/ring.ackhair"), ackhair::encode(&ring())).unwrap();
    std::fs::write(
        dir.join("hero.character.ron"),
        "(model: \"models/human.glb\", hair: [(groom: \"hair/ring.ackhair\", joint: \"head\")])",
    )
    .unwrap();
}

fn world_with(dir: &Path, scene: &str) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    world.insert_resource(FixedTime::default());
    spawn_scene(&mut world, &file, dir).unwrap();
    update_wind_field(&mut world);
    world
}

/// One fixed tick of the parts of the schedule these tests care about, in the order the
/// schedule runs them: the animators sample, the field is rebuilt, then hair and cloth read it.
fn step(world: &mut World) {
    ackee_engine::animation::update_animations_fixed(world, STEP);
    update_wind_field(world);
    ackee_engine::hair::update_hair(world);
    ackee_engine::cloth::update_cloth(world);
}

fn named(world: &World, name: &str) -> Entity {
    world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, n)| n.0 == name)
        .map(|(e, _)| e)
        .unwrap_or_else(|| panic!("no entity named {name}"))
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.distance(b) < 1e-4
}

/// (a) A zone replaces the global wind inside its box, leaves it alone outside, and blends
/// across the falloff in between.
#[test]
fn a_wind_zone_replaces_the_global_wind_inside_its_box_and_blends_at_the_edge() {
    let dir = scratch("box");
    let world = world_with(
        &dir,
        r#"(environment: (wind: Some((10.0, 0.0, 0.0))), entities: [(
            name: Some("Lee"),
            wind_zone: Some((shape: Box, size: (5.0, 5.0, 5.0), wind: (0.0, 0.0, -8.0),
                             falloff: 2.0)),
        )])"#,
    );
    let shelter = Vec3::new(0.0, 0.0, -8.0);
    let gale = Vec3::new(10.0, 0.0, 0.0);

    // Well inside: the zone, whole.
    assert!(close(wind_at(&world, Vec3::ZERO), shelter));
    assert!(close(wind_at(&world, Vec3::new(2.5, 1.0, -2.5)), shelter));
    // Outside, by a metre and by a hundred: the gale, untouched.
    assert!(close(wind_at(&world, Vec3::new(6.0, 0.0, 0.0)), gale));
    assert!(close(wind_at(&world, Vec3::new(400.0, 0.0, 0.0)), gale));
    // Exactly on the face: the ramp has run out, so the gale.
    assert!(close(wind_at(&world, Vec3::new(5.0, 0.0, 0.0)), gale));
    // Half way through the two-metre ramp: half of each.
    assert!(
        close(
            wind_at(&world, Vec3::new(4.0, 0.0, 0.0)),
            gale.lerp(shelter, 0.5)
        ),
        "{:?}",
        wind_at(&world, Vec3::new(4.0, 0.0, 0.0)),
    );
    // And the ramp is a ramp: monotone from the face inwards.
    let mut previous = f32::NEG_INFINITY;
    for step in 0..=20 {
        let x = 5.0 - step as f32 * 0.25;
        let towards = -wind_at(&world, Vec3::new(x, 0.0, 0.0)).z;
        assert!(towards >= previous - 1e-5, "at x = {x}: {towards}");
        previous = towards;
    }
}

/// The zone is placed like everything else in a scene: turned with its entity, scaled with it,
/// and blowing in its own frame so that turning a vent turns its draught.
#[test]
fn a_zone_is_turned_and_scaled_by_the_entity_it_sits_on() {
    let dir = scratch("placed");
    let world = world_with(
        &dir,
        r#"(entities: [(
            name: Some("Vent"),
            transform: (translation: (20.0, 0.0, 0.0), rotation: (0.0, 90.0, 0.0),
                        scale: (2.0, 1.0, 1.0)),
            wind_zone: Some((shape: Box, size: (1.0, 1.0, 4.0), wind: (0.0, 0.0, -6.0),
                             falloff: 0.0)),
        )])"#,
    );
    // Yaw of 90° turns local -Z into world -X... and the local X half-extent of 1, scaled by
    // two, reaches two metres along the *world* Z the yaw put it on.
    let inside = Vec3::new(20.0, 0.0, 0.0);
    assert!(close(wind_at(&world, inside), Vec3::new(-6.0, 0.0, 0.0)));
    assert!(close(
        wind_at(&world, Vec3::new(20.0, 0.0, 1.5)),
        Vec3::new(-6.0, 0.0, 0.0)
    ));
    assert!(close(
        wind_at(&world, Vec3::new(20.0, 0.0, 3.0)),
        Vec3::ZERO
    ));
    // The long axis, four metres of it, runs along world X after the yaw.
    assert!(close(
        wind_at(&world, Vec3::new(23.5, 0.0, 0.0)),
        Vec3::new(-6.0, 0.0, 0.0)
    ));
    assert!(close(
        wind_at(&world, Vec3::new(25.0, 0.0, 0.0)),
        Vec3::ZERO
    ));
}

/// A sphere is a shape too, an additive zone adds rather than replaces, and where two shelters
/// overlap the stronger one wins instead of the two of them piling up.
#[test]
fn spheres_add_and_the_strongest_shelter_wins() {
    let dir = scratch("blend");
    let world = world_with(
        &dir,
        r#"(environment: (wind: Some((10.0, 0.0, 0.0))), entities: [
            (name: Some("Fan"), transform: (translation: (0.0, 0.0, 0.0)),
             wind_zone: Some((shape: Sphere, radius: 3.0, wind: (0.0, 5.0, 0.0),
                              falloff: 0.0, additive: true))),
            (name: Some("Barn"), transform: (translation: (0.0, 0.0, 0.0)),
             wind_zone: Some((shape: Box, size: (6.0, 6.0, 6.0), wind: (1.0, 0.0, 0.0),
                              falloff: 0.0))),
            (name: Some("Corner"), transform: (translation: (0.0, 0.0, 0.0)),
             wind_zone: Some((shape: Box, size: (6.0, 6.0, 6.0), wind: (2.0, 0.0, 0.0),
                              falloff: 0.0))),
        ])"#,
    );
    // Inside the sphere: one of the two identical-weight shelters replaces the gale (the tie
    // goes to the earlier entity, which is the barn), and the fan's lift is added on top.
    assert!(close(wind_at(&world, Vec3::ZERO), Vec3::new(1.0, 5.0, 0.0)));
    // Outside the sphere, still in the shelters: no lift, and still only one shelter's worth.
    assert!(close(
        wind_at(&world, Vec3::new(4.0, 0.0, 0.0)),
        Vec3::new(1.0, 0.0, 0.0)
    ));
    // Outside everything: the gale.
    assert!(close(
        wind_at(&world, Vec3::new(9.0, 0.0, 0.0)),
        Vec3::new(10.0, 0.0, 0.0)
    ));

    // And the field is what the section asked for, read back as a component.
    let fan = world.get::<WindZone>(named(&world, "Fan")).expect("a zone");
    assert_eq!(fan.shape, WindZoneShapeDesc::Sphere);
    assert!(fan.additive);
    assert_eq!(fan.radius, 3.0);
    assert_eq!(world.resource::<WindField>().unwrap().zones().len(), 3);
}

/// A scene with no zones at all answers the global wind everywhere, which is what every scene
/// written before this milestone is.
#[test]
fn a_world_without_zones_is_the_one_global_wind() {
    let dir = scratch("none");
    let world = world_with(
        &dir,
        r#"(environment: (wind: Some((3.0, 0.0, -1.0))), entities: [])"#,
    );
    assert!(world.resource::<WindField>().unwrap().zones().is_empty());
    assert_eq!(wind_at(&world, Vec3::ZERO), Vec3::new(3.0, 0.0, -1.0));
    assert_eq!(wind_at(&world, Vec3::splat(1e4)), Vec3::new(3.0, 0.0, -1.0));
}

/// The section survives a round trip through the scene file, so the editor and
/// `capture_scene` keep it.
#[test]
fn the_section_round_trips_through_a_scene_file() {
    let dir = scratch("round-trip");
    let text = r#"(entities: [(
        name: Some("Vent"),
        wind_zone: Some((shape: Sphere, radius: 2.5, wind: (0.0, 4.0, 0.0), falloff: 0.5,
                         additive: true)),
    )])"#;
    let file = SceneFile::parse(text, &dir.join("level.ron")).unwrap();
    let written = file.to_ron();
    assert!(written.contains("wind_zone"), "{written}");
    let again = SceneFile::parse(&written, &dir.join("level.ron")).unwrap();
    assert_eq!(again.entities[0].wind_zone, file.entities[0].wind_zone);

    // And a scene that has no zone still writes no `wind_zone` key at all.
    let plain =
        SceneFile::parse(r#"(entities: [(name: Some("Box"))])"#, &dir.join("l.ron")).unwrap();
    let written = plain.to_ron();
    assert!(!written.contains("wind_zone"), "{written}");
}

/// The centroid of a cape after two seconds of wind.
fn cape_centroid(world: &World, entity: Entity) -> Vec3 {
    let cloth = world.get::<ClothSimulation>(entity).expect("a simulation");
    let points = cloth.positions();
    points.iter().copied().sum::<Vec3>() / points.len() as f32
}

/// (b) A cape streams downwind, and a zone blowing the other way at the cape's own position
/// streams it the other way -- the same gale, the same cape, the local wind reversed.
///
/// The cape hangs in the XY plane, so the wind blows along Z: cloth catches the wind on its
/// faces (`normal · wind`), and a gale edge-on to a sheet does nothing to it.
#[test]
fn a_cape_streams_downwind_and_a_zone_turns_it_round() {
    let dir = scratch("cape");
    const CAPE: &str = r#"(name: Some("Cape"), transform: (translation: (0.0, 3.0, 0.0)),
         mesh: Some(Gltf("models/cape.glb")),
         cloth: Some((params: (max_distance: 0.5))))"#;
    let run = |scene: &str| {
        let mut world = world_with(&dir, scene);
        let cape = named(&world, "Cape");
        for _ in 0..120 {
            step(&mut world);
        }
        cape_centroid(&world, cape)
    };

    let still = run(&format!("(entities: [{CAPE}])"));
    let blown = run(&format!(
        "(environment: (wind: Some((0.0, 0.0, 20.0))), entities: [{CAPE}])"
    ));
    assert!(
        blown.z > still.z + 0.05,
        "the cape streams downwind: still {still}, blown {blown}",
    );

    // The same gale, and a zone over the cape that blows the other way.
    let against = run(&format!(
        r#"(environment: (wind: Some((0.0, 0.0, 20.0))), entities: [{CAPE}, (
            name: Some("Downdraught"),
            transform: (translation: (0.0, 3.0, 0.0)),
            wind_zone: Some((shape: Box, size: (8.0, 8.0, 8.0), wind: (0.0, 0.0, -20.0),
                             falloff: 1.0)),
        )])"#
    ));
    assert!(
        against.z < still.z - 0.05,
        "and the zone turns it round: still {still}, against {against}",
    );
    assert!(
        against.z < blown.z - 0.1,
        "the two are opposite: blown {blown}, against {against}",
    );

    // A zone the cape is nowhere near leaves the gale alone.
    let elsewhere = run(&format!(
        r#"(environment: (wind: Some((0.0, 0.0, 20.0))), entities: [{CAPE}, (
            name: Some("Elsewhere"),
            transform: (translation: (300.0, 0.0, 0.0)),
            wind_zone: Some((shape: Box, size: (8.0, 8.0, 8.0), wind: (0.0, 0.0, -20.0),
                             falloff: 1.0)),
        )])"#
    ));
    assert!(close(elsewhere, blown), "{elsewhere} is not {blown}");
}

/// (c) Hair guides lean downwind, and into a zone rather than into the global wind.
#[test]
fn hair_guides_lean_into_the_local_wind() {
    let dir = scratch("hair");
    write_hero(&dir);
    let run = |scene: &str| {
        let mut world = world_with(&dir, scene);
        let hero = named(&world, "Hero");
        let groom = grooms_of(&world, hero)[0];
        for _ in 0..120 {
            step(&mut world);
        }
        let sim = world.get::<HairSimulation>(groom).unwrap();
        let tips: Vec<Vec3> = (0..sim.guide_count())
            .map(|guide| sim.positions()[guide * POINTS + POINTS - 1])
            .collect();
        tips.iter().copied().sum::<Vec3>() / tips.len() as f32
    };
    const HERO: &str = r#"(name: Some("Hero"), character: Some((asset: "hero.character.ron")))"#;

    let still = run(&format!("(entities: [{HERO}])"));
    assert!(
        still.x.abs() < 1e-4,
        "still air leaves the ring where it hangs: {still}"
    );

    // A gale, and short strands: a groom's shape constraint pulls hard, so this is millimetres.
    let blown = run(&format!(
        "(environment: (wind: Some((25.0, 0.0, 0.0))), entities: [{HERO}])"
    ));
    assert!(blown.x > still.x + 0.01, "downwind: {still} then {blown}");

    // No global wind at all, and a zone standing over the figure's head instead.
    let zoned = run(&format!(
        r#"(entities: [{HERO}, (
            name: Some("Draught"),
            transform: (translation: (0.0, 1.5, 0.0)),
            wind_zone: Some((shape: Sphere, radius: 4.0, wind: (25.0, 0.0, 0.0), falloff: 0.5)),
        )])"#
    ));
    assert!(
        zoned.x > still.x + 0.01,
        "the zone reaches the scalp too: {still} then {zoned}",
    );

    // And a zone the figure is standing well outside of reaches nothing.
    let far = run(&format!(
        r#"(entities: [{HERO}, (
            name: Some("Elsewhere"),
            transform: (translation: (200.0, 0.0, 0.0)),
            wind_zone: Some((shape: Sphere, radius: 4.0, wind: (25.0, 0.0, 0.0), falloff: 0.5)),
        )])"#
    ));
    assert!(close(far, still), "{far} is not {still}");
}
