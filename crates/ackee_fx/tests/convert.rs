//! 76a: every effect in the repository converts to a module stack that lowers back to the same
//! description, simulates to the same particles bit for bit, and renders byte-identically on
//! both tiers.
//!
//! The effects are every `*.particles.ron` under `samples/` and every `particles: Some(...)`
//! written into a scene or prefab there (the Blaster's explosions, Breachline's sparks and
//! bursts, the demo's sparkle, the night market's stalls), and the render tests' own fixtures.
//! Fogbound's effects live in its own repository and are converted there (see the roadmap).
//!
//! The GPU half skips (passes with a message) when no adapter is available, unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::path::{Path, PathBuf};

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_fx::{EffectDesc, Tier, effect_from_particles, lower};
use ackee_render::{Camera, ParticleEmitter, PostSettings, RenderError, Renderer};
use ackee_scene::Transform;
use ackee_scene::format::{CurveDesc, GradientDesc, ParticlesDesc};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn ron_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            ron_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "ron") {
            out.push(path);
        }
    }
}

/// The text of every `particles: Some(( ... ))` in `text`: from the inner `(` to its match.
fn embedded(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("particles: Some(") {
        let start = at + "particles: Some(".len();
        let bytes = rest.as_bytes();
        let mut depth = 0;
        let mut end = start;
        for (i, &b) in bytes.iter().enumerate().skip(start) {
            match b {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        out.push(&rest[start..end]);
        rest = &rest[end..];
    }
    out
}

/// Every effect the samples hold, by where it was found.
fn sample_effects() -> Vec<(String, ParticlesDesc)> {
    let mut files = Vec::new();
    ron_files(&repo().join("samples"), &mut files);
    let mut out = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let name = path
            .strip_prefix(repo())
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");
        if name.ends_with(".fx.ron") {
            continue;
        }
        if name.ends_with(".particles.ron") {
            let desc: ParticlesDesc =
                ron::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
            out.push((name, desc));
            continue;
        }
        for (i, inner) in embedded(&text).into_iter().enumerate() {
            let desc: ParticlesDesc =
                ron::from_str(inner).unwrap_or_else(|e| panic!("{name} #{i}: {e}\n{inner}"));
            out.push((format!("{name} #{i}"), desc));
        }
    }
    out
}

/// The render tests' fixtures: the fields Phase 41 added, each in use.
fn fixtures() -> Vec<(String, ParticlesDesc)> {
    let fountain = ParticlesDesc {
        rate: 300.0,
        burst: 200,
        max_particles: 2000,
        lifetime: [1.5, 2.5],
        speed: [2.0, 4.0],
        spread_degrees: 35.0,
        gravity: [0.0, -4.0, 0.0],
        drag: 0.8,
        size: [0.12, 0.04],
        color_start: [1.0, 0.8, 0.3, 1.0],
        color_end: [0.8, 0.2, 0.1, 0.0],
        additive: false,
        ..Default::default()
    };
    let curved = ParticlesDesc {
        size_curve: Some(CurveDesc::new(&[(0.0, 0.05), (0.3, 0.3), (1.0, 0.1)])),
        color_gradient: Some(GradientDesc::new(&[
            (0.0, [1.0, 1.0, 0.6, 1.0]),
            (0.4, [1.0, 0.4, 0.1, 1.0]),
            (1.0, [0.3, 0.3, 0.3, 1.0]),
        ])),
        alpha_curve: Some(CurveDesc::new(&[(0.0, 0.0), (0.1, 1.0), (1.0, 0.0)])),
        speed_curve: Some(CurveDesc::new(&[(0.0, 1.5), (1.0, 0.2)])),
        drag_curve: Some(CurveDesc::new(&[(0.0, 0.5), (1.0, 2.0)])),
        rotation: [0.0, 180.0],
        rotation_curve: Some(CurveDesc::new(&[(0.0, 0.0), (1.0, 270.0)])),
        ..fountain.clone()
    };
    let streaks = ParticlesDesc {
        stretch: 0.08,
        lit: true,
        wind: 0.5,
        soft: 0.2,
        ..fountain.clone()
    };
    vec![
        ("fixture fountain".into(), fountain),
        ("fixture curved".into(), curved),
        ("fixture streaks".into(), streaks),
    ]
}

fn all_effects() -> Vec<(String, ParticlesDesc)> {
    let mut all = sample_effects();
    all.extend(fixtures());
    all
}

/// The emitter as the engine runs one: the same seed, 1/60 s steps, emitting from the start
/// (a `StartStopped` effect is started by gameplay, and so it is here).
fn simulate(desc: &ParticlesDesc, seconds: f32) -> ParticleEmitter {
    let mut emitter = ParticleEmitter::new(desc.clone(), None, 0x5eed);
    emitter.emitting = true;
    if emitter.desc.burst == 0 && emitter.desc.rate == 0.0 {
        emitter.burst(emitter.desc.max_particles.min(64));
    }
    let at = Transform::from_xyz(0.0, 0.5, 0.0);
    for _ in 0..(seconds * 60.0).round() as u32 {
        emitter.update(1.0 / 60.0, &at);
    }
    emitter
}

#[test]
fn the_repositorys_effects_are_all_found() {
    let found = sample_effects();
    let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
    // The one sub-emitter file, the scenes' and the prefabs' emitters.
    assert!(
        names
            .iter()
            .any(|n| n.ends_with("explosion_smoke.particles.ron")),
        "{names:?}"
    );
    assert!(found.len() >= 23, "{} effects: {names:?}", found.len());
}

#[test]
fn every_effect_converts_to_a_stack_and_lowers_back_bit_for_bit() {
    for (name, desc) in all_effects() {
        let effect = effect_from_particles("converted", &desc);
        assert!(
            effect.problems().is_empty(),
            "{name}: {:?}",
            effect.problems()
        );
        for tier in [Tier::Full, Tier::Downlevel] {
            let lowered = lower(&effect.emitters[0], tier);
            assert_eq!(lowered.particles, desc, "{name} on {tier:?}");
            assert!(lowered.cpu.is_empty() && lowered.gpu.is_empty());
        }
        // Through its file and back.
        let text = effect.to_ron();
        let read = EffectDesc::parse(&text).unwrap_or_else(|e| panic!("{name}: {e}\n{text}"));
        assert_eq!(read, effect, "{name}");
        assert_eq!(
            lower(&read.emitters[0], Tier::Full).particles,
            desc,
            "{name}"
        );
    }
}

#[test]
fn every_converted_effect_simulates_bit_for_bit() {
    for (name, desc) in all_effects() {
        let converted = lower(
            &effect_from_particles("converted", &desc).emitters[0],
            Tier::Full,
        );
        let a = simulate(&desc, 1.5);
        let b = simulate(&converted.particles, 1.5);
        assert_eq!(a.particles, b.particles, "{name}");
        let ia: Vec<_> = a.instances().collect();
        let ib: Vec<_> = b.instances().collect();
        assert_eq!(ia, ib, "{name}");
    }
}

#[test]
fn a_particles_file_loads_as_the_effect_it_converts_to() {
    let path = repo().join("samples/blaster_assets/prefabs/explosion_smoke.particles.ron");
    let effect = EffectDesc::load(&path).unwrap();
    assert_eq!(effect.emitters[0].name, "explosion_smoke");
    let desc: ParticlesDesc = ron::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(lower(&effect.emitters[0], Tier::Full).particles, desc);
}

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

fn world_with(emitter: ParticleEmitter) -> World {
    let mut world = World::new();
    world.spawn_bundle((
        Transform::from_xyz(0.0, 1.0, 5.0).looking_at(Vec3::new(0.0, 0.8, 0.0), Vec3::Y),
        Camera {
            clear_color: [0.02, 0.02, 0.03, 1.0],
            ..Default::default()
        },
    ));
    world.spawn_bundle((Transform::default(), emitter));
    world
}

#[test]
fn every_converted_effect_renders_byte_identically_on_both_tiers() {
    let Some(mut renderer) = headless_renderer(128, 96) else {
        return;
    };
    let tiers: Vec<ackee_render::Tier> = if renderer.caps().tier == ackee_render::Tier::Full {
        vec![ackee_render::Tier::Full, ackee_render::Tier::Downlevel]
    } else {
        vec![ackee_render::Tier::Downlevel]
    };
    let mut drawn = 0;
    for tier in tiers {
        renderer.set_tier(tier).unwrap();
        renderer.set_post_settings(PostSettings {
            bloom_intensity: 0.0,
            ..Default::default()
        });
        for (name, desc) in all_effects() {
            // Textures and meshes are what the engine loads for an emitter, the same for
            // both; the comparison is of the stack, so both draw the built-in dot.
            let mut desc = desc;
            desc.texture = None;
            desc.mesh = None;
            let converted = lower(
                &effect_from_particles("converted", &desc).emitters[0],
                Tier::Full,
            );
            let mut images = Vec::new();
            for d in [&desc, &converted.particles] {
                let world = world_with(simulate(d, 0.6));
                renderer.render_world(&world).unwrap();
                images.push(renderer.read_pixels().unwrap());
            }
            assert!(
                images[0].rgba8 == images[1].rgba8,
                "{name} renders differently once converted on {tier:?}"
            );
            if images[0]
                .rgba8
                .chunks(4)
                .any(|p| p[0] > 12 || p[1] > 12 || p[2] > 12)
            {
                drawn += 1;
            }
        }
    }
    assert!(drawn > 10, "only {drawn} effects drew anything");
}
