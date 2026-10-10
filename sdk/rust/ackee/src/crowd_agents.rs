//! The agents of crowds that walk (ABI 1.48, Phase 67).
//!
//! A crowd with a `walk` section steps its members as agents: each walks to a goal, round the
//! blocked ground and the other agents, and is drawn as one of the crowd's members. Gameplay
//! adds agents, removes them, sends them places and reads them. An agent is named by its id,
//! which is its own until it is removed; a freed id is reused, lowest first, by the next agent
//! added. A removed agent's member stays standing where it was.
//!
//! Places are relative to the crowd's entity and on its ground: the y given to a call is
//! ignored, and the y read back is 0.
//!
//! On an engine older than 1.48 no entity is a walking crowd.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

/// One agent of a walking crowd, relative to the crowd's entity.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CrowdAgent {
    pub position: Vec3,
    /// Metres per second.
    pub velocity: Vec3,
    pub goal: Vec3,
    /// Whether it has arrived at its goal.
    pub arrived: bool,
    /// How far it is from the camera, which sets how often it steers: 0 near, 1 mid, 2 far.
    pub band: u32,
}

fn raw(value: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: value.x,
        y: value.y,
        z: value.z,
    }
}

fn vec(value: AckeeVec3) -> Vec3 {
    Vec3::new(value.x, value.y, value.z)
}

impl Context<'_> {
    /// Whether the engine has walking crowds' agents (ABI 1.48).
    pub fn has_crowd_agents(&self) -> bool {
        self.api().abi_minor >= ACKEE_CROWD_AGENTS_MINOR
    }

    /// How many agents a walking crowd has; 0 for an entity that is not one.
    pub fn crowd_agent_count(&self, crowd: Entity) -> u32 {
        if !self.has_crowd_agents() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().crowd_agent_count)(self.raw.host, crowd.0) }
    }

    /// How many of a walking crowd's agents have arrived at their goals.
    pub fn crowd_arrived_count(&self, crowd: Entity) -> u32 {
        if !self.has_crowd_agents() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().crowd_arrived_count)(self.raw.host, crowd.0) }
    }

    /// Adds an agent at `at` walking to `goal`; its id. `None` for an entity that is not a
    /// walking crowd.
    pub fn add_crowd_agent(&mut self, crowd: Entity, at: Vec3, goal: Vec3) -> Option<u32> {
        if !self.has_crowd_agents() {
            return None;
        }
        let (at, goal) = (raw(at), raw(goal));
        // SAFETY: both places are readable for the call.
        let agent = unsafe { (self.api().crowd_agent_add)(self.raw.host, crowd.0, &at, &goal) };
        (agent != ACKEE_NO_CROWD_AGENT).then_some(agent)
    }

    /// Removes an agent. False for an id that is not one of the crowd's agents.
    pub fn remove_crowd_agent(&mut self, crowd: Entity, agent: u32) -> bool {
        // SAFETY: a plain call.
        self.has_crowd_agents()
            && unsafe { (self.api().crowd_agent_remove)(self.raw.host, crowd.0, agent) }
    }

    /// Sends an agent to a new goal; it walks again even if it had arrived. False for an id
    /// that is not one of the crowd's agents.
    pub fn set_crowd_agent_goal(&mut self, crowd: Entity, agent: u32, goal: Vec3) -> bool {
        let goal = raw(goal);
        // SAFETY: `goal` is readable for the call.
        self.has_crowd_agents()
            && unsafe { (self.api().crowd_agent_set_goal)(self.raw.host, crowd.0, agent, &goal) }
    }

    /// An agent of a walking crowd.
    pub fn crowd_agent(&self, crowd: Entity, agent: u32) -> Option<CrowdAgent> {
        if !self.has_crowd_agents() {
            return None;
        }
        let mut out = AckeeCrowdAgent::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().crowd_agent)(self.raw.host, crowd.0, agent, &mut out) };
        found.then(|| CrowdAgent {
            position: vec(out.position),
            velocity: vec(out.velocity),
            goal: vec(out.goal),
            arrived: out.arrived != 0,
            band: out.band,
        })
    }
}
