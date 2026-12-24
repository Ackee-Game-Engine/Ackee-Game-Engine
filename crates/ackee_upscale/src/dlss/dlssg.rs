//! DLSS Frame Generation (Phase 22, milestone 22g): NVIDIA's generated frame between two
//! rendered ones, NGX's "DLSSG" feature in `nvngx_dlssg.dll`, behind the crate's
//! [`FrameGenerator`] so the engine can switch between it and
//! [`crate::frame_generation::Fsr3FrameGeneration`] without changing what it hands over.
//!
//! [`DlssFrameGeneration`] takes the same [`InterpolationInputs`] as the FSR 3 generator, with
//! the same meaning, and writes one generated frame -- the frame halfway between the previous
//! call's `current` and this one's -- into `inputs.output`. Exactly one frame is generated a
//! call; NVIDIA's multi-frame generation (RTX 50 series) is not exposed. It needs shim
//! interface 3 (an older `ackee_ngx.dll` still serves Super Resolution and Ray Reconstruction),
//! `nvngx_dlssg.dll` beside the shim, an RTX 40 series GPU or later, Windows 10 20H1 or later
//! and hardware-accelerated GPU scheduling (HAGS); [`DlssFrameGeneration::new`] says which is
//! missing. Its NGX context is its own, made as [`super::Dlss`]'s is, so `nvngx_dlss.dll` must
//! be beside the shim too. On Vulkan the instance and device come from
//! [`super::create_vulkan_instance`] and [`super::request_vulkan_device`], whose extension lists
//! include Frame Generation's.
//!
//! # Presenting
//!
//! NGX's Frame Generation only generates: it does not present, pace or hold frames, and it
//! needs no Reflex markers or present-time callback (those belong to Streamline, which Ackee
//! does not use). The engine presents the generated frame and then the real one, as it does
//! for the FSR 3 generator. NVIDIA recommends Reflex to win back the latency that holding the
//! real frame adds; that is the engine's choice and is not needed for Frame Generation to run.
//!
//! # How the inputs reach NGX
//!
//! - **Colour**: `current` is the HUD-less frame. It is copied into an internal backbuffer --
//!   `Rgba8Unorm` for the 8-bit formats (re-encoded to sRGB when `current` is an sRGB format,
//!   so NGX sees the display-ready values it asks for), `Rgba16Float` for `Rgb10a2Unorm` and
//!   `Rgba16Float` -- which is what NGX interpolates. NGX is given no UI: the frame it sees has
//!   none.
//! - **UI**: exactly as the FSR 3 generator documents it -- premultiplied, at the output size,
//!   composited over the generated frame as `(1 - a) * colour + ui.rgb` and never interpolated.
//!   A small pass does that composite into `inputs.output` after NGX has written its frame into
//!   an internal texture, in the value space the shaders read `current` in. NGX's own UI inputs
//!   (a HUD-less copy and a UI texture, meant for engines that cannot keep their UI out of the
//!   backbuffer) are therefore not needed, and the UI is exact rather than recomposited.
//! - **Output**: `Rgba8Unorm` and `Rgba16Float` outputs created with `STORAGE_BINDING` are
//!   written by a compute pass; any other format among `current`'s needs `RENDER_ATTACHMENT` and
//!   is written by a draw, as for the FSR 3 generator.
//! - **Depth and motion** are the crate's, at the render size inside textures that may be larger
//!   (the valid rectangle goes to NGX as a subrect). Motion becomes NGX's render pixels pointing
//!   to the previous frame, +y down, with the scale Super Resolution uses; depth is not
//!   inverted; the jitter goes over as for Super Resolution.
//! - **HDR**: [`TransferFunction::Pq`] sets NGX's HDR flag; NVIDIA supports HDR10 (PQ) in
//!   `Rgb10a2Unorm` and says scRGB and scene-linear colour are not supported, so a
//!   [`TransferFunction::ScRgb`] above 80 nits is passed as HDR and may interpolate worse.
//! - **Camera**: NGX asks for the camera's matrices, which [`InterpolationInputs`] does not
//!   carry. [`DlssFrameGeneration::set_camera`] hands them over for the next frame
//!   ([`FrameGenerationCamera`]); without them the camera is taken to be still, with the
//!   projection rebuilt from `near`, `far`, `vertical_fov` and the output's aspect ratio, and
//!   the motion vectors alone describe the motion (the engine's motion includes the camera's).
//! - **Reset**: `inputs.reset` (and a recreated feature) resets NGX, whose generated frame is
//!   then a copy of the current one, as with the FSR 3 generator.
//!
//! # Submissions
//!
//! Submissions follow [`super::Dlss`]'s (the module documentation of [`crate::dlss`]): the copy
//! into the backbuffer and a pass that puts every texture in the state NGX reads it in go into
//! the frame's encoder; NGX's work is recorded into an encoder of its own and spliced in after
//! them ([`FrameGenerator::record_into`], 28e); and the frame carries on in a fresh encoder
//! holding a keep-alive pass and the UI composite. `record`, which has only the caller's
//! encoder, submits it and then NGX's work, as does the older path
//! ([`FrameGenerator::submits`]). The caller must not hold the encoder's passes open across the
//! call.

