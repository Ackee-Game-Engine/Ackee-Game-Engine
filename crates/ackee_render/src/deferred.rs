//! The deferred pipeline beside the forward one (Phase 72, [ADR 0069]).
//!
//! The renderer is clustered forward ([ADR 0017]) and stays so by default. On the Full tier a
//! project, a camera or a player can choose a second, deferred opaque path instead: a 24-byte
//! G-buffer drawn with an equal depth test over the pre-pass's depth, the decals and the
//! weather applied over it by one compute pass, and a compute lighting pass over the same
//! cluster lists and lighting functions as the forward shader. Everything around the opaque
//! scene — the pre-pass, the shadows, the GI, the sky, what blends, the post — is shared.
//!
//! This module holds what the rest of the engine sees: the choice and the order its sources
//! are taken in, why a frame that asked for deferred drew forward, which materials the
//! G-buffer cannot carry and why, the G-buffer's layout and its CPU decoding (for the debug
//! views' tests), and the debug views themselves. The GPU half is `renderer/deferred.rs`.
//!
//! [ADR 0017]: ../../../docs/adr/0017-clustered-forward-shading.md
//! [ADR 0069]: ../../../docs/adr/0069-a-deferred-pipeline-beside-the-forward-one.md

use crate::renderer::MaterialDesc;

/// The environment variable that overrides a project's `[render] pipeline` for one run:
/// `forward` or `deferred`. What `ackee parity --pipeline` sets for the players it starts.
pub const PIPELINE_ENV: &str = "ACKEE_RENDER_PIPELINE";

/// The graphics setting that chooses the pipeline at run time, by name (ABI 1.11's path):
/// 0 forward, 1 deferred, NaN hands the choice back to the camera and the project.
pub const PIPELINE_SETTING: &str = "render_pipeline";

/// Which pipeline draws the opaque scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RenderPipeline {
    /// Clustered forward: every opaque surface lit where it is drawn. The default.
    #[default]
    Forward,
    /// A G-buffer, then the decals and weather over it, then a compute lighting pass. Full tier
    /// only; asked for on Downlevel it draws forward.
    Deferred,
}

impl RenderPipeline {
    /// The number the graphics setting reads and writes: 0 forward, 1 deferred.
    pub fn index(self) -> u32 {
        match self {
            Self::Forward => 0,
            Self::Deferred => 1,
        }
    }

    /// The pipeline a graphics setting's value names, or `None` for anything but 0 and 1.
    pub fn from_index(value: f32) -> Option<Self> {
        match value {
            0.0 => Some(Self::Forward),
            1.0 => Some(Self::Deferred),
            _ => None,
        }
    }

    /// Its name in `ackee.toml`, `game.toml`, a scene and `ACKEE_RENDER_PIPELINE`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Deferred => "deferred",
        }
    }

    /// The pipeline a name says, ignoring case and surrounding space.
    pub fn named(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "forward" => Some(Self::Forward),
            "deferred" => Some(Self::Deferred),
            _ => None,
        }
    }

    /// `ACKEE_RENDER_PIPELINE`, where it names a pipeline.
    pub fn from_env() -> Option<Self> {
        std::env::var(PIPELINE_ENV)
            .ok()
            .and_then(|value| Self::named(&value))
    }
}

/// Where a frame's pipeline comes from. The first source that says wins: the graphics setting
/// over the active camera over the project; with none of them, forward.
///
/// It is not a render-volume setting: two pipelines do not blend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PipelineChoice {
    /// The `render_pipeline` graphics setting, from an options menu or a script.
    pub setting: Option<RenderPipeline>,
    /// The active camera's `Camera::pipeline`.
    pub camera: Option<RenderPipeline>,
    /// The project's `[render] pipeline`, or `ACKEE_RENDER_PIPELINE` over it.
    pub project: Option<RenderPipeline>,
}

impl PipelineChoice {
    /// The pipeline asked for, before the tier and the frame have their say.
    pub fn resolve(self) -> RenderPipeline {
        self.setting
            .or(self.camera)
            .or(self.project)
            .unwrap_or_default()
    }
}

