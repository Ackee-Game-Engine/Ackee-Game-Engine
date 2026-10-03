//! Phase 25 ("Headroom"): the ray scene past its old fixed sizes, on Vulkan and on D3D12.
//!
//! - **Instances.** The TLAS budget is the device's (`Renderer::ray_instance_limit`) rather
//!   than 65,536: a scatter of 200,000 cubes builds one TLAS and shows in a mirror. Past the
//!   budget the instances nearest the camera are kept, which a forced small budget shows.
//! - **Textures.** The bindless table grows from 4,096 to the device's binding-array limit
//!   (`Renderer::ray_texture_limit`): 10,000 materials, each with a 4×4 texture of its own,
//!   each show their own colour in a mirror. Past a forced small limit a material shades with
//!   its factors instead of any of its maps, is warned about once, and is listed for the
//!   editor's Problems panel.
//!
//! Every scene is the same shape: the camera at the origin looking down -Z at a mirror wall
//! 10 m away, and the things the test is about *behind* the camera, facing the mirror. Nothing
//! but a traced ray can see them, and a flat mirror maps each to a pixel that plain geometry
//! says ([`mirrored_pixel`]), so a pixel read back is the ray that hit one particular object.
//!
//! D3D12 traces only with DXC (Shader Model 6.5); it is looked for as `tests/meshlets_d3d12.rs`
//! does — `ACKEE_DXC_DIR`, beside the test binary, the Windows SDK's redistributable
//! directory — and the D3D12 half skips with a message without it. Either half skips on a GPU
//! with no ray queries. The tests take turns on the GPU: the scenes are large, and two at once
//! measure nothing.
#![expect(
    unsafe_code,
    reason = "the test puts DXC on PATH before any thread reads it"
)]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::log::LogBuffer;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::World;
use ackee_render::wgpu::{self, Backends};
use ackee_render::{
    AntiAliasing, Camera, Exposure, Material, MaterialDesc, MeshRenderer, PostSettings,
    ReflectionMode, ReflectionResolution, Reflections, RenderError, Renderer,
};
use ackee_scene::Transform;

/// How far in front of the camera the mirror stands.
const MIRROR: f32 = 10.0;

// -- The GPU, the backends and the log --------------------------------------------------------

fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The log, captured so the fallback's warning can be counted. The first test to ask
/// installs it; this binary's tests share it.
fn log() -> Option<&'static LogBuffer> {
    static LOG: OnceLock<Option<LogBuffer>> = OnceLock::new();
    LOG.get_or_init(|| ackee_core::log::init_with_capture(100_000))
        .as_ref()
}

/// The directory holding both `dxcompiler.dll` and `dxil.dll`, if there is one: DXC without
/// `dxil.dll` compiles shaders D3D12 refuses to load, unsigned.
fn dxc_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("ACKEE_DXC_DIR") {
        candidates.push(dir.into());
    }
    if let Ok(exe) = std::env::current_exe() {
        candidates.extend(exe.ancestors().skip(1).take(2).map(PathBuf::from));
    }
    let program_files =
        std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".into());
    candidates.push(PathBuf::from(program_files).join(r"Windows Kits\10\Redist\D3D\x64"));
    candidates
        .into_iter()
        .find(|dir| dir.join("dxcompiler.dll").is_file() && dir.join("dxil.dll").is_file())
}

/// Puts DXC on `PATH` once, for the D3D12 renderers (DXC finds `dxil.dll` by the ordinary DLL
/// search). Called with the GPU lock held, before any renderer of this binary is made.
fn dxc_on_path() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = dxc_dir()?;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let path =
            std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))
                .expect("the DXC directory goes on PATH");
        // SAFETY: under the GPU lock, which every test holds before it makes a renderer or
        // reads the environment through one.
        unsafe { std::env::set_var("PATH", path) };
        Some(dir)
    })
    .clone()
}

