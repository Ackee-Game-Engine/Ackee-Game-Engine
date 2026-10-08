//! Packs in layers (Phase 44a): what a stack of packs shows mounted one over another, the
//! patch that takes one stack to another, and a pack split into chunks.

use std::collections::BTreeMap;
use std::io;

use crate::pack::{Pack, PackEntry, PackWriter};

/// The files a stack of packs shows when mounted in order, each over the ones before it: by
/// name, the pack (its index) and entry that has it. A later pack's removal hides the file.
pub fn layered(packs: &[Pack]) -> BTreeMap<String, (usize, &PackEntry)> {
    let mut files = BTreeMap::new();
    for (index, pack) in packs.iter().enumerate() {
        for entry in pack.entries() {
            if entry.is_removed() {
                files.remove(&entry.name);
            } else {
                files.insert(entry.name.clone(), (index, entry));
            }
        }
    }
    files
}

/// What a patch holds.
#[derive(Debug, Default)]
pub struct Patch {
    pub writer: PackWriter,
    /// Files whose contents changed or that are new.
    pub changed: Vec<String>,
    /// Files the new stack no longer has.
    pub removed: Vec<String>,
}

/// The pack that, mounted over `old`, shows exactly what `new` shows: the files that are new or
/// whose contents differ (compared by size and hash, then bytes), and a removal for each file
/// `new` no longer has. Unchanged files are left out, whichever pack of the stack holds them.
pub fn patch(old: &[Pack], new: &[Pack]) -> io::Result<Patch> {
    let before = layered(old);
    let after = layered(new);
    let mut out = Patch::default();
    for (name, (index, entry)) in &after {
        let same = match before.get(name) {
            Some((old_index, old_entry)) => {
                old_entry.size == entry.size
                    && old_entry.hash() == entry.hash()
                    && old[*old_index].read(name)? == new[*index].read(name)?
            }
            None => false,
        };
        if same {
            continue;
        }
        let data = new[*index].read(name)?.expect("the pack lists it");
        out.writer.add(name, data, entry.is_compressed())?;
        out.changed.push(name.clone());
    }
    for name in before.keys() {
        if !after.contains_key(name) {
            out.writer.remove(name)?;
            out.removed.push(name.clone());
        }
    }
    Ok(out)
}

/// Whether a pack path matches a pattern: `*` matches within one directory name, `**` any
/// number of whole directories (`music/**`, `textures/*.ktx2`, `**/*.ogg`).
pub fn glob_match(pattern: &str, name: &str) -> bool {
    fn segments(pattern: &[&str], name: &[&str]) -> bool {
        match (pattern.first(), name.first()) {
            (None, None) => true,
            (Some(&"**"), _) => {
                segments(&pattern[1..], name) || (!name.is_empty() && segments(pattern, &name[1..]))
            }
            (Some(p), Some(n)) => {
                segment(p.as_bytes(), n.as_bytes()) && segments(&pattern[1..], &name[1..])
            }
            _ => false,
        }
    }
    fn segment(pattern: &[u8], name: &[u8]) -> bool {
        match (pattern.first(), name.first()) {
            (None, None) => true,
            (Some(b'*'), _) => {
                segment(&pattern[1..], name) || (!name.is_empty() && segment(pattern, &name[1..]))
            }
            (Some(b'?'), Some(_)) => segment(&pattern[1..], &name[1..]),
            (Some(p), Some(n)) => p == n && segment(&pattern[1..], &name[1..]),
            _ => false,
        }
    }
    let pattern: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let name: Vec<&str> = name.split('/').collect();
    segments(&pattern, &name)
}

