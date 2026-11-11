//! Phase 53d: the camera-centred wind volume is the wind field on its lattice -- the motors,
//! the zones and the map's wind -- and reads back between lattice points as the field does;
//! a field that is one wind everywhere fills it with that wind; and on the Downlevel tier or
//! with no renderer nothing is built. No GPU, but for the last test.
//!
//! And a world where nothing has set a wind is given no volume. That one exists because it was
//! not true: the renderer draws such a world in its default wind (`feed_wind`), the field says
//! still air, and the lattice of still air stopped the grass and the trees of every scene that
//! never mentions the weather on the Full tier -- the `highlands` sample's forest among them,
//! which is how it was found, in a regress frame that differed with no change to the sample.
//! The last test asks the renderer, and skips (passes with a message) when no GPU adapter is
//! available, unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_engine::prelude::*;
use ackee_engine::render::{RenderError, Tier};
use ackee_engine::scene::weather_map::{WindMotorDesc, WindMotorKindDesc};
use ackee_engine::wind::{WindField, WindMotor};
use ackee_engine::wind_volume::{VOLUME_CELLS, VOLUME_SPACING, WindVolume};

fn vortex_world() -> World {
    let mut world = World::new();
    world.insert_resource(ackee_engine::simulation::Wind(Vec3::new(3.0, 0.0, 0.0)));
    world.spawn_bundle((
        Transform::from_xyz(8.0, 0.0, -4.0),
        WindMotor(WindMotorDesc {
            kind: WindMotorKindDesc::Vortex { pull: 0.0 },
            strength: 12.0,
            radius: 30.0,
            falloff: 6.0,
        }),
    ));
    world
}