/// A renderer that traces on `backends`, with the instance it was made on, or `None` with the
/// reason printed.
fn traced_renderer(
    backends: Backends,
    width: u32,
    height: u32,
) -> Option<(wgpu::Instance, Renderer)> {
    if backends == Backends::DX12 && !cfg!(windows) {
        eprintln!("skipping D3D12: Windows only");
        return None;
    }
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    descriptor.backends = backends;
    if backends == Backends::DX12 {
        let Some(dir) = dxc_on_path() else {
            eprintln!(
                "skipping D3D12: no dxcompiler.dll and dxil.dll (set ACKEE_DXC_DIR, run \
                 scripts/fetch-dxc.ps1, or install the Windows SDK)"
            );
            return None;
        };
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::DynamicDxc {
            dxc_path: dir.join("dxcompiler.dll").to_string_lossy().into_owned(),
        };
    }
    let instance = wgpu::Instance::new(descriptor);
    let renderer = match pollster::block_on(Renderer::offscreen(&instance, None, width, height)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping {backends:?}: no adapter ({e})");
            return None;
        }
        Err(e) => panic!("no {backends:?} renderer: {e}"),
    };
    if !renderer.caps().ray_query {
        eprintln!(
            "skipping {backends:?}: {} on {} has no ray queries",
            renderer.info().adapter_name,
            renderer.info().backend
        );
        return None;
    }
    Some((instance, renderer))
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image.save_png(PathBuf::from(dir).join(name)).unwrap();
    }
}

// -- The scene --------------------------------------------------------------------------------

/// Traced reflections at a ray a pixel, and nothing between the radiance and the pixel: no
/// tonemapping, no bloom, no anti-aliasing, exposure one. An emissive of (1, 0, 0) in a mirror
/// reads back as red.
fn settings() -> PostSettings {
    PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(1.0),
        anti_aliasing: AntiAliasing::None,
        reflections: Some(Reflections {
            mode: ReflectionMode::RayTraced,
            resolution: ReflectionResolution::Full,
            distance: 1000.0,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The camera at the origin looking down -Z at a mirror wall. The clear colour is black, but a
/// ray that misses finds the default sky, a grey of about 90 a channel.
fn mirror_room(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, 0.0).looking_at(Vec3::new(0.0, 0.0, -1.0), Vec3::Y),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    let wall = renderer.upload_mesh(&MeshData::plane(400.0, 1.0));
    let mirror = renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        metallic: 1.0,
        roughness: 0.0,
        ..Default::default()
    });
    // The plane's normal is +Y; a quarter turn about X stands it up facing the camera.
    world.spawn_bundle((
        Transform {
            translation: Vec3::new(0.0, 0.0, -MIRROR),
            rotation: Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
            ..Default::default()
        },
        MeshRenderer {
            mesh: wall,
            material: mirror,
        },
    ));
    world
}

/// A quad behind the camera, facing the mirror.
fn facing_the_mirror(at: Vec3) -> Transform {
    Transform {
        translation: at,
        // A quarter turn the other way turns +Y to -Z.
        rotation: Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2),
        ..Default::default()
    }
}

/// Where the mirror shows `point` behind the camera: a flat mirror at z = -[`MIRROR`] puts the
/// image of (x, y, z) at (x, y, -2·MIRROR - z), which the camera — at the origin, looking down
/// -Z with the default 60° vertical field of view — projects like any other point.
fn mirrored_pixel(point: Vec3, width: u32, height: u32) -> (u32, u32) {
    let depth = 2.0 * MIRROR + point.z;
    let tan = (Camera::default().fov_y_radians * 0.5).tan();
    let aspect = width as f32 / height as f32;
    let x = point.x / (depth * tan * aspect);
    let y = point.y / (depth * tan);
    (
        ((x + 1.0) * 0.5 * width as f32) as u32,
        ((1.0 - y) * 0.5 * height as f32) as u32,
    )
}

/// Frames to settle on: the denoiser blurs a pixel with little history a little whatever its
/// surface (it may be a disocclusion), and a mirror stops being blurred at seven frames of it.
const FRAMES: u32 = 10;

fn render(renderer: &mut Renderer, world: &World, frames: u32) -> ImageData {
    for _ in 0..frames {
        renderer.render_world(world).unwrap();
    }
    renderer.read_pixels().unwrap()
}

/// A 4×4 texture of one colour.
fn solid(renderer: &mut Renderer, rgb: [u8; 3]) -> Handle<ackee_render::GpuTexture> {
    let rgba8 = [rgb[0], rgb[1], rgb[2], 255].repeat(16);
    renderer.upload_texture(&ImageData {
        width: 4,
        height: 4,
        rgba8,
    })
}

