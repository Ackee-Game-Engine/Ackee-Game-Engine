//! `KHR_texture_basisu`: textures whose image is a KTX2 file in Basis Universal, ETC1S or
//! UASTC, with or without zstd supercompression.
//!
//! Each KTX2 image is transcoded to RGBA8 by Binomial's transcoder and re-encoded as a PNG,
//! which the importer then reads like any other. That is lossless from the transcoded pixels
//! on. The cook compresses the PNG to BC7 as it compresses every texture, so a UASTC texture
//! is compressed twice rather than transcoded straight to BC7: the transcoder is C++, and the
//! cook, which games link, stays pure Rust. The level-0 image is all that is kept; the cook
//! builds its own mip chain as it does for every other texture.

use image::{ExtendedColorType, ImageEncoder};
use serde_json::{Value, json};

use super::{Document, array, extension, remove_extension, usize_field};

pub(super) const NAME: &str = "KHR_texture_basisu";
pub(super) const MIME: &str = "image/ktx2";
pub(super) const KTX2_MAGIC: &[u8] = b"\xABKTX 20\xBB\r\n\x1A\n";

pub(super) fn transcode(document: &mut Document) -> Result<(), String> {
    for index in 0..array(&document.json, "images").len() {
        let image = &document.json["images"][index];
        let Some(view) = usize_field(image, "bufferView") else {
            continue;
        };
        let bytes = document.view(view)?;
        let is_ktx2 = image.get("mimeType").and_then(Value::as_str) == Some(MIME)
            || bytes.starts_with(KTX2_MAGIC);
        if !is_ktx2 {
            continue;
        }
        let png = ktx2_to_png(bytes).map_err(|e| format!("image {index}: {e}"))?;
        let view = document.push_view(&png, None);
        let image = &mut document.json["images"][index];
        image["bufferView"] = json!(view);
        image["mimeType"] = json!("image/png");
    }

    for index in 0..array(&document.json, "textures").len() {
        let texture = &document.json["textures"][index];
        let Some(source) = extension(texture, NAME)
            .and_then(|ext| ext.get("source"))
            .and_then(Value::as_u64)
        else {
            continue;
        };
        // A texture that also names a fallback image keeps it: the fallback is the one its
        // author chose for loaders without Basis Universal, and it is usually the original.
        let texture = &mut document.json["textures"][index];
        if texture.get("source").is_none() {
            texture["source"] = json!(source);
        }
        remove_extension(texture, NAME);
    }
    Ok(())
}

/// Transcodes a Basis Universal KTX2 file's first level to a PNG.
fn ktx2_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let reader = ktx2::Reader::new(bytes).map_err(|e| format!("not a KTX2 file: {e:?}"))?;
    let header = reader.header();
    if header.pixel_depth > 1 || header.layer_count > 1 || header.face_count != 1 {
        return Err(
            "the KTX2 file is a volume, an array or a cube map; a glTF texture is one 2D image"
                .into(),
        );
    }
    let model = reader.color_model();
    let basis = [ktx2::ColorModel::ETC1S, ktx2::ColorModel::UASTC];
    if !model.is_some_and(|model| basis.contains(&model)) {
        return Err(format!(
            "the KTX2 file holds {}, not Basis Universal ETC1S or UASTC",
            model.map_or("an unknown format".to_owned(), |model| format!("{model:?}"))
        ));
    }
    let texture =
        basis_transcoder::transcode_ktx2_sync(bytes, basis_transcoder::TargetFormat::Rgba32)
            .ok_or("the Basis Universal transcoder could not read the KTX2 file")?;
    let level = texture
        .levels
        .first()
        .ok_or("the KTX2 file has no image in it")?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &level.data,
            level.width,
            level.height,
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("the transcoded image did not encode as PNG: {e}"))?;
    Ok(png)
}
