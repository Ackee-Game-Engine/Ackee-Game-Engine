//! The player's settings in iCloud: a game that keeps its progress in them (as
//! `player_settings.ron`) finds it again on the player's other devices, and after the app is
//! deleted.
//!
//! **Nothing is overwritten.** Two devices played apart both changed the settings, so neither
//! file is simply the newer. Each setting is kept with when it last changed
//! ([`Ledger`], beside the settings as `cloud_settings.ron`), and two ledgers merge setting by
//! setting: the later wins, unless `[platform.icloud]` says the greater does, the lesser, or
//! both's bits. Settings that mean something only `together` come from one device, whichever
//! changed any of them last. Merging is the same in any order and any number of times, so
//! devices that keep merging each other's ledgers end with the same settings, whichever of
//! their writes iCloud kept.
//!
//! **When.** As the settings load, before the game reads them; every [`EVERY`] while the game
//! has the global `cloud.ready` at 1, which says it has nothing in hand that what arrives would
//! contradict (a title screen), and then at once where the cloud says another device's came or
//! the app is back on the screen; and, sending only, as the app leaves it. Where settings
//! arrived after the start, the global `cloud.arrived` goes up by one, and the game reads its
//! settings again.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ackee_ecs::World;
use ackee_scene::{Globals, PlayerSettings};

/// How often iCloud is asked for what other devices sent.
pub const EVERY: Duration = Duration::from_secs(5);
/// The global a game sets to 1 while settings may change under it.
pub const READY: &str = "cloud.ready";
/// The global that goes up when they did.
pub const ARRIVED: &str = "cloud.arrived";
/// iCloud's key-value storage holds 1 MB for an app.
const MOST_BYTES: usize = 1_000_000;

/// `[platform.icloud]`: how settings two devices both changed are merged. A pattern is a
/// setting's name, in which `*` stands for any one part between dots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudRules {
    /// The greater value is kept: a high score.
    pub most: Vec<String>,
    /// The lesser is kept: a best time.
    pub least: Vec<String>,
    /// Both values' bits are kept: a set of things owned.
    pub bits: Vec<String>,
    /// Names starting with one of these come from one device: a board half played.
    pub together: Vec<String>,
    /// Names starting with one of these stay on the device.
    pub local: Vec<String>,
}

/// Whether `pattern` is `name`, or with `prefix` the start of it, part by part.
fn matches(pattern: &str, name: &str, prefix: bool) -> bool {
    let mut parts = name.split('.');
    pattern
        .split('.')
        .all(|p| parts.next().is_some_and(|n| p == "*" || p == n))
        && (prefix || parts.next().is_none())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Latest,
    Most,
    Least,
    Bits,
}

impl CloudRules {
    fn rule(&self, name: &str) -> Rule {
        let any = |patterns: &[String]| patterns.iter().any(|p| matches(p, name, false));
        if any(&self.most) {
            Rule::Most
        } else if any(&self.least) {
            Rule::Least
        } else if any(&self.bits) {
            Rule::Bits
        } else {
            Rule::Latest
        }
    }

    /// What `name` is kept together with: itself alone, or every name that starts like this.
    fn group<'a>(&self, name: &'a str) -> &'a str {
        let Some(pattern) = self.together.iter().find(|p| matches(p, name, true)) else {
            return name;
        };
        let parts = pattern.split('.').count();
        let end = name.match_indices('.').nth(parts - 1).map(|(at, _)| at);
        &name[..end.unwrap_or(name.len())]
    }

    fn syncs(&self, name: &str) -> bool {
        !crate::game::is_device_setting(name) && !self.local.iter().any(|p| matches(p, name, true))
    }
}

/// A setting (`None` once cleared) and when it changed, in seconds since 1970.
type Entry = (Option<f64>, u64);

/// Every synced setting, and when each last changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ledger(BTreeMap<String, Entry>);

/// Orders two entries the same way on every device: the later is greater.
fn order(a: &Entry, b: &Entry) -> std::cmp::Ordering {
    let value = |e: &Entry| e.0.unwrap_or(f64::NEG_INFINITY);
    a.1.cmp(&b.1).then(value(a).total_cmp(&value(b)))
}