use crate::UpscaleError;
use crate::frame_generation::{FrameGenerator, InterpolationInputs, TransferFunction};

/// The camera this frame and last frame, which NGX uses to tell the camera's motion from
/// objects'. Handed over with [`DlssFrameGeneration::set_camera`] before each frame's `record`.
///
/// Every matrix is a column-major array of a matrix that multiplies column vectors (`M * v`), as
/// `glam::Mat4::to_cols_array` returns it. The projections are **without** the jitter and map
/// to wgpu's clip space (y up, depth 0 at the near plane and 1 at the far plane, matching the
/// crate's depth), and view space looks down whichever z axis the projection's `w` row says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameGenerationCamera {
    /// World space to view space, this frame.
    pub world_to_view: [f32; 16],
    /// View space to clip space, this frame, unjittered.
    pub view_to_clip: [f32; 16],
    /// World space to view space, the previous frame.
    pub previous_world_to_view: [f32; 16],
    /// View space to clip space, the previous frame, unjittered.
    pub previous_view_to_clip: [f32; 16],
}

/// NGX's camera constants for one frame, in NGX's memory layout (the column-major arrays of
/// [`FrameGenerationCamera`] unchanged).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only evaluated where DLSS can run")
)]
pub(super) struct CameraConstants {
    pub clip_to_prev_clip: [f32; 16],
    pub prev_clip_to_clip: [f32; 16],
    pub view_to_clip: [f32; 16],
    pub clip_to_view: [f32; 16],
    pub position: [f32; 3],
    pub up: [f32; 3],
    pub right: [f32; 3],
    pub forward: [f32; 3],
}

type Matrix = [f64; 16];

fn widen(matrix: &[f32; 16]) -> Matrix {
    matrix.map(f64::from)
}

fn narrow(matrix: &Matrix) -> [f32; 16] {
    matrix.map(|value| value as f32)
}

/// `a * b` for column-major matrices.
fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    std::array::from_fn(|index| {
        let (column, row) = (index / 4, index % 4);
        (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum()
    })
}

