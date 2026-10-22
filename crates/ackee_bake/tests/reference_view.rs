//! The path-traced reference view (Phase 48b): with nothing moving, the image the GPU
//! accumulates a sample a pixel at a time converges on the CPU's reference.
//!
//! The scene is a sunlit yard: a grey floor, a red wall and a green box under a sun and a
//! blue hemisphere sky, seen from a few metres up. The reference is 1,024 paths a pixel on the
//! CPU. Without a GPU the GPU half is skipped with a message (`ACKEE_REQUIRE_GPU=1` makes that
//! a failure; `ACKEE_BAKE_SOFTWARE=1` lets a software adapter stand in for one).

use ackee_bake::bvh::{Bvh, Triangle};
use ackee_bake::gpu::GpuBaker;
use ackee_bake::reference::{ViewCamera, relative_error, render};
use ackee_bake::scene::{BakeScene, DirectionalLight, Material, Sky};
use glam::Vec3;

/// How far a converged image may be from the reference: the mean luminance difference over
/// the mean luminance. 256 paths a pixel measured 0.33 % on the CPU and 0.36 % on llvmpipe;
/// this leaves about five times that for noise and another GPU's arithmetic.
const TOLERANCE: f32 = 0.02;

fn quad(center: Vec3, normal: Vec3, size: f32, material: u32) -> [Triangle; 2] {
    let (u, v) = normal.any_orthonormal_pair();
    let (u, v) = if u.cross(v).dot(normal) > 0.0 {
        (u, v)
    } else {
        (v, u)
    };
    let h = size * 0.5;
    let corner = |a: f32, b: f32| center + u * a * h + v * b * h;
    [
        Triangle {
            a: corner(-1.0, -1.0),
            b: corner(1.0, -1.0),
            c: corner(1.0, 1.0),
            material,
        },
        Triangle {
            a: corner(-1.0, -1.0),
            b: corner(1.0, 1.0),
            c: corner(-1.0, 1.0),
            material,
        },
    ]
}

fn yard() -> BakeScene {
    let mut triangles = quad(Vec3::ZERO, Vec3::Y, 30.0, 0).to_vec();
    triangles.extend(quad(Vec3::new(0.0, 1.5, -2.0), Vec3::Z, 3.0, 1));
    for axis in [Vec3::X, Vec3::NEG_X, Vec3::Y, Vec3::Z, Vec3::NEG_Z] {
        triangles.extend(quad(Vec3::new(1.2, 0.5, 0.0) + axis * 0.5, axis, 1.0, 2));
    }
    let material = |albedo: Vec3| Material {
        albedo,
        emissive: Vec3::ZERO,
        double_sided: false,
    };
    BakeScene {
        bvh: Bvh::new(triangles),
        materials: vec![
            material(Vec3::splat(0.7)),
            material(Vec3::new(0.85, 0.1, 0.1)),
            material(Vec3::new(0.2, 0.7, 0.2)),
        ],
        directional: vec![DirectionalLight {
            direction: Vec3::new(0.4, -1.0, -0.3).normalize(),
            radiance: Vec3::splat(3.0),
        }],
        local: Vec::new(),
        sky: Sky::Hemisphere(Vec3::new(0.3, 0.4, 0.6)),
    }
}

fn camera() -> ViewCamera {
    let position = Vec3::new(0.0, 2.5, 5.0);
    ViewCamera {
        position,
        forward: (Vec3::new(0.0, 0.5, -1.0) - position).normalize(),
        up: Vec3::Y,
        fov_y_radians: 60f32.to_radians(),
        width: 48,
        height: 27,
    }
}

const BOUNCES: u32 = 2;

#[test]
fn the_accumulated_view_converges_to_the_cpu_reference() {
    let scene = yard();
    let camera = camera();
    let reference = render(&scene, &camera, 1024, BOUNCES, 1);
    let mean = reference.iter().map(|c| c.x + c.y + c.z).sum::<f32>();
    assert!(mean > 0.0, "the reference is black");

    // The CPU's own image converges on it as it is given more paths (a different seed, so
    // the noise is its own): the measure means what it says.
    let few = relative_error(&render(&scene, &camera, 4, BOUNCES, 2), &reference);
    let many = relative_error(&render(&scene, &camera, 256, BOUNCES, 2), &reference);
    println!("CPU against the reference: 4 paths {few:.4}, 256 paths {many:.4}");
    assert!(many < few / 3.0, "{many} against {few}");
    assert!(many < TOLERANCE, "{many}");

    let mut gpu = match GpuBaker::new() {
        Ok(gpu) => gpu,
        Err(reason) => {
            if std::env::var("ACKEE_REQUIRE_GPU").is_ok_and(|v| v == "1") {
                panic!("ACKEE_REQUIRE_GPU=1, but there is no GPU: {reason}");
            }
            eprintln!("skipped the GPU view: {reason}");
            return;
        }
    };
    println!("accumulating on {}", gpu.adapter_name());
    let mut view = gpu.reference_view(&scene, camera, BOUNCES, 7).unwrap();
    gpu.accumulate(&mut view, 4).unwrap();
    let early = relative_error(&gpu.read_view(&view).unwrap(), &reference);
    gpu.accumulate(&mut view, 252).unwrap();
    assert_eq!(view.samples(), 256);
    let image = gpu.read_view(&view).unwrap();
    let converged = relative_error(&image, &reference);
    println!("GPU against the reference: 4 paths {early:.4}, 256 paths {converged:.4}");
    assert!(image.iter().all(|c| c.is_finite()));
    assert!(converged < early / 3.0, "{converged} against {early}");
    assert!(converged < TOLERANCE, "{converged}");
}