impl Ledger {
    fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map(Self).map_err(|e| e.to_string())
    }

    fn to_text(&self) -> String {
        ron::to_string(&self.0).expect("a map of strings to numbers always serializes")
    }

    /// Writes down what differs in `settings` as changed at `now`.
    fn note(&mut self, rules: &CloudRules, settings: &PlayerSettings, now: u64) {
        for (name, &value) in &settings.values {
            if rules.syncs(name) && self.0.get(name).is_none_or(|e| e.0 != Some(value)) {
                // A clock put back does not make a change older than the one before it.
                let at = self.0.get(name).map_or(now, |e| now.max(e.1));
                self.0.insert(name.clone(), (Some(value), at));
            }
        }
        for (name, entry) in &mut self.0 {
            if entry.0.is_some() && !settings.values.contains_key(name) {
                *entry = (None, now.max(entry.1));
            }
        }
    }

    /// The two as one.
    fn merge(&self, other: &Self, rules: &CloudRules) -> Self {
        let mut groups: BTreeMap<&str, Vec<&String>> = BTreeMap::new();
        for name in self.0.keys().chain(other.0.keys()) {
            if rules.syncs(name) {
                // A rule of its own takes a name out of its group.
                let group = match rules.rule(name) {
                    Rule::Latest => rules.group(name),
                    _ => name,
                };
                groups.entry(group).or_default().push(name);
            }
        }
        let mut out = BTreeMap::new();
        for mut names in groups.into_values() {
            names.sort();
            names.dedup();
            let whole = |ledger: &Self| -> (u64, Vec<Option<f64>>) {
                let of = |n: &&String| ledger.0.get(*n).copied().unwrap_or((None, 0));
                (
                    names.iter().map(|n| of(n).1).max().unwrap_or(0),
                    names.iter().map(|n| of(n).0).collect(),
                )
            };
            if let [name] = names[..] {
                let entry = match (self.0.get(name), other.0.get(name)) {
                    (Some(a), Some(b)) => merge_entry(rules.rule(name), a, b),
                    (a, b) => *a.or(b).expect("the name came from one of them"),
                };
                out.insert(name.clone(), entry);
                continue;
            }
            let (mine, theirs) = (whole(self), whole(other));
            let later = |a: &(u64, Vec<Option<f64>>), b: &(u64, Vec<Option<f64>>)| {
                let values = |v: &[Option<f64>]| -> Vec<u64> {
                    v.iter().map(|v| v.map_or(0, f64::to_bits)).collect()
                };
                (a.0, values(&a.1)) >= (b.0, values(&b.1))
            };
            let (at, values) = if later(&mine, &theirs) { mine } else { theirs };
            for (name, value) in names.into_iter().zip(values) {
                out.insert(name.clone(), (value, at));
            }
        }
        Self(out)
    }

    /// Puts what it says into `settings`. Whether anything changed.
    fn apply(&self, rules: &CloudRules, settings: &mut PlayerSettings) -> bool {
        let mut changed = false;
        for (name, entry) in self.0.iter().filter(|(name, _)| rules.syncs(name)) {
            match entry.0 {
                Some(value) => {
                    changed |= settings.values.insert(name.clone(), value) != Some(value)
                }
                None => changed |= settings.values.remove(name).is_some(),
            }
        }
        settings.dirty |= changed;
        changed
    }
}

fn merge_entry(rule: Rule, a: &Entry, b: &Entry) -> Entry {
    let at = a.1.max(b.1);
    let value = match (rule, a.0, b.0) {
        (Rule::Latest, ..) => return *std::cmp::max_by(a, b, |a, b| order(a, b)),
        (_, None, value) | (_, value, None) => value,
        (Rule::Most, Some(a), Some(b)) => Some(a.max(b)),
        (Rule::Least, Some(a), Some(b)) => Some(a.min(b)),
        (Rule::Bits, Some(a), Some(b)) => Some((a.max(0.0) as u64 | b.max(0.0) as u64) as f64),
    };
    (value, at)
}

/// One text the player's devices share.
pub trait Cloud: Debug + Send + Sync {
    /// The text as it is now, whichever device wrote it.
    fn read(&mut self) -> Option<String>;
    /// Whether another device's came since this was last asked, where the cloud says.
    fn changed(&mut self) -> bool {
        false
    }
    fn write(&mut self, text: &str);
}

/// The player's settings kept in a cloud: a world resource.
#[derive(Debug)]
pub struct CloudSettings {
    rules: CloudRules,
    cloud: Box<dyn Cloud>,
    ledger: Ledger,
    path: PathBuf,
    /// The text in the cloud when there was last nothing to send or take.
    seen: Option<String>,
    next: Instant,
}

