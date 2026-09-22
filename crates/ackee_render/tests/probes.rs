//! Baked light probe volumes: surfaces inside the volume take their indirect light from the
//! probes, and shading falls back outside it.
//!
//! Skips (passes with a message) when no GPU adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use ackee_asset::probes::{Probe, ProbeVolumeData, SH_L0};
use ackee_asset::{ImageData, MeshData};
use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_render::{
    Camera, DirectionalLight, MaterialDesc, MeshRenderer, RenderError, Renderer, Tier,
};
use ackee_scene::Transform;

fn headless_renderer(width: u32, height: u32) -> Option<Renderer> {
    match pollster::block_on(Renderer::headless(width, height)) {
        Ok(renderer) => Some(renderer),
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            None
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    }
}

/// A probe giving constant irradiance / π of `rgb`.
fn constant(rgb: [f32; 3], validity: f32) -> Probe {
    Probe {
        sh: [rgb.map(|c| c / SH_L0), [0.0; 3], [0.0; 3], [0.0; 3]],
        distance: 10.0,
        validity,
    }
}

/// Probes 2 m apart from (-4, -1, -4) to (4, 3, 4), filled by position.
fn volume(probe: impl Fn(Vec3) -> Probe) -> ProbeVolumeData {
    let mut volume = ProbeVolumeData {
        min: [-4.0, -1.0, -4.0],
        max: [4.0, 3.0, 4.0],
        counts: [5, 3, 5],
        probes: Vec::new(),
    };
    volume.probes = (0..75)
        .map(|i| probe(volume.position(volume.cell(i))))
        .collect();
    volume
}

/// A grey floor seen from 10 m above, with no direct or ambient light, and whatever the
/// environment adds.
fn floor(renderer: &mut Renderer) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 10.0, 0.001).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::NEG_Y, Vec3::Z),
        DirectionalLight {
            intensity: 0.0,
            ambient: [0.0; 3],
            shadows: false,
            ..Default::default()
        },
    ));
    let mesh = renderer.upload_mesh(&MeshData::plane(40.0, 1.0));
    let material = renderer.create_material(MaterialDesc {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        ..Default::default()
    });
    world.spawn_bundle((Transform::default(), MeshRenderer { mesh, material }));
    world
}

fn render(renderer: &mut Renderer, world: &World) -> ImageData {
    renderer.render_world(world).unwrap();
    renderer.read_pixels().unwrap()
}

/// The pixel where the floor point (x, 0, z) lands, for the camera of [`floor`] (60° field of
/// view, 128 × 128).
fn floor_pixel(image: &ImageData, x: f32, z: f32) -> [u8; 4] {
    let half = 10.0 * (30f32).to_radians().tan();
    let px = ((x / half * 0.5 + 0.5) * 128.0) as u32;
    let py = ((z / half * 0.5 + 0.5) * 128.0) as u32;
    image.pixel(px.min(127), py.min(127))
}

#[test]
fn probes_light_surfaces_inside_their_volume() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let world = floor(&mut renderer);
    let dark = render(&mut renderer, &world);
    assert_eq!(floor_pixel(&dark, 0.0, 0.0)[..3], [0, 0, 0]);

    renderer.set_light_probes(Some(&volume(|_| constant([1.0, 0.2, 0.1], 1.0))));
    assert!(renderer.has_light_probes());
    let lit = render(&mut renderer, &world);
    let [r, g, b, _] = floor_pixel(&lit, 0.0, 0.0);
    assert!(
        r > 120 && r > g + 40 && g > b,
        "the probes' orange light: {r} {g} {b}"
    );
    let [r, ..] = floor_pixel(&lit, 3.5, -3.5);
    assert!(r > 120, "near the volume's edge: {r}");
    assert_eq!(
        floor_pixel(&lit, 5.5, 0.0)[..3],
        [0, 0, 0],
        "more than half a cell outside the volume, the (black) hemisphere light"
    );
}

#[test]
fn probes_inside_geometry_are_ignored() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let world = floor(&mut renderer);
    // Probes at x < 0 are invalid and green; the rest are red.
    renderer.set_light_probes(Some(&volume(|p| {
        if p.x < -0.5 {
            constant([0.0, 1.0, 0.0], 0.0)
        } else {
            constant([1.0, 0.0, 0.0], 1.0)
        }
    })));
    let image = render(&mut renderer, &world);
    let [r, g, _, _] = floor_pixel(&image, -1.0, 1.0);
    assert!(
        r > 100 && g < 10,
        "between invalid and valid probes, only valid ones count: {r} {g}"
    );
    assert_eq!(
        floor_pixel(&image, -3.0, 1.0)[..3],
        [0, 0, 0],
        "among invalid probes only, the fallback (black) light"
    );
    assert!(floor_pixel(&image, 3.0, 1.0)[0] > 100);
}

