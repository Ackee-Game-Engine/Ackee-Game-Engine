//! ABI 1.64 engine functions (ADR 0165): packages of players' content, saved, checked, used and
//! shared through the store's Workshop.
//!
//! The player's own are files in `content/` beside the save slots; the Workshop's are wherever the
//! store put them, and are called `workshop-<item>`. Either way a package is opened once, checked
//! (`ackee_content`) and, when nothing is wrong, that same open file is mounted under
//! `user/<name>/`: what was checked is what is used.

use std::collections::BTreeSet;
use std::path::PathBuf;

use ackee_abi_core::{OptOut, SliceOut, TextOut, Texts};
use ackee_content::{Installed, Manifest, Rules};
use ackee_ecs::{Entity, World};
use ackee_platform_services::{WorkshopState, WorkshopUpload};
use ackee_scene::format::EntityDesc;
use ackee_scene::{AssetRoot, SaveDir};
use ackee_script_api::*;
use ackee_vfs::Pack;
use ackee_vfs::pack::normalize_name;

use crate::api::HostState;
use crate::api_storefront::services;
use crate::from_abi_entity;

/// What the Workshop's packages are called: this and the item's number.
const WORKSHOP: &str = "workshop-";
/// The package in a Workshop item's folder.
const ITEM_FILE: &str = "content.ackpak";
/// The game's own text in a package, and the most of it there is.
const DATA: &str = "data.txt";
const DATA_SIZE: u64 = 64 * 1024 * 1024;

/// The packages last found and those in use (a resource).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorldContent {
    found: Vec<String>,
    used: BTreeSet<String>,
}

fn content(world: &mut World) -> &mut WorldContent {
    if world.resource::<WorldContent>().is_none() {
        world.insert_resource(WorldContent::default());
    }
    (world.resource_mut::<WorldContent>()).expect("inserted above")
}

fn folder(world: &World) -> Option<PathBuf> {
    Some(world.resource::<SaveDir>()?.0.join("content"))
}

/// The folder a package's files are under, relative to the assets.
fn mounted_at(name: &str) -> String {
    format!("user/{name}")
}

/// Whether a package of the player's may be called that.
fn is_own(name: &str) -> bool {
    ackee_content::is_name(name) && !name.starts_with(WORKSHOP)
}

fn file(world: &mut World, name: &str) -> Option<PathBuf> {
    if let Some(item) = name.strip_prefix(WORKSHOP) {
        let item: u64 = item.parse().ok()?;
        let found = (services(world).backend.workshop_items().into_iter())
            .find(|found| found.item == item && found.installed)?;
        return Some(found.folder?.join(ITEM_FILE));
    }
    is_own(name)
        .then(|| folder(world))?
        .map(|folder| folder.join(format!("{name}.ackpak")))
}

fn open(world: &mut World, name: &str) -> Result<Pack, String> {
    let path = file(world, name).ok_or("there is no such package")?;
    Pack::open(path).map_err(|e| format!("it cannot be read: {e}"))
}

/// What is wrong with a package by the rules in an asset.
fn problems(world: &World, pack: &Pack, rules: &str) -> Result<Vec<String>, String> {
    let root = (world.resource::<AssetRoot>()).map_or_else(PathBuf::new, |root| root.0.clone());
    let rules: Rules = if rules.is_empty() {
        Rules::default()
    } else {
        if normalize_name(rules).as_deref() != Some(rules) {
            return Err(format!("`{rules}` is not an asset"));
        }
        Rules::read(&root.join(rules))
            .map_err(|e| format!("the rules `{rules}` cannot be read: {e}"))?
    };
    Ok(ackee_content::check(pack, &rules, &|asset| {
        normalize_name(asset).is_some_and(|name| ackee_vfs::is_file(root.join(name)))
    }))
}

