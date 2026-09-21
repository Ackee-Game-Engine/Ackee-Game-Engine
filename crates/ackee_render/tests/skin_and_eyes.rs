//! Skin, eyes and teeth: the surfaces a face is made of.
//!
//! Every check here is about something a metallic-roughness material cannot do. Skin reddens at
//! its terminator and a plastic ball of the same colour does not; an iris slides under the
//! cornea as the head turns and a painted one does not; a skin highlight has a skirt around it
//! that a single lobe can only get by being rough everywhere; a wrinkle appears when the shape
//! that drives it fires and at no other time; and a pupil shuts in the light.
//!
//! Frames are rendered without tonemapping or bloom, so the numbers below are the shading's
//! rather than the composite's. Skips (passes with a message) when no GPU adapter is available,
//! unless `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::{ImageData, MeshData};
use ackee_core::Handle;
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DiffusionProfile, DirectionalLight, Exposure, EyeParams, Material, MaterialDesc,
    MeshRenderer, MorphWeights, PointLight, PostSettings, RectLight, RenderError, Renderer,
    SkinParams, SurfaceKind, TeethParams, TextureOptions, Tier, WrinkleDrive,
};
use ackee_scene::Transform;

/// One GPU test at a time: the adapter is shared, and several renderers at once is what makes a
/// software adapter run out of memory.
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

const SIZE: u32 = 160;

fn headless(tier: Tier, size: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(size, size)) {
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

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// Mean structural similarity of two images' luminance over 8x8 windows, as the Phase 19 tier
/// comparisons measure it (`tests/clustered.rs`).
fn ssim(a: &ImageData, b: &ImageData) -> f64 {
    let luma = |image: &ImageData, x: u32, y: u32| {
        let p = image.pixel(x, y);
        0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])
    };
    let (c1, c2) = ((0.01 * 255.0f64).powi(2), (0.03 * 255.0f64).powi(2));
    let mut total = 0.0;
    let mut windows = 0;
    for wy in (0..a.height - 8).step_by(8) {
        for wx in (0..a.width - 8).step_by(8) {
            let (mut ma, mut mb, mut va, mut vb, mut cov) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    ma += luma(a, x, y);
                    mb += luma(b, x, y);
                }
            }
            ma /= 64.0;
            mb /= 64.0;
            for y in wy..wy + 8 {
                for x in wx..wx + 8 {
                    let (da, db) = (luma(a, x, y) - ma, luma(b, x, y) - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            let (va, vb, cov) = (va / 63.0, vb / 63.0, cov / 63.0);
            total += ((2.0 * ma * mb + c1) * (2.0 * cov + c2))
                / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            windows += 1;
        }
    }
    total / f64::from(windows)
}

fn save(image: &ImageData, name: &str) {
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        image
            .save_png(std::path::PathBuf::from(dir).join(name))
            .unwrap();
    }
}

// ----- the scenes ---------------------------------------------------------------------------

fn camera(world: &mut World, eye: Vec3, target: Vec3) {
    world.spawn_bundle((
        Transform::from_translation(eye).looking_at(target, Vec3::Y),
        Camera {
            fov_y_radians: 45f32.to_radians(),
            near: 0.01,
            far: 10.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
}

fn key_light(world: &mut World, towards: Vec3, intensity: f32, ambient: [f32; 3]) {
    world.spawn_bundle((
        Transform::default().looking_to(towards, Vec3::Y),
        DirectionalLight {
            intensity,
            color: [1.0; 3],
            ambient,
            shadows: false,
            ..Default::default()
        },
    ));
}

/// A head-sized sphere lit hard from the left, with a terminator across the middle of it.
///
/// The radius is four centimetres because a diffusion profile is measured in millimetres: at
/// this size and this distance the skin's four and a half millimetres of red scatter are several
/// pixels, which is what makes a bleed something a test can see.
fn sphere_world(renderer: &mut Renderer, material: Handle<Material>) -> World {
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.04, 64, 32));
    let mut world = World::new();
    camera(&mut world, Vec3::new(0.0, 0.0, 0.12), Vec3::ZERO);
    key_light(&mut world, Vec3::X, 0.2, [0.0; 3]);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: sphere,
            material,
        },
    ));
    world
}

