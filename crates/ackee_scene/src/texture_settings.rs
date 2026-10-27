//! `<texture>.texture.ron`: what a texture needs said about it that its use does not say.
//!
//! A material slot already says most of it — a base colour map is sRGB and compresses to
//! BC7, a normal map is linear and compresses to BC5 — and a texture with no settings file
//! cooks exactly as it always has. The file is for the rest: a map too large for the Web
//! tier, a normal map painted the DirectX way up, a mask that must not be averaged, a
//! Unity-style mask map whose channels are in another order than the one glTF reads.
//!
//! ```ron
//! (
//!     max_size: (full: Some(4096), downlevel: Some(1024)),
//!     color_space: Linear,
//!     compression: Bc5,
//!     mip_filter: Box,
//!     flip_green: true,
//! )
//! ```
//!
//! Every field is optional, and a file that says nothing is a texture with no settings. The
//! cook applies the settings, and so does a loose run, so a flipped normal map looks the same
//! from the asset directory as it does from a pack. The Full tier's size limit is applied by
//! the cook; the Downlevel one when the texture is loaded, by leaving out the top levels of
//! the one chain the pack holds for both.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::format::{SceneError, is_default};

/// What a texture's settings file is called: the texture's own name with this after it, so
/// `wood.png` has `wood.png.texture.ron`, the way a model has `<model>.model.ron`.
pub const TEXTURE_SETTINGS_SUFFIX: &str = ".texture.ron";

/// A texture's settings file. See the [module](self) for an example.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextureSettings {
    /// The largest the texture may be on either side, per tier. A larger texture loses its
    /// top mip levels until it fits, so it is halved rather than resampled.
    #[serde(skip_serializing_if = "is_default")]
    pub max_size: TierSizes,
    /// What the texels are, when that is not what the material slot using the texture says:
    /// a base colour map painted in linear values, say.
    #[serde(skip_serializing_if = "is_default")]
    pub color_space: TextureColorSpace,
    #[serde(skip_serializing_if = "is_default")]
    pub compression: TextureCompression,
    #[serde(skip_serializing_if = "is_default")]
    pub mip_filter: MipFilter,
    /// The map is a DirectX normal map, green pointing down the texture, as Unreal and
    /// Substance's DirectX presets write them; the engine reads OpenGL's, which is glTF's,
    /// and inverts green on the way in. Applied after `channels`.
    #[serde(skip_serializing_if = "is_default")]
    pub flip_green: bool,
    /// Where each channel comes from, for a map packed in an order other than the one its
    /// slot reads. The metallic-roughness and occlusion slots read glTF's order — occlusion
    /// in red, roughness in green, metallic in blue — so a Unity mask map (metallic, occlusion,
    /// detail, smoothness) is `(r: Green, g: InvertedAlpha, b: Red, a: One)`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<ChannelMap>,
    /// The alpha cutoff of the masked material the texture is drawn with (Phase 75b): every
    /// mip level keeps the share of texels at or over it that the full-size texture has, so a
    /// tree or a fence keeps its density at distance instead of thinning out. Usually the
    /// material's `alpha_cutoff`, 0.5.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alpha_coverage: Option<f32>,
    /// The texture group the texture belongs to (Phase 75c), overriding the folder rules of
    /// `[texture_groups]` in `ackee.toml`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

// `alpha_coverage` is checked to be a number between 0 and 1, so equality is an equivalence.
impl Eq for TextureSettings {}

/// A size limit for each tier, in texels on the longer side. `None` is no limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TierSizes {
    /// Applied when the texture is cooked, and so on every tier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full: Option<u32>,
    /// Applied when the Downlevel tier loads the texture: the top levels of the cooked chain
    /// are skipped until one fits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downlevel: Option<u32>,
}

/// What a texture's texels are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextureColorSpace {
    /// Whatever the material slot says: sRGB for base colour and emissive maps, linear for
    /// the rest.
    #[default]
    Auto,
    /// sRGB-encoded colour.
    Srgb,
    /// Linear values: data, or colour painted without the sRGB curve.
    Linear,
}

