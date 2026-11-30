//! Gameplay modules (C++, Rust or graphs) in an [`App`].

use std::path::Path;

use ackee_core::{FixedTime, Time};
use ackee_ecs::World;
pub use ackee_script_host::{ModuleId, ReloadReport, ScriptError, ScriptHost};

use crate::app::{App, Plugin};
use crate::schedule::{Stage, system};

/// Adds a [`ScriptHost`] resource and systems that call script components' fixed-rate
/// and per-frame callbacks, reloading modules whose files changed when `hot_reload` is on.
#[derive(Debug, Clone, Copy)]
pub struct ScriptPlugin {
    pub hot_reload: bool,
}

impl Default for ScriptPlugin {
    fn default() -> Self {
        Self { hot_reload: true }
    }
}

impl Plugin for ScriptPlugin {
    fn build(&self, app: &mut App) {
        ackee_report::set_abi_minor(ackee_script_host::ffi::ACKEE_API_VERSION_MINOR);
        crate::character_api::ensure_script_host(app.world_mut());
        let hot_reload = self.hot_reload;
        app.add_system_to(
            Stage::FixedUpdate,
            system(|world: &mut World| {
                let step = world
                    .resource::<FixedTime>()
                    .map_or(0.0, FixedTime::step_secs);
                world.resource_scope::<ScriptHost, _>(|world, host| host.fixed_update(world, step));
            })
            .label(crate::game::labels::SCRIPTS_FIXED)
            .resource_mut::<crate::render::Renderer>(),
        );
        app.add_system_to(
            Stage::Update,
            system(move |world: &mut World| {
                let dt = world.resource::<Time>().map_or(0.0, Time::delta_secs);
                world.resource_scope::<ScriptHost, _>(|world, host| {
                    if hot_reload {
                        host.poll_hot_reload(world);
                    }
                    host.update(world, dt);
                });
            })
            .label(crate::game::labels::SCRIPTS)
            .resource_mut::<crate::render::Renderer>(),
        );
    }
}

impl App {
    /// Registers a gameplay module linked into the executable (adding the host if needed).
    /// It works like a loaded module but never hot reloads.
    ///
    /// # Safety
    /// `init` must be the module's entry point, linked into this program (see
    /// [`ScriptHost::register_static`]).
    #[expect(
        unsafe_code,
        reason = "registering a statically linked module trusts its entry point"
    )]
    pub unsafe fn register_static_module(
        &mut self,
        name: &str,
        init: ackee_script_host::ffi::AckeeModuleInitFn,
    ) -> Result<ModuleId, ScriptError> {
        crate::character_api::ensure_script_host(self.world_mut());
        self.schedule.publish_labels(&mut self.world);
        self.world_mut()
            .resource_scope::<ScriptHost, _>(|world, host| {
                // SAFETY: forwarded caller contract.
                unsafe { host.register_static(world, name, init) }
            })
    }

    /// Loads a gameplay module into the app's [`ScriptHost`] (adding the host if needed).
    pub fn load_module(&mut self, path: impl AsRef<Path>) -> Result<ModuleId, ScriptError> {
        crate::character_api::ensure_script_host(self.world_mut());
        // A module's systems name the schedule's labels; the host checks them against these.
        self.schedule.publish_labels(&mut self.world);
        self.world_mut()
            .resource_scope::<ScriptHost, _>(|world, host| host.load_module(world, path))
    }

    /// Loads a directory of graph assets as the module `name` (see [`load_graph_module`]).
    pub fn load_graph_module(
        &mut self,
        name: &str,
        dir: impl AsRef<Path>,
    ) -> Result<ModuleId, ScriptError> {
        load_graph_module(self.world_mut(), name, dir)
    }
}

/// Loads a directory of graph assets as the module `name` into the world's [`ScriptHost`]
/// (adding the host if needed). Graphs compile against the modules loaded so far and every
/// engine component (the [`EngineComponents`](ackee_scene::EngineComponents) resource is
/// added if missing), so load C++ and Rust modules first.
pub fn load_graph_module(
    world: &mut World,
    name: &str,
    dir: impl AsRef<Path>,
) -> Result<ModuleId, ScriptError> {
    crate::character_api::ensure_script_host(world);
    if world.resource::<ackee_scene::EngineComponents>().is_none() {
        world.insert_resource(crate::engine_components::engine_components());
    }
    world.resource_scope::<ScriptHost, _>(|world, host| host.load_graph_module(world, name, dir))
}