/// A quad in the XY plane facing +Z, with its own tangent frame written out rather than
/// generated, because the eye tests predict where the iris lands and cannot do that without
/// knowing exactly which way the tangent points.
///
/// u runs with +X and v runs with -Y, so the tangent is +X and the bitangent
/// `cross(N, T) * w = cross(+Z, +X) * -1` is -Y, which is the direction v grows in.
fn eye_quad(size: f32) -> MeshData {
    let h = size / 2.0;
    MeshData {
        positions: vec![[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        tangents: vec![[1.0, 0.0, 0.0, -1.0]; 4],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

const QUAD_SIZE: f32 = 0.07;
/// How far the camera sits from the quad, and its vertical field of view.
const QUAD_DISTANCE: f32 = 0.09;
const QUAD_FOV: f32 = 45.0;

/// Pixels per world unit on the plane the quad lies in.
fn quad_scale(size: u32) -> f32 {
    (size as f32 / 2.0) / (QUAD_DISTANCE * (QUAD_FOV.to_radians() / 2.0).tan())
}

/// The eye quad, seen from a camera straight in front of it.
///
/// The camera never moves. What moves is where the iris sits in the mesh's UVs, which is what
/// sets the angle the cornea is seen at: a point off the axis of a quad in front of a camera is
/// a point the eye looks at obliquely, and that is all a turned head is. Keeping the camera
/// still keeps the projection still, so a pixel measured in one frame and a pixel measured in
/// another differ by exactly what the shading did.
fn eye_world(renderer: &mut Renderer, material: Handle<Material>) -> World {
    let quad = renderer.upload_mesh(&eye_quad(QUAD_SIZE));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, QUAD_DISTANCE),
        Camera {
            fov_y_radians: QUAD_FOV.to_radians(),
            near: 0.01,
            far: 10.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    // Flat, bright ambient light, so what the frame shows is the albedo the eye branch built:
    // the pupil is dark because it is a hole, not because it is turned away from a lamp.
    key_light(&mut world, -Vec3::Z, 0.0, [1.0; 3]);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: quad,
            material,
        },
    ));
    world
}

fn eye_material(renderer: &mut Renderer, eye: EyeParams) -> Handle<Material> {
    renderer.create_material(MaterialDesc {
        surface_kind: SurfaceKind::Eye,
        base_color: [0.9, 0.9, 0.88, 1.0],
        roughness: 0.1,
        metallic: 0.0,
        eye,
        subsurface: Some(DiffusionProfile::sclera()),
        ..Default::default()
    })
}

/// Where the refraction formula says the pupil lands, in pixels.
///
/// This is the shader's own arithmetic done again on the CPU. The camera is at
/// `(0, 0, QUAD_DISTANCE)` looking down -Z and the quad lies in the XY plane with `u` running
/// with +X, so a surface point at world x sees the eye along `(-x, 0, D)` and, in the tangent
/// frame `T = +X, B = -Y, N = +Z` that `eye_quad` writes out, along `(-x/L, 0, D/L)`.
///
///     I     = -view_tangent                      the ray going into the cornea
///     cos_i = -dot(N, I) = view_tangent.z
///     k     = 1 - eta^2 (1 - cos_i^2)
///     r     = eta I + (eta cos_i - sqrt(k)) N    so r.x = -eta view_tangent.x and -r.z = sqrt(k)
///     du    = r.x * iris_depth / sqrt(k)
///
/// The shader samples the iris at `uv + du`, so the texel that shows the pupil is the one whose
/// own `uv + du` is the iris centre. `du` depends on where that texel is, so this walks the
/// fixed point rather than evaluating it once -- a few iterations is far below a pixel.
fn predicted_pupil_pixel(eye: &EyeParams, size: u32) -> f32 {
    let eta = 1.0 / eye.cornea_ior;
    let shift = |world_x: f32| {
        let length = (world_x * world_x + QUAD_DISTANCE * QUAD_DISTANCE).sqrt();
        let view_tangent_x = -world_x / length;
        let cos_i = QUAD_DISTANCE / length;
        let k = 1.0 - eta * eta * (1.0 - cos_i * cos_i);
        -eta * view_tangent_x * eye.iris_depth / k.sqrt()
    };
    // Start where the iris centre is and walk to where the texel showing it must be.
    let mut world_x = (eye.iris_centre[0] - 0.5) * QUAD_SIZE;
    for _ in 0..24 {
        let u = eye.iris_centre[0] - shift(world_x);
        world_x = (u - 0.5) * QUAD_SIZE;
    }
    size as f32 / 2.0 + world_x * quad_scale(size)
}

/// Where the pupil is on the middle row, in pixels.
///
/// The darkest pixel of the row and then a centroid of the darkness around it, rather than a
/// threshold crossing, because the pupil's edge is a smoothstep and a threshold would quantize
/// the answer to a whole pixel. Local to the darkest point so the limbus, which is a dark ring
/// of its own further out, cannot drag the answer towards it.
fn pupil_centre(image: &ImageData, window: usize) -> f32 {
    let row = image.height / 2;
    let lit: Vec<f32> = (0..image.width)
        .map(|x| f32::from(image.pixel(x, row)[1]))
        .collect();
    let brightest = lit.iter().copied().fold(0.0f32, f32::max);
    assert!(brightest > 20.0, "the eye is lit at all: {brightest}");
    // Where the quad actually is on the row: everything between its first lit column and its
    // last, pulled in by a margin so the edge itself, which is dark because it is an edge,
    // cannot be mistaken for the pupil.
    let first_lit = lit.iter().position(|v| *v > brightest * 0.5).expect("lit");
    let last_lit = lit.iter().rposition(|v| *v > brightest * 0.5).expect("lit");
    let margin = 4;
    let darkest = (first_lit + margin..last_lit - margin)
        .min_by(|a, b| lit[*a].total_cmp(&lit[*b]))
        .expect("the quad is on screen");
    // A pupil nothing blurs is flat across its floor, and the first of many equal minima is its
    // left edge: a window about that would cut the right side off and pull the answer left.
    // The middle of the floor is what the window is centred on.
    let floor = lit[darkest] + 2.0;
    let floor_end = (darkest..last_lit - margin)
        .take_while(|x| lit[*x] <= floor)
        .last()
        .unwrap_or(darkest);
    let darkest = (darkest + floor_end) / 2;
    let first = darkest.saturating_sub(window);
    let last = (darkest + window + 1).min(lit.len());
    let mut weight = 0.0;
    let mut moment = 0.0;
    for (x, value) in lit.iter().enumerate().take(last).skip(first) {
        let darkness = (brightest * 0.5 - value).max(0.0);
        weight += darkness;
        moment += darkness * x as f32;
    }
    assert!(weight > 0.0, "the pupil is somewhere on the row");
    moment / weight
}

/// An eye chart painted the way this template asks for one: the eyeball seen face on, with the
/// pupil a dark disc in the middle of it, the iris a coloured ring around that and the white of
/// the eye outside.
///
/// `radius` is where the iris meets the white, in UV, and `pupil` is the painted pupil's radius
/// as a fraction of it -- the two numbers [`EyeParams`] has to be told about a painting. The
/// iris has radial fibres in it so a test can tell a sample of the iris from a flat fill.
fn painted_eye(radius: f32, pupil: f32) -> ImageData {
    const N: u32 = 256;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let u = (x as f32 + 0.5) / N as f32 - 0.5;
            let v = (y as f32 + 0.5) / N as f32 - 0.5;
            let distance = (u * u + v * v).sqrt() / radius;
            let pixel = if distance < pupil {
                [8, 8, 10, 255]
            } else if distance < 1.0 {
                let fibres = 0.85 + 0.15 * (v.atan2(u) * 24.0).sin();
                [
                    (44.0 * fibres) as u8,
                    (170.0 * fibres) as u8,
                    (72.0 * fibres) as u8,
                    255,
                ]
            } else {
                [238, 238, 235, 255]
            };
            rgba.extend_from_slice(&pixel);
        }
    }
    ImageData {
        width: N,
        height: N,
        rgba8: rgba,
    }
}

