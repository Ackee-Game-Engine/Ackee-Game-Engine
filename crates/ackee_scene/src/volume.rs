//! Render profiles and the volumes that blend them.
//!
//! A scene's `environment` section sets every scene-wide rendering setting once, at load. That
//! is enough for a scene that looks the same everywhere and nowhere near enough for one that
//! does not: walking indoors should darken the exposure and thicken the fog, and standing
//! under the colonnade should not.
//!
//! A [`RenderProfile`] is a `*.volume.ron` file in which every field is optional — an
//! *override*, in HDRP's sense. A [`RenderVolumeDesc`] on an entity points at one and says
//! where it applies: everywhere ([`VolumeShapeDesc::Global`]), or inside a box or a sphere,
//! fading in over a blend distance, with a priority deciding who wins where two overlap.
//!
//! Each frame the volumes containing the camera are sorted by priority and blended into the
//! scene's own settings, lowest priority first; [`blend`] is that walk and
//! [`RenderSettings`] is what comes out. A scene with no volumes blends nothing and gets
//! exactly what its `environment` said, which is why adding all of this changed no existing
//! scene.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::format::{
    AmbientOcclusionDesc, AntiAliasingDesc, DepthOfFieldDesc, EnvironmentDesc, ExposureModeDesc,
    FogDesc, GradingDesc, MotionBlurDesc, OutlineDesc, ReflectionsDesc, SceneError, ShadowsDesc,
    ToonDesc, UpscalerQualityDesc,
};

/// The suffix of a render profile file.
pub const PROFILE_SUFFIX: &str = ".volume.ron";

/// An override of a setting that is itself off or on: `Off` turns the effect off, `On`
/// turns it on with these settings. A field left out of the profile changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EffectOverride<T> {
    Off,
    On(T),
}

impl<T> EffectOverride<T> {
    /// The effect as the resolved settings hold it.
    pub fn into_option(self) -> Option<T> {
        match self {
            Self::Off => None,
            Self::On(value) => Some(value),
        }
    }
}

impl<T> From<Option<T>> for EffectOverride<T> {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(value) => Self::On(value),
            None => Self::Off,
        }
    }
}

/// `*.volume.ron`: overrides of the scene-wide rendering settings.
///
/// Every field is optional and a missing one is not an override but a silence: whatever the
/// scene, or a lower-priority volume, already said stays. The fields are the `environment`
/// section's, so a profile is read by anyone who has read a scene.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderProfile {
    /// The sky: an image or a `*.sky.ron` under the asset directory, blended to over two
    /// seconds when the profile takes hold (Phase 50d). A volume replaces the sky rather than
    /// mixing it field by field, as it does the grade.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky: Option<String>,
    /// Multiplies the sky image, for the skybox and its lighting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sky_intensity: Option<f32>,
    /// How much of the sky image shows over a computed sky (Phase 50d), blended by weight like
    /// any number: a volume or a weather preset that sets it to 0 fades the image into the
    /// computed sky.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_sky_weight: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure: Option<f32>,
    /// The camera's settings or a meter instead of the multiplier. `Some(None)` is an
    /// override back to the plain multiplier, which is why this is a nested option.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exposure_mode: Option<Option<ExposureModeDesc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bloom_threshold: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bloom_intensity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tonemapping: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anti_aliasing: Option<AntiAliasingDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upscaler_quality: Option<UpscalerQualityDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharpness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<EffectOverride<AmbientOcclusionDesc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reflections: Option<EffectOverride<ReflectionsDesc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dynamic_gi: Option<bool>,
    /// The whole grade, which a volume replaces rather than blends field by field: a grade is
    /// a look, and half of one look mixed into half of another is neither.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grading: Option<GradingDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth_of_field: Option<EffectOverride<DepthOfFieldDesc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub motion_blur: Option<EffectOverride<MotionBlurDesc>>,
    /// The shadows, whole: a profile that mentions them replaces every field at once. The
    /// resolution and the cascade count reallocate the maps, so blending them by distance
    /// would rebuild the shadow array as the camera walked -- they switch, like the other
    /// discrete settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadows: Option<ShadowsDesc>,
    /// The fog, whole. Density and colour could be blended field by field, but a volume that
    /// says "it is smoky in here" means all of it or none, and half a smoke is a muddy white.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<FogDesc>,
    /// Toon shading: `On` with its settings, or `Off` for a volume drawn physically in a toon
    /// scene. Where both sides are on, the numbers blend and the band count switches halfway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toon: Option<EffectOverride<ToonDesc>>,
    /// Ink outlines, the same way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outline: Option<EffectOverride<OutlineDesc>>,
    /// Global material parameters this profile moves. Unlike the fields above, this is a map
    /// rather than one value, and a parameter it does not name is left where it was — so an
    /// interior volume can raise `dust` without saying anything about `wetness`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, [f32; 4]>,
}

