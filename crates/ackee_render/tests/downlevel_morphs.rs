//! Blendshapes without a compute pass: the Downlevel tier, and the Full tier's vertex fallback.
//!
//! The Full tier poses a morphing mesh once, in a compute pass, and hands the raster passes an
//! ordinary mesh. Everything below it -- and the Full tier itself whenever GPU skinning is off
//! or the geometry arena has no room -- applies the shapes in the vertex shader instead, from a
//! delta texture and eight (slot, weight) pairs chosen per draw (morphs.rs). These are the tests
//! for that path: that it agrees with the compute one, that it carries exactly the eight
//! largest shapes and always the same eight, that it moves the part of the face it names, that
//! it works without a skeleton behind it, that it writes motion vectors of its own, and that a
//! mesh with no shapes at all is untouched by any of it.
//!
//! Frames are rendered without tonemapping, bloom or anti-aliasing, so a frame is a function of
//! the scene alone and two frames of one scene are equal to the byte. Skips (passes with a
//! message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::test_human::{TestHumanOptions, test_human};
use ackee_asset::{ImageData, MeshData, ModelData, MorphTarget};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::{
    AntiAliasing, Camera, Exposure, MaterialDesc, MaterialTemplate, MeshPart, MeshParts,
    MeshRenderer, MorphWeights, PostSettings, RenderError, Renderer, SkinnedMeshRenderer, Tier,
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

/// A fine two-tone checker, so that geometry moving under it changes pixels wherever it moves
/// rather than only where it crosses a silhouette.
///
/// A blendshape that pushes the corner of a mouth eight millimetres sideways moves nothing an
/// unlit flat colour can show: the outline of the head is where it was. With a texture on it,
/// every texel that moved is a pixel that changed.
fn checker() -> ImageData {
    let mut rgba8 = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            let dark = (x + y) % 2 == 0;
            let level = if dark { 30 } else { 230 };
            rgba8.extend_from_slice(&[level, level, level, 255]);
        }
    }
    ImageData {
        width: 32,
        height: 32,
        rgba8,
    }
}

/// The test human, uploaded the way a character arrives: primitive zero on the renderer, the
/// rest as parts, and every primitive told the model's morph names so its own targets answer to
/// the weights the entity drives.
struct Human {
    model: ModelData,
    renderer: SkinnedMeshRenderer,
    parts: MeshParts,
}

impl Human {
    fn shape(&self, name: &str) -> usize {
        self.model
            .morph_names
            .iter()
            .position(|shape| shape == name)
            .unwrap_or_else(|| panic!("the ARKit list has {name}"))
    }
}

fn upload_human(renderer: &mut Renderer, textured: bool) -> Human {
    let model = test_human(TestHumanOptions {
        segments: 12,
        ..Default::default()
    });
    let texture = textured.then(|| renderer.upload_texture(&checker()));
    let uploaded: Vec<_> = model
        .primitives
        .iter()
        .enumerate()
        .map(|(index, primitive)| {
            // A colour per primitive, so one primitive moving over another changes pixels.
            let shade = 0.2 + 0.12 * (index % 6) as f32;
            let material = renderer.create_material(MaterialDesc {
                template: MaterialTemplate::Unlit,
                base_color: [0.9, shade, 1.0 - shade, 1.0],
                base_color_texture: texture.map(Into::into),
                ..Default::default()
            });
            (
                renderer.upload_mesh_with_morphs(&primitive.mesh, &model.morph_names),
                material,
            )
        })
        .collect();
    let mut uploaded = uploaded.into_iter();
    let (mesh, material) = uploaded.next().expect("the figure has primitives");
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

/// The figure, seen close enough that its face fills the frame.
fn face_world(human: &Human, weights: Vec<f32>) -> (World, Entity) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_translation(Vec3::new(0.0, 1.66, -0.45))
            .looking_at(Vec3::new(0.0, 1.66, 0.0), Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            near: 0.05,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let entity = world.spawn_bundle((
        Transform::default(),
        human.renderer.clone(),
        human.parts.clone(),
        MorphWeights { weights },
    ));
    (world, entity)
}

/// The compute path and the vertex path shape the same face.
///
/// One applies the shapes in a compute pass, over a sparse record table, in whatever order its
/// lanes finish; the other applies eight of them in every vertex shader that draws the face,
/// out of a half-precision texture. The arithmetic is the same arithmetic in a different order
/// at a different precision, so the frames are not expected to be equal to the bit -- but a
/// pixel off by more than a couple of levels, or more than a fraction of a percent of them off
/// at all, is a difference in what was drawn.
#[test]
fn the_vertex_path_shapes_a_face_the_way_the_compute_pass_does() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    if !renderer.gpu_skinning() {
        eprintln!("skipping: this device poses nothing on the GPU");
        return;
    }
    // Flat colours rather than the checker the other tests wear: a checker turns a micron of
    // disagreement between two paths into two hundred levels of pixel, which measures the
    // texture's contrast rather than the deformation. Against flat colour the comparison is
    // the silhouette, which is what a shape being applied differently would actually move.
    let human = upload_human(&mut renderer, false);
    let shapes = human.model.morph_names.len();
    let mut weights = vec![0.0; shapes];
    for (slot, weight) in [
        (human.shape("jawOpen"), 0.9),
        (human.shape("mouthSmileLeft"), 0.6),
        (human.shape("browInnerUp"), 0.4),
    ] {
        weights[slot] = weight;
    }
    let (world, _) = face_world(&human, weights);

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
        "a pixel differs by {worst} levels between the compute and vertex blendshape paths",
    );
    assert!(
        differing * 200 < pixels,
        "{differing} of {pixels} pixels differ between the compute and vertex blendshape paths",
    );
}

