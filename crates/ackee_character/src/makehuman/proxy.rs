//! A `.mhclo`: how a part — an eye, a tooth, a garment, a hair card — is tied to the base mesh
//! it was authored against, so that it follows the base wherever the sliders put it.
//!
//! # The format, as the files themselves state it
//!
//! A header of `<key> <value>` lines, then `verts 0`, then one line per vertex of the part's
//! own OBJ. More header keys may follow `verts 0` before the numbers start, so a line counts as
//! a vertex only when its first word is a whole number.
//!
//! A vertex line is either
//!
//! - one index, which pins the part's vertex to that base vertex exactly; or
//! - three base vertex indices, three barycentric weights and three offsets.
//!
//! The offsets are in the units of the base mesh, scaled per axis. `x_scale a b d` names two
//! base vertices and the distance `d` between them on that axis **on the figure the part was
//! authored against**; the offset is multiplied by the distance between those two vertices on
//! the figure it is being fitted to, over `d`. That is what keeps a collar on the neck of a
//! thick figure and a thin one.
//!
//! `delete_verts` follows the vertex block: whitespace-separated indices, with `a - b` for a
//! run, naming the base vertices the part covers. A garment's is what stops a knee coming
//! through a trouser leg.

use std::collections::BTreeMap;

use super::MakeHumanError;

/// How one vertex of a part is tied to the base.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tie {
    /// Exactly where a base vertex is.
    Pinned { vertex: u32 },
    /// A weighted average of three base vertices, plus an offset in the base's units.
    Woven {
        vertices: [u32; 3],
        weights: [f32; 3],
        offset: [f32; 3],
    },
}

/// A `.mhclo` as far as fitting needs it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mhclo {
    pub name: String,
    /// The part's own mesh, relative to the `.mhclo`.
    pub obj_file: String,
    /// The `.mhmat`, relative to the `.mhclo`, where the file names one.
    pub material: Option<String>,
    /// Per axis: the two base vertices measured and the distance between them on the figure
    /// the part was authored against.
    pub scale: [Option<(u32, u32, f32)>; 3],
    pub ties: Vec<Tie>,
    /// Base vertices the part covers, sorted and without duplicates.
    pub delete_verts: Vec<u32>,
}

impl Mhclo {
    /// The factor each axis of an offset is multiplied by, on a given figure.
    ///
    /// An axis the file said nothing about, or whose two vertices have collapsed onto each
    /// other, is left at one rather than at zero or infinity.
    pub fn factors(&self, positions: &[[f32; 3]]) -> [f32; 3] {
        let mut factors = [1.0f32; 3];
        for (axis, factor) in factors.iter_mut().enumerate() {
            let Some((first, second, reference)) = self.scale[axis] else {
                continue;
            };
            let (Some(a), Some(b)) = (
                positions.get(first as usize),
                positions.get(second as usize),
            ) else {
                continue;
            };
            let measured = (a[axis] - b[axis]).abs();
            if reference.abs() > 1.0e-6 && measured > 1.0e-9 {
                *factor = measured / reference;
            }
        }
        factors
    }

    /// Where the part's vertices sit on a figure.
    pub fn fit(&self, positions: &[[f32; 3]]) -> Vec<[f32; 3]> {
        let factors = self.factors(positions);
        let at = |vertex: u32| positions.get(vertex as usize).copied().unwrap_or([0.0; 3]);
        self.ties
            .iter()
            .map(|tie| match tie {
                Tie::Pinned { vertex } => at(*vertex),
                Tie::Woven {
                    vertices,
                    weights,
                    offset,
                } => {
                    let mut point = [0.0f32; 3];
                    for corner in 0..3 {
                        let position = at(vertices[corner]);
                        for axis in 0..3 {
                            point[axis] += position[axis] * weights[corner];
                        }
                    }
                    for axis in 0..3 {
                        point[axis] += offset[axis] * factors[axis];
                    }
                    point
                }
            })
            .collect()
    }
}

/// Parses a `.mhclo`.
pub fn parse(text: &str, path: &str) -> Result<Mhclo, MakeHumanError> {
    let mut mhclo = Mhclo::default();
    let mut in_verts = false;
    let mut in_delete = false;
    let mut deletes: Vec<u32> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let fail = |message: &str| MakeHumanError::Mhclo {
            path: path.to_owned(),
            line: number + 1,
            message: message.to_owned(),
        };
        let numeric = words[0].parse::<u32>();
        // A run of whole numbers belongs to whichever block is open; anything else is a key,
        // which is how a `material` line after `verts 0` reads as a key and not as a vertex.
        if let Ok(first) = numeric {
            if in_delete {
                deletes.extend(run(&words).map_err(|m| fail(&m))?);
                continue;
            }
            if in_verts {
                mhclo.ties.push(tie(first, &words).ok_or_else(|| {
                    fail("a vertex is one index, or three indices with weights and offsets")
                })?);
                continue;
            }
        }
        in_delete = false;
        match words[0] {
            "verts" => in_verts = true,
            "delete_verts" => {
                in_verts = false;
                in_delete = true;
                deletes.extend(run(&words[1..]).map_err(|m| fail(&m))?);
            }
            "name" => mhclo.name = words[1..].join(" "),
            "obj_file" => mhclo.obj_file = words[1..].join(" "),
            "material" => mhclo.material = Some(words[1..].join(" ")),
            "x_scale" | "y_scale" | "z_scale" => {
                let axis = match words[0].as_bytes()[0] {
                    b'x' => 0,
                    b'y' => 1,
                    _ => 2,
                };
                if words.len() < 4 {
                    return Err(fail("a scale is two vertices and a distance"));
                }
                let first = words[1].parse().map_err(|_| fail("not a vertex index"))?;
                let second = words[2].parse().map_err(|_| fail("not a vertex index"))?;
                let reference = words[3].parse().map_err(|_| fail("not a distance"))?;
                mhclo.scale[axis] = Some((first, second, reference));
            }
            _ => {}
        }
    }
    deletes.sort_unstable();
    deletes.dedup();
    mhclo.delete_verts = deletes;
    if mhclo.ties.is_empty() {
        return Err(MakeHumanError::Mhclo {
            path: path.to_owned(),
            line: 0,
            message: "the file ties no vertices to the base".into(),
        });
    }
    Ok(mhclo)
}

