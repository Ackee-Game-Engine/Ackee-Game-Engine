//! The glTF material extensions: the layers over the base slab.
//!
//! Frames are rendered without tonemapping or bloom, so pixels are the linear light values
//! (sRGB-encoded). Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MaterialExtensions, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, Exposure, MaterialDesc, MeshRenderer, PostSettings, RenderError,
    Renderer, Tier,
};
use ackee_scene::Transform;

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 96;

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

/// A sphere at the origin, lit by one light from the upper left, seen from +Z.
fn sphere_world(renderer: &mut Renderer, desc: MaterialDesc) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 64, 32));
    let material = renderer.create_material(desc);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(0.6, -0.6, -1.0).normalize(), Vec3::Y),
        DirectionalLight {
            // Dim enough that a highlight has somewhere to go: at a kilolux the sphere is a
            // white disk and every comparison is 255 against 255.
            intensity: 0.15,
            color: [1.0; 3],
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: sphere,
            material,
        },
    ));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The brightest pixels along a row, as (x, value) pairs above a threshold.
fn bright_runs(image: &ImageData, y: u32, threshold: u8) -> Vec<(u32, u8)> {
    (0..SIZE)
        .map(|x| (x, image.pixel(x, y)[0]))
        .filter(|&(_, v)| v > threshold)
        .collect()
}

/// How many separate runs of bright pixels a row has.
fn peak_count(image: &ImageData, y: u32, threshold: u8) -> usize {
    let lit = bright_runs(image, y, threshold);
    let mut runs = 0;
    let mut previous = None;
    for (x, _) in lit {
        if previous.is_none_or(|p| x > p + 1) {
            runs += 1;
        }
        previous = Some(x);
    }
    runs
}

#[test]
fn a_plain_material_renders_as_it_did_before_there_were_layers() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let plain = MaterialDesc {
        base_color: [0.6, 0.2, 0.2, 1.0],
        roughness: 0.4,
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, plain);
    let before = render(&mut renderer, &world);

    // Saying the defaults out loud must be the same picture as saying nothing: an index of
    // refraction of 1.5 is the 0.04 the shader used to hard-code, a specular of one is no
    // change, and every layer is off.
    let spelled_out = MaterialDesc {
        base_color: [0.6, 0.2, 0.2, 1.0],
        roughness: 0.4,
        extensions: MaterialExtensions::default(),
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, spelled_out);
    let after = render(&mut renderer, &world);
    assert_eq!(after.rgba8, before.rgba8, "the defaults moved a pixel");
}

#[test]
fn a_clearcoat_sphere_shows_two_highlights() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // A rough base under a smooth coat: the base's highlight is a broad one and the coat's is
    // a tight one on top of it, and a row through them crosses two peaks rather than one.
    let base = MaterialDesc {
        base_color: [0.5, 0.0, 0.0, 1.0],
        roughness: 0.75,
        metallic: 0.0,
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, base);
    let plain = render(&mut renderer, &world);

    let coated = MaterialDesc {
        extensions: MaterialExtensions {
            clearcoat: 1.0,
            clearcoat_roughness: 0.03,
            ..Default::default()
        },
        ..base
    };
    let world = sphere_world(&mut renderer, coated);
    let lacquered = render(&mut renderer, &world);

    // The coat adds a highlight the rough base does not have: somewhere on the sphere a pixel
    // is much brighter than it was.
    let brightest = |image: &ImageData| {
        (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .map(|(x, y)| image.pixel(x, y)[0])
            .max()
            .unwrap_or(0)
    };
    assert!(
        u32::from(brightest(&lacquered)) > u32::from(brightest(&plain)) + 20,
        "the coat's highlight is brighter than the base's: {} -> {}",
        brightest(&plain),
        brightest(&lacquered)
    );
    // And it is a *second* highlight, not a brighter version of the first: the coat's is a
    // tight spot inside the base's broad one, so far fewer pixels are at the top of it than
    // are merely lit.
    let above = |image: &ImageData, threshold: u8| {
        (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y)[0] > threshold)
            .count()
    };
    let tight = above(&lacquered, 130);
    let broad = above(&lacquered, 50);
    assert!(tight > 0, "the coat has a highlight at all");
    assert!(
        broad > tight * 4,
        "and it is a tight spot inside a broad one: {tight} pixels at the top of \
         {broad} lit ones"
    );
    assert_eq!(
        above(&plain, 130),
        0,
        "the uncoated sphere never gets that bright"
    );
}