/// A material that glows with `map`: white emissive factor times the map, over a black base
/// colour, so its reflection is the map's colour — and plain white where the map is dropped.
fn glowing(
    renderer: &mut Renderer,
    map: Handle<ackee_render::GpuTexture>,
    base_map: Option<Handle<ackee_render::GpuTexture>>,
) -> Handle<Material> {
    renderer.create_material(MaterialDesc {
        base_color: [1.0, 1.0, 1.0, 1.0],
        base_color_texture: base_map.map(Into::into),
        emissive: [1.0, 1.0, 1.0],
        emissive_texture: Some(map.into()),
        ..Default::default()
    })
}

// -- Colours ----------------------------------------------------------------------------------

/// Six saturated colours: the primaries and the secondaries. A pixel is told apart from each
/// of the others, and from the white a dropped map shades as, by which channels are lit.
const COLOURS: [[bool; 3]; 6] = [
    [true, false, false],
    [false, true, false],
    [false, false, true],
    [true, true, false],
    [false, true, true],
    [true, false, true],
];

/// Which of [`COLOURS`] quad `i` of a grid `columns` wide is: the neighbours on every side
/// differ, so a map read from the texture next door is caught.
fn colour_of(i: usize, columns: usize) -> usize {
    (i % columns + 2 * (i / columns)) % COLOURS.len()
}

/// The texture colour for quad `i`: its class, lit channels at 200 to 255 so every texture is
/// its own.
fn texel(i: usize, columns: usize) -> [u8; 3] {
    let level = 200 + (i % 56) as u8;
    COLOURS[colour_of(i, columns)].map(|on| if on { level } else { 0 })
}

/// Whether `pixel` shows `class`: every lit channel well above every dark one. The dark ones
/// are not black: the mirror lays the default sky's grey, about 90 a channel, under whatever
/// it reflects, and a pixel of a traced mirror carries its ray's grain.
fn shows(pixel: [u8; 4], class: [bool; 3]) -> bool {
    let lit = (0..3)
        .filter(|&c| class[c])
        .map(|c| pixel[c])
        .min()
        .unwrap_or(0);
    let dark = (0..3)
        .filter(|&c| !class[c])
        .map(|c| pixel[c])
        .max()
        .unwrap_or(0);
    lit >= 90 && i32::from(lit) > i32::from(dark) + 40
}

/// The first and last columns and rows, through the middle of `image`, that differ from its
/// corner: the extent of whatever the mirror shows over the sky.
fn grid_bounds(image: &ImageData) -> (u32, u32, u32, u32) {
    let sky = image.pixel(2, 2);
    let differs = |p: [u8; 4]| (0..3).any(|c| p[c].abs_diff(sky[c]) > 20);
    let row: Vec<u32> = (0..image.width)
        .filter(|&x| differs(image.pixel(x, image.height / 2)))
        .collect();
    let column: Vec<u32> = (0..image.height)
        .filter(|&y| differs(image.pixel(image.width / 2, y)))
        .collect();
    (
        row[0],
        row[row.len() - 1],
        column[0],
        column[column.len() - 1],
    )
}

/// The mean of the 3×3 pixels around (`x`, `y`): a traced mirror is a ray a pixel, and one
/// pixel of it carries that ray's grain.
fn mean_around(image: &ImageData, x: u32, y: u32) -> [u8; 4] {
    let mut sum = [0u32; 4];
    for dy in 0..3 {
        for dx in 0..3 {
            let p = image.pixel(x + dx - 1, y + dy - 1);
            for c in 0..4 {
                sum[c] += u32::from(p[c]);
            }
        }
    }
    sum.map(|s| (s / 9) as u8)
}

/// Whether `pixel` is the white a material with no maps glows: every channel lit.
fn white(pixel: [u8; 4]) -> bool {
    pixel[..3].iter().all(|&c| c >= 150)
}

// -- 25d: instances ---------------------------------------------------------------------------

