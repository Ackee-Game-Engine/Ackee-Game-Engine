//! Characters: a model of several primitives on one skeleton, a palette deeper than sixty-four
//! joints, and vertices bound to more than four of them.
//!
//! Frames are rendered without tonemapping or bloom, so an unlit material's base colour comes
//! back as itself and a primitive can be found in the frame by its colour. Skips (passes with a
//! message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::animation::Skeleton;
use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_asset::{ImageData, MeshData, ModelData};
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::World;
use ackee_render::{
    Camera, Exposure, MaterialDesc, MaterialTemplate, MeshPart, MeshParts, PostSettings,
    RenderError, Renderer, SkinnedMeshRenderer, Tier,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 160;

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

/// A camera looking at `target` from `eye`, and nothing else: an unlit material needs no light.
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

/// A flat colour with no lighting in it, so a pixel of it is the colour itself.
fn flat(colour: [f32; 3]) -> MaterialDesc {
    MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [colour[0], colour[1], colour[2], 1.0],
        ..Default::default()
    }
}

/// How many pixels of the frame are within a few levels of `colour` (0 to 1 per channel, which
/// the sRGB target writes back as 0 or 255).
fn pixels_of(image: &ImageData, colour: [f32; 3]) -> usize {
    let wanted = colour.map(|c| (c * 255.0).round() as i32);
    let mut found = 0;
    for y in 0..image.height {
        for x in 0..image.width {
            let pixel = image.pixel(x, y);
            if (0..3).all(|c| (i32::from(pixel[c]) - wanted[c]).abs() <= 10) {
                found += 1;
            }
        }
    }
    found
}

/// Pixels of two frames that differ by more than a level.
fn differing(a: &ImageData, b: &ImageData) -> usize {
    let (a, b) = (a.rgba8.as_chunks::<4>().0, b.rgba8.as_chunks::<4>().0);
    a.iter()
        .zip(b)
        .filter(|(p, q)| (0..3).any(|c| p[c].abs_diff(q[c]) > 1))
        .count()
}

/// The test human uploaded the way a character arrives: primitive zero on the renderer, the
/// rest as parts, each material a colour of its own.
struct Human {
    model: ModelData,
    renderer: SkinnedMeshRenderer,
    parts: MeshParts,
    colours: Vec<[f32; 3]>,
}

const PART_COLOURS: [[f32; 3]; 5] = [
    [1.0, 0.0, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, 0.0, 1.0],
    [1.0, 1.0, 0.0],
    [1.0, 0.0, 1.0],
];

fn upload_human(renderer: &mut Renderer, model: ModelData) -> Human {
    let colours: Vec<[f32; 3]> = (0..model.materials.len())
        .map(|index| PART_COLOURS[index % PART_COLOURS.len()])
        .collect();
    let materials: Vec<_> = colours
        .iter()
        .map(|&colour| renderer.create_material(flat(colour)))
        .collect();
    let mut uploaded = model.primitives.iter().map(|primitive| {
        (
            renderer.upload_mesh(&primitive.mesh),
            materials[primitive.material.expect("every primitive wears one")],
        )
    });
    let (mesh, material) = uploaded.next().expect("the figure has primitives");
    let parts = MeshParts {
        parts: uploaded
            .map(|(mesh, material)| MeshPart { mesh, material })
            .collect(),
    };
    Human {
        renderer: SkinnedMeshRenderer {
            mesh,
            material,
            joints: rest_palette(model.skeleton.as_ref().expect("the figure is rigged")),
        },
        parts,
        colours,
        model,
    }
}

/// The rest pose's palette: an identity matrix a joint, which draws the figure exactly as its
/// vertices were authored.
fn rest_palette(skeleton: &Skeleton) -> Vec<Mat4> {
    skeleton.palette(&skeleton.rest_pose())
}

/// Moves one joint's matrix in model space, which is what a pose does to the vertices bound to
/// it and to nothing else.
fn move_joint(palette: &mut [Mat4], joint: usize, by: Vec3) {
    palette[joint] = Mat4::from_translation(by) * palette[joint];
}

