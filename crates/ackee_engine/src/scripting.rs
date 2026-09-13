//! Gameplay modules (C++ or Rust) in an [`App`].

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
        if app.world().resource::<ScriptHost>().is_none() {
            app.world_mut().insert_resource(ScriptHost::new());
        }
        let hot_reload = self.hot_reload;
        app.add_system_to(
            Stage::FixedUpdate,
            system(|world: &mut World| {
                let step = world
                    .resource::<FixedTime>()
                    .map_or(0.0, FixedTime::step_secs);
                world.resource_scope::<ScriptHost, _>(|world, host| host.fixed_update(world, step));
            })
            .label(crate::game::labels::SCRIPTS_FIXED),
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
            .label(crate::game::labels::SCRIPTS),
        );
    }
}

impl App {
    /// Loads a gameplay module into the app's [`ScriptHost`] (adding the host if needed).
    pub fn load_module(&mut self, path: impl AsRef<Path>) -> Result<ModuleId, ScriptError> {
        if self.world().resource::<ScriptHost>().is_none() {
            self.world_mut().insert_resource(ScriptHost::new());
        }
        self.world_mut()
            .resource_scope::<ScriptHost, _>(|world, host| host.load_module(world, path))
    }
}
