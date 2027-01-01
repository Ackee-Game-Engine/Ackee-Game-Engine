//! What an asset is, and what can be read about it cheaply: its type from its name, an image's
//! size from its header, a model's triangles and buffers from its JSON. Nothing here decodes
//! pixels or vertices.

use serde::{Deserialize, Serialize};

/// The texture formats the cook reads (`ackee_asset::TEXTURE_EXTENSIONS`).
pub const TEXTURE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "exr", "tga", "tif", "tiff", "webp", "dds",
];

/// An asset's type, by the labels the content browser shows. Suffixes first, then RON content.
pub fn asset_type(name: &str, text: Option<&str>) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map_or("", |(_, e)| e);
    const SUFFIXES: &[(&str, &str)] = &[
        (".model.ron", "Model settings"),
        (".texture.ron", "Texture settings"),
        (".character.ron", "Character"),
        (".material.ron", "Material"),
        (".particles.ron", "Particles"),
        (".sequence.ron", "Sequence"),
        (".physmat.ron", "Physics material"),
        (".ragdoll.ron", "Ragdoll"),
        (".terrain.ron", "Terrain"),
        (".foliage.ron", "Foliage"),
        (".animgraph.ron", "Animation graph"),
        (".synth.ron", "Synth graph"),
        (".graph.ron", "Graph"),
        (".rig.ron", "Rig"),
        (".retarget.ron", "Retarget profile"),
        (".facecap.ron", "Facial performance"),
        (".facemap.ron", "Face map"),
        (".creator.ron", "Character recipe"),
        (".sky.ron", "Sky"),
        (".water.ron", "Water"),
        (".roads.ron", "Road network"),
        (".tyre.ron", "Tyre"),
        (".part.ron", "Part"),
        (".assembly.ron", "Assembly"),
        (".limits.ron", "Limits"),
        (".livery.ron", "Livery"),
        (".table.ron", "Data table"),
        (".effect.ron", "Effect"),
        (".atlas.ron", "Sprite atlas"),
        (".tileset.ron", "Tile set"),
        (".fracture.ron", "Fracture"),
        (".vat.ron", "Vertex animation"),
        (".flare.ron", "Lens flare"),
        (".post.ron", "Post effect"),
        (".shapes.ron", "Character side-car"),
        (".lods.ron", "Character side-car"),
        (".cloth.ron", "Character side-car"),
        (".diffusion.ron", "Diffusion profile"),
        (".behaviour.ron", "Behaviour tree"),
    ];
    if let Some((_, label)) = SUFFIXES.iter().find(|(suffix, _)| lower.ends_with(suffix)) {
        return label;
    }
    match extension {
        "gltf" | "glb" => "Model",
        e if TEXTURE_EXTENSIONS.contains(&e) => "Texture",
        "hdr" => "Sky image",
        "wav" | "ogg" | "mp3" | "flac" => "Sound",
        "ttf" | "otf" => "Font",
        "ackhair" => "Groom",
        "bin" => "Model buffer",
        "tile" => "Terrain tile",
        "probes" => "Light probes",
        "ies" => "Light profile",
        "cube" => "Colour lookup table",
        "md" => "Document",
        "ron" => match text {
            Some(text) => ron_type(name, text),
            None => "Data",
        },
        _ => "File",
    }
}

/// A RON file without a telling suffix, by its top-level fields, as the editor classifies it.
fn ron_type(name: &str, text: &str) -> &'static str {
    let Ok(ron::Value::Map(map)) = ron::from_str::<ron::Value>(text) else {
        return "Data";
    };
    let has = |key: &str| {
        map.iter()
            .any(|(k, _)| matches!(k, ron::Value::String(s) if s == key))
    };
    if has("entities") {
        "Scene"
    } else if has("actions") || has("axes") {
        "Input map"
    } else if has("events") || has("pads") {
        "Input recording"
    } else if name.starts_with("prefabs/")
        || [
            "name",
            "prefab",
            "mesh",
            "components",
            "collider",
            "transform",
        ]
        .iter()
        .any(|key| has(key))
    {
        "Prefab"
    } else {
        "Data"
    }
}

