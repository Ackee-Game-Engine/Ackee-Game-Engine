//! DXC's output kept across runs (28e, ADR 0076): the patched wgpu-hal stores what DXC compiled
//! for D3D12 and hands it back to the next instance, which then compiles nothing and draws the
//! same frame byte for byte. A different DXC (here, a salted identity) misses; a damaged entry
//! is refused and compiled again.
//!
//! One test, in a process of its own, because the cache's directory is chosen per process.
//! Skips (passes with a message) off Windows, without DXC, without a D3D12 adapter, when
//! `WGPU_DX12_COMPILER` chooses the compiler or `ACKEE_DXC_CACHE=off` turns the cache off.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::backend::{self, DxcCacheStats};
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, wgpu,
};
use ackee_scene::Transform;

/// A D3D12 renderer drawing a lit cube: its frame, its DXC cache counts, and how long it took
/// from the instance to the first frame read back, in milliseconds.
fn draw(size: (u32, u32)) -> Option<(Vec<u8>, DxcCacheStats, f64)> {
    let start = Instant::now();
    let instance = Renderer::create_instance_on(wgpu::Backends::DX12);
    let mut renderer =
        match pollster::block_on(Renderer::offscreen(&instance, None, size.0, size.1)) {
            Ok(renderer) => renderer,
            Err(RenderError::NoAdapter(error))
                if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping: no D3D12 adapter ({error})");
                return None;
            }
            Err(error) => panic!("the D3D12 renderer: {error}"),
        };
    assert_eq!(renderer.info().backend, "Dx12");
    let mesh = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let material = renderer.create_material(MaterialDesc::default());
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(3.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    renderer.render_world(&world).unwrap();
    let pixels = renderer.read_pixels().unwrap().rgba8;
    let elapsed = start.elapsed().as_secs_f64() * 1000.0;
    let stats = backend::dxc_cache_stats(renderer.device())
        .expect("a D3D12 renderer with DXC and a cache directory has a DXC cache");
    Some((pixels, stats, elapsed))
}

/// The cache's entry files under `dir`.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(shards) = std::fs::read_dir(dir.join("v1")) else {
        return found;
    };
    for shard in shards.flatten() {
        if let Ok(files) = std::fs::read_dir(shard.path()) {
            found.extend(
                files
                    .flatten()
                    .map(|file| file.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "dxil")),
            );
        }
    }
    found.sort();
    found
}

#[test]
fn dxc_output_is_kept_across_instances() {
    if !cfg!(windows) {
        eprintln!("skipping: D3D12 is Windows only");
        return;
    }
    if std::env::var_os("WGPU_DX12_COMPILER").is_some() {
        eprintln!("skipping: WGPU_DX12_COMPILER chooses the compiler for this run");
        return;
    }
    if backend::dxc_cache_forced_off() {
        eprintln!("skipping: ACKEE_DXC_CACHE=off");
        return;
    }
    let equipment = backend::d3d12_equipment();
    if equipment.dxc.is_none() {
        eprintln!(
            "skipping: {}",
            equipment.why_no_dxc().unwrap_or("no DXC to be found")
        );
        return;
    }

    // A directory of the test's own, empty, so the first instance finds nothing.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("dxc-cache-test");
    if dir.exists() {
        std::fs::remove_dir_all(&dir).expect("the test's own cache directory is removable");
    }
    backend::set_dxc_cache_directory(Some(dir.clone()));
    const SIZE: (u32, u32) = (96, 64);

    // 1. Cold: everything compiled, everything written.
    let Some((cold_frame, cold, cold_ms)) = draw(SIZE) else {
        return;
    };
    eprintln!("cold: {cold:?}, {cold_ms:.0} ms from the instance to the first frame");
    assert!(cold.misses > 0, "the first instance compiles: {cold:?}");
    // A shader asked for again after wgpu-hal's in-memory cache let it go is a hit even here.
    let total = cold.hits + cold.misses;
    assert_eq!(cold.rejected, 0, "{cold:?}");
    assert_eq!(cold.write_failures, 0, "{cold:?}");
    let written = entries(&dir);
    assert_eq!(
        written.len() as u64,
        cold.misses,
        "one entry per shader DXC compiled"
    );

    // 2. Warm: nothing compiled, the same frame.
    let (warm_frame, warm, warm_ms) = draw(SIZE).expect("the adapter is still there");
    eprintln!("warm: {warm:?}, {warm_ms:.0} ms from the instance to the first frame");
    assert_eq!(
        warm.misses, 0,
        "the second instance compiles nothing: {warm:?}"
    );
    assert_eq!(warm.hits, total, "{warm:?}");
    assert_eq!(warm.rejected, 0, "{warm:?}");
    assert!(
        warm_frame == cold_frame,
        "the frame drawn from cached DXIL is byte-identical"
    );

    // 3. Another DXC: a salted identity is another key, so everything misses.
    backend::set_dxc_cache_identity_salt(Some("another dxc".to_owned()));
    let salted = draw(SIZE).map(|(frame, stats, _)| (frame, stats));
    backend::set_dxc_cache_identity_salt(None);
    let (salted_frame, salted) = salted.expect("the adapter is still there");
    assert_eq!(
        (salted.hits, salted.misses),
        (cold.hits, cold.misses),
        "a different DXC finds none of the first one's entries"
    );
    assert!(salted_frame == cold_frame);

    // 4. A damaged entry: refused, compiled again, rewritten; the frame unchanged.
    let victim = &written[written.len() / 2];
    let mut bytes = std::fs::read(victim).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x5a;
    std::fs::write(victim, &bytes).unwrap();
    let (damaged_frame, damaged, _) = draw(SIZE).expect("the adapter is still there");
    assert_eq!(
        damaged.rejected, 1,
        "the flipped byte is caught: {damaged:?}"
    );
    assert_eq!(damaged.misses, 0, "{damaged:?}");
    assert_eq!(damaged.hits, total - 1, "{damaged:?}");
    assert_eq!(damaged.write_failures, 0, "{damaged:?}");
    assert!(damaged_frame == cold_frame);
    let (_, repaired, _) = draw(SIZE).expect("the adapter is still there");
    assert_eq!(
        (repaired.hits, repaired.misses, repaired.rejected),
        (total, 0, 0),
        "the entry was written again"
    );

    // 5. Off: no directory, no cache.
    backend::set_dxc_cache_directory(None);
    let instance = Renderer::create_instance_on(wgpu::Backends::DX12);
    let renderer = pollster::block_on(Renderer::offscreen(&instance, None, SIZE.0, SIZE.1))
        .expect("the adapter is still there");
    assert_eq!(backend::dxc_cache_stats(renderer.device()), None);
    backend::reset_dxc_cache_directory();
    let _ = std::fs::remove_dir_all(&dir);
}