pub(crate) fn content_save(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    details: Texts<'_>,
    data: Option<&str>,
    entities: &[AckeeEntity],
) -> bool {
    let Some(path) = is_own(name).then(|| folder(world)).flatten() else {
        ackee_core::log::error!(name, "a package cannot be called that");
        return false;
    };
    let entities: Vec<Entity> = entities.iter().map(|e| from_abi_entity(*e)).collect();
    let mut all = entities.clone();
    while let Some(entity) = all.pop() {
        if state.is_running(entity) {
            ackee_core::log::error!(
                name,
                "an entity cannot be saved by a callback of its own: call from another's"
            );
            return false;
        }
        all.extend(ackee_scene::hierarchy::children(world, entity));
    }
    let captured =
        (state.script_host()).and_then(|host| host.asset_api()?.capture(world, host, &entities));
    let Some(children) = captured else {
        ackee_core::log::error!(
            name,
            "an entity to save is not there, or is not the scene's"
        );
        return false;
    };
    let detail = |field: u32| {
        let text = details.get(field as usize).unwrap_or_default();
        text.to_owned()
    };
    let main = EntityDesc {
        name: Some(detail(ACKEE_CONTENT_TITLE)),
        children,
        ..Default::default()
    };
    let manifest = Manifest {
        title: detail(ACKEE_CONTENT_TITLE),
        kind: detail(ACKEE_CONTENT_KIND),
        version: detail(ACKEE_CONTENT_VERSION),
        author: detail(ACKEE_CONTENT_AUTHOR),
        description: detail(ACKEE_CONTENT_DESCRIPTION),
        ..Default::default()
    };
    let mut files = vec![ackee_content::main_file(&main)];
    files.extend(data.map(|data| (DATA.to_owned(), data.as_bytes().to_vec())));
    match ackee_content::write(&path.join(format!("{name}.ackpak")), &manifest, files) {
        Ok(()) => {
            ackee_core::log::info!(name, entities = entities.len(), "content saved");
            true
        }
        Err(error) => {
            ackee_core::log::error!(name, %error, "content could not be saved");
            false
        }
    }
}

pub(crate) fn content_validate(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    rules: &str,
    out: TextOut<'_>,
) -> i32 {
    match open(world, name).and_then(|pack| problems(world, &pack, rules)) {
        Ok(problems) => {
            out.put(&problems.join("\n"));
            i32::try_from(problems.len()).unwrap_or(i32::MAX)
        }
        Err(error) => {
            out.put(&error);
            -1
        }
    }
}

pub(crate) fn content_use(_: &mut HostState, world: &mut World, name: &str, rules: &str) -> bool {
    let checked = open(world, name).and_then(|pack| {
        let problems = problems(world, &pack, rules)?;
        match problems.is_empty() {
            true => Ok(pack),
            false => Err(problems.join("; ")),
        }
    });
    let pack = match checked {
        Ok(pack) => pack,
        Err(error) => {
            ackee_core::log::warn!(name, %error, "content is not used");
            return false;
        }
    };
    let folder = mounted_at(name);
    let root = (world.resource::<AssetRoot>()).map_or_else(PathBuf::new, |root| root.0.clone());
    let at = root.join(&folder);
    ackee_vfs::unmount(&at);
    ackee_vfs::mount_source(at, Installed::new(pack, &folder));
    content(world).used.insert(name.to_owned());
    forget(world, &folder);
    true
}

/// What was read from files of a package that others take the place of.
fn forget(world: &mut World, folder: &str) {
    let folder = format!("{folder}/");
    crate::api_assembly::forget_files(world, &folder);
    crate::api_dynamics::forget_files(world, &folder);
    crate::api_livery::forget_files(world, &folder);
}

fn release(world: &mut World, name: &str) -> bool {
    if !content(world).used.remove(name) {
        return false;
    }
    let root = (world.resource::<AssetRoot>()).map_or_else(PathBuf::new, |root| root.0.clone());
    ackee_vfs::unmount(root.join(mounted_at(name)));
    forget(world, &mounted_at(name));
    true
}

pub(crate) fn content_release(_: &mut HostState, world: &mut World, name: &str) -> bool {
    release(world, name)
}

pub(crate) fn content_delete(_: &mut HostState, world: &mut World, name: &str) -> bool {
    let Some(path) = is_own(name).then(|| file(world, name)).flatten() else {
        return false;
    };
    release(world, name);
    std::fs::remove_file(path).is_ok()
}

