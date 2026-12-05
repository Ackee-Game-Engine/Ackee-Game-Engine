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
//!
//! **Agents are entities (Phase 67a).** Each agent is an entity of its own with a [`CrowdAgent`]
//! component, in the ECS's columns like any data. The crowd's [`CrowdSim`] keeps what is not
//! per agent (the solver: its ground, flow fields and step count) and which entity holds each
//! slot. A step gathers the agents into slot order, starts the step (bands, flow fields), works
//! out every agent's new velocity by walking the `CrowdAgent` column on the worker pool, each row
//! from the state at the start of the step, and then applies them in slot order and writes the
//! agents back. Those are `ackee_crowd`'s own calls ([`Solver`]), so the result is the same to
//! the bit as stepping an `ackee_crowd::Crowd`, at any thread count.
//!
//! Gameplay sees agents as data: a module system names `CrowdAgent` as a query term
//! (`AckeeCrowdAgentData`), and may write an agent's goal or position, which the next step
//! takes. The crowd owns `crowd` and `slot` and rewrites `velocity`, `band` and `arrived`. An
//! agent despawned by gameplay frees its slot at the next step, its member standing, as
//! `crowd_agent_remove` does; a crowd's agents go with it.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_core::math::{Vec2, Vec3};
use ackee_crowd::{Agent, AgentId, Band, CrowdSettings, Solver, Walkable};
use ackee_ecs::{Component, Entity, World};
use ackee_scene::Transform;
use ackee_scene::render_extras::CrowdWalkDesc;

use crate::render_extras::{VatCrowd, VatMember};

/// A walk waiting for its crowd to be activated.
#[derive(Debug, Clone)]
pub struct PendingCrowdWalk(pub CrowdWalkDesc);

impl Component for PendingCrowdWalk {}

/// One agent of a crowd that walks, as data (Phase 67a). Its layout is the ABI's
/// `AckeeCrowdAgentData`, so a module system's query walks the column in place.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrowdAgent {
    /// The crowd's entity.
    pub crowd: Entity,
    /// On the crowd entity's ground plane: x and z relative to it.
    pub position: Vec2,
    pub velocity: Vec2,
    pub goal: Vec2,
    pub radius: f32,
    /// Its id in its crowd, as the crowd calls take it.
    pub slot: u32,
    /// 0 near, 1 mid, 2 far.
    pub band: u32,
    /// 1 when within arrival distance of its goal.
    pub arrived: u32,
}

impl Component for CrowdAgent {}

const _: () = {
    use ackee_script_host::ffi::AckeeCrowdAgentData as C;
    assert!(size_of::<CrowdAgent>() == size_of::<C>());
    assert!(align_of::<CrowdAgent>() == align_of::<C>());
    assert!(std::mem::offset_of!(CrowdAgent, crowd) == std::mem::offset_of!(C, crowd));
    assert!(std::mem::offset_of!(CrowdAgent, position) == std::mem::offset_of!(C, position));
    assert!(std::mem::offset_of!(CrowdAgent, velocity) == std::mem::offset_of!(C, velocity));
    assert!(std::mem::offset_of!(CrowdAgent, goal) == std::mem::offset_of!(C, goal));
    assert!(std::mem::offset_of!(CrowdAgent, radius) == std::mem::offset_of!(C, radius));
    assert!(std::mem::offset_of!(CrowdAgent, slot) == std::mem::offset_of!(C, slot));
    assert!(std::mem::offset_of!(CrowdAgent, band) == std::mem::offset_of!(C, band));
    assert!(std::mem::offset_of!(CrowdAgent, arrived) == std::mem::offset_of!(C, arrived));
};

impl CrowdAgent {
    fn of(crowd: Entity, slot: AgentId, agent: &Agent) -> Self {
        Self {
            crowd,
            position: agent.position,
            velocity: agent.velocity,
            goal: agent.goal,
            radius: agent.radius,
            slot,
            band: match agent.band {
                Band::Near => 0,
                Band::Mid => 1,
                Band::Far => 2,
            },
            arrived: u32::from(agent.arrived),
        }
    }