/// Whether assets of this type are loaded when something asks for them rather than with what
/// refers to them, which makes their references soft.
pub fn refers_softly(asset_type: &str) -> bool {
    matches!(
        asset_type,
        "Graph" | "Data table" | "Sequence" | "Behaviour tree"
    )
}

/// Whether a type is text whose quoted strings are references.
pub fn is_text_type(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".ron", ".gltf", ".json", ".toml"]
        .iter()
        .any(|e| lower.ends_with(e))
}

/// What the registry reads out of an asset beyond its bytes' hash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// An image's size in texels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
    /// A model's triangles over its meshes, each mesh counted once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangles: Option<u64>,
    /// A model's vertex and index buffers in bytes: what it costs in video memory before its
    /// textures, which are counted where they are files of their own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub geometry_bytes: Option<u64>,
    /// Embedded images' bytes in a model (a `.glb`'s): counted towards its video memory as the
    /// textures they will be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_image_texels: Option<u64>,
    /// A model settings file's levels of detail and whether it marks its model virtual.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lods: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub virtual_geometry: bool,
    /// A texture settings file's Full size limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u32>,
}

/// The facts of an asset from its bytes.
pub fn read_facts(name: &str, bytes: &[u8]) -> Facts {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map_or("", |(_, e)| e);
    let mut facts = Facts::default();
    if TEXTURE_EXTENSIONS.contains(&extension) || extension == "hdr" {
        facts.size = image_size(bytes);
    } else if extension == "gltf" {
        if let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) {
            model_facts(&json, None, &mut facts);
        }
    } else if extension == "glb" {
        if let Some((json, bin)) = glb_chunks(bytes)
            && let Ok(json) = serde_json::from_slice::<serde_json::Value>(json)
        {
            model_facts(&json, bin, &mut facts);
        }
    } else if lower.ends_with(".model.ron")
        && let Ok(text) = std::str::from_utf8(bytes)
        && let Ok(ron::Value::Map(map)) = ron::from_str::<ron::Value>(text)
    {
        for (key, value) in map.iter() {
            match (key, value) {
                (ron::Value::String(k), ron::Value::Seq(levels)) if k == "lods" => {
                    facts.lods = Some(levels.len() as u32);
                }
                (ron::Value::String(k), ron::Value::Bool(b)) if k == "virtual" => {
                    facts.virtual_geometry = *b;
                }
                _ => {}
            }
        }
        facts.lods.get_or_insert(0);
    } else if lower.ends_with(".texture.ron")
        && let Ok(text) = std::str::from_utf8(bytes)
        && let Ok(ron::Value::Map(map)) = ron::from_str::<ron::Value>(text)
    {
        let field = |map: &ron::Map, key: &str| -> Option<ron::Value> {
            map.iter()
                .find(|(k, _)| matches!(k, ron::Value::String(s) if s == key))
                .map(|(_, v)| v.clone())
        };
        if let Some(ron::Value::Map(sizes)) = field(&map, "max_size") {
            let mut value = field(&sizes, "full");
            while let Some(ron::Value::Option(Some(inner))) = value {
                value = Some(*inner);
            }
            if let Some(ron::Value::Number(number)) = value {
                facts.max_size = Some(number.into_f64() as u32);
            }
        }
    }
    facts
}

fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// A `.glb`'s JSON chunk and its binary chunk.
fn glb_chunks(bytes: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    if bytes.len() < 20 || &bytes[..4] != b"glTF" {
        return None;
    }
    let word = |at: usize| -> Option<usize> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
    };
    let json_len = word(12)?;
    let json = bytes.get(20..20 + json_len)?;
    let bin_at = 20 + json_len;
    let bin = word(bin_at).and_then(|len| bytes.get(bin_at + 8..bin_at + 8 + len));
    Some((json, bin))
}