/// Eight shapes reach a Downlevel draw, and they are the eight largest.
///
/// Twelve open shapes draw exactly what the largest eight of them draw on their own -- to the
/// byte, because the eight pairs the draw is given are the same eight pairs either way -- and
/// not what seven of them draw, which is how the test knows the eighth was carried at all.
#[test]
fn only_the_eight_largest_shapes_reach_a_downlevel_draw() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let human = upload_human(&mut renderer, true);
    let shapes = human.model.morph_names.len();
    // Twelve shapes over the mouth and jaw, at weights that fall away: their order is never in
    // doubt, so which eight are the largest is never in doubt either.
    let driven: Vec<(usize, f32)> = (0..12)
        .map(|i| (human.shape("jawOpen") + i, 0.9 - i as f32 * 0.06))
        .collect();
    let with = |count: usize| {
        let mut weights = vec![0.0; shapes];
        for (slot, weight) in driven.iter().take(count) {
            weights[*slot] = *weight;
        }
        face_world(&human, weights).0
    };

    let twelve = render(&mut renderer, &with(12));
    let eight = render(&mut renderer, &with(8));
    let seven = render(&mut renderer, &with(7));
    assert_eq!(
        twelve.rgba8, eight.rgba8,
        "a draw carrying twelve open shapes must draw exactly what its largest eight draw",
    );
    assert_ne!(
        eight.rgba8, seven.rgba8,
        "the eighth shape reached no pixel, so nothing here tests eight of anything",
    );
}

/// A tie for the last place goes to the lower index, and goes there every time.
///
/// Seven shapes are clearly in and two more are at exactly the same weight, competing for the
/// eighth place. Which of them wins is decided by sorting on `(Reverse(|weight|), index)`, so it
/// is the lower index, and it is the lower index in every frame on every machine -- which the
/// test checks by drawing the tie beside the answer it should resolve to.
#[test]
fn a_tie_for_the_last_shape_always_resolves_the_same_way() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let human = upload_human(&mut renderer, true);
    let shapes = human.model.morph_names.len();
    let first = human.shape("jawOpen");
    let mut tied = vec![0.0; shapes];
    for i in 0..7 {
        tied[first + i] = 0.9 - i as f32 * 0.05;
    }
    // Two shapes at exactly one weight, for one place.
    let (low, high) = (first + 7, first + 8);
    tied[low] = 0.3;
    tied[high] = 0.3;
    let mut resolved = tied.clone();
    resolved[high] = 0.0;

    let with_tie = render(&mut renderer, &face_world(&human, tied.clone()).0);
    let again = render(&mut renderer, &face_world(&human, tied).0);
    let lower_index = render(&mut renderer, &face_world(&human, resolved).0);
    assert_eq!(
        with_tie.rgba8, again.rgba8,
        "two frames of one scene must be the same frame",
    );
    assert_eq!(
        with_tie.rgba8, lower_index.rgba8,
        "the tie must go to the lower index, which is what makes it deterministic",
    );
}