/// An eyeball's own size, in metres, and how far the camera stands off it.
///
/// Life-sized, and that is the point of the number rather than a detail of the framing. A
/// diffusion profile is measured in millimetres and the subsurface blur walks it in millimetres,
/// so how much of an eye the blur can reach across depends on how big the eye really is. A quad
/// the size of a face would be blurred over a fortieth of its iris and would prove nothing; this
/// is the twelve millimetres of cornea an eye actually has, at a distance that fills the frame
/// with it.
const EYE_SIZE: f32 = 0.022;
const EYE_CAMERA: f32 = 0.0295;

/// Pixels per UV unit across the life-sized eye quad.
fn eye_scale(size: u32) -> f32 {
    EYE_SIZE * (size as f32 / 2.0) / (EYE_CAMERA * (QUAD_FOV.to_radians() / 2.0).tan())
}

/// The life-sized eye quad, seen face on under a flat ambient, so what the frame shows is the
/// albedo the eye branch built rather than where a lamp happens to be.
fn painted_eye_world(renderer: &mut Renderer, material: Handle<Material>) -> World {
    let quad = renderer.upload_mesh(&eye_quad(EYE_SIZE));
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 0.0, EYE_CAMERA),
        Camera {
            fov_y_radians: QUAD_FOV.to_radians(),
            near: 0.001,
            far: 10.0,
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
    ));
    key_light(&mut world, -Vec3::Z, 0.0, [1.0; 3]);
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: quad,
            material,
        },
    ));
    world
}

/// A three-row wrinkle texture: each row is a tangent-space normal in X and Y and its own region
/// mask in blue. Row 0 creases the left half, row 1 the right, row 2 nothing at all.
fn wrinkle_texture() -> ImageData {
    const W: u32 = 16;
    const H: u32 = 48;
    let mut rgba = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        let row = y / 16;
        for x in 0..W {
            let left = x < W / 2;
            let mask = match row {
                0 => u8::from(left) * 255,
                1 => u8::from(!left) * 255,
                _ => 0,
            };
            // A steep slope along +u, which is a normal a light from the side has to notice.
            rgba.extend_from_slice(&[230, 128, mask, 255]);
        }
    }
    ImageData {
        width: W,
        height: H,
        rgba8: rgba,
    }
}

// ----- the tests ----------------------------------------------------------------------------

/// Skin is not a plastic ball painted the colour of skin. What separates them is what happens at
/// the terminator: light that went in on the lit side comes back out past it, and what comes
/// back is red, because red is the only channel that survives four millimetres of dermis.
#[test]
fn skin_reddens_at_its_terminator_where_a_plastic_sphere_only_darkens() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let albedo = [0.78, 0.6, 0.52, 1.0];
    let plastic = renderer.create_material(MaterialDesc {
        base_color: albedo,
        roughness: 0.45,
        metallic: 0.0,
        ..Default::default()
    });
    let skin = renderer.create_material(MaterialDesc {
        surface_kind: SurfaceKind::Skin,
        base_color: albedo,
        roughness: 0.45,
        metallic: 0.0,
        subsurface: Some(DiffusionProfile::skin()),
        ..Default::default()
    });
    let world = sphere_world(&mut renderer, plastic);
    let plastic_frame = render(&mut renderer, &world);
    let world = sphere_world(&mut renderer, skin);
    let skin_frame = render(&mut renderer, &world);
    save(&plastic_frame, "skin_plastic.png");
    save(&skin_frame, "skin_skin.png");

    // The penumbra band: the columns of the middle row where the plastic sphere has gone dark
    // but is not yet black, which is exactly where a diffusion profile does its work.
    let row = SIZE / 2;
    let green = |image: &ImageData, x: u32| f64::from(image.pixel(x, row)[1]);
    let brightest = (0..SIZE)
        .map(|x| green(&plastic_frame, x))
        .fold(0.0, f64::max);
    let band: Vec<u32> = (0..SIZE)
        .filter(|&x| {
            let g = green(&plastic_frame, x);
            g > brightest * 0.02 && g < brightest * 0.25
        })
        .collect();
    assert!(
        band.len() >= 4,
        "there is a penumbra to measure in: {} columns",
        band.len()
    );

    let ratio = |image: &ImageData| {
        let mut total = 0.0;
        for &x in &band {
            let p = image.pixel(x, row);
            total += f64::from(p[0]) / f64::from(p[1]).max(1.0);
        }
        total / band.len() as f64
    };
    let (plastic_ratio, skin_ratio) = (ratio(&plastic_frame), ratio(&skin_frame));
    assert!(
        skin_ratio > plastic_ratio * 1.05,
        "skin is redder at the terminator than plastic of the same albedo: red/green {skin_ratio:.3} \
         against {plastic_ratio:.3} over {} columns",
        band.len(),
    );
}

