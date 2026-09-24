//! `KHR_mesh_quantization`: vertex attributes stored as integers, normalized or not.
//!
//! The importer reads what core glTF allows and no more: float positions, normals and
//! tangents, and texture coordinates that are float or normalized unsigned bytes and shorts.
//! Everything else the extension permits is widened to float here, once, at import. The
//! dequantizing transform gltfpack and friends put on the node stays on the node, which is
//! where the importer already applies it.

use std::collections::BTreeMap;

use serde_json::Value;

use super::accessor::{self, FLOAT, UNSIGNED_BYTE, UNSIGNED_SHORT};
use super::{Document, array};

pub(super) const NAME: &str = "KHR_mesh_quantization";

pub(super) fn widen(document: &mut Document) -> Result<(), String> {
    // Every accessor a primitive or a morph target reads as a position, normal, tangent or
    // texture coordinate, in index order so the new buffer views come out the same each time.
    let mut semantics: BTreeMap<usize, bool> = BTreeMap::new();
    let mut note = |accessor: Option<u64>, texcoord: bool| {
        if let Some(accessor) = accessor.and_then(|a| usize::try_from(a).ok()) {
            let entry = semantics.entry(accessor).or_insert(texcoord);
            *entry &= texcoord;
        }
    };
    for mesh in array(&document.json, "meshes") {
        for primitive in mesh
            .get("primitives")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let attribute_sets = primitive
                .get("attributes")
                .into_iter()
                .chain(
                    primitive
                        .get("targets")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .filter_map(Value::as_object);
            for attributes in attribute_sets {
                for (name, accessor) in attributes {
                    let texcoord = name.starts_with("TEXCOORD_");
                    if texcoord || matches!(name.as_str(), "POSITION" | "NORMAL" | "TANGENT") {
                        note(accessor.as_u64(), texcoord);
                    }
                }
            }
        }
    }

    for (index, texcoord) in semantics {
        let layout = accessor::Layout::of(document, index)?;
        let readable = layout.component_type == FLOAT
            || (texcoord
                && layout.normalized
                && matches!(layout.component_type, UNSIGNED_BYTE | UNSIGNED_SHORT));
        if readable {
            continue;
        }
        let (layout, values) = accessor::read(document, index)?;
        accessor::write(document, index, &values, layout.components, FLOAT);
    }
    Ok(())
}
