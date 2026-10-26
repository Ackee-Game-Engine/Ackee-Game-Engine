//! Gameplay tags (Phase 54a): dotted names (`Status.Burning`, `Weapon.Rifle`) declared in a
//! project's `tags.ron`, carried by entities, and matched with their parents, so asking for
//! `Status` finds anything burning, frozen or stunned.
//!
//! Tags are kept as names, sorted, rather than as numbers from the registry: a save, a network
//! message and a scene file all write the name, and a set of a handful of short strings costs
//! nothing a game would notice. The registry is for checking: a tag nobody declared is a typo.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The file a project declares its tags in, under the asset directory.
pub const TAGS_FILE: &str = "tags.ron";

/// Whether `tag` is `query` or one of its children: `Status.Burning` matches `Status` and
/// `Status.Burning`, not `Stat` or `Status.Burn`.
pub fn matches(tag: &str, query: &str) -> bool {
    tag == query
        || (tag.len() > query.len()
            && tag.starts_with(query)
            && tag.as_bytes()[query.len()] == b'.')
}

/// Whether a name is a well-formed tag: dot-separated non-empty parts of letters, digits and
/// underscores.
pub fn is_valid(tag: &str) -> bool {
    !tag.is_empty()
        && tag.split('.').all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// `tags.ron`: the project's tags. Declaring `Status.Burning` declares `Status` too.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TagsFile {
    pub tags: Vec<String>,
    /// What each tag means, for the editor's picker.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub descriptions: BTreeMap<String, String>,
}

/// The declared tags and their parents.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagRegistry {
    tags: BTreeSet<String>,
    descriptions: BTreeMap<String, String>,
}

impl TagRegistry {
    /// The tags a file declares, with every parent of each.
    pub fn from_file(file: &TagsFile) -> Result<Self, String> {
        let mut tags = BTreeSet::new();
        for tag in &file.tags {
            if !is_valid(tag) {
                return Err(format!(
                    "`{tag}` is not a tag: dotted names of letters, digits and _"
                ));
            }
            for (i, c) in tag.char_indices() {
                if c == '.' {
                    tags.insert(tag[..i].to_owned());
                }
            }
            tags.insert(tag.clone());
        }
        Ok(Self {
            tags,
            descriptions: file.descriptions.clone(),
        })
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let file: TagsFile = ron::from_str(text).map_err(|e| e.to_string())?;
        Self::from_file(&file)
    }

    /// Whether a tag is declared.
    pub fn contains(&self, tag: &str) -> bool {
        self.tags.contains(tag)
    }

    /// Every declared tag, sorted (so parents come before their children).
    pub fn tags(&self) -> impl Iterator<Item = &str> {
        self.tags.iter().map(String::as_str)
    }

    /// What a tag means, if the file says.
    pub fn description(&self, tag: &str) -> Option<&str> {
        self.descriptions.get(tag).map(String::as_str)
    }

    /// The tags a set names that the registry does not declare: typos.
    pub fn undeclared<'a>(&self, tags: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        tags.into_iter().filter(|t| !self.contains(t)).collect()
    }
}

/// The tags an entity carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TagSet(BTreeSet<String>);

impl TagSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// A set of the given tags (malformed ones are left out).
    pub fn of<I: IntoIterator<Item = S>, S: Into<String>>(tags: I) -> Self {
        let mut set = Self::new();
        for tag in tags {
            set.add(tag.into());
        }
        set
    }

    /// Adds a tag. Whether it was new; false too for a malformed name.
    pub fn add(&mut self, tag: impl Into<String>) -> bool {
        let tag = tag.into();
        is_valid(&tag) && self.0.insert(tag)
    }

    /// Takes a tag away (exactly that tag, not its children). Whether it was there.
    pub fn remove(&mut self, tag: &str) -> bool {
        self.0.remove(tag)
    }

    /// Whether any tag in the set is `query` or under it.
    pub fn has(&self, query: &str) -> bool {
        self.0.iter().any(|tag| matches(tag, query))
    }

    /// Whether exactly this tag is in the set.
    pub fn has_exact(&self, tag: &str) -> bool {
        self.0.contains(tag)
    }

    /// Whether the set has any of the queries (false for none).
    pub fn has_any<'a>(&self, queries: impl IntoIterator<Item = &'a str>) -> bool {
        queries.into_iter().any(|q| self.has(q))
    }

    /// Whether the set has all of the queries (true for none).
    pub fn has_all<'a>(&self, queries: impl IntoIterator<Item = &'a str>) -> bool {
        queries.into_iter().all(|q| self.has(q))
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A test over a set: all of `all`, any of `any` (when it names any), none of `none`. What
/// scatter, behaviour, weather and smart-object filters take.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TagQuery {
    pub all: Vec<String>,
    pub any: Vec<String>,
    pub none: Vec<String>,
}

impl TagQuery {
    pub fn matches(&self, tags: &TagSet) -> bool {
        tags.has_all(self.all.iter().map(String::as_str))
            && (self.any.is_empty() || tags.has_any(self.any.iter().map(String::as_str)))
            && !tags.has_any(self.none.iter().map(String::as_str))
    }

