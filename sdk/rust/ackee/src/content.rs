//! Content players make (ABI 1.64, ADR 0165): saved as packages, checked against the game's rules
//! before it is used, and shared through the store's Workshop.
//!
//! - [`Context::content_save`] saves entities as a package, [`Context::content_list`] finds those
//!   there are, and [`Context::content_info`] says what one is.
//! - [`Context::content_validate`] says everything wrong with one, and [`Context::content_use`]
//!   answers the prefab to spawn once nothing is.
//! - [`Context::workshop_publish`] and [`Context::workshop_subscribe`] share them. What the
//!   Workshop installs is in the same list, and is checked the same way.
//!
//! On an older host, and without a store, the calls answer `false`, `None` or nothing.

use ackee_script_api::*;

use crate::{Context, Entity};

/// What a package says of itself ([`Context::content_save`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentInfo {
    pub title: String,
    /// What the game calls this sort of content.
    pub kind: String,
    /// The content's own version, as its maker counts it.
    pub version: String,
    pub author: String,
    pub description: String,
}

/// Who sees an item of the Workshop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Visibility {
    #[default]
    Public,
    Friends,
    Private,
}

/// How publishing goes ([`Context::workshop_status`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Publishing {
    Idle,
    /// It is on its way: bytes sent, of how many (0 while the store does not say).
    Working(u64, u64),
    /// It is published, as this item.
    Done(u64),
    /// It is, but nobody else sees it until the player accepts the store's Workshop agreement, on
    /// the item's page ([`Context::workshop_open`]).
    NeedsAgreement(u64),
    Failed,
}

/// An item the player subscribes to ([`Context::workshop_items`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkshopItem {
    pub item: u64,
    /// Its files are here: [`WorkshopItem::name`] is in [`Context::content_list`].
    pub installed: bool,
    /// It, or a newer version, is being fetched.
    pub fetching: bool,
}

impl WorkshopItem {
    /// What its package is called.
    pub fn name(&self) -> String {
        format!("workshop-{}", self.item)
    }
}

fn abi_str(text: &str) -> AckeeStr {
    AckeeStr {
        data: text.as_ptr().cast(),
        length: text.len(),
    }
}

/// Text from a call that writes what fits and answers the whole length.
pub(crate) fn text(mut read: impl FnMut(*mut std::ffi::c_char, usize) -> usize) -> String {
    let mut buffer = vec![0u8; 256];
    for _ in 0..3 {
        let length = read(buffer.as_mut_ptr().cast(), buffer.len());
        let all = length <= buffer.len();
        buffer.resize(length, 0);
        if all {
            break;
        }
    }
    String::from_utf8(buffer).unwrap_or_default()
}

/// What a call that checks something found: one problem to a line, or why it could not say.
pub(crate) fn checked(
    check: impl FnOnce(*mut std::ffi::c_char, usize) -> i32,
) -> Result<Vec<String>, String> {
    // Room for more than are ever listed; the text ends where the zeros begin.
    let mut said = vec![0u8; 64 * 1024];
    let found = check(said.as_mut_ptr().cast(), said.len());
    said.truncate(said.iter().position(|b| *b == 0).unwrap_or(said.len()));
    let said = String::from_utf8_lossy(&said).into_owned();
    match found {
        0 => Ok(Vec::new()),
        1.. => Ok(said.lines().map(str::to_owned).collect()),
        _ => Err(said),
    }
}

