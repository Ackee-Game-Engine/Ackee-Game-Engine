//! Phase 57h: baking textures from meshes. A sphere baked onto a cube gives the analytic
//! normal map; the GPU's maps are held to the CPU's within `MapTolerance` on that and on a
//! bumpy rock baked onto a coarse sphere. GPU tests are skipped with a message where there is
//! no device, unless `ACKEE_REQUIRE_GPU=1`. `--nocapture` prints what was measured.

use std::time::Instant;

use ackee_bake::mesh_maps::{
    BakeMesh, MapTolerance, MeshMapSettings, bake_maps, bake_maps_gpu, bake_maps_on, texel_samples,
};
use ackee_gpu_jobs::{GpuJobs, ToolDevice};
use glam::{Vec2, Vec3};

/// The tests' device, where the kernel builds: on Direct3D 12 it needs DXC (FXC rejects its
/// walk of the hierarchy), and the tests are skipped with a message without it.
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

/// A latitude-longitude sphere of `columns` × `rows` quads, its surface pushed out by
/// `bump` (radius by direction), normals from the surface, UVs from longitude and latitude.
fn sphere(columns: u32, rows: u32, bump: impl Fn(Vec3) -> f32) -> BakeMesh {
    let mut mesh = BakeMesh::default();
    let point = |i: u32, j: u32| {
        let longitude = i as f32 / columns as f32 * std::f32::consts::TAU;
        let latitude = (0.5 - j as f32 / rows as f32) * std::f32::consts::PI;
        let d = Vec3::new(
            latitude.cos() * longitude.cos(),
            latitude.sin(),
            latitude.cos() * longitude.sin(),
        );
        d * bump(d)
    };
    for j in 0..=rows {
        for i in 0..=columns {
            let p = point(i, j);
            // The normal from the surface's neighbours, so a bumped sphere's normals are its
            // own.
            let east = point(i + 1, j) - point(i.saturating_sub(1), j);
            let north = point(i, j.saturating_sub(1)) - point(i, (j + 1).min(rows));
            let mut n = north.cross(east).normalize_or(p.normalize_or(Vec3::Y));
            if n.dot(p) < 0.0 {
                n = -n;
            }
            mesh.positions.push(p);
            mesh.normals.push(n);
            mesh.uvs
                .push(Vec2::new(i as f32 / columns as f32, j as f32 / rows as f32));
        }
    }
    for j in 0..rows {
        for i in 0..columns {
            let a = j * (columns + 1) + i;
            let (b, c, d) = (a + 1, a + columns + 1, a + columns + 2);
            mesh.indices.extend([a, c, b, b, c, d]);
        }
    }
    mesh
}

/// A cube of half-size `h`, each face its own quad in a 3 × 2 atlas of UVs.
fn cube(h: f32) -> BakeMesh {
    let mut mesh = BakeMesh::default();
    let faces = [
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::NEG_Z),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
    ];
    for (f, (normal, right, up)) in faces.into_iter().enumerate() {
        let cell = Vec2::new((f % 3) as f32 / 3.0, (f / 3) as f32 / 2.0);
        let base = mesh.positions.len() as u32;
        for (s, t) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            mesh.positions.push((normal + right * s + up * t) * h);
            mesh.normals.push(normal);
            // A margin of a twentieth of a cell round each face.
            let local = Vec2::new(0.5 + 0.45 * s, 0.5 - 0.45 * t);
            mesh.uvs
                .push(cell + Vec2::new(local.x / 3.0, local.y / 2.0));
        }
        mesh.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh
}

/// The unit sphere's normal where a texel's ray, from `distance` out along its normal and
/// back, meets it: the analytic answer, in the texel's tangent frame.
fn analytic(position: Vec3, normal: Vec3, tangent: Vec3, bitangent: Vec3, distance: f32) -> Vec3 {
    let origin = position + normal * distance;
    let direction = -normal;
    let b = origin.dot(direction);
    let c = origin.length_squared() - 1.0;
    let t = -b - (b * b - c).sqrt();
    let n = (origin + direction * t).normalize();
    Vec3::new(n.dot(tangent), n.dot(bitangent), n.dot(normal))
}

fn sphere_onto_cube_settings() -> MeshMapSettings {
    MeshMapSettings {
        width: 384,
        height: 256,
        ray_distance: 0.6,
        ao_rays: 16,
        ao_distance: 0.5,
        thickness_rays: 8,
        thickness_distance: 1.0,
        ..MeshMapSettings::default()
    }
}

#[test]
fn a_sphere_baked_onto_a_cube_is_the_analytic_normal_map() {
    let settings = sphere_onto_cube_settings();
    let (low, high) = (cube(0.5), sphere(512, 256, |_| 1.0));
    let maps = bake_maps(&low, &high, &settings);
    let samples = texel_samples(&low, settings.width, settings.height);
    let (mut sum, mut worst, mut covered) = (0.0f64, 0.0f64, 0usize);
    for sample in &samples {
        let i = sample.texel as usize;
        assert!(maps.coverage[i], "every face texel meets the sphere");
        let expected = analytic(
            sample.position,
            sample.normal,
            sample.tangent,
            sample.bitangent,
            settings.ray_distance,
        );
        let angle = f64::from(
            Vec3::from(maps.normal[i])
                .angle_between(expected)
                .to_degrees(),
        );
        sum += angle;
        worst = worst.max(angle);
        covered += 1;
    }
    let mean = sum / covered as f64;
    eprintln!(
        "a sphere onto a cube, {covered} texels: {mean:.4} degrees from the analytic normal on \
         average, {worst:.4} at worst"
    );
    assert!(covered > 50_000);
    assert!(mean < 0.05, "{mean}");
    assert!(worst < 0.5, "{worst}");
    // Where the cube's face meets the sphere square on, the map is flat; at a face's corner
    // the sphere leans away by as much as its direction does.
    let centre = samples
        .iter()
        .min_by(|a, b| {
            let d =
                |s: &&ackee_bake::mesh_maps::TexelSample| (s.position - s.normal * 0.5).length();
            d(a).total_cmp(&d(b))
        })
        .unwrap();
    assert!(Vec3::from(maps.normal[centre.texel as usize]).z > 0.9999);
    // A unit sphere's surface is everywhere a little inside the rays' starts: AO open.
    let open = samples
        .iter()
        .filter(|s| maps.ao[s.texel as usize] > 0.99)
        .count();
    assert!(open as f64 > 0.99 * covered as f64);
}