/// The iris sits behind a refracting cornea, so it slides as the eye is seen from further off
/// its axis. This puts the iris at three places on the quad -- which is three view angles -- and
/// checks where the pupil landed against the formula in `eye_iris_uv`, worked out again on the
/// CPU.
#[test]
fn the_iris_shifts_with_the_view_angle_by_the_refraction_formula() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    // A deep chamber, so the shift is a good many pixels rather than one: what is under test is
    // the formula, and a millimetre of anterior chamber on a five-centimetre quad is below the
    // resolution the frame can answer at.
    let base = EyeParams {
        iris_depth: 0.5,
        iris_radius: 0.18,
        limbus_width: 0.02,
        texture_pupil: 0.45,
        pupil_override: Some(0.45),
        caustic: 0.0,
        ..Default::default()
    };
    for centre_u in [0.5f32, 0.72, 0.28] {
        let eye = EyeParams {
            iris_centre: [centre_u, 0.5],
            ..base
        };
        let material = eye_material(&mut renderer, eye);
        let world = eye_world(&mut renderer, material);
        let frame = render(&mut renderer, &world);
        save(&frame, &format!("eye_parallax_{centre_u}.png"));
        let measured = pupil_centre(&frame, 14);
        let predicted = predicted_pupil_pixel(&eye, SIZE);
        // What it would be with no chamber behind the cornea: the shift has to be a shift.
        let flat = SIZE as f32 / 2.0 + (centre_u - 0.5) * QUAD_SIZE * quad_scale(SIZE);
        assert!(
            (measured - predicted).abs() <= 2.0,
            "iris at u = {centre_u}: the pupil is at {measured:.2} px, the refraction formula              puts it at {predicted:.2}, and a flat iris would be at {flat:.2}",
        );
    }
}

/// An eye reads back what was painted on it: a dark pupil, a coloured iris around it and the
/// white of the eye outside that, at whatever radius the pupil has been opened to.
///
/// Every other eye test here shades a material with no painting bound at all, so the iris is
/// white and everything the frame shows is the shader's own arithmetic. That left the one thing
/// an eye is mostly made of untested, and it was broken: the whole eyeball was handed to the
/// subsurface blur, which is measured in millimetres and ran across a pupil four millimetres
/// wide, so it filled the pupil in and mixed the white of the eye into the iris until what was
/// left was one pale disc. The quad here is a real eye's twelve millimetres for that reason: at
/// any other size the blur has nothing to reach across and the frame looks fine however the
/// profile is applied.
#[test]
fn an_eye_shows_the_pupil_the_iris_and_the_white_that_were_painted() {
    const SIZE_EYE: u32 = 256;
    /// Where the chart below puts the iris and the pupil it was painted with.
    const IRIS: f32 = 0.28;
    const PAINTED_PUPIL: f32 = 0.32;

    for tier in [Tier::Full, Tier::Downlevel] {
        let _guard = gpu_lock();
        let Some(mut renderer) = headless(tier, SIZE_EYE) else {
            continue;
        };
        let chart =
            renderer.upload_texture_with(&painted_eye(IRIS, PAINTED_PUPIL), TextureOptions::COLOR);
        // Narrow, as painted, and wide: a pupil that is not the painted one is a pupil the warp
        // has moved, and the pattern around it has to survive the move.
        for pupil in [0.26f32, PAINTED_PUPIL, 0.44] {
            let material = renderer.create_material(MaterialDesc {
                surface_kind: SurfaceKind::Eye,
                base_color: [1.0, 1.0, 1.0, 1.0],
                // The same painting in both slots, as a face material binds it: the base colour
                // is the white of the eye and the region slot is the iris.
                base_color_texture: Some(chart.into()),
                region_texture: Some(chart.into()),
                roughness: 0.22,
                metallic: 0.0,
                eye: EyeParams {
                    // A chamber behind the cornea, so the refraction is under test rather than
                    // switched off.
                    iris_depth: 0.14,
                    iris_radius: IRIS,
                    limbus_width: 0.022,
                    texture_pupil: PAINTED_PUPIL,
                    pupil_override: Some(pupil),
                    caustic: 0.15,
                    ..Default::default()
                },
                // What a scene gives every eye: the white of an eye scatters.
                subsurface: Some(DiffusionProfile::sclera()),
                ..Default::default()
            });
            let world = painted_eye_world(&mut renderer, material);
            let frame = render(&mut renderer, &world);
            save(&frame, &format!("eye_painted_{tier:?}_{pupil}.png"));

            // A point on the middle row, `distance` iris radii out from the centre.
            let at = |distance: f32| {
                let x = SIZE_EYE as f32 / 2.0 + distance * IRIS * eye_scale(SIZE_EYE);
                frame.pixel(x.round() as u32, SIZE_EYE / 2)
            };
            let green = |p: [u8; 4]| f64::from(p[1]);
            let centre = at(0.0);
            // Either side of the centre: the caustic brightens the half of the iris away from
            // the light, so both halves are measured rather than whichever one it fell on.
            let iris = [at(0.62), at(-0.62)];
            let white = [at(1.35), at(-1.35)];
            let iris_green = (green(iris[0]) + green(iris[1])) / 2.0;
            let white_green = (green(white[0]) + green(white[1])) / 2.0;

            let where_at = format!("{tier:?}, pupil {pupil}");
            assert!(
                green(centre) < iris_green * 0.40,
                "{where_at}: the pupil is a hole and is dark: {centre:?} against an iris at \
                 {iris_green:.1}",
            );
            // And the little it does show is the cornea reflecting the room, which this scene
            // makes neutral on purpose. Iris colour in the pupil is iris colour that leaked in
            // from around it, which is what the blur running across the cornea looked like.
            assert!(
                green(centre) < f64::from(centre[0]) * 1.2,
                "{where_at}: the pupil shows the room and not the iris around it: {centre:?}",
            );
            for sample in iris {
                let (r, g, b) = (
                    f64::from(sample[0]),
                    f64::from(sample[1]),
                    f64::from(sample[2]),
                );
                assert!(
                    g > r * 1.5 && g > b * 1.5,
                    "{where_at}: the iris is the colour it was painted rather than a wash: \
                     {sample:?}",
                );
            }
            assert!(
                white_green > iris_green * 1.4,
                "{where_at}: the white of the eye is lighter than the iris: {white_green:.1} \
                 against {iris_green:.1}",
            );
        }
    }
}

