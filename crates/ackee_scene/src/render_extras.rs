//! Rendering extras' assets (Phase 63): lens flares and a game's own post effects, crowds drawn
//! from vertex animation textures, and impostors for any model (Phase 51g).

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

/// An entity's `lens_flare` section: its light flares, by an asset or as it says itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LensFlareDesc {
    /// A `*.flare.ron`, relative to the asset root. Without one, `inline` (or the default
    /// flare) is used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flare: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inline: Option<FlareDesc>,
    /// Times the flare's own intensity.
    pub intensity: f32,
}

impl Default for LensFlareDesc {
    fn default() -> Self {
        Self {
            flare: None,
            inline: None,
            intensity: 1.0,
        }
    }
}

/// One clip a `*.vat.ron` bakes, and the rate it is sampled at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VatClipDesc {
    pub name: String,
    pub fps: f32,
}

impl Default for VatClipDesc {
    fn default() -> Self {
        Self {
            name: String::new(),
            fps: 30.0,
        }
    }
}

/// A `*.vat.ron`: what to bake into vertex animation textures, cooked to `<asset>.vat`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VatSourceDesc {
    /// The skinned glTF, relative to the asset root.
    pub model: String,
    /// Which of its primitives (the first skinned one when `None`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primitive: Option<usize>,
    /// The clips, in order; every clip the model has, at 30 a second, when empty.
    pub clips: Vec<VatClipDesc>,
}

impl VatSourceDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("not a VAT source: {e}"))
    }
}

/// One member of a crowd as the scene places it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VatInstanceDesc {
    /// Relative to the entity.
    pub position: [f32; 3],
    /// Turned about +Y, degrees.
    pub yaw: f32,
    pub scale: f32,
    /// The clip it plays (the first when empty).
    pub clip: String,
    /// Where in the clip it starts, seconds.
    pub time: f32,
    /// How fast it plays: 1 at the clip's own rate.
    pub speed: f32,
}

impl Default for VatInstanceDesc {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            yaw: 0.0,
            scale: 1.0,
            clip: String::new(),
            time: 0.0,
            speed: 1.0,
        }
    }
}

/// A grid of a crowd's members, each starting at a time of its own from `seed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VatGridDesc {
    pub columns: u32,
    pub rows: u32,
    /// Metres between neighbours.
    pub spacing: f32,
    pub clip: String,
    pub seed: u64,
}

impl Default for VatGridDesc {
    fn default() -> Self {
        Self {
            columns: 10,
            rows: 10,
            spacing: 1.5,
            clip: String::new(),
            seed: 1,
        }
    }
}

/// A crowd that walks (Phase 67): its members become agents, spawned in a rectangle and sent
/// to goals, steered around each other and the walls by `ackee_crowd`. Rectangles and goals are
/// on the ground, x and z, relative to the crowd's entity.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrowdWalkDesc {
    /// How many agents to spawn, on top of the listed and grid members.
    pub agents: u32,
    /// Where they spawn: the rectangle's two corners.
    pub spawn: [[f32; 2]; 2],
    /// The ground they walk on; empty is the spawn rectangle with 20 m round it. Where the scene
    /// has a navigation mesh, only its cells on the mesh are walkable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area: Option<[[f32; 2]; 2]>,
    /// The walkable grid's cell, metres.
    pub cell: f32,
    /// Rectangles no one walks through (stalls, a fountain), on top of what the navigation mesh
    /// leaves out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<[[f32; 2]; 2]>,
    /// Each agent walks to one of these, in turn by its number.
    pub goals: Vec<[f32; 2]>,
    pub max_speed: f32,
    pub radius: f32,
    /// Distance bands of detail, metres from the nearest camera, and how often far agents step.
    pub near: f32,
    pub far: f32,
    pub far_interval: u32,
    /// The clips played while walking (sped up with the pace) and while standing.
    pub walk_clip: String,
    pub idle_clip: String,
    pub seed: u64,
}

impl Default for CrowdWalkDesc {
    fn default() -> Self {
        Self {
            agents: 100,
            spawn: [[-10.0, -10.0], [10.0, 10.0]],
            area: None,
            cell: 0.5,
            blocked: Vec::new(),
            goals: Vec::new(),
            max_speed: 1.4,
            radius: 0.3,
            near: 30.0,
            far: 80.0,
            far_interval: 4,
            walk_clip: "Walk".into(),
            idle_clip: "Idle".into(),
            seed: 1,
        }
    }
}

/// An entity's `vat_crowd` section: a crowd of one baked mesh, drawn in one draw (Phase 63b).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VatCrowdDesc {
    /// The `*.vat.ron`, relative to the asset root.
    pub vat: String,
    pub shadows: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub instances: Vec<VatInstanceDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grid: Option<VatGridDesc>,
    /// Members that walk as a crowd (Phase 67).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walk: Option<CrowdWalkDesc>,
    /// How members are drawn with distance (Phase 67c): their animation played less often,
    /// impostors far away, and none past a distance. `None` draws every member every frame, as
    /// a crowd always was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lod: Option<CrowdLodDesc>,
}

