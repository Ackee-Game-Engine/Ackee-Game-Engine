//! The engine behind the ABI 1.44 calls (Phase 63): crowds ([`crate::render_extras::VatCrowd`])
//! and the game's post effects, reached by gameplay through `ackee_script_host`'s
//! [`RenderExtrasApi`] as the sequence calls are through `ActionApi`.

use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_script_host::{CrowdMember, RenderExtrasApi, ScriptHost};

use crate::render_extras::{VatCrowd, VatMember};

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
}
