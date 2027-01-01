//! The game's files for gameplay (ABI 1.51, Phase 82): what `asset_read_text` and
//! `asset_generation` answer, so a module (and the engine's own layouts for graphs) reads a
//! `*.ui.ron` layout from the assets and reloads it when the editor's designer saves it.
//!
//! Files are read as every engine load reads them, through [`ackee_vfs`] under
//! [`GameAssets::root`]: from a mounted pack, or the disk. A file's generation is the number of
//! times it has been found changed: 1 the first time it is asked of, one more each time its
//! length or modification time on the disk differs from what was seen when it was last asked
//! of (a packed file never changes). The count is kept per world in [`AssetGenerations`], so a
//! game asks the disk only when gameplay asks.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use ackee_ecs::{Entity, World};
use ackee_scene::format::EntityDesc;
use ackee_script_host::{AssetApi, ScriptHost};

use crate::game::GameAssets;

/// Each asked-of file's generation and what was seen of it then: (length, modification time
/// in nanoseconds since 1970; 0 for a packed file).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AssetGenerations(pub HashMap<PathBuf, (u64, (u64, u128))>);

/// The bridge [`install`] gives a host.
#[derive(Debug, Default)]
pub struct EngineAssets;

/// Gives `host` the engine's answers to the asset calls.
pub fn install(host: &mut ScriptHost) {
    if host.asset_api().is_none() {
        host.set_asset_api(Some(Box::new(EngineAssets)));
    }
}

/// Where `path` (relative to the asset directory) is: under [`GameAssets::root`], or under the
/// working directory for a world without one.
fn resolve(world: &World, path: &str) -> PathBuf {
    match world.resource::<GameAssets>() {
        Some(assets) => assets.root.join(path),
        None => PathBuf::from(path),
    }
}

/// What is seen of a file now: its length and modification time; `None` when it is not there.
fn stamp(path: &std::path::Path) -> Option<(u64, u128)> {
    if ackee_vfs::is_packed(path) {
        return ackee_vfs::size(path).ok().map(|size| (size, 0));
    }
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some((meta.len(), modified))
}

/// The asset at `path`, read as the engine reads its files; `None` when it is not there.
pub fn read(world: &World, path: &str) -> Option<Vec<u8>> {
    let path = resolve(world, path);
    if !ackee_vfs::is_file(&path) {
        return None;
    }
    ackee_vfs::read(&path).ok()
}

/// The asset at `path`'s generation (see the module's description); 0 when it is not there.
pub fn generation(world: &mut World, path: &str) -> u64 {
    let path = resolve(world, path);
    let Some(now) = stamp(&path) else {
        return 0;
    };
    if world.resource::<AssetGenerations>().is_none() {
        world.insert_resource(AssetGenerations::default());
    }
    let seen = &mut world
        .resource_mut::<AssetGenerations>()
        .expect("inserted above")
        .0;
    let entry = seen.entry(path).or_insert((0, now));
    if entry.0 == 0 || entry.1 != now {
        *entry = (entry.0 + 1, now);
    }
    entry.0
}

impl AssetApi for EngineAssets {
    fn read(&self, world: &mut World, path: &str) -> Option<Vec<u8>> {
        read(world, path)
    }

    fn generation(&self, world: &mut World, path: &str) -> u64 {
        generation(world, path)
    }

    fn capture(
        &self,
        world: &World,
        host: &ScriptHost,
        entities: &[Entity],
    ) -> Option<Vec<EntityDesc>> {
        crate::content::capture(world, host, entities)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mounted source holding one file, as a pack does.
    #[derive(Debug)]
    struct Packed;

    impl ackee_vfs::Source for Packed {
        fn contains(&self, name: &str) -> bool {
            name == "ui/packed.ui.ron"
        }

        fn read(&self, name: &str) -> std::io::Result<Vec<u8>> {
            if self.contains(name) {
                Ok(b"(root: (kind: Overlay))".to_vec())
            } else {
                Err(std::io::ErrorKind::NotFound.into())
            }
        }
    }

    #[test]
    fn the_script_bridge_reads_text_assets_and_counts_their_changes() {
        let dir = std::env::temp_dir().join(format!("ackee-ui-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        let file = dir.join("ui/hud.ui.ron");
        std::fs::write(&file, "(root: (kind: Overlay))").unwrap();
        let mut host = ScriptHost::new();
        install(&mut host);
        let api = host.asset_api().expect("installed");
        let mut world = World::new();
        world.insert_resource(GameAssets {
            root: dir.clone(),
            scene: PathBuf::new(),
            save_dir: dir.join("saves"),
        });
        assert_eq!(
            api.read(&mut world, "ui/hud.ui.ron").as_deref(),
            Some(&b"(root: (kind: Overlay))"[..])
        );
        assert_eq!(api.read(&mut world, "ui/missing.ui.ron"), None);
        assert_eq!(
            api.read(&mut world, "ui"),
            None,
            "a directory is not an asset"
        );
        assert_eq!(api.generation(&mut world, "ui/missing.ui.ron"), 0);
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 1);
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 1, "unchanged");
        // The designer saves it.
        std::fs::write(&file, "(root: (kind: Overlay, children: []))").unwrap();
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 2);
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 2);
        // Gone, then back.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 0);
        std::fs::write(&file, "(root: (kind: Rect))").unwrap();
        assert_eq!(api.generation(&mut world, "ui/hud.ui.ron"), 3);
        // A packed file reads from its pack and never changes.
        let packed = dir.join("packed");
        ackee_vfs::mount_source(&packed, Packed);
        world.resource_mut::<GameAssets>().unwrap().root = packed.clone();
        assert_eq!(
            api.read(&mut world, "ui/packed.ui.ron").as_deref(),
            Some(&b"(root: (kind: Overlay))"[..])
        );
        assert_eq!(api.generation(&mut world, "ui/packed.ui.ron"), 1);
        assert_eq!(api.generation(&mut world, "ui/packed.ui.ron"), 1);
        ackee_vfs::unmount(&packed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
