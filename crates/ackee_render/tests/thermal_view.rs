//! What a thermal imager sees (ADR 0159): surfaces by how warm they are, an entity's heat down its
//! hierarchy, the sky cold, fog and smoke seen through unless made to hide.
//!
//! The Full tier draws it; the Downlevel tier draws the frame it drew. Skips (passes with a
//! message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_render::fog::FogSettings;
use ackee_render::{
    Camera, DebugView, DirectionalLight, Heat, MaterialDesc, MaterialTemplate, MeshRenderer,
    ParticleEmitter, RenderError, Renderer, TerrainDesc, TerrainLayerLook, TerrainRenderer,
    ThermalView, Tier,
};
use ackee_scene::Transform;
use ackee_scene::format::ParticlesDesc;
use ackee_scene::hierarchy::{propagate_transforms, set_parent};
use ackee_terrain::{TerrainAsset, TerrainLayer};

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const WIDTH: u32 = 240;
const HEIGHT: u32 = 160;
/// No noise and every pixel its own, so a pixel is how warm what it shows is.
const CLEAN: ThermalView = ThermalView {
    white_hot: true,
    gain: 1.0,
    noise: 0.0,
    resolution: 1.0,
};

fn headless_renderer(tier: Tier) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(WIDTH, HEIGHT)) {
        Ok(mut renderer) => {
            if renderer.caps().tier != tier
                && let Err(message) = renderer.set_tier(tier)
            {
                eprintln!("skipping {tier:?}: {message}");
                return None;
            }
            Some(renderer)
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

fn render(renderer: &mut Renderer, world: &World, name: &str) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.render_world(world).unwrap();
    let image = renderer.read_pixels().unwrap();
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .unwrap();
    }
    image
}

/// The mean brightness of the 7 by 7 pixels round (`x`, `y`), shares of the frame.
fn at(image: &ImageData, x: f32, y: f32) -> f32 {
    let (x, y) = ((x * WIDTH as f32) as u32, (y * HEIGHT as f32) as u32);
    let mut sum = 0.0;
    for j in y - 3..=y + 3 {
        for i in x - 3..=x + 3 {
            let p = image.pixel(i, j);
            assert!(p[0] == p[1] && p[1] == p[2], "grey: {p:?}");
            sum += f32::from(p[0]);
        }
    }
    sum / 49.0
}

const COLD: (f32, f32) = (0.25, 0.5);
const HOT: (f32, f32) = (0.5, 0.5);
const CHILD: (f32, f32) = (0.75, 0.5);
const SKY: (f32, f32) = (0.5, 0.1);

/// Three balls of one grey paint side by side: a plain one, one with heat, and a child of that
/// one, which has none of its own.
fn balls(renderer: &mut Renderer, template: MaterialTemplate) -> (World, [Entity; 3]) {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera {
            fov_y_radians: 60f32.to_radians(),
            far: 3000.0,
            clear_color: [0.2, 0.5, 0.9, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.2, -0.5, -1.0), Vec3::Y),
        DirectionalLight {
            shadows: false,
            ..Default::default()
        },
    ));
    let mesh = renderer.upload_mesh(&MeshData::sphere(1.5, 32, 24));
    let material = renderer.create_material(MaterialDesc {
        template,
        base_color: [0.3, 0.3, 0.3, 1.0],
        ..Default::default()
    });
    // A quarter of the frame's width at ten metres.
    let aside = 10.0 * 30f32.to_radians().tan() * WIDTH as f32 / HEIGHT as f32 * 0.5;
    let balls = [-aside, 0.0, aside].map(|x| {
        world.spawn_bundle((
            Transform::from_xyz(x, 0.0, -10.0),
            MeshRenderer { mesh, material },
        ))
    });
    set_parent(&mut world, balls[2], Some(balls[1]), true).unwrap();
    propagate_transforms(&mut world);
    let _ = world.insert(balls[1], Heat { kelvin: 60.0 });
    (world, balls)
}

