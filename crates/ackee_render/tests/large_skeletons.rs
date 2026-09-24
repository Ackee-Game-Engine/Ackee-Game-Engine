//! Phase 25's characters: skeletons past the old 256-joint palette and vertices bound to twelve
//! joints, on both tiers.
//!
//! The Full tier reads each character's palette out of a runtime-sized storage array, so a
//! 1,024-joint figure is drawn whole by the vertex path and by the compute pass alike, and both
//! agree with the figure skinned on the CPU. The Downlevel tier draws the same figure in skin
//! sections, each with a uniform block of its own, and folds twelve influences to the eight
//! strongest; it agrees with the Full tier within the tolerance the other tier tests use.
//!
//! The test human's helper bones are coiled around the body as a harness and bound to it
//! (`helper_harness`), so its vertices name joints up to the thousandth, and they are posed
//! away from the bind pose so that a vertex skinned by the wrong joint lands somewhere else.
//! Frames are rendered unlit, without tonemapping, bloom or anti-aliasing, so a pixel is the
//! colour of the primitive that covers it and nothing else. Skips (passes with a message) when
//! no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::animation::{JointPose, MAX_JOINTS_DOWNLEVEL};
use ackee_asset::test_human::{CORE_JOINTS, TestHumanOptions, test_human};
use ackee_asset::{ImageData, MeshData, ModelData};
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    AntiAliasing, Camera, Exposure, MaterialDesc, MaterialTemplate, MeshPart, MeshParts,
    MeshRenderer, PostSettings, RenderError, Renderer, SkinnedMeshRenderer, Tier,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 256;

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(tier) {
                eprintln!("skipping: {message}");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
                anti_aliasing: AntiAliasing::None,
                ..Default::default()
            });
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Pixels of two frames that differ at all, and the largest difference in any channel.
fn compare(a: &ImageData, b: &ImageData) -> (usize, u8) {
    let (a, b) = (a.rgba8.as_chunks::<4>().0, b.rgba8.as_chunks::<4>().0);
    let mut differing = 0;
    let mut worst = 0;
    for (p, q) in a.iter().zip(b) {
        let delta = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0);
        if delta > 0 {
            differing += 1;
        }
        worst = worst.max(delta);
    }
    (differing, worst)
}

/// Two frames draw the same thing: the tolerance the tier and skinning-path tests use. The
/// arithmetic is the same arithmetic in a different order, so a pixel may round differently
/// along an edge, but a pixel that differs by more than a couple of levels, or more than half a
/// percent of them differing at all, is a difference in what was drawn.
fn assert_same(what: &str, a: &ImageData, b: &ImageData) {
    let (differing, worst) = compare(a, b);
    let pixels = (SIZE * SIZE) as usize;
    eprintln!("{what}: {differing} pixels differ, worst by {worst}");
    assert!(
        differing * 200 < pixels,
        "{what}: {differing} of {pixels} pixels differ (worst by {worst} levels)"
    );
}

/// Pixels that are not the clear colour.
fn covered(image: &ImageData) -> usize {
    image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
        .count()
}

/// A colour per primitive, so that one primitive moving over another changes pixels.
const PART_COLOURS: [[f32; 3]; 7] = [
    [0.9, 0.2, 0.2],
    [0.2, 0.9, 0.2],
    [0.2, 0.2, 0.9],
    [0.9, 0.9, 0.2],
    [0.9, 0.2, 0.9],
    [0.2, 0.9, 0.9],
    [1.0, 0.6, 0.1],
];

fn flat(renderer: &mut Renderer, index: usize) -> ackee_core::Handle<ackee_render::Material> {
    let colour = PART_COLOURS[index % PART_COLOURS.len()];
    renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
    })
}