/// Splits a pack by rules: each file goes to the first rule (a name and its patterns) that
/// matches it, or stays in the base. The base, then each rule's pack in order (empty ones too).
pub fn split(
    pack: &Pack,
    rules: &[(String, Vec<String>)],
) -> io::Result<(PackWriter, Vec<PackWriter>)> {
    let mut base = PackWriter::new();
    let mut chunks: Vec<PackWriter> = rules.iter().map(|_| PackWriter::new()).collect();
    for entry in pack.entries() {
        if entry.is_removed() {
            base.remove(&entry.name)?;
            continue;
        }
        let data = pack.read(&entry.name)?.expect("the pack lists it");
        let target = rules
            .iter()
            .position(|(_, patterns)| patterns.iter().any(|p| glob_match(p, &entry.name)));
        match target {
            Some(index) => chunks[index].add(&entry.name, data, entry.is_compressed())?,
            None => base.add(&entry.name, data, entry.is_compressed())?,
        }
    }
    Ok((base, chunks))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(files: &[(&str, &str)], removed: &[&str]) -> Pack {
        let mut writer = PackWriter::new();
        for (name, data) in files {
            writer.add(name, data.as_bytes().to_vec(), true).unwrap();
        }
        for name in removed {
            writer.remove(name).unwrap();
        }
        Pack::from_bytes(writer.to_bytes()).unwrap()
    }

    fn shown(packs: &[Pack]) -> Vec<(String, Vec<u8>)> {
        layered(packs)
            .into_iter()
            .map(|(name, (index, _))| {
                let data = packs[index].read(&name).unwrap().unwrap();
                (name, data)
            })
            .collect()
    }

    #[test]
    fn patterns() {
        assert!(glob_match("music/**", "music/a.ogg"));
        assert!(glob_match("music/**", "music/boss/a.ogg"));
        assert!(!glob_match("music/**", "musicals/a.ogg"));
        assert!(glob_match("textures/*.ktx2", "textures/grass.ktx2"));
        assert!(!glob_match("textures/*.ktx2", "textures/far/grass.ktx2"));
        assert!(glob_match("**/*.ogg", "sounds/amb/wind.ogg"));
        assert!(glob_match("**/*.ogg", "wind.ogg"));
        assert!(glob_match("level?.ron", "level2.ron"));
        assert!(!glob_match("level.ron", "levels/level.ron"));
    }

    #[test]
    fn a_patch_over_the_old_stack_shows_the_new_one() {
        // The old game: a base and a music chunk.
        let old = [
            pack(
                &[("level.ron", "v1"), ("a.png", "same"), ("gone.ron", "x")],
                &[],
            ),
            pack(&[("music/theme.ogg", "tune")], &[]),
        ];
        // The new: the level changed, a file gone, one new, the music unchanged.
        let new = [
            pack(
                &[("level.ron", "v2"), ("a.png", "same"), ("new.ron", "n")],
                &[],
            ),
            pack(&[("music/theme.ogg", "tune")], &[]),
        ];
        let patch = patch(&old, &new).unwrap();
        assert_eq!(patch.changed, ["level.ron", "new.ron"]);
        assert_eq!(patch.removed, ["gone.ron"]);
        let patched: Vec<Pack> = old
            .into_iter()
            .chain([Pack::from_bytes(patch.writer.to_bytes()).unwrap()])
            .collect();
        assert_eq!(shown(&patched), shown(&new));
        // A second patch over the first is just as exact, and an unchanged game patches nothing.
        let again = super::patch(&patched, &new).unwrap();
        assert!(again.changed.is_empty() && again.removed.is_empty());
    }

    #[test]
    fn a_split_pack_mounted_back_together_is_the_pack() {
        let whole = pack(
            &[
                ("level.ron", "l"),
                ("music/a.ogg", "a"),
                ("music/b/c.ogg", "c"),
                ("textures/t.ktx2", "t"),
                ("textures/far/t.ktx2", "f"),
            ],
            &[],
        );
        let rules = vec![
            ("music".to_owned(), vec!["music/**".to_owned()]),
            ("near".to_owned(), vec!["textures/*.ktx2".to_owned()]),
            ("empty".to_owned(), vec!["nothing/**".to_owned()]),
        ];
        let (base, chunks) = split(&whole, &rules).unwrap();
        assert_eq!(base.len(), 2);
        assert_eq!(
            chunks.iter().map(PackWriter::len).collect::<Vec<_>>(),
            [2, 1, 0]
        );
        let stack: Vec<Pack> = std::iter::once(base)
            .chain(chunks)
            .map(|w| Pack::from_bytes(w.to_bytes()).unwrap())
            .collect();
        assert_eq!(shown(&stack), shown(&[whole]));
    }
}
