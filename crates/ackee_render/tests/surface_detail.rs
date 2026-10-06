//! Levels of detail, decals and parallax: the three ways this milestone changes what a
//! surface looks like without changing the surface.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
//! is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::decals::DecalDesc;
use ackee_render::{
    Camera, Decal, DirectionalLight, Exposure, LodLevel, MaterialDesc, MeshLods, MeshPart,
    MeshParts, MeshRenderer, PostSettings, RenderError, Renderer, TextureOptions, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 128;

fn headless_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(SIZE, SIZE)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != Tier::Full {
                eprintln!("skipping: decals and parallax are the Full tier's");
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// A camera at `distance` looking at the origin, under a sun over its shoulder.
fn scene(distance: f32) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, distance).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            near: 0.05,
            far: distance * 20.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -0.4, -1.0), Vec3::Y),
        DirectionalLight {
            color: [1.0; 3],
            intensity: 1.0,
            ambient: [0.05; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world
}

#[test]
fn a_model_takes_the_level_its_size_on_screen_asks_for() {
    // The selection is arithmetic, so it is checked as arithmetic: no GPU needed.
    let lods = MeshLods {
        levels: vec![
            LodLevel {
                mesh: ackee_core::Handle::from_raw_parts(0, 1),
                material: None,
                screen_size: 0.5,
            },
            LodLevel {
                mesh: ackee_core::Handle::from_raw_parts(0, 1),
                material: None,
                screen_size: 0.2,
            },
            LodLevel {
                mesh: ackee_core::Handle::from_raw_parts(0, 1),
                material: None,
                screen_size: 0.0,
            },
        ],
        fade_band: 0.1,
        level_parts: Vec::new(),
    };
    // Filling the screen: the finest level, whole.
    assert_eq!(lods.select(0.9), (0, 1.0));
    // Well under the first threshold but over the second: the middle level, whole.
    assert_eq!(lods.select(0.3), (1, 1.0));
    // Smaller than every threshold: the coarsest.
    assert_eq!(lods.select(0.01), (2, 1.0));
    // Just inside the first crossover: the fine level, with some of the coarse one showing
    // through. The band is a tenth of 0.5, so 0.48 is two fifths of the way across it.
    let (index, fade) = lods.select(0.48);
    assert_eq!(index, 0);
    assert!(
        (fade - 0.6).abs() < 1e-5,
        "two fifths across the band leaves three fifths of the fine level: {fade}"
    );
}

#[test]
fn both_levels_are_on_screen_during_the_crossover() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // Two meshes of the same size and very different colours, so which one a pixel came from
    // is readable off the frame. A real pair of levels differ in triangles, not in colour;
    // this pair differ in colour so that the crossover can be seen at all.
    let fine = renderer.upload_mesh(&MeshData::sphere(1.0, 32, 16));
    let coarse = renderer.upload_mesh(&MeshData::sphere(1.0, 6, 4));
    let red = renderer.create_material(MaterialDesc {
        base_color: [1.0, 0.0, 0.0, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    let blue = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 1.0, 1.0],
        roughness: 1.0,
        ..Default::default()
    });

    let colours = |renderer: &mut Renderer, screen_size: f32, band: f32| {
        // The model's size on screen is set by putting the camera where it makes one. The
        // renderer measures the sphere that bounds the mesh's box, which for a ball of radius
        // one is root three across its diagonal, and the default sixty-degree lens has a Y
        // scale of root three as well -- so the size on screen is 3 / distance.
        let distance = 3.0 / screen_size.max(1e-3);
        let mut world = scene(distance);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: fine,
                material: red,
            },
            MeshLods {
                levels: vec![
                    LodLevel {
                        mesh: fine,
                        material: Some(red),
                        screen_size: 0.4,
                    },
                    LodLevel {
                        mesh: coarse,
                        material: Some(blue),
                        screen_size: 0.0,
                    },
                ],
                fade_band: band,
                level_parts: Vec::new(),
            },
        ));
        let image = render(renderer, &world);
        let mut reds = 0;
        let mut blues = 0;
        for chunk in image.rgba8.as_chunks::<4>().0 {
            if chunk[0] > 40 && chunk[2] < 40 {
                reds += 1;
            }
            if chunk[2] > 40 && chunk[0] < 40 {
                blues += 1;
            }
        }
        (reds, blues)
    };

    // Comfortably above the threshold: the fine level alone.
    let (reds, blues) = colours(&mut renderer, 0.8, 0.1);
    assert!(reds > 0 && blues == 0, "fine level alone: {reds} {blues}");
    // Comfortably below it: the coarse level alone.
    let (reds, blues) = colours(&mut renderer, 0.1, 0.1);
    assert!(blues > 0 && reds == 0, "coarse level alone: {reds} {blues}");
    // Inside the crossover: the threshold is 0.4 and a band of half of it reaches down to
    // 0.2, so 0.3 is halfway across and the two levels share the pixels evenly.
    let (reds, blues) = colours(&mut renderer, 0.3, 0.5);
    assert!(
        reds > 0 && blues > 0,
        "both levels during the fade: {reds} {blues}"
    );
}