/// A 200,000-cube scatter behind the camera: a TLAS three times the old fixed budget, built
/// in one frame and traced.
fn a_200000_instance_scatter_traces(backends: Backends) {
    let _gpu = one_at_a_time();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 240;
    let Some((_instance, mut renderer)) = traced_renderer(backends, WIDTH, HEIGHT) else {
        return;
    };
    let limit = renderer.ray_instance_limit().expect("the renderer traces");
    let device_limit = renderer.device().limits().max_tlas_instance_count;
    eprintln!(
        "{}: TLAS budget {limit} instances (device max_tlas_instance_count {device_limit}, \
         adapter {})",
        renderer.info().backend,
        renderer.adapter().limits().max_tlas_instance_count
    );
    assert!(
        limit > 200_000,
        "the budget is the device's, not 65,536: {limit}"
    );

    let mut world = mirror_room(&mut renderer);
    renderer.set_post_settings(settings());
    // The mirror with nothing behind the camera: black.
    let empty = render(&mut renderer, &world, 2);

    // 200,000 cubes of 12 cm scattered through a box 40 m wide, 20 m high and 16 m deep behind
    // the camera. Scattered rather than on a lattice, whose columns line up along the rays near
    // the middle of the view and hide each other: here a ray through the box passes about
    // three and a half cubes on average, so nearly every one finds one. One mesh and one
    // material: the instances are what is measured.
    let cube = renderer.upload_mesh(&MeshData::cube(0.12));
    let green = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        emissive: [0.0, 1.0, 0.0],
        ..Default::default()
    });
    const COUNT: usize = 200_000;
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut unit = || {
        // xorshift64*: the same scatter on every run.
        seed ^= seed >> 12;
        seed ^= seed << 25;
        seed ^= seed >> 27;
        (seed.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) as f32 / (1u64 << 24) as f32
    };
    for _ in 0..COUNT {
        let at = Vec3::new(
            (unit() - 0.5) * 40.0,
            (unit() - 0.5) * 20.0,
            2.0 + unit() * 16.0,
        );
        world.spawn_bundle((
            Transform::from_translation(at),
            MeshRenderer {
                mesh: cube,
                material: green,
            },
        ));
    }
    let started = std::time::Instant::now();
    let image = render(&mut renderer, &world, 3);
    eprintln!(
        "{}: three frames of 200,000 instances in {:.2} s",
        renderer.info().backend,
        started.elapsed().as_secs_f64()
    );
    save(&image, &format!("ray_200k_{}.png", renderer.info().backend));

    let stats = renderer.stats();
    assert_eq!(
        stats.ray_instances as usize,
        COUNT + 1,
        "every cube and the mirror in one TLAS"
    );
    // The lattice fills the middle of the mirror: count the green in the middle third.
    let is_green = |p: [u8; 4]| p[1] > 60 && p[1] > p[0] + 30 && p[1] > p[2] + 30;
    let (mut green_pixels, mut green_before, mut total) = (0, 0, 0);
    for y in HEIGHT / 3..2 * HEIGHT / 3 {
        for x in WIDTH / 3..2 * WIDTH / 3 {
            total += 1;
            green_pixels += usize::from(is_green(image.pixel(x, y)));
            green_before += usize::from(is_green(empty.pixel(x, y)));
        }
    }
    eprintln!(
        "{green_pixels} of {total} mirror pixels show a cube ({green_before} before the scatter)"
    );
    assert_eq!(green_before, 0, "nothing green before the scatter");
    assert!(
        green_pixels * 2 > total,
        "the mirror shows the scatter: {green_pixels} of {total} pixels are green"
    );
}

#[test]
fn a_200000_instance_scatter_traces_on_vulkan() {
    a_200000_instance_scatter_traces(Backends::VULKAN);
}

#[test]
fn a_200000_instance_scatter_traces_on_d3d12() {
    a_200000_instance_scatter_traces(Backends::DX12);
}

