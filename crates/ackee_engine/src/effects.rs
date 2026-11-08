//! Effects at run time (Phase 76): an entity's `effect` (`*.fx.ron`) lowered for the renderer's
//! tier into particle emitters, CPU modules run on the fixed step through the graph VM, particle
//! lights, and data channels drained once a frame.
//!
//! Each emitter of an effect is an entity with a [`ParticleEmitter`]: the first is the entity
//! that names the effect, the others its children (named `<entity>/<emitter>`). So everything
//! that already works on emitters -- the renderer, depth and physics collision, the floating
//! origin, the parity reports' particle hashes -- works on an effect's. The first emitter is
//! seeded exactly as a `particles` emitter on the same entity, so an emitter converted to an
//! effect (76a) simulates bit for bit as it did.

use std::path::Path;

use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World, WorldView};
use ackee_fx::channels::{ChannelEvent, DataChannel};
use ackee_fx::cpu::{CpuModule, CpuStack, ParticleIo};
use ackee_fx::{EffectDesc, Stage, Tier};
use ackee_render::ParticleEmitter;
use ackee_render::particles::ParticleLights;
use ackee_scene::{Name, Transform};

/// What an emitter entity was made from, for the effects debugger and the MCP tools.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectEmitter {
    /// The effect file, relative to the asset directory.
    pub effect: String,
    /// The emitter's name in it.
    pub emitter: String,
    /// Its GPU modules' instruction estimate (76b), summed.
    pub gpu_instructions: usize,
}

impl Component for EffectEmitter {}

/// An emitter's CPU modules (76b), and the CPU milliseconds they took last frame (76f).
#[derive(Debug, Clone)]
pub struct CpuModules {
    pub stack: CpuStack,
    pub cpu_ms: f32,
}

impl CpuModules {
    pub fn new(stack: CpuStack) -> Self {
        Self { stack, cpu_ms: 0.0 }
    }
}

impl Component for CpuModules {}

/// The data channels of the loaded scenes (76d), each with the entity whose emitter is its pool.
#[derive(Debug, Default)]
pub struct DataChannelPools {
    pub channels: Vec<(Entity, DataChannel)>,
}

/// The tier effects are lowered for: the renderer's, and the Full tier without one.
fn tier_of(world: &World) -> Tier {
    match world
        .resource::<ackee_render::Renderer>()
        .map(|r| r.caps().tier)
    {
        Some(ackee_render::Tier::Downlevel) => Tier::Downlevel,
        _ => Tier::Full,
    }
}