/// How a cooked texture is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextureCompression {
    /// BC5 for a normal map, BC6H for an opaque high dynamic range colour map (EXR), BC7 for
    /// the rest, and uncompressed when `[cook] compress_textures` is off.
    #[default]
    Auto,
    /// Four channels, one byte a texel.
    Bc7,
    /// Two linear channels, red and green, one byte a texel: normal maps.
    Bc5,
    /// Three channels of unsigned half float, one byte a texel, no alpha: emissive maps and
    /// light masks brighter than white.
    Bc6h,
    /// Every level as it is: four bytes a texel, or eight for a high dynamic range source.
    None,
    /// Opaque colour, half a byte a texel (Phase 75a). Alpha is lost.
    Bc1,
    /// One linear channel, red, half a byte a texel (Phase 75a): a mask, an occlusion or a
    /// height map. It samples as (r, 0, 0, 1), so only for slots that read red.
    Bc4,
    /// The smallest format that holds the texture (Phase 75a): BC4 where every material slot
    /// using it reads red alone (occlusion, height), BC1 for an opaque colour or data map that
    /// BC1 holds within 35 dB, and otherwise what `Auto` picks.
    Small,
}

/// How each mip level is made from the one above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MipFilter {
    /// The average of the 2×2 texels, colour averaged in linear light.
    #[default]
    Box,
    /// The top-left texel of the 2×2, unchanged: pixel art, masks and ids, where an average
    /// is a value nobody painted.
    Nearest,
    /// A Kaiser-windowed sinc (Phase 75b): sharper levels than the box's, which blurs, and a
    /// normal map's vectors made unit length again at every level.
    Kaiser,
}

/// Where each of a texture's channels comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelMap {
    pub r: Channel,
    pub g: Channel,
    pub b: Channel,
    pub a: Channel,
}

impl Default for ChannelMap {
    fn default() -> Self {
        Self {
            r: Channel::Red,
            g: Channel::Green,
            b: Channel::Blue,
            a: Channel::Alpha,
        }
    }
}

/// A channel of the source image, one minus one, or a constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Channel {
    Red,
    Green,
    Blue,
    Alpha,
    InvertedRed,
    InvertedGreen,
    InvertedBlue,
    InvertedAlpha,
    Zero,
    One,
}

impl TextureSettings {
    /// The settings file that belongs to a texture, whether or not it exists.
    pub fn path_for(texture: &Path) -> PathBuf {
        let mut name = texture.as_os_str().to_owned();
        name.push(TEXTURE_SETTINGS_SUFFIX);
        name.into()
    }

    /// The texture a settings file belongs to, or `None` when `path` is not one.
    pub fn texture_for(path: &Path) -> Option<PathBuf> {
        let name = path.to_str()?.strip_suffix(TEXTURE_SETTINGS_SUFFIX)?;
        (!name.is_empty()).then(|| PathBuf::from(name))
    }

