//! Crowds (Phase 67): many walkers on the ground, stepped as plain data.
//!
//! A [`Crowd`] holds its agents in slots: a position and a velocity on the ground plane (x and z
//! of the world, as `Vec2`), a radius, a goal and the band of detail it was last updated in. Each
//! [`Crowd::step`]:
//!
//! 1. **Bands.** Each agent's distance to the nearest observer (the cameras, usually) puts it in
//!    a band. *Near* agents steer with reciprocal velocity obstacles every tick. *Mid* agents follow
//!    their goal with a plain push away from their neighbours. *Far* agents are updated only on
//!    every `far_interval`th tick, each on its own turn chosen by its slot, with that many ticks'
//!    worth of time. Bands are worked out from distances, so the same run gives the same bands.
//! 2. **Where to go.** Agents walking to the same place share a **flow field**: one Dijkstra
//!    search out from the goal over the walkable grid (the navigation mesh, sampled), giving each
//!    cell the way towards the goal around walls. A thousand agents heading for one door cost one
//!    search, not a thousand paths.
//! 3. **Avoidance.** Near agents choose a velocity by ORCA (optimal reciprocal collision
//!    avoidance, van den Berg et al.). Each neighbour within reach adds a half-plane of
//!    velocities that cannot collide with it within the time horizon, if both share the effort;
//!    a neighbour in the mid or far band does not steer by ORCA, so the near agent takes all of
//!    it. A small linear program finds the velocity closest to the preferred one that satisfies
//!    all of them, or the least bad one if none does. Agents slow down over the last metre
//!    before their goal's circle.
//! 4. **Moving.** New velocities are worked out for all agents at once, in parallel, from the
//!    state at the start of the step, and returned in slot order. They are then applied one agent
//!    at a time in slot order: each agent slides along walls it would walk into, and overlapping
//!    pairs are pushed apart. Whether each has arrived is decided after the pushes.
//!
//! Nothing depends on the thread count or on when a worker finishes. Floating-point operations
//! happen in a fixed order (`sqrt` is exact in IEEE 754, and there is no trigonometry), so the
//! same agents and goals give the same bits on every machine.
//!
//! **Where the agents live.** A [`Crowd`] keeps its agents in slots of its own. The engine keeps
//! them as ECS entities instead (Phase 67a), and drives the same step through a [`Solver`], which
//! is everything a crowd knows besides its agents: [`Solver::begin_step`] (bands and flow fields),
//! [`Solver::frame`] and [`StepFrame::velocity`] (one agent's new velocity from the state at the
//! start of the step, safe to call from any thread), and [`Solver::finish_step`] (applied in slot
//! order). `Crowd::step` is exactly those calls, so the two give the same bits.

mod flow;
mod grid;
mod orca;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

pub use flow::FlowField;
pub use glam::Vec2;
pub use grid::Walkable;

/// An agent's place in its crowd.
pub type AgentId = u32;

/// How many times a step pushes overlapping agents apart.
const PUSH_PASSES: usize = 3;

/// How much attention an agent got on the last step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Band {
    /// Full avoidance, every tick.
    #[default]
    Near,
    /// Its goal and a push from its neighbours, every tick.
    Mid,
    /// Its goal, every few ticks.
    Far,
}

/// One walker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Agent {
    pub position: Vec2,
    pub velocity: Vec2,
    pub radius: f32,
    pub goal: Vec2,
    /// Whether it is within arrival distance of its goal.
    pub arrived: bool,
    pub band: Band,
}

/// How a crowd behaves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrowdSettings {
    /// Metres a second.
    pub max_speed: f32,
    /// A new agent's radius, metres.
    pub radius: f32,
    /// How far an agent looks for neighbours, metres.
    pub neighbour_distance: f32,
    /// How many neighbours it takes into account, nearest first.
    pub max_neighbours: usize,
    /// How far ahead avoidance looks, seconds.
    pub time_horizon: f32,
    /// How close to its goal counts as there, metres.
    pub arrive_distance: f32,
    /// Agents nearer than this to an observer are near, metres.
    pub near: f32,
    /// Agents beyond this are far, metres.
    pub far: f32,
    /// Far agents are updated on every this many ticks.
    pub far_interval: u32,
}

impl Default for CrowdSettings {
    fn default() -> Self {
        Self {
            max_speed: 1.4,
            radius: 0.3,
            neighbour_distance: 3.0,
            max_neighbours: 10,
            time_horizon: 2.0,
            arrive_distance: 0.5,
            near: 30.0,
            far: 80.0,
            far_interval: 4,
        }
    }
}