/// The inverse of a column-major matrix, or `None` when it has none.
fn invert(m: &Matrix) -> Option<Matrix> {
    // Cofactor expansion (the layout does not matter to it: the inverse of the transpose is
    // the transpose of the inverse).
    let mut inverse = [0.0; 16];
    inverse[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
        + m[9] * m[7] * m[14]
        + m[13] * m[6] * m[11]
        - m[13] * m[7] * m[10];
    inverse[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
        - m[8] * m[7] * m[14]
        - m[12] * m[6] * m[11]
        + m[12] * m[7] * m[10];
    inverse[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
        + m[8] * m[7] * m[13]
        + m[12] * m[5] * m[11]
        - m[12] * m[7] * m[9];
    inverse[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
        - m[8] * m[6] * m[13]
        - m[12] * m[5] * m[10]
        + m[12] * m[6] * m[9];
    inverse[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
        - m[9] * m[3] * m[14]
        - m[13] * m[2] * m[11]
        + m[13] * m[3] * m[10];
    inverse[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
        + m[8] * m[3] * m[14]
        + m[12] * m[2] * m[11]
        - m[12] * m[3] * m[10];
    inverse[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
        - m[8] * m[3] * m[13]
        - m[12] * m[1] * m[11]
        + m[12] * m[3] * m[9];
    inverse[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
        + m[8] * m[2] * m[13]
        + m[12] * m[1] * m[10]
        - m[12] * m[2] * m[9];
    inverse[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
        + m[5] * m[3] * m[14]
        + m[13] * m[2] * m[7]
        - m[13] * m[3] * m[6];
    inverse[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
        - m[4] * m[3] * m[14]
        - m[12] * m[2] * m[7]
        + m[12] * m[3] * m[6];
    inverse[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
        + m[4] * m[3] * m[13]
        + m[12] * m[1] * m[7]
        - m[12] * m[3] * m[5];
    inverse[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
        - m[4] * m[2] * m[13]
        - m[12] * m[1] * m[6]
        + m[12] * m[2] * m[5];
    inverse[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
        - m[5] * m[3] * m[10]
        - m[9] * m[2] * m[7]
        + m[9] * m[3] * m[6];
    inverse[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
        + m[4] * m[3] * m[10]
        + m[8] * m[2] * m[7]
        - m[8] * m[3] * m[6];
    inverse[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
        - m[4] * m[3] * m[9]
        - m[8] * m[1] * m[7]
        + m[8] * m[3] * m[5];
    inverse[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
        + m[4] * m[2] * m[9]
        + m[8] * m[1] * m[6]
        - m[8] * m[2] * m[5];
    let determinant =
        m[0] * inverse[0] + m[1] * inverse[4] + m[2] * inverse[8] + m[3] * inverse[12];
    if !determinant.is_finite() || determinant.abs() < 1e-30 {
        return None;
    }
    Some(inverse.map(|value| value / determinant))
}

/// The inverse of a column-major matrix, or `None` when it has none.
#[cfg(windows)]
pub(super) fn inverse(matrix: &[f32; 16]) -> Option<[f32; 16]> {
    invert(&widen(matrix)).map(|inverse| narrow(&inverse))
}

const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// A right-handed perspective projection to wgpu's clip space (depth 0 near, 1 far), as
/// `glam::Mat4::perspective_rh` builds it: the projection the crate's depth convention implies.
fn perspective(vertical_fov: f64, aspect: f64, near: f64, far: f64) -> Matrix {
    let focal = 1.0 / (vertical_fov * 0.5).tan();
    let range = far / (near - far);
    [
        focal / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        focal,
        0.0,
        0.0,
        0.0,
        0.0,
        range,
        -1.0,
        0.0,
        0.0,
        range * near,
        0.0,
    ]
}

/// Column `index`'s first three values, normalised.
fn axis(matrix: &Matrix, index: usize, sign: f64) -> [f32; 3] {
    let v = [
        matrix[index * 4],
        matrix[index * 4 + 1],
        matrix[index * 4 + 2],
    ];
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let scale = if length > 0.0 { sign / length } else { 0.0 };
    v.map(|value| (value * scale) as f32)
}

/// NGX's camera constants from the engine's camera, or -- without one -- from a still camera
/// with a perspective built from the frame's near plane, far plane, field of view and aspect.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only evaluated where DLSS can run")
)]
pub(super) fn camera_constants(
    camera: Option<&FrameGenerationCamera>,
    near: f32,
    far: f32,
    vertical_fov: f32,
    aspect: f32,
) -> Result<CameraConstants, UpscaleError> {
    let (world_to_view, view_to_clip, previous_world_to_view, previous_view_to_clip) = match camera
    {
        Some(camera) => (
            widen(&camera.world_to_view),
            widen(&camera.view_to_clip),
            widen(&camera.previous_world_to_view),
            widen(&camera.previous_view_to_clip),
        ),
        None => {
            let projection = perspective(
                f64::from(vertical_fov),
                f64::from(aspect),
                f64::from(near),
                f64::from(far),
            );
            (IDENTITY, projection, IDENTITY, projection)
        }
    };
    let singular = |what: &str| {
        UpscaleError::Failed(format!(
            "DLSS Frame Generation was given a camera whose {what} has no inverse"
        ))
    };
    let view_to_world = invert(&world_to_view).ok_or_else(|| singular("world-to-view matrix"))?;
    let clip_to_view = invert(&view_to_clip).ok_or_else(|| singular("projection"))?;
    // Clip space this frame -> view -> world -> the previous frame's view -> its clip space.
    let clip_to_world = multiply(&view_to_world, &clip_to_view);
    let clip_to_prev_clip = multiply(
        &multiply(&previous_view_to_clip, &previous_world_to_view),
        &clip_to_world,
    );
    let prev_clip_to_clip =
        invert(&clip_to_prev_clip).ok_or_else(|| singular("previous frame's view-projection"))?;
    // The view looks down -z when the projection's w is -z (a right-handed projection), and
    // down +z otherwise.
    let forward_sign = if view_to_clip[2 * 4 + 3] < 0.0 {
        -1.0
    } else {
        1.0
    };
    Ok(CameraConstants {
        clip_to_prev_clip: narrow(&clip_to_prev_clip),
        prev_clip_to_clip: narrow(&prev_clip_to_clip),
        view_to_clip: narrow(&view_to_clip),
        clip_to_view: narrow(&clip_to_view),
        position: [view_to_world[12], view_to_world[13], view_to_world[14]].map(|v| v as f32),
        right: axis(&view_to_world, 0, 1.0),
        up: axis(&view_to_world, 1, 1.0),
        forward: axis(&view_to_world, 2, forward_sign),
    })
}

/// Whether NGX should be told the colour is HDR: HDR10 (PQ), or scRGB brighter than SDR white.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only evaluated where DLSS can run")
)]
pub(super) fn is_hdr(transfer_function: TransferFunction) -> bool {
    match transfer_function {
        TransferFunction::Srgb => false,
        TransferFunction::Pq { .. } => true,
        TransferFunction::ScRgb { max_luminance, .. } => max_luminance > 80.0,
    }
}

/// The formats `current` may take: the FSR 3 generator's.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only checked where DLSS can run")
)]
pub(super) const CURRENT_FORMATS: [wgpu::TextureFormat; 6] = [
    wgpu::TextureFormat::Rgba8Unorm,
    wgpu::TextureFormat::Rgba8UnormSrgb,
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Bgra8UnormSrgb,
    wgpu::TextureFormat::Rgb10a2Unorm,
    wgpu::TextureFormat::Rgba16Float,
];

/// The format NGX's backbuffer and generated frame are kept in for a `current` format: 8 bits
/// for the 8-bit formats, half floats otherwise.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only chosen where DLSS can run")
)]
pub(super) fn working_format(current: wgpu::TextureFormat) -> wgpu::TextureFormat {
    match current {
        wgpu::TextureFormat::Rgba8Unorm
        | wgpu::TextureFormat::Rgba8UnormSrgb
        | wgpu::TextureFormat::Bgra8Unorm
        | wgpu::TextureFormat::Bgra8UnormSrgb => wgpu::TextureFormat::Rgba8Unorm,
        _ => wgpu::TextureFormat::Rgba16Float,
    }
}

/// The copy of `current` into NGX's backbuffer. `{FORMAT}` is the backbuffer's storage format
/// and `{ENCODE}` whether to encode the linear values an sRGB format reads as into sRGB.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only compiled where DLSS can run")
)]
pub(super) const IMPORT_WGSL: &str = r#"
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var destination: texture_storage_2d<{FORMAT}, write>;

const ENCODE_SRGB: bool = {ENCODE};

fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
    let v = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(v, vec3<f32>(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3<f32>(0.0031308));
}

@compute @workgroup_size(8, 8)
fn cs_import(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(destination);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    var colour = textureLoad(source, texel, 0);
    if ENCODE_SRGB {
        colour = vec4<f32>(encode_srgb(colour.rgb), colour.a);
    }
    textureStore(destination, texel, colour);
}
"#;

/// The UI composite over NGX's generated frame, shared by the compute and the draw that write
/// the output. `{DECODE}` is whether the generated frame holds sRGB-encoded values that the
/// shaders would read as linear from `current`'s sRGB format, and `{UI}` whether there is a UI.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only compiled where DLSS can run")
)]
pub(super) const COMPOSITE_WGSL: &str = r#"
@group(0) @binding(0) var generated: texture_2d<f32>;
@group(0) @binding(1) var ui: texture_2d<f32>;

const DECODE_SRGB: bool = {DECODE};
const HAS_UI: bool = {UI};

fn decode_srgb(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// The generated frame in the space the shaders read `current` in, with the premultiplied UI
// over it: (1 - a) * colour + ui.rgb.
fn composite(texel: vec2<i32>) -> vec4<f32> {
    var colour = textureLoad(generated, texel, 0);
    if DECODE_SRGB {
        colour = vec4<f32>(decode_srgb(colour.rgb), colour.a);
    }
    if HAS_UI {
        let over = textureLoad(ui, texel, 0);
        colour = vec4<f32>((1.0 - over.a) * colour.rgb + over.rgb, colour.a);
    }
    return colour;
}
"#;

/// The composite written by a compute pass into a storage output (`{FORMAT}`).
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only compiled where DLSS can run")
)]
pub(super) const EXPORT_COMPUTE_WGSL: &str = r#"
@group(0) @binding(2) var output: texture_storage_2d<{FORMAT}, write>;

@compute @workgroup_size(8, 8)
fn cs_export(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(generated);
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    textureStore(output, texel, composite(texel));
}
"#;

/// The composite drawn into a render-attachment output.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only compiled where DLSS can run")
)]
pub(super) const EXPORT_DRAW_WGSL: &str = r#"
@vertex
fn vs_export(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_export(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return composite(vec2<i32>(position.xy));
}
"#;

/// A WGSL storage format name.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "only compiled where DLSS can run")
)]
pub(super) fn storage_format_name(format: wgpu::TextureFormat) -> &'static str {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => "rgba8unorm",
        _ => "rgba16float",
    }
}

