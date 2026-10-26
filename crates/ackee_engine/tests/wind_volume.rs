//! Phase 53d: the camera-centred wind volume is the wind field on its lattice -- the motors,
//! the zones and the map's wind -- and reads back between lattice points as the field does;
//! a field that is one wind everywhere fills it with that wind; and on the Downlevel tier or
//! with no renderer nothing is built. No GPU.

use ackee_engine::prelude::*;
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
