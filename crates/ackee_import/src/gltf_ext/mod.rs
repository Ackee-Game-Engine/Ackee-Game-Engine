//! glTF files that require extensions the `gltf` crate refuses at validation: meshopt and
//! Draco compression, mesh quantization and Basis Universal textures.
//!
//! The decoding happens on the document rather than beside it. The JSON and every buffer are
//! read into memory, each extension is decoded into plain buffer data and plain accessors,
//! the names are taken out of `extensionsRequired` and `extensionsUsed`, and what is left is
//! an ordinary glTF, written as a `.glb` in memory and loaded by the same importer every other
//! model goes through. Nothing downstream learns that the source was compressed, which is the
//! point: the engine keeps one way of reading a model.
//!
//! Every pass is a pure function of the bytes, so a decoded file is the same on every run.

use std::path::{Path, PathBuf};

use ackee_asset::ModelData;
use serde_json::{Map, Value, json};

use crate::ImportError;

mod accessor;
mod basisu;
mod draco;
mod meshopt;
mod quantize;

/// The extensions decoded here.
pub(crate) const DECODED: &[&str] = &[
    meshopt::EXT,
    meshopt::KHR,
    draco::NAME,
    quantize::NAME,
    basisu::NAME,
];

/// Whether a glTF the `gltf` crate would accept still has to be decoded here first. A file
/// that uses Basis Universal textures without requiring them carries a fallback image for
/// each, but its `images` array still holds the KTX2 files, and the `gltf` crate refuses to
/// load an image it cannot decode even when nothing samples it.
pub(crate) fn needs_decoding(json: &Value) -> bool {
    json.get("extensionsUsed")
        .and_then(Value::as_array)
        .is_some_and(|used| used.iter().any(|name| name.as_str() == Some(basisu::NAME)))
}

/// Decodes a glTF whose `extensionsRequired` names `required`, none of which the `gltf`
/// crate accepts, into the model the engine would load from its plain equivalent.
pub(crate) fn decode(
    path: &Path,
    bytes: &[u8],
    required: &[String],
) -> Result<ModelData, ImportError> {
    let unknown: Vec<&str> = required
        .iter()
        .map(String::as_str)
        .filter(|name| !DECODED.contains(name))
        .collect();
    if !unknown.is_empty() {
        return Err(ImportError::unsupported(
            path,
            format!(
                "the file requires {}, which the importer cannot decode",
                unknown.join(", ")
            ),
        ));
    }
    let glb = decode_to_glb(path, bytes).map_err(|message| ImportError::source(path, message))?;
    ackee_asset::load_gltf_slice(path, &glb).map_err(|e| ImportError::source(path, e.to_string()))
}

/// The decoded file as a plain `.glb`.
fn decode_to_glb(path: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut document = Document::read(path, bytes)?;
    document.embed_images()?;
    meshopt::decode(&mut document)?;
    draco::decode(&mut document)?;
    quantize::widen(&mut document)?;
    basisu::transcode(&mut document)?;
    document.strip_extensions(DECODED);
    Ok(document.to_glb())
}

/// A glTF held in memory as JSON and its buffers' bytes.
pub(super) struct Document {
    json: Value,
    /// Each buffer's bytes, by glTF buffer index.
    buffers: Vec<Vec<u8>>,
    /// The buffer decoded data is appended to, once there is some.
    decoded: Option<usize>,
    /// Where relative URIs resolve from.
    dir: PathBuf,
}

impl Document {
    /// Reads a `.gltf` or a `.glb` with every buffer it names. A meshopt fallback buffer is
    /// not read even where it names a file: it is zeros that the decoder writes over, and a
    /// file written for loaders without meshopt support may not be there at all.
    fn read(path: &Path, bytes: &[u8]) -> Result<Self, String> {
        let (json_bytes, bin) = if bytes.starts_with(b"glTF") {
            split_glb(bytes)?
        } else {
            (bytes, None)
        };
        let json: Value =
            serde_json::from_slice(json_bytes).map_err(|e| format!("not glTF JSON: {e}"))?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_owned();
        let mut buffers = Vec::new();
        for (index, buffer) in array(&json, "buffers").iter().enumerate() {
            let length = usize_field(buffer, "byteLength")
                .ok_or_else(|| format!("buffer {index} has no byteLength"))?;
            let data = if meshopt::is_fallback(buffer) {
                vec![0; length]
            } else if let Some(uri) = buffer.get("uri").and_then(Value::as_str) {
                read_uri(&dir, uri).map_err(|e| format!("buffer {index}: {e}"))?
            } else if index == 0
                && let Some(bin) = bin
            {
                bin.to_vec()
            } else {
                return Err(format!("buffer {index} has no data"));
            };
            if data.len() < length {
                return Err(format!(
                    "buffer {index} holds {} bytes, fewer than the {length} it declares",
                    data.len()
                ));
            }
            buffers.push(data);
        }
        Ok(Self {
            json,
            buffers,
            decoded: None,
            dir,
        })
    }

