//! Where an asset's id, tags and licence are kept: a RON asset's header, or `<file>.meta.ron`
//! beside any other file (ADR 0105).
//!
//! A header is the leading lines of a RON file that start with [`HEADER_PREFIX`]. RON reads
//! them as comments, so every loader skips them; the cook strips them before it packs a file,
//! so nothing in a header ever reaches a cooked byte. Together the lines are one RON value, an
//! [`AssetMeta`]:
//!
//! ```text
//! //@ (
//! //@     id: "4c0f2b...",
//! //@     tags: ["prop"],
//! //@     refs: {"textures/brick.png": "8e1d..."},
//! //@ )
//! (entities: [...])
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::id::AssetId;

/// What every header line starts with.
pub const HEADER_PREFIX: &str = "//@";
/// The side-car that holds the meta of a file that is not RON: `brick.png.meta.ron`.
pub const META_SUFFIX: &str = ".meta.ron";
/// What a rename leaves at the old path: `brick.png.redirect.ron`.
pub const REDIRECT_SUFFIX: &str = ".redirect.ron";

/// An asset's identity and labels, as its header or side-car holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AssetMeta {
    /// Its id, once written; without one the id is derived from the path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<AssetId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// An SPDX licence expression (`CC0-1.0`), overriding what a `LICENSES.md` row says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
    /// Where the file came from when it came from outside the project: the page a Library
    /// download names. An asset with a source and no licence fails validation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The assets this one names, each with the id it had when the reference was written,
    /// so a reference outlives a move that left the path behind.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub refs: BTreeMap<String, AssetId>,
}

impl AssetMeta {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The meta as plain RON, as a side-car holds it.
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new()
            .indentor("    ".to_owned())
            .struct_names(false);
        let mut text = ron::ser::to_string_pretty(self, config).expect("meta serializes");
        text.push('\n');
        text
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
}

/// Whether a file keeps its meta in a header: RON files, other than side-cars and redirects.
pub fn keeps_header(name: &str) -> bool {
    name.ends_with(".ron") && !name.ends_with(META_SUFFIX) && !name.ends_with(REDIRECT_SUFFIX)
}

/// Whether a file is one of this crate's own: a meta side-car or a redirect. Neither is an
/// asset, and the cook packs neither.
pub fn is_bookkeeping(name: &str) -> bool {
    name.ends_with(META_SUFFIX) || name.ends_with(REDIRECT_SUFFIX)
}

/// The side-car beside `path`.
pub fn meta_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(META_SUFFIX);
    name.into()
}

/// The redirect a rename of `path` leaves.
pub fn redirect_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(REDIRECT_SUFFIX);
    name.into()
}

/// How many bytes at the start of `bytes` are header lines, line endings included. Zero when
/// the file has no header. A header must start the file.
pub fn header_len(bytes: &[u8]) -> usize {
    let mut at = 0;
    while bytes[at..].starts_with(HEADER_PREFIX.as_bytes()) {
        match bytes[at..].iter().position(|&b| b == b'\n') {
            Some(end) => at += end + 1,
            None => return bytes.len(),
        }
    }
    at
}

/// `bytes` without its header: what the cook packs and hashes.
pub fn strip_header(bytes: &[u8]) -> &[u8] {
    &bytes[header_len(bytes)..]
}