/// Why a frame that asked for deferred drew forward. A frame falls back for itself alone; the
/// next one asks again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeferredFallback {
    /// The Downlevel tier keeps only forward (no compute, no storage, no texture budget).
    Downlevel,
    /// A debug view: the debug views draw forward in either pipeline, but the G-buffer's own.
    DebugView,
    /// An orthographic camera, or one whose pre-pass is not at the render size.
    Camera,
    /// Hair writes the depth before the opaque scene is drawn.
    Hair,
    /// Virtual geometry's raster writes the depth and its resolve shades into the HDR target;
    /// its G-buffer resolve is not built yet.
    VirtualGeometry,
    /// A morphing draw on the vertex path has no pipeline that draws over the pre-pass's depth.
    Morphing,
    /// Ray Reconstruction's guides split the pre-pass; its guides from the G-buffer (D5) are
    /// not built yet.
    RayReconstruction,
    /// The deferred pipelines could not be built on this device.
    Unavailable,
}

impl DeferredFallback {
    /// A short reason, for `render.stats`, the log and the Problems panel.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Downlevel => "the Downlevel tier draws forward only",
            Self::DebugView => "debug views draw forward",
            Self::Camera => "an orthographic camera, or a pre-pass not at the render size",
            Self::Hair => "hair writes the depth first",
            Self::VirtualGeometry => "virtual geometry has no G-buffer resolve yet",
            Self::Morphing => "a morphing draw on the vertex path cannot draw over the pre-pass",
            Self::RayReconstruction => {
                "Ray Reconstruction's guides from the G-buffer are not built"
            }
            Self::Unavailable => "the deferred pipelines could not be built on this device",
        }
    }
}

/// What a frame's pipeline came to: what was asked, what drew, and what the deferred pipeline
/// drew where (`render.stats`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeferredStats {
    /// Whether the frame asked for deferred.
    pub asked: bool,
    /// Whether it drew deferred.
    pub drawn: bool,
    /// Why a frame that asked drew forward.
    pub fallback: Option<DeferredFallback>,
    /// Draws into the G-buffer.
    pub gbuffer_draws: u32,
    /// Opaque draws the forward pass inside deferred made: non-deferrable materials, and the
    /// paths with no G-buffer entry point yet.
    pub forward_lit_draws: u32,
    /// Distinct opaque materials among those.
    pub forward_lit_materials: u32,
}

impl DeferredStats {
    /// The pipeline the frame drew its opaque scene with.
    pub fn pipeline(&self) -> RenderPipeline {
        match self.drawn {
            true => RenderPipeline::Deferred,
            false => RenderPipeline::Forward,
        }
    }
}

/// Why a material cannot go through the G-buffer, or `None` for one that can. A material that
/// cannot is drawn by the forward shader after the lighting, with an equal depth test, in a
/// deferred frame, and is listed in `render.stats` and the Problems panel.
///
/// What blends is never in the G-buffer and is not reported here: it is drawn after the opaque
/// scene in either pipeline.
pub fn non_deferrable_reason(desc: &MaterialDesc) -> Option<&'static str> {
    use crate::faces::SurfaceKind;
    if desc.template == crate::MaterialTemplate::Transparent {
        return None;
    }
    let ext = &desc.extensions;
    if matches!(
        desc.surface_kind,
        SurfaceKind::Tearline | SurfaceKind::EyeOcclusion
    ) {
        return Some("an eye's shell blends over the eye");
    }
    if ext.anisotropy != 0.0 {
        return Some("anisotropy needs the tangent frame the G-buffer does not keep");
    }
    if ext.transmission > 0.0 {
        return Some("transmission reads the scene behind the surface");
    }
    if ext.iridescence > 0.0 {
        return Some("iridescence's film thickness is per pixel and the G-buffer has no room");
    }
    if desc.surface_kind == SurfaceKind::Standard
        && desc.sheen_texture.is_some()
        && ext.sheen_color.iter().any(|&c| c > 0.0)
    {
        return Some("a sheen map is per pixel and the G-buffer has no room");
    }
    None
}