#[test]
fn warm_things_stand_out_and_the_sky_is_cold() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    assert!(renderer.has_thermal_view());
    for template in [MaterialTemplate::Lit, MaterialTemplate::Unlit] {
        let (mut world, [_, hot, child]) = balls(&mut renderer, template);
        let lit = render(&mut renderer, &world, "thermal_off.png");
        world.insert_resource(CLEAN);
        let seen = render(&mut renderer, &world, "thermal_on.png");
        let [cold_at, hot_at, child_at, sky_at] =
            [COLD, HOT, CHILD, SKY].map(|(x, y)| at(&seen, x, y));
        eprintln!("cold {cold_at}, hot {hot_at}, its child {child_at}, sky {sky_at}");
        assert!(
            hot_at > cold_at + 40.0,
            "heat shows: {hot_at} and {cold_at}"
        );
        assert!((child_at - hot_at).abs() < 6.0, "a child is as warm");
        assert!(sky_at < 15.0 && cold_at > sky_at + 40.0, "the sky is cold");

        // Black hot is the other way round.
        world.insert_resource(ThermalView {
            white_hot: false,
            ..CLEAN
        });
        let black = render(&mut renderer, &world, "thermal_black_hot.png");
        assert!(at(&black, HOT.0, HOT.1) + 40.0 < at(&black, COLD.0, COLD.1));
        assert!(at(&black, SKY.0, SKY.1) > 200.0);

        // A child with heat of its own has its own; one colder than the air is darker.
        world.insert_resource(CLEAN);
        let _ = world.insert(child, Heat { kelvin: -30.0 });
        let chilled = render(&mut renderer, &world, "thermal_child.png");
        assert!(at(&chilled, CHILD.0, CHILD.1) + 20.0 < at(&chilled, COLD.0, COLD.1));
        let _ = world.remove::<Heat>(hot);
        let _ = world.remove::<Heat>(child);
        let even = render(&mut renderer, &world, "thermal_no_heat.png");
        assert!((at(&even, HOT.0, HOT.1) - at(&even, COLD.0, COLD.1)).abs() < 12.0);

        // Taken away, the frame is the frame it was: heat is seen by nothing else.
        world.remove_resource::<ThermalView>();
        let _ = world.insert(hot, Heat { kelvin: 60.0 });
        let after = render(&mut renderer, &world, "thermal_after.png");
        assert!(lit.rgba8 == after.rgba8, "{template:?}");
    }
}

/// The sensor: its own pixels, and noise that changes from frame to frame.
#[test]
fn a_sensor_has_pixels_and_noise() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let (mut world, _) = balls(&mut renderer, MaterialTemplate::Lit);
    world.insert_resource(ThermalView {
        resolution: 0.25,
        ..CLEAN
    });
    let coarse = render(&mut renderer, &world, "thermal_coarse.png");
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            assert_eq!(
                coarse.pixel(x, y),
                coarse.pixel(x / 4 * 4, y / 4 * 4),
                "four pixels to a side are one of the sensor's"
            );
        }
    }
    world.insert_resource(ThermalView {
        noise: 0.5,
        ..CLEAN
    });
    let one = render(&mut renderer, &world, "thermal_noise.png");
    let next = render(&mut renderer, &world, "thermal_noise_next.png");
    assert!(one.rgba8 != next.rgba8, "noise moves");
    let differ = |image: &ImageData| {
        let y = (COLD.1 * HEIGHT as f32) as u32;
        let x = (COLD.0 * WIDTH as f32) as u32;
        (0..8).any(|i| image.pixel(x + i, y) != image.pixel(x + i + 1, y))
    };
    assert!(differ(&one));
}

/// A cloud between the eye and the balls: the light stops at it, the heat does not, unless the
/// smoke is made to stop it. Fog the same.
#[test]
fn smoke_and_fog_let_heat_through() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    let smoke = |blocks_thermal: bool, additive: bool, lit: bool| {
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                rate: 0.0,
                burst: 30,
                max_particles: 30,
                lifetime: [100.0, 100.0],
                speed: [0.0, 0.0],
                area: [0.3, 0.3, 0.1],
                size: [2.0, 2.0],
                color_start: [0.4, 0.4, 0.4, 1.0],
                color_end: [0.4, 0.4, 0.4, 1.0],
                blocks_thermal,
                additive,
                lit,
                ..Default::default()
            },
            None,
            7,
        );
        emitter.update(0.1, &Transform::from_xyz(0.0, 0.0, -5.0));
        (Transform::from_xyz(0.0, 0.0, -5.0), emitter)
    };
    let (mut world, _) = balls(&mut renderer, MaterialTemplate::Lit);
    world.insert_resource(CLEAN);
    let clear = at(
        &render(&mut renderer, &world, "thermal_clear.png"),
        HOT.0,
        HOT.1,
    );
    for lit in [false, true] {
        let cloud = world.spawn_bundle(smoke(false, false, lit));
        let through = render(&mut renderer, &world, "thermal_smoke.png");
        let through = at(&through, HOT.0, HOT.1);
        world.despawn(cloud);
        let cloud = world.spawn_bundle(smoke(true, false, lit));
        let hidden = render(&mut renderer, &world, "thermal_screen.png");
        let (hidden, beside) = (at(&hidden, HOT.0, HOT.1), at(&hidden, COLD.0, COLD.1));
        world.despawn(cloud);
        eprintln!("hot ball {clear}; through smoke {through}; through a screen {hidden}");
        assert!(
            hidden + 40.0 < clear,
            "a screen hides it: {hidden} of {clear}"
        );
        assert!(through > hidden + 40.0, "smoke hides less: {through}");
        assert!((hidden - beside).abs() < 60.0, "near the air's own warmth");
    }
    // Fire glows over a cold ball's place in the sky.
    let fire = world.spawn_bundle(smoke(false, true, false));
    let burning = render(&mut renderer, &world, "thermal_fire.png");
    assert!(at(&burning, HOT.0, HOT.1) >= clear);
    world.despawn(fire);

    renderer.set_fog(FogSettings {
        density: 0.25,
        falloff: 0.0,
        ..Default::default()
    });
    let fogged = render(&mut renderer, &world, "thermal_fog.png");
    let contrast = at(&fogged, HOT.0, HOT.1) - at(&fogged, COLD.0, COLD.1);
    eprintln!("contrast through the fog: {contrast}");
    assert!(
        contrast > 15.0,
        "fog that hides a ball from the eye: {contrast}"
    );
    world.remove_resource::<ThermalView>();
    let eye = render(&mut renderer, &world, "fog_lit.png");
    let light = |p: (f32, f32)| {
        let p = eye.pixel((p.0 * WIDTH as f32) as u32, (p.1 * HEIGHT as f32) as u32);
        f32::from(p[1])
    };
    assert!((light(HOT) - light(COLD)).abs() < 12.0, "the eye sees fog");
    renderer.set_fog(FogSettings::default());
}