pub(crate) fn content_count(_: &mut HostState, world: &mut World) -> u32 {
    let mut found: Vec<String> = (folder(world).and_then(|f| std::fs::read_dir(f).ok()))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| Some(name.strip_suffix(".ackpak")?.to_owned()))
        .filter(|name| is_own(name))
        .collect();
    let items = services(world).backend.workshop_items();
    found.extend(
        (items.into_iter())
            .filter(|item| item.installed)
            .filter(|item| (item.folder.as_ref()).is_some_and(|f| f.join(ITEM_FILE).is_file()))
            .map(|item| format!("{WORKSHOP}{}", item.item)),
    );
    found.sort();
    let count = found.len() as u32;
    content(world).found = found;
    count
}

pub(crate) fn content_name(
    _: &mut HostState,
    world: &mut World,
    index: u32,
    out: TextOut<'_>,
) -> usize {
    (world.resource::<WorldContent>())
        .and_then(|content| content.found.get(index as usize))
        .map_or(0, |name| out.put(name))
}

pub(crate) fn content_text(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    field: u32,
    out: TextOut<'_>,
) -> usize {
    let Ok(pack) = open(world, name) else {
        return 0;
    };
    let text = match field {
        ACKEE_CONTENT_HASH => Some(format!("{:016x}", ackee_content::hash(&pack))),
        ACKEE_CONTENT_DATA => (pack.entry(DATA).filter(|entry| entry.size <= DATA_SIZE))
            .and_then(|_| pack.read(DATA).ok().flatten())
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        _ => ackee_content::manifest(&pack).ok().and_then(|manifest| {
            Some(match field {
                ACKEE_CONTENT_TITLE => manifest.title,
                ACKEE_CONTENT_KIND => manifest.kind,
                ACKEE_CONTENT_VERSION => manifest.version,
                ACKEE_CONTENT_AUTHOR => manifest.author,
                ACKEE_CONTENT_DESCRIPTION => manifest.description,
                ACKEE_CONTENT_PREFAB => format!("{}/{}", mounted_at(name), manifest.main),
                _ => return None,
            })
        }),
    };
    text.map_or(0, |text| out.put(&text))
}

// ----- The Workshop ---------------------------------------------------------------------------

pub(crate) fn workshop_publish(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    item: u64,
    visibility: u32,
    note: &str,
) -> bool {
    if !is_own(name) || visibility > ACKEE_WORKSHOP_PRIVATE {
        return false;
    }
    // One at a time: the store is still reading the last one's folder.
    let status = services(world).backend.workshop_status();
    if status.is_none_or(|status| status.state == WorkshopState::Working) {
        return false;
    }
    let sent = (|| -> Result<bool, String> {
        let pack = open(world, name)?;
        let manifest = ackee_content::manifest(&pack).map_err(|e| e.to_string())?;
        let from = file(world, name).ok_or("there is no such package")?;
        // A folder with nothing else in it, which is what the store takes.
        let staged = (folder(world).ok_or("the game keeps no saves")?).join(".upload");
        let copied = std::fs::create_dir_all(&staged)
            .and_then(|()| std::fs::copy(&from, staged.join(ITEM_FILE)));
        copied.map_err(|e| format!("it cannot be copied: {e}"))?;
        let upload = WorkshopUpload {
            item,
            folder: staged,
            title: manifest.title,
            description: manifest.description,
            tags: (!manifest.kind.is_empty())
                .then_some(manifest.kind)
                .into_iter()
                .collect(),
            visibility,
            note: note.to_owned(),
        };
        Ok(services(world).backend.workshop_publish(&upload))
    })();
    sent.unwrap_or_else(|error| {
        ackee_core::log::error!(name, %error, "content could not be published");
        false
    })
}

