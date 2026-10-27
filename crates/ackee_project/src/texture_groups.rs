//! `[texture_groups]` in `ackee.toml` (Phase 75c): named groups of textures, each with a
//! largest size, a level-of-detail bias and a streaming priority per graphics preset.
//!
//! A game's presets turn `texture_quality` down as a whole: every material texture at most
//! 2048, 1024 or 512 texels a side. Groups say it per kind of texture, so a 4 GB card's Low
//! can keep the characters' faces at 2048 while the world's walls drop to 512 and the
//! effects to 256:
//!
//! ```toml
//! [texture_groups.world]
//! folders = ["textures/world", "models/props"]
//! ultra = { }                             # as authored
//! high = { max_size = 2048 }
//! medium = { max_size = 1024 }
//! low = { max_size = 1024, lod_bias = 1 }  # 512 in the end: one more level dropped
//!
//! [texture_groups.characters]
//! folders = ["characters"]
//! low = { max_size = 2048, priority = 4.0 }
//! ```
//!
//! The four presets are the four `texture_quality` levels: `ultra` is 0, `high` 1, `medium` 2
//! and `low` 3. In a preset a group says:
//!
//! - `max_size`: the largest the group's textures are loaded at, in texels on the longer side.
//!   It replaces `texture_quality`'s own limit for them, larger or smaller; left out, the
//!   preset's limit stands.
//! - `lod_bias`: how many more top mip levels to leave out after that, 0 by default.
//! - `priority`: how much sooner the texture streamer reads the group's levels than an
//!   ungrouped texture's (1 by default; 4 is four times the claim).
//!
//! A texture belongs to the group whose folder holds it, the longest folder deciding, or to
//! the group its settings file names (`group: Some("characters")`). A texture in no group is
//! loaded exactly as it was before groups.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The preset names, in `texture_quality` order.
pub const PRESETS: [&str; 4] = ["ultra", "high", "medium", "low"];

/// `[texture_groups]`: the groups by name.
pub type TextureGroupsSection = BTreeMap<String, TextureGroup>;

/// One group.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextureGroup {
    /// The folders (relative to the asset root) whose textures are the group's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    #[serde(skip_serializing_if = "GroupPreset::is_default")]
    pub ultra: GroupPreset,
    #[serde(skip_serializing_if = "GroupPreset::is_default")]
    pub high: GroupPreset,
    #[serde(skip_serializing_if = "GroupPreset::is_default")]
    pub medium: GroupPreset,
    #[serde(skip_serializing_if = "GroupPreset::is_default")]
    pub low: GroupPreset,
}

/// What a group's textures get in one preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GroupPreset {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lod_bias: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<f32>,
}

impl GroupPreset {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// What a texture is loaded under: the size limit, the levels dropped below it and the
/// streaming weight, resolved for one preset.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureLimits {
    /// The largest side, replacing `texture_quality`'s limit; `None` keeps the preset's own.
    pub max_size: Option<u32>,
    /// Top levels left out after the size limit.
    pub lod_bias: u32,
    /// The streaming weight, 1 for an ungrouped texture.
    pub priority: f32,
}

impl Default for TextureLimits {
    fn default() -> Self {
        Self {
            max_size: None,
            lod_bias: 0,
            priority: 1.0,
        }
    }
}

impl TextureLimits {
    /// Whether these are an ungrouped texture's: what every texture had before groups.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl TextureGroup {
    /// The group's settings in the preset of `texture_quality` (0 ultra to 3 low; higher is
    /// low).
    pub fn preset(&self, texture_quality: u32) -> &GroupPreset {
        match texture_quality {
            0 => &self.ultra,
            1 => &self.high,
            2 => &self.medium,
            _ => &self.low,
        }
    }

    /// The limits the group's textures are loaded under at `texture_quality`.
    pub fn limits(&self, texture_quality: u32) -> TextureLimits {
        let preset = self.preset(texture_quality);
        TextureLimits {
            max_size: preset.max_size,
            lod_bias: preset.lod_bias.unwrap_or(0),
            priority: preset.priority.unwrap_or(1.0),
        }
    }
}

