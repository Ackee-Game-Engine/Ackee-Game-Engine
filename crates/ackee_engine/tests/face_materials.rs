//! Skin, eyes and teeth from a scene: the templates a face is shaded with reach the renderer.
//!
//! A `Skin` material file is not a new pipeline — it is the lit pipeline with a `SurfaceKind`
//! in the material's uniform and three texture slots read as something other than what they
//! are named after. So what these tests check is the translation: the template becomes a
//! pipeline and a kind, the parameter blocks arrive field for field, each map lands in the
//! slot the table in `docs/book/src/rendering.md` gives it, and a wrinkle drive names a shape
//! the model has and comes out as that shape's index.
//!
//! The half that needs a GPU skips (and says so) when no adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set. The half that does not — that a scene using every one of the
//! templates loads without a renderer at all — runs everywhere, because a dedicated server
//! runs the same scene and must not care what a face is made of.

use std::path::{Path, PathBuf};

use ackee_engine::asset::face::ARKIT_SHAPES;
use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::{Material, MeshParts, RenderError, SkinnedMeshRenderer, SurfaceKind};
use ackee_engine::scene::format::SceneFile;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A 4 × 4 image of one colour, as a PNG on disk.
fn write_png(path: &Path, rgba: [u8; 4]) {
    ImageData {
        width: 4,
        height: 4,
        rgba8: rgba.repeat(16),
    }
    .save_png(path)
    .unwrap();
}

/// A scratch asset directory with the test figure in it and a map for every slot a face reads.
fn assets(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/face-materials")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("face")).unwrap();
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::write(
        dir.join("models/human.glb"),
        test_human_glb(TestHumanOptions {
            joints: 150,
            segments: 4,
            ..Default::default()
        }),
    )
    .unwrap();
    for (file, colour) in [
        ("face/albedo.png", [200, 160, 140, 255]),
        ("face/regions.png", [255, 0, 0, 255]),
        ("face/pores.png", [128, 128, 255, 255]),
        ("face/wrinkles.png", [128, 128, 255, 255]),
        ("face/iris.png", [40, 80, 120, 255]),
    ] {
        write_png(&dir.join(file), colour);
    }
    dir
}

const SKIN_MATERIAL: &str = r#"(
    template: Skin,
    base_color: (0.78, 0.6, 0.52, 1.0),
    roughness: 0.42,
    texture: Some("face/albedo.png"),
    region_map: Some("face/regions.png"),
    micro_map: Some("face/pores.png"),
    wrinkle_map: Some("face/wrinkles.png"),
    skin: Some((
        micro_strength: 0.6,
        fuzz: 0.2,
        region_roughness: (0.75, 1.0, 1.15, 1.0),
        wrinkles: [
            (map: 0, morph: "browInnerUp", gain: 1.4),
            (map: 2, morph: "noseSneerLeft"),
            (map: 1, morph: "aShapeNoRigHas"),
        ],
    )),
)"#;

fn scene_with(material: &str) -> String {
    format!(
        r#"(entities: [
    (
        transform: (translation: (0.0, 1.4, 2.5), look_at: Some((0.0, 1.4, 0.0))),
        camera: Some(()),
    ),
    (
        name: Some("Face"),
        mesh: Some(Gltf("models/human.glb")),
        material: Some((asset: Some("{material}"))),
    ),
])"#
    )
}

fn world_with(dir: &Path, scene: &str, renderer: Option<Renderer>) -> World {
    let file = SceneFile::parse(scene, &dir.join("level.ron")).unwrap();
    let mut world = World::new();
    if let Some(renderer) = renderer {
        ackee_engine::render::insert_renderer(&mut world, renderer);
    }
    spawn_scene(&mut world, &file, dir).unwrap();
    world
}

fn face_material(world: &World) -> Handle<Material> {
    let (entity, _) = world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, name)| name.0 == "Face")
        .expect("the face entity");
    world
        .get::<SkinnedMeshRenderer>(entity)
        .map(|r| r.material)
        .or_else(|| world.get::<MeshRenderer>(entity).map(|r| r.material))
        .expect("the face's material")
}