/// And the shift is a shift: an eye with no chamber behind its cornea has its iris painted on
/// the front of it and does not move at all, which is what the depth is measured against.
#[test]
fn an_iris_with_no_depth_behind_it_does_not_move_with_the_view() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let centre_u = 0.72;
    let eye = EyeParams {
        iris_depth: 0.0,
        iris_centre: [centre_u, 0.5],
        iris_radius: 0.18,
        limbus_width: 0.02,
        texture_pupil: 0.45,
        pupil_override: Some(0.45),
        caustic: 0.0,
        ..Default::default()
    };
    let material = eye_material(&mut renderer, eye);
    let world = eye_world(&mut renderer, material);
    let frame = render(&mut renderer, &world);
    let measured = pupil_centre(&frame, 14);
    let flat = SIZE as f32 / 2.0 + (centre_u - 0.5) * QUAD_SIZE * quad_scale(SIZE);
    // The same two pixels the shifted measurement is allowed: the centroid of a soft-edged disc
    // resolves to about that much, and the shift the test above measures is several times it.
    assert!(
        (measured - flat).abs() <= 2.0,
        "a flat iris is where the mesh puts it: {measured:.2} against {flat:.2}",
    );
}

/// Two lobes, not one. The film's tight highlight is the same in both, and what the second lobe
/// adds is the skirt around it: measured as how wide the highlight is where it has fallen to a
/// tenth of its peak.
#[test]
fn a_dual_lobe_highlight_has_a_broader_skirt_than_a_single_one() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    // A specular highlight at this roughness is far brighter than white, and a clipped peak has
    // no width to measure. Stopping down keeps the whole lobe inside the frame's range.
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(0.02),
        ..Default::default()
    });
    let skin = |lobe_mix: f32| MaterialDesc {
        surface_kind: SurfaceKind::Skin,
        base_color: [0.05, 0.05, 0.05, 1.0],
        roughness: 0.2,
        metallic: 0.0,
        skin: SkinParams {
            lobe_mix,
            lobe_ratio: 3.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // A dark sphere, so what the frame shows is the highlight and not the diffuse under it.
    let single = renderer.create_material(skin(0.0));
    let dual = renderer.create_material(skin(0.15));

    let width = |renderer: &mut Renderer, material| {
        let mut world = World::new();
        camera(&mut world, Vec3::new(0.0, 0.0, 0.12), Vec3::ZERO);
        // Head on, so the highlight is a disc in the middle of the sphere.
        key_light(&mut world, -Vec3::Z, 2.0, [0.0; 3]);
        let sphere = renderer.upload_mesh(&MeshData::sphere(0.04, 96, 48));
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: sphere,
                material,
            },
        ));
        let frame = render(renderer, &world);
        let row = SIZE / 2;
        let values: Vec<f64> = (0..SIZE)
            .map(|x| f64::from(frame.pixel(x, row)[1]))
            .collect();
        let peak = values.iter().copied().fold(0.0, f64::max);
        assert!(
            (20.0..250.0).contains(&peak),
            "the highlight is there to measure and is not clipped: {peak}",
        );
        (
            values.iter().filter(|v| **v >= peak * 0.1).count(),
            frame,
            peak,
        )
    };
    let (single_width, single_frame, single_peak) = width(&mut renderer, single);
    let (dual_width, dual_frame, dual_peak) = width(&mut renderer, dual);
    save(&single_frame, "skin_single_lobe.png");
    save(&dual_frame, "skin_dual_lobe.png");
    assert!(
        dual_width > single_width,
        "the second lobe widens the highlight: {dual_width} px against {single_width} at a tenth \
         of the peak (peaks {dual_peak} and {single_peak})",
    );
}

