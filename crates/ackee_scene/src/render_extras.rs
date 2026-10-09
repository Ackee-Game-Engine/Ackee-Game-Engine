//! Rendering extras' assets (Phase 63): lens flares and a game's own post effects.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One ghost of a lens flare: a disc along the line from the light through the screen's
/// centre.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlareGhost {
    /// Where along the line: 0 at the light, 1 at the centre, 2 mirrored across it.
    pub offset: f32,
    /// Radius as a share of the screen's height.
    pub size: f32,
    pub color: [f32; 3],
    /// 0 a hard disc, 1 soft to its centre.
    pub softness: f32,
}

impl Default for FlareGhost {
    fn default() -> Self {
        Self {
            offset: 1.5,
            size: 0.05,
            color: [0.4, 0.5, 0.8],
            softness: 0.6,
        }
    }
}

/// A `*.flare.ron`: how a light flares when it is on screen and not hidden.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlareDesc {
    /// The whole flare's brightness, times the light's.
    pub intensity: f32,
    pub ghosts: Vec<FlareGhost>,
    /// The ring round the light: its radius and width as shares of the screen's height (0
    /// for none) and its colour.
    pub halo_radius: f32,
    pub halo_width: f32,
    pub halo_color: [f32; 3],
    /// The glow at the light itself, as a share of the screen's height (0 for none).
    pub glow_size: f32,
}

impl Default for FlareDesc {
    /// A modest flare: a glow, a halo and four ghosts.
    fn default() -> Self {
        Self {
            intensity: 1.0,
            ghosts: vec![
                FlareGhost {
                    offset: 0.6,
                    size: 0.03,
                    color: [0.9, 0.6, 0.3],
                    softness: 0.5,
                },
                FlareGhost {
                    offset: 1.3,
                    size: 0.06,
                    color: [0.3, 0.6, 0.9],
                    softness: 0.7,
                },
                FlareGhost {
                    offset: 1.7,
                    size: 0.02,
                    color: [0.6, 0.9, 0.5],
                    softness: 0.3,
                },
                FlareGhost {
                    offset: 2.1,
                    size: 0.09,
                    color: [0.5, 0.4, 0.9],
                    softness: 0.9,
                },
            ],
            halo_radius: 0.35,
            halo_width: 0.02,
            halo_color: [0.6, 0.7, 1.0],
            glow_size: 0.08,
        }
    }
}

impl FlareDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("not a flare: {e}"))
    }
}

/// Where in the frame a post effect runs (the stages Phase 23's D1 names).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PostStage {
    /// On the HDR colour, before tonemapping: exposure-scaled light, as the bloom sees it.
    #[default]
    BeforeTonemap,
    /// On the tonemapped colour, before the anti-aliasing and the upscaler.
    AfterTonemap,
    /// On the final picture, before the UI is drawn over it.
    BeforeUi,
}

/// A parameter's value: one number or four.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PostParameter {
    Float(f32),
    Vec4([f32; 4]),
}

impl PostParameter {
    pub fn as_vec4(self) -> [f32; 4] {
        match self {
            PostParameter::Float(x) => [x, 0.0, 0.0, 0.0],
            PostParameter::Vec4(v) => v,
        }
    }
}

/// The most parameters a post effect has: they fill one 256-byte uniform block.
pub const MAX_POST_PARAMETERS: usize = 16;

/// A `*.post.ron`: a game's own full-screen effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostEffectDesc {
    pub stage: PostStage,
    /// The WGSL file, relative to the asset root. It defines `fn effect(input: PostInput) ->
    /// vec4<f32>` against the interface the engine prepends.
    pub shader: String,
    /// Named parameters and their defaults, in the order the shader reads them
    /// (`params.values[i]`).
    pub parameters: Vec<(String, PostParameter)>,
    /// Effects at one stage run in ascending order.
    pub order: i32,
    /// Whether it runs at all.
    pub enabled: bool,
}

impl Default for PostEffectDesc {
    fn default() -> Self {
        Self {
            stage: PostStage::BeforeTonemap,
            shader: String::new(),
            parameters: Vec::new(),
            order: 0,
            enabled: true,
        }
    }
}

impl PostEffectDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let desc: Self = ron::from_str(text).map_err(|e| format!("not a post effect: {e}"))?;
        if desc.parameters.len() > MAX_POST_PARAMETERS {
            return Err(format!(
                "{} parameters; a post effect has at most {MAX_POST_PARAMETERS}",
                desc.parameters.len()
            ));
        }
        let mut seen = BTreeMap::new();
        for (i, (name, _)) in desc.parameters.iter().enumerate() {
            if let Some(first) = seen.insert(name.clone(), i) {
                return Err(format!("parameter `{name}` twice (at {first} and {i})"));
            }
        }
        Ok(desc)
    }

    /// The index of a parameter by name.
    pub fn parameter(&self, name: &str) -> Option<usize> {
        self.parameters.iter().position(|(n, _)| n == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assets_read_with_their_defaults() {
        let flare = FlareDesc::parse("(intensity: 0.5, ghosts: [(offset: 1.2)])").unwrap();
        assert_eq!(flare.ghosts.len(), 1);
        assert_eq!(flare.ghosts[0].size, FlareGhost::default().size);
        let post = PostEffectDesc::parse(
            r#"(stage: AfterTonemap, shader: "effects/vignette.wgsl", parameters: [("strength", 0.4), ("tint", (1.0, 0.9, 0.8, 1.0))])"#,
        )
        .unwrap();
        assert_eq!(post.stage, PostStage::AfterTonemap);
        assert_eq!(post.parameter("tint"), Some(1));
        assert_eq!(post.parameters[0].1.as_vec4(), [0.4, 0.0, 0.0, 0.0]);
        assert!(
            PostEffectDesc::parse(r#"(parameters: [("a", 1.0), ("a", 2.0)])"#)
                .unwrap_err()
                .contains("twice")
        );
    }
}