/// Past a budget the nearest instances are kept, whatever order the scene offered them in.
fn a_full_tlas_keeps_the_nearest(backends: Backends) {
    let _gpu = one_at_a_time();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 240;
    let Some((_instance, mut renderer)) = traced_renderer(backends, WIDTH, HEIGHT) else {
        return;
    };
    let mut world = mirror_room(&mut renderer);
    renderer.set_post_settings(settings());
    let cube = renderer.upload_mesh(&MeshData::cube(1.5));
    let glow = renderer.create_material(MaterialDesc {
        base_color: [0.0, 0.0, 0.0, 1.0],
        emissive: [1.0, 1.0, 1.0],
        ..Default::default()
    });
    // Six cubes in a row 5 m behind the camera, offered far first. From the camera they are
    // 9.4, 7.1, 8.6, 5.4, 5.1 and 6.4 m away; the mirror's centre is 10 m.
    let xs = [8.0f32, 5.0, -7.0, 2.0, -1.0, -4.0];
    let centres: Vec<Vec3> = xs.iter().map(|&x| Vec3::new(x, 0.0, 5.0)).collect();
    for centre in &centres {
        world.spawn_bundle((
            Transform::from_translation(*centre),
            MeshRenderer {
                mesh: cube,
                material: glow,
            },
        ));
    }

    let all = render(&mut renderer, &world, 3);
    assert_eq!(
        renderer.stats().ray_instances,
        7,
        "six cubes and the mirror"
    );
    // Room for three: the cubes at x = -1, 2 and -4.
    renderer.set_ray_instance_limit(Some(3));
    let nearest = render(&mut renderer, &world, 3);
    assert_eq!(renderer.stats().ray_instances, 3, "the budget is kept");
    renderer.set_ray_instance_limit(None);
    let again = render(&mut renderer, &world, 3);
    save(
        &all,
        &format!("ray_nearest_all_{}.png", renderer.info().backend),
    );
    save(
        &nearest,
        &format!("ray_nearest_three_{}.png", renderer.info().backend),
    );

    for (i, centre) in centres.iter().enumerate() {
        let (x, y) = mirrored_pixel(*centre - Vec3::Z * 0.75, WIDTH, HEIGHT);
        let kept = [-1.0, 2.0, -4.0].contains(&centre.x);
        let (before, during, after) = (all.pixel(x, y), nearest.pixel(x, y), again.pixel(x, y));
        eprintln!(
            "cube {i} at x = {}: {before:?} -> {during:?} -> {after:?}",
            centre.x
        );
        assert!(
            white(before),
            "every cube reflects with room for all: {before:?}"
        );
        assert!(white(after), "and again once the budget is back: {after:?}");
        if kept {
            assert!(white(during), "a near cube is kept: {during:?}");
        } else {
            assert!(!white(during), "a far cube is left out: {during:?}");
        }
    }
}

#[test]
fn a_full_tlas_keeps_the_nearest_on_vulkan() {
    a_full_tlas_keeps_the_nearest(Backends::VULKAN);
}

#[test]
fn a_full_tlas_keeps_the_nearest_on_d3d12() {
    a_full_tlas_keeps_the_nearest(Backends::DX12);
}

// -- 25e: bindless textures -------------------------------------------------------------------

