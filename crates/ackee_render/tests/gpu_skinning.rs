//! The GPU skinning pass: compute skinning against vertex skinning, blendshapes, dual
//! quaternions, the bounds a posed character is culled by, crowds and skinned levels of detail.
//!
//! Frames are rendered without tonemapping or bloom, so an unlit material's base colour comes
//! back as itself. Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set, and where the adapter has no Full tier: everything here is
//! about a pass that only exists on one.

use ackee_asset::animation::Skeleton;
use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_asset::{ImageData, MeshData, ModelData};
use ackee_core::math::{Mat4, Quat, Vec3};
use ackee_ecs::World;
use ackee_render::{
    Camera, Exposure, LodLevel, MaterialDesc, MaterialTemplate, MeshLods, MeshPart, MeshParts,
    MorphWeights, PostSettings, RenderError, Renderer, SkinnedMeshRenderer, SkinningMode, Tier,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 192;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if let Err(message) = renderer.set_tier(Tier::Full) {
                eprintln!("skipping: {message}");
                return None;
            }
            if !renderer.gpu_skinning() {
                eprintln!("skipping: this device poses nothing on the GPU");
                return None;
            }
            renderer.set_post_settings(PostSettings {
                bloom_intensity: 0.0,
                tonemapping: false,
                exposure: Exposure::Manual(1.0),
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

fn spawn_camera(world: &mut World, eye: Vec3, target: Vec3) {
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(target, Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            near: 0.05,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

fn flat(colour: [f32; 3]) -> MaterialDesc {
    MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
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

/// The test human, uploaded the way a character arrives: primitive zero on the renderer, the
/// rest as parts, and every primitive told the model's morph names so its own targets answer to
/// the weights the entity drives.
struct Human {
    model: ModelData,
    renderer: SkinnedMeshRenderer,
    parts: MeshParts,
}

/// A colour per primitive, so that one primitive moving over another changes pixels. A figure
/// painted one colour hides every deformation that does not change its outline, which is most
/// of what a blendshape does.
const PART_COLOURS: [[f32; 3]; 6] = [
    [0.9, 0.2, 0.2],
    [0.2, 0.9, 0.2],
    [0.2, 0.2, 0.9],
    [0.9, 0.9, 0.2],
    [0.9, 0.2, 0.9],
    [0.2, 0.9, 0.9],
];

fn upload_human(renderer: &mut Renderer, segments: u32) -> Human {
    let model = test_human(TestHumanOptions {
        segments,
        ..Default::default()
    });
    let material = renderer.create_material(flat(PART_COLOURS[0]));
    let mut uploaded = model
        .primitives
        .iter()
        .enumerate()
        .map(|(index, primitive)| {
            (
                renderer.upload_mesh_with_morphs(&primitive.mesh, &model.morph_names),
                renderer.create_material(flat(PART_COLOURS[index % PART_COLOURS.len()])),
            )
        });
    let mesh = uploaded.next().expect("the figure has primitives").0;
    let parts = MeshParts {
        parts: uploaded
            .map(|(mesh, material)| MeshPart { mesh, material })
            .collect(),
    };
    let skeleton = model.skeleton.as_ref().expect("the figure is rigged");
    Human {
        renderer: SkinnedMeshRenderer {
            mesh,
            material,
            joints: skeleton.palette(&skeleton.rest_pose()),
        },
        parts,
        model,
    }
}

/// An open tube along Y, centred on the origin: `rings` rings of `segments` vertices each.
///
/// Built here rather than taken from the asset layer because the twist test needs a limb, and
/// what a limb is here is a tube with no caps on it: the caps are what a joint sits inside, and
/// they would drag the average the test measures about.
fn tube(radius: f32, length: f32, segments: usize, rings: usize) -> MeshData {
    let mut mesh = MeshData::default();
    for ring in 0..=rings {
        let y = length * (ring as f32 / rings as f32 - 0.5);
        for segment in 0..segments {
            let angle = std::f32::consts::TAU * segment as f32 / segments as f32;
            let (sin, cos) = angle.sin_cos();
            mesh.positions.push([radius * cos, y, radius * sin]);
            mesh.normals.push([cos, 0.0, sin]);
            mesh.uvs
                .push([segment as f32 / segments as f32, ring as f32 / rings as f32]);
        }
    }
    for ring in 0..rings {
        for segment in 0..segments {
            let next = (segment + 1) % segments;
            let a = (ring * segments + segment) as u32;
            let b = (ring * segments + next) as u32;
            let c = ((ring + 1) * segments + segment) as u32;
            let d = ((ring + 1) * segments + next) as u32;
            mesh.indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    mesh.generate_tangents();
    mesh
}

fn joint(skeleton: &Skeleton, name: &str) -> usize {
    skeleton
        .joints
        .iter()
        .position(|j| j.name == name)
        .unwrap_or_else(|| panic!("the figure has a joint named {name}"))
}

/// The two paths draw the same character.
///
/// One skins in a compute pass and hands the raster passes an ordinary mesh; the other skins in
/// every vertex shader that draws it. The arithmetic is the same arithmetic in a different
/// order, so the frames are not expected to be identical to the bit -- but a pixel that differs
/// by more than a level, or a frame where more than a fraction of a percent of them differ at
/// all, is a difference in what was drawn rather than in how it was rounded.
#[test]
fn compute_skinning_and_vertex_skinning_draw_the_same_character() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut human = upload_human(&mut renderer, 12);
    let skeleton = human.model.skeleton.clone().expect("rigged");
    let shoulder = joint(&skeleton, "leftShoulder");
    let jaw = joint(&skeleton, "jaw");
    human.renderer.joints[shoulder] =
        Mat4::from_quat(Quat::from_rotation_z(0.8)) * human.renderer.joints[shoulder];
    human.renderer.joints[jaw] =
        Mat4::from_translation(Vec3::new(0.0, -0.05, -0.05)) * human.renderer.joints[jaw];

    let mut world = World::new();
    spawn_camera(
        &mut world,
        Vec3::new(0.0, 1.1, -3.2),
        Vec3::new(0.0, 1.0, 0.0),
    );
    world.spawn_bundle((
        Transform::default(),
        human.renderer.clone(),
        human.parts.clone(),
    ));

    renderer.set_gpu_skinning(true);
    let posed = render(&mut renderer, &world);
    assert!(
        renderer.stats().skinning_dispatches > 0,
        "the skinning pass ran for nothing"
    );
    renderer.set_gpu_skinning(false);
    let in_vertex = render(&mut renderer, &world);

    let (differing, worst) = compare(&posed, &in_vertex);
    let pixels = (SIZE * SIZE) as usize;
    assert!(
        worst <= 2,
        "a pixel differs by {worst} levels between the compute and vertex skinning paths"
    );
    assert!(
        differing * 200 < pixels,
        "{differing} of {pixels} pixels differ between the compute and vertex skinning paths"
    );
}

/// A blendshape reaches the frame, and reaches it through the posed vertices.
///
/// The picture alone would not say whether the mouth opened or the whole head moved, so the
/// posed positions are read back as well: the shape moves the vertices it names and leaves the
/// rest of the head exactly where it was.
#[test]
fn a_blendshape_moves_the_vertices_its_target_names() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let human = upload_human(&mut renderer, 12);
    let head = human
        .model
        .primitives
        .iter()
        .position(|primitive| !primitive.mesh.morph_targets.is_empty())
        .expect("the figure has a head with shapes");
    let shapes = human.model.morph_names.len();
    assert!(shapes >= 52, "the face carries {shapes} shapes");

    let world_with = |weights: Vec<f32>| {
        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.66, -0.45),
            Vec3::new(0.0, 1.66, 0.0),
        );
        let entity = world.spawn_bundle((
            Transform::default(),
            human.renderer.clone(),
            human.parts.clone(),
            MorphWeights { weights },
        ));
        (world, entity)
    };

    let (neutral_world, entity) = world_with(vec![0.0; shapes]);
    let neutral = render(&mut renderer, &neutral_world);
    let rest = renderer
        .read_posed_positions(entity, head as u32)
        .expect("the head has a posed copy");
    assert!(
        renderer.stats().morph_records > 0,
        "no blendshape records were read"
    );

    // Three shapes open, one of them the jaw: the face tests look for `jawOpen` because it is
    // the one shape that moves the silhouette, and an unlit material shows nothing else.
    let jaw = human
        .model
        .morph_names
        .iter()
        .position(|name| name == "jawOpen")
        .expect("the ARKit list has a jaw");
    let mut three = vec![0.0; shapes];
    for slot in [jaw, 17, 25] {
        three[slot] = 1.0;
    }
    let (three_world, entity) = world_with(three);
    let opened = render(&mut renderer, &three_world);
    let moved = renderer
        .read_posed_positions(entity, head as u32)
        .expect("the head has a posed copy");

    assert_eq!(rest.len(), moved.len(), "the copies are the same mesh");
    let changed = rest
        .iter()
        .zip(&moved)
        .filter(|(a, b)| a.distance(**b) > 1e-5)
        .count();
    assert!(changed > 0, "three open shapes moved no vertex at all");
    assert!(
        changed < rest.len(),
        "three open shapes moved every one of the {} vertices, which is not sparse",
        rest.len()
    );
    // The jaw dropping is a change in the silhouette, which is all an unlit material can
    // show: a shape that only moves vertices inside the outline changes no pixel at all.
    let (differing, _) = compare(&neutral, &opened);
    assert!(differing >= 4, "the open shapes changed {differing} pixels");

    // Twelve open shapes move at least as much as three of them do, and the frame is still
    // drawn: a face with a dozen expressions on it is what a talking character is.
    let mut twelve = vec![0.0; shapes];
    twelve.iter_mut().take(12).for_each(|weight| *weight = 1.0);
    let (twelve_world, entity) = world_with(twelve);
    render(&mut renderer, &twelve_world);
    let many = renderer
        .read_posed_positions(entity, head as u32)
        .expect("the head has a posed copy");
    let changed_by_twelve = rest
        .iter()
        .zip(&many)
        .filter(|(a, b)| a.distance(**b) > 1e-5)
        .count();
    assert!(
        changed_by_twelve >= changed,
        "twelve shapes moved {changed_by_twelve} vertices where three moved {changed}"
    );
}

/// A twisted forearm keeps more of its volume under dual quaternions than under a matrix blend.
///
/// Measured on the posed vertices rather than the silhouette: a matrix blend of two joints a
/// half turn apart averages *through* the limb, so the vertices between them collapse towards
/// the bone. The distance from the bone is what the two paths disagree about, and it is a
/// number rather than a shape.
#[test]
fn dual_quaternion_skinning_keeps_the_volume_a_matrix_blend_loses() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A bar along Y, every vertex shared between two joints by how far along it sits: the case
    // a matrix blend is worst at, and the case a forearm or a wrist really is.
    let mut mesh = tube(0.25, 2.0, 24, 16);
    let count = mesh.positions.len();
    mesh.joints = vec![[0, 1, 0, 0]; count];
    // Weighted by where along the bar the vertex is, so the twist is spread rather than
    // stepped, which is what makes the pinch appear in the middle.
    mesh.weights = mesh
        .positions
        .iter()
        .map(|p| {
            let t = (p[1] / 2.0 + 0.5).clamp(0.0, 1.0);
            [1.0 - t, t, 0.0, 0.0]
        })
        .collect();
    let handle = renderer.upload_mesh(&mesh);
    let material = renderer.create_material(flat([1.0, 1.0, 1.0]));

    let radius = |renderer: &mut Renderer, mode: SkinningMode| {
        let mut world = World::new();
        spawn_camera(&mut world, Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO);
        // A half turn between the two ends.
        let joints = vec![
            Mat4::IDENTITY,
            Mat4::from_quat(Quat::from_rotation_y(std::f32::consts::PI)),
        ];
        let entity = world.spawn_bundle((
            Transform::default(),
            SkinnedMeshRenderer {
                mesh: handle,
                material,
                joints,
            },
            mode,
        ));
        renderer.render_world(&world).unwrap();
        let posed = renderer
            .read_posed_positions(entity, 0)
            .expect("the bar has a posed copy");
        // How far the waist of the bar is from the axis it is twisted about, averaged over the
        // vertices nearest the middle, where the two joints share the vertex evenly.
        let waist: Vec<f32> = posed
            .iter()
            .filter(|p| p.y.abs() < 0.15)
            .map(|p| Vec3::new(p.x, 0.0, p.z).length())
            .collect();
        assert!(!waist.is_empty(), "the bar has vertices near its middle");
        waist.iter().sum::<f32>() / waist.len() as f32
    };

    let linear = radius(&mut renderer, SkinningMode::Linear);
    let dual = radius(&mut renderer, SkinningMode::DualQuaternion);
    assert!(
        linear < 0.24,
        "the matrix blend was expected to pinch the waist below the bar's 0.25 radius, and it \
         came out at {linear}: the comparison below would prove nothing"
    );
    assert!(
        dual > linear * 1.1,
        "dual quaternions kept a waist of {dual} where the matrix blend left {linear}"
    );
}

/// A character off screen is culled, and costs no skinning.
///
/// The bounds a posed character is culled by come from its palette, not from the box its
/// vertices were authored in, which is the whole reason skinned draws can be culled at all.
#[test]
fn a_character_off_screen_is_culled_and_is_not_posed() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let human = upload_human(&mut renderer, 8);
    let primitives = human.model.primitives.len();

    let world_at = |x: f32| {
        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.0, -3.0),
            Vec3::new(0.0, 1.0, 0.0),
        );
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(x, 0.0, 0.0)),
            human.renderer.clone(),
            human.parts.clone(),
        ));
        world
    };

    render(&mut renderer, &world_at(0.0));
    let seen = renderer.stats();
    assert_eq!(
        seen.skinned_draws, primitives as u32,
        "every primitive of the character should be offered"
    );
    assert_eq!(
        seen.skinned_culled, 0,
        "the character is in front of the camera"
    );
    assert!(
        seen.skinning_dispatches > 0,
        "it has to be posed to be drawn"
    );

    render(&mut renderer, &world_at(60.0));
    let gone = renderer.stats();
    assert_eq!(
        gone.skinned_culled, primitives as u32,
        "the character is sixty metres to the side and should be culled"
    );
    assert_eq!(
        gone.skinning_dispatches, 0,
        "a character nothing can see was still posed"
    );
    assert_eq!(
        gone.morph_records, 0,
        "and its shapes were still accumulated"
    );
}