/// Everything a crowd knows besides its agents: its settings, its ground, the flow fields made
/// on it and the step count. It steps agents kept anywhere, as slots (`None` for a free one).
#[derive(Debug, Clone)]
pub struct Solver {
    pub settings: CrowdSettings,
    walkable: Walkable,
    /// One flow field per goal cell.
    fields: BTreeMap<usize, FlowField>,
    tick: u64,
}

/// A step under way: the agents as they were at its start, and who is near whom. Read-only, so
/// [`StepFrame::velocity`] may be called for every slot at once from any number of threads.
pub struct StepFrame<'a> {
    solver: &'a Solver,
    agents: &'a [Option<Agent>],
    neighbours: grid::Neighbours,
    tick: u64,
    dt: f32,
}

impl Solver {
    pub fn new(settings: CrowdSettings, walkable: Walkable) -> Self {
        Self {
            settings,
            walkable,
            fields: BTreeMap::new(),
            tick: 0,
        }
    }

    /// The ground agents walk on.
    pub fn walkable(&self) -> &Walkable {
        &self.walkable
    }

    /// Replaces the ground (a door shut, a bridge built), dropping the flow fields made on the
    /// old one.
    pub fn set_walkable(&mut self, walkable: Walkable) {
        self.walkable = walkable;
        self.fields.clear();
    }

    /// A new agent at `position` walking to `goal`, as the crowd's settings make one.
    pub fn new_agent(&self, position: Vec2, goal: Vec2) -> Agent {
        Agent {
            position,
            velocity: Vec2::ZERO,
            radius: self.settings.radius,
            goal,
            arrived: false,
            band: Band::Near,
        }
    }

    /// Starts a step of `dt` seconds: counts it, puts each agent in its band by its distance to
    /// the nearest of `observers`, and makes the flow fields anyone is walking by. The step's
    /// number, or `None` (and nothing changed) for a `dt` that is not positive.
    pub fn begin_step(
        &mut self,
        agents: &mut [Option<Agent>],
        dt: f32,
        observers: &[Vec2],
    ) -> Option<u64> {
        if dt <= 0.0 {
            return None;
        }
        self.tick += 1;
        let settings = self.settings;
        for agent in agents.iter_mut().flatten() {
            let nearest = observers
                .iter()
                .map(|o| o.distance_squared(agent.position))
                .fold(f32::INFINITY, f32::min);
            agent.band = if observers.is_empty() || nearest <= settings.near * settings.near {
                Band::Near
            } else if nearest <= settings.far * settings.far {
                Band::Mid
            } else {
                Band::Far
            };
        }
        for agent in agents.iter().flatten() {
            if let Some(cell) = self.walkable.cell_of(agent.goal) {
                self.fields
                    .entry(cell)
                    .or_insert_with(|| FlowField::towards(&self.walkable, agent.goal));
            }
        }
        Some(self.tick)
    }

    /// The step `tick` (from [`Solver::begin_step`]) over `agents` as they are now.
    pub fn frame<'a>(&'a self, agents: &'a [Option<Agent>], tick: u64, dt: f32) -> StepFrame<'a> {
        StepFrame {
            solver: self,
            agents,
            neighbours: grid::Neighbours::build(agents, self.settings.neighbour_distance),
            tick,
            dt,
        }
    }

    /// Finishes a step: each agent with a new velocity moves by it, sliding along walls, in slot
    /// order; overlapping pairs are pushed apart; whether each has arrived is decided last.
    /// `velocities` is [`StepFrame::velocity`] for every slot, in slot order.
    pub fn finish_step(&self, agents: &mut [Option<Agent>], velocities: &[Option<Vec2>], dt: f32) {
        let interval = self.settings.far_interval.max(1);
        for (slot, velocity) in velocities.iter().enumerate() {
            let (Some(velocity), Some(agent)) =
                (*velocity, agents.get_mut(slot).and_then(Option::as_mut))
            else {
                continue;
            };
            let step = if agent.band == Band::Far {
                dt * interval as f32
            } else {
                dt
            };
            agent.velocity = velocity;
            agent.position = self
                .walkable
                .slide(agent.position, velocity * step, agent.radius);
        }
        // A few relaxation passes: a push that opens one gap can close another in a crush.
        for _ in 0..PUSH_PASSES {
            self.push_apart_once(agents);
        }
        // Whether each is there, from where the pushes left it: an agent shoved out of its
        // goal's circle is not there any more, and one shoved in is.
        let arrive = self.settings.arrive_distance.powi(2);
        for agent in agents.iter_mut().flatten() {
            agent.arrived = agent.position.distance_squared(agent.goal) <= arrive;
        }
    }