#[test]
fn sheen_brightens_grazing_angles() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let cloth = MaterialDesc {
        base_color: [0.2, 0.2, 0.25, 1.0],
        roughness: 0.9,
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, cloth);
    let plain = render(&mut renderer, &world);

    let fuzzy = MaterialDesc {
        extensions: MaterialExtensions {
            sheen_color: [1.0, 1.0, 1.0],
            sheen_roughness: 0.3,
            ..Default::default()
        },
        ..cloth
    };
    let world = sphere_world(&mut renderer, fuzzy);
    let sheened = render(&mut renderer, &world);

    // The middle of the sphere faces the camera; its edge is the grazing angle. Sheen belongs
    // at the edge.
    let y = SIZE / 2;
    let centre = |image: &ImageData| i32::from(image.pixel(SIZE / 2, y)[0]);
    // The lit limb, a few pixels inside the silhouette on the light's side.
    let limb = |image: &ImageData| {
        (0..SIZE)
            .filter(|&x| image.pixel(x, y)[0] > 2)
            .map(|x| i32::from(image.pixel(x, y)[0]))
            .next()
            .unwrap_or(0)
    };
    let centre_gain = centre(&sheened) - centre(&plain);
    let limb_gain = limb(&sheened) - limb(&plain);
    assert!(
        limb_gain > centre_gain,
        "sheen belongs at the grazing angle: the limb gained {limb_gain} and the middle \
         {centre_gain}"
    );
    assert!(limb_gain > 2, "and it is visible at all: {limb_gain}");
}

#[test]
fn anisotropy_stretches_the_highlight_along_the_tangent() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let metal = MaterialDesc {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 0.3,
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, metal);
    let round = render(&mut renderer, &world);

    let brushed = MaterialDesc {
        extensions: MaterialExtensions {
            anisotropy: 0.9,
            ..Default::default()
        },
        ..metal
    };
    let world = sphere_world(&mut renderer, brushed);
    let streaked = render(&mut renderer, &world);

    // The highlight's extent across and down: an anisotropic one is no longer a disk.
    let extent = |image: &ImageData| {
        let lit: Vec<(u32, u32)> = (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y)[0] > 180)
            .collect();
        if lit.is_empty() {
            return (0.0, 0.0);
        }
        let xs: Vec<u32> = lit.iter().map(|&(x, _)| x).collect();
        let ys: Vec<u32> = lit.iter().map(|&(_, y)| y).collect();
        (
            (xs.iter().max().unwrap() - xs.iter().min().unwrap()) as f32,
            (ys.iter().max().unwrap() - ys.iter().min().unwrap()) as f32,
        )
    };
    let (rx, ry) = extent(&round);
    let (ax, ay) = extent(&streaked);
    assert!(rx > 0.0 && ry > 0.0, "the isotropic highlight is there");
    assert!(ax > 0.0 && ay > 0.0, "and so is the anisotropic one");
    let round_ratio = rx / ry.max(1.0);
    let streak_ratio = ax / ay.max(1.0);
    assert!(
        (streak_ratio - round_ratio).abs() > 0.25,
        "an anisotropic highlight is not the shape an isotropic one is: {round_ratio} vs \
         {streak_ratio}"
    );
}

#[test]
fn a_higher_index_of_refraction_reflects_more() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // A black sphere: what is left is the specular reflection and nothing else, so the light
    // in the frame *is* the reflectance. Rough enough that the highlight is a shape rather
    // than a clipped point.
    let plastic = MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        roughness: 0.5,
        metallic: 0.0,
        ..Default::default()
    };
    // The whole frame's light, which is the reflected energy however it is spread.
    let energy = |image: &ImageData| {
        (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .map(|(x, y)| u64::from(image.pixel(x, y)[0]))
            .sum::<u64>()
    };

    let world = sphere_world(&mut renderer, plastic);
    let ordinary = energy(&render(&mut renderer, &world));

    let world = sphere_world(
        &mut renderer,
        MaterialDesc {
            extensions: MaterialExtensions {
                ior: 2.4,
                ..Default::default()
            },
            ..plastic
        },
    );
    let diamond = energy(&render(&mut renderer, &world));
    assert!(
        diamond > ordinary * 3 / 2,
        "an index of 2.4 reflects far more than one of 1.5: {ordinary} vs {diamond}"
    );

    // And turning the specular off takes the reflection away entirely.
    let world = sphere_world(
        &mut renderer,
        MaterialDesc {
            extensions: MaterialExtensions {
                specular: 0.0,
                ..Default::default()
            },
            ..plastic
        },
    );
    let matte = energy(&render(&mut renderer, &world));
    assert!(
        matte * 4 < ordinary,
        "a specular of zero leaves almost nothing: {ordinary} vs {matte}"
    );
}