impl RenderProfile {
    /// Loads a profile file.
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        let text = ackee_vfs::read_to_string(path).map_err(|source| SceneError::Io {
            path: path.into(),
            source,
        })?;
        Self::parse(&text, path)
    }

    pub fn parse(text: &str, path: &Path) -> Result<Self, SceneError> {
        ron::from_str(text).map_err(|e| SceneError::Parse {
            path: path.into(),
            message: e.to_string(),
        })
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("render profiles always serialize")
    }

    /// Whether the profile overrides nothing at all.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The overrides of `other` on top of this profile's: a field `other` sets replaces this
    /// one's, a field it leaves out keeps this one's. Used to put a volume's inline overrides
    /// over the profile file it names.
    pub fn over(&self, other: &Self) -> Self {
        Self {
            sky: other.sky.clone().or_else(|| self.sky.clone()),
            sky_intensity: other.sky_intensity.or(self.sky_intensity),
            image_sky_weight: other.image_sky_weight.or(self.image_sky_weight),
            exposure: other.exposure.or(self.exposure),
            exposure_mode: other.exposure_mode.or(self.exposure_mode),
            bloom_threshold: other.bloom_threshold.or(self.bloom_threshold),
            bloom_intensity: other.bloom_intensity.or(self.bloom_intensity),
            tonemapping: other.tonemapping.or(self.tonemapping),
            anti_aliasing: other.anti_aliasing.or(self.anti_aliasing),
            upscaler_quality: other.upscaler_quality.or(self.upscaler_quality),
            sharpness: other.sharpness.or(self.sharpness),
            ambient_occlusion: other.ambient_occlusion.or(self.ambient_occlusion),
            reflections: other.reflections.or(self.reflections),
            dynamic_gi: other.dynamic_gi.or(self.dynamic_gi),
            grading: other.grading.clone().or_else(|| self.grading.clone()),
            depth_of_field: other.depth_of_field.or(self.depth_of_field),
            motion_blur: other.motion_blur.or(self.motion_blur),
            shadows: other.shadows.or(self.shadows),
            fog: other.fog.or(self.fog),
            toon: other.toon.or(self.toon),
            outline: other.outline.or(self.outline),
            parameters: {
                let mut parameters = self.parameters.clone();
                parameters.extend(other.parameters.clone());
                parameters
            },
        }
    }

    /// Every field of a scene's environment as an override, which is the global profile a
    /// scene has before any volume: the default everything else blends away from.
    pub fn from_environment(environment: &EnvironmentDesc) -> Self {
        Self {
            sky: environment.skybox.clone(),
            sky_intensity: Some(environment.sky_intensity),
            image_sky_weight: Some(environment.image_sky_weight),
            exposure: Some(environment.exposure),
            exposure_mode: Some(environment.exposure_mode),
            bloom_threshold: Some(environment.bloom_threshold),
            bloom_intensity: Some(environment.bloom_intensity),
            tonemapping: Some(environment.tonemapping),
            anti_aliasing: Some(environment.anti_aliasing),
            upscaler_quality: Some(environment.upscaler_quality),
            sharpness: Some(environment.sharpness),
            ambient_occlusion: Some(environment.ambient_occlusion.into()),
            reflections: Some(environment.reflections.into()),
            dynamic_gi: Some(environment.dynamic_gi),
            grading: Some(environment.grading.clone()),
            depth_of_field: Some(environment.depth_of_field.into()),
            motion_blur: Some(environment.motion_blur.into()),
            shadows: Some(environment.shadows),
            fog: Some(environment.fog),
            toon: Some(environment.toon.into()),
            outline: Some(environment.outline.into()),
            parameters: environment.parameters.clone(),
        }
    }
}

