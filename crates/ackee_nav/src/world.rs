//! The navigation a running scene queries: the baked data, each agent type's filter, the
//! navigation version, links switched off by gameplay and the rebuilds it has asked for.

use std::collections::BTreeSet;
use std::sync::Mutex;

use glam::Vec3;

use crate::bake::{AgentNav, NavData};
use crate::config::{LinkDesc, MAX_AREAS, NavInput, QueryFilter};
use crate::query::{NavQuery, Path, RaycastHit};

/// A scene's navigation, as a world resource.
#[derive(Debug)]
pub struct NavWorld {
    /// What was baked.
    pub data: NavData,
    /// One per agent type, changeable at run time.
    pub filters: Vec<QueryFilter>,
    /// Area names, by id (empty for unnamed).
    pub area_names: Vec<String>,
    /// Bumped every time a tile is rebaked.
    pub version: u64,
    /// Regions gameplay asked to rebuild, served at one point in the frame.
    pub requests: Vec<(Vec3, Vec3)>,
    /// Links (by id) switched off by gameplay.
    pub disabled_links: BTreeSet<u64>,
    query: Mutex<NavQuery>,
}

impl NavWorld {
    /// Moves the navigation by `-delta` with the rest of the world (a floating origin's rebase,
    /// Phase 55c), and the regions waiting to be rebuilt with it.
    pub fn shift_origin(&mut self, delta: Vec3) {
        self.data.shift_origin(delta);
        for (min, max) in &mut self.requests {
            *min -= delta;
            *max -= delta;
        }
    }

    /// Navigation over `data`, whose meshes are already connected.
    pub fn new(data: NavData, filters: Vec<QueryFilter>, area_names: Vec<String>) -> Self {
        let mut filters = filters;
        filters.resize(data.agents.len(), QueryFilter::default());
        let mut world = Self {
            data,
            filters,
            area_names,
            version: 0,
            requests: Vec::new(),
            disabled_links: BTreeSet::new(),
            query: Mutex::new(NavQuery::new()),
        };
        world.apply_link_switches();
        world
    }

    /// The index of the agent type called `name`.
    pub fn agent_index(&self, name: &str) -> Option<usize> {
        self.data.agents.iter().position(|a| a.name == name)
    }

    /// The id of the area called `name`.
    pub fn area_id(&self, name: &str) -> Option<u8> {
        self.area_names
            .iter()
            .position(|n| !n.is_empty() && n == name)
            .filter(|&i| i < MAX_AREAS)
            .map(|i| i as u8)
    }

    /// How far a point may be from the mesh and still snap to it, for an agent type.
    pub fn snap_extents(&self, agent: usize) -> Vec3 {
        let a = &self.data.agents[agent];
        Vec3::new(
            (a.radius * 4.0).max(2.0),
            a.height.max(3.0),
            (a.radius * 4.0).max(2.0),
        )
    }

    /// A path for an agent type from `start` to `end`.
    pub fn find_path(&self, agent: usize, start: Vec3, end: Vec3) -> Option<Path> {
        let nav = self.data.navs.get(agent)?;
        match nav {
            AgentNav::Walk(mesh) => {
                let mut q = self.query.lock().unwrap_or_else(|e| e.into_inner());
                q.find_path(
                    mesh,
                    &self.filters[agent],
                    start,
                    end,
                    self.snap_extents(agent),
                )
            }
            AgentNav::Fly(grid) => grid.find_path(start, end, 20_000),
        }
    }

    /// The nearest point on the mesh (or the nearest free cell) within `extents` of `p`.
    pub fn nearest_point(&self, agent: usize, p: Vec3, extents: Vec3) -> Option<Vec3> {
        match self.data.navs.get(agent)? {
            AgentNav::Walk(mesh) => mesh
                .find_nearest(p, extents, Some(&self.filters[agent]))
                .map(|(_, p)| p),
            AgentNav::Fly(grid) => {
                let reach = (extents.max_element() / grid.cell).ceil().max(0.0) as i32;
                let c = grid.nearest_free(p, reach)?;
                if grid.cell_of(p) == c {
                    Some(p)
                } else {
                    Some(grid.centre(c))
                }
            }
        }
    }

    /// A random reachable point within `radius` of `center`, from `seed`.
    pub fn random_point(&self, agent: usize, center: Vec3, radius: f32, seed: u64) -> Option<Vec3> {
        match self.data.navs.get(agent)? {
            AgentNav::Walk(mesh) => {
                let filter = &self.filters[agent];
                let (start, _) =
                    mesh.find_nearest(center, self.snap_extents(agent), Some(filter))?;
                let mut q = self.query.lock().unwrap_or_else(|e| e.into_inner());
                q.random_point(mesh, filter, start, center, radius, seed)
            }
            AgentNav::Fly(grid) => grid.random_point(center, radius, seed),
        }
    }

