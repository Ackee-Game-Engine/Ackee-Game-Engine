//! Phase 57f: octahedral impostors baked as a tool job. The CPU's bake is checked against
//! what a sphere and a cut-out card must look like from every frame, and the GPU's is held to
//! the CPU's within `AtlasTolerance` on a textured sphere, a tree of masked leaf cards and a
//! whole-sphere layout, and through `bake_impostor_on` with `--verify`. Skipped with a message
//! where there is no GPU (and on Direct3D 12 without DXC), unless `ACKEE_REQUIRE_GPU=1`.
//! `--nocapture` prints the timings.

use std::time::Instant;

use ackee_asset::{ColorSpace, ImageData, MipFilter};
use ackee_bake::impostor::{
    AtlasTolerance, ImpostorLayout, ImpostorMaterial, ImpostorMesh, ImpostorSource, bake_impostor,
    bake_impostor_gpu, bake_impostor_on,
};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use glam::{Vec2, Vec3};

fn device() -> Option<GpuJobs> {
    let jobs = GpuJobs::for_tests()?;
    if jobs.compiles_with_fxc() {
        eprintln!(
            "skipped: {} compiles with FXC; set WGPU_DX12_COMPILER=dxc",
            jobs.adapter_name()
        );
        return None;
    }
    Some(jobs)
}

/// A UV sphere of `radius` about `center`, outward normals, counter-clockwise from outside.
fn sphere(center: Vec3, radius: f32, segments: u32, rings: u32, material: usize) -> ImpostorMesh {
    let mut mesh = ImpostorMesh {
        material,
        ..Default::default()
    };
    for r in 0..=rings {
        let v = r as f32 / rings as f32;
        let theta = v * std::f32::consts::PI;
        for s in 0..=segments {
            let u = s as f32 / segments as f32;
            let phi = u * std::f32::consts::TAU;
            let n = Vec3::new(
                theta.sin() * phi.cos(),
                theta.cos(),
                theta.sin() * phi.sin(),
            );
            mesh.positions.push(center + n * radius);
            mesh.normals.push(n);
            mesh.uvs.push(Vec2::new(u, v));
        }
    }
    let row = segments + 1;
    for r in 0..rings {
        for s in 0..segments {
            let (a, b) = (r * row + s, r * row + s + 1);
            let (c, d) = (a + row, b + row);
            mesh.indices.extend([a, b, c, b, d, c]);
        }
    }
    mesh
}

/// A checker of `cells` a side, two colours, `size` texels, as its box-filtered mips.
fn checker(size: u32, cells: u32) -> Vec<ImageData> {
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let on = ((x * cells / size) + (y * cells / size)).is_multiple_of(2);
            rgba8.extend_from_slice(if on {
                &[230, 60, 40, 255]
            } else {
                &[40, 90, 220, 255]
            });
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
    .mip_chain_with(ColorSpace::Srgb, MipFilter::Box)
}

/// A leaf's texture: an opaque green disc on a clear ground.
fn leaf(size: u32) -> Vec<ImageData> {
    let mut rgba8 = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (
                x as f32 + 0.5 - size as f32 / 2.0,
                y as f32 + 0.5 - size as f32 / 2.0,
            );
            let inside = dx * dx + dy * dy < (size as f32 * 0.42).powi(2);
            rgba8.extend_from_slice(if inside {
                &[60, 150, 50, 255]
            } else {
                &[60, 150, 50, 0]
            });
        }
    }
    ImageData {
        width: size,
        height: size,
        rgba8,
    }
    .mip_chain_with(ColorSpace::Srgb, MipFilter::Box)
}

/// A quad, two triangles, facing `normal`, both faces drawn by one winding.
fn card(center: Vec3, right: Vec3, up: Vec3, material: usize) -> ImpostorMesh {
    let normal = right.cross(up).normalize();
    ImpostorMesh {
        positions: vec![
            center - right - up,
            center + right - up,
            center + right + up,
            center - right + up,
        ],
        normals: vec![normal; 4],
        uvs: vec![
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 0.0),
            Vec2::new(0.0, 0.0),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        material,
    }
}

/// A tree: a trunk (a thin tall sphere stands in for it) and a crown of masked leaf cards at
/// many angles.
fn tree() -> ImpostorSource {
    let mut meshes = vec![sphere(Vec3::new(0.0, 1.5, 0.0), 0.2, 24, 32, 0)];
    meshes[0]
        .positions
        .iter_mut()
        .for_each(|p| p.y = 1.5 + (p.y - 1.5) * 7.0);
    let mut state = 7u32;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state % 10_000) as f32 / 10_000.0
    };
    for _ in 0..120 {
        let center = Vec3::new(next() * 2.4 - 1.2, 2.2 + next() * 1.6, next() * 2.4 - 1.2);
        let a = next() * std::f32::consts::TAU;
        let tilt = next() - 0.5;
        let right = Vec3::new(a.cos(), 0.0, a.sin()) * 0.3;
        let up = Vec3::new(-a.sin() * tilt, 1.0, a.cos() * tilt).normalize() * 0.3;
        meshes.push(card(center, right, up, 1));
    }
    ImpostorSource {
        meshes,
        materials: vec![
            ImpostorMaterial {
                base_color: [0.35, 0.22, 0.12, 1.0],
                ..Default::default()
            },
            ImpostorMaterial {
                texture: leaf(64),
                cutoff: Some(0.5),
                ..Default::default()
            },
        ],
    }
}

