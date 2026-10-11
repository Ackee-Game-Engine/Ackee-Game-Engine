//! Baking every agent type's navigation for a scene, and rebaking parts of it.

use glam::Vec3;

use crate::config::{AgentType, BakeSettings, NavInput, input_hash};
use crate::fly::FlyGrid;
use crate::navmesh::NavMesh;
use crate::tile::{
    AgentCells, NavTile, bake_tile, tile_counts, tile_triangles, tile_triangles_where,
};

/// One agent type's navigation.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // a handful per scene, never moved in a loop
pub enum AgentNav {
    /// A walking agent's mesh.
    Walk(NavMesh),
    /// A flying agent's grid.
    Fly(FlyGrid),
}

/// Everything baked for a scene: one navigation per agent type.
#[derive(Debug, Clone)]
pub struct NavData {
    /// The hash of the input it was baked from.
    pub input_hash: u64,
    /// The settings it was baked with.
    pub settings: BakeSettings,
    /// The agent types, in the scene's order.
    pub agents: Vec<AgentType>,
    /// One per agent type.
    pub navs: Vec<AgentNav>,
}

fn margin(settings: &BakeSettings, agents: &[AgentType]) -> i32 {
    agents
        .iter()
        .filter(|a| !a.fly)
        .map(|a| AgentCells::of(a, settings).border)
        .max()
        .unwrap_or(0)
}

/// Bakes every agent type. Tiles bake on the worker pool and come back in tile order, so the
/// result is the same on any number of threads.
pub fn bake(input: &NavInput, settings: &BakeSettings, agents: &[AgentType]) -> NavData {
    let lists = tile_triangles(input, settings, margin(settings, agents));
    let (tw, td) = tile_counts(settings);
    let mut jobs = Vec::new();
    for (a, agent) in agents.iter().enumerate() {
        if agent.fly {
            jobs.push((a, -1));
        } else {
            for t in 0..tw * td {
                jobs.push((a, t));
            }
        }
    }
    enum Out {
        Tile(NavTile),
        Fly(FlyGrid),
    }
    let results = ackee_core::tasks::par_map(jobs, |(a, t)| {
        let agent = &agents[a];
        if t < 0 {
            Out::Fly(FlyGrid::build(input, settings, agent))
        } else {
            Out::Tile(bake_tile(
                input,
                &lists[t as usize],
                agent,
                settings,
                t % tw,
                t / tw,
            ))
        }
    });
    let mut results = results.into_iter();
    let mut navs = Vec::with_capacity(agents.len());
    for (a, agent) in agents.iter().enumerate() {
        if agent.fly {
            match results.next() {
                Some(Out::Fly(grid)) => navs.push(AgentNav::Fly(grid)),
                _ => unreachable!("a flyer's job is its grid"),
            }
        } else {
            let tiles: Vec<NavTile> = (0..tw * td)
                .map(|_| match results.next() {
                    Some(Out::Tile(tile)) => tile,
                    _ => unreachable!("a walker's jobs are its tiles"),
                })
                .collect();
            let mut mesh = NavMesh::new(agent.clone(), a as u32, settings.clone(), tiles);
            mesh.connect(&input.links);
            navs.push(AgentNav::Walk(mesh));
        }
    }
    NavData {
        input_hash: input_hash(input, settings, agents),
        settings: settings.clone(),
        agents: agents.to_vec(),
        navs,
    }
}

impl NavData {
    /// Moves every agent's navigation by `-delta` with the rest of the world (a floating
    /// origin's rebase, Phase 55c).
    pub fn shift_origin(&mut self, delta: Vec3) {
        self.settings.bounds_min -= delta;
        self.settings.bounds_max -= delta;
        for nav in &mut self.navs {
            match nav {
                AgentNav::Walk(mesh) => mesh.shift_origin(delta),
                AgentNav::Fly(grid) => grid.shift_origin(delta),
            }
        }
    }

    /// Relinks every mesh to the scene's links (after loading, or when the links change).
    pub fn connect(&mut self, input: &NavInput) {
        for nav in &mut self.navs {
            if let AgentNav::Walk(mesh) = nav {
                mesh.connect(&input.links);
            }
        }
    }