impl CloudSettings {
    /// Reads the ledger in `save_dir`, or starts one: settings from before there was one are
    /// older than anything another device has.
    pub fn new(
        rules: CloudRules,
        cloud: Box<dyn Cloud>,
        save_dir: &std::path::Path,
        settings: &PlayerSettings,
    ) -> Self {
        let path = save_dir.join("cloud_settings.ron");
        let kept = std::fs::read_to_string(&path).ok();
        let ledger = kept
            .and_then(|text| Ledger::parse(&text).ok())
            .unwrap_or_else(|| {
                let mut ledger = Ledger::default();
                ledger.note(&rules, settings, 0);
                ledger
            });
        Self {
            rules,
            cloud,
            ledger,
            path,
            seen: None,
            next: Instant::now() + EVERY,
        }
    }

    /// Whether it is time to look at the cloud: it said something came, or it is a while since.
    fn due(&mut self) -> bool {
        if self.cloud.changed() {
            self.next = Instant::now();
        }
        Instant::now() >= self.next
    }

    /// Sends what changed here and, with `take`, takes what changed elsewhere into `settings`.
    /// Whether that changed them.
    pub fn sync(&mut self, settings: &mut PlayerSettings, take: bool, now: u64) -> bool {
        let before = self.ledger.clone();
        self.ledger.note(&self.rules, settings, now);
        let text = self.cloud.read();
        if self.ledger == before && text.is_some() && text == self.seen {
            return false;
        }
        let sent = match text.as_deref().map(Ledger::parse) {
            // Perhaps a later version's: not ours to write over.
            Some(Err(error)) => {
                ackee_core::log::warn!(%error, "the settings in the cloud cannot be read");
                return false;
            }
            Some(Ok(sent)) => Some(sent),
            None => None,
        };
        let merged = match &sent {
            Some(sent) => self.ledger.merge(sent, &self.rules),
            None => self.ledger.clone(),
        };
        if sent.as_ref() != Some(&merged) && !merged.0.is_empty() {
            let text = merged.to_text();
            if text.len() <= MOST_BYTES {
                self.cloud.write(&text);
                ackee_core::log::info!(
                    settings = merged.0.len(),
                    bytes = text.len(),
                    "settings sent to the cloud"
                );
            } else {
                ackee_core::log::warn!(bytes = text.len(), "too many settings for the cloud");
            }
        }
        self.seen = text.filter(|_| take && sent.as_ref() == Some(&merged));
        let changed = take && merged.apply(&self.rules, settings);
        if take {
            self.ledger = merged;
        }
        if self.ledger != before
            && let Err(error) = crate::game::write_settings_file(&self.path, &self.ledger.to_text())
        {
            ackee_core::log::warn!(%error, "cannot keep when the settings changed");
        }
        if changed {
            ackee_core::log::info!("settings from another device");
        }
        changed
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// As the settings load, for a game with [`CloudRules`] on a device with a cloud.
pub fn start(world: &mut World, save_dir: &std::path::Path, settings: &mut PlayerSettings) {
    let Some(rules) = world.resource::<CloudRules>().cloned() else {
        return;
    };
    if let Some(cloud) = device_cloud() {
        let mut synced = CloudSettings::new(rules, cloud, save_dir, settings);
        synced.sync(settings, true, now());
        world.insert_resource(synced);
    }
}

/// Once a frame: settings sent and taken, when it is time and the game is ready for them.
pub fn update(world: &mut World) {
    let ready = world
        .resource::<Globals>()
        .is_some_and(|g| g.0.get(READY).is_some_and(|&v| v >= 1.0));
    let due = world
        .resource_mut::<CloudSettings>()
        .is_some_and(CloudSettings::due);
    if ready
        && due
        && sync_world(world, true)
        && let Some(globals) = world.resource_mut::<Globals>()
    {
        *globals.0.entry(ARRIVED.to_owned()).or_default() += 1.0;
    }
}

/// As the app comes back to the screen: what came meanwhile is taken as soon as the game is ready.
pub fn returned(world: &mut World) {
    if let Some(cloud) = world.resource_mut::<CloudSettings>() {
        cloud.next = Instant::now();
    }
}

/// As the app leaves the screen: what changed is sent.
pub fn send(world: &mut World) {
    sync_world(world, false);
}

fn sync_world(world: &mut World, take: bool) -> bool {
    let Some(mut cloud) = world.remove_resource::<CloudSettings>() else {
        return false;
    };
    cloud.next = Instant::now() + EVERY;
    let changed = world
        .resource_mut::<PlayerSettings>()
        .is_some_and(|settings| cloud.sync(settings, take, now()));
    world.insert_resource(cloud);
    changed
}

#[cfg(target_os = "ios")]
fn device_cloud() -> Option<Box<dyn Cloud>> {
    #[derive(Debug)]
    struct ICloud;
    impl Cloud for ICloud {
        fn read(&mut self) -> Option<String> {
            // Without this it is what the app had as it started.
            ackee_platform::icloud::synchronize();
            ackee_platform::icloud::read()
        }
        fn changed(&mut self) -> bool {
            ackee_platform::icloud::take_changed()
        }
        fn write(&mut self, text: &str) {
            ackee_platform::icloud::write(text);
        }
    }
    ackee_core::log::info!(
        asked = ackee_platform::icloud::synchronize(),
        "settings are kept in iCloud"
    );
    Some(Box::new(ICloud))
}

#[cfg(not(target_os = "ios"))]
fn device_cloud() -> Option<Box<dyn Cloud>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, Default)]
    struct Shared(Arc<Mutex<Option<String>>>);
    impl Cloud for Shared {
        fn read(&mut self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }
        fn write(&mut self, text: &str) {
            *self.0.lock().unwrap() = Some(text.to_owned());
        }
    }

    fn rules() -> CloudRules {
        let list = |names: &[&str]| names.iter().map(|&n| n.to_owned()).collect();
        CloudRules {
            most: list(&["g.*.*.leaves"]),
            least: list(&["g.*.*.best"]),
            bits: list(&["g.owned"]),
            together: list(&["g.resume", "g.save.*.*"]),
            local: list(&["audio"]),
        }
    }

    fn settings(values: &[(&str, f64)]) -> PlayerSettings {
        PlayerSettings {
            values: values.iter().map(|&(n, v)| (n.to_owned(), v)).collect(),
            dirty: false,
        }
    }

    fn ledger(entries: &[(&str, Option<f64>, u64)]) -> Ledger {
        Ledger(
            entries
                .iter()
                .map(|&(n, v, t)| (n.to_owned(), (v, t)))
                .collect(),
        )
    }

    #[test]
    fn patterns_match_part_by_part() {
        assert!(matches("g.*.*.leaves", "g.meadow.1.leaves", false));
        assert!(!matches("g.*.*.leaves", "g.craft.leaves", false));
        assert_eq!(rules().group("g.save.0.11.m0"), "g.save.0.11");
        assert_eq!(rules().group("g.resume.moves"), "g.resume");
        assert_eq!(rules().group("g.saved"), "g.saved");
        assert!(!rules().syncs("audio.music_volume") && !rules().syncs("device.x"));
    }

    #[test]
    fn devices_played_apart_lose_nothing_and_agree() {
        let a = ledger(&[
            ("g.meadow.1.leaves", Some(3.0), 5),
            ("g.meadow.1.best", Some(9.0), 9),
            ("g.owned", Some(1.0), 5),
            ("g.twigs", Some(0.0), 9),
            ("g.resume.board", Some(4.0), 5),
            ("g.resume.m0", Some(1.0), 8),
        ]);
        let b = ledger(&[
            ("g.meadow.1.leaves", Some(2.0), 9),
            ("g.meadow.1.best", Some(7.0), 1),
            ("g.owned", Some(6.0), 4),
            ("g.twigs", Some(10.0), 8),
            ("g.resume.board", Some(6.0), 7),
            ("g.resume.m0", Some(2.0), 7),
            ("g.resume.m1", Some(2.0), 7),
        ]);
        let merged = a.merge(&b, &rules());
        let value = |n: &str| merged.0[n].0;
        assert_eq!(value("g.meadow.1.leaves"), Some(3.0));
        assert_eq!(value("g.meadow.1.best"), Some(7.0));
        assert_eq!(value("g.owned"), Some(7.0));
        assert_eq!(value("g.twigs"), Some(0.0), "spent last");
        assert_eq!(value("g.resume.board"), Some(4.0));
        assert_eq!(value("g.resume.m0"), Some(1.0));
        assert_eq!(value("g.resume.m1"), None, "the other board's");
        assert_eq!(merged, b.merge(&a, &rules()), "in any order");
        assert_eq!(merged, merged.merge(&a, &rules()), "any number of times");
        assert_eq!(merged, merged.merge(&b, &rules()));
        assert_eq!(Ledger::parse(&merged.to_text()).unwrap(), merged);
        let exact = ledger(&[("g.m", Some(9_007_199_254_740_991.0), 1)]);
        assert_eq!(Ledger::parse(&exact.to_text()).unwrap(), exact);
    }

    #[test]
    fn a_new_device_gets_what_the_first_had_and_a_lost_write_is_sent_again() {
        let root = std::env::temp_dir().join(format!("ackee_cloud_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["a", "b"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let shared = Shared::default();
        let device = |name: &str, s: &PlayerSettings| {
            CloudSettings::new(rules(), Box::new(shared.clone()), &root.join(name), s)
        };
        let mut here = settings(&[("g.meadow.1.leaves", 3.0), ("audio.music", 0.5)]);
        device("a", &here).sync(&mut here, true, 10);

        let mut there = settings(&[]);
        let mut b = device("b", &there);
        assert!(
            b.sync(&mut there, true, 20),
            "a deleted app's progress comes back"
        );
        assert_eq!(there.values.get("g.meadow.1.leaves"), Some(&3.0));
        assert!(there.dirty && !there.values.contains_key("audio.music"));
        assert!(!b.sync(&mut there, true, 21));

        // Played on both, and iCloud keeps only one's write.
        there.values.insert("g.meadow.2.leaves".into(), 2.0);
        b.sync(&mut there, false, 30);
        here.values.insert("g.meadow.3.leaves".into(), 1.0);
        let mut a = device("a", &here);
        *shared.0.lock().unwrap() = Some(ledger(&[]).to_text());
        a.sync(&mut here, true, 31);
        b.sync(&mut there, true, 40);
        assert!(a.sync(&mut here, true, 41));
        here.values.remove("audio.music");
        assert_eq!(here.values, there.values);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_comes_while_the_game_runs_waits_for_it_to_be_ready() {
        #[derive(Debug)]
        struct Told(Shared, Arc<AtomicBool>);
        impl Cloud for Told {
            fn read(&mut self) -> Option<String> {
                self.0.read()
            }
            fn changed(&mut self) -> bool {
                self.1.swap(false, Ordering::Relaxed)
            }
            fn write(&mut self, text: &str) {
                self.0.write(text);
            }
        }
        let dir = std::env::temp_dir().join(format!("ackee_cloud_live_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (shared, told) = (Shared::default(), Arc::new(AtomicBool::new(false)));
        let cloud = Box::new(Told(shared.clone(), told.clone()));
        let mut world = World::new();
        let mine = settings(&[]);
        world.insert_resource(CloudSettings::new(rules(), cloud, &dir, &mine));
        world.insert_resource(mine);
        world.insert_resource(Globals::default());
        let leaves = |world: &World| {
            let settings = world.resource::<PlayerSettings>().unwrap();
            settings.values.get("g.meadow.1.leaves").copied()
        };
        let arrived = |world: &World| {
            let globals = world.resource::<Globals>().unwrap();
            globals.0.get(ARRIVED).copied()
        };
        let ready = |world: &mut World, ready: f64| {
            let globals = world.resource_mut::<Globals>().unwrap();
            globals.0.insert(READY.to_owned(), ready);
        };
        let send = |leaves: f64, at: u64| {
            let text = ledger(&[("g.meadow.1.leaves", Some(leaves), at)]).to_text();
            *shared.0.lock().unwrap() = Some(text);
        };

        // The cloud says so in the middle of a board: the title is where it is taken.
        send(2.0, 5);
        told.store(true, Ordering::Relaxed);
        ready(&mut world, 0.0);
        update(&mut world);
        assert_eq!((leaves(&world), arrived(&world)), (None, None));
        ready(&mut world, 1.0);
        update(&mut world);
        assert_eq!((leaves(&world), arrived(&world)), (Some(2.0), Some(1.0)));

        // Unsaid, it waits its turn; the app coming back to the screen is one.
        send(3.0, 9);
        update(&mut world);
        assert_eq!(leaves(&world), Some(2.0));
        returned(&mut world);
        update(&mut world);
        assert_eq!((leaves(&world), arrived(&world)), (Some(3.0), Some(2.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cleared_setting_stays_cleared() {
        let mut kept = ledger(&[("g.x", Some(1.0), 5)]);
        kept.note(&rules(), &settings(&[]), 9);
        let old = ledger(&[("g.x", Some(1.0), 5)]);
        assert_eq!(kept.merge(&old, &rules()).0["g.x"], (None, 9));
    }
}