/// Bytes a pixel of the G-buffer takes: five `R32Uint` targets and an `Rg11b10Ufloat` one.
pub const GBUFFER_BYTES_PER_PIXEL: u64 = 24;

/// What the G-buffer takes at a render size.
pub fn gbuffer_bytes(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * GBUFFER_BYTES_PER_PIXEL
}

/// The shading models GB4's low four bits name (ADR 0069).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShadingModel {
    /// No deferred surface: the background, or a pixel drawn forward after the lighting.
    None,
    Standard,
    Toon,
    Skin,
    Eye,
    Unlit,
}

impl ShadingModel {
    pub fn from_bits(bits: u32) -> Option<Self> {
        Some(match bits & 15 {
            0 => Self::None,
            1 => Self::Standard,
            2 => Self::Toon,
            3 => Self::Skin,
            4 => Self::Eye,
            5 => Self::Unlit,
            _ => return None,
        })
    }
}

/// One G-buffer pixel, decoded on the CPU exactly as `common/gbuffer.wgsl` decodes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GBufferPixel {
    pub albedo: [f32; 3],
    pub occlusion: f32,
    pub normal: [f32; 3],
    /// The material's roughness, before specular anti-aliasing.
    pub roughness: f32,
    /// Specular anti-aliasing's kernel, which the lighting pass widens the direct light's
    /// roughness by.
    pub kernel: f32,
    pub geometry_normal: [f32; 3],
    pub p2: f32,
    pub metallic: f32,
    pub specular: f32,
    pub p0: f32,
    pub p1: f32,
    pub model: u32,
    pub flags: u32,
    pub snow: f32,
    pub slot: u32,
}

/// The dielectric F0 GB3's specular byte covers (`GB_SPECULAR_RANGE`).
pub const GBUFFER_SPECULAR_RANGE: f32 = 0.16;

fn unorm(word: u32, shift: u32, bits: u32) -> f32 {
    let mask = (1u32 << bits) - 1;
    ((word >> shift) & mask) as f32 / mask as f32
}

fn srgb_decode(encoded: f32) -> f32 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

fn octahedral_decode(x: f32, y: f32) -> [f32; 3] {
    let f = [x * 2.0 - 1.0, y * 2.0 - 1.0];
    let z = 1.0 - f[0].abs() - f[1].abs();
    let fold = (-z).max(0.0);
    let n = [
        f[0] + if f[0] >= 0.0 { -fold } else { fold },
        f[1] + if f[1] >= 0.0 { -fold } else { fold },
        z,
    ];
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
    [n[0] / length, n[1] / length, n[2] / length]
}

fn normal(word: u32, bits: u32) -> [f32; 3] {
    octahedral_decode(unorm(word, 0, bits), unorm(word, bits, bits))
}

/// The specular anti-aliasing kernel GB2 covers (`GB_KERNEL_RANGE`).
pub const GBUFFER_KERNEL_RANGE: f32 = 0.18;

impl GBufferPixel {
    /// Decodes the five words of a pixel, GB0 to GB4.
    pub fn decode(words: [u32; 5]) -> Self {
        let [w0, w1, w2, w3, w4] = words;
        Self {
            albedo: [
                srgb_decode(unorm(w0, 0, 8)),
                srgb_decode(unorm(w0, 8, 8)),
                srgb_decode(unorm(w0, 16, 8)),
            ],
            occlusion: unorm(w0, 24, 8),
            normal: normal(w1, 12),
            roughness: unorm(w1, 24, 8),
            kernel: unorm(w2, 26, 6) * GBUFFER_KERNEL_RANGE,
            geometry_normal: normal(w2 & 0xf_ffff, 10),
            p2: unorm(w2, 20, 6),
            metallic: unorm(w3, 0, 8),
            specular: unorm(w3, 8, 8) * GBUFFER_SPECULAR_RANGE,
            p0: unorm(w3, 16, 8),
            p1: unorm(w3, 24, 8),
            model: w4 & 15,
            flags: (w4 >> 4) & 15,
            snow: unorm(w4, 8, 8),
            slot: w4 >> 16,
        }
    }