/// 10,000 quads behind the camera, each with its own material and its own 4×4 texture, and
/// every one shows its own texture's colour in the mirror. The table grows from 4,096 on the
/// way (to 16,384), which rebuilds the traced pipelines mid-frame.
fn ten_thousand_textures_shade(backends: Backends) {
    let _gpu = one_at_a_time();
    const SIZE: u32 = 1024;
    const COLUMNS: usize = 100;
    const COUNT: usize = COLUMNS * COLUMNS;
    let Some((_instance, mut renderer)) = traced_renderer(backends, SIZE, SIZE) else {
        return;
    };
    let limit = renderer.ray_texture_limit().expect("the renderer traces");
    eprintln!(
        "{}: bindless limit {limit} textures (device max_binding_array_elements_per_shader_stage \
         {}, adapter {})",
        renderer.info().backend,
        renderer
            .device()
            .limits()
            .max_binding_array_elements_per_shader_stage,
        renderer
            .adapter()
            .limits()
            .max_binding_array_elements_per_shader_stage
    );
    assert!(
        limit > 10_100,
        "the limit is the device's, not 4,096: {limit}"
    );

    let mut world = mirror_room(&mut renderer);
    renderer.set_post_settings(settings());
    // 5 m behind the camera the mirror's image is 25 m away; the grid fills 90% of the view.
    const BEHIND: f32 = 5.0;
    let half = 0.9 * (2.0 * MIRROR + BEHIND) * (Camera::default().fov_y_radians * 0.5).tan();
    let pitch = 2.0 * half / COLUMNS as f32;
    let quad = renderer.upload_mesh(&MeshData::plane(pitch * 0.85, 1.0));
    let mut centres = Vec::with_capacity(COUNT);
    for i in 0..COUNT {
        let texture = solid(&mut renderer, texel(i, COLUMNS));
        let material = glowing(&mut renderer, texture, None);
        let centre = Vec3::new(
            -half + pitch * ((i % COLUMNS) as f32 + 0.5),
            half - pitch * ((i / COLUMNS) as f32 + 0.5),
            BEHIND,
        );
        centres.push(centre);
        world.spawn_bundle((
            facing_the_mirror(centre),
            MeshRenderer {
                mesh: quad,
                material,
            },
        ));
    }
    let image = render(&mut renderer, &world, FRAMES);
    save(
        &image,
        &format!("ray_10k_textures_{}.png", renderer.info().backend),
    );
    assert!(
        renderer.ray_materials_without_maps().is_empty(),
        "every material's maps fit"
    );

    // Where the grid landed. The mirror's image of it is where `mirrored_pixel` says to within
    // a few pixels -- the pre-pass stores the mirror's normal quantized, which turns every ray
    // by the same hair and moves and scales the whole reflection by a pixel or two a side --
    // and at nine pixels a quad that is enough to read the neighbour. So the grid is found in
    // the image, and each quad read at its own place in it.
    let predicted = (
        mirrored_pixel(centres[0], SIZE, SIZE),
        mirrored_pixel(centres[COUNT - 1], SIZE, SIZE),
    );
    let (left, right, top, bottom) = grid_bounds(&image);
    eprintln!(
        "the grid's reflection spans x {left}..{right}, y {top}..{bottom}; its first and last \
         quads were predicted at {predicted:?}"
    );
    // The quads are 85% of the pitch, so the grid is 99.85 pitches across edge to edge.
    let pitch_x = (right - left + 1) as f32 / (COLUMNS as f32 - 0.15);
    let pitch_y = (bottom - top + 1) as f32 / (COLUMNS as f32 - 0.15);
    assert!(
        (pitch_x - pitch_y).abs() < 0.2 && (pitch_x - 9.2).abs() < 0.5,
        "the grid is where the geometry says, give or take the normal's quantization: \
         {pitch_x:.2} by {pitch_y:.2} pixels a quad"
    );
    let mut wrong = Vec::new();
    for i in 0..COUNT {
        let x = left as f32 + pitch_x * ((i % COLUMNS) as f32 + 0.425);
        let y = top as f32 + pitch_y * ((i / COLUMNS) as f32 + 0.425);
        let pixel = mean_around(&image, x as u32, y as u32);
        if !shows(pixel, COLOURS[colour_of(i, COLUMNS)]) {
            wrong.push((i, pixel));
        }
    }
    eprintln!(
        "{}: {} of {COUNT} textures shade in the mirror",
        renderer.info().backend,
        COUNT - wrong.len()
    );
    assert!(
        wrong.is_empty(),
        "{} quads do not show their own texture, the first: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(8)]
    );
}

#[test]
fn ten_thousand_textures_shade_in_reflections_on_vulkan() {
    ten_thousand_textures_shade(Backends::VULKAN);
}

#[test]
fn ten_thousand_textures_shade_in_reflections_on_d3d12() {
    ten_thousand_textures_shade(Backends::DX12);
}