/// Builds `path`'s effect on `entity` (and children for its other emitters), seeded from `seed`
/// as a `particles` emitter on the entity would be. A file that does not load is logged and
/// nothing is built; a module that does not compile is logged and left out.
pub fn attach_effect(world: &mut World, entity: Entity, asset_root: &Path, path: &str, seed: u64) {
    let effect = match EffectDesc::load(&asset_root.join(path)) {
        Ok(effect) => effect,
        Err(error) => {
            ackee_core::log::error!(%error, "effect not loaded");
            return;
        }
    };
    for problem in effect.problems() {
        ackee_core::log::warn!(effect = path, %problem, "effect stack");
    }
    // Children an earlier load of the effect made go first.
    let old: Vec<Entity> = ackee_scene::hierarchy::children(world, entity)
        .iter()
        .copied()
        .filter(|&child| world.get::<EffectEmitter>(child).is_some())
        .collect();
    for child in old {
        crate::game::despawn_entity(world, child);
    }
    let tier = tier_of(world);
    let base = world
        .get::<Name>(entity)
        .map(|n| n.0.clone())
        .unwrap_or_else(|| "effect".to_owned());
    for (index, emitter) in ackee_fx::lower_effect(&effect, tier)
        .into_iter()
        .enumerate()
    {
        let target = if index == 0 {
            entity
        } else {
            let child = world.spawn_bundle((
                Transform::IDENTITY,
                Name(format!("{base}/{}", emitter.name)),
            ));
            if let Err(error) =
                ackee_scene::hierarchy::set_parent(world, child, Some(entity), false)
            {
                ackee_core::log::error!(?error, "an effect's emitter could not be parented");
            }
            child
        };
        // The first emitter is seeded as the entity's own emitter would be; the others apart.
        let seed = if index == 0 {
            seed
        } else {
            seed ^ (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        };
        let mut built =
            crate::game::build_emitter(world, asset_root, emitter.particles.clone(), seed, 0);
        built.scripted = emitter.stepped();
        let _ = world.insert(target, built);
        let (mut spawn, mut update) = (Vec::new(), Vec::new());
        for (stage, module) in &emitter.cpu {
            match CpuModule::load(asset_root, &module.graph, &module.function) {
                Ok(compiled) if *stage == Stage::Spawn => spawn.push(compiled),
                Ok(compiled) => update.push(compiled),
                Err(error) => ackee_core::log::error!(%error, "a CPU module is left out"),
            }
        }
        if !spawn.is_empty() || !update.is_empty() {
            let _ = world.insert(target, CpuModules::new(CpuStack::new(spawn, update)));
        }
        let mut gpu_instructions = 0;
        for module in &emitter.gpu {
            match ackee_fx::gpu::GpuModule::load(asset_root, &module.graph) {
                Ok(compiled) => gpu_instructions += compiled.instructions,
                Err(error) => ackee_core::log::error!(%error, "a GPU module is left out"),
            }
        }
        if let Some(light) = emitter.light {
            let _ = world.insert(
                target,
                ParticleLights {
                    color: light.color,
                    intensity: light.intensity,
                    range: light.range,
                    max_lights: light.max_lights,
                    fade_with_alpha: light.fade_with_alpha,
                },
            );
        }
        let _ = world.insert(
            target,
            EffectEmitter {
                effect: path.to_owned(),
                emitter: emitter.name.clone(),
                gpu_instructions,
            },
        );
        if index == 0
            && let Some(channel) = &effect.channel
        {
            if world.resource::<DataChannelPools>().is_none() {
                let _ = world.insert_resource(DataChannelPools::default());
            }
            if let Some(pools) = world.resource_mut::<DataChannelPools>() {
                pools.channels.retain(|(_, c)| c.desc.name != channel.name);
                pools
                    .channels
                    .push((entity, DataChannel::new(channel.clone())));
            }
        }
    }
}

/// A particle as CPU modules see it: where it is and how fast it is going (it is stepped, as
/// every particle of an emitter with an update module is).
fn to_io(emitter: &ParticleEmitter) -> Vec<ParticleIo> {
    emitter
        .particles
        .iter()
        .map(|p| ParticleIo {
            position: emitter.position_of(p).to_array(),
            velocity: emitter.velocity_of(p).to_array(),
            age: p.age,
            lifetime: p.lifetime,
            id: p.id,
            kill: false,
        })
        .collect()
}

fn from_io(emitter: &mut ParticleEmitter, io: &[ParticleIo]) {
    for (p, m) in emitter.particles.iter_mut().zip(io) {
        let position = Vec3::from(m.position);
        let velocity = Vec3::from(m.velocity);
        match p.stepped.as_mut() {
            Some(stepped) => *stepped = (position, velocity),
            // A particle placed in closed form keeps its course: only a spawn module's change of
            // birth is taken (emitters with update modules step every particle).
            None => {
                p.position = position;
                p.velocity = velocity;
            }
        }
        p.lifetime = m.lifetime;
        if m.kill {
            p.age = p.lifetime;
        }
    }
}

/// Runs an emitter's CPU modules for `delta` seconds: the spawn modules on its new particles,
/// the update modules each fixed step owed.
pub fn run_modules(emitter: &mut ParticleEmitter, modules: &mut CpuModules, delta: f32) {
    if modules.stack.error.is_some() || modules.stack.is_empty() {
        return;
    }
    let mut io = to_io(emitter);
    match modules.stack.advance(&mut io, delta, 1) {
        Ok(_) => from_io(emitter, &io),
        Err(error) => ackee_core::log::error!(%error, "a CPU module failed and is stopped"),
    }
}

/// Rows per chunk when the module walk is split, as the emitter walk is.
const MODULE_CHUNK: usize = 16;

/// Every emitter's CPU modules, after the emitters' update (76b). Each emitter's modules see
/// only that emitter, so splitting the walk over threads changes nothing.
pub fn update_cpu_modules(world: &mut impl WorldView, delta: f32) {
    world
        .query::<(&mut ParticleEmitter, &mut CpuModules)>()
        .par_map(MODULE_CHUNK, |chunk| {
            for (emitter, modules) in chunk {
                let started = std::time::Instant::now();
                run_modules(emitter, modules, delta);
                modules.cpu_ms = started.elapsed().as_secs_f32() * 1000.0;
            }
        });
}

/// The active 3D camera's world position.
fn camera_position(world: &World) -> Option<Vec3> {
    world
        .query_ref::<(
            &Transform,
            Option<&ackee_scene::GlobalTransform>,
            &ackee_render::Camera,
        )>()
        .find(|(.., camera)| camera.active)
        .map(|(transform, global, _)| global.map_or(*transform, |g| g.0).translation)
}

/// Writes an event to a data channel (76d): what gameplay calls for an impact or a footstep.
/// False when no loaded effect declares the channel.
pub fn write_channel(world: &mut World, name: &str, event: ChannelEvent) -> bool {
    world
        .resource_mut::<DataChannelPools>()
        .and_then(|pools| pools.channels.iter_mut().find(|(_, c)| c.desc.name == name))
        .map(|(_, channel)| channel.write(event))
        .is_some()
}

/// What a data channel has done since it was made (76f): `None` when no loaded effect
/// declares it.
pub fn channel_stats(world: &World, name: &str) -> Option<ackee_fx::channels::ChannelStats> {
    world
        .resource::<DataChannelPools>()?
        .channels
        .iter()
        .find(|(_, c)| c.desc.name == name)
        .map(|(_, c)| c.stats)
}

/// Drains every data channel into its pool's emitter (76d): culled by distance from the
/// active camera, within the channel's budget, each event a burst along its normal.
pub fn drain_channels(world: &mut World, delta: f32) {
    let Some(mut pools) = world.remove_resource::<DataChannelPools>() else {
        return;
    };
    let camera = camera_position(world).unwrap_or(Vec3::ZERO).to_array();
    pools.channels.retain(|(entity, _)| world.is_alive(*entity));
    for (entity, channel) in &mut pools.channels {
        let Some(emitter) = world.get_mut::<ParticleEmitter>(*entity) else {
            continue;
        };
        let live = emitter
            .with_children()
            .map(|e| e.particles.len() as u32)
            .sum();
        for burst in channel.drain(camera, delta, live) {
            let normal = Vec3::from(burst.event.normal).normalize_or(Vec3::Y);
            let at = Transform {
                translation: Vec3::from(burst.event.position),
                rotation: Quat::from_rotation_arc(Vec3::Y, normal),
                ..Transform::IDENTITY
            };
            emitter.emit_from(&at, Vec3::ZERO, burst.count);
        }
    }
    let _ = world.insert_resource(pools);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_fx::channels::ChannelDesc;
    use ackee_scene::format::ParticlesDesc;

    #[test]
    fn a_thousand_impacts_a_second_stay_inside_the_budget() {
        let desc = ChannelDesc {
            name: "impacts".into(),
            particles_per_event: 4,
            events_per_second: 200.0,
            max_particles: 400,
            cull_distance: 40.0,
        };
        let mut channel = DataChannel::new(desc.clone());
        let mut emitter = ParticleEmitter::new(
            ParticlesDesc {
                rate: 0.0,
                max_particles: 4096,
                lifetime: [0.5, 0.9],
                ..Default::default()
            },
            None,
            7,
        );
        let delta = 1.0 / 60.0;
        let mut worst_live = 0;
        let mut taken_per_second = Vec::new();
        let mut written = 0u32;
        for frame in 0..600u32 {
            // 1,000 impacts a second, spread over a field 100 m across: some past the cull.
            let due = (frame + 1) * 1000 / 60 - frame * 1000 / 60;
            for _ in 0..due {
                let r = ackee_fx::cpu::random(written);
                let s = ackee_fx::cpu::random(written + 7_919);
                channel.write(ChannelEvent {
                    position: [r * 100.0 - 50.0, 0.0, s * 100.0 - 50.0],
                    normal: [0.0, 1.0, 0.0],
                    strength: 1.0,
                });
                written += 1;
            }
            let live = emitter.particles.len() as u32;
            for burst in channel.drain([0.0; 3], delta, live) {
                let at = Transform::from_translation(Vec3::from(burst.event.position));
                emitter.emit_from(&at, Vec3::ZERO, burst.count);
            }
            emitter.update(delta, &Transform::IDENTITY);
            worst_live = worst_live.max(emitter.particles.len() as u32);
            if (frame + 1) % 60 == 0 {
                taken_per_second.push(channel.stats.taken);
            }
        }
        assert_eq!(channel.stats.written, 10_000);
        assert!(worst_live <= desc.max_particles, "{worst_live} live");
        // Taken a second never passes the budget (the first second may spend its full bucket).
        let mut previous = 0;
        for (second, total) in taken_per_second.iter().enumerate() {
            let taken = total - previous;
            assert!(
                taken as f32 <= desc.events_per_second * if second == 0 { 2.0 } else { 1.0 } + 1.0,
                "second {second}: {taken} events taken"
            );
            previous = *total;
        }
        assert!(channel.stats.culled > 0, "nothing was far enough to cull");
        assert!(channel.stats.taken > 0);
        assert_eq!(
            channel.stats.taken + channel.stats.culled + channel.stats.over_budget,
            channel.stats.written
        );
    }
}
