//! Phase 55a: what `f32` world coordinates cost far from the origin, measured. At 0, 8, 16 and
//! 32 km: how evenly a walking character steps and how still it stands on flat ground, how far
//! a resting stack of boxes creeps, and how far a shadow cascade's texel moves for a point the
//! camera stares at — and what the two remedies cost: a rebase (moving 10,000 bodies and their
//! transforms) and camera-relative matrices built from `f64` positions every frame.
//!
//! The numbers go into `docs/perf.md` (`cargo test -p ackee_physics --test far_from_origin --
//! --nocapture` prints them); the assertions are only what any remedy has to hold to.

use std::time::{Duration, Instant};

use ackee_core::math::{Mat4, Vec3, Vec4};
use ackee_ecs::{Entity, World};
use ackee_physics::*;
use ackee_scene::Transform;

const FRAME: Duration = Duration::from_micros(16_667);
const DISTANCES_KM: [f32; 7] = [0.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

fn floor(world: &mut World, at: Vec3) {
    world.spawn_bundle((
        Transform::from_translation(at + Vec3::new(0.0, -0.5, 0.0)),
        RigidBody(RigidBodyDesc {
            kind: BodyKind::Fixed,
            ..Default::default()
        }),
        Collider(ColliderDesc {
            shape: ShapeDesc::Cuboid {
                half_extents: [60.0, 0.5, 60.0],
            },
            ..Default::default()
        }),
    ));
}

/// A character walking along X at 4 m/s on a flat floor at `at` for five seconds: where it
/// was each step, relative to `at`.
fn walk(at: Vec3) -> Vec<Vec3> {
    let mut world = World::new();
    let mut physics = Physics::default();
    floor(&mut world, at);
    let player = world.spawn_bundle((
        Transform::from_translation(at + Vec3::new(-20.0, 1.0, 0.0)),
        Collider(ColliderDesc {
            shape: ShapeDesc::Capsule {
                half_height: 0.5,
                radius: 0.4,
            },
            ..Default::default()
        }),
        CharacterController {
            desc: CharacterControllerDesc::default(),
            grounded: false,
        },
    ));
    let dt = FRAME.as_secs_f32();
    let mut path = Vec::new();
    for _ in 0..300 {
        physics.move_character(&mut world, player, Vec3::new(4.0 * dt, -2.0 * dt, 0.0), dt);
        physics.step(&mut world, FRAME);
        path.push(world.get::<Transform>(player).unwrap().translation - at);
    }
    path
}

/// How a walk at `at` departs from the same walk at the origin: the RMS of each step's
/// difference along the way, and the worst height difference, in metres. The character's own
/// stride is the same in both and drops out; what is left is the coordinates' doing.
fn walk_error(at: Vec3, origin: &[Vec3]) -> (f32, f32) {
    let path = walk(at);
    let mut sum = 0.0f64;
    let mut height = 0.0f32;
    for i in 1..path.len() {
        let here = (path[i] - path[i - 1]) - (origin[i] - origin[i - 1]);
        sum += f64::from(here.length_squared());
        height = height.max((path[i].y - origin[i].y).abs());
    }
    (((sum / (path.len() - 1) as f64).sqrt()) as f32, height)
}

/// Five 1 m boxes stacked on a floor at `at`, left ten seconds: how far the top one creeps
/// sideways, in metres.
fn stack(at: Vec3) -> f32 {
    let mut world = World::new();
    let mut physics = Physics::default();
    floor(&mut world, at);
    let boxes: Vec<Entity> = (0..5)
        .map(|i| {
            world.spawn_bundle((
                Transform::from_translation(at + Vec3::new(0.0, 0.5 + i as f32 * 1.001, 0.0)),
                RigidBody(RigidBodyDesc::default()),
                Collider(ColliderDesc {
                    shape: ShapeDesc::Cuboid {
                        half_extents: [0.5, 0.5, 0.5],
                    },
                    friction: 0.8,
                    ..Default::default()
                }),
            ))
        })
        .collect();
    let top = *boxes.last().unwrap();
    let start = world.get::<Transform>(top).unwrap().translation;
    for _ in 0..600 {
        physics.step(&mut world, FRAME);
    }
    let end = world.get::<Transform>(top).unwrap().translation;
    Vec3::new(end.x - start.x, 0.0, end.z - start.z).length()
}

/// A cascade 64 m across in a 2048-texel shadow map (3 cm a texel), the light 45° up, centred
/// on a point `distance` metres out: how many texels the point lands from where `f64` puts it.
#[allow(deprecated)]
fn shadow_texels(distance: f32) -> f64 {
    let target = Vec3::new(distance, 1.7, distance * 0.25);
    let light = Vec3::new(-1.0, -1.0, -0.4).normalize();
    let eye = target - light * 100.0;
    let view = Mat4::look_at_rh(eye, target, Vec3::Y);
    let projection = Mat4::orthographic_rh(-32.0, 32.0, -32.0, 32.0, 0.1, 200.0);
    let clip = projection * view * Vec4::new(target.x, target.y, target.z, 1.0);
    // The same in f64, by hand: the point is the cascade's centre, so it lands at (0, 0).
    let texel = 2.0 / 2048.0;
    (f64::from(clip.x).hypot(f64::from(clip.y))) / texel
}

/// A vertex half a metre in front of a camera `distance` metres out, through a model and a
/// view matrix in `f32` as the renderer composes them: how far it lands from where it is, in
/// millimetres and in pixels at 1080p with a 70° field of view.
#[allow(deprecated)]
fn close_up(distance: f32) -> (f64, f64) {
    let camera = Vec3::new(distance, 1.7, distance * 0.25);
    let view = Mat4::look_at_rh(camera, camera + Vec3::X, Vec3::Y);
    // A weapon held at the camera: its model matrix puts it there, in world space.
    let model = Mat4::from_translation(camera + Vec3::new(0.5, -0.2, 0.1));
    let vertex = Vec4::new(0.013, 0.007, -0.021, 1.0);
    let at = view * (model * vertex);
    // Exactly: the camera looks along +X, so view space is (z, y, -x) of the offset.
    let exact = [0.1 - 0.021, -0.2 + 0.007, -(0.5 + 0.013)];
    let error = ((f64::from(at.x) - exact[0]).powi(2)
        + (f64::from(at.y) - exact[1]).powi(2)
        + (f64::from(at.z) - exact[2]).powi(2))
    .sqrt();
    let pixels_per_metre_at_half = 1080.0 / (2.0 * 0.513 * (35f64.to_radians()).tan());
    (error * 1000.0, error * pixels_per_metre_at_half)
}

/// The worst any `f32` coordinate of a point `distance` out can be off: half its spacing.
fn quantum(distance: f32) -> f32 {
    if distance == 0.0 {
        return 0.0;
    }
    let spacing = f32::from_bits(distance.to_bits() + 1) - distance;
    spacing / 2.0
}

/// Moving 10,000 resting bodies and their transforms by 1 km, as a rebase does: milliseconds.
fn rebase_cost() -> f64 {
    let mut world = World::new();
    let mut physics = Physics::default();
    floor(&mut world, Vec3::ZERO);
    for i in 0..10_000 {
        let (x, z) = ((i % 100) as f32 - 50.0, (i / 100) as f32 - 50.0);
        world.spawn_bundle((
            Transform::from_xyz(x * 1.2, 0.5, z * 1.2),
            RigidBody(RigidBodyDesc::default()),
            Collider(ColliderDesc {
                shape: ShapeDesc::Cuboid {
                    half_extents: [0.4, 0.4, 0.4],
                },
                ..Default::default()
            }),
        ));
    }
    physics.step(&mut world, FRAME);
    let shift = Vec3::new(1024.0, 0.0, 0.0);
    let started = Instant::now();
    physics.shift_origin(shift);
    let roots: Vec<Entity> = world
        .query_ref::<(Entity, &Transform)>()
        .map(|(e, _)| e)
        .collect();
    for entity in roots {
        if let Some(t) = world.get_mut::<Transform>(entity) {
            t.translation -= shift;
        }
    }
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    physics.step(&mut world, FRAME);
    elapsed
}

/// Building 10,000 camera-relative `f32` model matrices from `f64` positions, as `f64` world
/// positions would every frame: milliseconds.
fn camera_relative_cost() -> f64 {
    let positions: Vec<[f64; 3]> = (0..10_000)
        .map(|i| {
            [
                32_000.0 + f64::from(i % 100) * 1.2,
                0.5,
                f64::from(i / 100) * 1.2,
            ]
        })
        .collect();
    let camera = [32_050.0f64, 1.7, 60.0];
    let started = Instant::now();
    let mut sum = 0.0f32;
    for _ in 0..10 {
        for p in &positions {
            let relative = Vec3::new(
                (p[0] - camera[0]) as f32,
                (p[1] - camera[1]) as f32,
                (p[2] - camera[2]) as f32,
            );
            let model = Mat4::from_translation(relative);
            sum += model.w_axis.x;
        }
    }
    std::hint::black_box(sum);
    started.elapsed().as_secs_f64() * 1000.0 / 10.0
}

#[test]
#[allow(deprecated)]
fn far_from_the_origin() {
    println!(
        "| From the origin | f32 spacing / 2 | Step error (RMS) | Height error | Stack creep | Shadow error | Close-up vertex |"
    );
    println!("|---|---|---|---|---|---|---|");
    let mut rows = Vec::new();
    let origin = walk(Vec3::ZERO);
    for km in DISTANCES_KM {
        let at = Vec3::new(km * 1000.0, 0.0, km * 250.0);
        let (step, height) = walk_error(at, &origin);
        let creep = stack(at);
        let shadow = shadow_texels(km * 1000.0);
        let (vertex_mm, vertex_px) = close_up(km * 1000.0);
        println!(
            "| {km} km | {:.2} mm | {:.3} mm | {:.3} mm | {:.3} mm | {shadow:.2} texels | {vertex_mm:.2} mm ({vertex_px:.1} px) |",
            quantum(km * 1000.0) * 1000.0,
            step * 1000.0,
            height * 1000.0,
            creep * 1000.0,
        );
        rows.push((step, height, creep, shadow));
    }
    let rebase = rebase_cost();
    let relative = camera_relative_cost();
    println!("rebase of 10,000 bodies and transforms: {rebase:.2} ms, once per rebase");
    println!("10,000 camera-relative matrices from f64: {relative:.3} ms, every frame");
    // At the origin the character walks evenly and stands still, and the stack holds.
    let (step, height, creep, _) = rows[0];
    assert!(
        step == 0.0 && height == 0.0 && creep < 1e-3,
        "{:?}",
        rows[0]
    );
    // A vertex at the camera is exact at the origin and visibly off at 32 km.
    assert!(close_up(0.0).1 < 0.01 && close_up(32_000.0).1 > 0.5);
}
