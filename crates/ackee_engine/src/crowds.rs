//! Crowds that walk (Phase 67): a VAT crowd's members stepped as `ackee_crowd` agents.
//!
//! A `vat_crowd` section with a `walk` section gets a [`CrowdSim`] beside its [`VatCrowd`] when
//! it is activated. The sim's walkable grid covers the walk's area; where the scene has a
//! navigation mesh, only the cells on it are walkable. The sim's agents are spawned at seeded
//! places in the spawn rectangle and sent to the goals in turn. Each fixed step
//! ([`step_crowds`], before the VAT members play on) steps the crowd with the cameras as
//! observers for the bands of detail, then writes each agent into its member: its place, the way
//! it walks, and the walk clip at its pace or the idle clip when it stands.
//!
//! Gameplay adds and removes agents and sends them places through ABI 1.48; the members follow.
//! A removed agent's member stands where it stopped (the last member is freed). Everything is
//! in agent order and stepped by the fixed step alone, and both the members' hash and the
//! agents' own (`crowd_sims`) are in the report, so a run is the same from C++ and Rust.
//!
//! Agents walk on the ground plane of the crowd's entity: a member's height is the entity's,
//! whatever the ground under it does. A crowd that walks over hills needs one entity a level, or
//! ground following, which is not built.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_core::math::{Vec2, Vec3};
use ackee_crowd::{Agent, AgentId, Band, Crowd, CrowdSettings, Walkable};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
use ackee_scene::render_extras::CrowdWalkDesc;

use crate::render_extras::{VatCrowd, VatMember};

/// A walk waiting for its crowd to be activated.
#[derive(Debug, Clone)]
pub struct PendingCrowdWalk(pub CrowdWalkDesc);

impl Component for PendingCrowdWalk {}

/// A crowd that walks.
#[derive(Debug, Clone)]
pub struct CrowdSim {
    pub crowd: Crowd,
    /// Which VAT member each agent is drawn as.
    members: BTreeMap<AgentId, usize>,
    walk_clip: u32,
    idle_clip: u32,
    /// The walk clip's speed at a full pace.
    pace: f32,
}

impl Component for CrowdSim {}

impl CrowdSim {
    /// The member an agent is drawn as.
    pub fn member_of(&self, agent: AgentId) -> Option<usize> {
        self.members.get(&agent).copied()
    }
}

/// SplitMix64 as a number from 0 to 1, the same on every machine.
fn unit(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}

/// The ground a walk covers, as a grid, on the navigation mesh where there is one.
fn walkable_for(world: &World, walk: &CrowdWalkDesc, origin: Vec3) -> Walkable {
    let [min, max] = walk.area.unwrap_or([
        [walk.spawn[0][0] - 20.0, walk.spawn[0][1] - 20.0],
        [walk.spawn[1][0] + 20.0, walk.spawn[1][1] + 20.0],
    ]);
    let cell = walk.cell.max(0.1);
    let width = (((max[0] - min[0]) / cell).ceil().max(1.0) as usize).min(4096);
    let height = (((max[1] - min[1]) / cell).ceil().max(1.0) as usize).min(4096);
    let corner = Vec2::new(min[0], min[1]);
    let mut walkable = match world.resource::<ackee_nav::NavWorld>() {
        Some(nav) => Walkable::sample(corner, cell, width, height, |centre| {
            let at = Vec3::new(origin.x + centre.x, origin.y, origin.z + centre.y);
            nav.height(0, at).is_some()
        }),
        None => Walkable::open(corner, cell, width, height),
    };
    for [low, high] in &walk.blocked {
        walkable.block(Vec2::new(low[0], low[1]), Vec2::new(high[0], high[1]));
    }
    walkable
}

