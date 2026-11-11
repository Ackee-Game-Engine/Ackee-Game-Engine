//! Typed saves (Phase 87e): save records as typed structures with versions and migrations.
//!
//! A scene save (Phase 39a) writes the whole world. Most of what a game keeps between runs is
//! smaller and has a shape of its own — a campaign's progress, unlocks, a profile's settings —
//! and changes shape as the game is developed. A **record** is that: a Rust structure (or, for
//! the other languages, a [`RecordSchema`] of named, typed fields) written with its kind and
//! version, and read back through the migrations that bring an older version up to date.
//!
//! The file is a slot as Phase 39a writes them — written beside itself and renamed, the old one
//! kept as `.bak` — with a header line of its own:
//!
//! ```text
//! // ackee-record 1 kind=progress version=3 fnv=9c1f5ab2d64e0f18
//! (coins: 120, level: 4)
//! ```
//!
//! **Migrations** run on the record's value, one version at a time, before it is read as the
//! structure: a [`SaveRecord::migrate`] written in Rust, or a schema's data steps (rename a
//! field, add one with a value, remove one, scale a number). A record written by a newer game
//! than the one reading it is refused rather than guessed at.
//!
//! The engine writes records on a worker and carries them to the store's cloud storage
//! (`ackee_engine::typed_saves`); this module is the format alone.

use std::path::{Path, PathBuf};

use ron::Value;
use ron::value::Map;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// The header's tag.
const MAGIC: &str = "// ackee-record 1";

/// The suffix of a record's file in the save directory.
pub const RECORD_SUFFIX: &str = ".record.ron";

/// The suffix of a record schema asset.
pub const SCHEMA_SUFFIX: &str = ".schema.ron";

/// A record type: a structure with a kind and a version, and how an older version becomes the
/// next.
pub trait SaveRecord: Serialize + DeserializeOwned {
    /// What the record is (`progress`): a file of another kind is refused.
    const KIND: &'static str;
    /// The version this code writes. Start at 1; raise it with each change of shape and add
    /// the step from the old one to [`SaveRecord::migrate`].
    const VERSION: u32;

    /// Brings a record written at `from` to `from + 1`. The default knows no steps.
    fn migrate(from: u32, value: Value) -> Result<Value, String> {
        let _ = value;
        Err(format!(
            "no migration from version {from} of `{}`",
            Self::KIND
        ))
    }
}

/// What a record file says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordHeader {
    pub kind: String,
    pub version: u32,
    pub checksum: u64,
}

/// Why a record did not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    /// No header, or a damaged one.
    NotARecord,
    /// The checksum does not match: the file is damaged.
    Damaged,
    /// A record of another kind.
    WrongKind {
        found: String,
        wanted: String,
    },
    /// Written by a newer game.
    TooNew {
        found: u32,
        known: u32,
    },
    /// A migration failed.
    Migration {
        from: u32,
        message: String,
    },
    /// The body does not read as the structure.
    Parse(String),
    Io(String),
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotARecord => f.write_str("it is not a save record"),
            Self::Damaged => f.write_str("the record is damaged: its checksum does not match"),
            Self::WrongKind { found, wanted } => {
                write!(f, "it is a `{found}` record, not a `{wanted}` one")
            }
            Self::TooNew { found, known } => write!(
                f,
                "it was written at version {found}, newer than the {known} this game knows"
            ),
            Self::Migration { from, message } => {
                write!(f, "migrating from version {from}: {message}")
            }
            Self::Parse(message) => write!(f, "it does not read: {message}"),
            Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RecordError {}

/// Where the record `slot` is in the save directory: `<dir>/<slot>.record.ron`, the name
/// cleaned as a slot's is.
pub fn record_path(dir: &Path, slot: &str) -> PathBuf {
    let scene = crate::save_slot::slot_path(dir, slot);
    let stem = scene
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    dir.join(format!("{stem}{RECORD_SUFFIX}"))
}