/// A smile moves the mouth, and moves the mouth rather than the head.
///
/// `mouthSmileLeft` pulls the corner of the mouth up and out by a few millimetres and leaves the
/// brow, the nose and the skull exactly where they were. So the pixels it changes should be down
/// in the lower half of the frame, where the mouth is, and not scattered over the face -- which
/// is what tells a shape being applied apart from the whole head having shifted.
#[test]
fn a_smile_moves_the_mouth_on_the_downlevel_tier() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let human = upload_human(&mut renderer, true);
    let shapes = human.model.morph_names.len();
    let neutral = render(&mut renderer, &face_world(&human, vec![0.0; shapes]).0);
    let mut smiling = vec![0.0; shapes];
    smiling[human.shape("mouthSmileLeft")] = 1.0;
    let smile = render(&mut renderer, &face_world(&human, smiling).0);

    let mut changed = 0usize;
    let mut low = 0usize;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (a, b) = (neutral.pixel(x, y), smile.pixel(x, y));
            if (0..3).any(|c| a[c].abs_diff(b[c]) > 8) {
                changed += 1;
                // The camera looks at the head's centre, so the mouth is below the middle row.
                if y > SIZE / 2 {
                    low += 1;
                }
            }
        }
    }
    assert!(
        changed > 20,
        "an open smile changed {changed} pixels, which is not a mouth moving",
    );
    assert!(
        low * 5 >= changed * 4,
        "only {low} of {changed} changed pixels are in the lower face; a smile that moves the \
         whole head is not a smile",
    );
}

/// A cube with a shape that pushes one side out, so the silhouette says whether it was applied.
fn morphing_cube() -> MeshData {
    let mut mesh = MeshData::cube(0.5);
    let deltas: Vec<[f32; 3]> = mesh
        .positions
        .iter()
        .map(|p| {
            if p[0] > 0.0 {
                [0.6, 0.0, 0.0]
            } else {
                [0.0; 3]
            }
        })
        .collect();
    mesh.morph_targets
        .push(MorphTarget::from_dense("stretch", &deltas, None, None));
    mesh
}

/// A mesh with shapes and no skeleton morphs too.
///
/// It has no palette to be bound at, which is the one thing that made this a separate pipeline
/// rather than a flag: its entry point reads the pairs and the deltas and never asks for a
/// joint at all.
#[test]
fn an_unskinned_mesh_morphs_on_the_downlevel_tier() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    let mesh = renderer.upload_mesh_with_morphs(&morphing_cube(), &["stretch".to_owned()]);
    let material = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Unlit,
        base_color: [0.9, 0.3, 0.2, 1.0],
        ..Default::default()
    });
    let scene = |weight: f32| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_translation(Vec3::new(0.0, 0.0, -3.0)).looking_at(Vec3::ZERO, Vec3::Y),
            Camera {
                fov_y_radians: 45f32.to_radians(),
                near: 0.05,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer { mesh, material },
            MorphWeights {
                weights: vec![weight],
            },
        ));
        world
    };
    let lit = |image: &ImageData| {
        (0..SIZE * SIZE)
            .filter(|i| image.rgba8[*i as usize * 4] > 100)
            .count()
    };
    let neutral = render(&mut renderer, &scene(0.0));
    let stretched = render(&mut renderer, &scene(1.0));
    assert!(
        lit(&stretched) > lit(&neutral) * 5 / 4,
        "the stretched cube covers {} pixels and the neutral one {}; an unskinned mesh's \
         shapes reached nothing",
        lit(&stretched),
        lit(&neutral),
    );
    // A weight of zero is a weight of zero: the same pipeline, the same texture, no motion.
    assert_eq!(
        neutral.rgba8,
        render(&mut renderer, &scene(0.0)).rgba8,
        "a shape at zero must draw the neutral mesh exactly",
    );
}

