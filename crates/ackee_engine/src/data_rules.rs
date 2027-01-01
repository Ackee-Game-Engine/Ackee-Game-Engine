//! A scene's rules file (ADR 0159): read when the scene loads, handed to the script host, which
//! checks each rule against the loaded modules, and read again when the file changes on disk.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ackee_ecs::World;
use ackee_scene::rules_file::RulesFile;
use ackee_script_host::ScriptHost;

/// The rules file the scene came with, for a save and for hot reload.
#[derive(Debug, Clone)]
struct SceneRulesFile {
    /// As the scene names it.
    path: String,
    file: PathBuf,
    modified: Option<SystemTime>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

fn read(file: &Path) -> Result<RulesFile, String> {
    ackee_vfs::read_to_string(file)
        .map_err(|e| e.to_string())
        .and_then(|text| RulesFile::parse(&text))
}

/// Gives the script host the rules of the file a scene names. A file that does not load is
/// logged and leaves the scene without them.
pub fn load_scene_file(world: &mut World, path: &str, asset_root: &Path) {
    let file = asset_root.join(path);
    let stamp = modified(&file);
    match read(&file) {
        Ok(rules) => set(world, path, &rules),
        Err(error) => {
            ackee_core::log::error!(%path, %error, "the scene's rules file did not load");
        }
    }
    world.insert_resource(SceneRulesFile {
        path: path.to_owned(),
        file,
        modified: stamp,
    });
}

fn set(world: &mut World, path: &str, rules: &RulesFile) {
    if world.resource::<ScriptHost>().is_some() {
        world.resource_scope::<ScriptHost, _>(|world, host| {
            host.set_data_rules(world, path, rules);
        });
    }
}

/// Takes the outgoing scene's rules out of the schedule.
pub fn clear(world: &mut World) {
    if world.remove_resource::<SceneRulesFile>().is_some()
        && world.resource::<ScriptHost>().is_some()
    {
        world.resource_scope::<ScriptHost, _>(|world, host| host.clear_data_rules(world));
    }
}

/// The path of the scene's rules file, which a save records.
pub fn scene_path(world: &World) -> Option<String> {
    world.resource::<SceneRulesFile>().map(|s| s.path.clone())
}

/// Reads the rules again if their file changed on disk. One that no longer reads is logged, and
/// the rules stay as they were.
pub fn reload_changed(world: &mut World) {
    let Some(scene) = world.resource_mut::<SceneRulesFile>() else {
        return;
    };
    let current = modified(&scene.file);
    if current.is_none() || current == scene.modified {
        return;
    }
    scene.modified = current;
    let scene = scene.clone();
    match read(&scene.file) {
        Ok(rules) => {
            set(world, &scene.path, &rules);
            ackee_core::log::info!(path = %scene.path, "hot reloaded the scene's rules");
        }
        Err(error) => {
            ackee_core::log::error!(path = %scene.path, %error, "the scene's rules file did not reload; its rules stay as they were");
        }
    }
}