/// Ground is in the picture: warmer than the sky, in greys.
#[test]
fn a_terrain_is_warmer_than_the_sky() {
    let _gpu = gpu_lock();
    let Some(mut renderer) = headless_renderer(Tier::Full) else {
        return;
    };
    // 512 m of level ground a tenth of the way up its 100 m.
    let asset = TerrainAsset::from_heights((4, 4), vec![TerrainLayer::new("ground")], |_, _| 6553);
    let terrain = renderer.create_terrain(&TerrainDesc {
        tiles: asset.manifest.tiles,
        world_size: 512.0,
        height_scale: 100.0,
        layers: vec![TerrainLayerLook {
            albedo: [0.4, 0.4, 0.4],
            roughness: 0.9,
            ..Default::default()
        }],
        height_blend: 0.2,
        macro_variation: 0.0,
        far_scale: 0.0,
        specular: 1.0,
        detail: 2.0,
        slots: 64,
    });
    for (x, z) in asset.manifest.tile_coords() {
        assert!(renderer.upload_terrain_tile(terrain, x, z, asset.tile(x, z)));
    }
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 20.0, 200.0).looking_to(Vec3::NEG_Z, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.3, -1.0, -0.4), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((Transform::default(), TerrainRenderer { terrain }));
    world.insert_resource(CLEAN);
    let seen = render(&mut renderer, &world, "thermal_terrain.png");
    let (ground, sky) = (at(&seen, 0.5, 0.8), at(&seen, 0.5, 0.1));
    assert!(ground > sky + 40.0, "ground {ground}, sky {sky}");
}

/// Chosen in the editor's list of views it is the default picture; a view someone is looking
/// through stays when a game asks for its own; the Downlevel tier draws the lit frame.
#[test]
fn it_gives_way_to_a_debug_view_and_to_the_downlevel_tier() {
    let _gpu = gpu_lock();
    if let Some(mut renderer) = headless_renderer(Tier::Full) {
        let (mut world, _) = balls(&mut renderer, MaterialTemplate::Lit);
        renderer.set_debug_view(DebugView::Thermal);
        let chosen = render(&mut renderer, &world, "thermal_view.png");
        assert!(at(&chosen, HOT.0, HOT.1) > at(&chosen, COLD.0, COLD.1) + 30.0);
        renderer.set_debug_view(DebugView::Normals);
        let normals = render(&mut renderer, &world, "normals.png");
        world.insert_resource(CLEAN);
        let still = render(&mut renderer, &world, "normals_still.png");
        assert!(normals.rgba8 == still.rgba8);
        renderer.set_debug_view(DebugView::None);
    }
    let Some(mut renderer) = headless_renderer(Tier::Downlevel) else {
        return;
    };
    assert!(!renderer.has_thermal_view());
    let (mut world, _) = balls(&mut renderer, MaterialTemplate::Lit);
    let plain = render(&mut renderer, &world, "downlevel.png");
    world.insert_resource(CLEAN);
    let same = render(&mut renderer, &world, "downlevel_thermal.png");
    assert!(plain.rgba8 == same.rgba8, "the frame it drew");
    renderer.set_debug_view(DebugView::Thermal);
    let same = render(&mut renderer, &world, "downlevel_view.png");
    assert!(plain.rgba8 == same.rgba8);
}