    /// The ground, in plan, a [`NavData::rebake`] of the box reads: every tile it rebakes with
    /// the border its triangles are gathered from, and a flying agent's columns a cell beyond
    /// the box. Input wholly outside it changes nothing the rebake makes, so a caller may hand
    /// `rebake` only the triangles that reach into it (y is unbounded). `None` for a box no
    /// tile and no grid is under.
    pub fn rebake_reach(&self, min: Vec3, max: Vec3) -> Option<(Vec3, Vec3)> {
        let settings = &self.settings;
        // A cell more than the margin: a triangle is binned by the cells its bounds fall in.
        let border = (margin(settings, &self.agents) + 1) as f32 * settings.cell_size;
        let mut reach: Option<(Vec3, Vec3)> = None;
        let mut cover = |lo: Vec3, hi: Vec3| {
            reach = Some(match reach {
                Some((a, b)) => (a.min(lo), b.max(hi)),
                None => (lo, hi),
            });
        };
        for (a, nav) in self.navs.iter().enumerate() {
            match nav {
                AgentNav::Walk(mesh) => {
                    let pad = Vec3::new(1.0, 0.0, 1.0)
                        * (AgentCells::of(&self.agents[a], settings).border as f32
                            * settings.cell_size);
                    let size = mesh.tile_world_size();
                    for t in mesh.tiles_in(min - pad, max + pad) {
                        let (tx, tz) = (t as i32 % mesh.tiles_x, t as i32 / mesh.tiles_x);
                        let lo = settings.bounds_min
                            + Vec3::new(tx as f32 * size - border, 0.0, tz as f32 * size - border);
                        let hi = lo + Vec3::new(size + 2.0 * border, 0.0, size + 2.0 * border);
                        cover(lo, hi);
                    }
                }
                AgentNav::Fly(grid) => {
                    let pad = Vec3::new(1.0, 0.0, 1.0) * grid.cell;
                    cover(min - pad, max + pad);
                }
            }
        }
        reach.map(|(lo, hi)| {
            (
                Vec3::new(lo.x, f32::NEG_INFINITY, lo.z),
                Vec3::new(hi.x, f32::INFINITY, hi.z),
            )
        })
    }

    /// Rebakes, for every agent type, the tiles whose baked area (with its border) overlaps the
    /// box, from `input` as it is now, and stamps them with `version`. Returns how many tiles
    /// were rebaked.
    pub fn rebake(&mut self, input: &NavInput, min: Vec3, max: Vec3, version: u64) -> usize {
        let settings = self.settings.clone();
        let (tw, td) = tile_counts(&settings);
        let mut jobs = Vec::new();
        for (a, nav) in self.navs.iter().enumerate() {
            if let AgentNav::Walk(mesh) = nav {
                let pad = Vec3::new(1.0, 0.0, 1.0)
                    * (AgentCells::of(&self.agents[a], &settings).border as f32
                        * settings.cell_size);
                for t in mesh.tiles_in(min - pad, max + pad) {
                    jobs.push((a, t as i32));
                }
            }
        }
        let mut wanted = vec![false; (tw * td).max(0) as usize];
        for &(_, t) in &jobs {
            wanted[t as usize] = true;
        }
        let lists = {
            let _scope = ackee_core::profile::scope("nav rebake triangles");
            tile_triangles_where(input, &settings, margin(&settings, &self.agents), |t| {
                wanted[t]
            })
        };
        let tiles_scope = ackee_core::profile::scope("nav rebake tiles");
        let agents = &self.agents;
        let tiles = ackee_core::tasks::par_map(jobs.clone(), |(a, t)| {
            bake_tile(
                input,
                &lists[t as usize],
                &agents[a],
                &settings,
                t % tw,
                t / tw,
            )
        });
        drop(tiles_scope);
        let _scope = ackee_core::profile::scope("nav rebake connect");
        let count = tiles.len();
        for ((a, t), tile) in jobs.into_iter().zip(tiles) {
            if let AgentNav::Walk(mesh) = &mut self.navs[a] {
                mesh.tiles[t as usize] = tile;
                mesh.versions[t as usize] = version;
            }
        }
        for nav in &mut self.navs {
            match nav {
                AgentNav::Walk(mesh) => mesh.connect(&input.links),
                AgentNav::Fly(grid) => {
                    // Its columns over the region, a cell wider.
                    let pad = Vec3::new(1.0, 0.0, 1.0) * grid.cell;
                    grid.rebuild_region(input, min - pad, max + pad);
                    grid.version = version;
                }
            }
        }
        count
    }

    /// The baked bytes' hash (the golden value tests compare).
    pub fn hash(&self) -> u64 {
        let mut h = crate::config::Fnv::default();
        h.bytes(&crate::format::write(self));
        h.0
    }
}