/// How a crowd's members are drawn with their distance from the camera (Phase 67c). Every band
/// is chosen from the member's distance alone, so a frame drawn twice is drawn the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrowdLodDesc {
    /// Nearer than this, metres, a member's animation plays every baked frame and blends
    /// between them.
    pub near: f32,
    /// Out to this, it moves on every second baked frame; past it, every fourth.
    pub mid: f32,
    /// Far members drawn as an impostor of the mesh, baked when the crowd is first drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impostor: Option<CrowdImpostorDesc>,
    /// Members farther than this, metres, are not drawn at all; 0 draws them at any distance.
    pub cull_distance: f32,
}

impl Default for CrowdLodDesc {
    fn default() -> Self {
        Self {
            near: 25.0,
            mid: 60.0,
            impostor: Some(CrowdImpostorDesc::default()),
            cull_distance: 0.0,
        }
    }
}

/// A crowd's impostor (Phase 67c): the mesh in one pose of one clip, baked from the vertex
/// animation texture, drawn for members from `distance` out and cross-faded with the mesh over
/// `fade` metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CrowdImpostorDesc {
    pub distance: f32,
    pub fade: f32,
    /// The clip the pose comes from (empty for the first) and the seconds into it.
    pub clip: String,
    pub time: f32,
    /// Views along each side of the atlas, and pixels along each side of one view.
    pub frames: u32,
    pub resolution: u32,
}

impl Default for CrowdImpostorDesc {
    fn default() -> Self {
        Self {
            distance: 80.0,
            fade: 8.0,
            clip: String::new(),
            time: 0.0,
            frames: 8,
            resolution: 64,
        }
    }
}

/// An entity's `impostor` section (Phase 51g): its model drawn as an octahedral impostor from
/// `distance` metres out, cross-faded with the mesh over `fade` metres. The impostor is baked
/// from the entity's mesh and materials when it is first drawn (the cook has no renderer), and
/// shared by every entity drawing the same model with the same settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImpostorDesc {
    pub distance: f32,
    pub fade: f32,
    /// Views along each side of the atlas, and pixels along each side of one view.
    pub frames: u32,
    pub resolution: u32,
    /// Views from above only (trees, rocks, buildings), or from every side.
    pub hemisphere: bool,
    /// Whether the impostor casts a shadow where the mesh has gone.
    pub shadows: bool,
}

impl Default for ImpostorDesc {
    fn default() -> Self {
        Self {
            distance: 60.0,
            fade: 6.0,
            frames: 8,
            resolution: 128,
            hemisphere: true,
            shadows: true,
        }
    }
}

impl VatCrowdDesc {
    /// Every member: the listed ones, then the grid's, row by row, centred on the entity.
    pub fn members(&self) -> Vec<VatInstanceDesc> {
        let mut members = self.instances.clone();
        if let Some(grid) = &self.grid {
            let mut state = grid.seed;
            let mut next = || {
                // SplitMix64: a time per member that is the same on every machine.
                state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
            };
            let half = |n: u32| (n.max(1) - 1) as f32 * grid.spacing * 0.5;
            for row in 0..grid.rows {
                for column in 0..grid.columns {
                    members.push(VatInstanceDesc {
                        position: [
                            column as f32 * grid.spacing - half(grid.columns),
                            0.0,
                            row as f32 * grid.spacing - half(grid.rows),
                        ],
                        yaw: next() * 360.0,
                        clip: grid.clip.clone(),
                        time: next() * 10.0,
                        ..Default::default()
                    });
                }
            }
        }
        members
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
        let vat = VatSourceDesc::parse(r#"(model: "people/walker.glb", clips: [(name: "walk")])"#)
            .unwrap();
        assert_eq!(vat.clips[0].fps, 30.0);
    }

    #[test]
    fn a_grid_crowd_is_the_same_every_time() {
        let crowd = VatCrowdDesc {
            vat: "walker.vat.ron".into(),
            instances: vec![VatInstanceDesc::default()],
            grid: Some(VatGridDesc {
                columns: 3,
                rows: 2,
                spacing: 2.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let members = crowd.members();
        assert_eq!(members.len(), 7);
        assert_eq!(members[1].position, [-2.0, 0.0, -1.0]);
        assert_eq!(members[6].position, [2.0, 0.0, 1.0]);
        assert_eq!(members, crowd.members());
        assert!(members[1..].iter().all(|m| (0.0..10.0).contains(&m.time)));
        assert_ne!(members[1].time, members[2].time);
    }
}