fn tie(first: u32, words: &[&str]) -> Option<Tie> {
    if words.len() == 1 {
        return Some(Tie::Pinned { vertex: first });
    }
    if words.len() < 9 {
        return None;
    }
    let mut vertices = [first, 0, 0];
    for corner in 1..3 {
        vertices[corner] = words[corner].parse().ok()?;
    }
    let mut weights = [0.0f32; 3];
    let mut offset = [0.0f32; 3];
    for corner in 0..3 {
        weights[corner] = words[3 + corner].parse().ok()?;
        offset[corner] = words[6 + corner].parse().ok()?;
    }
    Some(Tie::Woven {
        vertices,
        weights,
        offset,
    })
}

/// A line of `delete_verts`: whole numbers, with `a - b` standing for the run from `a` to `b`.
fn run(words: &[&str]) -> Result<Vec<u32>, String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let first: u32 = words[index]
            .parse()
            .map_err(|_| format!("`{}` is not a vertex index", words[index]))?;
        if words.get(index + 1) == Some(&"-") {
            let last: u32 = words
                .get(index + 2)
                .and_then(|word| word.parse().ok())
                .ok_or_else(|| "a run is `first - last`".to_owned())?;
            out.extend(first..=last.max(first));
            index += 3;
        } else {
            out.push(first);
            index += 1;
        }
    }
    Ok(out)
}

/// Reads every `.mhclo` a build names, keyed by the path it was named by.
pub fn read_all<'a>(
    paths: impl Iterator<Item = &'a std::path::Path>,
) -> Result<BTreeMap<String, Mhclo>, MakeHumanError> {
    let mut all = BTreeMap::new();
    for path in paths {
        let text = std::fs::read_to_string(path).map_err(|error| MakeHumanError::Io {
            path: path.to_owned(),
            message: error.to_string(),
        })?;
        let key = path.display().to_string();
        all.insert(key.clone(), parse(&text, &key)?);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MHCLO: &str = "\
# a part of two vertices
name Test part
obj_file test.obj
x_scale 0 1 2.0
y_scale 0 2 1.0
z_scale 0 1 1.0
verts 0
material test.mhmat
0 1 2 0.5 0.25 0.25 1.0 0.0 0.0
3
delete_verts
0 - 2 5
7
";

    fn positions() -> Vec<[f32; 3]> {
        vec![
            [0.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [9.0, 9.0, 9.0],
        ]
    }

    #[test]
    fn a_header_key_after_the_vertex_block_is_still_a_key() {
        let mhclo = parse(MHCLO, "test.mhclo").unwrap();
        assert_eq!(mhclo.name, "Test part");
        assert_eq!(mhclo.obj_file, "test.obj");
        assert_eq!(mhclo.material.as_deref(), Some("test.mhmat"));
        assert_eq!(mhclo.ties.len(), 2);
        assert_eq!(mhclo.ties[1], Tie::Pinned { vertex: 3 });
        assert_eq!(mhclo.delete_verts, [0, 1, 2, 5, 7]);
    }

    #[test]
    fn an_offset_is_scaled_by_what_the_figure_measures_over_what_the_file_says() {
        let mhclo = parse(MHCLO, "test.mhclo").unwrap();
        // x: |0 - 4| over 2 is two; y: |0 - 2| over 1 is two; z: both vertices share a z, so
        // the axis is left alone.
        assert_eq!(mhclo.factors(&positions()), [2.0, 2.0, 1.0]);
        let fitted = mhclo.fit(&positions());
        // (0,0,0) at a half, (4,0,0) at a quarter and (0,2,0) at a quarter, plus (1,0,0)
        // doubled.
        assert_eq!(fitted[0], [3.0, 0.5, 0.0]);
        assert_eq!(fitted[1], [9.0, 9.0, 9.0]);
    }

    #[test]
    fn a_file_that_ties_nothing_is_refused() {
        let error = parse("name Nothing\nverts 0\n", "empty.mhclo").unwrap_err();
        assert!(error.to_string().contains("ties no vertices"), "{error}");
    }
}