/// The text of a record: its header line and its body, as RON written the one way RON writes
/// it, so the same record is the same bytes wherever it is written.
pub fn encode_value(kind: &str, version: u32, value: &Value) -> Result<String, RecordError> {
    let body = ron::ser::to_string_pretty(value, pretty())
        .map_err(|e| RecordError::Parse(e.to_string()))?;
    Ok(with_header(kind, version, &body))
}

fn pretty() -> ron::ser::PrettyConfig {
    ron::ser::PrettyConfig::new()
        .new_line("\n".to_owned())
        .indentor("    ".to_owned())
}

fn with_header(kind: &str, version: u32, body: &str) -> String {
    format!(
        "{MAGIC} kind={kind} version={version} fnv={:016x}\n{body}\n",
        crate::save_slot::checksum(body.as_bytes())
    )
}

/// A record's text.
pub fn encode<T: SaveRecord>(record: &T) -> Result<String, RecordError> {
    let body = ron::ser::to_string_pretty(record, pretty())
        .map_err(|e| RecordError::Parse(e.to_string()))?;
    Ok(with_header(T::KIND, T::VERSION, &body))
}

/// The header and the body after it, the checksum checked.
pub fn split(text: &str) -> Result<(RecordHeader, &str), RecordError> {
    let (first, body) = text.split_once('\n').ok_or(RecordError::NotARecord)?;
    let rest = first
        .trim_end_matches('\r')
        .strip_prefix(MAGIC)
        .ok_or(RecordError::NotARecord)?;
    let (mut kind, mut version, mut sum) = (None, None, None);
    for field in rest.split_whitespace() {
        if let Some(v) = field.strip_prefix("kind=") {
            kind = Some(v.to_owned());
        } else if let Some(v) = field.strip_prefix("version=") {
            version = v.parse().ok();
        } else if let Some(v) = field.strip_prefix("fnv=") {
            sum = u64::from_str_radix(v, 16).ok();
        }
    }
    let header = RecordHeader {
        kind: kind.ok_or(RecordError::NotARecord)?,
        version: version.ok_or(RecordError::NotARecord)?,
        checksum: sum.ok_or(RecordError::NotARecord)?,
    };
    let body = body.strip_suffix('\n').unwrap_or(body);
    if crate::save_slot::checksum(body.as_bytes()) != header.checksum {
        return Err(RecordError::Damaged);
    }
    Ok((header, body))
}

/// Whether a file reads as a whole record: what may become a backup.
pub fn is_whole(text: &str) -> bool {
    split(text).is_ok()
}

/// A record's value at the version it was written at.
pub fn read_value(text: &str) -> Result<(RecordHeader, Value), RecordError> {
    let (header, body) = split(text)?;
    let value: Value = ron::from_str(body).map_err(|e| RecordError::Parse(e.to_string()))?;
    Ok((header, value))
}

/// Reads a record, migrating it to [`SaveRecord::VERSION`]: the record and the version it was
/// written at.
pub fn decode<T: SaveRecord>(text: &str) -> Result<(T, u32), RecordError> {
    let (header, mut value) = read_value(text)?;
    if header.kind != T::KIND {
        return Err(RecordError::WrongKind {
            found: header.kind,
            wanted: T::KIND.to_owned(),
        });
    }
    if header.version > T::VERSION {
        return Err(RecordError::TooNew {
            found: header.version,
            known: T::VERSION,
        });
    }
    for from in header.version..T::VERSION {
        value =
            T::migrate(from, value).map_err(|message| RecordError::Migration { from, message })?;
    }
    let record = value
        .into_rust::<T>()
        .map_err(|e| RecordError::Parse(e.to_string()))?;
    Ok((record, header.version))
}

/// Writes a record's text to a slot the way Phase 39a writes one: beside itself, renamed, the
/// old whole one kept as `.bak`.
pub fn write_text(path: &Path, text: &str) -> Result<(), RecordError> {
    crate::save_slot::write_text_checked(path, text, &is_whole)
        .map_err(|e| RecordError::Io(e.to_string()))
}