/// A wrinkle map is not a slider: it appears when the shape that drives it fires, and a shape
/// that drives a different map leaves it alone.
#[test]
fn a_wrinkle_appears_only_when_the_shape_that_drives_it_fires() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let wrinkles = renderer.upload_texture_with(&wrinkle_texture(), TextureOptions::DATA);
    let material = renderer.create_material(MaterialDesc {
        surface_kind: SurfaceKind::Skin,
        base_color: [0.7, 0.55, 0.48, 1.0],
        roughness: 0.4,
        metallic: 0.0,
        wrinkle_texture: Some(wrinkles.into()),
        skin: SkinParams {
            wrinkle_strength: 1.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let names = ["jawOpen".to_string(), "browFurrow".to_string()];
    assert!(renderer.set_material_wrinkles(
        material,
        &[WrinkleDrive {
            map: 0,
            morph: "browFurrow".into(),
            gain: 1.0,
        }],
        &names,
    ));
    assert_eq!(
        renderer.material_wrinkle_slots(material),
        Some([Some(1), None, None]),
        "the name was resolved to the model's own slot, once, rather than every frame",
    );

    let frame_with = |renderer: &mut Renderer, weights: Vec<f32>| {
        let quad = renderer.upload_mesh(&eye_quad(0.05));
        let mut world = World::new();
        camera(&mut world, Vec3::new(0.0, 0.0, 0.09), Vec3::ZERO);
        // From the side, so a normal that tilts along u changes how much light it takes.
        key_light(
            &mut world,
            Vec3::new(-1.0, 0.0, -0.6).normalize(),
            1.5,
            [0.02; 3],
        );
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: quad,
                material,
            },
            MorphWeights { weights },
        ));
        render(renderer, &world)
    };
    // The shape the map is driven by, and the one it is not.
    let flat = frame_with(&mut renderer, vec![0.0, 0.0]);
    let furrowed = frame_with(&mut renderer, vec![0.0, 1.0]);
    let jaw = frame_with(&mut renderer, vec![1.0, 0.0]);
    save(&flat, "skin_wrinkle_flat.png");
    save(&furrowed, "skin_wrinkle_furrowed.png");

    // Row 0's mask covers the left half of the map, which is the left half of the quad.
    let left = |image: &ImageData| {
        let row = SIZE / 2;
        (SIZE / 4..SIZE * 4 / 10)
            .map(|x| f64::from(image.pixel(x, row)[1]))
            .sum::<f64>()
    };
    let (flat_left, furrowed_left, jaw_left) = (left(&flat), left(&furrowed), left(&jaw));
    assert!(
        (furrowed_left - flat_left).abs() > flat_left * 0.02,
        "the brow shape creases the brow: {furrowed_left:.1} against {flat_left:.1}",
    );
    assert_eq!(
        jaw.rgba8, flat.rgba8,
        "and the jaw shape, which drives no map, changes nothing at all ({jaw_left:.1} against \
         {flat_left:.1})",
    );
}

/// The pupil follows the light there is, not the exposure the image is developed at, and it
/// does the same thing every run.
#[test]
fn the_pupil_shuts_in_a_bright_scene_and_repeats_across_runs() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let material = eye_material(
        &mut renderer,
        EyeParams {
            iris_depth: 0.0,
            iris_radius: 0.34,
            caustic: 0.0,
            ..Default::default()
        },
    );
    // A dark disc on a lit quad: how many pixels of the middle row are pupil is how open it is.
    let pupil_width = |renderer: &mut Renderer, ambient: f32| {
        let quad = renderer.upload_mesh(&eye_quad(QUAD_SIZE));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, QUAD_DISTANCE),
            Camera {
                fov_y_radians: QUAD_FOV.to_radians(),
                near: 0.01,
                far: 10.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        key_light(&mut world, -Vec3::Z, 0.0, [ambient; 3]);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: quad,
                material,
            },
        ));
        // A cut, then a second of it: the reset makes the first frame snap to the light rather
        // than adapt from whatever the last scene left behind, so every run starts in the same
        // place and the frames after it are a pure function of the step, which does not vary.
        renderer.set_pupil(None);
        let mut frame = render(renderer, &world);
        for _ in 0..60 {
            frame = render(renderer, &world);
        }
        let row = SIZE / 2;
        let values: Vec<f64> = (0..SIZE)
            .map(|x| f64::from(frame.pixel(x, row)[1]))
            .collect();
        let brightest = values.iter().copied().fold(0.0, f64::max);
        let count = values
            .iter()
            .enumerate()
            .filter(|(x, v)| {
                **v < brightest * 0.4
                    && values[x.saturating_sub(3)..(x + 4).min(values.len())]
                        .iter()
                        .any(|n| *n > brightest * 0.6)
            })
            .count();
        (count, frame)
    };
    let (dim, dim_frame) = pupil_width(&mut renderer, 0.01);
    let dim_pupil = renderer.pupil();
    let (bright, bright_frame) = pupil_width(&mut renderer, 40.0);
    let bright_pupil = renderer.pupil();
    save(&dim_frame, "eye_pupil_dim.png");
    save(&bright_frame, "eye_pupil_bright.png");
    assert!(
        bright_pupil < dim_pupil,
        "the pupil is more open in the dark: {dim_pupil} against {bright_pupil}",
    );
    assert!(
        bright < dim,
        "and the frame shows it: {bright} px of pupil in the light against {dim} in the dark",
    );

    // And again, from the same start: the same pupil and the same frame.
    let (_, again) = pupil_width(&mut renderer, 0.01);
    let (_, and_again) = pupil_width(&mut renderer, 0.01);
    assert_eq!(
        again.rgba8, and_again.rgba8,
        "two runs of the same adaptation give the same frame",
    );

    // The override is what a shot uses when the adaptation is not what the storyboard says.
    renderer.set_pupil(Some(0.2));
    let world = eye_world(&mut renderer, material);
    render(&mut renderer, &world);
    assert!(
        (renderer.pupil() - 0.2).abs() < 1e-6,
        "the override is the pupil: {}",
        renderer.pupil(),
    );
    renderer.set_pupil(None);
}