fn joint(skeleton: &Skeleton, name: &str) -> usize {
    skeleton
        .joints
        .iter()
        .position(|j| j.name == name)
        .unwrap_or_else(|| panic!("the figure has a joint named {name}"))
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A character is one entity, one palette and six primitives over five materials, and every one
/// of those materials has to reach the frame.
///
/// The eyes and the teeth sit inside the head at rest, so the pose pushes their joints clear:
/// each is bound to one joint alone, which is also a demonstration that a part is posed by the
/// entity's palette rather than by one of its own.
#[test]
fn every_primitive_of_a_character_draws_with_its_own_material() {
    let _lock = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        let mut human = upload_human(
            &mut renderer,
            test_human(TestHumanOptions {
                segments: 8,
                ..Default::default()
            }),
        );
        assert_eq!(human.colours.len(), 5, "five materials");
        assert_eq!(
            human.parts.parts.len(),
            5,
            "six primitives, one on the entity"
        );
        let skeleton = human.model.skeleton.clone().expect("rigged");
        assert!(skeleton.joints.len() > 64, "a face rig is deeper than that");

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
        let rest = render(&mut renderer, &world);
        assert!(
            pixels_of(&rest, PART_COLOURS[0]) > 200,
            "{tier:?}: the figure is on screen at all"
        );

        let palette = &mut human.renderer.joints;
        move_joint(palette, joint(&skeleton, "jaw"), Vec3::new(0.0, -0.2, -0.9));
        move_joint(
            palette,
            joint(&skeleton, "leftEye"),
            Vec3::new(-0.35, 0.0, -0.25),
        );
        move_joint(
            palette,
            joint(&skeleton, "rightEye"),
            Vec3::new(0.35, 0.0, -0.25),
        );

        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.45, -1.5),
            Vec3::new(0.0, 1.45, 0.0),
        );
        world.spawn_bundle((
            Transform::default(),
            human.renderer.clone(),
            human.parts.clone(),
        ));
        let image = render(&mut renderer, &world);
        if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
            let name = format!("character_parts_{}.png", tier.name());
            image
                .save_png(std::path::PathBuf::from(dir).join(name))
                .unwrap();
        }
        for (index, &colour) in human.colours.iter().enumerate() {
            let found = pixels_of(&image, colour);
            assert!(
                found >= 4,
                "{tier:?}: material {index} ({colour:?}) is missing from the frame ({found} px)"
            );
        }

        // A part whose handles have gone stale is dropped the way the model's own mesh is,
        // rather than taking the frame down with it.
        let freed = renderer.create_material(flat([0.0, 1.0, 1.0]));
        assert!(renderer.remove_material(freed));
        let mut with_stale = human.parts.clone();
        with_stale.parts.push(MeshPart {
            mesh: human.parts.parts[0].mesh,
            material: freed,
        });
        let mut world = World::new();
        spawn_camera(
            &mut world,
            Vec3::new(0.0, 1.45, -1.5),
            Vec3::new(0.0, 1.45, 0.0),
        );
        world.spawn_bundle((Transform::default(), human.renderer.clone(), with_stale));
        assert_eq!(
            differing(&image, &render(&mut renderer, &world)),
            0,
            "{tier:?}: a part with a freed material changed the frame"
        );
    }
}