impl Context<'_> {
    /// Saves entities and what hangs from them as a package of the player's, in place of the one of
    /// that name: 1 to 64 of `a-z`, `0-9`, `-` and `_`, and not starting `workshop-`. Those made
    /// from a prefab are kept as that prefab with their changed properties. `data` is the game's own
    /// text to keep with it: roads, rules, a score to beat.
    pub fn content_save(
        &mut self,
        name: &str,
        info: &ContentInfo,
        entities: &[Entity],
        data: &str,
    ) -> bool {
        if !self.has_building() {
            return false;
        }
        let details = [
            &info.title,
            &info.kind,
            &info.version,
            &info.author,
            &info.description,
        ]
        .map(|text| abi_str(text));
        let entities: Vec<AckeeEntity> = entities.iter().map(|e| e.0).collect();
        host_call!(
            self,
            content_save,
            name.as_ptr().cast(),
            name.len(),
            details.as_ptr(),
            details.len() as u32,
            data.as_ptr().cast(),
            data.len(),
            entities.as_ptr(),
            entities.len() as u32
        )
    }

    /// The packages there are, the player's and those the Workshop installed.
    pub fn content_list(&mut self) -> Vec<String> {
        if !self.has_building() {
            return Vec::new();
        }
        (0..host_call!(self, content_count))
            .map(|index| text(|out, room| host_call!(self, content_name, index, out, room)))
            .collect()
    }

    fn content_field(&self, name: &str, field: u32) -> String {
        if !self.has_building() {
            return String::new();
        }
        let (at, length) = (name.as_ptr().cast(), name.len());
        text(|out, room| host_call!(self, content_text, at, length, field, out, room))
    }

    /// What a package says of itself. `None` when there is none, or it cannot be read.
    pub fn content_info(&self, name: &str) -> Option<ContentInfo> {
        // A prefab it always names.
        if self.content_field(name, ACKEE_CONTENT_PREFAB).is_empty() {
            return None;
        }
        Some(ContentInfo {
            title: self.content_field(name, ACKEE_CONTENT_TITLE),
            kind: self.content_field(name, ACKEE_CONTENT_KIND),
            version: self.content_field(name, ACKEE_CONTENT_VERSION),
            author: self.content_field(name, ACKEE_CONTENT_AUTHOR),
            description: self.content_field(name, ACKEE_CONTENT_DESCRIPTION),
        })
    }

    /// The text a package was saved with; empty for none.
    pub fn content_data(&self, name: &str) -> String {
        self.content_field(name, ACKEE_CONTENT_DATA)
    }

    /// 16 digits that are the same for the same files, to tell whether two players have the same.
    /// No proof against someone who sets out to make two alike.
    pub fn content_hash(&self, name: &str) -> String {
        self.content_field(name, ACKEE_CONTENT_HASH)
    }

    /// Everything wrong with a package by the rules in an asset of the game's, or only by what no
    /// package may do with an empty path; nothing when it may be used. The error says why it could
    /// not be checked.
    pub fn content_validate(&mut self, name: &str, rules: &str) -> Result<Vec<String>, String> {
        if !self.has_building() {
            return Err("this engine has no packages".into());
        }
        checked(|out, capacity| {
            host_call!(
                self,
                content_validate,
                name.as_ptr().cast(),
                name.len(),
                rules.as_ptr().cast(),
                rules.len(),
                out,
                capacity
            )
        })
    }

    /// Checks a package and, where nothing is wrong, makes its files the game's. Answers the prefab
    /// to spawn.
    pub fn content_use(&mut self, name: &str, rules: &str) -> Option<String> {
        let used = self.has_building()
            && host_call!(
                self,
                content_use,
                name.as_ptr().cast(),
                name.len(),
                rules.as_ptr().cast(),
                rules.len()
            );
        used.then(|| self.content_field(name, ACKEE_CONTENT_PREFAB))
    }

    /// Takes a package's files away again. What was spawned from it stays.
    pub fn content_release(&mut self, name: &str) -> bool {
        self.has_building() && host_call!(self, content_release, name.as_ptr().cast(), name.len())
    }

    /// Deletes a package of the player's for good.
    pub fn content_delete(&mut self, name: &str) -> bool {
        self.has_building() && host_call!(self, content_delete, name.as_ptr().cast(), name.len())
    }

    /// Publishes a package of the player's to the store's Workshop, as a new item or a newer version
    /// of their own, with a note of what changed. Whether the store took it on:
    /// [`Context::workshop_status`] says how it goes. Keep the item it ends with, to publish the
    /// next version.
    pub fn workshop_publish(
        &mut self,
        name: &str,
        item: Option<u64>,
        visibility: Visibility,
        note: &str,
    ) -> bool {
        let visibility = match visibility {
            Visibility::Public => ACKEE_WORKSHOP_PUBLIC,
            Visibility::Friends => ACKEE_WORKSHOP_FRIENDS,
            Visibility::Private => ACKEE_WORKSHOP_PRIVATE,
        };
        self.has_building()
            && host_call!(
                self,
                workshop_publish,
                name.as_ptr().cast(),
                name.len(),
                item.unwrap_or(0),
                visibility,
                note.as_ptr().cast(),
                note.len()
            )
    }

    /// How the last publishing goes. `None` without a Workshop.
    pub fn workshop_status(&self) -> Option<Publishing> {
        let mut out = AckeeWorkshopStatus {
            state: 0,
            _reserved: 0,
            item: 0,
            bytes_sent: 0,
            bytes: 0,
        };
        let known = self.has_building() && host_call!(self, workshop_status, &mut out);
        known.then_some(match out.state {
            ACKEE_WORKSHOP_IDLE => Publishing::Idle,
            ACKEE_WORKSHOP_WORKING => Publishing::Working(out.bytes_sent, out.bytes),
            ACKEE_WORKSHOP_DONE => Publishing::Done(out.item),
            ACKEE_WORKSHOP_NEEDS_AGREEMENT => Publishing::NeedsAgreement(out.item),
            _ => Publishing::Failed,
        })
    }

    /// Subscribes the player to an item, which the store then fetches and keeps up to date, or ends
    /// that.
    pub fn workshop_subscribe(&mut self, item: u64, on: bool) -> bool {
        self.has_building() && host_call!(self, workshop_subscribe, item, on)
    }

    /// The items the player subscribes to.
    pub fn workshop_items(&self) -> Vec<WorkshopItem> {
        if !self.has_building() {
            return Vec::new();
        }
        let none = AckeeWorkshopItem {
            item: 0,
            flags: 0,
            _reserved: 0,
        };
        let mut out = vec![none; 64];
        for _ in 0..2 {
            let (at, room) = (out.as_mut_ptr(), out.len() as u32);
            let found = host_call!(self, workshop_items, at, room);
            let all = found as usize <= out.len();
            out.resize(found as usize, none);
            if all {
                break;
            }
        }
        (out.into_iter())
            .map(|raw| WorkshopItem {
                item: raw.item,
                installed: raw.flags & ACKEE_WORKSHOP_INSTALLED != 0,
                fetching: raw.flags & ACKEE_WORKSHOP_FETCHING != 0,
            })
            .collect()
    }

    /// Opens an item's page in the store's overlay, or the game's whole Workshop with none, where
    /// the player finds, rates and reports items.
    pub fn workshop_open(&mut self, item: Option<u64>) -> bool {
        self.has_building() && host_call!(self, workshop_open, item.unwrap_or(0))
    }
}