/// The scene-wide rendering settings in force this frame: what the volumes blended to.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderSettings {
    /// The sky in force: the scene's `skybox`, or a profile's `sky`.
    pub sky: Option<String>,
    pub sky_intensity: f32,
    /// How much of the sky image shows over a computed sky (Phase 50d).
    pub image_sky_weight: f32,
    pub exposure: f32,
    pub exposure_mode: Option<ExposureModeDesc>,
    pub bloom_threshold: f32,
    pub bloom_intensity: f32,
    pub tonemapping: bool,
    pub anti_aliasing: AntiAliasingDesc,
    /// How far below the output an upscaler draws, where `anti_aliasing` is one.
    pub upscaler_quality: UpscalerQualityDesc,
    /// How much an upscaler sharpens, 0 to 1.
    pub sharpness: f32,
    /// Whether DLSS denoises traced reflections with Ray Reconstruction where it can. Not a
    /// scene or volume setting -- scenes do not say which denoiser the player's GPU runs --
    /// so it is on unless gameplay turns it off by name.
    pub ray_reconstruction: bool,
    pub ambient_occlusion: Option<AmbientOcclusionDesc>,
    pub reflections: Option<ReflectionsDesc>,
    pub dynamic_gi: bool,
    pub grading: GradingDesc,
    pub depth_of_field: Option<DepthOfFieldDesc>,
    pub motion_blur: Option<MotionBlurDesc>,
    /// How far the main light's shadows reach and how they are filtered.
    pub shadows: ShadowsDesc,
    /// The fog the scene is under, before any fog volume adds to it.
    pub fog: FogDesc,
    /// Toon shading, where it is on.
    pub toon: Option<ToonDesc>,
    /// Ink outlines, where they are on.
    pub outline: Option<OutlineDesc>,
    /// Global material parameters in force, by name.
    pub parameters: BTreeMap<String, [f32; 4]>,
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self::from_environment(&EnvironmentDesc::default())
    }
}

impl RenderSettings {
    /// The settings a scene has with no volumes: its `environment` section.
    pub fn from_environment(environment: &EnvironmentDesc) -> Self {
        Self {
            sky: environment.skybox.clone(),
            sky_intensity: environment.sky_intensity,
            image_sky_weight: environment.image_sky_weight,
            exposure: environment.exposure,
            exposure_mode: environment.exposure_mode,
            bloom_threshold: environment.bloom_threshold,
            bloom_intensity: environment.bloom_intensity,
            tonemapping: environment.tonemapping,
            anti_aliasing: environment.anti_aliasing,
            upscaler_quality: environment.upscaler_quality,
            sharpness: environment.sharpness,
            ray_reconstruction: true,
            ambient_occlusion: environment.ambient_occlusion,
            reflections: environment.reflections,
            dynamic_gi: environment.dynamic_gi,
            grading: environment.grading.clone(),
            depth_of_field: environment.depth_of_field,
            motion_blur: environment.motion_blur,
            shadows: environment.shadows,
            fog: environment.fog,
            toon: environment.toon,
            outline: environment.outline,
            parameters: environment.parameters.clone(),
        }
    }
}

/// Where a volume's profile applies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum VolumeShapeDesc {
    /// Everywhere, whatever the camera is doing. A scene's own settings are the global volume
    /// nobody wrote down; this is how a second one is written.
    #[default]
    Global,
    /// Inside a box of this size in meters, centered on the entity and turned with it.
    Box { size: [f32; 3] },
    /// Inside a sphere of this radius in meters, centered on the entity.
    Sphere { radius: f32 },
}

