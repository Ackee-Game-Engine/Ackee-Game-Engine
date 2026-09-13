//! Gameplay modules (C++ or Rust) in an [`App`].

use std::path::Path;

use ackee_core::Time;
pub use ackee_script_host::{ModuleId, ReloadReport, ScriptError, ScriptHost};

use crate::app::{App, Plugin};

/// Adds a [`ScriptHost`] resource and a system that ticks script components each
/// frame, reloading modules whose files changed when `hot_reload` is on.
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
        app.add_system(move |world| {
            let dt = world.resource::<Time>().map_or(0.0, Time::delta_secs);
            world.resource_scope::<ScriptHost, _>(|world, host| {
                if hot_reload {
                    host.poll_hot_reload(world);
                }
                host.update(world, dt);
            });
        });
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
