//! Wavefront OBJ, as much of it as a MakeHuman mesh uses.
//!
//! The reader [`crate::makehuman_import`] already has throws the groups away, which is fine for
//! a base that is one lump of geometry and no use at all for hm08: its 19,158 vertices are a
//! `body` group of 13,380, then a dozen `helper-*` shells that clothes and eyes are bound to,
//! then 125 eight-vertex `joint-*` cubes the skeleton is measured from. Only the first is
//! drawn, and the rest have to survive as far as the fitting.
//!
//! Two other things this reader does that the plain one does not. It keeps the corners of a
//! face as (vertex, texture coordinate) pairs rather than collapsing them, because hm08's face
//! is a texture chart of its own and a skin painted for it smears across the seam if the seam
//! is welded. And it keeps faces as they were written — quads, mostly — so that a group's
//! triangles can be produced later without guessing.

use std::collections::BTreeMap;
use std::ops::Range;

use super::MakeHumanError;

/// A face as the file wrote it: a corner is a vertex and, where the file gave one, a texture
/// coordinate.
pub type Face = Vec<(u32, Option<u32>)>;

/// An OBJ with its groups intact.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjFile {
    pub positions: Vec<[f32; 3]>,
    /// The `vt` list, `v` already flipped for glTF (OBJ counts it up from the bottom).
    pub texture: Vec<[f32; 2]>,
    pub faces: Vec<Face>,
    /// Each group's run of [`ObjFile::faces`], in the order the file names them. A name may
    /// appear more than once, so the ranges are collected per name.
    pub groups: BTreeMap<String, Vec<Range<usize>>>,
}

impl ObjFile {
    /// Every face of a group, in file order.
    pub fn group_faces(&self, name: &str) -> Vec<&Face> {
        self.groups
            .get(name)
            .into_iter()
            .flatten()
            .flat_map(|range| &self.faces[range.clone()])
            .collect()
    }

    /// Every face of every group whose name begins with `prefix`.
    pub fn faces_with_prefix(&self, prefix: &str) -> Vec<&Face> {
        self.groups
            .iter()
            .filter(|(name, _)| name.starts_with(prefix))
            .flat_map(|(_, ranges)| ranges)
            .flat_map(|range| &self.faces[range.clone()])
            .collect()
    }
}

/// Reads an OBJ. `v`, `vt`, `f` and `g` are the whole of what a MakeHuman mesh uses; anything
/// else is skipped.
pub fn parse(text: &str) -> Result<ObjFile, MakeHumanError> {
    let mut file = ObjFile::default();
    let mut group: Option<(String, usize)> = None;
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        let Some(keyword) = words.next() else {
            continue;
        };
        let fail = |message: &str| MakeHumanError::Obj {
            line: number + 1,
            message: message.to_owned(),
        };
        match keyword {
            "v" => {
                let values: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                if values.len() < 3 {
                    return Err(fail("a vertex needs three coordinates"));
                }
                file.positions.push([values[0], values[1], values[2]]);
            }
            "vt" => {
                let values: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                if values.len() < 2 {
                    return Err(fail("a texture coordinate needs two numbers"));
                }
                file.texture.push([values[0], 1.0 - values[1]]);
            }
            "g" | "o" => {
                let name = words.collect::<Vec<_>>().join(" ");
                close(&mut file, &mut group);
                group = Some((name, file.faces.len()));
            }
            "f" => {
                let mut corners: Face = Vec::new();
                for word in words {
                    let mut parts = word.split('/');
                    let vertex = resolve(parts.next().unwrap_or(""), file.positions.len())
                        .ok_or_else(|| fail("a face corner needs a vertex"))?;
                    let uv = parts
                        .next()
                        .filter(|w| !w.is_empty())
                        .and_then(|w| resolve(w, file.texture.len()));
                    corners.push((vertex, uv));
                }
                if corners.len() < 3 {
                    return Err(fail("a face needs at least three corners"));
                }
                file.faces.push(corners);
            }
            _ => {}
        }
    }
    close(&mut file, &mut group);
    if file.faces.is_empty() {
        return Err(MakeHumanError::Empty);
    }
    Ok(file)
}

fn close(file: &mut ObjFile, group: &mut Option<(String, usize)>) {
    if let Some((name, start)) = group.take()
        && start < file.faces.len()
    {
        file.groups
            .entry(name)
            .or_default()
            .push(start..file.faces.len());
    }
}

/// An OBJ index: one-based, or negative counting back from the end.
fn resolve(word: &str, count: usize) -> Option<u32> {
    let value: i64 = word.parse().ok()?;
    let index = if value > 0 {
        value - 1
    } else if value < 0 {
        count as i64 + value
    } else {
        return None;
    };
    (index >= 0 && (index as usize) < count).then_some(index as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBJ: &str = "\
# two groups, one quad each
v 0 0 0
v 1 0 0
v 1 1 0
v 0 1 0
v 0 0 1
vt 0 0
vt 1 0
vt 1 1
vt 0 1
g body
f 1/1 2/2 3/3 4/4
g helper-hat
f 1/1 2/2 5/3
";

    #[test]
    fn groups_keep_their_faces_and_a_corner_keeps_its_texture_coordinate() {
        let file = parse(OBJ).unwrap();
        assert_eq!(file.positions.len(), 5);
        assert_eq!(file.faces.len(), 2);
        assert_eq!(file.groups["body"], vec![0..1]);
        assert_eq!(file.groups["helper-hat"], vec![1..2]);
        assert_eq!(
            file.group_faces("body")[0],
            &[(0, Some(0)), (1, Some(1)), (2, Some(2)), (3, Some(3))]
        );
        // `v` is flipped on the way in, because glTF counts it down from the top.
        assert_eq!(file.texture[0], [0.0, 1.0]);
        assert_eq!(file.faces_with_prefix("helper-").len(), 1);
    }

    #[test]
    fn a_file_with_no_faces_and_a_short_vertex_are_both_refused() {
        assert!(matches!(parse("v 0 0 0\n"), Err(MakeHumanError::Empty)));
        assert!(matches!(
            parse("v 0 0\nf 1 1 1\n"),
            Err(MakeHumanError::Obj { line: 1, .. })
        ));
    }
}
