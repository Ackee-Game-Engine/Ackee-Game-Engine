//! Baking and querying the scene's navigation in the editor (Phase 27).
//!
//! The editor's world holds the scene the way the player's does — every entity attached with
//! its colliders and meshes — so the bake collects from it with the engine's own
//! [`collect_input`] and the file it writes beside the scene is the one the player would bake,
//! byte for byte. A bake is not an edit: nothing goes into the undo history, and the scene
//! itself does not change. Collecting the input happens on the caller's thread (it reads the
//! world); the bake itself runs on a thread of its own, so the editor stays live.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ackee_engine::core::math::Vec3;
use ackee_engine::nav::{AgentNav, NavData, NavInput, NavWorld, Path, RaycastHit};
use ackee_engine::navigation::{
    NavigationSettings, agent_types, area_names, bake_settings, collect_input, filters,
    nav_file_for,
};
use ackee_engine::scene::navigation::NavigationDesc;

use crate::Editor;

/// What a bake made.
#[derive(Debug, Clone, PartialEq)]
pub struct NavBakeSummary {
    /// Per agent type: its name, its polygons (zero for a flyer) and its tiles.
    pub agents: Vec<(String, usize, usize)>,
    /// How long the bake took, collecting included.
    pub millis: f64,
    /// Where the file was written, when the scene has a path.
    pub file: Option<PathBuf>,
    /// The file's size.
    pub bytes: usize,
    /// The hash of the baked bytes.
    pub hash: u64,
}

/// A bake running on its own thread.
#[derive(Debug)]
pub struct NavBakeJob {
    receiver: Receiver<NavData>,
    input: NavInput,
    desc: NavigationDesc,
    started: std::time::Instant,
    done: Option<NavData>,
}

impl NavBakeJob {
    /// The bake's result once it is ready. Nothing is installed until
    /// [`Editor::finish_navigation_bake`] takes it.
    pub fn poll(&mut self) -> bool {
        if self.done.is_some() {
            return true;
        }
        match self.receiver.try_recv() {
            Ok(data) => {
                self.done = Some(data);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => true,
        }
    }

    /// Waits for the bake.
    pub fn wait(&mut self) {
        if self.done.is_none()
            && let Ok(data) = self.receiver.recv()
        {
            self.done = Some(data);
        }
    }
}

fn summary(data: &NavData) -> Vec<(String, usize, usize)> {
    data.agents
        .iter()
        .zip(&data.navs)
        .map(|(agent, nav)| match nav {
            AgentNav::Walk(mesh) => (agent.name.clone(), mesh.poly_count(), mesh.tiles.len()),
            AgentNav::Fly(_) => (agent.name.clone(), 0, 0),
        })
        .collect()
}

impl Editor {
    /// The scene's navigation section, if it has one.
    pub fn navigation_desc(&self) -> Option<&NavigationDesc> {
        self.document().environment.navigation.as_ref()
    }

    /// The baked navigation the editor is showing, if it has baked one.
    pub fn navigation(&self) -> Option<&NavWorld> {
        self.world().resource::<NavWorld>()
    }

    /// Collects the scene's input and starts baking it on a thread of its own.
    pub fn start_navigation_bake(&mut self) -> Result<NavBakeJob, String> {
        let desc = self
            .navigation_desc()
            .cloned()
            .ok_or("the scene has no navigation section (environment.navigation)")?;
        let started = std::time::Instant::now();
        let input = collect_input(self.world_mut(), &desc);
        let settings = bake_settings(&desc, &input);
        let agents = agent_types(&desc);
        let (sender, receiver) = channel();
        let thread_input = input.clone();
        std::thread::Builder::new()
            .name("ackee-nav-bake".into())
            .spawn(move || {
                let data = ackee_engine::nav::bake(&thread_input, &settings, &agents);
                let _ = sender.send(data);
            })
            .map_err(|error| format!("cannot start the bake: {error}"))?;
        Ok(NavBakeJob {
            receiver,
            input,
            desc,
            started,
            done: None,
        })
    }

