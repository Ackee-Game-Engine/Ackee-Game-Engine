//! Texture settings files (`<texture>.texture.ron`) applied the same way by the cook and by a
//! loose run.
//!
//! The file is parsed in `ackee_scene` and the pixels are processed in `ackee_asset`; neither
//! knows the other, so this is where one becomes the other. The cook calls [`processing`];
//! the renderer's material path calls [`load_material_texture`], which does from the asset
//! directory what the cook does into a pack, without the block compression, so a flipped
//! normal map or a size-limited texture looks the same either way.

use std::path::Path;

use ackee_asset::{
    AssetError, ChannelSource, ColorSpace, CookedTexture, MipFilter, SourceImage,
    TextureCompression, TextureData, TextureProcessing, TextureUsage,
};
use ackee_scene::texture_settings::{
    Channel, MipFilter as MipFilterSetting, TextureColorSpace,
    TextureCompression as CompressionSetting, TextureSettings,
};

/// What the settings ask of the texture's pixels, which is what the cook applies.
pub fn processing(settings: &TextureSettings) -> TextureProcessing {
    let channel = |channel: Channel| match channel {
        Channel::Red => ChannelSource::Red,
        Channel::Green => ChannelSource::Green,
        Channel::Blue => ChannelSource::Blue,
        Channel::Alpha => ChannelSource::Alpha,
        Channel::InvertedRed => ChannelSource::InvertedRed,
        Channel::InvertedGreen => ChannelSource::InvertedGreen,
        Channel::InvertedBlue => ChannelSource::InvertedBlue,
        Channel::InvertedAlpha => ChannelSource::InvertedAlpha,
        Channel::Zero => ChannelSource::Zero,
        Channel::One => ChannelSource::One,
    };
    TextureProcessing {
        max_size: settings.max_size.full,
        color_space: color_space(settings),
        compression: match settings.compression {
            CompressionSetting::Auto => TextureCompression::Auto,
            CompressionSetting::Bc7 => TextureCompression::Bc7,
            CompressionSetting::Bc5 => TextureCompression::Bc5,
            CompressionSetting::Bc6h => TextureCompression::Bc6h,
            CompressionSetting::None => TextureCompression::Uncompressed,
        },
        mip_filter: match settings.mip_filter {
            MipFilterSetting::Box => MipFilter::Box,
            MipFilterSetting::Nearest => MipFilter::Nearest,
        },
        flip_green: settings.flip_green,
        channels: settings
            .channels
            .map(|c| [channel(c.r), channel(c.g), channel(c.b), channel(c.a)]),
    }
}

/// The colour space the settings insist on, if they do.
pub fn color_space(settings: &TextureSettings) -> Option<ColorSpace> {
    match settings.color_space {
        TextureColorSpace::Auto => None,
        TextureColorSpace::Srgb => Some(ColorSpace::Srgb),
        TextureColorSpace::Linear => Some(ColorSpace::Linear),
    }
}

/// A material texture as loaded, and the colour space to upload it in.
#[derive(Debug, Clone)]
pub struct LoadedTexture {
    pub data: TextureData,
    pub color_space: ColorSpace,
}

/// Loads a texture a material slot of `slot` colour space uses, with its settings file
/// applied: a cooked texture from a pack as the cook left it, or an image file processed the
/// way the cook would have processed it, uncompressed. `downlevel` leaves out the top levels
/// the settings' Downlevel size limit does not allow.
///
/// A texture with no settings file and eight bits a channel loads as the plain image it always
/// did, and the renderer builds its mip chain; anything else becomes a cooked texture here.
/// A settings file that does not parse is reported and ignored, which is the most a running
/// game can do about it; the cook refuses it.
pub fn load_material_texture(
    path: &Path,
    slot: ColorSpace,
    downlevel: bool,
) -> Result<LoadedTexture, AssetError> {
    let settings = TextureSettings::load_for(path).unwrap_or_else(|error| {
        ackee_core::log::error!(%error, "ignoring a texture's settings file");
        TextureSettings::default()
    });
    let bytes = ackee_vfs::read(path).map_err(|source| AssetError::Io {
        path: path.to_owned(),
        source,
    })?;
    let data = if ackee_asset::cooked::is_cooked_texture(&bytes) {
        ackee_asset::decode_texture(path, &bytes)?
    } else {
        let source = SourceImage::decode(path, &bytes)?;
        if settings.is_default() && !source.is_high_precision() {
            TextureData::Image(source.into_rgba8(slot))
        } else {
            let usage = match slot {
                ColorSpace::Srgb => TextureUsage {
                    color: true,
                    ..Default::default()
                },
                ColorSpace::Linear => TextureUsage {
                    data: true,
                    ..Default::default()
                },
            };
            TextureData::Cooked(CookedTexture::cook_source(
                &source,
                usage,
                &processing(&settings),
                false,
            ))
        }
    };
    let data = match (data, settings.max_size.downlevel) {
        (TextureData::Cooked(texture), Some(limit)) if downlevel => {
            TextureData::Cooked(texture.limited_to(limit).into_owned())
        }
        // The Downlevel tier does not stream (Phase 28i): every level is read, and the top
        // ones the limit leaves out dropped.
        (TextureData::Streamed(texture), Some(limit)) if downlevel => {
            let texture = texture
                .to_cooked()
                .map_err(|reason| AssetError::Unsupported {
                    path: path.to_owned(),
                    reason,
                })?;
            TextureData::Cooked(texture.limited_to(limit).into_owned())
        }
        (data, _) => data,
    };
    Ok(LoadedTexture {
        data,
        color_space: color_space(&settings).unwrap_or(slot),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_process_nothing() {
        assert!(processing(&TextureSettings::default()).is_default());
    }
}