fn camera(world: &mut World) {
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 1.0, -3.0))
            .looking_at(Vec3::new(0.0, 0.95, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            near: 0.05,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

/// The figure, a thousand joints deep, and a pose that moves every part of it: the left arm
/// raised, the jaw dropped, and every helper bone turned a little about the coil's axis, so the
/// harness corkscrews away from where it was bound.
///
/// It arrives the way a studio's character does: written to a binary glTF, imported (which
/// splits its skin sections), cooked and read back from the cooked bytes.
fn figure(joints: usize, influences: usize) -> (ModelData, Vec<Mat4>) {
    let generated = test_human(TestHumanOptions {
        joints,
        segments: 6,
        helper_harness: true,
        influences,
    });
    let imported = ackee_asset::load_gltf_slice(
        std::path::Path::new("figure.glb"),
        &ackee_asset::export_glb(&generated),
    )
    .expect("the figure imports");
    let model = ackee_asset::cooked::decode_model(&ackee_asset::cooked::encode_model(&imported))
        .expect("the cooked figure reads back");
    assert_eq!(model, imported, "cooking keeps the figure bit for bit");
    assert_eq!(
        model.skeleton.as_ref().map(|s| s.joints.len()),
        Some(joints.max(ackee_asset::test_human::CORE_JOINTS))
    );
    let skeleton = model.skeleton.as_ref().expect("rigged");
    let mut pose: Vec<JointPose> = skeleton.rest_pose();
    let index = |name: &str| skeleton.joint_index(name).expect("a joint of the figure");
    pose[index("leftShoulder")].rotation = Quat::from_rotation_z(0.8);
    pose[index("jaw")].translation += Vec3::new(0.0, -0.03, -0.03);
    for helper in &mut pose[CORE_JOINTS..] {
        helper.rotation = Quat::from_rotation_y(0.004);
    }
    let palette = skeleton.palette(&pose);
    (model, palette)
}

/// The figure as a skinned character: primitive zero on the renderer, the rest as parts.
fn spawn_skinned(renderer: &mut Renderer, world: &mut World, model: &ModelData, palette: &[Mat4]) {
    let mut uploaded = model
        .primitives
        .iter()
        .enumerate()
        .map(|(index, primitive)| (renderer.upload_mesh(&primitive.mesh), flat(renderer, index)));
    let (mesh, material) = uploaded.next().expect("the figure has primitives");
    let parts = MeshParts {
        parts: uploaded
            .map(|(mesh, material)| MeshPart { mesh, material })
            .collect(),
    };
    world.spawn_bundle((
        Transform::default(),
        SkinnedMeshRenderer {
            mesh,
            material,
            joints: palette.to_vec(),
        },
        parts,
    ));
}

/// A vertex's influences as the reference skins it: all of them, or the Downlevel tier's eight.
fn influences(mesh: &MeshData, vertex: usize, folded: bool) -> Vec<(u16, f32)> {
    if folded {
        let (joints, weights) = mesh.folded_influences(vertex);
        joints
            .iter()
            .flatten()
            .copied()
            .zip(weights.iter().flatten().copied())
            .collect()
    } else {
        mesh.influences(vertex).to_vec()
    }
}

/// The figure skinned on the CPU and drawn as ordinary meshes: the reference both GPU paths are
/// held to.
fn spawn_reference(
    renderer: &mut Renderer,
    world: &mut World,
    model: &ModelData,
    palette: &[Mat4],
    folded: bool,
) {
    for (index, primitive) in model.primitives.iter().enumerate() {
        let source = &primitive.mesh;
        let mut mesh = MeshData {
            uvs: source.uvs.clone(),
            indices: source.indices.clone(),
            ..Default::default()
        };
        for vertex in 0..source.positions.len() {
            let deform = influences(source, vertex, folded)
                .into_iter()
                .fold(Mat4::ZERO, |sum, (joint, weight)| {
                    sum + palette[usize::from(joint)] * weight
                });
            let position = deform * Vec3::from(source.positions[vertex]).extend(1.0);
            mesh.positions.push(position.truncate().to_array());
            let normal = deform * Vec3::from(source.normals[vertex]).extend(0.0);
            mesh.normals
                .push(normal.truncate().normalize_or(Vec3::Y).to_array());
        }
        mesh.generate_tangents();
        let material = flat(renderer, index);
        let mesh = renderer.upload_mesh(&mesh);
        world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    }
}

/// A figure of 1,024 joints draws the same through the compute pass, through the vertex shader
/// and skinned on the CPU: the palette is as long as the skeleton on both GPU paths.
#[test]
fn a_1024_joint_human_skins_the_same_on_every_full_tier_path() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let (model, palette) = figure(1024, 8);
    assert_eq!(palette.len(), 1024);
    let harness = &model.primitives.last().expect("a harness").mesh;
    assert!(usize::from(harness.max_joint().unwrap()) > 1000);

    let mut world = World::new();
    camera(&mut world);
    spawn_skinned(&mut renderer, &mut world, &model, &palette);
    let mut reference_world = World::new();
    camera(&mut reference_world);
    spawn_reference(&mut renderer, &mut reference_world, &model, &palette, false);

    let reference = render(&mut renderer, &reference_world);
    assert!(covered(&reference) > 2000, "the figure is on screen");

    let gpu = renderer.gpu_skinning();
    renderer.set_gpu_skinning(false);
    let vertex = render(&mut renderer, &world);
    assert_same("vertex skinning against the CPU", &vertex, &reference);
    if gpu {
        renderer.set_gpu_skinning(true);
        let compute = render(&mut renderer, &world);
        assert!(renderer.stats().skinning_dispatches > 0);
        assert_same(
            "compute skinning against vertex skinning",
            &compute,
            &vertex,
        );
    } else {
        eprintln!("this device poses nothing on the GPU; the vertex path was checked alone");
    }
}

/// On the Downlevel tier the same figure is drawn in skin sections, and matches the Full tier.
/// A figure whose joints all fit one uniform block gets no sections and draws as it always did:
/// one draw a primitive.
#[test]
fn a_1024_joint_human_draws_whole_on_downlevel_in_skin_sections() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let (model, palette) = figure(1024, 8);
    let sections = ackee_asset::skin_sections::split(
        &model.primitives.last().unwrap().mesh,
        MAX_JOINTS_DOWNLEVEL,
    );
    assert!(sections.len() >= 5, "{} sections", sections.len());
    let mut world = World::new();
    camera(&mut world);
    spawn_skinned(&mut renderer, &mut world, &model, &palette);

    renderer.set_gpu_skinning(false);
    let full = render(&mut renderer, &world);
    let full_draws = renderer.stats().forward_draws;
    renderer.set_tier(Tier::Downlevel).unwrap();
    let downlevel = render(&mut renderer, &world);
    let downlevel_draws = renderer.stats().forward_draws;
    assert_same("Downlevel against Full", &downlevel, &full);
    assert_eq!(
        downlevel_draws,
        full_draws + sections.len() as u32 - 1,
        "the harness is a draw a section, and everything else one draw as before"
    );

    // Under the uniform block: no sections, and the same draws on both tiers.
    let small = test_human(TestHumanOptions {
        joints: 150,
        segments: 6,
        ..Default::default()
    });
    assert!(
        small
            .primitives
            .iter()
            .all(|p| p.mesh.skin_sections.is_empty())
    );
    let skeleton = small.skeleton.as_ref().unwrap();
    let rest = skeleton.palette(&skeleton.rest_pose());
    let mut world = World::new();
    camera(&mut world);
    spawn_skinned(&mut renderer, &mut world, &small, &rest);
    let downlevel = render(&mut renderer, &world);
    assert_eq!(
        renderer.stats().forward_draws,
        small.primitives.len() as u32
    );
    renderer.set_tier(Tier::Full).unwrap();
    let full = render(&mut renderer, &world);
    assert_same("a small figure, Downlevel against Full", &downlevel, &full);
}