    /// The agent as `ackee_crowd` steps it.
    pub fn agent(&self) -> Agent {
        Agent {
            position: self.position,
            velocity: self.velocity,
            radius: self.radius,
            goal: self.goal,
            arrived: self.arrived != 0,
            band: match self.band {
                0 => Band::Near,
                1 => Band::Mid,
                _ => Band::Far,
            },
        }
    }
}

/// The query term modules name the agents by (`AckeeCrowdAgentData`).
pub fn engine_term() -> ackee_script_host::EngineTerm {
    ackee_script_host::EngineTerm {
        name: "CrowdAgent",
        writable: true,
        insertable: false,
        size: size_of::<CrowdAgent>(),
        register: |world| world.register_component::<CrowdAgent>(),
        lookup: |world| world.component_id::<CrowdAgent>(),
        fields: CROWD_AGENT_FIELDS,
    }
}

const CROWD_AGENT_FIELDS: &[ackee_script_host::EngineField] = {
    use ackee_script_api::*;
    use ackee_script_host::EngineField as F;
    use std::mem::offset_of;
    &[
        F::new(
            "crowd",
            ACKEE_PROPERTY_ENTITY,
            offset_of!(CrowdAgent, crowd),
        ),
        F::new(
            "position",
            ACKEE_PROPERTY_VEC2,
            offset_of!(CrowdAgent, position),
        ),
        F::new(
            "velocity",
            ACKEE_PROPERTY_VEC2,
            offset_of!(CrowdAgent, velocity),
        ),
        F::new("goal", ACKEE_PROPERTY_VEC2, offset_of!(CrowdAgent, goal)),
        F::new("radius", ACKEE_PROPERTY_F32, offset_of!(CrowdAgent, radius)),
        F::new("slot", ACKEE_PROPERTY_U32, offset_of!(CrowdAgent, slot)),
        F::new("band", ACKEE_PROPERTY_U32, offset_of!(CrowdAgent, band)),
        F::new(
            "arrived",
            ACKEE_PROPERTY_U32,
            offset_of!(CrowdAgent, arrived),
        ),
    ]
};

/// A crowd that walks: what is not per agent, and which entity holds each of its slots.
#[derive(Debug, Clone)]
pub struct CrowdSim {
    pub solver: Solver,
    /// The entity of each slot; `None` for a free one.
    agents: Vec<Option<Entity>>,
    /// Free slots, lowest last (reused lowest first, as `ackee_crowd::Crowd` reuses them).
    free: Vec<AgentId>,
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

    /// The entity of an agent.
    pub fn entity_of(&self, agent: AgentId) -> Option<Entity> {
        self.agents.get(agent as usize).copied().flatten()
    }

    /// The settings the crowd steps by.
    pub fn settings(&self) -> &CrowdSettings {
        &self.solver.settings
    }

    /// Takes a slot, lowest free first.
    fn take_slot(&mut self) -> AgentId {
        match self.free.pop() {
            Some(slot) => slot,
            None => {
                self.agents.push(None);
                (self.agents.len() - 1) as AgentId
            }
        }
    }

    /// Frees a slot.
    fn free_slot(&mut self, slot: AgentId) {
        if let Some(entry) = self.agents.get_mut(slot as usize) {
            *entry = None;
            self.free.push(slot);
            // Lowest last, whatever order they were freed in.
            self.free.sort_unstable_by(|a, b| b.cmp(a));
        }
    }
}

/// Every agent of a crowd with its id, in slot order.
pub fn crowd_agents(world: &World, crowd: Entity) -> Vec<(AgentId, Agent)> {
    let Some(sim) = world.get::<CrowdSim>(crowd) else {
        return Vec::new();
    };
    sim.agents
        .iter()
        .enumerate()
        .filter_map(|(slot, entity)| {
            let agent = world.get::<CrowdAgent>((*entity)?)?;
            Some((slot as AgentId, agent.agent()))
        })
        .collect()
}

