//! The engine behind the ABI 1.44 calls (Phase 63): crowds ([`crate::render_extras::VatCrowd`])
//! and the game's post effects, reached by gameplay through `ackee_script_host`'s
//! [`RenderExtrasApi`] as the sequence calls are through `ActionApi`.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_script_host::{CrowdMember, RenderExtrasApi, ScriptHost};

use crate::render_extras::{VatCrowd, VatMember};

/// What a crowd without a `lod` section answers for its bands: every member plays every
/// frame at any distance (ABI 1.49).
const NO_BANDS: [f32; 3] = [f32::MAX, f32::MAX, 0.0];

/// Crowds and post effects, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineRenderExtras;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.render_extras_api().is_none() {
        host.set_render_extras_api(Some(Box::new(EngineRenderExtras)));
    }
}

fn to_member(member: &VatMember) -> CrowdMember {
    CrowdMember {
        position: member.position.to_array(),
        yaw: member.yaw,
        scale: member.scale,
        clip: member.clip,
        time: member.time,
        speed: member.speed,
    }
}

/// A member from the ABI's, its clip checked against the crowd's.
fn from_member(crowd: &VatCrowd, value: CrowdMember) -> Option<VatMember> {
    ((value.clip as usize) < crowd.asset.clips.len()).then_some(VatMember {
        position: Vec3::from(value.position),
        yaw: value.yaw,
        scale: value.scale,
        clip: value.clip,
        time: value.time,
        speed: value.speed,
    })
}

impl RenderExtrasApi for EngineRenderExtras {
    fn member_count(&self, world: &World, entity: Entity) -> u32 {
        world
            .get::<VatCrowd>(entity)
            .map_or(0, |crowd| crowd.members.len() as u32)
    }

    fn member(&self, world: &World, entity: Entity, member: u32) -> Option<CrowdMember> {
        world
            .get::<VatCrowd>(entity)?
            .members
            .get(member as usize)
            .map(to_member)
    }

    fn set_member(
        &self,
        world: &mut World,
        entity: Entity,
        member: u32,
        value: CrowdMember,
    ) -> bool {
        let Some(crowd) = world.get_mut::<VatCrowd>(entity) else {
            return false;
        };
        let Some(value) = from_member(crowd, value) else {
            return false;
        };
        match crowd.members.get_mut(member as usize) {
            Some(slot) => {
                *slot = value;
                true
            }
            None => false,
        }
    }

    fn add_member(&self, world: &mut World, entity: Entity, value: CrowdMember) -> Option<u32> {
        let crowd = world.get_mut::<VatCrowd>(entity)?;
        let value = from_member(crowd, value)?;
        crowd.members.push(value);
        Some(crowd.members.len() as u32 - 1)
    }

    fn play(
        &self,
        world: &mut World,
        entity: Entity,
        member: u32,
        clip: &str,
        time: f32,
        speed: f32,
    ) -> bool {
        crate::render_extras::play(world, entity, member as usize, clip, time, speed)
    }

    fn post_set(&self, world: &mut World, effect: &str, parameter: &str, value: [f32; 4]) -> bool {
        crate::render_extras::set_post_parameter(world, effect, parameter, value)
    }

    fn post_get(&self, world: &World, effect: &str, parameter: &str) -> Option<[f32; 4]> {
        crate::render_extras::post_parameter(world, effect, parameter)
    }

    fn post_enable(&self, world: &mut World, effect: &str, enabled: bool) -> bool {
        crate::render_extras::enable_post_effect(world, effect, enabled)
    }

    fn crowd_bands(&self, world: &World, entity: Entity) -> Option<[f32; 3]> {
        let crowd = world.get::<VatCrowd>(entity)?;
        Some(
            crowd
                .lod
                .as_ref()
                .map_or(NO_BANDS, |lod| [lod.near, lod.mid, lod.cull_distance]),
        )
    }

    fn set_crowd_bands(&self, world: &mut World, entity: Entity, bands: [f32; 3]) -> bool {
        let Some(crowd) = world.get_mut::<VatCrowd>(entity) else {
            return false;
        };
        // A crowd that had no bands gets them without an impostor, which only its scene can
        // ask to be baked.
        let lod = crowd
            .lod
            .get_or_insert_with(|| ackee_scene::render_extras::CrowdLodDesc {
                impostor: None,
                ..Default::default()
            });
        [lod.near, lod.mid, lod.cull_distance] = bands;
        true
    }

    fn set_impostor(
        &self,
        world: &mut World,
        entity: Entity,
        impostor: ackee_scene::render_extras::ImpostorDesc,
    ) -> bool {
        if !world.is_alive(entity) {
            return false;
        }
        // The one it had goes, and the new one is baked as a scene's section is.
        crate::impostors::release(world, entity);
        let _ = world.remove::<ackee_render::MeshImpostor>(entity);
        world
            .insert(entity, crate::impostors::PendingImpostor(impostor))
            .is_ok()
    }

    fn clear_impostor(&self, world: &mut World, entity: Entity) -> bool {
        let had = world
            .get::<crate::impostors::PendingImpostor>(entity)
            .is_some()
            || world.get::<ackee_render::MeshImpostor>(entity).is_some();
        crate::impostors::release(world, entity);
        let _ = world.remove::<crate::impostors::PendingImpostor>(entity);
        let _ = world.remove::<ackee_render::MeshImpostor>(entity);
        had
    }

    fn particles(&self, world: &World, entity: Entity) -> Option<(u32, u64)> {
        world
            .get::<ackee_render::ParticleEmitter>(entity)
            .map(crate::game::particle_state)
    }

    fn set_material_parameter(
        &self,
        world: &mut World,
        entity: Entity,
        name: &str,
        value: [f32; 4],
    ) -> bool {
        crate::entity_materials::set_parameter(world, entity, name, value)
    }

    fn material_parameter(&self, world: &World, entity: Entity, name: &str) -> Option<[f32; 4]> {
        crate::entity_materials::parameter(world, entity, name)
    }

    fn clear_material_parameters(&self, world: &mut World, entity: Entity) -> bool {
        crate::entity_materials::clear_parameters(world, entity)
    }

    fn fx_channel_write(
        &self,
        world: &mut World,
        channel: &str,
        event: ackee_script_host::ChannelEventValues,
    ) -> bool {
        crate::effects::write_channel(
            world,
            channel,
            ackee_fx::channels::ChannelEvent {
                position: event.position,
                normal: event.normal,
                strength: event.strength,
            },
        )
    }

    fn fx_channel_stats(&self, world: &World, channel: &str) -> Option<[u64; 5]> {
        crate::effects::channel_stats(world, channel)
            .map(|s| [s.written, s.taken, s.culled, s.over_budget, s.particles])
    }
}