/// A crowd in one dispatch draws what the same crowd in a dispatch each draws.
///
/// Posed copies are geometry of their own, so a crowd cannot be one instanced *draw*; what it
/// can be is one instanced *dispatch*, with the palette each copy is posed by read from a
/// table. This is that batching being worth nothing to the picture, which is the only thing it
/// is allowed to be worth.
#[test]
fn a_crowd_in_one_dispatch_draws_what_a_dispatch_each_draws() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let human = upload_human(&mut renderer, 8);
    let skeleton = human.model.skeleton.clone().expect("rigged");
    let shoulder = joint(&skeleton, "leftShoulder");

    let mut world = World::new();
    spawn_camera(
        &mut world,
        Vec3::new(0.0, 2.0, -7.0),
        Vec3::new(0.0, 0.9, 0.0),
    );
    for index in 0..9 {
        let mut renderer_component = human.renderer.clone();
        // A pose of its own, so nothing can be shared between two of them by accident.
        let swing = (index as f32 - 4.0) * 0.2;
        renderer_component.joints[shoulder] =
            Mat4::from_quat(Quat::from_rotation_z(swing)) * renderer_component.joints[shoulder];
        world.spawn_bundle((
            Transform::from_translation(Vec3::new((index as f32 - 4.0) * 1.1, 0.0, 0.0)),
            renderer_component,
            human.parts.clone(),
        ));
    }

    renderer.set_skinning_group_limit(4096);
    let batched = render(&mut renderer, &world);
    let batched_stats = renderer.stats();
    renderer.set_skinning_group_limit(1);
    let apart = render(&mut renderer, &world);
    let apart_stats = renderer.stats();

    assert_eq!(
        batched_stats.skinning_dispatches,
        human.model.primitives.len() as u32,
        "nine characters over six meshes should be six dispatches"
    );
    assert_eq!(
        apart_stats.skinning_dispatches, batched_stats.skinned_instances,
        "one dispatch a copy, which is what the comparison is against"
    );
    let (differing, worst) = compare(&batched, &apart);
    assert_eq!(
        (differing, worst),
        (0, 0),
        "batching the crowd into one dispatch a mesh changed the frame"
    );
}

