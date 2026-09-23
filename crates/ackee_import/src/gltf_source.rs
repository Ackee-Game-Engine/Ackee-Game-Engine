//! glTF sources: read as the engine reads them, or decoded first when they require an
//! extension the `gltf` crate refuses at validation.
//!
//! A glTF the engine can load as it is, imported with settings that change nothing, is
//! copied rather than rewritten — with every buffer and image it names beside it — so an
//! artist's file arrives byte for byte. Anything else becomes a `.glb` through the exporter.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{ImportError, ImportSettings, SourceFormat, SourceModel};

pub(crate) fn read(path: &Path, settings: &ImportSettings) -> Result<SourceModel, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    let json = document_json(path, &bytes)?;
    let required = unsupported_required(&json);
    let mut warnings = Vec::new();
    let (model, decoded) = if required.is_empty() && !crate::gltf_ext::needs_decoding(&json) {
        let model =
            ackee_asset::load_gltf(path).map_err(|e| ImportError::source(path, e.to_string()))?;
        (model, false)
    } else {
        (crate::gltf_ext::decode(path, &bytes, &required)?, true)
    };
    let lights = punctual_lights(&json);
    if lights > 0 {
        warnings.push(format!(
            "the file has {lights} punctual light{} (KHR_lights_punctual), which are not \
             imported: a model brings no lights with it, so place them in the scene",
            if lights == 1 { "" } else { "s" }
        ));
    }
    let dependencies = dependencies(&json);
    let portable = dependencies.iter().all(|uri| is_portable(uri));
    if !portable {
        warnings.push(
            "the file names buffers or images outside its own folder, so it is written as one \
             .glb rather than copied"
                .into(),
        );
    }
    let copy_as_is = !decoded && portable && settings.is_identity();
    Ok(SourceModel {
        format: SourceFormat::Gltf,
        model,
        lods: Vec::new(),
        collision: Vec::new(),
        sockets: Vec::new(),
        warnings,
        copy_as_is,
    })
}

/// Copies a glTF the engine loads as it is to `to`, with every file its buffers and images
/// name, at the same paths relative to it. Returns the files written, the model last.
pub(crate) fn copy(
    from: &Path,
    to: &Path,
    format: SourceFormat,
    replaced: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<Vec<PathBuf>, ImportError> {
    let mut written = Vec::new();
    if format == SourceFormat::Gltf {
        let bytes = std::fs::read(from).map_err(|e| ImportError::io(from, e))?;
        let json = document_json(from, &bytes)?;
        let source_dir = from.parent().unwrap_or(Path::new("."));
        let target_dir = to.parent().unwrap_or(Path::new("."));
        for uri in dependencies(&json) {
            let relative = percent_decode(&uri);
            let source = source_dir.join(&relative);
            let target = target_dir.join(&relative);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| ImportError::io(parent, e))?;
            }
            crate::remember(replaced, &target);
            std::fs::copy(&source, &target).map_err(|e| ImportError::io(&source, e))?;
            written.push(target);
        }
    }
    crate::remember(replaced, to);
    std::fs::copy(from, to).map_err(|e| ImportError::io(from, e))?;
    written.push(to.to_owned());
    Ok(written)
}

/// The files a glTF keeps its buffers and images in, as paths relative to it, decoded from
/// their URIs; empty for a `.glb` or a glTF whose data is all embedded.
pub fn external_files(path: &Path) -> Result<Vec<PathBuf>, ImportError> {
    let bytes = std::fs::read(path).map_err(|e| ImportError::io(path, e))?;
    let json = document_json(path, &bytes)?;
    Ok(dependencies(&json)
        .iter()
        .map(|uri| PathBuf::from(percent_decode(uri)))
        .collect())
}

/// The JSON document of a `.gltf`, or the JSON chunk of a `.glb`.
fn document_json(path: &Path, bytes: &[u8]) -> Result<Value, ImportError> {
    let text = if bytes.starts_with(b"glTF") {
        let chunk = bytes.get(12..20).ok_or_else(|| truncated(path))?;
        let length = u32::from_le_bytes(chunk[0..4].try_into().expect("four bytes")) as usize;
        if &chunk[4..8] != b"JSON" {
            return Err(ImportError::source(
                path,
                "the first chunk of a .glb must be JSON",
            ));
        }
        bytes.get(20..20 + length).ok_or_else(|| truncated(path))?
    } else {
        bytes
    };
    serde_json::from_slice(text)
        .map_err(|e| ImportError::source(path, format!("not glTF JSON: {e}")))
}

fn truncated(path: &Path) -> ImportError {
    ImportError::source(path, "the .glb is shorter than its header says")
}

/// The required extensions the `gltf` crate would refuse, in the order the file lists them.
pub(crate) fn unsupported_required(json: &Value) -> Vec<String> {
    let enabled = gltf::json::extensions::ENABLED_EXTENSIONS;
    json.get("extensionsRequired")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !enabled.contains(name))
        .map(str::to_owned)
        .collect()
}

/// How many lights a glTF defines through `KHR_lights_punctual`.
fn punctual_lights(json: &Value) -> usize {
    json.get("extensions")
        .and_then(|e| e.get("KHR_lights_punctual"))
        .and_then(|e| e.get("lights"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// The URIs of the buffers and images a glTF keeps in other files (not `data:` URIs).
fn dependencies(json: &Value) -> Vec<String> {
    let mut uris: Vec<String> = ["buffers", "images"]
        .iter()
        .filter_map(|key| json.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(|item| item.get("uri").and_then(Value::as_str))
        .filter(|uri| !uri.starts_with("data:"))
        .map(str::to_owned)
        .collect();
    uris.dedup();
    uris
}

/// Whether a URI names a file at or below the glTF's own folder, so copying the folder's
/// shape keeps the reference good.
fn is_portable(uri: &str) -> bool {
    let path = percent_decode(uri);
    !path.is_empty()
        && !uri.contains("://")
        && !Path::new(&path).is_absolute()
        && !path.starts_with('/')
        && !path.split(['/', '\\']).any(|part| part == "..")
}

/// glTF URIs are percent-encoded (a space is `%20`); the file on disk is not.
pub(crate) fn percent_decode(uri: &str) -> String {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = uri.get(i + 1..i + 3)
            && let Ok(value) = u8::from_str_radix(hex, 16)
        {
            out.push(value);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_uris() {
        assert!(is_portable("buffer.bin"));
        assert!(is_portable("textures/wood%20grain.png"));
        assert!(!is_portable("../shared/buffer.bin"));
        assert!(!is_portable("C:/art/buffer.bin"));
        assert!(!is_portable("https://example.com/a.png"));
        assert_eq!(percent_decode("wood%20grain.png"), "wood grain.png");
    }

    #[test]
    fn required_extensions_the_crate_refuses() {
        let json: Value = serde_json::json!({
            "extensionsRequired": ["KHR_texture_transform", "EXT_meshopt_compression"]
        });
        assert_eq!(unsupported_required(&json), vec!["EXT_meshopt_compression"]);
    }
}
