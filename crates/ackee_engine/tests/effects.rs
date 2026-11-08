//! Effects in a headless run (Phase 76): an entity's `effect` builds its emitters, a converted
//! emitter runs bit for bit as its `particles` did, a CPU module moves particles the same way
//! every run, the flames give particle lights, and a data channel holds a thousand impacts a
//! second inside its budget.

use std::path::{Path, PathBuf};

use ackee_engine::effects::{CpuModules, EffectEmitter};
use ackee_engine::fx::channels::ChannelEvent;
use ackee_engine::game::{GameAssets, GamePlugin, particle_states};
use ackee_engine::{App, Simulation};
use ackee_render::ParticleEmitter;
use ackee_render::particles::ParticleLights;
use ackee_scene::Name;

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/fire_smoke_assets")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

fn start(name: &str, scene: &str, files: &[(&str, &str)]) -> Simulation {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/effects")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    copy_dir(&samples().join("effects"), &dir.join("effects"));
    copy_dir(&samples().join("modules"), &dir.join("modules"));
    std::fs::write(dir.join("level.ron"), scene).unwrap();
    for (file, text) in files {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let mut app = App::new();
    app.add_plugin(GamePlugin {
        assets: GameAssets {
            root: dir.clone(),
            scene: dir.join("level.ron"),
            save_dir: dir.join("saves"),
        },
        input_map: None,
        audio_output: false,
        hot_reload: false,
        physics_layers: Default::default(),
        net: Default::default(),
    });
    app.into_simulation().expect("the scene starts")
}

const FIRE: &str = r#"(environment: (seed: 76), entities: [
    (name: Some("Camera"), transform: (translation: (0.0, 1.6, 4.6)), camera: Some(())),
    (name: Some("Fire"), transform: (translation: (0.0, 0.1, 0.0)), effect: Some("effects/fire.fx.ron")),
])"#;

fn emitter<'a>(sim: &'a Simulation, name: &str) -> &'a ParticleEmitter {
    let world = sim.world();
    world
        .query_ref::<(&Name, &ParticleEmitter)>()
        .find(|(n, _)| n.0 == name)
        .map(|(_, e)| e)
        .unwrap_or_else(|| panic!("no emitter `{name}`"))
}

#[test]
fn an_effect_builds_its_emitters_modules_and_lights() {
    let mut sim = start("build", FIRE, &[]);
    for _ in 0..60 {
        sim.step().unwrap();
    }
    let world = sim.world();
    let names: Vec<String> = world
        .query_ref::<(&Name, &EffectEmitter)>()
        .map(|(n, _)| n.0.clone())
        .collect();
    assert_eq!(names.len(), 3, "{names:?}");
    for name in ["Fire", "Fire/smoke", "Fire/embers"] {
        assert!(names.iter().any(|n| n == name), "{names:?}");
        assert!(!emitter(&sim, name).particles.is_empty(), "{name} emits");
    }
    // The smoke's CPU module runs, so its particles are stepped.
    let smoke = emitter(&sim, "Fire/smoke");
    assert!(smoke.scripted);
    assert!(smoke.particles.iter().all(|p| p.stepped.is_some()));
    let modules = world.query_ref::<&CpuModules>().count();
    assert_eq!(modules, 1);
    assert!(
        world
            .query_ref::<&CpuModules>()
            .all(|m| m.stack.error.is_none())
    );
    // The flames light; the embers' GPU module compiled.
    assert_eq!(world.query_ref::<&ParticleLights>().count(), 1);
    let embers = world
        .query_ref::<&EffectEmitter>()
        .find(|e| e.emitter == "embers")
        .unwrap();
    assert!(embers.gpu_instructions > 0);
}

#[test]
fn an_effect_with_a_cpu_module_runs_the_same_every_time() {
    let run = |name| {
        let mut sim = start(name, FIRE, &[]);
        for _ in 0..90 {
            sim.step().unwrap();
        }
        particle_states(sim.world())
    };
    let first = run("first");
    assert_eq!(first.len(), 3, "{first:?}");
    assert_eq!(first, run("second"));
}

/// An emitter written as `particles` and the same emitter converted to an effect file give the
/// report the same count and hash.
#[test]
fn a_converted_emitter_reports_what_its_particles_did() {
    let desc = "(rate: 40.0, burst: 10, max_particles: 120, lifetime: (0.5, 1.5), \
                speed: (1.0, 3.0), spread_degrees: 40.0, gravity: (0.0, -4.0, 0.0), drag: 0.5, \
                size_curve: Some((keys: [(t: 0.0, value: 0.1), (t: 1.0, value: 0.4)])), \
                speed_curve: Some((keys: [(t: 0.0, value: 1.0), (t: 1.0, value: 0.3)])))";
    let fields = format!(
        "(environment: (seed: 9), entities: [(name: Some(\"Fx\"), particles: Some({desc}))])"
    );
    let named = "(environment: (seed: 9), entities: [(name: Some(\"Fx\"), \
                 effect: Some(\"burst.particles.ron\"))])";
    let run = |name, scene: &str| {
        let mut sim = start(name, scene, &[("burst.particles.ron", desc)]);
        for _ in 0..75 {
            sim.step().unwrap();
        }
        particle_states(sim.world())
    };
    let a = run("as_fields", &fields);
    let b = run("as_effect", named);
    assert_eq!(a.len(), 1);
    assert_eq!(a, b);
}