/// The header of a RON file's text, or `None` without one.
pub fn read_header(text: &str) -> Result<Option<AssetMeta>, String> {
    let len = header_len(text.as_bytes());
    if len == 0 {
        return Ok(None);
    }
    let body: String = text[..len]
        .lines()
        .map(|line| {
            let line = line.strip_prefix(HEADER_PREFIX).unwrap_or(line);
            line.strip_prefix(' ').unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n");
    AssetMeta::parse(&body)
        .map(Some)
        .map_err(|e| format!("the asset header does not read: {e}"))
}

/// `text` with its header replaced by `meta`'s (or taken away, for empty meta). The line
/// endings follow the file's own.
pub fn with_header(text: &str, meta: &AssetMeta) -> String {
    let body = &text[header_len(text.as_bytes())..];
    if meta.is_empty() {
        return body.to_owned();
    }
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::new();
    for line in meta.to_ron().lines() {
        out.push_str(HEADER_PREFIX);
        out.push(' ');
        out.push_str(line);
        out.push_str(newline);
    }
    out.push_str(body);
    out
}

/// `new_text` with the header `old_text` had, for a writer that replaces a whole RON file and
/// should not lose its id: the editor's saves keep headers through this.
pub fn keep_header(old_text: Option<&str>, new_text: &str) -> String {
    let Some(old) = old_text else {
        return new_text.to_owned();
    };
    let len = header_len(old.as_bytes());
    if len == 0 || header_len(new_text.as_bytes()) != 0 {
        return new_text.to_owned();
    }
    let mut out = old[..len].to_owned();
    out.push_str(new_text);
    out
}

/// The meta of the asset at `path` (absolute): its header, or its side-car, or nothing.
pub fn read_meta(path: &Path) -> Result<AssetMeta, String> {
    let name = path.to_string_lossy();
    if keeps_header(&name) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Ok(AssetMeta::default());
        };
        return Ok(read_header(&text)
            .map_err(|e| format!("`{}`: {e}", path.display()))?
            .unwrap_or_default());
    }
    match std::fs::read_to_string(meta_path(path)) {
        Ok(text) => AssetMeta::parse(&text).map_err(|e| format!("`{}`: {e}", path.display())),
        Err(_) => Ok(AssetMeta::default()),
    }
}

/// The file to write to give the asset at `path` the meta `meta`, and its new contents (`None`
/// removes a side-car that would be empty). For a RON asset that is the asset itself with a
/// new header; for anything else, its side-car.
pub fn meta_write(path: &Path, meta: &AssetMeta) -> Result<(PathBuf, Option<String>), String> {
    let name = path.to_string_lossy();
    if keeps_header(&name) {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        return Ok((path.to_owned(), Some(with_header(&text, meta))));
    }
    let side = meta_path(path);
    Ok((side, (!meta.is_empty()).then(|| meta.to_ron())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> AssetMeta {
        AssetMeta {
            id: Some(AssetId::derived("a.ron")),
            tags: vec!["prop".into(), "wood".into()],
            licence: Some("CC0-1.0".into()),
            source: None,
            refs: [("textures/brick.png".to_owned(), AssetId::derived("x"))].into(),
        }
    }

    #[test]
    fn a_header_round_trips_and_strips_to_the_body() {
        let body = "(entities: [(name: Some(\"Floor\"))])\n";
        let text = with_header(body, &meta());
        assert!(text.starts_with("//@ ("), "{text}");
        assert!(text.ends_with(body));
        assert_eq!(read_header(&text).unwrap(), Some(meta()));
        assert_eq!(strip_header(text.as_bytes()), body.as_bytes());
        // RON reads the file with its header as it reads the body.
        let with: ron::Value = ron::from_str(&text).unwrap();
        let without: ron::Value = ron::from_str(body).unwrap();
        assert_eq!(with, without);
        // Replacing the header leaves one header.
        let again = with_header(&text, &AssetMeta::default());
        assert_eq!(again, body);
        assert_eq!(read_header(body).unwrap(), None);
    }

    #[test]
    fn a_header_comes_before_ron_extensions_and_keeps_crlf() {
        let body = "#![enable(implicit_some)]\r\n(name: \"x\")\r\n";
        let text = with_header(body, &meta());
        assert!(text.contains("\r\n//@"), "{text}");
        let value: ron::Value = ron::from_str(&text).unwrap();
        assert_eq!(value, ron::from_str::<ron::Value>(body).unwrap());
        assert_eq!(strip_header(text.as_bytes()), body.as_bytes());
    }

    #[test]
    fn saves_keep_a_header() {
        let old = with_header("(a: 1)\n", &meta());
        let kept = keep_header(Some(&old), "(a: 2)\n");
        assert_eq!(read_header(&kept).unwrap(), Some(meta()));
        assert!(kept.ends_with("(a: 2)\n"));
        assert_eq!(keep_header(None, "(a: 2)\n"), "(a: 2)\n");
        assert_eq!(keep_header(Some("(a: 1)"), "(a: 2)"), "(a: 2)");
    }

    #[test]
    fn side_cars_are_named_after_their_file() {
        assert_eq!(
            meta_path(Path::new("t/brick.png")),
            PathBuf::from("t/brick.png.meta.ron")
        );
        assert!(keeps_header("level.ron"));
        assert!(!keeps_header("brick.png.meta.ron"));
        assert!(!keeps_header("brick.png"));
        assert!(is_bookkeeping("old.png.redirect.ron"));
    }
}