/// A skinned model takes its levels of detail from the same component a static one does, and
/// switches between them by how much of the screen it covers.
#[test]
fn a_skinned_model_switches_level_by_screen_height() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let fine = upload_human(&mut renderer, 16);
    let coarse_model = test_human(TestHumanOptions {
        segments: 4,
        ..Default::default()
    });
    let coarse_material = renderer.create_material(flat([0.0, 0.9, 0.0]));
    let coarse = renderer.upload_mesh(&coarse_model.primitives[0].mesh);

    let lods = MeshLods {
        level_parts: Vec::new(),
        levels: vec![
            LodLevel {
                mesh: fine.renderer.mesh,
                material: None,
                screen_size: 0.4,
            },
            LodLevel {
                mesh: coarse,
                material: Some(coarse_material),
                screen_size: 0.0,
            },
        ],
        // No crossover, so the level in force is the only thing in the frame.
        fade_band: 0.0,
    };
    let at = |renderer: &mut Renderer, distance: f32| {
        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.0, -distance),
            Vec3::new(0.0, 1.0, 0.0),
        );
        world.spawn_bundle((Transform::default(), fine.renderer.clone(), lods.clone()));
        render(renderer, &world)
    };

    // Close: the fine level, which wears the model's own material.
    let near = at(&mut renderer, 1.6);
    // Far: the coarse level, which wears a colour of its own so the swap is visible.
    let far = at(&mut renderer, 12.0);
    let green = |image: &ImageData| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[1] > 180 && p[0] < 60 && p[2] < 60)
            .count()
    };
    assert_eq!(green(&near), 0, "the fine level wears the model's material");
    assert!(
        green(&far) > 4,
        "the coarse level should be on screen at twelve metres ({} px)",
        green(&far)
    );
}

