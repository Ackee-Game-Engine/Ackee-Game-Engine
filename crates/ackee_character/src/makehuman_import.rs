//! Reading a base out of a Wavefront OBJ and a directory of `.target` files.
//!
//! # What this is, and what it is not
//!
//! MakeHuman's **assets** — its base mesh and its target library — are CC0, and this is how
//! somebody who has fetched them uses them as a base for the creator. MakeHuman's
//! **application code** is AGPL-3.0, and MPFB's is GPL: none of it was read and none of it was
//! ported, here or anywhere else in this crate. What is implemented here is two plain-text
//! formats. Wavefront OBJ is a published format older than most of us. A `.target` is one
//! `<vertex index> <dx> <dy> <dz>` per line with `#` comments, which this module implements
//! from that sentence.
//!
//! **This is the smaller of two doors into the same room.** [`crate::makehuman`] reads
//! MakeHuman's whole library where somebody has unpacked it — the mesh with its groups, the
//! rig, the skin weights, the proxy-fitted parts and the garments — and is what the pack in
//! `content/humans` is built with. This module reads an OBJ and a directory of targets and
//! nothing else, which is what somebody with a base of their own has. Neither downloads
//! anything; the table below names files on the user's own disk.
//!
//! # The table
//!
//! An OBJ has no skeleton, no expression names and no idea which of its targets is a slider,
//! so the user writes a `*.humanbase.ron` beside the files that says:
//!
//! ```ron
//! (
//!     obj: "base.obj",
//!     scale: 0.1,
//!     up_axis: Y,
//!     targets: "targets",
//!     sliders: {
//!         "macrodetails/universal-stature-tall.target": "body.height+",
//!         "macrodetails/universal-stature-short.target": "body.height-",
//!     },
//!     expressions: { "expression/smile01.target": "smile" },
//!     arkit: { "mouthSmileLeft": { "smile": 0.7 } },
//!     rig_from_generated_base: true,
//! )
//! ```
//!
//! Since an OBJ carries no rig at all, `rig_from_generated_base` transfers the generated
//! base's skeleton and skin weights onto the imported mesh through the same proxy binding an
//! outfit is fitted with. Without it the base comes back unskinned, and a character baked from
//! it is a shape with no animation.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_asset::{MaterialData, MeshData, ModelData, MorphTarget, Primitive};
use serde::{Deserialize, Serialize};

use crate::arkit::ArkitTable;
use crate::base::{BaseOptions, HumanBase};

/// The suffix of an import table.
pub const TABLE_SUFFIX: &str = ".humanbase.ron";

/// Which way is up in the source files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpAxis {
    /// glTF's, and this engine's: nothing is rotated.
    #[default]
    Y,
    /// Blender's and MakeHuman's: `(x, y, z)` becomes `(x, z, -y)`.
    Z,
}

impl UpAxis {
    fn convert(self, p: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Y => p,
            Self::Z => [p[0], p[2], -p[1]],
        }
    }
}

/// What the user writes beside the files they fetched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ImportTable {
    /// The base mesh, relative to the table.
    pub obj: String,
    /// Multiplies every coordinate; MakeHuman's decimetres become metres at 0.1.
    pub scale: f32,
    pub up_axis: UpAxis,
    /// The directory the target paths are relative to.
    pub targets: String,
    /// Target file to slider target name (`body.height+`).
    pub sliders: BTreeMap<String, String>,
    /// Target file to the name the base's own expression will carry.
    pub expressions: BTreeMap<String, String>,
    /// How those expressions add up to the fifty-two ARKit shapes.
    pub arkit: BTreeMap<String, BTreeMap<String, f32>>,
    /// Take the generated base's skeleton and skin weights, since an OBJ has neither.
    pub rig_from_generated_base: bool,
}

impl Default for ImportTable {
    fn default() -> Self {
        Self {
            obj: "base.obj".into(),
            scale: 1.0,
            up_axis: UpAxis::default(),
            targets: "targets".into(),
            sliders: BTreeMap::new(),
            expressions: BTreeMap::new(),
            arkit: BTreeMap::new(),
            rig_from_generated_base: true,
        }
    }
}

