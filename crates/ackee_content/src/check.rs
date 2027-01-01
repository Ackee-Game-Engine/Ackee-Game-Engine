//! What a package may hold, and what a game adds to that.

use std::collections::BTreeMap;

use ackee_scene::Transform;
use ackee_scene::format::EntityDesc;
use ackee_vfs::layers::glob_match;
use ackee_vfs::{Pack, pack::normalize_name};
use serde::{Deserialize, Serialize};

use crate::package::{MANIFEST, PACKAGE_PREFIX, manifest};

/// The files a package may hold where the game's rules do not say.
const FILES: [&str; 6] = [
    "**/*.ron",
    "**/*.txt",
    "**/*.png",
    "**/*.ktx2",
    "**/*.ogg",
    "**/*.wav",
];
/// Entities past which counting stops, whatever the rules say: prefabs that name each other twice
/// over grow without end.
const MOST_ENTITIES: usize = 200_000;
/// Problems listed; more are only counted.
const MOST_PROBLEMS: usize = 100;

/// What a game asks of players' content, from a file of its own. Patterns are those of
/// `[[package.chunk]]`: `*` within a folder's name, `**` any folders.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rules {
    /// The kinds taken; any when empty.
    pub kinds: Vec<String>,
    /// Bytes its files come to, unpacked.
    pub max_bytes: u64,
    pub max_files: usize,
    pub max_entities: usize,
    /// The files it may hold; text, pictures and sounds when empty.
    pub files: Vec<String>,
    /// The game's files it may use; any when left out.
    pub assets: Option<Vec<String>>,
    /// The components its entities may have; any when left out.
    pub components: Option<Vec<String>>,
    /// The sections its entities may have, as a scene file names them (`mesh`, `gate`); any when
    /// left out.
    pub sections: Option<Vec<String>>,
    /// The box its entities stand in.
    pub bounds: Option<([f32; 3], [f32; 3])>,
    /// How many of some prefabs there are.
    pub counts: Vec<Count>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            kinds: Vec::new(),
            max_bytes: 256 * 1024 * 1024,
            max_files: 1000,
            max_entities: 20_000,
            files: Vec::new(),
            assets: None,
            components: None,
            sections: None,
            bounds: None,
            counts: Vec::new(),
        }
    }
}

impl Rules {
    /// Reads a rules file, from the game's packs or the disk.
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        let text = ackee_vfs::read_to_string(path).map_err(|e| e.to_string())?;
        ron::from_str(&text).map_err(|e| e.to_string())
    }
}

/// At least `min` and at most `max` entities made from prefabs that match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Count {
    /// A pattern of prefab paths: `parts/start.ron`.
    pub prefab: String,
    #[serde(default)]
    pub min: usize,
    #[serde(default = "any")]
    pub max: usize,
}

fn any() -> usize {
    usize::MAX
}

#[derive(Default)]
struct Problems {
    list: Vec<String>,
    more: usize,
}

impl Problems {
    fn add(&mut self, problem: impl Into<String>) {
        let problem = problem.into();
        if self.list.contains(&problem) {
        } else if self.list.len() < MOST_PROBLEMS {
            self.list.push(problem);
        } else {
            self.more += 1;
        }
    }

    fn done(mut self) -> Vec<String> {
        if self.more > 0 {
            self.list.push(format!("and {} more", self.more));
        }
        self.list
    }
}