/// A model whose levels carry their own further primitives: a tree's trunk and its crown,
/// coarser together, and a far level that is one shell. Near, the crown is the fine one; far,
/// the far level's own crown; furthest, no crown at all -- the shell alone. And a model whose
/// levels carry none keeps its crown at every distance, as models always did.
#[test]
fn each_level_draws_its_own_further_primitives() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    let ball = |renderer: &mut Renderer, y: f32| {
        let mut mesh = MeshData::sphere(0.5, 16, 8);
        for p in &mut mesh.positions {
            p[1] += y;
        }
        renderer.upload_mesh(&mesh)
    };
    let trunk = ball(&mut renderer, -0.5);
    let crown = ball(&mut renderer, 0.5);
    let flat = |renderer: &mut Renderer, colour: [f32; 3]| {
        renderer.create_material(MaterialDesc {
            template: ackee_render::MaterialTemplate::Unlit,
            base_color: [colour[0], colour[1], colour[2], 1.0],
            ..Default::default()
        })
    };
    let brown = flat(&mut renderer, [0.6, 0.3, 0.0]);
    let green = flat(&mut renderer, [0.0, 0.8, 0.0]);
    let teal = flat(&mut renderer, [0.0, 0.5, 0.8]);
    let grey = flat(&mut renderer, [0.5, 0.5, 0.5]);
    let lods = |level_parts: Vec<Vec<MeshPart>>| MeshLods {
        levels: vec![
            LodLevel {
                mesh: trunk,
                material: None,
                screen_size: 0.4,
            },
            LodLevel {
                mesh: trunk,
                material: None,
                screen_size: 0.15,
            },
            LodLevel {
                mesh: trunk,
                material: Some(grey),
                screen_size: 0.0,
            },
        ],
        fade_band: 0.0,
        level_parts,
    };
    // What a frame has in it: the crown's colours and the shell's.
    let seen = |renderer: &mut Renderer, screen_size: f32, lods: MeshLods| {
        // The trunk's box is a unit cube's half, so its bounding sphere is root three over two
        // across, and the lens's Y scale is root three: the size on screen is 1.5 / distance.
        let distance = 1.5 / screen_size;
        let mut world = scene(distance);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: trunk,
                material: brown,
            },
            MeshParts {
                parts: vec![MeshPart {
                    mesh: crown,
                    material: green,
                }],
            },
            lods,
        ));
        let image = render(renderer, &world);
        let count = |test: &dyn Fn(&[u8; 4]) -> bool| {
            image
                .rgba8
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| test(p))
                .count()
        };
        (
            count(&|p| p[1] > 150 && p[0] < 30 && p[2] < 30),
            count(&|p| p[2] > 150 && p[1] > 80 && p[0] < 30),
            count(&|p| p[0] > 100 && p[0].abs_diff(p[1]) < 8 && p[1].abs_diff(p[2]) < 8),
        )
    };
    let own = || {
        vec![
            vec![MeshPart {
                mesh: crown,
                material: green,
            }],
            vec![MeshPart {
                mesh: crown,
                material: teal,
            }],
            Vec::new(),
        ]
    };
    let (green_px, teal_px, _) = seen(&mut renderer, 0.8, lods(own()));
    assert!(
        green_px > 0 && teal_px == 0,
        "near: the fine crown ({green_px}, {teal_px})"
    );
    let (green_px, teal_px, _) = seen(&mut renderer, 0.25, lods(own()));
    assert!(
        teal_px > 0 && green_px == 0,
        "middle: the level's own crown ({green_px}, {teal_px})"
    );
    let (green_px, teal_px, grey_px) = seen(&mut renderer, 0.1, lods(own()));
    assert!(
        green_px == 0 && teal_px == 0 && grey_px > 0,
        "far: the shell alone, in the level's own material ({green_px}, {teal_px}, {grey_px})"
    );
    // Without level parts the entity's crown draws at every distance.
    let (green_px, teal_px, _) = seen(&mut renderer, 0.1, lods(Vec::new()));
    assert!(
        green_px > 0 && teal_px == 0,
        "the old rule: the crown always ({green_px}, {teal_px})"
    );
}