/// The two tiers are the same face. The Full one refracts and scatters across a neighbourhood
/// and the Downlevel one approximates and wraps, and the difference has to be small enough that
/// nobody would call it a different character.
#[test]
fn the_tiers_agree_on_a_face() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, 256) else {
        return;
    };
    if renderer.caps().tier != Tier::Full {
        eprintln!("skipping: this adapter has no Full tier to compare against");
        return;
    }
    let build = |renderer: &mut Renderer| {
        let skin = renderer.create_material(MaterialDesc {
            surface_kind: SurfaceKind::Skin,
            base_color: [0.78, 0.6, 0.52, 1.0],
            roughness: 0.42,
            metallic: 0.0,
            subsurface: Some(DiffusionProfile::skin()),
            skin: SkinParams {
                fuzz: 0.25,
                ..Default::default()
            },
            ..Default::default()
        });
        let eye = renderer.create_material(MaterialDesc {
            surface_kind: SurfaceKind::Eye,
            base_color: [0.9, 0.9, 0.88, 1.0],
            roughness: 0.1,
            metallic: 0.0,
            eye: EyeParams {
                iris_depth: 0.08,
                iris_radius: 0.3,
                pupil_override: Some(0.35),
                ..Default::default()
            },
            subsurface: Some(DiffusionProfile::sclera()),
            ..Default::default()
        });
        let head = renderer.upload_mesh(&MeshData::sphere(0.05, 64, 32));
        let eyeball = renderer.upload_mesh(&MeshData::sphere(0.014, 48, 24));
        let mut world = World::new();
        camera(&mut world, Vec3::new(0.0, 0.0, 0.2), Vec3::ZERO);
        key_light(
            &mut world,
            Vec3::new(-1.0, -0.4, -0.7).normalize(),
            1.4,
            [0.05, 0.055, 0.07],
        );
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: head,
                material: skin,
            },
        ));
        world.spawn_bundle((
            Transform::from_xyz(0.018, 0.012, 0.042),
            MeshRenderer {
                mesh: eyeball,
                material: eye,
            },
        ));
        world
    };
    let world = build(&mut renderer);
    let full = render(&mut renderer, &world);
    renderer.set_tier(Tier::Downlevel).unwrap();
    let world = build(&mut renderer);
    let downlevel = render(&mut renderer, &world);
    save(&full, "face_full.png");
    save(&downlevel, "face_downlevel.png");
    let similarity = ssim(&full, &downlevel);
    assert!(similarity >= 0.98, "the tiers agree: SSIM {similarity:.4}");
    renderer.set_tier(Tier::Full).unwrap();
}

/// Teeth do not glow inside a closed mouth. The back of the arch is darker than the front by
/// the gradient the material gives it, on both tiers.
#[test]
fn teeth_darken_towards_the_back_of_the_mouth() {
    for tier in [Tier::Full, Tier::Downlevel] {
        let _guard = gpu_lock();
        let Some(mut renderer) = headless(tier, SIZE) else {
            continue;
        };
        let material = renderer.create_material(MaterialDesc {
            surface_kind: SurfaceKind::Teeth,
            base_color: [0.95, 0.93, 0.88, 1.0],
            roughness: 0.25,
            metallic: 0.0,
            subsurface: Some(DiffusionProfile::teeth()),
            teeth: TeethParams {
                back_darkening: 0.9,
                gradient: [0.42, 0.6],
            },
            ..Default::default()
        });
        let quad = renderer.upload_mesh(&eye_quad(QUAD_SIZE));
        let mut world = World::new();
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, QUAD_DISTANCE),
            Camera {
                fov_y_radians: QUAD_FOV.to_radians(),
                near: 0.01,
                far: 10.0,
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ..Default::default()
            },
        ));
        key_light(&mut world, -Vec3::Z, 0.0, [1.0; 3]);
        world.spawn_bundle((
            Transform::default(),
            MeshRenderer {
                mesh: quad,
                material,
            },
        ));
        let frame = render(&mut renderer, &world);
        save(&frame, &format!("teeth_{tier:?}.png"));
        // v runs downward over the quad, so the back of the mouth is the bottom of the image.
        let column = SIZE / 2;
        let brightness = |y: u32| f64::from(frame.pixel(column, y)[1]);
        let (front, back) = (brightness(SIZE * 3 / 10), brightness(SIZE * 7 / 10));
        assert!(
            back < front * 0.5,
            "{tier:?}: the back of the mouth is darker than the front: {back:.1} against \
             {front:.1}",
        );
    }
}

/// Nothing here changes a scene that has none of it. The renderer's byte-exactness rests on
/// that, and it is cheap enough to assert directly.
#[test]
fn a_scene_with_no_faces_in_it_is_the_frame_it_always_was() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    let plain = renderer.create_material(MaterialDesc {
        base_color: [0.8, 0.7, 0.6, 1.0],
        roughness: 0.5,
        ..Default::default()
    });
    let world = sphere_world(&mut renderer, plain);
    let once = render(&mut renderer, &world);
    let twice = render(&mut renderer, &world);
    assert_eq!(once.rgba8, twice.rgba8);
    assert!(
        renderer.diffusion_profiles().is_empty(),
        "and a material that is not a face takes no profile",
    );
}

// ----- the layers under a lamp and a panel --------------------------------------------------

/// How wide the highlight is where it has fallen to `share` of its peak, on the row through the
/// middle of the sphere, and the peak itself.
///
/// The same measurement the directional version of this makes, at a share of the peak rather
/// than at a fixed value so a dimmer light and a brighter one stay comparable. A fiftieth rather
/// than a tenth: a point source's lobe at this roughness is a dozen pixels wide at a tenth, and
/// a dozen pixels has no room in it to be wider.
fn skirt(image: &ImageData, share: f64) -> (usize, f64) {
    let row = SIZE / 2;
    let values: Vec<f64> = (0..SIZE)
        .map(|x| f64::from(image.pixel(x, row)[1]))
        .collect();
    let peak = values.iter().copied().fold(0.0, f64::max);
    (values.iter().filter(|v| **v >= peak * share).count(), peak)
}