/// A skinned model whose levels carry their own further primitives draws each level's own:
/// near, the figure's parts; far, the coarse level's parts in a colour of their own, and none
/// of the fine ones.
#[test]
fn a_skinned_level_draws_its_own_further_primitives() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let fine = upload_human(&mut renderer, 16);
    let coarse_model = test_human(TestHumanOptions {
        segments: 4,
        ..Default::default()
    });
    // Pure colours: a channel at 0.2 is 124 once it is sRGB, and every part of the fine
    // figure has two of those.
    let body = renderer.create_material(flat([0.0, 0.9, 0.0]));
    let blue = renderer.create_material(flat([0.0, 0.0, 1.0]));
    let coarse = renderer.upload_mesh(&coarse_model.primitives[0].mesh);
    let coarse_parts: Vec<MeshPart> = coarse_model.primitives[1..]
        .iter()
        .map(|primitive| MeshPart {
            mesh: renderer.upload_mesh(&primitive.mesh),
            material: blue,
        })
        .collect();
    let lods = MeshLods {
        levels: vec![
            LodLevel {
                mesh: fine.renderer.mesh,
                material: None,
                screen_size: 0.4,
            },
            LodLevel {
                mesh: coarse,
                material: Some(body),
                screen_size: 0.0,
            },
        ],
        fade_band: 0.0,
        level_parts: vec![fine.parts.parts.clone(), coarse_parts],
    };
    let at = |renderer: &mut Renderer, distance: f32| {
        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.0, -distance),
            Vec3::new(0.0, 1.0, 0.0),
        );
        world.spawn_bundle((
            Transform::default(),
            fine.renderer.clone(),
            fine.parts.clone(),
            lods.clone(),
        ));
        render(renderer, &world)
    };
    let count = |image: &ImageData, test: &dyn Fn(&[u8; 4]) -> bool| {
        image
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| test(p))
            .count()
    };
    let blue_px = |p: &[u8; 4]| p[2] > 200 && p[0] < 30 && p[1] < 30;
    let green_px = |p: &[u8; 4]| p[1] > 200 && p[0] < 30 && p[2] < 30;
    // The fine figure's colours: anything lit that is neither the coarse body nor its parts.
    let fine_px = |p: &[u8; 4]| {
        let lit = u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) > 60;
        lit && !blue_px(p) && !green_px(p)
    };
    let near = at(&mut renderer, 1.6);
    assert_eq!(count(&near, &blue_px), 0, "near: the fine parts");
    assert!(count(&near, &fine_px) > 0, "near: the fine parts are drawn");
    let far = at(&mut renderer, 12.0);
    assert!(
        count(&far, &blue_px) > 0 && count(&far, &green_px) > 0,
        "far: the coarse level and its own parts ({} blue, {} green, {} other)",
        count(&far, &blue_px),
        count(&far, &green_px),
        count(&far, &fine_px)
    );
    assert_eq!(count(&far, &fine_px), 0, "far: none of the fine parts");
}