/// DLSS Frame Generation as a [`FrameGenerator`]. See the module documentation.
pub struct DlssFrameGeneration {
    #[cfg(windows)]
    inner: super::dlssg_native::FgInner,
    #[cfg(not(windows))]
    inner: std::convert::Infallible,
}

impl std::fmt::Debug for DlssFrameGeneration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DlssFrameGeneration")
            .finish_non_exhaustive()
    }
}

impl DlssFrameGeneration {
    /// Whether Frame Generation could run on an adapter, answered without a device: what
    /// [`super::probe`] checks, and a shim that speaks interface 3. Whether the GPU, the
    /// driver, the OS, hardware-accelerated GPU scheduling and `nvngx_dlssg.dll` allow it is
    /// only known once [`DlssFrameGeneration::new`] initialises NGX on a device.
    pub fn available(adapter_info: &wgpu::AdapterInfo) -> Result<(), UpscaleError> {
        super::probe(adapter_info)?;
        #[cfg(windows)]
        {
            super::shim::load(&super::shim::search_directories())?
                .fg()
                .map(|_| ())
        }
        #[cfg(not(windows))]
        {
            Err(super::not_windows())
        }
    }

    /// Initialises NGX on `device` and checks Frame Generation can run there, loading the shim
    /// from the usual places.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            Self::new_with_shim_from(device, queue, &super::shim::search_directories())
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue);
            Err(super::not_windows())
        }
    }

    /// [`DlssFrameGeneration::new`], loading the shim from `directory` only.
    pub fn new_with_shim_dir(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        directory: &std::path::Path,
    ) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            Self::new_with_shim_from(device, queue, &[directory.to_path_buf()])
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, directory);
            Err(super::not_windows())
        }
    }

    #[cfg(windows)]
    fn new_with_shim_from(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        directories: &[std::path::PathBuf],
    ) -> Result<Self, UpscaleError> {
        let shim = super::shim::load(directories)?;
        Ok(Self {
            inner: super::dlssg_native::FgInner::new(shim, device, queue)?,
        })
    }

    /// The backend NGX runs on: [`wgpu::Backend::Dx12`] or [`wgpu::Backend::Vulkan`].
    pub fn backend(&self) -> wgpu::Backend {
        #[cfg(windows)]
        {
            self.inner.backend()
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// Hands over the camera for the next [`FrameGenerator::record`] only; without it that
    /// frame's camera is taken to be still (see the module documentation). Call it every frame
    /// before `record` when the engine has the camera.
    pub fn set_camera(&mut self, camera: Option<FrameGenerationCamera>) {
        #[cfg(windows)]
        {
            self.inner.camera = camera;
        }
        #[cfg(not(windows))]
        {
            let _ = camera;
            match self.inner {}
        }
    }

    /// Tells NGX whether the frames are not game frames -- a menu over a paused game, a video
    /// -- until it is told otherwise. NVIDIA asks for Frame Generation to be turned off in
    /// those cases; this is for the frames in between.
    pub fn set_not_rendering_game_frames(&mut self, not_game_frames: bool) {
        #[cfg(windows)]
        {
            self.inner.not_rendering_game_frames = not_game_frames;
        }
        #[cfg(not(windows))]
        {
            let _ = not_game_frames;
            match self.inner {}
        }
    }

    /// Releases the NGX feature and the internal textures; the next frame creates them again
    /// with a reset.
    pub fn release(&mut self) {
        #[cfg(windows)]
        {
            self.inner.release();
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }
}

impl FrameGenerator for DlssFrameGeneration {
    fn name(&self) -> &'static str {
        "dlss frame generation"
    }

    /// Records one generated frame, following [`super::Dlss`]'s encoder contract: `encoder` is
    /// submitted and replaced by a fresh one (see the module documentation);
    /// [`FrameGenerator::record_into`] submits nothing.
    fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            let mut frame = crate::SubmittingEncoder {
                device,
                queue,
                encoder,
            };
            self.inner.record(device, queue, &mut frame, inputs)
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, encoder, inputs);
            match self.inner {}
        }
    }

    fn record_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn crate::FrameCommands,
        inputs: &InterpolationInputs<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            self.inner.record(device, queue, frame, inputs)
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, frame, inputs);
            match self.inner {}
        }
    }

    fn submits(&self) -> bool {
        #[cfg(windows)]
        {
            !self.inner.splices()
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f32], b: &[f32], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
    }

    fn translation(x: f64, y: f64, z: f64) -> Matrix {
        let mut m = IDENTITY;
        m[12] = x;
        m[13] = y;
        m[14] = z;
        m
    }

    #[test]
    fn a_still_camera_maps_clip_space_to_itself() {
        let constants = camera_constants(None, 0.1, 100.0, 1.0, 16.0 / 9.0).expect("constants");
        assert!(close(
            &constants.clip_to_prev_clip,
            &narrow(&IDENTITY),
            1e-5
        ));
        assert!(close(
            &constants.prev_clip_to_clip,
            &narrow(&IDENTITY),
            1e-5
        ));
        assert_eq!(constants.forward, [0.0, 0.0, -1.0]);
        assert_eq!(constants.up, [0.0, 1.0, 0.0]);
        assert_eq!(constants.right, [1.0, 0.0, 0.0]);
        // The projection and its inverse multiply to the identity.
        let product = multiply(
            &widen(&constants.view_to_clip),
            &widen(&constants.clip_to_view),
        );
        assert!(close(&narrow(&product), &narrow(&IDENTITY), 1e-5));
    }

    #[test]
    fn the_projection_matches_the_crates_depth() {
        // Device depth at a view distance d is far / (far - near) * (1 - near / d).
        let (near, far) = (0.1, 100.0);
        let p = perspective(1.0, 1.5, near, far);
        for d in [0.1, 1.0, 5.0, 50.0, 100.0] {
            let clip_z = p[10] * -d + p[14];
            let clip_w = p[11] * -d;
            let expected = far / (far - near) * (1.0 - near / d);
            assert!(((clip_z / clip_w) - expected).abs() < 1e-9, "depth at {d}");
        }
    }

    #[test]
    fn a_moving_camera_maps_a_point_to_where_it_was() {
        // The camera steps 0.5 to the right: a world point straight ahead of it now was a
        // little to the right of the old view's centre.
        let projection = perspective(1.0, 1.0, 0.1, 100.0);
        let camera = FrameGenerationCamera {
            world_to_view: narrow(&translation(-0.5, 0.0, 0.0)),
            view_to_clip: narrow(&projection),
            previous_world_to_view: narrow(&IDENTITY),
            previous_view_to_clip: narrow(&projection),
        };
        let constants = camera_constants(Some(&camera), 0.1, 100.0, 1.0, 1.0).expect("constants");
        assert!(close(&constants.position, &[0.5, 0.0, 0.0], 1e-6));
        // The point (0.5, 0, -5) in world space: at the centre now.
        let clip_now = multiply(
            &projection,
            &multiply(&translation(-0.5, 0.0, 0.0), &translation(0.5, 0.0, -5.0)),
        );
        let point_now = [clip_now[12], clip_now[13], clip_now[14], clip_now[15]];
        let m = widen(&constants.clip_to_prev_clip);
        let before: Vec<f64> = (0..4)
            .map(|row| (0..4).map(|k| m[k * 4 + row] * point_now[k]).sum())
            .collect();
        let ndc_before = before[0] / before[3];
        let focal = 1.0 / 0.5f64.tan();
        assert!((point_now[0] / point_now[3]).abs() < 1e-9);
        assert!(
            (ndc_before - focal * 0.5 / 5.0).abs() < 1e-5,
            "{ndc_before}"
        );
    }

    #[test]
    fn a_singular_camera_is_refused() {
        let camera = FrameGenerationCamera {
            world_to_view: [0.0; 16],
            view_to_clip: narrow(&IDENTITY),
            previous_world_to_view: narrow(&IDENTITY),
            previous_view_to_clip: narrow(&IDENTITY),
        };
        assert!(matches!(
            camera_constants(Some(&camera), 0.1, 100.0, 1.0, 1.0),
            Err(UpscaleError::Failed(_))
        ));
    }

    #[test]
    fn the_shaders_validate() {
        let validate = |source: &str| {
            let module = naga::front::wgsl::parse_str(source)
                .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        };
        for format in ["rgba8unorm", "rgba16float"] {
            for flag in ["true", "false"] {
                validate(
                    &IMPORT_WGSL
                        .replace("{FORMAT}", format)
                        .replace("{ENCODE}", flag),
                );
                let composite = COMPOSITE_WGSL
                    .replace("{DECODE}", flag)
                    .replace("{UI}", flag);
                validate(&format!(
                    "{composite}{}",
                    EXPORT_COMPUTE_WGSL.replace("{FORMAT}", format)
                ));
                validate(&format!("{composite}{EXPORT_DRAW_WGSL}"));
            }
        }
    }

    #[test]
    fn hdr_follows_the_transfer_function() {
        assert!(!is_hdr(TransferFunction::Srgb));
        assert!(!is_hdr(TransferFunction::LINEAR));
        assert!(is_hdr(TransferFunction::Pq {
            max_luminance: 1000.0
        }));
        assert!(is_hdr(TransferFunction::ScRgb {
            min_luminance: 0.0,
            max_luminance: 400.0
        }));
    }
}