fn textured_sphere() -> ImpostorSource {
    ImpostorSource {
        meshes: vec![sphere(Vec3::ZERO, 1.0, 96, 48, 0)],
        materials: vec![ImpostorMaterial {
            base_color: [1.0, 0.9, 0.8, 1.0],
            texture: checker(256, 16),
            cutoff: None,
        }],
    }
}

/// A sphere seen from every frame is a disc of the sphere's radius over the baked sphere's
/// (which is round its box: √3 times larger), facing the viewer at its middle, its front at
/// the depth a radius in front of the centre.
#[test]
fn a_sphere_is_a_disc_from_every_frame() {
    let source = ImpostorSource {
        meshes: vec![sphere(Vec3::new(0.5, -0.25, 2.0), 1.0, 96, 48, 0)],
        materials: vec![ImpostorMaterial::default()],
    };
    for hemisphere in [true, false] {
        let layout = ImpostorLayout {
            frames: 6,
            resolution: 64,
            hemisphere,
        };
        let atlas = bake_impostor(&source, layout);
        let (center, radius) = source.bounding_sphere();
        assert_eq!(atlas.center, center);
        assert!((radius - 3f32.sqrt()).abs() < 1e-4);
        let size = layout.atlas_size();
        let res = layout.resolution;
        let disc = std::f32::consts::PI * (res as f32 / 2.0 / 3f32.sqrt()).powi(2);
        for j in 0..layout.frames {
            for i in 0..layout.frames {
                let mut covered = 0;
                for y in 0..res {
                    for x in 0..res {
                        let t = ((j * res + y) * size + i * res + x) as usize * 4;
                        if atlas.albedo[t + 3] != 0 {
                            covered += 1;
                            assert_eq!(&atlas.albedo[t..t + 3], &[255, 255, 255], "white");
                        }
                    }
                }
                assert!(
                    (covered as f32 - disc).abs() < disc * 0.03,
                    "frame ({i}, {j}): {covered} texels against {disc:.0}"
                );
                // The middle faces the viewer and is a radius in front of the centre.
                let t = ((j * res + res / 2) * size + i * res + res / 2) as usize * 4;
                let n = &atlas.normal_depth[t..t + 4];
                let normal = Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32) / 127.5 - Vec3::ONE;
                let toward = layout.frame_direction(i, j);
                assert!(
                    normal.dot(toward) > 0.99,
                    "frame ({i}, {j}): {normal} against {toward}"
                );
                let depth = n[3] as f32 / 255.0;
                let expected = 1.0 / 3f32.sqrt() * 0.5 + 0.5;
                assert!(
                    (depth - expected).abs() < 0.02,
                    "{depth} against {expected}"
                );
            }
        }
    }
}