impl VolumeShapeDesc {
    /// How much of the profile applies at a point in the volume's local space: 1 well inside,
    /// falling to 0 across `blend` meters of the edge, and 0 outside.
    ///
    /// A blend distance of zero is a hard edge, which is what a volume that swaps a look on a
    /// threshold wants. `local` is the point in the entity's space, so a rotated box is a
    /// rotated box.
    pub fn weight(&self, local: [f32; 3], blend: f32) -> f32 {
        let depth = match self {
            Self::Global => return 1.0,
            Self::Box { size } => {
                let mut depth = f32::INFINITY;
                for axis in 0..3 {
                    let half = size[axis].abs() * 0.5;
                    depth = depth.min(half - local[axis].abs());
                }
                depth
            }
            Self::Sphere { radius } => {
                let distance =
                    (local[0] * local[0] + local[1] * local[1] + local[2] * local[2]).sqrt();
                radius.abs() - distance
            }
        };
        if depth < 0.0 {
            return 0.0;
        }
        if blend <= 0.0 {
            return 1.0;
        }
        (depth / blend).clamp(0.0, 1.0)
    }
}

/// A `render_volume` entity section: a profile, where it applies, and who wins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderVolumeDesc {
    /// A `*.volume.ron` profile, relative to the asset directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Overrides written here instead of (or on top of) the file's.
    #[serde(skip_serializing_if = "RenderProfile::is_empty")]
    pub overrides: RenderProfile,
    #[serde(skip_serializing_if = "crate::format::is_default")]
    pub shape: VolumeShapeDesc,
    /// How far inside the shape's edge the profile fades in, in meters.
    pub blend: f32,
    /// Higher priorities are blended last, so they win where volumes overlap.
    #[serde(skip_serializing_if = "crate::format::is_default")]
    pub priority: i32,
}

impl Default for RenderVolumeDesc {
    fn default() -> Self {
        Self {
            profile: None,
            overrides: RenderProfile::default(),
            shape: VolumeShapeDesc::Global,
            blend: 1.0,
            priority: 0,
        }
    }
}

/// One volume as [`blend`] takes it: a profile, how much of it applies, and what to call it
/// in the editor when it turns out to be the reason a setting has the value it has.
#[derive(Debug, Clone, PartialEq)]
pub struct BlendedVolume {
    pub profile: RenderProfile,
    /// 0 to 1, from [`VolumeShapeDesc::weight`].
    pub weight: f32,
    pub priority: i32,
    /// The entity's name, for the Settings panel.
    pub source: String,
}

/// Where each setting's value came from: the field name and the volume that last moved it.
/// Settings no volume touched are absent, which the editor reads as "from the scene".
pub type SettingSources = BTreeMap<&'static str, String>;