    /// Walks the floor (or flies) from `start` towards `end`, stopping at the first wall.
    pub fn raycast(&self, agent: usize, start: Vec3, end: Vec3) -> Option<RaycastHit> {
        match self.data.navs.get(agent)? {
            AgentNav::Walk(mesh) => {
                let filter = &self.filters[agent];
                let (sref, spos) =
                    mesh.find_nearest(start, self.snap_extents(agent), Some(filter))?;
                let q = self.query.lock().unwrap_or_else(|e| e.into_inner());
                Some(q.raycast(mesh, filter, sref, spos, end))
            }
            AgentNav::Fly(grid) => {
                let len = (end - start).length();
                let steps = ((len / (grid.cell * 0.25)).ceil() as i32).max(1);
                let mut last = start;
                for k in 0..=steps {
                    let t = k as f32 / steps as f32;
                    let p = start + (end - start) * t;
                    if grid.is_solid(grid.cell_of(p)) {
                        return Some(RaycastHit {
                            hit: true,
                            t: (k.max(1) - 1) as f32 / steps as f32,
                            point: last,
                            normal: Vec3::ZERO,
                        });
                    }
                    last = p;
                }
                Some(RaycastHit {
                    hit: false,
                    t: 1.0,
                    point: end,
                    normal: Vec3::ZERO,
                })
            }
        }
    }

    /// The floor height nearest `p.y` under `p`.
    pub fn height(&self, agent: usize, p: Vec3) -> Option<f32> {
        match self.data.navs.get(agent)? {
            AgentNav::Walk(mesh) => {
                mesh.floor_height(p, self.data.agents[agent].height.max(2.0) * 2.0)
            }
            AgentNav::Fly(grid) => grid.floor_height(p),
        }
    }

    /// The link with that id (its entity's bits) as the navigation has it, and whether both its
    /// ends were joined to some walking agent's navigation, so that paths can take it. `None`
    /// when no walking agent type has a link with that id, and for 0, which every link the
    /// bake generated from a ledge carries.
    pub fn link(&self, id: u64) -> Option<(&LinkDesc, bool)> {
        if id == 0 {
            return None;
        }
        let mut found = None;
        for nav in &self.data.navs {
            let AgentNav::Walk(mesh) = nav else {
                continue;
            };
            let Some(index) = mesh.links.iter().position(|l| l.id == id) else {
                continue;
            };
            let joined = mesh.conns.iter().any(|c| c.link as usize == index);
            match found {
                // The first agent type that knows it says where it is; any that joined it
                // says it is joined.
                None => found = Some((&mesh.links[index], joined)),
                Some((link, false)) if joined => found = Some((link, true)),
                Some(_) => {}
            }
        }
        found
    }

    /// Switches a link on or off by its id. False when no agent type has a link with that id.
    pub fn set_link_enabled(&mut self, id: u64, enabled: bool) -> bool {
        let known = self.data.navs.iter().any(|n| match n {
            AgentNav::Walk(mesh) => mesh.links.iter().any(|l| l.id == id),
            AgentNav::Fly(_) => false,
        });
        if !known {
            return false;
        }
        if enabled {
            self.disabled_links.remove(&id);
        } else {
            self.disabled_links.insert(id);
        }
        self.apply_link_switches();
        true
    }

    fn apply_link_switches(&mut self) {
        for nav in &mut self.data.navs {
            if let AgentNav::Walk(mesh) = nav {
                for l in &mut mesh.links {
                    if l.id != 0 {
                        l.enabled = !self.disabled_links.contains(&l.id);
                    }
                }
            }
        }
    }

    /// Asks for the box to be rebuilt at the next rebuild point.
    pub fn request_rebuild(&mut self, min: Vec3, max: Vec3) {
        self.requests.push((min.min(max), min.max(max)));
    }

    /// The ground, in plan, the pending requests read ([`NavData::rebake_reach`] over each):
    /// what [`NavWorld::serve_requests`] needs of its input, and nothing more.
    pub fn requests_reach(&self) -> Option<(Vec3, Vec3)> {
        self.requests
            .iter()
            .filter_map(|&(min, max)| self.data.rebake_reach(min, max))
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }

    /// Rebuilds every requested box from `input`, in the order they were asked for, and clears
    /// the requests. Returns how many tiles were rebaked.
    pub fn serve_requests(&mut self, input: &NavInput) -> usize {
        let requests = std::mem::take(&mut self.requests);
        let mut count = 0;
        for (min, max) in requests {
            self.version += 1;
            count += self.data.rebake(input, min, max, self.version);
        }
        self.apply_link_switches();
        count
    }

    /// Whether an agent type's navigation under a path's points was rebaked after `version`
    /// (for a flyer, anywhere: its grid is rebuilt whole).
    pub fn path_stale(&self, agent: usize, points: &[Vec3], version: u64) -> bool {
        match self.data.navs.get(agent) {
            Some(AgentNav::Walk(mesh)) => mesh.changed_since(points, version),
            Some(AgentNav::Fly(grid)) => grid.version > version,
            None => false,
        }
    }
}