/// Reads a record file, falling back to its `.bak` when the file is missing or damaged. A
/// whole record this code may not read (another kind, a newer version, a migration that fails)
/// is that error: the backup is older, and reading it would lose what the newer one holds.
pub fn load<T: SaveRecord>(path: &Path) -> Result<(T, u32), RecordError> {
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map_err(|e| RecordError::Io(format!("{}: {e}", path.display())))
            .and_then(|text| decode::<T>(&text))
    };
    match read(path) {
        Ok(found) => Ok(found),
        Err(
            error @ (RecordError::WrongKind { .. }
            | RecordError::TooNew { .. }
            | RecordError::Migration { .. }),
        ) => Err(error),
        Err(first) => read(&crate::save_slot::backup_path(path)).map_err(|_| first),
    }
}

// ----- Schemas: records as data ---------------------------------------------------------------

/// The type of a schema's field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldType {
    Bool,
    Int,
    Float,
    Text,
    /// A list of texts (unlocks, visited levels).
    TextList,
}

/// One field of a schema: its name, type and the value a new record starts with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaField {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: FieldType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

/// One step of a data migration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum MigrationStep {
    Rename {
        from: String,
        to: String,
    },
    /// A new field, with the value old records get.
    Add {
        field: String,
        value: Value,
    },
    Remove(String),
    /// A number times a factor (units changed).
    Scale {
        field: String,
        by: f64,
    },
}

/// The steps from version `from` to `from + 1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Migration {
    pub from: u32,
    pub steps: Vec<MigrationStep>,
}

/// `*.schema.ron`: a record type written as data, for gameplay that is not Rust (C++, graphs)
/// and for tools. Fields in order, a version, and the steps from each older version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordSchema {
    pub kind: String,
    pub version: u32,
    pub fields: Vec<SchemaField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<Migration>,
}

fn key(name: &str) -> Value {
    Value::String(name.to_owned())
}

/// A field's value checked against its type.
fn fits(ty: FieldType, value: &Value) -> bool {
    use ron::value::Number;
    match (ty, value) {
        (FieldType::Bool, Value::Bool(_)) | (FieldType::Text, Value::String(_)) => true,
        (FieldType::Int, Value::Number(n)) => !matches!(n, Number::F32(_) | Number::F64(_)),
        (FieldType::Float, Value::Number(_)) => true,
        (FieldType::TextList, Value::Seq(items)) => {
            items.iter().all(|v| matches!(v, Value::String(_)))
        }
        _ => false,
    }
}

fn zero(ty: FieldType) -> Value {
    match ty {
        FieldType::Bool => Value::Bool(false),
        FieldType::Int => Value::Number(0i64.into()),
        FieldType::Float => Value::Number(0.0f64.into()),
        FieldType::Text => Value::String(String::new()),
        FieldType::TextList => Value::Seq(Vec::new()),
    }
}

impl RecordSchema {
    pub fn parse(text: &str) -> Result<Self, String> {
        let schema: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        if schema.version == 0 {
            return Err("versions start at 1".into());
        }
        for field in &schema.fields {
            if let Some(default) = &field.default
                && !fits(field.ty, default)
            {
                return Err(format!(
                    "the default of `{}` is not a {:?}",
                    field.name, field.ty
                ));
            }
        }
        for from in 1..schema.version {
            if !schema.migrations.iter().any(|m| m.from == from) {
                return Err(format!("no migration from version {from}"));
            }
        }
        Ok(schema)
    }

    /// A new record: every field at its default.
    pub fn new_record(&self) -> Value {
        let mut map = Map::new();
        for field in &self.fields {
            map.insert(
                key(&field.name),
                field.default.clone().unwrap_or_else(|| zero(field.ty)),
            );
        }
        Value::Map(map)
    }