/// Past a forced limit a material loses every map — not just the one past it — shades with
/// its factors, is warned about once, and is listed; with the limit lifted it has its maps back.
fn a_forced_limit_falls_back_to_the_factors(backends: Backends) {
    let _gpu = one_at_a_time();
    const WIDTH: u32 = 320;
    const HEIGHT: u32 = 240;
    let log = log();
    // The other backend's run warned about materials in the same slots.
    if let Some(log) = log {
        log.clear();
    }
    let Some((_instance, mut renderer)) = traced_renderer(backends, WIDTH, HEIGHT) else {
        return;
    };
    let mut world = mirror_room(&mut renderer);
    renderer.set_post_settings(settings());

    // In slot order: red and green before the limit, blue and the second map after it.
    let red = solid(&mut renderer, [255, 0, 0]);
    let green = solid(&mut renderer, [0, 255, 0]);
    let blue = solid(&mut renderer, [0, 0, 255]);
    let grey = solid(&mut renderer, [128, 128, 128]);
    assert!(
        red.index() < green.index() && green.index() < blue.index() && blue.index() < grey.index(),
        "textures take slots in the order they are made"
    );
    // Fits: glows red.
    let a = glowing(&mut renderer, red, None);
    // Past the limit: glows the white of its factor.
    let b = glowing(&mut renderer, blue, None);
    // Its emissive map fits and its base colour map does not: both go, and it glows white
    // rather than green.
    let c = glowing(&mut renderer, green, Some(grey));
    let quad = renderer.upload_mesh(&MeshData::plane(2.5, 1.0));
    let xs = [-3.5f32, 0.0, 3.5];
    for (x, material) in xs.iter().zip([a, b, c]) {
        world.spawn_bundle((
            facing_the_mirror(Vec3::new(*x, 0.0, 5.0)),
            MeshRenderer {
                mesh: quad,
                material,
            },
        ));
    }
    let at = |image: &ImageData, x: f32| {
        let (px, py) = mirrored_pixel(Vec3::new(x, 0.0, 5.0), WIDTH, HEIGHT);
        image.pixel(px, py)
    };
    let warnings = |b: Handle<Material>| {
        log.map(|log| {
            log.lines()
                .iter()
                .filter(|line| {
                    line.contains("past the bindless table's limit")
                        && line.contains(&format!("material={}", b.index()))
                })
                .count()
        })
    };

    let textured = render(&mut renderer, &world, FRAMES);
    assert!(renderer.ray_materials_without_maps().is_empty());
    let before = [
        at(&textured, xs[0]),
        at(&textured, xs[1]),
        at(&textured, xs[2]),
    ];
    eprintln!("with every map: {before:?}");
    assert!(shows(before[0], COLOURS[0]), "red: {:?}", before[0]);
    assert!(shows(before[1], COLOURS[2]), "blue: {:?}", before[1]);
    assert!(shows(before[2], COLOURS[1]), "green: {:?}", before[2]);

    renderer.set_ray_texture_limit(Some(blue.index()));
    assert_eq!(renderer.ray_texture_limit(), Some(blue.index()));
    let fallen = render(&mut renderer, &world, FRAMES);
    // A new material between frames writes the table again, which must not warn again.
    let _ = renderer.create_material(MaterialDesc::default());
    let fallen_again = render(&mut renderer, &world, 2);
    save(
        &fallen,
        &format!("ray_texture_fallback_{}.png", renderer.info().backend),
    );
    let after = [at(&fallen, xs[0]), at(&fallen, xs[1]), at(&fallen, xs[2])];
    eprintln!("past a limit of {}: {after:?}", blue.index());
    assert!(
        shows(after[0], COLOURS[0]),
        "a material that fits keeps its map: {:?}",
        after[0]
    );
    assert!(
        white(after[1]),
        "past the limit: the factor's white {:?}",
        after[1]
    );
    assert!(
        white(after[2]),
        "one map past the limit takes the other with it: {:?}",
        after[2]
    );
    assert_eq!(at(&fallen_again, xs[2]), after[2], "and stays that way");
    let mut listed = vec![b, c];
    listed.sort_by_key(|m| m.index());
    assert_eq!(renderer.ray_materials_without_maps(), listed.as_slice());
    for material in [b, c] {
        if let Some(count) = warnings(material) {
            assert_eq!(count, 1, "warned about once per material");
        }
    }
    if let Some(count) = warnings(a) {
        assert_eq!(count, 0, "not warned about a material that fits");
    }

    renderer.set_ray_texture_limit(None);
    let restored = render(&mut renderer, &world, FRAMES);
    assert!(renderer.ray_materials_without_maps().is_empty());
    let back = [
        at(&restored, xs[0]),
        at(&restored, xs[1]),
        at(&restored, xs[2]),
    ];
    eprintln!("the limit lifted: {back:?}");
    assert!(
        shows(back[1], COLOURS[2]) && shows(back[2], COLOURS[1]),
        "{back:?}"
    );
}