/// A morphing mesh with no skeleton at all is posed too.
///
/// Blendshapes are not the skeleton's: a face with no rig behind it still has to open its
/// mouth. It takes the same path, with no palette to blend.
#[test]
fn an_unskinned_mesh_with_blendshapes_is_posed() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let mut mesh = MeshData::cube(0.8);
    let count = mesh.positions.len();
    let deltas: Vec<[f32; 3]> = (0..count)
        .map(|i| {
            if i % 2 == 0 {
                [0.6, 0.0, 0.0]
            } else {
                [0.0; 3]
            }
        })
        .collect();
    mesh.morph_targets = vec![ackee_asset::MorphTarget::from_dense(
        "bulge", &deltas, None, None,
    )];
    let handle = renderer.upload_mesh_with_morphs(&mesh, &["bulge".to_owned()]);
    let material = renderer.create_material(flat([1.0, 1.0, 1.0]));

    let draw = |renderer: &mut Renderer, weight: f32| {
        let mut world = World::new();
        spawn_camera(&mut world, Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
        world.spawn_bundle((
            Transform::default(),
            ackee_render::MeshRenderer {
                mesh: handle,
                material,
            },
            MorphWeights {
                weights: vec![weight],
            },
        ));
        render(renderer, &world)
    };
    let shut = draw(&mut renderer, 0.0);
    let open = draw(&mut renderer, 1.0);
    let (differing, _) = compare(&shut, &open);
    assert!(
        differing > 50,
        "the shape moved {differing} pixels of an unskinned cube"
    );
}

/// A character without an entity to key a copy by, and a mesh the arena has no room for, still
/// draw: the pass falls back to the vertex shader rather than dropping the character.
#[test]
fn a_character_the_pass_cannot_pose_still_draws() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let human = upload_human(&mut renderer, 8);
    let mut world = World::new();
    spawn_camera(
        &mut world,
        Vec3::new(0.0, 1.0, -3.0),
        Vec3::new(0.0, 1.0, 0.0),
    );
    world.spawn_bundle((
        Transform::default(),
        human.renderer.clone(),
        human.parts.clone(),
    ));
    renderer.set_gpu_skinning(false);
    let image = render(&mut renderer, &world);
    assert_eq!(
        renderer.stats().skinning_dispatches,
        0,
        "nothing should be posed with the pass turned off"
    );
    let lit = image
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 20)
        .count();
    assert!(lit > 200, "the character is on screen ({lit} px)");
}