#[test]
fn emissive_strength_multiplies_the_emissive() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let dim = MaterialDesc {
        base_color: [0.0; 4],
        emissive: [0.05, 0.05, 0.05],
        ..Default::default()
    };
    let world = sphere_world(&mut renderer, dim);
    let faint = render(&mut renderer, &world);

    let strong = MaterialDesc {
        extensions: MaterialExtensions {
            emissive_strength: 8.0,
            ..Default::default()
        },
        ..dim
    };
    let world = sphere_world(&mut renderer, strong);
    let bright = render(&mut renderer, &world);
    let middle = |image: &ImageData| image.pixel(SIZE / 2, SIZE / 2)[0];
    assert!(
        u32::from(middle(&bright)) > u32::from(middle(&faint)) + 40,
        "eight times the emissive is brighter: {} -> {}",
        middle(&faint),
        middle(&bright)
    );
}

#[test]
fn peak_count_finds_separate_runs() {
    // A guard on the test's own helper, which the clearcoat test leans on.
    let image = ImageData {
        width: SIZE,
        height: 1,
        rgba8: (0..SIZE)
            .flat_map(|x| {
                let v = if x == 10 || x == 11 || x == 40 {
                    255
                } else {
                    0
                };
                [v, v, v, 255]
            })
            .collect(),
    };
    assert_eq!(peak_count(&image, 0, 128), 2);
    assert_eq!(peak_count(&image, 0, 255), 0);
}

/// Green glass in front of a red cube: what comes through is tinted by what the volume
/// absorbed on the way, which is Beer-Lambert and not a colour multiply.
///
/// The Full tier only. A transmissive surface reads the lit frame, and the copy of it is the
/// frame before this one -- so the test renders twice with a still camera, where the previous
/// frame is this frame. The Downlevel tier has no copy to read and refracts the environment
/// instead, which a black sky has nothing in.
#[test]
fn green_glass_tints_a_red_cube_behind_it() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // Reflections keep the copy of the lit frame that transmission reads.
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        reflections: Some(Default::default()),
        ..Default::default()
    });
    let cube = renderer.upload_mesh(&MeshData::cube(1.4));
    let pane = renderer.upload_mesh(&MeshData::cube(0.1));
    let red = renderer.create_material(MaterialDesc {
        base_color: [0.0; 4],
        emissive: [1.0, 0.0, 0.0],
        ..Default::default()
    });

    let frame = |renderer: &mut Renderer, glass: Option<MaterialDesc>| {
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
            Camera {
                fov_y_radians: 45f32.to_radians(),
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
            DirectionalLight {
                intensity: 0.0,
                ambient: [0.0; 3],
                shadows: false,
                ..Default::default()
            },
        ));
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, -1.0),
            MeshRenderer {
                mesh: cube,
                material: red,
            },
        ));
        if let Some(glass) = glass {
            let material = renderer.create_material(glass);
            world.spawn_bundle((
                Transform::from_xyz(0.0, 0.0, 1.0),
                MeshRenderer {
                    mesh: pane,
                    material,
                },
            ));
        }
        // Twice: the first frame fills the copy the second one reads through the glass.
        renderer.render_world(&world).unwrap();
        renderer.render_world(&world).unwrap();
        renderer.read_pixels().unwrap()
    };

    let bare = frame(&mut renderer, None);
    let middle = bare.pixel(SIZE / 2, SIZE / 2);
    assert!(
        middle[0] > 200 && middle[1] < 20,
        "the cube is red to begin with: {middle:?}"
    );

    let glass = MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        roughness: 0.02,
        extensions: MaterialExtensions {
            transmission: 1.0,
            ior: 1.5,
            // A volume a meter deep that lets green through and absorbs red.
            thickness: 1.0,
            attenuation_distance: 1.0,
            attenuation_color: [0.05, 0.9, 0.05],
            ..Default::default()
        },
        ..Default::default()
    };
    let through = frame(&mut renderer, Some(glass));
    let tinted = through.pixel(SIZE / 2, SIZE / 2);
    assert!(
        tinted[0] < middle[0] / 2,
        "the glass absorbed the red: {middle:?} -> {tinted:?}"
    );
}

// ----- the layers under a lamp and a panel --------------------------------------------------