/// Everything wrong with a package, as sentences for the player who made it; empty when it may be
/// used. `has` says whether the game has an asset.
pub fn check(pack: &Pack, rules: &Rules, has: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut problems = Problems::default();
    let manifest = match manifest(pack) {
        Ok(manifest) => manifest,
        Err(error) => return vec![error.to_string()],
    };
    if manifest.format != 1 {
        return vec![format!(
            "it is of format {}, and this game reads format 1",
            manifest.format
        )];
    }
    if manifest.title.trim().is_empty() {
        problems.add("it has no title");
    }
    if !rules.kinds.is_empty() && !rules.kinds.contains(&manifest.kind) {
        problems.add(format!(
            "its kind is `{}`, and this takes {}",
            manifest.kind,
            rules.kinds.join(", ")
        ));
    }
    // Sizes first: nothing past them is unpacked.
    let files = pack.entries().count();
    if files > rules.max_files {
        problems.add(format!(
            "it has {files} files, and may have {}",
            rules.max_files
        ));
    }
    let bytes = (pack.entries()).fold(0u64, |sum, entry| sum.saturating_add(entry.size));
    if bytes > rules.max_bytes {
        problems.add(format!(
            "its files come to {bytes} bytes, and may come to {}",
            rules.max_bytes
        ));
    }
    if !problems.list.is_empty() {
        return problems.done();
    }
    for entry in pack.entries() {
        check_file(pack, &entry.name, rules, has, &mut problems);
    }
    let mut walk = Walk {
        pack,
        rules,
        has,
        prefabs: BTreeMap::new(),
        entities: 0,
        open: Vec::new(),
    };
    walk.package_file(&manifest.main, &Transform::default(), &mut problems);
    if walk.entities > rules.max_entities.min(MOST_ENTITIES) {
        problems.add(format!(
            "it has more than {} entities",
            rules.max_entities.min(MOST_ENTITIES)
        ));
    }
    for count in &rules.counts {
        let found: usize = (walk.prefabs.iter())
            .filter(|(prefab, _)| glob_match(&count.prefab, prefab))
            .map(|(_, n)| n)
            .sum();
        if found < count.min {
            problems.add(format!(
                "it has {found} of `{}`, and needs {}",
                count.prefab, count.min
            ));
        }
        if found > count.max {
            problems.add(format!(
                "it has {found} of `{}`, and may have {}",
                count.prefab, count.max
            ));
        }
    }
    problems.done()
}

fn check_file(
    pack: &Pack,
    name: &str,
    rules: &Rules,
    has: &dyn Fn(&str) -> bool,
    problems: &mut Problems,
) {
    if name == MANIFEST {
        return;
    }
    if pack.removes(name) {
        problems.add(format!(
            "`{name}` takes a file away, which only an update may"
        ));
        return;
    }
    if name.ends_with(".graph.ron") {
        problems.add(format!(
            "`{name}` is a visual script, which content may not bring"
        ));
        return;
    }
    let allowed = match rules.files.is_empty() {
        true => FILES.iter().any(|pattern| glob_match(pattern, name)),
        false => rules.files.iter().any(|pattern| glob_match(pattern, name)),
    };
    if !allowed {
        problems.add(format!("`{name}` is not a file it may hold"));
        return;
    }
    let model = name.ends_with(".glb") || name.ends_with(".gltf");
    if !model && !name.ends_with(".ron") {
        return;
    }
    let bytes = match pack.read(name) {
        Ok(bytes) => bytes.unwrap_or_default(),
        Err(error) => {
            problems.add(format!("`{name}` cannot be read: {error}"));
            return;
        }
    };
    if model {
        if !whole_model(&bytes) {
            problems.add(format!("`{name}` needs files from outside itself"));
        }
        return;
    }
    let Some(strings) = (std::str::from_utf8(&bytes).ok()).and_then(strings) else {
        problems.add(format!("`{name}` is not a whole data file"));
        return;
    };
    for text in strings {
        if let Some(own) = text.strip_prefix(PACKAGE_PREFIX) {
            if normalize_name(own).as_deref() != Some(own) || !pack.contains(own) {
                problems.add(format!(
                    "`{name}` names `{own}`, which is not in the package"
                ));
            }
        } else if reaches_out(&text) {
            problems.add(format!(
                "`{name}` names `{text}`, which is outside the game"
            ));
        } else if let Some(assets) = &rules.assets
            && names_a_file(&text)
            // `front.spring` is a number of a vehicle's, unless the game has a file of that name.
            && (text.contains('/') || has(&text))
            && !assets.iter().any(|pattern| glob_match(pattern, &text))
        {
            problems.add(format!("`{name}` uses `{text}`, which content may not"));
        }
    }
}