/// A 1,024-joint figure bound to twelve joints a vertex skins to the twelve-influence reference
/// on the Full tier, and to the eight-strongest fold, in skin sections, on the Downlevel tier.
#[test]
fn twelve_influences_skin_to_the_reference_and_fold_on_downlevel() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let gpu = renderer.gpu_skinning();
    let (model, palette) = figure(1024, 12);
    let body = &model.primitives[0].mesh;
    assert!(body.has_twelve_influences());
    assert_eq!(body.max_influences(), 12);

    let mut world = World::new();
    camera(&mut world);
    spawn_skinned(&mut renderer, &mut world, &model, &palette);
    let mut twelve = World::new();
    camera(&mut twelve);
    spawn_reference(&mut renderer, &mut twelve, &model, &palette, false);
    let mut eight = World::new();
    camera(&mut eight);
    spawn_reference(&mut renderer, &mut eight, &model, &palette, true);

    let twelve = render(&mut renderer, &twelve);
    let eight = render(&mut renderer, &eight);
    assert_ne!(
        compare(&twelve, &eight).0,
        0,
        "the fold is a different figure, or the test tells nothing"
    );
    renderer.set_gpu_skinning(false);
    let vertex = render(&mut renderer, &world);
    assert_same("twelve influences, vertex path", &vertex, &twelve);
    if gpu {
        renderer.set_gpu_skinning(true);
        let compute = render(&mut renderer, &world);
        assert_same("twelve influences, compute path", &compute, &twelve);
        renderer.set_gpu_skinning(false);
    }
    renderer.set_tier(Tier::Downlevel).unwrap();
    let downlevel = render(&mut renderer, &world);
    assert_same("twelve influences folded on Downlevel", &downlevel, &eight);
}