/// Despawns a crowd's agents, as the crowd itself goes (`release_entity` calls it).
pub fn release_agents(world: &mut World, crowd: Entity) {
    let Some(sim) = world.get::<CrowdSim>(crowd) else {
        return;
    };
    let agents: Vec<Entity> = sim.agents.iter().flatten().copied().collect();
    for agent in agents {
        world.despawn(agent);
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
        let solver = Solver::new(settings, walkable_for(world, &walk, origin));
        let goals: Vec<Vec2> = walk.goals.iter().map(|g| Vec2::new(g[0], g[1])).collect();
        let [low, high] = walk.spawn;
        let mut state = walk.seed;
        let mut spawned: Vec<Agent> = Vec::with_capacity(walk.agents as usize);
        for index in 0..walk.agents {
            // A few tries for a walkable place, then wherever the last try fell.
            let mut at = Vec2::ZERO;
            for _ in 0..8 {
                at = Vec2::new(
                    low[0] + (high[0] - low[0]) * unit(&mut state),
                    low[1] + (high[1] - low[1]) * unit(&mut state),
                );
                if !solver.walkable().hits(at, settings.radius) {
                    break;
                }
            }
            let goal = goals
                .get(index as usize % goals.len().max(1))
                .copied()
                .unwrap_or(at);
            spawned.push(solver.new_agent(at, goal));
        }
        let Some(vat) = world.get_mut::<VatCrowd>(entity) else {
            continue;
        };
        let walk_clip = vat.clip_index(&walk.walk_clip).unwrap_or(0);
        let idle_clip = vat.clip_index(&walk.idle_clip).unwrap_or(walk_clip);
        let mut members = BTreeMap::new();
        for (id, agent) in spawned.iter().enumerate() {
            members.insert(id as AgentId, vat.members.len());
            vat.members.push(VatMember {
                position: Vec3::new(agent.position.x, 0.0, agent.position.y),
                yaw: 0.0,
                scale: 1.0,
                clip: idle_clip,
                time: unit(&mut state) * 10.0,
                speed: 1.0,
            });
        }
        // Each agent an entity of its own, in slot order.
        let agents: Vec<Option<Entity>> = spawned
            .iter()
            .enumerate()
            .map(|(slot, agent)| {
                Some(world.spawn_bundle(CrowdAgent::of(entity, slot as AgentId, agent)))
            })
            .collect();
        let sim = CrowdSim {
            solver,
            agents,
            free: Vec::new(),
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

/// Values by crowd. A scene has a handful of crowds and each step looks one up per agent, so a
/// short list searched in order beats hashing an entity ten thousand times.
#[derive(Debug)]
struct ByCrowd<T>(Vec<(Entity, T)>);

impl<T> ByCrowd<T> {
    fn get(&self, crowd: &Entity) -> Option<&T> {
        self.0.iter().find(|(c, _)| c == crowd).map(|(_, v)| v)
    }

    fn get_mut(&mut self, crowd: &Entity) -> Option<&mut T> {
        self.0.iter_mut().find(|(c, _)| c == crowd).map(|(_, v)| v)
    }

    fn insert(&mut self, crowd: Entity, value: T) {
        match self.get_mut(&crowd) {
            Some(slot) => *slot = value,
            None => self.0.push((crowd, value)),
        }
    }
}

impl<T> FromIterator<(Entity, T)> for ByCrowd<T> {
    fn from_iter<I: IntoIterator<Item = (Entity, T)>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

/// Each crowd's slot table: which entity holds each slot.
type Tables = ByCrowd<Vec<Option<Entity>>>;

/// Every crowd's agents in slot order, gathered in one walk of the `CrowdAgent` column. A row is
/// taken only where its crowd's table says its slot is this entity. A slot whose entity has gone
/// (gameplay despawned it) is freed, its member standing, as `crowd_agent_remove` leaves one.
fn gather(world: &mut World, crowds: &[Entity]) -> (Tables, ByCrowd<Vec<Option<Agent>>>) {
    let tables: Tables = crowds
        .iter()
        .filter_map(|&crowd| Some((crowd, world.get::<CrowdSim>(crowd)?.agents.clone())))
        .collect();
    let mut agents: ByCrowd<Vec<Option<Agent>>> = tables
        .0
        .iter()
        .map(|(crowd, table)| (*crowd, vec![None; table.len()]))
        .collect();
    for (entity, row) in world.query_ref::<(Entity, &CrowdAgent)>() {
        let slot = row.slot as usize;
        let ours = tables
            .get(&row.crowd)
            .is_some_and(|table| table.get(slot).copied().flatten() == Some(entity));
        if ours && let Some(entry) = agents.get_mut(&row.crowd).and_then(|a| a.get_mut(slot)) {
            *entry = Some(row.agent());
        }
    }
    let mut tables = tables;
    for &crowd in crowds {
        let (Some(table), Some(found)) = (tables.get(&crowd), agents.get(&crowd)) else {
            continue;
        };
        let gone: Vec<AgentId> = table
            .iter()
            .zip(found)
            .enumerate()
            .filter(|(_, (entity, agent))| entity.is_some() && agent.is_none())
            .map(|(slot, _)| slot as AgentId)
            .collect();
        for &slot in &gone {
            forget_agent(world, crowd, slot);
        }
        if !gone.is_empty()
            && let Some(sim) = world.get::<CrowdSim>(crowd)
        {
            tables.insert(crowd, sim.agents.clone());
        }
    }
    (tables, agents)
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
    if entities.is_empty() {
        return;
    }
    entities.sort_unstable_by_key(|e| e.to_bits());

    // Each crowd's agents as they are at the start of the step, banded, its flow fields made.
    // The solver is changed where it is, not taken out and put back: that would tell observers
    // the sim was removed and added every tick (Phase 66).
    let (tables, mut gathered) = gather(world, &entities);
    let mut steps: Vec<(Entity, u64)> = Vec::new();
    for &entity in &entities {
        let origin = world
            .get::<Transform>(entity)
            .map_or(Vec3::ZERO, |t| t.translation);
        let watching = observers(world, origin);
        let (Some(agents), Some(sim)) =
            (gathered.get_mut(&entity), world.get_mut::<CrowdSim>(entity))
        else {
            continue;
        };
        if let Some(tick) = sim.solver.begin_step(agents, step, &watching) {
            steps.push((entity, tick));
        }
    }

    // Every agent's new velocity, walking the `CrowdAgent` column on the worker pool. Each row
    // reads only its crowd's state at the start of the step, so the order rows are visited in,
    // and the thread count, change nothing.
    let velocities: ByCrowd<Vec<Option<Vec2>>> = {
        let frames: ByCrowd<ackee_crowd::StepFrame<'_>> = steps
            .iter()
            .filter_map(|(entity, tick)| {
                let sim = world.get::<CrowdSim>(*entity)?;
                Some((
                    *entity,
                    sim.solver.frame(gathered.get(entity)?, *tick, step),
                ))
            })
            .collect();
        let rows: Vec<Vec<(Entity, u32, Option<Vec2>)>> = world
            .query_ref::<(Entity, &CrowdAgent)>()
            .par_map(256, |chunk| {
                chunk
                    .filter_map(|(entity, agent)| {
                        let slot = agent.slot as usize;
                        let ours = tables.get(&agent.crowd)?.get(slot).copied().flatten();
                        if ours != Some(entity) {
                            return None;
                        }
                        let frame = frames.get(&agent.crowd)?;
                        Some((agent.crowd, agent.slot, frame.velocity(slot)))
                    })
                    .collect()
            });
        let mut velocities: ByCrowd<Vec<Option<Vec2>>> = frames
            .0
            .iter()
            .map(|(entity, frame)| (*entity, vec![None; frame.len()]))
            .collect();
        for (crowd, slot, velocity) in rows.into_iter().flatten() {
            if let Some(entry) = velocities
                .get_mut(&crowd)
                .and_then(|v| v.get_mut(slot as usize))
            {
                *entry = velocity;
            }
        }
        velocities
    };

    // Applied in slot order, crowd by crowd.
    let empty = Vec::new();
    for &(entity, _) in &steps {
        let (Some(sim), Some(agents)) = (world.get::<CrowdSim>(entity), gathered.get_mut(&entity))
        else {
            continue;
        };
        let velocities = velocities.get(&entity).unwrap_or(&empty);
        sim.solver.finish_step(agents, velocities, step);
    }

    // Written back in one walk of the column on the worker pool: each row from its own slot.
    world
        .query::<(Entity, &mut CrowdAgent)>()
        .par_for_each(1024, |chunk| {
            for (entity, row) in chunk {
                let slot = row.slot as usize;
                let ours = tables
                    .get(&row.crowd)
                    .is_some_and(|table| table.get(slot).copied().flatten() == Some(entity));
                if !ours {
                    continue;
                }
                if let Some(Some(agent)) = gathered.get(&row.crowd).and_then(|a| a.get(slot)) {
                    *row = CrowdAgent::of(row.crowd, row.slot, agent);
                }
            }
        });

    // And drawn by the members.
    for &(entity, _) in &steps {
        let (Some(sim), Some(agents)) = (world.get::<CrowdSim>(entity), gathered.get(&entity))
        else {
            continue;
        };
        let (walk_clip, idle_clip, pace) = (sim.walk_clip, sim.idle_clip, sim.pace);
        let moved: Vec<(usize, Agent)> = agents
            .iter()
            .enumerate()
            .filter_map(|(slot, agent)| Some((*sim.members.get(&(slot as AgentId))?, (*agent)?)))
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
    crowd_agents(world, entity).len() as u32
}

/// How many of them are at their goals.
pub fn crowd_arrived_count(world: &World, entity: Entity) -> u32 {
    crowd_agents(world, entity)
        .iter()
        .filter(|(_, a)| a.arrived)
        .count() as u32
}

/// Adds an agent at `position` walking to `goal`, an entity of its own, drawn as a new member.
/// Its id, or [`NO_AGENT`].
pub fn crowd_agent_add(world: &mut World, entity: Entity, position: Vec2, goal: Vec2) -> u32 {
    let Some(sim) = world.get_mut::<CrowdSim>(entity) else {
        return NO_AGENT;
    };
    let id = sim.take_slot();
    let agent = sim.solver.new_agent(position, goal);
    let (index, idle_clip) = (sim.members.get(&id).copied(), sim.idle_clip);
    let agent_entity = world.spawn_bundle(CrowdAgent::of(entity, id, &agent));
    if let Some(sim) = world.get_mut::<CrowdSim>(entity) {
        sim.agents[id as usize] = Some(agent_entity);
    }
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

/// Frees an agent's slot and stands its member (or frees the member, if it is the last).
fn forget_agent(world: &mut World, entity: Entity, agent: u32) {
    let Some(sim) = world.get_mut::<CrowdSim>(entity) else {
        return;
    };
    sim.free_slot(agent);
    let (index, idle_clip) = (sim.members.get(&agent).copied(), sim.idle_clip);
    let Some(index) = index else {
        return;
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
}

/// Removes an agent and despawns its entity. Its member stops where it stood and stands there
/// (the idle clip at its own pace) until the slot is used again; the last member of a crowd is
/// freed outright, as removing it moves no other member's index.
pub fn crowd_agent_remove(world: &mut World, entity: Entity, agent: u32) -> bool {
    let Some(agent_entity) = world
        .get::<CrowdSim>(entity)
        .and_then(|sim| sim.entity_of(agent))
    else {
        return false;
    };
    world.despawn(agent_entity);
    forget_agent(world, entity, agent);
    true
}

/// Sends an agent somewhere else.
pub fn crowd_agent_set_goal(world: &mut World, entity: Entity, agent: u32, goal: Vec2) -> bool {
    let Some(agent_entity) = world
        .get::<CrowdSim>(entity)
        .and_then(|sim| sim.entity_of(agent))
    else {
        return false;
    };
    match world.get_mut::<CrowdAgent>(agent_entity) {
        Some(row) => {
            row.goal = goal;
            row.arrived = 0;
            true
        }
        None => false,
    }
}

/// An agent as it stands.
pub fn crowd_agent(world: &World, entity: Entity, agent: u32) -> Option<AgentState> {
    let row = world.get::<CrowdAgent>(world.get::<CrowdSim>(entity)?.entity_of(agent)?)?;
    Some(AgentState {
        position: row.position,
        velocity: row.velocity,
        goal: row.goal,
        arrived: row.arrived != 0,
        band: row.band,
    })
}

/// Each walking crowd's own hash, by entity name: the agents' places and velocities to the bit.
pub fn crowd_sim_hashes(world: &World) -> BTreeMap<String, u64> {
    world
        .query_ref::<(Entity, &CrowdSim)>()
        .map(|(entity, _)| {
            let name = world
                .get::<ackee_scene::Name>(entity)
                .map_or_else(|| format!("{entity:?}"), |n| n.0.clone());
            let agents = crowd_agents(world, entity);
            (
                name,
                ackee_crowd::hash_agents(agents.iter().map(|(id, a)| (*id, a))),
            )
        })
        .collect()
}