#[test]
fn a_forced_texture_limit_falls_back_to_the_factors_on_vulkan() {
    a_forced_limit_falls_back_to_the_factors(Backends::VULKAN);
}

#[test]
fn a_forced_texture_limit_falls_back_to_the_factors_on_d3d12() {
    a_forced_limit_falls_back_to_the_factors(Backends::DX12);
}

// -- Facts for docs/perf.md -------------------------------------------------------------------

/// What the ray scene's buffers cost at the sizes tested — the old fixed budget, the
/// 200,000-instance scatter's (rounded up to a power of two, as the TLAS grows) and the
/// engine's budget on this device — and whether a scene bind group can be made at the whole
/// bindless limit, and at what cost. Printed, for `docs/perf.md`; it asserts only that the
/// allocations succeed.
fn memory_at_the_sizes_tested(backends: Backends) {
    let _gpu = one_at_a_time();
    let Some((_instance, renderer)) = traced_renderer(backends, 64, 64) else {
        return;
    };
    let device = renderer.device();
    let backend = renderer.info().backend.clone();
    let allocated = || {
        device
            .generate_allocator_report()
            .map(|report| report.total_allocated_bytes)
    };
    let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    let budget = renderer.ray_instance_limit().expect("the renderer traces");
    eprintln!(
        "{backend}: max_tlas_instance_count {}, instance budget {budget}",
        device.limits().max_tlas_instance_count
    );
    for instances in [65_536u32, 262_144, budget] {
        let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let before = allocated();
        let tlas = device.create_tlas(&wgpu::CreateTlasDescriptor {
            label: Some("headroom tlas"),
            max_instances: instances,
            flags: wgpu::AccelerationStructureFlags::PREFER_FAST_BUILD,
            update_mode: wgpu::AccelerationStructureUpdateMode::Build,
        });
        let with_tlas = allocated();
        // `RayObject` is 80 bytes (`ray_scene.rs`).
        let objects = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("headroom objects"),
            size: u64::from(instances) * 80,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let with_objects = allocated();
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{instances} instances: {error:?}");
        match (before, with_tlas, with_objects) {
            (Some(before), Some(tlas_bytes), Some(object_bytes)) => eprintln!(
                "{backend}: {instances} instances: TLAS and its instance buffer {:.1} MiB, \
                 object buffer {:.1} MiB",
                mib(tlas_bytes - before),
                mib(object_bytes - tlas_bytes)
            ),
            _ => eprintln!("{backend}: no allocator report"),
        }
        drop((tlas, objects));
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }

    // The bindless array at the lengths it grows through -- where it starts, where the
    // 10,000-texture scene takes it, and the whole limit -- as a layout of that length and bind
    // groups made from it with a handful of views bound, the way a scene of a few textures
    // would. What a group costs to make is what a frame pays twice.
    let limit = renderer.ray_texture_limit().expect("the renderer traces");
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("headroom texel"),
        size: wgpu::Extent3d {
            width: 4,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let views = vec![&view; 64];
    for length in [4096, 16_384, limit] {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("headroom bindless"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: std::num::NonZeroU32::new(length),
            }],
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        // Six at once: two a frame, three frames in flight.
        let started = std::time::Instant::now();
        let groups: Vec<wgpu::BindGroup> = (0..6)
            .map(|_| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("headroom bindless"),
                    layout: &layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureViewArray(&views),
                    }],
                })
            })
            .collect();
        let elapsed = started.elapsed();
        let error = pollster::block_on(scope.pop());
        eprintln!(
            "{backend}: a bindless array of {length} (limit {limit}): six bind groups in \
             {:.2} ms ({:.3} ms each), {}",
            elapsed.as_secs_f64() * 1e3,
            elapsed.as_secs_f64() * 1e3 / 6.0,
            error
                .as_ref()
                .map_or("no error".to_owned(), ToString::to_string)
        );
        assert!(error.is_none(), "bind groups of {length}: {error:?}");
        drop(groups);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }
}

#[test]
fn memory_at_the_sizes_tested_on_vulkan() {
    memory_at_the_sizes_tested(Backends::VULKAN);
}

#[test]
fn memory_at_the_sizes_tested_on_d3d12() {
    memory_at_the_sizes_tested(Backends::DX12);
}