/// Blends the volumes into the scene's settings, lowest priority first.
///
/// Numbers are interpolated by weight, so a camera crossing a volume's blend distance sees
/// the exposure move rather than jump. Everything else — an enum, a flag, an effect being on
/// at all — has nothing between its values, so it switches at half weight instead, which puts
/// the switch in the middle of the blend distance where the numbers are half way too.
pub fn blend(base: &RenderSettings, volumes: &[BlendedVolume]) -> (RenderSettings, SettingSources) {
    let mut settings = base.clone();
    let mut sources = SettingSources::new();
    let mut order: Vec<&BlendedVolume> = volumes.iter().filter(|v| v.weight > 0.0).collect();
    order.sort_by_key(|v| v.priority);
    for volume in order {
        let t = volume.weight.clamp(0.0, 1.0);
        let mut from = |field| {
            sources.insert(field, volume.source.clone());
        };
        let p = &volume.profile;
        if let Some(value) = p.sky_intensity {
            settings.sky_intensity = lerp(settings.sky_intensity, value, t);
            from("sky_intensity");
        }
        if let Some(value) = p.image_sky_weight {
            settings.image_sky_weight = lerp(settings.image_sky_weight, value, t);
            from("image_sky_weight");
        }
        if let Some(value) = p.exposure {
            settings.exposure = lerp(settings.exposure, value, t);
            from("exposure");
        }
        if let Some(value) = p.exposure_mode
            && t >= 0.5
        {
            settings.exposure_mode = value;
            from("exposure_mode");
        }
        if let Some(value) = p.bloom_threshold {
            settings.bloom_threshold = lerp(settings.bloom_threshold, value, t);
            from("bloom_threshold");
        }
        if let Some(value) = p.bloom_intensity {
            settings.bloom_intensity = lerp(settings.bloom_intensity, value, t);
            from("bloom_intensity");
        }
        if let Some(value) = p.tonemapping
            && t >= 0.5
        {
            settings.tonemapping = value;
            from("tonemapping");
        }
        if let Some(value) = p.anti_aliasing
            && t >= 0.5
        {
            settings.anti_aliasing = value;
            from("anti_aliasing");
        }
        if let Some(value) = p.upscaler_quality
            && t >= 0.5
        {
            settings.upscaler_quality = value;
            from("upscaler_quality");
        }
        if let Some(value) = p.sharpness {
            settings.sharpness = lerp(settings.sharpness, value, t);
            from("sharpness");
        }
        if let Some(value) = p.ambient_occlusion {
            let target = value.into_option();
            match (settings.ambient_occlusion, target) {
                // Both on: the numbers have somewhere to move between them.
                (Some(a), Some(b)) => {
                    settings.ambient_occlusion = Some(AmbientOcclusionDesc {
                        radius: lerp(a.radius, b.radius, t),
                        intensity: lerp(a.intensity, b.intensity, t),
                    });
                    from("ambient_occlusion");
                }
                _ if t >= 0.5 => {
                    settings.ambient_occlusion = target;
                    from("ambient_occlusion");
                }
                _ => {}
            }
        }
        if let Some(value) = p.reflections
            && t >= 0.5
        {
            settings.reflections = value.into_option();
            from("reflections");
        }
        if let Some(value) = p.dynamic_gi
            && t >= 0.5
        {
            settings.dynamic_gi = value;
            from("dynamic_gi");
        }
        if let Some(value) = &p.grading
            && t >= 0.5
        {
            settings.grading = value.clone();
            from("grading");
        }
        if let Some(value) = &p.sky
            && t >= 0.5
        {
            settings.sky = Some(value.clone());
            from("sky");
        }
        if let Some(value) = p.depth_of_field
            && t >= 0.5
        {
            settings.depth_of_field = value.into_option();
            from("depth_of_field");
        }
        if let Some(value) = p.motion_blur
            && t >= 0.5
        {
            settings.motion_blur = value.into_option();
            from("motion_blur");
        }
        if let Some(value) = p.shadows
            && t >= 0.5
        {
            settings.shadows = value;
            from("shadows");
        }
        if let Some(value) = p.fog
            && t >= 0.5
        {
            settings.fog = value;
            from("fog");
        }
        if let Some(value) = p.toon {
            let target = value.into_option();
            match (settings.toon, target) {
                (Some(a), Some(b)) => {
                    settings.toon = Some(blend_toon(&a, &b, t));
                    from("toon");
                }
                _ if t >= 0.5 => {
                    settings.toon = target;
                    from("toon");
                }
                _ => {}
            }
        }
        if let Some(value) = p.outline {
            let target = value.into_option();
            match (settings.outline, target) {
                (Some(a), Some(b)) => {
                    settings.outline = Some(blend_outline(&a, &b, t));
                    from("outline");
                }
                _ if t >= 0.5 => {
                    settings.outline = target;
                    from("outline");
                }
                _ => {}
            }
        }
        for (name, target) in &p.parameters {
            // A parameter the base never mentioned starts at one, which is what a material
            // that multiplies by an unset parameter already reads.
            let current = settings.parameters.get(name).copied().unwrap_or([1.0; 4]);
            let blended = std::array::from_fn(|i| lerp(current[i], target[i], t));
            settings.parameters.insert(name.clone(), blended);
        }
        if !p.parameters.is_empty() {
            from("parameters");
        }
    }
    (settings, sources)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| lerp(a[i], b[i], t))
}