/// A shape that is moving writes motion vectors of its own.
///
/// Nothing else in the frame records it: the model matrix says the head stood still and the
/// palette says the jaw did not turn. Without last frame's pairs bound beside this frame's, a
/// talking face hands the temporal filter a velocity of zero and smears across its own lips.
#[test]
fn a_moving_shape_writes_motion_vectors_on_the_vertex_path() {
    let _lock = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let human = upload_human(&mut renderer, false);
    let shapes = human.model.morph_names.len();
    let jaw = human.shape("jawOpen");
    // The vertex path, on a tier that has the pre-pass and the velocity view.
    renderer.set_gpu_skinning(false);
    renderer.set_debug_view(ackee_render::DebugView::Velocity);
    let open = |weight: f32| {
        let mut weights = vec![0.0; shapes];
        weights[jaw] = weight;
        face_world(&human, weights).0
    };
    // Two frames of the same expression: whatever the first frame had, the second has nothing
    // left to move by.
    render(&mut renderer, &open(0.0));
    let still = render(&mut renderer, &open(0.0));
    let moved = render(&mut renderer, &open(1.0));
    let velocity = |image: &ImageData| {
        (0..SIZE * SIZE)
            .map(|i| {
                let p = &image.rgba8[i as usize * 4..];
                u32::from(p[0]) + u32::from(p[1])
            })
            .sum::<u32>()
    };
    assert!(
        velocity(&moved) > velocity(&still) + 200,
        "a jaw dropping wrote {} of velocity against {} for a face standing still",
        velocity(&moved),
        velocity(&still),
    );
}

/// A mesh with no blendshapes is untouched by all of the above, on both tiers.
///
/// The morph path is a pipeline of its own, a bind group of its own and a vertex buffer of its
/// own, and none of them exist for a mesh with no targets -- even when the entity drawing it
/// carries weights, which is what a character with a face and a coat looks like. So a
/// four-influence skinned mesh and an unskinned static one draw the same frame with the weights
/// as without them, to the byte.
#[test]
fn a_mesh_with_no_shapes_draws_the_same_frame_with_weights_as_without() {
    let _lock = gpu_lock();
    for tier in [Tier::Full, Tier::Downlevel] {
        let Some(mut renderer) = headless_renderer(tier) else {
            return;
        };
        let model = test_human(TestHumanOptions {
            segments: 10,
            ..Default::default()
        });
        // The body: skinned, four influences, and no targets at all.
        let body = model
            .primitives
            .iter()
            .find(|primitive| primitive.mesh.morph_targets.is_empty())
            .expect("the figure has a primitive without shapes");
        let skinned = renderer.upload_mesh(&body.mesh);
        let statics = renderer.upload_mesh(&MeshData::cube(0.3));
        let material = renderer.create_material(MaterialDesc {
            template: MaterialTemplate::Unlit,
            base_color: [0.8, 0.5, 0.2, 1.0],
            ..Default::default()
        });
        let skeleton = model.skeleton.clone().expect("rigged");
        let scene = |weights: Option<Vec<f32>>| {
            let mut world = World::new();
            world.spawn_bundle((
                Transform::from_translation(Vec3::new(0.0, 1.0, -3.0))
                    .looking_at(Vec3::new(0.0, 1.0, 0.0), Vec3::Y),
                Camera {
                    fov_y_radians: 45f32.to_radians(),
                    near: 0.05,
                    clear_color: [0.0, 0.0, 0.0, 1.0],
                    ..Default::default()
                },
            ));
            let character = world.spawn_bundle((
                Transform::default(),
                SkinnedMeshRenderer {
                    mesh: skinned,
                    material,
                    joints: skeleton.palette(&skeleton.rest_pose()),
                },
            ));
            world.spawn_bundle((
                Transform::from_xyz(0.8, 1.0, 0.0),
                MeshRenderer {
                    mesh: statics,
                    material,
                },
            ));
            if let Some(weights) = weights {
                world
                    .insert(character, MorphWeights { weights })
                    .expect("the character is alive");
            }
            world
        };
        let plain = render(&mut renderer, &scene(None));
        let with_weights = render(&mut renderer, &scene(Some(vec![1.0; 52])));
        assert_eq!(
            plain.rgba8, with_weights.rgba8,
            "on {tier:?}, a mesh with no blendshapes drew differently once the entity carried \
             weights it has no targets for",
        );
    }
}