    /// Brings a value written at `from` to this version, step by step.
    pub fn migrate(&self, from: u32, mut value: Value) -> Result<Value, RecordError> {
        if from > self.version {
            return Err(RecordError::TooNew {
                found: from,
                known: self.version,
            });
        }
        for version in from..self.version {
            let migration = self.migrations.iter().find(|m| m.from == version).ok_or(
                RecordError::Migration {
                    from: version,
                    message: "no steps".into(),
                },
            )?;
            let Value::Map(map) = &mut value else {
                return Err(RecordError::Migration {
                    from: version,
                    message: "the record is not a structure".into(),
                });
            };
            for step in &migration.steps {
                apply_step(map, step).map_err(|message| RecordError::Migration {
                    from: version,
                    message,
                })?;
            }
        }
        Ok(value)
    }

    /// Checks a value against the fields: every field there, of its type, and nothing else.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        let Value::Map(map) = value else {
            return Err("the record is not a structure".into());
        };
        for field in &self.fields {
            match map.get(&key(&field.name)) {
                None => return Err(format!("`{}` is missing", field.name)),
                Some(v) if !fits(field.ty, v) => {
                    return Err(format!("`{}` is not a {:?}", field.name, field.ty));
                }
                _ => {}
            }
        }
        for (name, _) in map.iter() {
            let known =
                matches!(name, Value::String(n) if self.fields.iter().any(|f| f.name == *n));
            if !known {
                return Err(format!("`{name:?}` is not a field"));
            }
        }
        Ok(())
    }

    /// A record's text, its value checked.
    pub fn encode(&self, value: &Value) -> Result<String, RecordError> {
        self.check(value).map_err(RecordError::Parse)?;
        encode_value(&self.kind, self.version, value)
    }

    /// Reads a record of this schema, migrated and checked: the value and the version it was
    /// written at.
    pub fn decode(&self, text: &str) -> Result<(Value, u32), RecordError> {
        let (header, value) = read_value(text)?;
        if header.kind != self.kind {
            return Err(RecordError::WrongKind {
                found: header.kind,
                wanted: self.kind.clone(),
            });
        }
        let value = self.migrate(header.version, value)?;
        self.check(&value).map_err(RecordError::Parse)?;
        Ok((value, header.version))
    }
}