    /// Moves every image that names a URI into a buffer view, so the document stands alone
    /// as a `.glb` and each image's bytes are where the texture pass looks for them.
    fn embed_images(&mut self) -> Result<(), String> {
        for index in 0..array(&self.json, "images").len() {
            let image = &self.json["images"][index];
            let Some(uri) = image.get("uri").and_then(Value::as_str) else {
                continue;
            };
            let bytes = read_uri(&self.dir, uri).map_err(|e| format!("image {index}: {e}"))?;
            let mime = image
                .get("mimeType")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| sniff_mime(&bytes, uri).map(str::to_owned))
                .ok_or_else(|| format!("image {index} (`{uri}`) is not a format glTF names"))?;
            let view = self.push_view(&bytes, None);
            let image = self.json["images"][index]
                .as_object_mut()
                .expect("an image is an object");
            image.remove("uri");
            image.insert("bufferView".into(), json!(view));
            image.insert("mimeType".into(), json!(mime));
        }
        Ok(())
    }

    /// The bytes a buffer view covers.
    fn view(&self, index: usize) -> Result<&[u8], String> {
        let view = array(&self.json, "bufferViews")
            .get(index)
            .ok_or_else(|| format!("there is no bufferView {index}"))?;
        let buffer = usize_field(view, "buffer")
            .ok_or_else(|| format!("bufferView {index} names no buffer"))?;
        let offset = usize_field(view, "byteOffset").unwrap_or(0);
        let length = usize_field(view, "byteLength")
            .ok_or_else(|| format!("bufferView {index} has no byteLength"))?;
        self.buffers
            .get(buffer)
            .and_then(|data| data.get(offset..offset.checked_add(length)?))
            .ok_or_else(|| format!("bufferView {index} runs past the end of buffer {buffer}"))
    }

    /// Appends `bytes` as a new buffer view and returns its index.
    fn push_view(&mut self, bytes: &[u8], stride: Option<usize>) -> usize {
        let buffer = match self.decoded {
            Some(buffer) => buffer,
            None => {
                let buffer = self.buffers.len();
                self.buffers.push(Vec::new());
                array_mut(&mut self.json, "buffers").push(json!({ "byteLength": 0 }));
                self.decoded = Some(buffer);
                buffer
            }
        };
        let data = &mut self.buffers[buffer];
        // Four covers every component type an accessor has.
        data.resize(data.len().next_multiple_of(4), 0);
        let offset = data.len();
        data.extend_from_slice(bytes);
        let length = data.len();
        self.json["buffers"][buffer]["byteLength"] = json!(length);
        let mut view = json!({
            "buffer": buffer,
            "byteOffset": offset,
            "byteLength": bytes.len(),
        });
        if let Some(stride) = stride {
            view["byteStride"] = json!(stride);
        }
        let views = array_mut(&mut self.json, "bufferViews");
        views.push(view);
        views.len() - 1
    }

    /// Takes the decoded extensions out of `extensionsRequired` and `extensionsUsed`.
    fn strip_extensions(&mut self, names: &[&str]) {
        let Some(root) = self.json.as_object_mut() else {
            return;
        };
        for key in ["extensionsRequired", "extensionsUsed"] {
            if let Some(Value::Array(list)) = root.get_mut(key) {
                list.retain(|name| !name.as_str().is_some_and(|name| names.contains(&name)));
                if list.is_empty() {
                    root.remove(key);
                }
            }
        }
    }

    /// The document as one `.glb`: every buffer laid end to end in the binary chunk, and each
    /// buffer view moved to where its buffer landed.
    fn to_glb(&self) -> Vec<u8> {
        let mut bin = Vec::new();
        let mut bases = Vec::with_capacity(self.buffers.len());
        for buffer in &self.buffers {
            bin.resize(bin.len().next_multiple_of(8), 0);
            bases.push(bin.len());
            bin.extend_from_slice(buffer);
        }
        bin.resize(bin.len().next_multiple_of(4), 0);

        let mut json = self.json.clone();
        if let Some(Value::Array(views)) = json.get_mut("bufferViews") {
            for view in views {
                let buffer = usize_field(view, "buffer").unwrap_or(0);
                let offset = usize_field(view, "byteOffset").unwrap_or(0);
                let base = bases.get(buffer).copied().unwrap_or(0);
                view["buffer"] = json!(0);
                view["byteOffset"] = json!(base + offset);
            }
        }
        let root = json.as_object_mut().expect("a glTF document is an object");
        if bin.is_empty() {
            root.remove("buffers");
        } else {
            root.insert("buffers".into(), json!([{ "byteLength": bin.len() }]));
        }
        let mut text = serde_json::to_vec(&json).expect("JSON values serialize");
        text.resize(text.len().next_multiple_of(4), b' ');

        let chunks = 8 + text.len() + if bin.is_empty() { 0 } else { 8 + bin.len() };
        let mut glb = Vec::with_capacity(12 + chunks);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&((12 + chunks) as u32).to_le_bytes());
        glb.extend_from_slice(&(text.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&text);
        if !bin.is_empty() {
            glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            glb.extend_from_slice(b"BIN\0");
            glb.extend_from_slice(&bin);
        }
        glb
    }
}