/// Makes the sims of crowds that walk, once their VAT crowds are in play.
pub fn activate_crowds(world: &mut World) {
    let mut pending: Vec<(Entity, CrowdWalkDesc)> = world
        .query_ref::<(Entity, &PendingCrowdWalk)>()
        .filter(|(entity, _)| world.get::<VatCrowd>(*entity).is_some())
        .map(|(entity, walk)| (entity, walk.0.clone()))
        .collect();
    if pending.is_empty() {
        return;
    }
    pending.sort_by_key(|(entity, _)| entity.to_bits());
    for (entity, walk) in pending {
        world.remove::<PendingCrowdWalk>(entity);
        let origin = world
            .get::<Transform>(entity)
            .map_or(Vec3::ZERO, |t| t.translation);
        let settings = CrowdSettings {
            max_speed: walk.max_speed.max(0.01),
            radius: walk.radius.max(0.01),
            near: walk.near,
            far: walk.far.max(walk.near),
            far_interval: walk.far_interval.max(1),
            ..Default::default()
        };
        let mut crowd = Crowd::new(settings, walkable_for(world, &walk, origin));
        let goals: Vec<Vec2> = walk.goals.iter().map(|g| Vec2::new(g[0], g[1])).collect();
        let [low, high] = walk.spawn;
        let mut state = walk.seed;
        for index in 0..walk.agents {
            // A few tries for a walkable place, then wherever the last try fell.
            let mut at = Vec2::ZERO;
            for _ in 0..8 {
                at = Vec2::new(
                    low[0] + (high[0] - low[0]) * unit(&mut state),
                    low[1] + (high[1] - low[1]) * unit(&mut state),
                );
                if !crowd.walkable().hits(at, settings.radius) {
                    break;
                }
            }
            let goal = goals
                .get(index as usize % goals.len().max(1))
                .copied()
                .unwrap_or(at);
            crowd.add(at, goal);
        }
        let Some(vat) = world.get_mut::<VatCrowd>(entity) else {
            continue;
        };
        let walk_clip = vat.clip_index(&walk.walk_clip).unwrap_or(0);
        let idle_clip = vat.clip_index(&walk.idle_clip).unwrap_or(walk_clip);
        let mut members = BTreeMap::new();
        for (id, agent) in crowd.agents() {
            members.insert(id, vat.members.len());
            vat.members.push(VatMember {
                position: Vec3::new(agent.position.x, 0.0, agent.position.y),
                yaw: 0.0,
                scale: 1.0,
                clip: idle_clip,
                time: unit(&mut state) * 10.0,
                speed: 1.0,
            });
        }
        let sim = CrowdSim {
            crowd,
            members,
            walk_clip,
            idle_clip,
            pace: settings.max_speed,
        };
        let _ = world.insert(entity, sim);
    }
}

/// Every active camera's place on the ground, relative to `origin`.
fn observers(world: &World, origin: Vec3) -> Vec<Vec2> {
    world
        .query_ref::<(&ackee_render::Camera, &Transform)>()
        .filter(|(camera, _)| camera.active)
        .map(|(_, t)| Vec2::new(t.translation.x - origin.x, t.translation.z - origin.z))
        .collect()
}

/// The way a velocity faces, as a yaw about +Y: `atan2` of the ground velocity, which faces
/// -Z at zero as the engine's models do.
fn yaw_of(velocity: Vec2) -> Option<f32> {
    (velocity.length_squared() > 0.0025).then(|| (-velocity.x).atan2(-velocity.y))
}

/// Fixed step: every crowd that walks steps, in entity order, and writes its members.
pub fn step_crowds(world: &mut World) {
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &CrowdSim)>()
        .map(|(entity, _)| entity)
        .collect();
    entities.sort_unstable_by_key(|e| e.to_bits());
    for entity in entities {
        let origin = world
            .get::<Transform>(entity)
            .map_or(Vec3::ZERO, |t| t.translation);
        let watching = observers(world, origin);
        // Stepped where it is, not taken out and put back: that would tell observers the sim
        // was removed and added every tick (Phase 66) and move the entity between archetypes.
        let Some(sim) = world.get_mut::<CrowdSim>(entity) else {
            continue;
        };
        sim.crowd.step(step, &watching);
        let (walk_clip, idle_clip, pace) = (sim.walk_clip, sim.idle_clip, sim.pace);
        let moved: Vec<(usize, Agent)> = sim
            .crowd
            .agents()
            .filter_map(|(id, agent)| Some((*sim.members.get(&id)?, *agent)))
            .collect();
        let Some(vat) = world.get_mut::<VatCrowd>(entity) else {
            continue;
        };
        for (index, agent) in moved {
            let Some(member) = vat.members.get_mut(index) else {
                continue;
            };
            member.position = Vec3::new(agent.position.x, member.position.y, agent.position.y);
            if agent.band == Band::Far && agent.velocity == Vec2::ZERO {
                continue;
            }
            if let Some(yaw) = yaw_of(agent.velocity) {
                member.yaw = yaw;
            }
            let walking = agent.velocity.length();
            if walking > 0.1 {
                member.clip = walk_clip;
                member.speed = walking / pace.max(0.01);
            } else {
                member.clip = idle_clip;
                member.speed = 1.0;
            }
        }
    }
}

// ----- The gameplay API (ABI 1.48) -------------------------------------------------------

/// [`crowd_agent_add`]'s answer when the entity is not a crowd that walks.
pub const NO_AGENT: u32 = u32::MAX;