/// A leaf card's cut-out texels let the ray through to what is behind them; seen from behind,
/// its normal faces the viewer.
#[test]
fn cut_out_texels_show_what_is_behind_them() {
    let behind = sphere(Vec3::new(0.0, 0.0, -3.0), 1.3, 48, 24, 0);
    let source = ImpostorSource {
        meshes: vec![card(Vec3::ZERO, Vec3::X, Vec3::Y, 1), behind],
        materials: vec![
            ImpostorMaterial {
                base_color: [1.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
            ImpostorMaterial {
                texture: leaf(32),
                cutoff: Some(0.5),
                ..Default::default()
            },
        ],
    };
    let layout = ImpostorLayout {
        frames: 3,
        resolution: 96,
        hemisphere: false,
    };
    let atlas = bake_impostor(&source, layout);
    // Frame (1, 1) of a whole sphere looks from +Y; frame (1, 2) from +Z and (1, 0) from -Z.
    let size = layout.atlas_size();
    let res = layout.resolution;
    let at = |i: u32, j: u32, x: u32, y: u32| ((j * res + y) * size + i * res + x) as usize * 4;
    let toward_z = layout.frame_direction(1, 2);
    assert!(toward_z.z > 0.99, "{toward_z}");
    let (center, radius) = source.bounding_sphere();
    // The card's middle is leaf; its corner is cut out and shows the red sphere behind it.
    let project = |p: Vec3, i: u32, j: u32| {
        let toward = layout.frame_direction(i, j);
        let (right, up) = ackee_bake::impostor::view_axes(toward);
        let d = p - center;
        let x = ((d.dot(right) / radius + 1.0) * 0.5 * res as f32) as u32;
        let y = ((1.0 - d.dot(up) / radius) * 0.5 * res as f32) as u32;
        (x, y)
    };
    let (x, y) = project(Vec3::ZERO, 1, 2);
    let leaf_texel = &atlas.albedo[at(1, 2, x, y)..at(1, 2, x, y) + 4];
    assert!(leaf_texel[1] > leaf_texel[0], "leaf green: {leaf_texel:?}");
    let (x, y) = project(Vec3::new(1.05, 1.05, 0.0), 1, 2);
    let gap = &atlas.albedo[at(1, 2, x, y)..at(1, 2, x, y) + 4];
    assert_eq!(gap[3], 0, "past the card and the sphere: empty");
    let (x, y) = project(Vec3::new(0.0, 0.0, -3.0), 1, 2);
    let through = &atlas.albedo[at(1, 2, x, y)..at(1, 2, x, y) + 4];
    // The sphere behind is hidden by the leaf's disc where they overlap...
    assert!(through[1] > through[0], "{through:?}");
    // ...and seen through the card's cut-out corner.
    let (x, y) = project(Vec3::new(0.7, 0.7, -3.0), 1, 2);
    let corner = &atlas.albedo[at(1, 2, x, y)..at(1, 2, x, y) + 4];
    assert_eq!(
        &corner[..3],
        &[255, 0, 0],
        "the red sphere through the corner"
    );
    // From -Z the card's back faces the viewer, and its normal is turned to face it.
    let toward_back = layout.frame_direction(1, 0);
    assert!(toward_back.z < -0.99);
    let (x, y) = project(Vec3::ZERO, 1, 0);
    let n = &atlas.normal_depth[at(1, 0, x, y)..at(1, 0, x, y) + 4];
    assert!(n[2] < 20, "the back face's normal faces -Z: {n:?}");
}

fn same_within(name: &str, jobs: &mut GpuJobs, source: &ImpostorSource, layout: ImpostorLayout) {
    let started = Instant::now();
    let cpu = bake_impostor(source, layout);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let gpu = bake_impostor_gpu(jobs, source, layout).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let difference = gpu.held_to(&cpu, &AtlasTolerance::default()).unwrap();
    eprintln!(
        "{name}: {} triangles, {} of {} texels covered; CPU {cpu_ms:.1} ms, GPU {gpu_ms:.1} ms; \
         {} texels' coverage differs, {} outliers, mean colour step {:.3}, worst {}",
        source
            .meshes
            .iter()
            .map(|m| m.indices.len() / 3)
            .sum::<usize>(),
        cpu.covered(),
        cpu.albedo.len() / 4,
        difference.coverage_differs,
        difference.outliers,
        difference.mean_colour,
        difference.worst
    );
    assert!(cpu.covered() > 0);
}

#[test]
fn the_gpu_bake_is_held_to_the_cpus() {
    let Some(mut jobs) = device() else {
        return;
    };
    // The kernel built once before timing.
    bake_impostor_gpu(
        &mut jobs,
        &tree(),
        ImpostorLayout {
            frames: 2,
            resolution: 8,
            hemisphere: true,
        },
    )
    .unwrap();
    same_within(
        "a textured sphere, 8 × 8 frames of 128",
        &mut jobs,
        &textured_sphere(),
        ImpostorLayout::default(),
    );
    same_within(
        "a tree of 120 masked cards, 8 × 8 frames of 128",
        &mut jobs,
        &tree(),
        ImpostorLayout::default(),
    );
    same_within(
        "the tree from every side, 6 × 6 frames of 96",
        &mut jobs,
        &tree(),
        ImpostorLayout {
            frames: 6,
            resolution: 96,
            hemisphere: false,
        },
    );
    // Split into dispatches of 97 texels: the same within the tolerance.
    jobs.split_finely(97);
    same_within(
        "the tree, split",
        &mut jobs,
        &tree(),
        ImpostorLayout {
            frames: 4,
            resolution: 32,
            hemisphere: true,
        },
    );
}

#[test]
fn bake_impostor_on_verifies_and_auto_keeps_the_cpu() {
    if device().is_none() {
        return;
    }
    let source = tree();
    let layout = ImpostorLayout {
        frames: 4,
        resolution: 64,
        hemisphere: true,
    };
    let (atlas, ran) = bake_impostor_on(&source, layout, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    assert_eq!(
        atlas,
        bake_impostor(&source, layout),
        "verify returns the CPU's"
    );
    let (_, ran) = bake_impostor_on(&source, layout, ToolDevice::Auto, false).unwrap();
    assert!(!ran.on_gpu(), "auto keeps the CPU: the GPU's is only close");
}

/// The bake at the size a game ships (8 × 8 frames of 256, a 2048² atlas) of a dense mesh:
/// the time on the CPU's pool and on the GPU.
#[test]
fn a_dense_impostor_bake_is_measured() {
    let Some(mut jobs) = device() else {
        return;
    };
    let mut source = tree();
    source
        .meshes
        .push(sphere(Vec3::new(0.0, 2.8, 0.0), 1.1, 256, 128, 0));
    let layout = ImpostorLayout {
        frames: 8,
        resolution: 256,
        hemisphere: true,
    };
    same_within(
        "a 66,000-triangle tree, a 2048² atlas",
        &mut jobs,
        &source,
        layout,
    );
}