pub(crate) fn workshop_status(
    _: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeWorkshopStatus>,
) -> bool {
    let Some(status) = services(world).backend.workshop_status() else {
        return false;
    };
    out.set(AckeeWorkshopStatus {
        state: match status.state {
            WorkshopState::Idle => ACKEE_WORKSHOP_IDLE,
            WorkshopState::Working => ACKEE_WORKSHOP_WORKING,
            WorkshopState::Done => ACKEE_WORKSHOP_DONE,
            WorkshopState::Failed => ACKEE_WORKSHOP_FAILED,
            WorkshopState::NeedsAgreement => ACKEE_WORKSHOP_NEEDS_AGREEMENT,
        },
        _reserved: 0,
        item: status.item,
        bytes_sent: status.bytes_sent,
        bytes: status.bytes,
    });
    true
}

pub(crate) fn workshop_subscribe(
    _: &mut HostState,
    world: &mut World,
    item: u64,
    on: bool,
) -> bool {
    if item == 0 {
        return false;
    }
    if !on {
        release(world, &format!("{WORKSHOP}{item}"));
    }
    services(world).backend.workshop_subscribe(item, on)
}

pub(crate) fn workshop_items(
    _: &mut HostState,
    world: &mut World,
    out: SliceOut<'_, AckeeWorkshopItem>,
) -> u32 {
    let items = services(world).backend.workshop_items();
    out.fill(items.iter().map(|item| AckeeWorkshopItem {
        item: item.item,
        flags: if item.installed {
            ACKEE_WORKSHOP_INSTALLED
        } else {
            0
        } | if item.fetching {
            ACKEE_WORKSHOP_FETCHING
        } else {
            0
        },
        _reserved: 0,
    }));
    items.len() as u32
}

pub(crate) fn workshop_open(_: &mut HostState, world: &mut World, item: u64) -> bool {
    services(world).backend.open_workshop(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptHost;
    use ackee_platform_services::{RecordingServices, Services};

    #[test]
    fn what_is_published_comes_back_as_content() {
        let dir = std::env::temp_dir().join(format!("ackee-workshop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = RecordingServices::new(&[]);
        store.workshop_dir = Some(dir.join("store"));
        let mut world = World::new();
        world.insert_resource(Services::new(Box::new(store)));
        world.insert_resource(SaveDir(dir.join("saves")));
        world.insert_resource(AssetRoot(dir.join("game")));
        let host = ScriptHost::new();
        let mut state = HostState::new(&host);
        let (state, world) = (&mut state, &mut world);

        let manifest = Manifest {
            title: "Hill".into(),
            kind: "course".into(),
            ..Default::default()
        };
        let file = dir.join("saves/content/hill.ackpak");
        let files = [ackee_content::main_file(&EntityDesc::default())];
        ackee_content::write(&file, &manifest, files).expect("written");

        // Only one's own, and only what is there.
        assert!(!workshop_publish(state, world, "valley", 0, 0, ""));
        assert!(!workshop_publish(state, world, "workshop-1", 0, 0, ""));
        assert!(workshop_publish(state, world, "hill", 0, 0, "first"));
        assert_eq!(
            services(world).backend.workshop_status().map(|s| s.item),
            Some(1)
        );
        // Published is not subscribed to.
        assert_eq!(content_count(state, world), 1);
        assert!(!workshop_subscribe(state, world, 9, true));
        assert!(workshop_subscribe(state, world, 1, true));
        assert_eq!(content_count(state, world), 2);
        assert_eq!(content(world).found, ["hill", "workshop-1"]);
        let (own, theirs) = (
            open(world, "hill").unwrap(),
            open(world, "workshop-1").unwrap(),
        );
        assert_eq!(ackee_content::manifest(&theirs).unwrap().title, "Hill");
        assert_eq!(ackee_content::hash(&theirs), ackee_content::hash(&own));

        // It is used from a folder of its own, and given back with nothing left behind.
        assert!(content_use(state, world, "workshop-1", ""));
        let main = dir.join("game/user/workshop-1/main.ron");
        assert!(ackee_vfs::is_file(&main));
        assert!(content_release(state, world, "workshop-1"));
        assert!(!ackee_vfs::is_file(&main));
        // The store's are not the game's to delete; names lead nowhere else.
        assert!(!content_delete(state, world, "workshop-1"));
        assert!(!content_delete(state, world, "../hill"));
        assert!(content_delete(state, world, "hill"));
        assert!(workshop_subscribe(state, world, 1, false));
        assert_eq!(content_count(state, world), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