    /// Whether it asks nothing (and so matches everything).
    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.any.is_empty() && self.none.is_empty()
    }

    /// A query written as text, the form the SDKs pass: tags separated by commas, each one
    /// required, `?` before one that is one of several (any), `!` before one that must be
    /// absent. `"Interaction.Sit, ?Furniture.Chair, ?Furniture.Bench, !Status.Broken"`.
    pub fn parse(text: &str) -> Self {
        let mut query = Self::default();
        for term in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            if let Some(tag) = term.strip_prefix('!') {
                query.none.push(tag.trim().to_owned());
            } else if let Some(tag) = term.strip_prefix('?') {
                query.any.push(tag.trim().to_owned());
            } else {
                query.all.push(term.to_owned());
            }
        }
        query
    }
}

impl std::fmt::Display for TagQuery {
    /// The text [`TagQuery::parse`] reads: required tags, then `?` ones, then `!` ones.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let terms = self
            .all
            .iter()
            .cloned()
            .chain(self.any.iter().map(|t| format!("?{t}")))
            .chain(self.none.iter().map(|t| format!("!{t}")));
        for (i, term) in terms.enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            f.write_str(&term)?;
        }
        Ok(())
    }
}

/// A [`TagQuery`] written as its text in a file (`tags: "Biome.Forest, !Area.Village"`):
/// `#[serde(with = "ackee_gameplay::tags::query_text")]`. Scatter layers and weather volumes
/// write their filters this way (Phase 54a).
pub mod query_text {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::TagQuery;

    pub fn serialize<S: Serializer>(query: &TagQuery, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&query.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<TagQuery, D::Error> {
        let text = String::deserialize(deserializer)?;
        let query = TagQuery::parse(&text);
        if let Some(bad) = query
            .all
            .iter()
            .chain(&query.any)
            .chain(&query.none)
            .find(|t| !super::is_valid(t))
        {
            return Err(serde::de::Error::custom(format!(
                "`{bad}` is not a tag: dotted names of letters, digits and _"
            )));
        }
        Ok(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parent_matches_its_children_and_nothing_else() {
        assert!(matches("Status.Burning", "Status"));
        assert!(matches("Status.Burning", "Status.Burning"));
        assert!(!matches("Status.Burning", "Stat"));
        assert!(!matches("Status.Burning", "Status.Burn"));
        assert!(!matches("Status", "Status.Burning"));
        let set = TagSet::of(["Status.Burning", "Weapon.Rifle"]);
        assert!(set.has("Status"));
        assert!(set.has_all(["Status", "Weapon"]));
        assert!(!set.has_all(["Status", "Armour"]));
        assert!(set.has_any(["Armour", "Weapon.Rifle"]));
        assert!(!set.has_exact("Status"));
    }

    #[test]
    fn declaring_a_tag_declares_its_parents() {
        let registry = TagRegistry::parse(
            r#"(tags: ["Status.Burning", "Status.Frozen", "Weapon.Rifle.Scoped"])"#,
        )
        .unwrap();
        let all: Vec<&str> = registry.tags().collect();
        assert_eq!(
            all,
            [
                "Status",
                "Status.Burning",
                "Status.Frozen",
                "Weapon",
                "Weapon.Rifle",
                "Weapon.Rifle.Scoped"
            ]
        );
        assert_eq!(
            registry.undeclared(["Status", "Stauts.Burning"]),
            ["Stauts.Burning"]
        );
        assert!(TagRegistry::parse(r#"(tags: ["Bad..Tag"])"#).is_err());
    }

    #[test]
    fn a_query_takes_all_any_and_none() {
        let query = TagQuery {
            all: vec!["Status".into()],
            any: vec!["Team.Red".into(), "Team.Blue".into()],
            none: vec!["Status.Dead".into()],
        };
        assert!(query.matches(&TagSet::of(["Status.Burning", "Team.Red"])));
        assert!(!query.matches(&TagSet::of(["Status.Burning"])));
        assert!(!query.matches(&TagSet::of(["Status.Dead", "Team.Blue"])));
        assert!(TagQuery::default().matches(&TagSet::new()));
    }

    #[test]
    fn a_query_reads_and_writes_as_text() {
        let query = TagQuery::parse(" Status , ?Team.Red,?Team.Blue, ! Status.Dead ");
        assert_eq!(
            query.to_string(),
            "Status, ?Team.Red, ?Team.Blue, !Status.Dead"
        );
        assert_eq!(TagQuery::parse(&query.to_string()), query);
        assert_eq!(TagQuery::default().to_string(), "");

        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Filter {
            #[serde(with = "query_text")]
            tags: TagQuery,
        }
        let filter: Filter = ron::from_str(r#"(tags: "Prey, !Status.Dead")"#).unwrap();
        assert_eq!(filter.tags, TagQuery::parse("Prey, !Status.Dead"));
        assert_eq!(
            ron::to_string(&filter).unwrap(),
            r#"(tags:"Prey, !Status.Dead")"#
        );
        assert!(ron::from_str::<Filter>(r#"(tags: "Bad..Tag")"#).is_err());
    }

    #[test]
    fn a_set_round_trips_as_a_list_of_names() {
        let set = TagSet::of(["B.C", "A"]);
        let text = ron::to_string(&set).unwrap();
        assert_eq!(text, r#"["A","B.C"]"#);
        assert_eq!(ron::from_str::<TagSet>(&text).unwrap(), set);
    }
}
