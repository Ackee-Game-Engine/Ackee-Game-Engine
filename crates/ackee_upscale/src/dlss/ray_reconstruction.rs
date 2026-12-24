//! DLSS Ray Reconstruction (Phase 22, milestone 22f): NVIDIA's one-pass denoiser and upscaler
//! for ray-traced lighting, NGX's "DLSSD" feature in `nvngx_dlssd.dll`.
//!
//! Where Super Resolution takes a clean frame and upscales it, Ray Reconstruction takes the
//! *noisy* frame -- ray-traced reflections straight from the tracer, without Phase 16's
//! denoiser -- and denoises and upscales it together, guided by the surface's albedos, normal
//! and roughness. It is a separate feature from [`super::Dlss`] with its own NGX context, and
//! it needs `ackee_ngx.dll` interface 2 and `nvngx_dlssd.dll` beside it. Everything else --
//! the shim's search path, the backends, the Vulkan instance and device helpers, the
//! encoder-swap contract of `record` -- is as for [`super::Dlss`], and so are the conventions
//! for colour, depth, motion and jitter in [`UpscaleInputs`].
//!
//! # What the renderer writes
//!
//! Every guide is at the render size, on the same texel grid as the colour and depth (only the
//! top-left `render_size` rectangle is read), created with `TEXTURE_BINDING`, and cleared where
//! nothing was drawn to the value given for the sky. Formats are linear: NGX does not accept
//! sRGB guides.
//!
//! | Guide | Format | Contents | Sky |
//! |---|---|---|---|
//! | [`UpscaleInputs::colour`] | `Rgba16Float` | The *noisy* lit colour, reflections included and **not denoised** | the sky |
//! | [`RayReconstructionGuides::diffuse_albedo`] | `Rgba8Unorm` (or `Rgba16Float`) | `base_colour * (1 - metallic)`, linear; alpha unused | `(0.5, 0.5, 0.5)` |
//! | [`RayReconstructionGuides::specular_albedo`] | `Rgba8Unorm` (or `Rgba16Float`) | The view-dependent specular reflectance, [`SPECULAR_ALBEDO_WGSL`]'s `rr_specular_albedo(f0, roughness, n_dot_v)` with `f0 = mix(vec3(0.04), base_colour, metallic)`; alpha unused | `(0, 0, 0)` |
//! | [`NormalRoughness::Octahedral`] | `Rgba8Unorm` | The pre-pass's target as it is today: rg the octahedral **world-space** shading normal (`common/octahedral.wgsl`), b the perceptual roughness | anything (depth 1 marks the sky) |
//! | or [`NormalRoughness::WorldSpace`] | `Rgba16Float` | xyz the unit **world-space** shading normal, w the perceptual roughness | `(0, 0, 0, 0)` |
//! | [`RayReconstructionGuides::specular_hit_distance`] (optional) | `R16Float` or `R32Float` | The world-space distance in metres from the shaded point to where its reflection ray hit, for the same ray whose radiance is in the colour | [`SKY_HIT_DISTANCE`] (and on a miss) |
//! | [`RayReconstructionGuides::specular_motion`] (optional) | `Rg16Float` or `Rg32Float` | Motion of the *reflected* geometry, in [`UpscaleInputs::motion`]'s convention and scale (NGX scales it as it scales the motion) | zero |
//!
//! "Perceptual roughness" is the material's roughness parameter (glTF's `roughnessFactor`
//! times its texture), not `alpha = roughness²`. The normal is the shading normal after normal
//! mapping, in world space, because Ray Reconstruction works out the reflections' motion from
//! the hit distance, the world-space normal and the camera's matrices when it is not given
//! [`RayReconstructionGuides::specular_motion`]; the hit distance therefore needs
//! [`RayReconstructionGuides::matrices`], and without either Ray Reconstruction treats
//! reflections as moving with the surface.
//!
//! [`NormalRoughness::Octahedral`] exists so the renderer can hand over its pre-pass target
//! unchanged: [`DlssRayReconstruction::record`] decodes it into an internal `Rgba16Float`
//! world-normal-and-roughness texture with one compute pass (a texel per thread, depth deciding
//! the sky), which is the layout NGX reads with its roughness-packed mode. Eight bits of
//! octahedral normal is about a third of a degree; NVIDIA recommends testing a low-precision
//! normal against a 16-bit one, which [`NormalRoughness::WorldSpace`] allows.
//!
//! Ray Reconstruction has no exposure input, sharpening or dynamic resolution: the feature is
//! created at the render size it is first given (NGX's optimal size for the mode, from
//! [`DlssRayReconstruction::optimal_render_size`]) and recreated when that changes;
//! [`UpscaleInputs::exposure`] and [`UpscaleInputs::sharpness`] are ignored, and so are the
//! reactive and transparency masks. NVIDIA also asks for many jitter phases (at least 32) and
//! for noise that is independent from pixel to pixel and frame to frame (white noise or a
//! hash with few correlations; no checkerboarding, no screen-space dither shared across the
//! screen).