fn apply_step(map: &mut Map, step: &MigrationStep) -> Result<(), String> {
    match step {
        MigrationStep::Rename { from, to } => {
            let value = map
                .remove(&key(from))
                .ok_or_else(|| format!("there is no `{from}` to rename"))?;
            map.insert(key(to), value);
        }
        MigrationStep::Add { field, value } => {
            map.insert(key(field), value.clone());
        }
        MigrationStep::Remove(field) => {
            map.remove(&key(field));
        }
        MigrationStep::Scale { field, by } => {
            let value = map
                .get_mut(&key(field))
                .ok_or_else(|| format!("there is no `{field}` to scale"))?;
            let Value::Number(n) = value else {
                return Err(format!("`{field}` is not a number"));
            };
            *value = Value::Number((n.into_f64() * by).into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Version 1 kept `gold`; version 2 calls it `coins` and adds `level`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct ProgressV1 {
        gold: i32,
        name: String,
    }

    impl SaveRecord for ProgressV1 {
        const KIND: &'static str = "progress";
        const VERSION: u32 = 1;
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    struct Progress {
        coins: i32,
        name: String,
        level: u32,
    }

    impl SaveRecord for Progress {
        const KIND: &'static str = "progress";
        const VERSION: u32 = 2;

        fn migrate(from: u32, value: Value) -> Result<Value, String> {
            match (from, value) {
                (1, Value::Map(mut map)) => {
                    let gold = map.remove(&key("gold")).ok_or("no gold")?;
                    map.insert(key("coins"), gold);
                    map.insert(key("level"), Value::Number(1i64.into()));
                    Ok(Value::Map(map))
                }
                (from, _) => Err(format!("no step from {from}")),
            }
        }
    }

    #[test]
    fn a_record_migrates_from_version_n_to_n_plus_one() {
        let old = encode(&ProgressV1 {
            gold: 120,
            name: "Ada".into(),
        })
        .unwrap();
        assert!(
            old.starts_with("// ackee-record 1 kind=progress version=1 fnv="),
            "{old}"
        );
        let (progress, written) = decode::<Progress>(&old).unwrap();
        assert_eq!(written, 1);
        assert_eq!(
            progress,
            Progress {
                coins: 120,
                name: "Ada".into(),
                level: 1
            }
        );
        // Written again, it is a version 2 record that reads as it is.
        let new = encode(&progress).unwrap();
        assert_eq!(decode::<Progress>(&new).unwrap(), (progress.clone(), 2));
        // The old game refuses the newer record; the wrong kind and damage are named.
        assert_eq!(
            decode::<ProgressV1>(&new).unwrap_err(),
            RecordError::TooNew { found: 2, known: 1 }
        );
        let damaged = new.replace("Ada", "Bob");
        assert_eq!(
            decode::<Progress>(&damaged).unwrap_err(),
            RecordError::Damaged
        );
        assert_eq!(
            decode::<Progress>("(coins: 1)").unwrap_err(),
            RecordError::NotARecord
        );
        // The same record is the same bytes.
        assert_eq!(encode(&progress).unwrap(), new);
    }

    #[test]
    fn a_schema_migrates_checks_and_starts_new_records() {
        let v1 = RecordSchema::parse(
            r#"(kind: "profile", version: 1, fields: [
                (name: "gold", type: Int),
                (name: "volume", type: Float, default: Some(0.5)),
                (name: "legacy", type: Bool),
            ])"#,
        )
        .unwrap();
        let v2 = RecordSchema::parse(
            r#"(kind: "profile", version: 3, fields: [
                (name: "coins", type: Int),
                (name: "volume", type: Float),
                (name: "unlocks", type: TextList),
            ], migrations: [
                (from: 1, steps: [Rename(from: "gold", to: "coins"), Remove("legacy")]),
                (from: 2, steps: [Add(field: "unlocks", value: ["intro"]), Scale(field: "volume", by: 100.0)]),
            ])"#,
        )
        .unwrap();
        let mut old = v1.new_record();
        if let Value::Map(map) = &mut old {
            map.insert(key("gold"), Value::Number(7i64.into()));
        }
        let text = v1.encode(&old).unwrap();
        let (value, written) = v2.decode(&text).unwrap();
        assert_eq!(written, 1);
        let Value::Map(map) = &value else { panic!() };
        // RON reads a number back in the narrowest type that holds it.
        let number = |name: &str| match map.get(&key(name)) {
            Some(Value::Number(n)) => n.into_f64(),
            _ => f64::NAN,
        };
        assert_eq!(number("coins"), 7.0);
        assert_eq!(number("volume"), 50.0);
        assert_eq!(
            map.get(&key("unlocks")),
            Some(&Value::Seq(vec![Value::String("intro".into())]))
        );
        assert!(v2.check(&old).is_err(), "an old record is not a new one");
        assert!(
            RecordSchema::parse(r#"(kind: "x", version: 2, fields: [])"#)
                .unwrap_err()
                .contains("no migration from version 1")
        );
    }

    #[test]
    fn records_are_written_whole_and_fall_back_to_their_backup() {
        let dir = std::env::temp_dir().join(format!("ackee_records_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = record_path(&dir, "campaign 1");
        assert!(path.ends_with("campaign_1.record.ron"));
        let first = Progress {
            coins: 1,
            name: "a".into(),
            level: 1,
        };
        let second = Progress {
            coins: 2,
            ..first.clone()
        };
        write_text(&path, &encode(&first).unwrap()).unwrap();
        write_text(&path, &encode(&second).unwrap()).unwrap();
        assert_eq!(load::<Progress>(&path).unwrap().0, second);
        std::fs::write(&path, "// ackee-record 1 kind=progress version=2 fnv=0\n(").unwrap();
        assert_eq!(load::<Progress>(&path).unwrap().0, first, "the backup");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