impl ImportTable {
    pub fn parse(text: &str, path: &Path) -> Result<Self, ImportError> {
        ron::from_str(text).map_err(|e| ImportError::Table {
            path: path.to_owned(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("import tables always serialize")
    }
}

/// What can go wrong on the way in.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportError {
    Io {
        path: PathBuf,
        message: String,
    },
    Table {
        path: PathBuf,
        message: String,
    },
    Obj {
        line: usize,
        message: String,
    },
    Target {
        path: String,
        line: usize,
        message: String,
    },
    /// A name in the table that is neither a slider target nor an expression the ARKit table
    /// uses.
    UnknownName {
        name: String,
    },
    Empty,
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read `{}`: {message}", path.display()),
            Self::Table { path, message } => write!(f, "`{}`: {message}", path.display()),
            Self::Obj { line, message } => write!(f, "the OBJ's line {line}: {message}"),
            Self::Target {
                path,
                line,
                message,
            } => write!(f, "`{path}` line {line}: {message}"),
            Self::UnknownName { name } => write!(
                f,
                "`{name}` is neither a slider target (`body.height+`) nor an ARKit shape, and \
                 a base carries nothing else"
            ),
            Self::Empty => write!(f, "the base mesh has no triangles"),
        }
    }
}

impl std::error::Error for ImportError {}

/// A Wavefront OBJ as far as a base needs it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ObjMesh {
    pub positions: Vec<[f32; 3]>,
    /// One per vertex, taken from the first face that gives the vertex one.
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
}

/// Reads an OBJ.
///
/// Vertices are **not** split by texture coordinate: a `.target` addresses the OBJ's vertex
/// numbers, so splitting them would put the deltas on the wrong vertices. Where two faces give
/// one vertex different texture coordinates the first wins, which shows as a little of the
/// texture pulled across a seam and is the price of keeping the numbering. `v` is flipped on
/// the way in, because OBJ counts it up from the bottom and glTF down from the top.
pub fn parse_obj(text: &str) -> Result<ObjMesh, ImportError> {
    let mut mesh = ObjMesh::default();
    let mut texture: Vec<[f32; 2]> = Vec::new();
    let mut assigned: Vec<bool> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        let Some(keyword) = words.next() else {
            continue;
        };
        let fail = |message: &str| ImportError::Obj {
            line: number + 1,
            message: message.to_owned(),
        };
        match keyword {
            "v" => {
                let values: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                if values.len() < 3 {
                    return Err(fail("a vertex needs three coordinates"));
                }
                mesh.positions.push([values[0], values[1], values[2]]);
                mesh.uvs.push([0.0, 0.0]);
                assigned.push(false);
            }
            "vt" => {
                let values: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                if values.len() < 2 {
                    return Err(fail("a texture coordinate needs two numbers"));
                }
                texture.push([values[0], 1.0 - values[1]]);
            }
            "f" => {
                let corners: Vec<(u32, Option<u32>)> = words
                    .map(|word| {
                        let mut parts = word.split('/');
                        let vertex = parts.next().unwrap_or("");
                        let uv = parts.next().unwrap_or("");
                        (
                            resolve(vertex, mesh.positions.len()),
                            resolve_optional(uv, texture.len()),
                        )
                    })
                    .map(|(vertex, uv)| (vertex.unwrap_or(u32::MAX), uv))
                    .collect();
                if corners.len() < 3 || corners.iter().any(|(v, _)| *v == u32::MAX) {
                    return Err(fail("a face needs at least three valid vertices"));
                }
                for (vertex, uv) in &corners {
                    if let Some(uv) = uv
                        && !assigned[*vertex as usize]
                        && let Some(coordinate) = texture.get(*uv as usize)
                    {
                        mesh.uvs[*vertex as usize] = *coordinate;
                        assigned[*vertex as usize] = true;
                    }
                }
                // A fan, which is right for the convex quads an OBJ base is made of.
                for corner in 1..corners.len() - 1 {
                    mesh.indices.extend_from_slice(&[
                        corners[0].0,
                        corners[corner].0,
                        corners[corner + 1].0,
                    ]);
                }
            }
            _ => {}
        }
    }
    if mesh.indices.is_empty() {
        return Err(ImportError::Empty);
    }
    Ok(mesh)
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