use crate::{Quality, UpscaleError, UpscaleInputs};

/// The specular hit distance of a pixel whose reflection ray missed, or of the sky:
/// `f16::MAX`, as NVIDIA's guide asks.
pub const SKY_HIT_DISTANCE: f32 = 65504.0;

/// The diffuse albedo NVIDIA suggests for the sky.
pub const SKY_DIFFUSE_ALBEDO: [f32; 3] = [0.5, 0.5, 0.5];

/// WGSL for the specular albedo guide: `rr_specular_albedo(f0, roughness, n_dot_v)` returns
/// the average specular reflectance of a surface seen at `n_dot_v`, from its Fresnel
/// reflectance at normal incidence `f0` and its perceptual `roughness`. It is the fit in the
/// Ray Reconstruction integration guide's appendix (`EnvBRDFApprox2`, from Ray Tracing Gems
/// chapter 32) with `alpha = roughness²`; HLSL's `float2x2(a, b, c, d)` is row-major, so each
/// matrix is written out as the dot products it stands for.
pub const SPECULAR_ALBEDO_WGSL: &str = r#"
fn rr_specular_albedo(f0: vec3<f32>, roughness: f32, n_dot_v_in: f32) -> vec3<f32> {
    let n_dot_v = abs(n_dot_v_in);
    let alpha = roughness * roughness;
    let x = vec4<f32>(1.0, n_dot_v, n_dot_v * n_dot_v, n_dot_v * n_dot_v * n_dot_v);
    let y = vec4<f32>(1.0, alpha, alpha * alpha, alpha * alpha * alpha);
    // M1 * X.xy, M2 * X.xyw, M3 * X.xy and M4 * X.xzw with the matrices' rows.
    let m1 = vec2<f32>(0.99044 * x.x - 1.28514 * x.y, 1.29678 * x.x - 0.755907 * x.y);
    let m2 = vec3<f32>(
        1.0 * x.x + 2.92338 * x.y + 59.4188 * x.w,
        20.3225 * x.x - 27.0302 * x.y + 222.592 * x.w,
        121.563 * x.x + 626.13 * x.y + 316.627 * x.w,
    );
    let m3 = vec2<f32>(0.0365463 * x.x + 3.32707 * x.y, 9.0632 * x.x - 9.04756 * x.y);
    let m4 = vec3<f32>(
        1.0 * x.x + 3.59685 * x.z - 1.36772 * x.w,
        9.04401 * x.x - 16.3174 * x.z + 9.22949 * x.w,
        5.56589 * x.x + 19.7886 * x.z - 20.2123 * x.w,
    );
    var bias = dot(m1, y.xy) / dot(m2, y.xyw);
    let scale = dot(m3, y.xy) / dot(m4, y.xyw);
    // The guide's allowance for a specular reflectance of zero.
    bias *= clamp(f0.g * 50.0, 0.0, 1.0);
    return f0 * max(0.0, scale) + vec3<f32>(max(0.0, bias));
}
"#;