#[test]
fn probe_shading_agrees_across_tiers_and_goes_away() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let world = floor(&mut renderer);
    let before = render(&mut renderer, &world);
    let gradient = volume(|p| constant([0.2 + 0.1 * p.x.abs(), 0.5, 0.1 * (p.z + 4.0)], 1.0));
    renderer.set_light_probes(Some(&gradient));
    let full = render(&mut renderer, &world);
    if renderer.caps().tier == Tier::Full {
        renderer.set_tier(Tier::Downlevel).unwrap();
        let downlevel = render(&mut renderer, &world);
        let differing = full
            .rgba8
            .iter()
            .zip(&downlevel.rgba8)
            .filter(|(a, b)| a.abs_diff(**b) > 2)
            .count();
        assert_eq!(differing, 0, "Full and Downlevel frames differ");
    }
    renderer.set_light_probes(None);
    assert!(!renderer.has_light_probes());
    assert_eq!(render(&mut renderer, &world).rgba8, before.rgba8);
}

/// Two keyframes of a volume, mixed: zero is the first one exactly, one is the second, and a
/// half is between them.
///
/// The "exactly" is the part that matters and is what `set_light_probes_blend(a, b, 0)` has to
/// keep: a scene whose baked light follows the clock crosses a keyframe every few minutes, and
/// a frame at the start of a segment must be the frame `set_light_probes(a)` would have drawn
/// rather than one that is nearly it. `a + (b - a) * 0` is `a` for every finite `a`, and this
/// is where that is checked rather than assumed.
#[test]
fn a_blend_of_two_keyframes_starts_at_one_and_ends_at_the_other() {
    let Some(mut renderer) = headless_renderer(128, 128) else {
        return;
    };
    let world = floor(&mut renderer);
    // Morning off the west wall and evening off the east one, which is what a day of baked
    // light actually looks like; here they are simply red and blue.
    let morning = volume(|_| constant([0.9, 0.1, 0.1], 1.0));
    let evening = volume(|_| constant([0.1, 0.1, 0.9], 1.0));

    renderer.set_light_probes(Some(&morning));
    let dawn = render(&mut renderer, &world);
    renderer.set_light_probes(Some(&evening));
    let dusk = render(&mut renderer, &world);
    assert_ne!(dawn.rgba8, dusk.rgba8, "the two keyframes differ");

    renderer.set_light_probes_blend(&morning, &evening, 0.0);
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        dawn.rgba8,
        "a weight of zero is the first keyframe, byte for byte",
    );
    renderer.set_light_probes_blend(&morning, &evening, 1.0);
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        dusk.rgba8,
        "a weight of one is the second keyframe, byte for byte",
    );

    renderer.set_light_probes_blend(&morning, &evening, 0.5);
    let noon = render(&mut renderer, &world);
    let [r, _, b, _] = floor_pixel(&noon, 0.0, 0.0);
    let [dawn_r, _, dawn_b, _] = floor_pixel(&dawn, 0.0, 0.0);
    let [dusk_r, _, dusk_b, _] = floor_pixel(&dusk, 0.0, 0.0);
    assert!(
        r < dawn_r && r > dusk_r && b > dawn_b && b < dusk_b,
        "halfway should lie between the two: red {dawn_r} -> {r} -> {dusk_r}, \
         blue {dawn_b} -> {b} -> {dusk_b}",
    );

    // A weight rising through the segment moves the light monotonically towards the second.
    let mut previous = 0u8;
    for step in 0..=8 {
        renderer.set_light_probes_blend(&morning, &evening, step as f32 / 8.0);
        let blue = floor_pixel(&render(&mut renderer, &world), 0.0, 0.0)[2];
        assert!(
            blue >= previous,
            "the blend should walk one way down the day: {previous} then {blue} at step {step}",
        );
        previous = blue;
    }

    // And two volumes of different shapes cannot be mixed probe by probe, so the first stands.
    let mut smaller = morning.clone();
    smaller.counts = [3, 3, 5];
    smaller.probes.truncate(45);
    renderer.set_light_probes_blend(&morning, &smaller, 1.0);
    assert_eq!(
        render(&mut renderer, &world).rgba8,
        dawn.rgba8,
        "a keyframe of another shape is ignored rather than half-applied",
    );
}