const IMPACTS: &str = r#"(
    emitters: [(name: "impacts", spawn: [Rate(0.0), Capacity(4096), Lifetime((0.4, 0.8)),
        Speed((1.0, 2.0)), Cone(direction: (0.0, 1.0, 0.0), spread: 50.0)],
        update: [Gravity((0.0, -9.8, 0.0))], render: [Size((0.05, 0.01))])],
    channel: Some((name: "impacts", particles_per_event: 4, events_per_second: 200.0,
        max_particles: 400, cull_distance: 40.0)),
)"#;

#[test]
fn a_data_channel_keeps_a_thousand_impacts_a_second_inside_its_budget() {
    let scene = r#"(entities: [
        (name: Some("Camera"), transform: (translation: (0.0, 2.0, 0.0)), camera: Some(())),
        (name: Some("Impacts"), effect: Some("impacts.fx.ron")),
    ])"#;
    let mut sim = start("channel", scene, &[("impacts.fx.ron", IMPACTS)]);
    let mut written = 0u32;
    let mut worst = 0;
    for frame in 0..300u32 {
        let due = (frame + 1) * 1000 / 60 - frame * 1000 / 60;
        for _ in 0..due {
            let r = ackee_engine::fx::cpu::random(written);
            let s = ackee_engine::fx::cpu::random(written + 7_919);
            let ok = ackee_engine::effects::write_channel(
                sim.world_mut(),
                "impacts",
                ChannelEvent {
                    position: [r * 100.0 - 50.0, 0.0, s * 100.0 - 50.0],
                    normal: [0.0, 1.0, 0.0],
                    strength: 1.0,
                },
            );
            assert!(ok);
            written += 1;
        }
        sim.step().unwrap();
        worst = worst.max(emitter(&sim, "Impacts").particles.len());
    }
    assert!(worst > 0 && worst <= 400, "{worst} live");
    let pools = sim
        .world()
        .resource::<ackee_engine::effects::DataChannelPools>()
        .unwrap();
    let stats = pools.channels[0].1.stats;
    println!("impacts: {stats:?}, at most {worst} live");
    assert_eq!(stats.written, u64::from(written));
    // Five seconds at 200 events a second, with the first second's bucket full.
    assert!(stats.taken <= 1200, "{stats:?}");
    assert!(stats.culled > 0);
    assert!(!ackee_engine::effects::write_channel(
        sim.world_mut(),
        "footsteps",
        ChannelEvent {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            strength: 1.0
        }
    ));
}

/// ABI 1.51 (76d, 76f): the scripts' bridge writes to a channel an effect declares (and not to
/// one none does), and reads the channel's counts back, before and after the frame drains it.
#[test]
fn the_script_bridge_writes_to_a_channel_and_reads_its_counts() {
    use ackee_engine::effects::{DataChannelPools, channel_stats, drain_channels};
    use ackee_engine::fx::channels::{ChannelDesc, DataChannel};
    use ackee_engine::render_extras_api::EngineRenderExtras;
    use ackee_engine::script_host::{ChannelEventValues, RenderExtrasApi};
    let mut world = ackee_engine::prelude::World::new();
    let bridge = EngineRenderExtras;
    let event = |x: f32| ChannelEventValues {
        position: [x, 0.0, 0.0],
        normal: [0.0, 1.0, 0.0],
        strength: 1.0,
    };
    assert!(
        !bridge.fx_channel_write(&mut world, "impacts", event(1.0)),
        "no effects loaded"
    );
    assert_eq!(bridge.fx_channel_stats(&world, "impacts"), None);
    let pool = world.spawn_bundle((ParticleEmitter::new(
        ackee_scene::format::ParticlesDesc {
            rate: 0.0,
            max_particles: 64,
            ..Default::default()
        },
        None,
        3,
    ),));
    let desc = ChannelDesc {
        name: "impacts".into(),
        particles_per_event: 2,
        events_per_second: 100.0,
        max_particles: 64,
        cull_distance: 10.0,
    };
    world.insert_resource(DataChannelPools {
        channels: vec![(pool, DataChannel::new(desc))],
    });
    assert!(bridge.fx_channel_write(&mut world, "impacts", event(1.0)));
    assert!(bridge.fx_channel_write(&mut world, "impacts", event(50.0)));
    assert!(!bridge.fx_channel_write(&mut world, "sparks", event(1.0)));
    assert_eq!(
        bridge.fx_channel_stats(&world, "impacts"),
        Some([2, 0, 0, 0, 0])
    );
    drain_channels(&mut world, 1.0 / 60.0);
    assert_eq!(
        bridge.fx_channel_stats(&world, "impacts"),
        Some([2, 1, 1, 0, 2])
    );
    assert_eq!(channel_stats(&world, "impacts").unwrap().particles, 2);
    assert_eq!(
        world.get::<ParticleEmitter>(pool).unwrap().particles.len(),
        2
    );
}