    /// Installs a finished bake: the editor's queries and overlay use it from now on, and the
    /// file is written beside the scene (when the scene has been saved somewhere).
    pub fn finish_navigation_bake(
        &mut self,
        mut job: NavBakeJob,
    ) -> Result<NavBakeSummary, String> {
        job.wait();
        let data = job.done.take().ok_or("the bake stopped without a result")?;
        let bytes = ackee_engine::nav::format::write(&data);
        let file = self.scene_path().map(nav_file_for);
        if let Some(file) = &file {
            std::fs::write(file, &bytes)
                .map_err(|error| format!("cannot write `{}`: {error}", file.display()))?;
        }
        let mut hasher = ackee_engine::nav::config::Fnv::default();
        hasher.bytes(&bytes);
        let agents = summary(&data);
        let mut data = data;
        data.connect(&job.input);
        let world = self.world_mut();
        world.insert_resource(NavWorld::new(
            data,
            filters(&job.desc),
            area_names(&job.desc),
        ));
        world.insert_resource(NavigationSettings(job.desc.clone()));
        Ok(NavBakeSummary {
            agents,
            millis: job.started.elapsed().as_secs_f64() * 1000.0,
            file,
            bytes: bytes.len(),
            hash: hasher.0,
        })
    }

    /// Bakes and installs, waiting for it.
    pub fn bake_navigation(&mut self) -> Result<NavBakeSummary, String> {
        let job = self.start_navigation_bake()?;
        self.finish_navigation_bake(job)
    }

    /// The editor's navigation, baked first if it has none yet.
    fn baked_navigation(&mut self) -> Result<&NavWorld, String> {
        if self.navigation().is_none() {
            self.bake_navigation()?;
        }
        self.navigation()
            .ok_or_else(|| "the navigation did not bake".to_owned())
    }

    fn agent_index(&mut self, agent: &str) -> Result<usize, String> {
        let nav = self.baked_navigation()?;
        nav.agent_index(agent).ok_or_else(|| {
            let names: Vec<&str> = nav.data.agents.iter().map(|a| a.name.as_str()).collect();
            format!(
                "no agent type `{agent}`; the scene has {}",
                names.join(", ")
            )
        })
    }

    /// A path for an agent type, as the game would find it.
    pub fn nav_path(&mut self, agent: &str, from: Vec3, to: Vec3) -> Result<Option<Path>, String> {
        let index = self.agent_index(agent)?;
        Ok(self.baked_navigation()?.find_path(index, from, to))
    }

    /// The nearest point on an agent type's mesh.
    pub fn nav_nearest(
        &mut self,
        agent: &str,
        point: Vec3,
        extents: Vec3,
    ) -> Result<Option<Vec3>, String> {
        let index = self.agent_index(agent)?;
        Ok(self
            .baked_navigation()?
            .nearest_point(index, point, extents))
    }

    /// The floor height under a point.
    pub fn nav_height(&mut self, agent: &str, point: Vec3) -> Result<Option<f32>, String> {
        let index = self.agent_index(agent)?;
        Ok(self.baked_navigation()?.height(index, point))
    }

    /// A walk along the floor from one point towards another.
    pub fn nav_raycast(
        &mut self,
        agent: &str,
        from: Vec3,
        to: Vec3,
    ) -> Result<Option<RaycastHit>, String> {
        let index = self.agent_index(agent)?;
        Ok(self.baked_navigation()?.raycast(index, from, to))
    }

    /// A seeded random reachable point near another.
    pub fn nav_random_point(
        &mut self,
        agent: &str,
        center: Vec3,
        radius: f32,
        seed: u64,
    ) -> Result<Option<Vec3>, String> {
        let index = self.agent_index(agent)?;
        Ok(self
            .baked_navigation()?
            .random_point(index, center, radius, seed))
    }
}