    /// Pushes overlapping neighbours apart, half each, in slot order; walls still hold.
    fn push_apart_once(&self, agents: &mut [Option<Agent>]) {
        let reach = self.settings.radius * 2.0;
        let neighbours = grid::Neighbours::build(agents, reach.max(0.01));
        for slot in 0..agents.len() {
            if agents[slot].is_none() {
                continue;
            }
            for other in neighbours.within(agents, slot) {
                if other <= slot {
                    continue;
                }
                let (Some(a), Some(b)) = (agents[slot], agents[other]) else {
                    continue;
                };
                let apart = b.position - a.position;
                let distance = apart.length();
                let wanted = a.radius + b.radius;
                if distance >= wanted {
                    continue;
                }
                let direction = if distance > 1e-6 {
                    apart / distance
                } else {
                    // Exactly on top of each other: apart along x, the lower slot to the left.
                    Vec2::X
                };
                let push = direction * ((wanted - distance) * 0.5);
                let walkable = &self.walkable;
                if let Some(a) = agents[slot].as_mut() {
                    a.position = walkable.slide(a.position, -push, a.radius);
                }
                if let Some(b) = agents[other].as_mut() {
                    b.position = walkable.slide(b.position, push, b.radius);
                }
            }
        }
    }
}

impl std::fmt::Debug for StepFrame<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepFrame")
            .field("tick", &self.tick)
            .field("dt", &self.dt)
            .field("slots", &self.agents.len())
            .finish_non_exhaustive()
    }
}

impl StepFrame<'_> {
    /// The new velocity of the agent in `slot`, from the state at the start of the step; `None`
    /// for a free slot or a far agent whose turn it is not.
    pub fn velocity(&self, slot: usize) -> Option<Vec2> {
        let settings = &self.solver.settings;
        let interval = settings.far_interval.max(1);
        let agent = self.agents.get(slot)?.as_ref()?;
        let moving = agent.band != Band::Far
            || (self.tick + slot as u64).is_multiple_of(u64::from(interval));
        if !moving {
            return None;
        }
        let preferred =
            preferred_velocity(agent, &self.solver.walkable, &self.solver.fields, settings);
        let near = self
            .neighbours
            .near(self.agents, slot, settings.max_neighbours);
        let step = if agent.band == Band::Far {
            self.dt * interval as f32
        } else {
            self.dt
        };
        Some(match agent.band {
            Band::Near => orca::choose(agent, &near, preferred, settings, step),
            Band::Mid | Band::Far => separate(agent, &near, preferred, settings),
        })
    }

    /// How many slots the step covers.
    pub fn len(&self) -> usize {
        self.agents.len()
    }

    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }
}

/// FNV-1a over every agent's slot, position and velocity bits, in slot order: the same agents
/// stepped the same way hash the same, wherever they are kept.
pub fn hash_agents<'a>(agents: impl IntoIterator<Item = (AgentId, &'a Agent)>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |word: u32| {
        for byte in word.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for (id, agent) in agents {
        eat(id);
        for value in [
            agent.position.x,
            agent.position.y,
            agent.velocity.x,
            agent.velocity.y,
        ] {
            eat(value.to_bits());
        }
    }
    hash
}

/// A crowd of agents on one walkable grid, kept in slots of its own.
#[derive(Debug, Clone)]
pub struct Crowd {
    pub solver: Solver,
    agents: Vec<Option<Agent>>,
    free: Vec<AgentId>,
}

impl Crowd {
    pub fn new(settings: CrowdSettings, walkable: Walkable) -> Self {
        Self {
            solver: Solver::new(settings, walkable),
            agents: Vec::new(),
            free: Vec::new(),
        }
    }

    pub fn settings(&self) -> &CrowdSettings {
        &self.solver.settings
    }

    /// The ground agents walk on.
    pub fn walkable(&self) -> &Walkable {
        self.solver.walkable()
    }

    /// Replaces the ground (a door shut, a bridge built), dropping the flow fields made on the
    /// old one.
    pub fn set_walkable(&mut self, walkable: Walkable) {
        self.solver.set_walkable(walkable);
    }

    /// Adds an agent at `position` walking to `goal`. Freed slots are reused lowest first.
    pub fn add(&mut self, position: Vec2, goal: Vec2) -> AgentId {
        let agent = self.solver.new_agent(position, goal);
        match self.free.pop() {
            Some(id) => {
                self.agents[id as usize] = Some(agent);
                id
            }
            None => {
                self.agents.push(Some(agent));
                (self.agents.len() - 1) as AgentId
            }
        }
    }