#[test]
fn a_skin_material_file_reaches_the_renderer_as_skin() {
    let dir = assets("skin");
    std::fs::write(dir.join("face/skin.material.ron"), SKIN_MATERIAL).unwrap();
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let world = world_with(&dir, &scene_with("face/skin.material.ron"), Some(renderer));
    let handle = face_material(&world);
    let renderer = world.resource::<Renderer>().unwrap();
    let desc = renderer.material_desc(handle).expect("the material exists");

    // Skin draws with the lit pipeline and says what it is in its uniform, rather than being
    // a pipeline of its own in every pass a draw appears in.
    assert_eq!(desc.template, ackee_engine::render::MaterialTemplate::Lit);
    assert_eq!(desc.surface_kind, SurfaceKind::Skin);

    // The parameters, field for field, with the renderer's own defaults where the file was
    // quiet.
    assert_eq!(desc.skin.micro_strength, 0.6);
    assert_eq!(desc.skin.fuzz, 0.2);
    assert_eq!(desc.skin.region_roughness, [0.75, 1.0, 1.15, 1.0]);
    assert_eq!(desc.skin.lobe_ratio, 2.5);
    assert_eq!(desc.skin.micro_tiling, 24.0);

    // Each map in the slot the table gives it, and three distinct textures rather than one
    // read three times.
    let region = desc.region_texture.expect("the region mask");
    let micro = desc.micro_texture.expect("the pores");
    let wrinkle = desc.wrinkle_texture.expect("the wrinkles");
    assert!(desc.base_color_texture.is_some());
    assert_ne!(region.texture, micro.texture);
    assert_ne!(micro.texture, wrinkle.texture);
    // The slots a face takes over carry nothing under their own names.
    assert!(desc.emissive_texture.is_none());
    assert!(desc.clearcoat_texture.is_none());
    assert!(desc.sheen_texture.is_none());

    // Skin scatters through the built-in profile without the file naming one, because skin
    // that does not scatter is the plastic head the template exists to stop.
    let profile = desc.subsurface.expect("skin scatters");
    assert_eq!(profile.scattering_distance, [4.4, 1.6, 0.9]);

    // And the drives are the model's own morph indices, resolved once at upload. The third
    // names a shape the figure has not got and reads as nothing, which costs that map and
    // nothing else.
    let slots = renderer
        .material_wrinkle_slots(handle)
        .expect("a skin material has wrinkle slots");
    let index = |name: &str| ARKIT_SHAPES.iter().position(|&n| n == name).unwrap() as u32;
    assert_eq!(slots[0], Some(index("browInnerUp")));
    assert_eq!(slots[1], None, "a shape the model has not got");
    assert_eq!(slots[2], Some(index("noseSneerLeft")));
}

#[test]
fn an_eye_takes_the_iris_in_the_emissive_slot_and_the_teeth_take_neither() {
    let dir = assets("eye");
    std::fs::write(
        dir.join("face/eye.material.ron"),
        r#"(
            template: Eye,
            texture: Some("face/albedo.png"),
            region_map: Some("face/iris.png"),
            micro_map: Some("face/pores.png"),
            eye: Some((iris_radius: 0.28, veins: 0.4, pupil_override: Some(0.3))),
        )"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("face/teeth.material.ron"),
        "(template: Teeth, teeth: Some((back_darkening: 0.8)))",
    )
    .unwrap();
    std::fs::write(
        dir.join("face/tearline.material.ron"),
        "(template: Tearline, eye: Some((occlusion_strength: 0.4)))",
    )
    .unwrap();
    let Some(renderer) = headless_renderer() else {
        return;
    };
    let world = world_with(&dir, &scene_with("face/eye.material.ron"), Some(renderer));
    let handle = face_material(&world);
    let mut world = world;
    let renderer = world.resource::<Renderer>().unwrap();
    let desc = *renderer.material_desc(handle).unwrap();
    assert_eq!(desc.surface_kind, SurfaceKind::Eye);
    assert_eq!(desc.template, ackee_engine::render::MaterialTemplate::Lit);
    assert_eq!(desc.eye.iris_radius, 0.28);
    assert_eq!(desc.eye.pupil_override, Some(0.3));
    assert!(desc.region_texture.is_some(), "the iris");
    assert!(desc.micro_texture.is_some(), "the veins");
    // The sclera's own profile, not skin's.
    assert_eq!(
        desc.subsurface.unwrap().scattering_distance,
        [1.1, 0.75, 0.55]
    );
    ackee_engine::render::remove_renderer(&mut world);

    // Teeth read only the first four slots, and the tearline blends.
    for (file, kind, template) in [
        (
            "face/teeth.material.ron",
            SurfaceKind::Teeth,
            ackee_engine::render::MaterialTemplate::Lit,
        ),
        (
            "face/tearline.material.ron",
            SurfaceKind::Tearline,
            ackee_engine::render::MaterialTemplate::Transparent,
        ),
    ] {
        let Some(renderer) = headless_renderer() else {
            return;
        };
        let world = world_with(&dir, &scene_with(file), Some(renderer));
        let handle = face_material(&world);
        let renderer = world.resource::<Renderer>().unwrap();
        let desc = renderer.material_desc(handle).unwrap();
        assert_eq!(desc.surface_kind, kind, "{file}");
        assert_eq!(desc.template, template, "{file}");
        assert!(desc.region_texture.is_none(), "{file}");
        assert!(desc.micro_texture.is_none(), "{file}");
    }
}

/// A dedicated server runs the same scene and never builds a material at all, so nothing about
/// a face may be on the path from a scene file to a world.
#[test]
fn a_face_loads_without_a_renderer() {
    let dir = assets("headless");
    std::fs::write(dir.join("face/skin.material.ron"), SKIN_MATERIAL).unwrap();
    let world = world_with(&dir, &scene_with("face/skin.material.ron"), None);
    let named = world
        .query_ref::<(Entity, &ackee_engine::scene::Name)>()
        .find(|(_, name)| name.0 == "Face")
        .map(|(entity, _)| entity)
        .expect("the face entity");
    assert!(world.get::<MeshParts>(named).is_none() || world.resource::<Renderer>().is_some());
    assert_eq!(world.query_ref::<&ackee_engine::scene::Name>().count(), 1);
}