    /// Loads a texture's settings, or the defaults when it has no settings file.
    pub fn load_for(texture: &Path) -> Result<Self, SceneError> {
        let path = Self::path_for(texture);
        match ackee_vfs::read_to_string(&path) {
            Ok(text) => Self::parse(&text, &path),
            Err(_) => Ok(Self::default()),
        }
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        let settings: Self = ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })?;
        settings.validate().map_err(|message| SceneError::Parse {
            path: path.into(),
            message,
        })?;
        Ok(settings)
    }

    /// What can be wrong with settings that parse.
    pub fn validate(&self) -> Result<(), String> {
        for (field, size) in [
            ("max_size.full", self.max_size.full),
            ("max_size.downlevel", self.max_size.downlevel),
        ] {
            if size == Some(0) {
                return Err(format!(
                    "`{field}` is the longest side in texels and must be at least 1"
                ));
            }
        }
        if let (Some(full), Some(downlevel)) = (self.max_size.full, self.max_size.downlevel)
            && downlevel > full
        {
            return Err(format!(
                "`max_size.downlevel` is {downlevel}, larger than `max_size.full` ({full}), \
                 which already limits both tiers"
            ));
        }
        if self.compression == TextureCompression::Bc5
            && self.color_space == TextureColorSpace::Srgb
        {
            return Err(
                "`compression` is `Bc5`, which holds two linear channels, but `color_space` \
                 is `Srgb`"
                    .into(),
            );
        }
        if let Some(cutoff) = self.alpha_coverage
            && !(cutoff > 0.0 && cutoff <= 1.0)
        {
            return Err(format!(
                "`alpha_coverage` is {cutoff}; it is an alpha cutoff, above 0 and at most 1"
            ));
        }
        if self.group.as_deref().is_some_and(|g| g.trim().is_empty()) {
            return Err("`group` is empty; name a group of `[texture_groups]`".into());
        }
        if self.compression == TextureCompression::Bc4
            && self.color_space == TextureColorSpace::Srgb
        {
            return Err(
                "`compression` is `Bc4`, which holds one linear channel, but `color_space` is \
                 `Srgb`"
                    .into(),
            );
        }
        if self.compression == TextureCompression::Bc6h
            && self
                .channels
                .is_some_and(|c| c.a != Channel::Alpha && c.a != Channel::One)
        {
            return Err(
                "`channels.a` has nowhere to go: `compression` is `Bc6h`, which has no alpha"
                    .into(),
            );
        }
        Ok(())
    }

    /// The settings as a file, with `\n` line ends on every platform so the same settings are
    /// the same bytes wherever they were written.
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new()
            .struct_names(false)
            .new_line("\n".to_owned());
        ron::ser::to_string_pretty(self, config).expect("texture settings always serialize")
    }

    /// Whether the file says nothing, which is a texture with no settings.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<TextureSettings, String> {
        TextureSettings::parse(text, Path::new("wood.png.texture.ron")).map_err(|e| e.to_string())
    }

    #[test]
    fn a_settings_file_is_named_after_its_texture() {
        let path = TextureSettings::path_for(Path::new("textures/wood.png"));
        assert_eq!(path, Path::new("textures/wood.png.texture.ron"));
        assert_eq!(
            TextureSettings::texture_for(&path).as_deref(),
            Some(Path::new("textures/wood.png"))
        );
        assert_eq!(
            TextureSettings::texture_for(Path::new("wood.material.ron")),
            None
        );
    }

    #[test]
    fn every_field_parses_and_round_trips() {
        let settings = parse(
            "(max_size: (full: Some(4096), downlevel: Some(1024)), color_space: Linear, \
             compression: None, mip_filter: Nearest, flip_green: true, \
             channels: Some((r: Green, g: InvertedAlpha, b: Red, a: One)))",
        )
        .unwrap();
        assert_eq!(settings.max_size.full, Some(4096));
        assert_eq!(settings.max_size.downlevel, Some(1024));
        assert_eq!(settings.color_space, TextureColorSpace::Linear);
        assert_eq!(settings.compression, TextureCompression::None);
        assert_eq!(settings.mip_filter, MipFilter::Nearest);
        assert!(settings.flip_green);
        assert_eq!(settings.channels.unwrap().g, Channel::InvertedAlpha);
        assert_eq!(parse(&settings.to_ron()).unwrap(), settings);

        let empty = parse("()").unwrap();
        assert!(empty.is_default());
        assert_eq!(empty.to_ron(), "()");
        assert_eq!(
            parse("(flip_green: true)").unwrap().to_ron(),
            "(\n    flip_green: true,\n)"
        );
    }

    #[test]
    fn mistakes_name_their_field() {
        for (text, field) in [
            ("(max_size: (full: Some(0)))", "max_size.full"),
            ("(max_size: (downlevel: Some(0)))", "max_size.downlevel"),
            (
                "(max_size: (full: Some(512), downlevel: Some(1024)))",
                "max_size.downlevel",
            ),
            ("(compression: Bc5, color_space: Srgb)", "compression"),
            (
                "(compression: Bc6h, channels: Some((r: Red, g: Green, b: Blue, a: Red)))",
                "channels.a",
            ),
            ("(flip_greem: true)", "flip_greem"),
            ("(compression: Bc9)", "Bc9"),
        ] {
            let error = parse(text).unwrap_err();
            assert!(error.contains(field), "{text}: {error}");
        }
    }
}