/// The same sphere, lit by a lamp instead of by the sun.
///
/// A point light rather than a directional one, because that is the path the layers did not
/// reach: `local_light_contribution` took the unlayered signature, so a coated sphere under a
/// lamp was shaded as though it had no coat.
fn lamplit_sphere_world(renderer: &mut Renderer, desc: MaterialDesc) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(1.0, 64, 32));
    let material = renderer.create_material(desc);
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    // A sun that shines nothing, which is how the frame's ambient is turned off: without it the
    // hemisphere term lights the sphere and the lamp is not what the test is measuring.
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        DirectionalLight {
            intensity: 0.0,
            color: [1.0; 3],
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    // Off to one side and above, so the highlight is on the sphere rather than on its rim, at
    // the lumens that put about the same light on it as the directional version's kilolux.
    world.spawn_bundle((
        Transform::from_xyz(1.6, 1.6, 2.6),
        ackee_render::PointLight {
            color: [1.0; 3],
            intensity: 12000.0,
            range: 40.0,
            shadows: false,
            radius: 0.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: sphere,
            material,
        },
    ));
    world
}

#[test]
fn a_clearcoat_sphere_shows_its_coat_highlight_under_a_lamp_as_well() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let base = MaterialDesc {
        base_color: [0.5, 0.0, 0.0, 1.0],
        roughness: 0.75,
        metallic: 0.0,
        ..Default::default()
    };
    let world = lamplit_sphere_world(&mut renderer, base);
    let plain = render(&mut renderer, &world);

    let coated = MaterialDesc {
        extensions: MaterialExtensions {
            clearcoat: 1.0,
            clearcoat_roughness: 0.03,
            ..Default::default()
        },
        ..base
    };
    let world = lamplit_sphere_world(&mut renderer, coated);
    let lacquered = render(&mut renderer, &world);

    let brightest = |image: &ImageData| {
        (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .map(|(x, y)| image.pixel(x, y)[0])
            .max()
            .unwrap_or(0)
    };
    assert!(
        u32::from(brightest(&lacquered)) > u32::from(brightest(&plain)) + 20,
        "a lamp brings the coat's highlight out too: {} -> {}",
        brightest(&plain),
        brightest(&lacquered),
    );
    // And it is a tight spot inside the base's broad one, as it is under the sun.
    let above = |image: &ImageData, threshold: u8| {
        (0..SIZE)
            .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
            .filter(|&(x, y)| image.pixel(x, y)[0] > threshold)
            .count()
    };
    let tight = above(&lacquered, 130);
    let broad = above(&lacquered, 50);
    assert!(tight > 0, "the coat has a highlight at all");
    assert!(
        broad > tight * 4,
        "and it is a tight spot inside a broad one: {tight} pixels at the top of {broad} lit ones",
    );
}

/// A material with no layers is shaded by the unlayered path under a lamp and a panel as well,
/// and that path is untouched by the layered one beside it.
///
/// The same check `a_plain_material_renders_as_it_did_before_there_were_layers` makes of the
/// directional path, made of the local and area ones: saying the defaults out loud is the same
/// picture as saying nothing, down to the byte.
#[test]
fn a_plain_material_under_a_lamp_and_a_panel_is_the_frame_it_always_was() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let plain = MaterialDesc {
        base_color: [0.6, 0.2, 0.2, 1.0],
        roughness: 0.4,
        ..Default::default()
    };
    let with_lights = |renderer: &mut Renderer, desc: MaterialDesc| {
        let mut world = lamplit_sphere_world(renderer, desc);
        world.spawn_bundle((
            Transform::from_xyz(-1.8, 0.4, 2.4).looking_at(Vec3::ZERO, Vec3::Y),
            ackee_render::RectLight {
                color: [1.0; 3],
                intensity: 600.0,
                size: [1.2, 0.8],
                range: 40.0,
                two_sided: false,
                ..Default::default()
            },
        ));
        render(renderer, &world)
    };
    let before = with_lights(&mut renderer, plain);
    let spelled_out = MaterialDesc {
        base_color: [0.6, 0.2, 0.2, 1.0],
        roughness: 0.4,
        extensions: MaterialExtensions::default(),
        ..Default::default()
    };
    let after = with_lights(&mut renderer, spelled_out);
    assert_eq!(
        after.rgba8, before.rgba8,
        "a lamp and a panel move a pixel of an unlayered sphere",
    );
    // And the frame is actually lit by them, so the comparison is of something.
    let lit = before
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 8 || p[1] > 8 || p[2] > 8)
        .count();
    assert!(lit > 200, "the lamp and the panel lit the sphere: {lit} px");
}