fn resolve_optional(word: &str, count: usize) -> Option<u32> {
    (!word.is_empty()).then(|| resolve(word, count)).flatten()
}

/// Reads a `.target`: one `<vertex index> <dx> <dy> <dz>` per line, `#` comments, blank lines
/// ignored.
pub fn parse_target(text: &str, path: &str) -> Result<Vec<(u32, [f32; 3])>, ImportError> {
    let mut deltas = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let fail = |message: &str| ImportError::Target {
            path: path.to_owned(),
            line: number + 1,
            message: message.to_owned(),
        };
        if words.len() < 4 {
            return Err(fail("a line is a vertex index and three numbers"));
        }
        let vertex: u32 = words[0].parse().map_err(|_| fail("not a vertex index"))?;
        let mut delta = [0.0f32; 3];
        for k in 0..3 {
            delta[k] = words[k + 1].parse().map_err(|_| fail("not a number"))?;
        }
        deltas.push((vertex, delta));
    }
    deltas.sort_by_key(|(vertex, _)| *vertex);
    Ok(deltas)
}

/// Builds a base from text already in hand, which is what the tests use and what [`import`]
/// calls once it has read the files.
pub fn build(
    table: &ImportTable,
    obj: &str,
    targets: &BTreeMap<String, String>,
    name: &str,
) -> Result<HumanBase, ImportError> {
    let parsed = parse_obj(obj)?;
    let scale = table.scale;
    let positions: Vec<[f32; 3]> = parsed
        .positions
        .iter()
        .map(|p| {
            let converted = table.up_axis.convert(*p);
            [
                converted[0] * scale,
                converted[1] * scale,
                converted[2] * scale,
            ]
        })
        .collect();
    let mut mesh = MeshData {
        positions,
        uvs: parsed.uvs,
        indices: parsed.indices,
        ..Default::default()
    };
    crate::surface::smooth_normals(&mut mesh);
    crate::surface::finish(&mut mesh);

    let count = mesh.positions.len();
    let mut morph_targets: Vec<MorphTarget> = Vec::new();
    let mut morph_names: Vec<String> = Vec::new();
    // Sliders first, then expressions, each in the table's own (sorted) order.
    for (kind, entries) in [(true, &table.sliders), (false, &table.expressions)] {
        for (file, target_name) in entries {
            if kind && crate::base::parse_slider(target_name).is_none() {
                return Err(ImportError::UnknownName {
                    name: target_name.clone(),
                });
            }
            let Some(text) = targets.get(file) else {
                return Err(ImportError::Io {
                    path: PathBuf::from(file),
                    message: "the table names it and it is not there".into(),
                });
            };
            let deltas = parse_target(text, file)?;
            let mut dense = vec![[0.0f32; 3]; count];
            for (vertex, delta) in deltas {
                if let Some(into) = dense.get_mut(vertex as usize) {
                    let converted = table.up_axis.convert(delta);
                    for k in 0..3 {
                        into[k] += converted[k] * scale;
                    }
                }
            }
            morph_targets.push(MorphTarget::from_dense(target_name, &dense, None, None));
            morph_names.push(target_name.clone());
        }
    }

    let arkit = ArkitTable {
        shapes: table.arkit.clone(),
    };
    // The ARKit shapes the table can build from the base's own expressions, resolved now so
    // that the imported base carries the same vocabulary as a generated one.
    let expressions: Vec<MorphTarget> = morph_targets
        .iter()
        .filter(|target| table.expressions.values().any(|name| *name == target.name))
        .cloned()
        .collect();
    let resolved = arkit.resolve(&expressions, count);
    morph_targets.retain(|target| crate::base::parse_slider(&target.name).is_some());
    morph_names.retain(|name| crate::base::parse_slider(name).is_some());
    for target in resolved {
        morph_names.push(target.name.clone());
        morph_targets.push(target);
    }
    mesh.morph_targets = morph_targets;

    let model = ModelData {
        primitives: vec![Primitive {
            mesh,
            material: Some(0),
            transform: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            name: Some("Body".into()),
            variant_materials: Vec::new(),
        }],
        materials: vec![MaterialData {
            name: Some("Skin".into()),
            metallic_factor: 0.0,
            roughness_factor: 0.55,
            ..Default::default()
        }],
        images: Vec::new(),
        skeleton: None,
        animations: Vec::new(),
        morph_defaults: vec![0.0; morph_names.len()],
        morph_names,
        variants: Vec::new(),
        copyright: Some(format!(
            "Imported by Ackee Engine's character creator from {}; the source files' own \
             licence applies",
            table.obj
        )),
    };

    let mut base = HumanBase::from_model(name, model).map_err(|error| match error {
        crate::base::BaseError::StrayTarget { name } => ImportError::UnknownName { name },
    })?;
    base.arkit = arkit;
    if table.rig_from_generated_base {
        base.adopt_rig(&HumanBase::generate(&BaseOptions::default()));
    }
    Ok(base)
}