/// Decodes [`NormalRoughness::Octahedral`] into NGX's layout. `octahedral_decode` mirrors
/// `crates/ackee_render/src/shaders/common/octahedral.wgsl`, which this crate cannot include;
/// a unit test checks the two functions are the same token for token.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "the decode pass only runs where DLSS can")
)]
pub(super) const DECODE_NORMALS_WGSL: &str = r#"
@group(0) @binding(0) var packed: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_2d<f32>;
@group(0) @binding(2) var decoded: texture_storage_2d<rgba16float, write>;

fn octahedral_decode(encoded: vec2<f32>) -> vec3<f32> {
    let f = encoded * 2.0 - vec2<f32>(1.0);
    var n = vec3<f32>(f, 1.0 - abs(f.x) - abs(f.y));
    let fold = max(-n.z, 0.0);
    n = vec3<f32>(n.xy + select(vec2<f32>(fold), vec2<f32>(-fold), n.xy >= vec2<f32>(0.0)), n.z);
    return normalize(n);
}

@compute @workgroup_size(8, 8)
fn cs_decode(@builtin(global_invocation_id) id: vec3<u32>) {
    // The decoded texture is the packed one's size; depth may be a different pool size.
    let size = min(textureDimensions(decoded), textureDimensions(depth));
    if id.x >= size.x || id.y >= size.y {
        return;
    }
    let texel = vec2<i32>(id.xy);
    // Where nothing was drawn depth is 1, and NGX wants a zero normal and roughness.
    if textureLoad(depth, texel, 0).r >= 1.0 {
        textureStore(decoded, texel, vec4<f32>(0.0));
        return;
    }
    let encoded = textureLoad(packed, texel, 0);
    textureStore(decoded, texel, vec4<f32>(octahedral_decode(encoded.rg), encoded.b));
}
"#;

/// The normal-and-roughness guide, in one of two layouts. See the module documentation.
#[derive(Clone, Copy, Debug)]
pub enum NormalRoughness<'a> {
    /// The engine pre-pass's `Rgba8Unorm` target: rg the octahedral world-space shading normal
    /// (as `common/octahedral.wgsl` encodes it), b the perceptual roughness, a unused. Decoded
    /// by [`DlssRayReconstruction::record`] into NGX's layout, with depth 1 marking the sky.
    Octahedral(&'a wgpu::Texture),
    /// NGX's layout: an `Rgba16Float` (or `Rgba32Float`) texture with the unit world-space
    /// shading normal in xyz and the perceptual roughness in w; `(0, 0, 0, 0)` for the sky.
    WorldSpace(&'a wgpu::Texture),
}

impl<'a> NormalRoughness<'a> {
    /// The texture, whichever the layout.
    pub fn texture(&self) -> &'a wgpu::Texture {
        match *self {
            NormalRoughness::Octahedral(texture) | NormalRoughness::WorldSpace(texture) => texture,
        }
    }
}

/// The camera matrices Ray Reconstruction needs with a specular hit distance, to work out the
/// motion of what reflections show.
///
/// Both are column-major arrays of matrices that multiply column vectors (`M * v`), as
/// `glam::Mat4::to_cols_array` returns them; that memory is NGX's row-major, vector-on-the-left
/// convention unchanged. `view_to_clip` is the projection **without** the jitter, mapping to
/// wgpu's clip space (y up, depth 0 at the near plane and 1 at the far plane, matching
/// [`UpscaleInputs::depth`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayReconstructionMatrices {
    /// World space to view space.
    pub world_to_view: [f32; 16],
    /// View space to clip space, unjittered.
    pub view_to_clip: [f32; 16],
}