#[test]
fn a_decal_paints_the_surface_inside_its_box_and_nothing_outside_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A curved panel, so the decal has something to follow: a cylinder would do, and a sphere
    // is one line. What matters is that the surface under the decal is not flat.
    let ball = renderer.upload_mesh(&MeshData::sphere(1.0, 48, 24));
    let grey = renderer.create_material(MaterialDesc {
        base_color: [0.6, 0.6, 0.6, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Default::default()
    });
    let mut world = scene(4.0);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: ball,
            material: grey,
        },
    ));
    let plain = render(&mut renderer, &world);

    // A box over the front of the ball, projecting towards it: -Z is the projector's forward,
    // and the camera is at +Z, so an entity left unrotated projects away from the camera and
    // onto the face it can see.
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 1.0).with_scale(Vec3::new(0.5, 0.5, 1.5)),
        Decal {
            desc: DecalDesc {
                base_color: [0.0, 1.0, 0.0, 1.0],
                angle_fade: 80.0,
                edge_fade: 0.05,
                ..Default::default()
            },
        },
    ));
    let painted = render(&mut renderer, &world);

    let greenest = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        f32::from(p[1]) - f32::from(p[0])
    };
    let centre = greenest(&painted, SIZE / 2, SIZE / 2);
    assert!(
        centre > 20.0,
        "the middle of the ball is painted: {:?}",
        painted.pixel(SIZE / 2, SIZE / 2)
    );
    // The decal's box is a quarter of the ball across, so the ball's edge is outside it.
    let edge_x = SIZE / 2 + SIZE / 4;
    assert!(
        greenest(&painted, edge_x, SIZE / 2) < 5.0,
        "and the edge of the ball is not: {:?}",
        painted.pixel(edge_x, SIZE / 2)
    );
    assert_ne!(plain.rgba8, painted.rgba8, "a decal changes the frame");
}

#[test]
fn parallax_moves_the_surface_under_a_grazing_eye() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer() else {
        return;
    };
    // A chequered height map: half the surface is at the top of its relief and half at the
    // bottom, so where the eye lands is something the frame can show.
    let mut checks = ImageData {
        width: 64,
        height: 64,
        rgba8: vec![0; 64 * 64 * 4],
    };
    for y in 0..64u32 {
        for x in 0..64u32 {
            let high = ((x / 8) + (y / 8)) % 2 == 0;
            let value = if high { 255 } else { 0 };
            let at = ((y * 64 + x) * 4) as usize;
            checks.rgba8[at..at + 4].copy_from_slice(&[value, value, value, 255]);
        }
    }
    let height = renderer.upload_texture_with(&checks, TextureOptions::TABLE);
    let albedo = renderer.upload_texture(&checks);

    let plane = renderer.upload_mesh(&MeshData::plane(4.0, 1.0));
    let look = |renderer: &mut Renderer, scale: f32| {
        let material = renderer.create_material(MaterialDesc {
            base_color: [1.0; 4],
            base_color_texture: Some(albedo.into()),
            height_texture: Some(height.into()),
            height_scale: scale,
            roughness: 1.0,
            ..Default::default()
        });
        let mut world = World::new();
        // Low over the plane and looking along it: parallax does nothing face on and
        // everything at a grazing angle.
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.35, 2.0).looking_at(Vec3::new(0.0, 0.0, -1.5), Vec3::Y),
            Camera {
                near: 0.05,
                far: 40.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::new(0.0, -1.0, -0.2), Vec3::Z),
            DirectionalLight {
                color: [1.0; 3],
                intensity: 1.0,
                ambient: [0.1; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: plane,
                material,
            },
        ));
        render(renderer, &world).rgba8
    };

    let flat = look(&mut renderer, 0.0);
    let relief = look(&mut renderer, 0.08);
    let moved = flat
        .as_chunks::<4>()
        .0
        .iter()
        .zip(relief.as_chunks::<4>().0)
        .filter(|(a, b)| a[0].abs_diff(b[0]) > 20)
        .count();
    assert!(
        moved > 200,
        "a height map moves where the eye lands at a grazing angle: {moved} pixels"
    );
    // And with no depth to walk, the two are the same frame.
    let again = look(&mut renderer, 0.0);
    assert_eq!(flat, again, "parallax off is the frame it always was");
}