/// A joint past the sixty-fourth the palette used to hold poses the vertices bound to it, and a
/// joint nothing is bound to changes nothing: the frame moves because the palette is read that
/// far, not because a pose disturbs the whole draw.
#[test]
fn a_joint_above_sixty_four_moves_the_vertices_bound_to_it() {
    let _lock = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        let model = test_human(TestHumanOptions {
            segments: 8,
            ..Default::default()
        });
        let human = upload_human(&mut renderer, model);
        let skeleton = human.model.skeleton.clone().expect("rigged");
        // A face bone on the front of the head. The figure's fingers all land below sixty-four;
        // the forty face bones are what reaches past it.
        let face = joint(&skeleton, "face20");
        assert!(face > 64, "face20 is joint {face}");
        let idle = joint(&skeleton, "helper010");
        assert!(idle > 64 && idle < 192, "helper010 is joint {idle}");

        let world_with = |skinned: SkinnedMeshRenderer, parts: MeshParts| {
            let mut world = World::new();
            spawn_camera(
                &mut world,
                Vec3::new(0.0, 1.66, -0.55),
                Vec3::new(0.0, 1.66, 0.0),
            );
            world.spawn_bundle((Transform::default(), skinned, parts));
            world
        };
        let rest = render(
            &mut renderer,
            &world_with(human.renderer.clone(), human.parts.clone()),
        );

        // A joint nothing is weighted to: the frame has to come back the same.
        let mut untouched = human.renderer.clone();
        move_joint(&mut untouched.joints, idle, Vec3::new(0.0, 0.0, -0.6));
        let control = render(&mut renderer, &world_with(untouched, human.parts.clone()));
        assert_eq!(
            differing(&rest, &control),
            0,
            "{tier:?}: posing a joint with no weights changed the frame"
        );

        let mut posed = human.renderer.clone();
        move_joint(&mut posed.joints, face, Vec3::new(-0.25, 0.0, -0.3));
        let moved = render(&mut renderer, &world_with(posed, human.parts.clone()));
        let changed = differing(&rest, &moved);
        assert!(
            changed > 20,
            "{tier:?}: joint {face} moved nothing ({changed} px differ)"
        );
    }
}

/// Which set of influences a bar's weight lives in.
#[derive(Clone, Copy)]
enum Influences {
    /// Joint one in the first four, and no second set at all: a mesh from before Phase 20.
    First,
    /// Joint one in influences five to eight, with the first four weighted zero.
    Second,
}

/// A cube bound entirely to joint one, through one set of influences or the other.
fn bar(influences: Influences) -> MeshData {
    let mut mesh = MeshData::cube(0.6);
    let count = mesh.positions.len();
    match influences {
        Influences::First => {
            mesh.joints = vec![[1, 0, 0, 0]; count];
            mesh.weights = vec![[1.0, 0.0, 0.0, 0.0]; count];
        }
        Influences::Second => {
            mesh.joints = vec![[0; 4]; count];
            mesh.weights = vec![[0.0; 4]; count];
            mesh.joints1 = vec![[1, 0, 0, 0]; count];
            mesh.weights1 = vec![[1.0, 0.0, 0.0, 0.0]; count];
        }
    }
    mesh
}

/// The weights sum to one across both sets, so where a weight lives cannot change what is
/// drawn: a mesh bound through the second set has to land exactly where the same mesh bound
/// through the first one does.
#[test]
fn a_weight_in_the_second_set_deforms_like_one_in_the_first() {
    let _lock = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        let material = renderer.create_material(flat([1.0, 1.0, 1.0]));
        let draw = |renderer: &mut Renderer, influences, moved: bool, palette: usize| {
            let mesh = renderer.upload_mesh(&bar(influences));
            let mut joints = vec![Mat4::IDENTITY; palette];
            if moved {
                joints[1] = Mat4::from_translation(Vec3::new(0.4, 0.15, 0.0));
            }
            let mut world = World::new();
            spawn_camera(&mut world, Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO);
            world.spawn_bundle((
                Transform::default(),
                SkinnedMeshRenderer {
                    mesh,
                    material,
                    joints,
                },
            ));
            render(renderer, &world)
        };

        let first = draw(&mut renderer, Influences::First, true, 2);
        let second = draw(&mut renderer, Influences::Second, true, 2);
        assert_eq!(
            differing(&first, &second),
            0,
            "{tier:?}: the second set of influences deformed differently"
        );

        // And the comparison is worth something: joint one really did move the cube.
        let still = draw(&mut renderer, Influences::First, false, 2);
        assert!(
            differing(&first, &still) > 50,
            "{tier:?}: the joint moved nothing, so the frames above prove nothing"
        );

        // A palette deeper than the tier can hold is posed by the joints that fit -- joint one
        // among them -- rather than refused or crashed on.
        let deep = draw(&mut renderer, Influences::First, true, 250);
        assert_eq!(
            differing(&first, &deep),
            0,
            "{tier:?}: a palette of 250 joints drew something else"
        );
    }
}