    /// Removes an agent. False if there was none.
    pub fn remove(&mut self, id: AgentId) -> bool {
        match self.agents.get_mut(id as usize) {
            Some(slot @ Some(_)) => {
                *slot = None;
                self.free.push(id);
                // Lowest first, whatever order they were freed in.
                self.free.sort_unstable_by(|a, b| b.cmp(a));
                true
            }
            _ => false,
        }
    }

    /// Sends an agent somewhere else.
    pub fn set_goal(&mut self, id: AgentId, goal: Vec2) -> bool {
        match self.agents.get_mut(id as usize).and_then(Option::as_mut) {
            Some(agent) => {
                agent.goal = goal;
                agent.arrived = false;
                true
            }
            None => false,
        }
    }

    pub fn agent(&self, id: AgentId) -> Option<&Agent> {
        self.agents.get(id as usize)?.as_ref()
    }

    /// Every agent with its id, in slot order.
    pub fn agents(&self) -> impl Iterator<Item = (AgentId, &Agent)> {
        self.agents
            .iter()
            .enumerate()
            .filter_map(|(id, agent)| Some((id as AgentId, agent.as_ref()?)))
    }

    /// How many agents there are.
    pub fn len(&self) -> usize {
        self.agents.iter().filter(|a| a.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Steps the crowd by `dt` seconds, with `observers` deciding the bands.
    pub fn step(&mut self, dt: f32, observers: &[Vec2]) {
        let Some(tick) = self.solver.begin_step(&mut self.agents, dt, observers) else {
            return;
        };
        // New velocities for everyone, in parallel, from the state at the start of the step.
        let velocities = {
            let frame = self.solver.frame(&self.agents, tick, dt);
            let slots: Vec<usize> = (0..frame.len()).collect();
            let chunks = ackee_core::tasks::par_chunks(&slots, 256, |_, chunk| {
                chunk
                    .iter()
                    .map(|&slot| frame.velocity(slot))
                    .collect::<Vec<Option<Vec2>>>()
            });
            chunks.into_iter().flatten().collect::<Vec<Option<Vec2>>>()
        };
        // Applied in slot order.
        self.solver.finish_step(&mut self.agents, &velocities, dt);
    }

    /// FNV-1a over every agent's slot, position and velocity bits: the same crowd stepped the
    /// same way hashes the same.
    pub fn hash(&self) -> u64 {
        hash_agents(self.agents())
    }
}

/// Where an agent wants to go this tick, at its full speed: along its goal's flow field, or
/// straight at the goal once it is in the goal's own cell.
fn preferred_velocity(
    agent: &Agent,
    walkable: &Walkable,
    fields: &BTreeMap<usize, FlowField>,
    settings: &CrowdSettings,
) -> Vec2 {
    let to_goal = agent.goal - agent.position;
    let distance = to_goal.length();
    if distance <= settings.arrive_distance {
        return Vec2::ZERO;
    }
    let field = walkable
        .cell_of(agent.goal)
        .and_then(|cell| fields.get(&cell));
    let direction = field
        .and_then(|field| field.direction_at(walkable, agent.position))
        .unwrap_or(to_goal / distance);
    // Slow down over the last metre before the goal's circle rather than overshooting it and
    // turning back: full speed from a metre out, and a third of it at the circle's edge.
    let slowing = settings.arrive_distance + SLOWING_DISTANCE;
    let speed = settings.max_speed * (distance / slowing).min(1.0);
    direction * speed
}

/// How far before an agent's goal's circle it starts to slow down, metres.
const SLOWING_DISTANCE: f32 = 1.0;

/// The mid and far bands' steering: the preferred velocity with a push away from neighbours
/// that are too close, held to the top speed.
fn separate(agent: &Agent, near: &[Agent], preferred: Vec2, settings: &CrowdSettings) -> Vec2 {
    let mut push = Vec2::ZERO;
    for other in near {
        let apart = agent.position - other.position;
        let distance = apart.length();
        let wanted = (agent.radius + other.radius) * 1.5;
        if distance < wanted && distance > 1e-6 {
            push += apart / distance * ((wanted - distance) / wanted);
        }
    }
    let velocity = preferred + push * settings.max_speed;
    let speed = velocity.length();
    if speed > settings.max_speed {
        velocity * (settings.max_speed / speed)
    } else {
        velocity
    }
}
