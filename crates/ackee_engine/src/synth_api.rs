//! The engine behind the ABI 1.45 calls (Phase 64): synths ([`crate::synths`]), reached by
//! gameplay through `ackee_script_host`'s [`SynthApi`] as the sequence calls are through
//! `ActionApi`.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_script_host::{ScriptHost, SynthApi};

/// Synths, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineSynths;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.synth_api().is_none() {
        host.set_synth_api(Some(Box::new(EngineSynths)));
    }
}

impl SynthApi for EngineSynths {
    fn play(
        &self,
        world: &mut World,
        path: &str,
        volume: f32,
        at: Option<[f32; 3]>,
    ) -> Option<u32> {
        crate::synths::play(world, path, volume, at.map(Vec3::from))
    }

    fn set(&self, world: &mut World, synth: u32, parameter: &str, value: f32) -> bool {
        crate::synths::set(world, synth, parameter, value)
    }

    fn get(&self, world: &World, synth: u32, parameter: &str) -> Option<f32> {
        crate::synths::parameter(world, synth, parameter)
    }

    fn trigger(&self, world: &mut World, synth: u32, trigger: &str) -> bool {
        crate::synths::trigger(world, synth, trigger)
    }

    fn set_position(&self, world: &mut World, synth: u32, position: [f32; 3]) -> bool {
        crate::synths::set_position(world, synth, Vec3::from(position))
    }

    fn stop(&self, world: &mut World, synth: u32, seconds: f32) -> bool {
        crate::synths::stop(world, synth, seconds)
    }

    fn playing(&self, world: &World, synth: u32) -> bool {
        crate::synths::is_playing(world, synth)
    }
}