/// A dark skin sphere with one lobe or two, lit by whatever `light` puts in the world.
///
/// Dark, so what the frame shows is the highlight rather than the diffuse under it, and head on,
/// so the highlight is a disc in the middle of the sphere and a row through it crosses the whole
/// of the skirt.
fn skin_skirt_under(
    renderer: &mut Renderer,
    lobe_mix: f32,
    share: f64,
    light: &dyn Fn(&mut World),
) -> (usize, f64, ImageData) {
    let material = renderer.create_material(MaterialDesc {
        surface_kind: SurfaceKind::Skin,
        // Almost black, so what the row crosses is the highlight and not the diffuse under it:
        // a shape of light spreads its diffuse over the whole facing hemisphere, and at a
        // portrait's albedo that floor would sit above a tenth of the peak on its own.
        base_color: [0.005, 0.005, 0.005, 1.0],
        roughness: 0.2,
        metallic: 0.0,
        skin: SkinParams {
            lobe_mix,
            lobe_ratio: 3.0,
            ..Default::default()
        },
        ..Default::default()
    });
    let mut world = World::new();
    camera(&mut world, Vec3::new(0.0, 0.0, 0.12), Vec3::ZERO);
    // A sun that shines nothing, which is how the frame's ambient is turned off: without it the
    // hemisphere term lights the sphere and the skirt being measured is not the lamp's.
    key_light(&mut world, -Vec3::Z, 0.0, [0.0; 3]);
    light(&mut world);
    let sphere = renderer.upload_mesh(&MeshData::sphere(0.04, 96, 48));
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: sphere,
            material,
        },
    ));
    let frame = render(renderer, &world);
    let (width, peak) = skirt(&frame, share);
    (width, peak, frame)
}

/// The second lobe under a lamp, not only under the sun.
///
/// `local_light_contribution` took the unlayered signature, so a point light shaded skin with a
/// single GGX lobe and no fuzz however much the material asked for two. A portrait is lit by
/// lamps and panels rather than by a directional light, so that was most scenes.
#[test]
fn a_dual_lobe_highlight_has_a_broader_skirt_under_a_point_light() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(0.02),
        ..Default::default()
    });
    // A bare bulb head on, twelve centimetres out, at the lumens that put roughly the same light
    // on the sphere as the directional version's two kilolux.
    let lamp = |world: &mut World| {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 0.12),
            PointLight {
                color: [1.0; 3],
                intensity: 360.0,
                range: 4.0,
                shadows: false,
                radius: 0.0,
                ..Default::default()
            },
        ));
    };
    // A fiftieth of the peak: a point source's lobe at this roughness is a dozen pixels wide at
    // a tenth, and a dozen pixels has no room in it to be wider.
    let (single_width, single_peak, single_frame) =
        skin_skirt_under(&mut renderer, 0.0, 0.02, &lamp);
    let (dual_width, dual_peak, dual_frame) = skin_skirt_under(&mut renderer, 0.15, 0.02, &lamp);
    save(&single_frame, "skin_single_lobe_point.png");
    save(&dual_frame, "skin_dual_lobe_point.png");
    for peak in [single_peak, dual_peak] {
        assert!(
            (10.0..250.0).contains(&peak),
            "the highlight is there to measure and is not clipped: {peak}",
        );
    }
    assert!(
        dual_width > single_width,
        "the second lobe widens a lamp's highlight too: {dual_width} px against {single_width} \
         at a tenth of the peak (peaks {dual_peak} and {single_peak})",
    );
}

/// And under a panel, which is what the portrait is lit by.
#[test]
fn a_dual_lobe_highlight_has_a_broader_skirt_under_a_rect_light() {
    let _guard = gpu_lock();
    let Some(mut renderer) = headless(Tier::Full, SIZE) else {
        return;
    };
    renderer.set_post_settings(PostSettings {
        bloom_intensity: 0.0,
        tonemapping: false,
        exposure: Exposure::Manual(0.02),
        ..Default::default()
    });
    let panel = |world: &mut World| {
        world.spawn_bundle((
            Transform::from_xyz(0.0, 0.0, 0.5).looking_to(Vec3::NEG_Z, Vec3::Y),
            RectLight {
                color: [1.0; 3],
                intensity: 20000.0,
                size: [0.05, 0.05],
                range: 4.0,
                two_sided: false,
                ..Default::default()
            },
        ));
    };
    // A tenth here rather than a fiftieth: a panel's lobe is already widened by the panel's own
    // size, so at a fiftieth of the peak it covers the whole sphere and there is nothing to
    // measure either side of.
    let (single_width, single_peak, single_frame) =
        skin_skirt_under(&mut renderer, 0.0, 0.1, &panel);
    let (dual_width, dual_peak, dual_frame) = skin_skirt_under(&mut renderer, 0.15, 0.1, &panel);
    save(&single_frame, "skin_single_lobe_rect.png");
    save(&dual_frame, "skin_dual_lobe_rect.png");
    for peak in [single_peak, dual_peak] {
        assert!(
            (10.0..250.0).contains(&peak),
            "the highlight is there to measure and is not clipped: {peak}",
        );
    }
    assert!(
        dual_width > single_width,
        "the second lobe widens a panel's highlight too: {dual_width} px against {single_width} \
         at a tenth of the peak (peaks {dual_peak} and {single_peak})",
    );
}