fn rock() -> BakeMesh {
    sphere(384, 192, |d| {
        1.0 + 0.04 * (d.x * 9.0).sin() * (d.y * 7.0).cos() + 0.02 * (d.z * 23.0 + d.x * 5.0).sin()
    })
}

/// The GPU's maps are the CPU's within `MapTolerance`: the sphere onto the cube, and a bumpy
/// rock onto a coarse sphere (whose occlusion and thickness are not trivial).
#[test]
fn gpu_maps_are_within_tolerance_of_the_cpus() {
    let Some(mut jobs) = device() else {
        return;
    };
    let tolerance = MapTolerance::default();
    let cases = [
        (
            "a sphere onto a cube",
            cube(0.5),
            sphere(512, 256, |_| 1.0),
            sphere_onto_cube_settings(),
        ),
        (
            "a rock onto a coarse sphere",
            sphere(24, 12, |_| 1.0),
            rock(),
            MeshMapSettings {
                width: 512,
                height: 256,
                ray_distance: 0.15,
                ao_rays: 32,
                ao_distance: 0.4,
                thickness_rays: 16,
                thickness_distance: 2.5,
                ..MeshMapSettings::default()
            },
        ),
    ];
    for (name, low, high, settings) in cases {
        let started = Instant::now();
        let cpu = bake_maps(&low, &high, &settings);
        let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        bake_maps_gpu(&mut jobs, &low, &high, &settings).unwrap();
        let started = Instant::now();
        let gpu = bake_maps_gpu(&mut jobs, &low, &high, &settings).unwrap();
        let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
        let difference = gpu
            .held_to(&cpu, &settings, &tolerance)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        eprintln!(
            "{name} on {}: {} texels, {} past the tolerance ({} covered on one only); normals \
             {:.5} degrees apart on average, {:.3} at worst; AO {:.5}, thickness {:.5} apart on \
             average; CPU pool {cpu_ms:.0} ms, GPU {gpu_ms:.0} ms",
            jobs.adapter_name(),
            difference.covered,
            difference.outliers,
            difference.coverage_differs,
            difference.mean_normal_degrees,
            difference.worst_normal_degrees,
            difference.mean_ao,
            difference.mean_thickness
        );
    }
}

/// `bake_maps_on` with `--verify` baked on the GPU and held it to the CPU's; `auto` keeps the
/// CPU, since the GPU's maps are only close.
#[test]
fn bake_maps_on_verifies_and_auto_keeps_the_cpu() {
    if device().is_none() {
        return;
    }
    let settings = MeshMapSettings {
        width: 96,
        height: 64,
        ray_distance: 0.6,
        ao_rays: 8,
        thickness_rays: 4,
        ..MeshMapSettings::default()
    };
    let (low, high) = (cube(0.5), sphere(128, 64, |_| 1.0));
    let (_, ran) = bake_maps_on(&low, &high, &settings, ToolDevice::Gpu, true).unwrap();
    assert!(ran.on_gpu());
    let (maps, ran) = bake_maps_on(&low, &high, &settings, ToolDevice::Auto, false).unwrap();
    assert!(!ran.on_gpu());
    assert_eq!(maps, bake_maps(&low, &high, &settings));
}

/// A 2K bake of the rock with 64 occlusion rays, timed on both.
/// `cargo test --release -p ackee_bake --test mesh_maps -- --ignored --nocapture`.
#[test]
#[ignore = "bakes 2K maps twice: run by hand"]
fn a_2k_rock_bake_is_measured() {
    let Some(mut jobs) = device() else {
        return;
    };
    let settings = MeshMapSettings {
        width: 2048,
        height: 1024,
        ray_distance: 0.15,
        ao_rays: 64,
        ao_distance: 0.4,
        thickness_rays: 16,
        thickness_distance: 2.5,
        ..MeshMapSettings::default()
    };
    let (low, high) = (sphere(24, 12, |_| 1.0), rock());
    let started = Instant::now();
    let cpu = bake_maps(&low, &high, &settings);
    let cpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    bake_maps_gpu(&mut jobs, &low, &high, &settings).unwrap();
    let started = Instant::now();
    let gpu = bake_maps_gpu(&mut jobs, &low, &high, &settings).unwrap();
    let gpu_ms = started.elapsed().as_secs_f64() * 1000.0;
    let difference = gpu
        .held_to(&cpu, &settings, &MapTolerance::default())
        .unwrap();
    eprintln!(
        "2048 x 1024, 64 AO rays, {} high-poly triangles on {}: CPU pool {cpu_ms:.0} ms, GPU \
         {gpu_ms:.0} ms; {difference:?}",
        rock().indices.len() / 3,
        jobs.adapter_name()
    );
}