/// The guide buffers Ray Reconstruction reads besides [`UpscaleInputs`]. See the module
/// documentation for their formats, spaces and sky values.
#[derive(Clone, Copy, Debug)]
pub struct RayReconstructionGuides<'a> {
    /// Linear diffuse albedo, `base_colour * (1 - metallic)`.
    pub diffuse_albedo: &'a wgpu::Texture,
    /// Linear view-dependent specular albedo ([`SPECULAR_ALBEDO_WGSL`]).
    pub specular_albedo: &'a wgpu::Texture,
    /// World-space shading normal and perceptual roughness.
    pub normal_roughness: NormalRoughness<'a>,
    /// The reflection rays' world-space lengths, [`SKY_HIT_DISTANCE`] on a miss. Needs
    /// [`RayReconstructionGuides::matrices`].
    pub specular_hit_distance: Option<&'a wgpu::Texture>,
    /// Motion vectors of the reflected geometry, in [`UpscaleInputs::motion`]'s convention.
    pub specular_motion: Option<&'a wgpu::Texture>,
    /// The camera this frame, needed with [`RayReconstructionGuides::specular_hit_distance`].
    pub matrices: Option<RayReconstructionMatrices>,
}

/// DLSS Ray Reconstruction: denoising and upscaling in one pass. See the module
/// documentation.
pub struct DlssRayReconstruction {
    #[cfg(windows)]
    inner: Runtime,
    #[cfg(not(windows))]
    inner: std::convert::Infallible,
}

/// What runs Ray Reconstruction, as for [`super::Dlss`].
#[cfg(windows)]
enum Runtime {
    Streamline(Box<super::sl_rr::Inner>),
    Ngx(Box<super::rr_native::RrInner>),
}

/// Reads or calls the same member of whichever runtime there is.
#[cfg(windows)]
macro_rules! runtime {
    ($inner:expr, $name:ident => $body:expr) => {
        match $inner {
            Runtime::Streamline($name) => $body,
            Runtime::Ngx($name) => $body,
        }
    };
}

impl std::fmt::Debug for DlssRayReconstruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DlssRayReconstruction")
            .finish_non_exhaustive()
    }
}

impl DlssRayReconstruction {
    /// Whether Ray Reconstruction could run on an adapter, answered without a device: what
    /// [`super::probe`] checks, and a shim that speaks interface 2. Whether the GPU, the driver
    /// and `nvngx_dlssd.dll` allow it is only known once [`DlssRayReconstruction::new`]
    /// initialises NGX on a device.
    pub fn available(adapter_info: &wgpu::AdapterInfo) -> Result<(), UpscaleError> {
        super::probe(adapter_info)?;
        #[cfg(windows)]
        {
            super::shim::load(&super::shim::search_directories())?
                .rr()
                .map(|_| ())
        }
        #[cfg(not(windows))]
        {
            Err(super::not_windows())
        }
    }