/// Two toon looks mixed: every number by weight, and the band count -- which has nothing
/// between its values -- switching halfway, as the other discrete settings do.
fn blend_toon(a: &ToonDesc, b: &ToonDesc, t: f32) -> ToonDesc {
    ToonDesc {
        bands: if t >= 0.5 { b.bands } else { a.bands },
        softness: lerp(a.softness, b.softness, t),
        shadow_tint: lerp3(a.shadow_tint, b.shadow_tint, t),
        shadow_floor: lerp(a.shadow_floor, b.shadow_floor, t),
        rim: lerp(a.rim, b.rim, t),
        rim_color: lerp3(a.rim_color, b.rim_color, t),
        specular: lerp(a.specular, b.specular, t),
        specular_size: lerp(a.specular_size, b.specular_size, t),
    }
}

fn blend_outline(a: &OutlineDesc, b: &OutlineDesc, t: f32) -> OutlineDesc {
    OutlineDesc {
        thickness: lerp(a.thickness, b.thickness, t),
        color: lerp3(a.color, b.color, t),
        depth_threshold: lerp(a.depth_threshold, b.depth_threshold, t),
        normal_threshold: lerp(a.normal_threshold, b.normal_threshold, t),
        fade_start: lerp(a.fade_start, b.fade_start, t),
        fade_end: lerp(a.fade_end, b.fade_end, t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(exposure: f32, weight: f32, priority: i32, source: &str) -> BlendedVolume {
        BlendedVolume {
            profile: RenderProfile {
                exposure: Some(exposure),
                ..RenderProfile::default()
            },
            weight,
            priority,
            source: source.into(),
        }
    }

    #[test]
    fn a_scene_without_volumes_keeps_its_environment() {
        let base = RenderSettings::from_environment(&EnvironmentDesc::default());
        let (settings, sources) = blend(&base, &[]);
        assert_eq!(settings, base);
        assert!(sources.is_empty(), "nothing came from a volume");
    }

    #[test]
    fn two_overlapping_volumes_blend_by_priority_and_weight() {
        let base = RenderSettings {
            exposure: 1.0,
            ..RenderSettings::default()
        };
        // The low-priority volume is fully inside, the high-priority one half way in.
        let (settings, sources) = blend(
            &base,
            &[
                volume(3.0, 1.0, 10, "Interior"),
                volume(0.0, 1.0, 0, "Terrace"),
            ],
        );
        assert_eq!(
            settings.exposure, 3.0,
            "the higher priority is blended last"
        );
        assert_eq!(sources["exposure"], "Interior");

        let (settings, _) = blend(
            &base,
            &[
                volume(3.0, 0.5, 10, "Interior"),
                volume(0.0, 1.0, 0, "Terrace"),
            ],
        );
        assert_eq!(settings.exposure, 1.5, "half way from 0 to 3");
    }

    #[test]
    fn weight_falls_off_across_the_blend_distance() {
        let shape = VolumeShapeDesc::Box {
            size: [4.0, 4.0, 4.0],
        };
        assert_eq!(shape.weight([0.0, 0.0, 0.0], 1.0), 1.0, "well inside");
        assert_eq!(shape.weight([1.5, 0.0, 0.0], 1.0), 0.5, "half a meter in");
        assert_eq!(shape.weight([2.0, 0.0, 0.0], 1.0), 0.0, "on the face");
        assert_eq!(shape.weight([3.0, 0.0, 0.0], 1.0), 0.0, "outside");
        assert_eq!(
            shape.weight([1.5, 0.0, 0.0], 0.0),
            1.0,
            "no blend, hard edge"
        );

        let sphere = VolumeShapeDesc::Sphere { radius: 2.0 };
        assert_eq!(sphere.weight([0.0, 0.0, 0.0], 1.0), 1.0);
        assert_eq!(sphere.weight([1.5, 0.0, 0.0], 1.0), 0.5);
        assert_eq!(sphere.weight([2.5, 0.0, 0.0], 1.0), 0.0);
        assert_eq!(VolumeShapeDesc::Global.weight([1e6, 0.0, 0.0], 1.0), 1.0);
    }

    #[test]
    fn a_zero_weight_volume_is_not_a_source() {
        let base = RenderSettings::default();
        let (settings, sources) = blend(&base, &[volume(9.0, 0.0, 0, "Far away")]);
        assert_eq!(settings.exposure, base.exposure);
        assert!(sources.is_empty());
    }

    #[test]
    fn discrete_settings_switch_at_half_weight() {
        let base = RenderSettings {
            tonemapping: true,
            ..RenderSettings::default()
        };
        let off = |weight| BlendedVolume {
            profile: RenderProfile {
                tonemapping: Some(false),
                ..RenderProfile::default()
            },
            weight,
            priority: 0,
            source: "Flat".into(),
        };
        assert!(blend(&base, &[off(0.49)]).0.tonemapping, "not yet");
        assert!(!blend(&base, &[off(0.5)]).0.tonemapping, "half way in");
    }

    #[test]
    fn inline_overrides_sit_on_top_of_the_profile_file() {
        let file = RenderProfile {
            exposure: Some(2.0),
            bloom_intensity: Some(0.1),
            ..RenderProfile::default()
        };
        let inline = RenderProfile {
            exposure: Some(0.5),
            ..RenderProfile::default()
        };
        let merged = file.over(&inline);
        assert_eq!(merged.exposure, Some(0.5), "the entity's wins");
        assert_eq!(merged.bloom_intensity, Some(0.1), "the file's stays");
    }

    /// A volume turns toon shading off where the scene has it, switching halfway in; where
    /// both sides have it the numbers blend and the band count switches.
    #[test]
    fn toon_and_outlines_blend_like_effects() {
        let base = RenderSettings {
            toon: Some(ToonDesc::default()),
            outline: Some(OutlineDesc::default()),
            ..RenderSettings::default()
        };
        let off = |weight| BlendedVolume {
            profile: RenderProfile {
                toon: Some(EffectOverride::Off),
                outline: Some(EffectOverride::Off),
                ..RenderProfile::default()
            },
            weight,
            priority: 0,
            source: "Gallery".into(),
        };
        assert!(blend(&base, &[off(0.4)]).0.toon.is_some(), "not yet");
        let (inside, sources) = blend(&base, &[off(0.6)]);
        assert!(inside.toon.is_none() && inside.outline.is_none());
        assert_eq!(sources["toon"], "Gallery");

        let other = ToonDesc {
            bands: 5,
            rim: 1.25,
            ..ToonDesc::default()
        };
        let thicker = OutlineDesc {
            thickness: 3.6,
            ..OutlineDesc::default()
        };
        let volume = |weight| BlendedVolume {
            profile: RenderProfile {
                toon: Some(EffectOverride::On(other)),
                outline: Some(EffectOverride::On(thicker)),
                ..RenderProfile::default()
            },
            weight,
            priority: 0,
            source: "Dusk".into(),
        };
        let (quarter, _) = blend(&base, &[volume(0.25)]);
        let toon = quarter.toon.expect("still on");
        assert_eq!(toon.bands, 3, "the count switches at half weight");
        assert!(
            (toon.rim - 0.5).abs() < 1e-6,
            "a quarter of the way to 1.25"
        );
        assert!((quarter.outline.expect("on").thickness - 2.1).abs() < 1e-6);
        assert_eq!(blend(&base, &[volume(0.75)]).0.toon.expect("on").bands, 5);
    }

    #[test]
    fn profiles_round_trip_through_ron() {
        let profile = RenderProfile {
            exposure: Some(0.25),
            ambient_occlusion: Some(EffectOverride::On(AmbientOcclusionDesc {
                radius: 0.8,
                intensity: 1.5,
            })),
            reflections: Some(EffectOverride::Off),
            ..RenderProfile::default()
        };
        let text = profile.to_ron();
        let back = RenderProfile::parse(&text, Path::new("test.volume.ron")).expect("parses");
        assert_eq!(back, profile);
        assert!(
            !text.contains("bloom_threshold"),
            "a field nobody overrode is not written: {text}"
        );
    }
}