/// The group a texture belongs to: the one its settings file names, or the one whose folder
/// holds `path` (relative to the asset root, `/`-separated), the longest folder deciding and,
/// between folders of one length, the group whose name sorts first.
pub fn group_for<'a>(
    groups: &'a TextureGroupsSection,
    path: &str,
    named: Option<&str>,
) -> Option<(&'a str, &'a TextureGroup)> {
    if let Some(name) = named {
        return groups.get_key_value(name).map(|(n, g)| (n.as_str(), g));
    }
    let path = path.replace('\\', "/");
    groups
        .iter()
        .flat_map(|(name, group)| {
            group
                .folders
                .iter()
                .map(move |folder| (name, group, folder))
        })
        .filter(|(_, _, folder)| {
            let folder = folder.trim_matches('/');
            folder.is_empty() || path.starts_with(&format!("{folder}/"))
        })
        .max_by(|a, b| {
            let (la, lb) = (a.2.trim_matches('/').len(), b.2.trim_matches('/').len());
            la.cmp(&lb).then_with(|| b.0.cmp(a.0))
        })
        .map(|(name, group, _)| (name.as_str(), group))
}

/// What can be wrong with groups that parse.
pub fn validate(groups: &TextureGroupsSection) -> Result<(), String> {
    for (name, group) in groups {
        for (preset, values) in
            PRESETS
                .iter()
                .zip([&group.ultra, &group.high, &group.medium, &group.low])
        {
            if values.max_size == Some(0) {
                return Err(format!(
                    "[texture_groups.{name}] {preset}.max_size is 0; it is the longest side in \
                     texels, at least 1 (leave it out for the preset's own limit)"
                ));
            }
            if values.lod_bias.is_some_and(|bias| bias > 16) {
                return Err(format!(
                    "[texture_groups.{name}] {preset}.lod_bias is over 16 levels"
                ));
            }
            if let Some(priority) = values.priority
                && !(priority.is_finite() && priority > 0.0)
            {
                return Err(format!(
                    "[texture_groups.{name}] {preset}.priority is {priority}; it is a weight \
                     above 0"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups() -> TextureGroupsSection {
        toml::from_str(
            r#"
            [world]
            folders = ["textures", "textures/world/"]
            high = { max_size = 2048 }
            medium = { max_size = 1024 }
            low = { max_size = 1024, lod_bias = 1 }

            [characters]
            folders = ["characters"]
            low = { max_size = 2048, priority = 4.0 }

            [ui]
            folders = ["textures/ui"]
            "#,
        )
        .unwrap()
    }

    #[test]
    fn the_longest_folder_or_the_settings_decide() {
        let groups = groups();
        let name = |path, named| group_for(&groups, path, named).map(|(n, _)| n);
        assert_eq!(name("textures/rock.png", None), Some("world"));
        assert_eq!(name("textures/world/rock.png", None), Some("world"));
        assert_eq!(name("textures/ui/button.png", None), Some("ui"));
        assert_eq!(name("characters/ada/face.png", None), Some("characters"));
        assert_eq!(name("effects/smoke.png", None), None);
        assert_eq!(name("textures\\rock.png", None), Some("world"));
        assert_eq!(
            name("effects/smoke.png", Some("characters")),
            Some("characters")
        );
        assert_eq!(name("effects/smoke.png", Some("nope")), None);
    }

    #[test]
    fn each_preset_says_its_own() {
        let groups = groups();
        let world = &groups["world"];
        assert_eq!(world.limits(0), TextureLimits::default());
        assert_eq!(world.limits(1).max_size, Some(2048));
        assert_eq!(world.limits(3).max_size, Some(1024));
        assert_eq!(world.limits(3).lod_bias, 1);
        assert_eq!(world.limits(9), world.limits(3), "past low is low");
        assert_eq!(groups["characters"].limits(3).priority, 4.0);
        assert!(validate(&groups).is_ok());
    }

    #[test]
    fn nonsense_is_refused() {
        let bad = |text: &str| {
            let groups: TextureGroupsSection = toml::from_str(text).unwrap();
            validate(&groups).unwrap_err()
        };
        assert!(bad("[a]\nlow = { max_size = 0 }").contains("max_size"));
        assert!(bad("[a]\nlow = { lod_bias = 40 }").contains("lod_bias"));
        assert!(bad("[a]\nlow = { priority = 0.0 }").contains("priority"));
        assert!(toml::from_str::<TextureGroupsSection>("[a]\nlow = { size = 1 }").is_err());
    }
}