/// Reads a base from disk: the table, the OBJ beside it and every target it names.
pub fn import(table_path: &Path, name: &str) -> Result<HumanBase, ImportError> {
    let read = |path: &Path| -> Result<String, ImportError> {
        std::fs::read_to_string(path).map_err(|e| ImportError::Io {
            path: path.to_owned(),
            message: e.to_string(),
        })
    };
    let text = read(table_path)?;
    let table = ImportTable::parse(&text, table_path)?;
    let root = table_path.parent().unwrap_or(Path::new("."));
    let obj = read(&root.join(&table.obj))?;
    let mut targets = BTreeMap::new();
    for file in table.sliders.keys().chain(table.expressions.keys()) {
        let path = root.join(&table.targets).join(file);
        targets.insert(file.clone(), read(&path)?);
    }
    build(&table, &obj, &targets, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OBJ: &str = "\
# a lopsided box, written for this test
v -1.0 0.0 -1.0
v  1.0 0.0 -1.0
v  1.0 0.0  1.0
v -1.0 0.0  1.0
v  0.0 2.0  0.0
vt 0.0 0.0
vt 1.0 0.0
vt 1.0 1.0
vt 0.0 1.0
f 1/1 2/2 3/3 4/4
f 1/1 2/2 5/3
f 2/2 3/3 5/4
f 3/3 4/4 5/1
f 4/4 1/1 5/2
";

    const TALL: &str = "\
# push the apex up
4 0.0 1.0 0.0
";

    const SMILE: &str = "# the corners go out\n0 -0.1 0.0 0.0\n1 0.1 0.0 0.0\n";

    fn table() -> ImportTable {
        ImportTable {
            obj: "base.obj".into(),
            scale: 0.5,
            up_axis: UpAxis::Y,
            targets: "targets".into(),
            sliders: BTreeMap::from([("tall.target".to_owned(), "body.height+".to_owned())]),
            expressions: BTreeMap::from([("smile.target".to_owned(), "smile".to_owned())]),
            arkit: BTreeMap::from([(
                "mouthSmileLeft".to_owned(),
                BTreeMap::from([("smile".to_owned(), 0.5)]),
            )]),
            rig_from_generated_base: false,
        }
    }

    fn texts() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("tall.target".to_owned(), TALL.to_owned()),
            ("smile.target".to_owned(), SMILE.to_owned()),
        ])
    }

    #[test]
    fn an_obj_becomes_a_mesh_with_its_quads_split_and_its_v_flipped() {
        let mesh = parse_obj(OBJ).unwrap();
        assert_eq!(mesh.positions.len(), 5);
        // One quad as two triangles and four more triangles.
        assert_eq!(mesh.indices.len(), 6 * 3);
        assert_eq!(mesh.uvs[0], [0.0, 1.0]);
        assert_eq!(mesh.uvs[2], [1.0, 0.0]);
        assert!(matches!(parse_obj("v 0 0 0\n"), Err(ImportError::Empty)));
        assert!(matches!(
            parse_obj("v 0 0\n"),
            Err(ImportError::Obj { line: 1, .. })
        ));
    }

    #[test]
    fn a_target_is_a_vertex_and_three_numbers_a_line() {
        let deltas = parse_target(TALL, "tall.target").unwrap();
        assert_eq!(deltas, [(4, [0.0, 1.0, 0.0])]);
        assert_eq!(parse_target("\n# nothing\n\n", "x").unwrap(), []);
        let error = parse_target("4 0.0 1.0\n", "tall.target").unwrap_err();
        assert!(error.to_string().contains("tall.target"), "{error}");
        let error = parse_target("four 0 1 0\n", "x").unwrap_err();
        assert!(error.to_string().contains("vertex index"), "{error}");
    }

    #[test]
    fn the_table_turns_files_into_a_bases_sliders_and_arkit_shapes() {
        let base = build(&table(), OBJ, &texts(), "imported").unwrap();
        assert_eq!(base.sliders.len(), 1);
        assert_eq!(base.sliders[0].name, "height");
        assert!(!base.sliders[0].two_sided);
        // The fifty-two are all there, and only the one the table could build has deltas.
        assert_eq!(base.expressions.len(), 52);
        assert_eq!(base.empty_expressions.len(), 51);
        let mesh = &base.model.primitives[0].mesh;
        let smile = mesh
            .morph_targets
            .iter()
            .find(|t| t.name == "mouthSmileLeft")
            .unwrap();
        assert_eq!(smile.indices, [0, 1]);
        assert_eq!(smile.positions[0], [-0.025, 0.0, 0.0]);
        // The scale reaches the mesh and the targets alike.
        assert_eq!(mesh.positions[4], [0.0, 1.0, 0.0]);
        let height = mesh
            .morph_targets
            .iter()
            .find(|t| t.name == "body.height+")
            .unwrap();
        assert_eq!(height.positions, [[0.0, 0.5, 0.0]]);
    }

    #[test]
    fn the_z_up_files_a_blender_export_writes_are_turned_the_right_way_up() {
        let mut table = table();
        table.up_axis = UpAxis::Z;
        table.scale = 1.0;
        let base = build(&table, OBJ, &texts(), "imported").unwrap();
        // The apex, `v 0 2 0` with Z up, ends up two metres towards -Z.
        assert_eq!(base.model.primitives[0].mesh.positions[4], [0.0, 0.0, -2.0]);
    }

    #[test]
    fn a_name_the_creator_does_not_understand_is_refused() {
        let mut table = table();
        table
            .sliders
            .insert("tall.target".into(), "verticality".into());
        let error = build(&table, OBJ, &texts(), "imported").unwrap_err();
        assert!(error.to_string().contains("verticality"), "{error}");

        let mut table = self::table();
        table
            .sliders
            .insert("missing.target".into(), "body.x+".into());
        let error = build(&table, OBJ, &texts(), "imported").unwrap_err();
        assert!(error.to_string().contains("missing.target"), "{error}");
    }

    #[test]
    fn a_table_round_trips_through_its_file() {
        let table = table();
        let text = table.to_ron();
        assert_eq!(
            ImportTable::parse(&text, Path::new("t.humanbase.ron")).unwrap(),
            table
        );
    }

    #[test]
    fn a_base_is_read_off_the_disk_the_same_way_it_is_read_out_of_memory() {
        let root = std::env::temp_dir().join("ackee_character_makehuman_import");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("targets")).unwrap();
        std::fs::write(root.join("base.obj"), OBJ).unwrap();
        for (file, text) in texts() {
            std::fs::write(root.join("targets").join(&file), text).unwrap();
        }
        let table_path = root.join("mine.humanbase.ron");
        std::fs::write(&table_path, table().to_ron()).unwrap();
        let imported = import(&table_path, "imported").unwrap();
        assert_eq!(
            imported,
            build(&table(), OBJ, &texts(), "imported").unwrap()
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