    /// Initialises NGX on `device` and checks Ray Reconstruction can run there, loading the
    /// shim from the usual places.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Result<Self, UpscaleError> {
        #[cfg(windows)]
        {
            if let Some(streamline) = super::streamline::serving(device) {
                return Ok(Self {
                    inner: Runtime::Streamline(Box::new(super::sl_rr::Inner::new(
                        streamline, device,
                    )?)),
                });
            }
            Self::new_with_shim_from(device, queue, &super::shim::search_directories())
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue);
            Err(super::not_windows())
        }
    }

    /// [`DlssRayReconstruction::new`], loading the shim from `directory` only.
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
            inner: Runtime::Ngx(Box::new(super::rr_native::RrInner::new(
                shim, device, queue,
            )?)),
        })
    }

    /// The backend NGX runs on: [`wgpu::Backend::Dx12`] or [`wgpu::Backend::Vulkan`].
    pub fn backend(&self) -> wgpu::Backend {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.backend())
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// The quality mode the feature is created for when the render size is below the output
    /// size (at 1:1 it is always DLAA). [`Quality::Quality`] by default.
    pub fn quality(&self) -> Quality {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.quality)
        }
        #[cfg(not(windows))]
        {
            match self.inner {}
        }
    }

    /// Chooses the quality mode; the feature is recreated on the next frame if it changes.
    pub fn set_quality(&mut self, quality: Quality) {
        #[cfg(windows)]
        {
            runtime!(&mut self.inner, inner => inner.quality = quality);
        }
        #[cfg(not(windows))]
        {
            let _ = quality;
            match self.inner {}
        }
    }

    /// The render size NGX recommends for Ray Reconstruction in `quality` at `output` (the
    /// output itself for [`Quality::Native`]), or `None` when NGX does not offer the mode
    /// there. Ray Reconstruction has no dynamic resolution, so this is the size to draw at.
    pub fn optimal_render_size(&self, output: [u32; 2], quality: Quality) -> Option<[u32; 2]> {
        #[cfg(windows)]
        {
            runtime!(&self.inner, inner => inner.optimal_render_size(output, quality))
        }
        #[cfg(not(windows))]
        {
            let _ = (output, quality);
            match self.inner {}
        }
    }

    /// Records one frame's denoise and upscale of `inputs.colour` into `inputs.output`, guided
    /// by `guides`.
    ///
    /// This follows [`super::Dlss`]'s [`crate::Upscaler::record`] (the module documentation of
    /// [`crate::dlss`]): `encoder` is submitted with a pass that puts every texture in the
    /// state NGX reads it in, NGX's work is submitted after it, and `encoder` is replaced by a
    /// fresh one that keeps the textures alive until that work has run. The caller must not
    /// hold `encoder`'s passes open across the call. [`DlssRayReconstruction::record_into`]
    /// submits nothing.
    pub fn record(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        inputs: &UpscaleInputs<'_>,
        guides: &RayReconstructionGuides<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            let mut frame = crate::SubmittingEncoder {
                device,
                queue,
                encoder,
            };
            runtime!(&mut self.inner, inner => inner.record(device, queue, &mut frame, inputs, guides))
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, encoder, inputs, guides);
            match self.inner {}
        }
    }

    /// [`DlssRayReconstruction::record`] into `frame`, with NGX's work spliced into it rather
    /// than submitted ahead of it, as [`crate::Upscaler::record_into`] does for Super
    /// Resolution (28e). [`DlssRayReconstruction::submits`] says when it still submits.
    pub fn record_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &mut dyn crate::FrameCommands,
        inputs: &UpscaleInputs<'_>,
        guides: &RayReconstructionGuides<'_>,
    ) -> Result<(), UpscaleError> {
        #[cfg(windows)]
        {
            runtime!(&mut self.inner, inner => inner.record(device, queue, frame, inputs, guides))
        }
        #[cfg(not(windows))]
        {
            let _ = (device, queue, frame, inputs, guides);
            match self.inner {}
        }
    }

    /// Whether [`DlssRayReconstruction::record_into`] still submits the frame's encoder and
    /// replaces it, as [`crate::Upscaler::submits`] says for Super Resolution: on D3D12 with an
    /// `ackee_ngx.dll` older than interface 6, or with `ACKEE_DLSS_SPLICE=off`.
    pub fn submits(&self) -> bool {
        #[cfg(windows)]
        {
            match &self.inner {
                Runtime::Streamline(_) => false,
                Runtime::Ngx(ngx) => !ngx.splices(),
            }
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

    fn validate(source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
    }

    #[test]
    fn the_shaders_validate() {
        validate(DECODE_NORMALS_WGSL);
        // The specular albedo function on its own, called once so it is not dead code.
        validate(&format!(
            "{SPECULAR_ALBEDO_WGSL}\n@compute @workgroup_size(1)\nfn main() {{ \
             _ = rr_specular_albedo(vec3<f32>(0.04), 0.5, 0.7); }}\n"
        ));
    }

    /// The decode must read what the renderer's pre-pass writes: its `octahedral_decode` is the
    /// renderer's, token for token.
    #[test]
    fn the_decode_mirrors_the_renderers_octahedral_mapping() {
        let renderer = include_str!("../../../ackee_render/src/shaders/common/octahedral.wesl");
        let function = |source: &str| -> String {
            let start = source
                .find("fn octahedral_decode")
                .expect("an octahedral_decode function");
            let end = start + source[start..].find("\n}").expect("the function's end") + 2;
            source[start..end]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(function(DECODE_NORMALS_WGSL), function(renderer));
    }
}