/// What gameplay reads of an agent, on the ground relative to the crowd's entity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentState {
    pub position: Vec2,
    pub velocity: Vec2,
    pub goal: Vec2,
    pub arrived: bool,
    /// 0 near, 1 mid, 2 far.
    pub band: u32,
}

/// How many agents a crowd has.
pub fn crowd_agent_count(world: &World, entity: Entity) -> u32 {
    world
        .get::<CrowdSim>(entity)
        .map_or(0, |sim| sim.crowd.len() as u32)
}

/// How many of them are at their goals.
pub fn crowd_arrived_count(world: &World, entity: Entity) -> u32 {
    world.get::<CrowdSim>(entity).map_or(0, |sim| {
        sim.crowd.agents().filter(|(_, a)| a.arrived).count() as u32
    })
}

/// Adds an agent at `position` walking to `goal`, drawn as a new member. Its id, or
/// [`NO_AGENT`].
pub fn crowd_agent_add(world: &mut World, entity: Entity, position: Vec2, goal: Vec2) -> u32 {
    let Some(sim) = world.get_mut::<CrowdSim>(entity) else {
        return NO_AGENT;
    };
    let id = sim.crowd.add(position, goal);
    let (index, idle_clip) = (sim.members.get(&id).copied(), sim.idle_clip);
    let Some(vat) = world.get_mut::<VatCrowd>(entity) else {
        return id;
    };
    let member = VatMember {
        position: Vec3::new(position.x, 0.0, position.y),
        yaw: 0.0,
        scale: 1.0,
        clip: idle_clip,
        time: 0.0,
        speed: 1.0,
    };
    // A reused slot keeps its member; a new one gets the next.
    let pushed = match index {
        Some(index) if index < vat.members.len() => {
            vat.members[index] = member;
            None
        }
        _ => {
            vat.members.push(member);
            Some(vat.members.len() - 1)
        }
    };
    if let (Some(index), Some(sim)) = (pushed, world.get_mut::<CrowdSim>(entity)) {
        sim.members.insert(id, index);
    }
    id
}

/// Removes an agent. Its member stops where it stood and stands there (the idle clip at its own
/// pace) until the slot is used again; the last member of a crowd is freed outright, as
/// removing it moves no other member's index.
pub fn crowd_agent_remove(world: &mut World, entity: Entity, agent: u32) -> bool {
    let Some(sim) = world.get_mut::<CrowdSim>(entity) else {
        return false;
    };
    if !sim.crowd.remove(agent) {
        return false;
    }
    let (index, idle_clip) = (sim.members.get(&agent).copied(), sim.idle_clip);
    let Some(index) = index else {
        return true;
    };
    let last = world
        .get::<VatCrowd>(entity)
        .is_some_and(|vat| index + 1 == vat.members.len());
    if last {
        if let Some(sim) = world.get_mut::<CrowdSim>(entity) {
            sim.members.remove(&agent);
        }
        if let Some(vat) = world.get_mut::<VatCrowd>(entity) {
            vat.members.pop();
        }
    } else if let Some(member) = world
        .get_mut::<VatCrowd>(entity)
        .and_then(|vat| vat.members.get_mut(index))
    {
        member.clip = idle_clip;
        member.speed = 1.0;
    }
    true
}

/// Sends an agent somewhere else.
pub fn crowd_agent_set_goal(world: &mut World, entity: Entity, agent: u32, goal: Vec2) -> bool {
    world
        .get_mut::<CrowdSim>(entity)
        .is_some_and(|sim| sim.crowd.set_goal(agent, goal))
}

/// An agent as it stands.
pub fn crowd_agent(world: &World, entity: Entity, agent: u32) -> Option<AgentState> {
    let a = world.get::<CrowdSim>(entity)?.crowd.agent(agent)?;
    Some(AgentState {
        position: a.position,
        velocity: a.velocity,
        goal: a.goal,
        arrived: a.arrived,
        band: match a.band {
            Band::Near => 0,
            Band::Mid => 1,
            Band::Far => 2,
        },
    })
}

/// Each walking crowd's own hash, by entity name: the agents' places and velocities to the bit.
pub fn crowd_sim_hashes(world: &World) -> BTreeMap<String, u64> {
    world
        .query_ref::<(Entity, &CrowdSim)>()
        .map(|(entity, sim)| {
            let name = world
                .get::<ackee_scene::Name>(entity)
                .map_or_else(|| format!("{entity:?}"), |n| n.0.clone());
            (name, sim.crowd.hash())
        })
        .collect()
}