/// A `.glb`'s JSON chunk and its binary chunk, if it has one.
fn split_glb(bytes: &[u8]) -> Result<(&[u8], Option<&[u8]>), String> {
    let truncated = || "the .glb is shorter than its header says".to_string();
    let u32_at = |at: usize| -> Result<usize, String> {
        let word = bytes.get(at..at + 4).ok_or_else(truncated)?;
        Ok(u32::from_le_bytes(word.try_into().expect("four bytes")) as usize)
    };
    let mut chunks = Vec::new();
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let length = u32_at(at)?;
        let kind = &bytes[at + 4..at + 8];
        let data = bytes.get(at + 8..at + 8 + length).ok_or_else(truncated)?;
        chunks.push((kind, data));
        at += 8 + length;
    }
    match chunks.as_slice() {
        [(kind, json), rest @ ..] if *kind == b"JSON" => Ok((
            json,
            rest.iter()
                .find(|(kind, _)| *kind == b"BIN\0")
                .map(|(_, data)| *data),
        )),
        _ => Err("the first chunk of a .glb must be JSON".into()),
    }
}

/// The bytes a buffer or image URI names: a `data:` URI's own, or a file beside the glTF.
fn read_uri(dir: &Path, uri: &str) -> Result<Vec<u8>, String> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (_, payload) = data
            .split_once(";base64,")
            .ok_or("a data URI that is not base64")?;
        return base64(payload).ok_or_else(|| "a data URI that is not valid base64".into());
    }
    let file = dir.join(crate::gltf_source::percent_decode(uri));
    std::fs::read(&file).map_err(|e| format!("`{}`: {e}", file.display()))
}

/// Decodes standard base64, the alphabet data URIs use.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut bits = 0u32;
    let mut count = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' => continue,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    Some(out)
}

/// The glTF MIME type of an image, by its first bytes or, failing that, its extension.
fn sniff_mime(bytes: &[u8], uri: &str) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(basisu::KTX2_MAGIC) {
        return Some(basisu::MIME);
    }
    let extension = uri.rsplit('.').next()?.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "ktx2" => Some(basisu::MIME),
        _ => None,
    }
}

/// A top-level array of the document, or nothing.
fn array<'a>(json: &'a Value, key: &str) -> &'a [Value] {
    json.get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// A top-level array of the document, made if it is not there.
fn array_mut<'a>(json: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    let root = json.as_object_mut().expect("a glTF document is an object");
    let entry = root.entry(key).or_insert_with(|| json!([]));
    if !entry.is_array() {
        *entry = json!([]);
    }
    entry.as_array_mut().expect("just made an array")
}

fn usize_field(value: &Value, key: &str) -> Option<usize> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
}

/// Removes one extension from an object's `extensions`, and the map with it once empty.
fn remove_extension(object: &mut Value, name: &str) {
    let Some(map) = object.as_object_mut() else {
        return;
    };
    if let Some(Value::Object(extensions)) = map.get_mut("extensions") {
        extensions.remove(name);
        if extensions.is_empty() {
            map.remove("extensions");
        }
    }
}

/// One extension's object on a glTF object.
fn extension<'a>(object: &'a Value, name: &str) -> Option<&'a Map<String, Value>> {
    object.get("extensions")?.get(name)?.as_object()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_data_uris() {
        assert_eq!(base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64("aGVsbG8gd29ybGQ").unwrap(), b"hello world");
        assert!(base64("a*b").is_none());
    }

    #[test]
    fn stripping_leaves_other_extensions() {
        let mut document = Document {
            json: json!({
                "extensionsRequired": ["EXT_meshopt_compression"],
                "extensionsUsed": ["EXT_meshopt_compression", "KHR_texture_transform"],
            }),
            buffers: Vec::new(),
            decoded: None,
            dir: PathBuf::new(),
        };
        document.strip_extensions(DECODED);
        assert!(document.json.get("extensionsRequired").is_none());
        assert_eq!(
            document.json["extensionsUsed"],
            json!(["KHR_texture_transform"])
        );
    }
}
