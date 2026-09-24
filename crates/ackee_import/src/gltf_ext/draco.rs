//! `KHR_draco_mesh_compression`: a primitive whose indices and attributes are one Draco
//! stream in a buffer view, decoded with draco-core, a pure Rust port of Google's decoder
//! that reads the same bitstream.
//!
//! The primitive's accessors describe the decoded data (type, count, bounds) but have no
//! buffer view of their own. Decoding gives each one a buffer view of plain values, in the
//! component type the accessor names, and gives the indices one of 32-bit integers.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use draco_core::mesh_decoder::MeshDecoder;
use draco_core::{DecoderBuffer, Mesh};
use serde_json::{Value, json};

use super::accessor::{self, UNSIGNED_INT};
use super::{Document, array, extension, remove_extension, usize_field};

pub(super) const NAME: &str = "KHR_draco_mesh_compression";

pub(super) fn decode(document: &mut Document) -> Result<(), String> {
    let mut meshes: BTreeMap<usize, Mesh> = BTreeMap::new();
    // Primitives may share accessors; each is written once.
    let mut written: BTreeSet<usize> = BTreeSet::new();
    for m in 0..array(&document.json, "meshes").len() {
        let primitives = document.json["meshes"][m]
            .get("primitives")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        for p in 0..primitives {
            let primitive = &document.json["meshes"][m]["primitives"][p];
            let Some(ext) = extension(primitive, NAME) else {
                continue;
            };
            let at = format!("mesh {m}, primitive {p}");
            let view = ext
                .get("bufferView")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| format!("{at}: {NAME} names no bufferView"))?;
            // Attribute name, the accessor the primitive reads it through, and the Draco
            // attribute's unique id.
            let mut attributes: Vec<(String, usize, u32)> = Vec::new();
            for (name, id) in ext
                .get("attributes")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                let id = id
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok())
                    .ok_or_else(|| format!("{at}: the Draco id of {name} is not a number"))?;
                let accessor = primitive
                    .get("attributes")
                    .and_then(|a| usize_field(a, name))
                    .ok_or_else(|| {
                        format!(
                            "{at}: {name} is compressed but the primitive has no accessor for it"
                        )
                    })?;
                attributes.push((name.clone(), accessor, id));
            }
            let indices = usize_field(primitive, "indices");

            let mesh = match meshes.entry(view) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(
                    decode_mesh(document.view(view)?)
                        .map_err(|e| format!("{at}: the Draco stream did not decode: {e}"))?,
                ),
            };
            let points = mesh.num_points();

            for (name, index, id) in attributes {
                if !written.insert(index) {
                    continue;
                }
                let attribute = (0..mesh.num_attributes())
                    .map(|i| mesh.attribute(i))
                    .find(|a| a.unique_id() == id)
                    .ok_or_else(|| {
                        format!("{at}: the Draco stream has no attribute {id} for {name}")
                    })?;
                let layout = accessor::Layout::of(document, index)?;
                let values = attribute.read_f32s(points, layout.components);
                // Draco keeps an integer attribute's integers, normalized or not, and gives a
                // float one back dequantized: either way, values of the accessor's own type.
                accessor::write(
                    document,
                    index,
                    &values,
                    layout.components,
                    layout.component_type,
                );
            }

            let indices = match indices {
                Some(index) => index,
                None => {
                    let accessors = super::array_mut(&mut document.json, "accessors");
                    accessors.push(json!({
                        "componentType": UNSIGNED_INT,
                        "count": 0,
                        "type": "SCALAR",
                    }));
                    let index = accessors.len() - 1;
                    document.json["meshes"][m]["primitives"][p]["indices"] = json!(index);
                    index
                }
            };
            if written.insert(indices) {
                write_indices(document, indices, mesh);
            }
            remove_extension(&mut document.json["meshes"][m]["primitives"][p], NAME);
        }
    }
    Ok(())
}

fn decode_mesh(bytes: &[u8]) -> Result<Mesh, String> {
    let mut buffer = DecoderBuffer::new(bytes);
    let mut mesh = Mesh::new();
    MeshDecoder::new()
        .decode(&mut buffer, &mut mesh)
        .map_err(|e| e.to_string())?;
    Ok(mesh)
}

/// Writes the faces as 32-bit indices, exactly: an index above 2^24 would not survive the
/// float path the attributes take.
fn write_indices(document: &mut Document, index: usize, mesh: &Mesh) {
    let bytes: Vec<u8> = mesh
        .faces()
        .iter()
        .flatten()
        .flat_map(|point| point.0.to_le_bytes())
        .collect();
    let count = bytes.len() / 4;
    let view = document.push_view(&bytes, None);
    let accessor = document.json["accessors"][index]
        .as_object_mut()
        .expect("an accessor is an object");
    accessor.insert("bufferView".into(), json!(view));
    accessor.remove("byteOffset");
    accessor.remove("sparse");
    accessor.remove("min");
    accessor.remove("max");
    accessor.insert("count".into(), json!(count));
    accessor.insert("componentType".into(), json!(UNSIGNED_INT));
}