/// Whether a path leaves the game's files: absolute, up, a drive's or a web address.
fn reaches_out(text: &str) -> bool {
    text.starts_with(['/', '\\'])
        || text.contains("://")
        || text.split(['/', '\\']).any(|part| part == "..")
        || matches!(text.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
}

/// Whether text ends as a file's name does.
fn names_a_file(text: &str) -> bool {
    !text.contains(char::is_whitespace)
        && text.rsplit_once('.').is_some_and(|(stem, end)| {
            !stem.is_empty()
                && (1..=8).contains(&end.len())
                && end.starts_with(|c: char| c.is_ascii_alphabetic())
                && end.bytes().all(|b| b.is_ascii_alphanumeric())
        })
}

/// Whether a glTF model names no file but itself.
fn whole_model(bytes: &[u8]) -> bool {
    // A binary one is a 12-byte header, then the JSON's length, its kind and the JSON.
    let json = match bytes.strip_prefix(b"glTF") {
        None => Some(bytes),
        Some(_) => (bytes.get(12..16))
            .and_then(|n| usize::try_from(u32::from_le_bytes(n.try_into().ok()?)).ok())
            .and_then(|n| bytes.get(20..)?.get(..n)),
    };
    fn whole(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Object(map) => map.iter().all(|(key, value)| {
                let out = key == "uri" && !value.as_str().is_some_and(|s| s.starts_with("data:"));
                !out && whole(value)
            }),
            serde_json::Value::Array(list) => list.iter().all(whole),
            _ => true,
        }
    }
    json.and_then(|json| serde_json::from_slice(json).ok())
        .is_some_and(|json| whole(&json))
}

/// Every string in a RON file, its escapes undone; `None` where one does not end. It reads the
/// file as RON does (comments, raw strings, characters), so nothing can be hidden from it that the
/// engine then reads.
fn strings(text: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if rest.starts_with("/*") {
            let mut depth = 0;
            loop {
                if let Some(inside) = rest.strip_prefix("/*") {
                    (depth, rest) = (depth + 1, inside);
                } else if let Some(after) = rest.strip_prefix("*/") {
                    (depth, rest) = (depth - 1, after);
                } else {
                    rest = &rest[rest.chars().next()?.len_utf8()..];
                }
                if depth == 0 {
                    break;
                }
            }
        } else if c == 'r' && rest[1..].trim_start_matches('#').starts_with('"') {
            let hashes = rest[1..].find('"')?;
            let close = format!("\"{}", "#".repeat(hashes));
            let inside = &rest[hashes + 2..];
            let end = inside.find(&close)?;
            out.push(inside[..end].to_owned());
            rest = &inside[end + close.len()..];
        } else if c == '"' {
            let (string, after) = quoted(&rest[1..])?;
            out.push(string);
            rest = after;
        } else if c == '\'' {
            // A character, or only an apostrophe where RON has no use for one.
            let inside = &rest[1..];
            let skip = match inside.strip_prefix('\\') {
                Some(escape) => 1 + escape.chars().next()?.len_utf8(),
                None => inside.chars().next()?.len_utf8(),
            };
            let after = &inside[skip..];
            rest = after.find('\'').map_or(after, |end| &after[end + 1..]);
        } else {
            rest = &rest[c.len_utf8()..];
        }
    }
    Some(out)
}