#[test]
fn the_volume_is_the_field_on_its_lattice_round_the_camera() {
    let world = vortex_world();
    let field = WindField::from_world(&world);
    assert!(!field.is_uniform(), "a motor makes the field vary");
    let camera = Vec3::new(2.5, 1.7, -1.0);
    let volume = WindVolume::sample(&field, camera, 0.25, 7);
    let [nx, ny, nz] = VOLUME_CELLS;
    assert_eq!(volume.texels.len(), (nx * ny * nz) as usize);
    // Whole cells round the camera, a quarter of it below.
    assert_eq!(volume.origin, WindVolume::origin_for(camera));
    assert_eq!(volume.origin.x % VOLUME_SPACING, 0.0);
    assert!(volume.origin.y < camera.y && volume.origin.y > camera.y - 3.0 * VOLUME_SPACING);
    // Every lattice point is the field there, and the gust rides in w.
    for (x, y, z) in [(0, 0, 0), (16, 2, 15), (31, 7, 31), (18, 1, 16)] {
        let point = volume.origin + Vec3::new(x as f32, y as f32, z as f32) * VOLUME_SPACING;
        let texel = volume.texels[((y * nz + z) * nx + x) as usize];
        let wind = field.at(point);
        assert_eq!(
            [texel[0], texel[1], texel[2]],
            wind.to_array(),
            "at {point}"
        );
        assert_eq!(texel[3], 0.25);
        assert!((volume.at(point) - wind).length() < 1e-4);
    }
    // Between lattice points it is the blend, and it turns round the vortex as the field does:
    // east of the axis and north of it the air goes different ways.
    let east = volume.at(Vec3::new(18.0, 1.0, -4.0));
    let north = volume.at(Vec3::new(8.0, 1.0, -14.0));
    assert!(
        east.dot(north) < east.length() * north.length() * 0.5,
        "{east} {north}"
    );
    // Far from the motor it is the global wind.
    let far = volume.at(volume.origin + Vec3::new(1.0, 1.0, 1.0) * 0.5);
    assert!((far - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4, "{far}");
    // The same field on one thread and many gives the same lattice.
    assert_eq!(WindVolume::sample(&field, camera, 0.25, 7), volume);
}

#[test]
fn one_wind_everywhere_fills_the_lattice_without_sampling() {
    let field = WindField::global_only(Vec3::new(-2.0, 0.0, 5.0));
    assert!(field.is_uniform());
    let volume = WindVolume::sample(&field, Vec3::new(100.0, 4.0, -60.0), 0.0, 1);
    assert!(volume.texels.iter().all(|t| *t == [-2.0, 0.0, 5.0, 0.0]));
}

#[test]
fn nothing_is_fed_without_a_full_tier_renderer() {
    let mut world = vortex_world();
    ackee_engine::wind_volume::feed_wind_volume(&mut world);
    assert!(world.resource::<WindVolume>().is_none());
}

/// The cheap refresh is the full sample where the weather map does not vary: the zones and
/// the motors are still sampled at every point, round the camera wherever it moves.
#[test]
fn the_refresh_is_the_sample_where_the_map_is_still() {
    let world = vortex_world();
    let field = WindField::from_world(&world);
    let camera = Vec3::new(2.5, 1.7, -1.0);
    let mut volume = WindVolume::default();
    volume.refresh(&field, camera, 0.5, 1);
    assert_eq!(volume, WindVolume::sample(&field, camera, 0.5, 1));
    // Into the next cell: round the new place.
    let moved = camera + Vec3::new(VOLUME_SPACING, 0.0, 0.0);
    volume.refresh(&field, moved, 0.25, 2);
    assert_eq!(volume, WindVolume::sample(&field, moved, 0.25, 2));
}

/// Only a wind something set, or a field with zones or motors in it, is a volume's to draw:
/// the renderer's default wind is not in the field, so a lattice of it would be still air.
#[test]
fn a_volume_is_wanted_only_where_a_wind_was_set_or_the_field_varies() {
    let still = WindField::from_world(&World::new());
    assert!(still.is_uniform());
    assert!(
        !WindVolume::wanted(false, &still),
        "nothing set a wind: the frame's default wind stands"
    );
    // A wind that was set is the scene's own, still air included: a calm day is a wind.
    assert!(WindVolume::wanted(true, &still));
    assert!(WindVolume::wanted(
        true,
        &WindField::global_only(Vec3::new(4.0, 0.0, 0.0))
    ));
    // A motor is a wind the scene asked for, with or without one for the whole world.
    let mut world = vortex_world();
    world.remove_resource::<ackee_engine::simulation::Wind>();
    assert!(WindVolume::wanted(false, &WindField::from_world(&world)));
}

fn full_tier_renderer() -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(64, 64)) {
        Ok(renderer) if renderer.info().tier == Tier::Full => Some(renderer),
        Ok(_) => {
            eprintln!("skipping: the wind volume is the Full tier's");
            None
        }
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A scene that never mentions the weather keeps the frame it drew before there was a volume:
/// the renderer is given none, so its grass sways in the default wind as it always has. Setting
/// a wind -- still air too -- gives it one, and taking the wind away takes the volume with it.
#[test]
fn a_world_where_nothing_set_a_wind_is_given_no_volume() {
    let Some(renderer) = full_tier_renderer() else {
        return;
    };
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let fed = |world: &mut World| {
        ackee_engine::wind_volume::feed_wind_volume(world);
        let renderer = world.resource::<Renderer>().expect("a renderer");
        (
            renderer.has_wind_volume(),
            world.resource::<WindVolume>().is_some(),
        )
    };
    assert_eq!(
        fed(&mut world),
        (false, false),
        "no wind was set: the frame's default wind is all there is"
    );
    // A calm day is a wind the scene asked for, and its still air is the volume's to draw.
    ackee_engine::simulation::set_wind(&mut world, Vec3::ZERO);
    assert_eq!(fed(&mut world), (true, true));
    let volume = world.resource::<WindVolume>().expect("a volume");
    assert!(volume.texels.iter().all(|t| *t == [0.0; 4]));
    ackee_engine::simulation::set_wind(&mut world, Vec3::new(6.0, 0.0, -2.0));
    assert_eq!(fed(&mut world), (true, true));
    // The wind gone again (a load into a scene without weather): so is the volume.
    world.remove_resource::<ackee_engine::simulation::Wind>();
    assert_eq!(fed(&mut world), (false, false));
    // A motor alone is a field that varies, and is drawn.
    world.spawn_bundle((
        Transform::from_xyz(8.0, 0.0, -4.0),
        WindMotor(WindMotorDesc {
            kind: WindMotorKindDesc::Vortex { pull: 0.0 },
            strength: 12.0,
            radius: 30.0,
            falloff: 6.0,
        }),
    ));
    assert_eq!(fed(&mut world), (true, true));
}