fn model_facts(json: &serde_json::Value, bin: Option<&[u8]>, facts: &mut Facts) {
    let accessors = json["accessors"].as_array();
    let count = |index: &serde_json::Value| -> u64 {
        index
            .as_u64()
            .and_then(|i| accessors?.get(i as usize)?["count"].as_u64())
            .unwrap_or(0)
    };
    let mut triangles = 0;
    for mesh in json["meshes"].as_array().into_iter().flatten() {
        for primitive in mesh["primitives"].as_array().into_iter().flatten() {
            let mode = primitive["mode"].as_u64().unwrap_or(4);
            if mode != 4 {
                continue;
            }
            let indices = &primitive["indices"];
            triangles += if indices.is_null() {
                count(&primitive["attributes"]["POSITION"]) / 3
            } else {
                count(indices) / 3
            };
        }
    }
    facts.triangles = Some(triangles);
    // Buffer views an image is in are texture data, not geometry.
    let image_views: Vec<u64> = json["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|image| image["bufferView"].as_u64())
        .collect();
    let views = json["bufferViews"].as_array();
    let mut geometry = 0;
    let mut embedded_texels = 0;
    for (index, view) in views.into_iter().flatten().enumerate() {
        let length = view["byteLength"].as_u64().unwrap_or(0);
        if image_views.contains(&(index as u64)) {
            let offset = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let size = bin
                .and_then(|bin| bin.get(offset..offset + length as usize))
                .and_then(image_size);
            embedded_texels += size.map_or(0, |(w, h)| u64::from(w) * u64::from(h));
        } else {
            geometry += length;
        }
    }
    facts.geometry_bytes = Some(geometry);
    if embedded_texels > 0 {
        facts.embedded_image_texels = Some(embedded_texels);
    }
}

/// The video memory an asset is estimated to take before it is cooked: a texture's texels at
/// one byte each (BC7, BC5 and BC6H all store a texel in a byte) with its mip chain, a model's
/// geometry and embedded images. Everything else takes none of its own.
pub fn estimated_video_memory(facts: &Facts) -> u64 {
    let with_mips = |texels: u64| texels + texels / 3;
    let texture = facts
        .size
        .map_or(0, |(w, h)| with_mips(u64::from(w) * u64::from(h)));
    texture
        + facts.geometry_bytes.unwrap_or(0)
        + with_mips(facts.embedded_image_texels.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_come_from_suffixes_then_content() {
        assert_eq!(asset_type("m/gold.material.ron", None), "Material");
        assert_eq!(asset_type("t/brick.PNG", None), "Texture");
        assert_eq!(asset_type("level.ron", Some("(entities: [])")), "Scene");
        assert_eq!(
            asset_type("prefabs/crate.ron", Some("(name: Some(\"Crate\"))")),
            "Prefab"
        );
        assert_eq!(asset_type("x.ron", Some("(unrelated: 1)")), "Data");
        assert!(refers_softly("Graph") && !refers_softly("Scene"));
    }

    #[test]
    fn a_gltf_gives_its_triangles_and_geometry() {
        let json = br#"{"accessors":[{"count":24},{"count":36}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}],
            "bufferViews":[{"byteLength":288},{"byteLength":72}]}"#;
        let facts = read_facts("models/cube.gltf", json);
        assert_eq!(facts.triangles, Some(12));
        assert_eq!(facts.geometry_bytes, Some(360));
        assert_eq!(estimated_video_memory(&facts), 360);
        let facts = read_facts(
            "models/cube.gltf.model.ron",
            b"(virtual: true, lods: [(file: \"a.gltf\", screen_size: 0.5)])",
        );
        assert_eq!(facts.lods, Some(1));
        assert!(facts.virtual_geometry);
    }
}