/// A string from after its opening quote, and what follows it.
fn quoted(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, &text[at + 1..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '0' => out.push('\0'),
                'x' => {
                    let code: String = [chars.next()?.1, chars.next()?.1].iter().collect();
                    out.push(char::from(u8::from_str_radix(&code, 16).ok()?));
                }
                'u' => {
                    let (open, _) = chars.next().filter(|(_, c)| *c == '{')?;
                    let end = open + text[open..].find('}')?;
                    let code = u32::from_str_radix(&text[open + 1..end], 16).ok()?;
                    out.push(char::from_u32(code)?);
                    for (at, _) in chars.by_ref() {
                        if at == end {
                            break;
                        }
                    }
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

struct Walk<'a> {
    pack: &'a Pack,
    rules: &'a Rules,
    has: &'a dyn Fn(&str) -> bool,
    /// How many entities are made from each of the game's prefabs.
    prefabs: BTreeMap<String, usize>,
    entities: usize,
    /// The package's prefabs being read, each within the one before.
    open: Vec<String>,
}

impl Walk<'_> {
    fn full(&self) -> bool {
        self.entities > self.rules.max_entities.min(MOST_ENTITIES)
    }

    fn package_file(&mut self, name: &str, at: &Transform, problems: &mut Problems) {
        if self.open.iter().any(|open| open == name) {
            problems.add(format!("`{name}` is made of itself"));
            return;
        }
        let text = (self.pack.read(name).ok().flatten()).and_then(|b| String::from_utf8(b).ok());
        let Some(text) = text else {
            problems.add(format!("it has no `{name}`"));
            return;
        };
        match ron::from_str::<EntityDesc>(&text) {
            Ok(entity) => {
                self.open.push(name.to_owned());
                self.entity(&entity, at, problems);
                self.open.pop();
            }
            Err(error) => problems.add(format!("`{name}` cannot be read: {error}")),
        }
    }

    fn entity(&mut self, entity: &EntityDesc, parent: &Transform, problems: &mut Problems) {
        self.entities += 1;
        if self.full() {
            return;
        }
        let local = entity.transform.to_transform();
        if !(local.translation.is_finite() && local.rotation.is_finite() && local.scale.is_finite())
        {
            problems.add("an entity stands at no place at all");
            return;
        }
        let at = parent.mul_transform(&local);
        let name = entity.name.as_deref().or(entity.prefab.as_deref());
        let name = name.unwrap_or("an entity");
        if let Some((lo, hi)) = self.rules.bounds {
            let p = at.translation.to_array();
            if (0..3).any(|i| p[i] < lo[i] || p[i] > hi[i]) {
                problems.add(format!(
                    "{name} is out of bounds at {:.1}, {:.1}, {:.1}",
                    p[0], p[1], p[2]
                ));
            }
        }
        if let Some(allowed) = &self.rules.components {
            for component in &entity.components {
                if !allowed.contains(&component.type_name) {
                    problems.add(format!(
                        "{name} has a `{}`, which content may not",
                        component.type_name
                    ));
                }
            }
        }
        if let Some(allowed) = &self.rules.sections
            && let Ok(serde_json::Value::Object(sections)) = serde_json::to_value(EntityDesc {
                children: Vec::new(),
                ..entity.clone()
            })
        {
            let always = [
                "id",
                "name",
                "prefab",
                "transform",
                "components",
                "children",
            ];
            for section in sections.keys() {
                if !always.contains(&section.as_str()) && !allowed.contains(section) {
                    problems.add(format!(
                        "{name} has a `{section}` section, which content may not"
                    ));
                }
            }
        }
        if let Some(prefab) = &entity.prefab {
            if let Some(own) = prefab.strip_prefix(PACKAGE_PREFIX) {
                // The entity is the prefab's first one.
                self.entities -= 1;
                self.package_file(own, &at, problems);
            } else {
                *self.prefabs.entry(prefab.clone()).or_default() += 1;
                if !(self.has)(prefab) {
                    problems.add(format!("it uses `{prefab}`, which this game has not got"));
                }
            }
        }
        for child in &entity.children {
            self.entity(child, &at, problems);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_vfs::{PackWriter, Source};

    fn pack(files: &[(&str, &str)]) -> Pack {
        let mut writer = PackWriter::new();
        let manifest = r#"(title: "Hill", kind: "track", author: "someone")"#;
        if !files.iter().any(|(name, _)| *name == MANIFEST) {
            writer.add(MANIFEST, manifest.into(), true).unwrap();
        }
        for (name, text) in files {
            writer.add(name, text.as_bytes().to_vec(), true).unwrap();
        }
        Pack::from_bytes(writer.to_bytes()).unwrap()
    }

    fn problems(files: &[(&str, &str)], rules: &str) -> String {
        let rules = ron::from_str(rules).expect("rules");
        check(&pack(files), &rules, &|name| name.starts_with("parts/")).join("\n")
    }

    #[test]
    fn a_sound_package_has_no_problems() {
        let main = r#"(children: [
            (prefab: Some("parts/start.ron")),
            (prefab: Some("package:bend.ron"), transform: (translation: (9.0, 0.0, 0.0))),
        ])"#;
        let bend = r#"(children: [(prefab: Some("parts/road.ron"))])"#;
        let rules = r#"(kinds: ["track"], assets: Some(["parts/*"]), components: Some([]),
            sections: Some([]), bounds: Some(((-10.0, -1.0, -10.0), (10.0, 1.0, 10.0))),
            counts: [(prefab: "parts/start.ron", min: 1, max: 1)], max_entities: 4)"#;
        let files = [("main.ron", main), ("bend.ron", bend)];
        assert_eq!(problems(&files, rules), "");
        // Served under any name, its own files are still found.
        let installed = crate::Installed::new(pack(&files), "user/hill");
        let text = String::from_utf8(installed.read("main.ron").unwrap()).unwrap();
        assert!(text.contains("\"user/hill/bend.ron\""), "{text}");
        assert_eq!(installed.size("main.ron").unwrap(), text.len() as u64);
    }

    #[test]
    fn a_games_rules_are_held_to() {
        let main = r#"(children: [
            (name: Some("far"), transform: (translation: (99.0, 0.0, 0.0))),
            (prefab: Some("parts/secret.ron")), (prefab: Some("parts/road.ron")),
            (components: [(type: "Cheat")]), (point_light: Some(())),
        ])"#;
        let rules = r#"(kinds: ["house"], bounds: Some(((-9.0, -9.0, -9.0), (9.0, 9.0, 9.0))))"#;
        assert!(problems(&[("main.ron", main)], rules).contains("its kind is `track`"));
        let rules = r#"(assets: Some(["parts/road.ron"]), components: Some(["Door"]),
            sections: Some(["mesh"]), bounds: Some(((-9.0, -9.0, -9.0), (9.0, 9.0, 9.0))),
            counts: [(prefab: "parts/start.ron", min: 1), (prefab: "parts/**", max: 1)])"#;
        let found = problems(&[("main.ron", main), ("x.exe", "")], rules);
        for needle in [
            "far is out of bounds",
            "uses `parts/secret.ron`",
            "a `Cheat`",
            "`point_light` section",
            "0 of `parts/start.ron`, and needs 1",
            "2 of `parts/**`, and may have 1",
            "`x.exe` is not a file",
        ] {
            assert!(found.contains(needle), "{needle} is not in:\n{found}");
        }
        assert!(problems(&[("main.ron", main)], "(max_entities: 3)").contains("more than 3"));
        assert!(problems(&[("main.ron", main)], "(max_bytes: 9)").contains("may come to 9"));
    }

    #[test]
    fn the_numbers_of_a_part_are_no_files() {
        let part =
            r#"(values: {"front.spring": Set(3), "price": Add(1)}, prefab: "game/wing.ron")"#;
        let files = [("main.ron", "()"), ("a.part.ron", part)];
        let rules = r#"(assets: Some(["parts/**"]))"#;
        let found = problems(&files, rules);
        assert!(found.contains("game/wing.ron"), "{found}");
        assert!(!found.contains("front.spring"), "{found}");
    }

    #[test]
    fn nothing_reaches_outside_however_it_is_written() {
        for path in [
            r#""../../secrets.png""#,
            r#""/etc/x.png""#,
            r#""C:/x.png""#,
            r#""https://x.test/x.png""#,
            r#""a\\..\\b.png""#,
            r#""\x2e\u{2e}/x.png""#,
            r##"r#"../x.png"#"##,
            r#""package:gone.ron""#,
            r#""package:../x.ron""#,
            // A quote in a comment or a character does not hide what follows it.
            "/* \" */ \"../x.png\"",
            "// \"\n\"../x.png\"",
            "'\"' \"../x.png\"",
        ] {
            let found = problems(&[("main.ron", "()"), ("look.ron", path)], "()");
            let refused =
                found.contains("outside the game") || found.contains("not in the package");
            assert!(refused, "{path}: {found}");
        }
        let fine = "\"parts/road.ron\" 'a' // it's\n\"up and/or down\" \"a..b\"";
        assert_eq!(
            problems(&[("main.ron", "()"), ("look.ron", fine)], "()"),
            ""
        );
    }

    #[test]
    fn packages_that_are_not_whole_are_refused() {
        assert!(problems(&[], "()").contains("it has no `main.ron`"));
        assert!(problems(&[("main.ron", "(children: 1)")], "()").contains("cannot be read"));
        let round = r#"(children: [(prefab: Some("package:main.ron"))])"#;
        assert!(problems(&[("main.ron", round)], "()").contains("made of itself"));
        assert!(
            problems(&[(MANIFEST, "(title: \"\")"), ("main.ron", "()")], "()").contains("title")
        );
        assert!(problems(&[(MANIFEST, "(format: 2)")], "()").contains("format 2"));
        let empty = PackWriter::new().to_bytes();
        let empty = Pack::from_bytes(empty).unwrap();
        assert!(check(&empty, &Rules::default(), &|_| true)[0].contains("content.ron"));
        assert!(
            problems(&[("main.ron", "()"), ("a.graph.ron", "()")], "()").contains("visual script")
        );
        // Doubling prefabs: 2^30 entities stop being counted long before.
        let mut files: Vec<(String, String)> = (0..30)
            .map(|i| {
                let next = format!("(prefab: Some(\"package:{}.ron\"))", i + 1);
                (format!("{i}.ron"), format!("(children: [{next}, {next}])"))
            })
            .collect();
        files.push(("30.ron".into(), "()".into()));
        files.push((
            "main.ron".into(),
            "(prefab: Some(\"package:0.ron\"))".into(),
        ));
        let files: Vec<_> = files
            .iter()
            .map(|(n, t)| (n.as_str(), t.as_str()))
            .collect();
        assert!(problems(&files, "()").contains("more than 20000 entities"));
    }

    #[test]
    fn a_model_may_not_name_other_files() {
        let rules = "(files: [\"**/*.ron\", \"**/*.gltf\", \"**/*.glb\"])";
        let out = r#"{"images": [{"uri": "../../x.png"}]}"#;
        let own = r#"{"images": [{"uri": "data:image/png;base64,AA"}], "scene": 0}"#;
        let files = |model| [("main.ron", "()"), ("m.gltf", model)];
        assert!(problems(&files(out), rules).contains("outside itself"));
        assert_eq!(problems(&files(own), rules), "");
        let mut glb = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        glb.extend((out.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(out.as_bytes());
        assert!(!whole_model(&glb) && !whole_model(b"glTF"));
    }

    #[test]
    fn a_folder_becomes_a_package_and_back() {
        let dir = std::env::temp_dir().join(format!("ackee-content-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("parts")).unwrap();
        std::fs::write(dir.join(MANIFEST), "(title: \"Hill\", version: \"2.1.0\")").unwrap();
        std::fs::write(dir.join("main.ron"), "()").unwrap();
        std::fs::write(dir.join("parts/a.txt"), "a").unwrap();
        std::fs::write(dir.join(".secret"), "no").unwrap();
        let out = dir.join("hill.ackpak");
        let first = crate::pack_folder(&dir, &out).unwrap();
        assert_eq!(first.version, "2.1.0");
        let pack = Pack::open(&out).unwrap();
        let names: Vec<_> = pack.entries().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["content.ron", "main.ron", "parts/a.txt"]);
        assert_eq!(manifest(&pack).unwrap(), first);
        // Packed again over itself, it is the same content.
        let before = crate::hash(&pack);
        crate::pack_folder(&dir, &out).unwrap();
        assert_eq!(crate::hash(&Pack::open(&out).unwrap()), before);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(crate::is_name("my-track_2") && !crate::is_name("../x") && !crate::is_name(""));
    }
}