    pub fn model(&self) -> Option<ShadingModel> {
        ShadingModel::from_bits(self.model)
    }
}

/// The deferred pipeline's debug views (72e): each G-buffer channel as the lighting pass reads
/// it, in place of the lit frame. Shown only in a deferred frame; `DebugView` (the forward
/// views, shader complexity and quad overdraw among them) works in either pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GBufferView {
    #[default]
    None,
    BaseColor,
    ShadingNormal,
    GeometryNormal,
    Roughness,
    Metallic,
    Specular,
    ShadingModel,
    MaterialSlot,
    Emissive,
    Occlusion,
}

impl GBufferView {
    pub const ALL: [Self; 11] = [
        Self::None,
        Self::BaseColor,
        Self::ShadingNormal,
        Self::GeometryNormal,
        Self::Roughness,
        Self::Metallic,
        Self::Specular,
        Self::ShadingModel,
        Self::MaterialSlot,
        Self::Emissive,
        Self::Occlusion,
    ];

    /// What `DeferredFrame::mode.x` says for it (deferred_lighting.wgsl's `gbuffer_view`).
    pub fn code(self) -> u32 {
        Self::ALL
            .iter()
            .position(|view| *view == self)
            .expect("every view is listed") as u32
    }

    /// Its name, as the editor's menu and MCP's `render.debug_view` give it.
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::BaseColor => "gbuffer_base_color",
            Self::ShadingNormal => "gbuffer_shading_normal",
            Self::GeometryNormal => "gbuffer_geometry_normal",
            Self::Roughness => "gbuffer_roughness",
            Self::Metallic => "gbuffer_metallic",
            Self::Specular => "gbuffer_specular",
            Self::ShadingModel => "gbuffer_shading_model",
            Self::MaterialSlot => "gbuffer_material_slot",
            Self::Emissive => "gbuffer_emissive",
            Self::Occlusion => "gbuffer_occlusion",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|view| view.name() == name)
    }

    /// The colour the lighting pass writes for a decoded pixel in this view, before the
    /// tonemapper (`gbuffer_view` in deferred_lighting.wgsl), for the views' tests.
    pub fn colour(self, pixel: &GBufferPixel, emissive: [f32; 3]) -> [f32; 3] {
        let half = |n: [f32; 3]| [n[0] * 0.5 + 0.5, n[1] * 0.5 + 0.5, n[2] * 0.5 + 0.5];
        match self {
            Self::None => [0.0; 3],
            Self::BaseColor => pixel.albedo,
            Self::ShadingNormal => half(pixel.normal),
            Self::GeometryNormal => half(pixel.geometry_normal),
            Self::Roughness => [pixel.roughness; 3],
            Self::Metallic => [pixel.metallic; 3],
            Self::Specular => [pixel.specular / GBUFFER_SPECULAR_RANGE; 3],
            Self::ShadingModel => {
                const COLOURS: [[f32; 3]; 6] = [
                    [0.1, 0.1, 0.1],
                    [0.9, 0.9, 0.9],
                    [1.0, 0.55, 0.1],
                    [1.0, 0.6, 0.65],
                    [0.2, 0.45, 1.0],
                    [0.2, 0.9, 0.3],
                ];
                COLOURS[pixel.model.min(5) as usize]
            }
            Self::MaterialSlot => {
                let hash = (pixel.slot + 1).wrapping_mul(2_654_435_761);
                [
                    ((hash >> 16) & 0xff) as f32 / 255.0,
                    ((hash >> 8) & 0xff) as f32 / 255.0,
                    (hash & 0xff) as f32 / 255.0,
                ]
            }
            Self::Emissive => emissive,
            Self::Occlusion => [pixel.occlusion; 3],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_wins_over_the_camera_and_the_camera_over_the_project() {
        use RenderPipeline::{Deferred, Forward};
        assert_eq!(PipelineChoice::default().resolve(), Forward);
        let project = PipelineChoice {
            project: Some(Deferred),
            ..Default::default()
        };
        assert_eq!(project.resolve(), Deferred);
        let camera = PipelineChoice {
            camera: Some(Forward),
            ..project
        };
        assert_eq!(camera.resolve(), Forward);
        let setting = PipelineChoice {
            setting: Some(Deferred),
            ..camera
        };
        assert_eq!(setting.resolve(), Deferred);
        // Handing the setting back (NaN) leaves the camera's choice.
        let handed_back = PipelineChoice {
            setting: None,
            ..setting
        };
        assert_eq!(handed_back.resolve(), Forward);
    }

    #[test]
    fn names_and_numbers_round_trip() {
        for pipeline in [RenderPipeline::Forward, RenderPipeline::Deferred] {
            assert_eq!(RenderPipeline::named(pipeline.name()), Some(pipeline));
            assert_eq!(
                RenderPipeline::from_index(pipeline.index() as f32),
                Some(pipeline)
            );
        }
        assert_eq!(
            RenderPipeline::named(" Deferred "),
            Some(RenderPipeline::Deferred)
        );
        assert_eq!(RenderPipeline::named("visibility"), None);
        assert_eq!(RenderPipeline::from_index(0.5), None);
        assert_eq!(RenderPipeline::from_index(f32::NAN), None);
        for view in GBufferView::ALL {
            assert_eq!(GBufferView::named(view.name()), Some(view));
        }
    }

    #[test]
    fn the_gbuffer_is_twenty_four_bytes_a_pixel() {
        assert_eq!(gbuffer_bytes(1920, 1080), 49_766_400);
        assert_eq!(gbuffer_bytes(2560, 1440), 88_473_600);
        assert_eq!(gbuffer_bytes(3840, 2160), 199_065_600);
    }

    #[test]
    fn a_pixel_decodes_as_the_shader_packs_it() {
        // Base colour mid-grey in sRGB, full occlusion; a normal straight up the octahedron's
        // middle (0.5, 0.5 is +Z); roughness 1; model Toon, flag view model, slot 7.
        let w0 = 128 | (128 << 8) | (128 << 16) | (255 << 24);
        let w1 = 2048 | (2048 << 12) | (255 << 24);
        let w2 = 512 | (512 << 10) | (63 << 26);
        let w3 = 255 | (64 << 8) | (255 << 16);
        let w4 = 2 | (1 << 4) | (7 << 16);
        let pixel = GBufferPixel::decode([w0, w1, w2, w3, w4]);
        assert!((pixel.albedo[0] - srgb_decode(128.0 / 255.0)).abs() < 1e-6);
        assert_eq!(pixel.occlusion, 1.0);
        assert!(pixel.normal[2] > 0.999, "{:?}", pixel.normal);
        assert_eq!(pixel.roughness, 1.0);
        assert!(
            pixel.geometry_normal[2] > 0.999,
            "{:?}",
            pixel.geometry_normal
        );
        assert!((pixel.kernel - GBUFFER_KERNEL_RANGE).abs() < 1e-6);
        assert_eq!(pixel.metallic, 1.0);
        assert!((pixel.specular - 64.0 / 255.0 * GBUFFER_SPECULAR_RANGE).abs() < 1e-6);
        assert_eq!(pixel.model(), Some(ShadingModel::Toon));
        assert_eq!(pixel.flags, 1);
        assert_eq!(pixel.slot, 7);
    }

    #[test]
    fn what_cannot_go_through_the_gbuffer_says_why() {
        let plain = MaterialDesc::default();
        assert_eq!(non_deferrable_reason(&plain), None);
        let mut brushed = MaterialDesc::default();
        brushed.extensions.anisotropy = 0.6;
        assert!(
            non_deferrable_reason(&brushed)
                .unwrap()
                .contains("anisotropy")
        );
        let mut glass = MaterialDesc::default();
        glass.extensions.transmission = 1.0;
        assert!(
            non_deferrable_reason(&glass)
                .unwrap()
                .contains("transmission")
        );
        let mut blended = glass;
        blended.template = crate::MaterialTemplate::Transparent;
        assert_eq!(non_deferrable_reason(&blended), None);
    }
}
