//! The surface state on the GPU: how wet the ground is, how deep the snow lies on it, what has
//! walked through that snow, and where the water pools.
//!
//! The state itself is not decided here. `ackee_engine::surface::SurfaceGrid` advances it on the
//! CPU, one 2 m cell at a time, from the cooked sky-exposure maps, the weather and the drying;
//! this is only the picture of it the shaders read. The engine packs a square of that grid
//! around the camera ([`SurfaceGrid::pack`]) and hands it over with
//! [`Renderer::set_surface_state`](crate::Renderer::set_surface_state); the renderer writes it
//! into one array texture and puts where the square sits into the frame and terrain uniforms.
//!
//! **Resolution.** [`SURFACE_RESOLUTION`] is 256, which is the grid's own window: 256 cells of
//! 2 m, 512 m across. A finer texture would carry several copies of every cell and nothing
//! else, so the detail that keeps a wet edge from reading as 2 m blocks is made in the shader
//! instead, as noise (`common/surface_state.wgsl`). The resolution is fixed across tiers
//! because the terrain's bind group points at this texture and a tier switch must not
//! reallocate what it points at; the tier difference is in how it is *read*, and
//! [`DOWNLEVEL_SURFACE_STEP`] is what says so.
//!
//! **Layers.** Two, both `Rgba8Unorm`:
//!
//! - layer 0: R wetness, G snow depth over `MAX_SNOW_DEPTH`, B the track depression, A the
//!   baked puddle mask;
//! - layer 1: R the baked sky exposure the grid is using, for
//!   [`DebugView::SkyExposure`](crate::DebugView::SkyExposure). Nothing shades from it — the
//!   grid has already spent it on the wetness and the snow — so the other three channels are
//!   spare.
//!
//! Half a megabyte in all, allocated once with the renderer and zero everywhere until a scene
//! feeds it. Zero is dry, bare, untrodden ground with no puddle in it, and the window width in
//! the uniform is zero as well, which is what every shader tests before it reads a texel: a
//! scene with no surface state takes exactly the path it took before there was one.
//!
//! [`SurfaceGrid::pack`]: https://docs.rs/ackee_engine/latest/ackee_engine/surface/struct.SurfaceGrid.html

/// Texels a side of the surface-state texture. One per cell of the grid's window.
pub const SURFACE_RESOLUTION: u32 = 256;

/// Layers: the state, then the baked sky exposure.
pub const SURFACE_LAYERS: u32 = 4;

/// How many texels a Downlevel lookup snaps to, which is the tier's whole difference here: the
/// Full tier reads the texture as it is, at 2 m a texel, and the Downlevel tier reads it in
/// blocks of two, at 4 m, with one octave of noise over it instead of two. Same overlays, the
/// resolution the tier's rain occlusion map works at.
pub const DOWNLEVEL_SURFACE_STEP: f32 = 2.0;

/// Frames between packs the engine is asked to keep to.
///
/// Nothing here enforces it — [`Renderer::set_surface_state`](crate::Renderer::set_surface_state)
/// uploads whenever the image it is given is not the one it holds — but a quarter of a megabyte
/// a frame is a quarter of a megabyte spent on a grid that moves by half a texel in that time.
/// `ackee_engine::terrain_foliage::feed_surface_state` packs on this period.
pub const SURFACE_UPLOAD_PERIOD: u64 = 4;

/// A packed square of the surface grid, on its way to the GPU.
///
/// Borrowed rather than owned: the engine packs into its own buffer every few frames and this
/// is the loan of it, so feeding the renderer costs no copy of its own.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceStateFrame<'a> {
    /// World X and Z of the (−X, −Z) corner of texel (0, 0).
    pub origin: [f32; 2],
    /// Metres a texel.
    pub cell_size: f32,
    /// Texels a side. Must be [`SURFACE_RESOLUTION`]; anything else is refused with a warning,
    /// because the texture it would be written into is that size.
    pub resolution: u32,
    /// `resolution²` RGBA texels, row by row from −Z: wetness, snow depth over the maximum,
    /// track depression, baked puddle mask.
    pub rgba: &'a [u8],
    /// `resolution²` bytes of baked sky exposure, or empty for a grid with no exposure to
    /// show. Only [`DebugView::SkyExposure`](crate::DebugView::SkyExposure) reads it.
    pub exposure: &'a [u8],
    /// Layer 2 (Phase 53f): `resolution²` RGBA texels -- the open-sky snow over the maximum,
    /// the mud's rut, and the top of the static world as sixteen bits -- or empty where the
    /// scene's surfaces do none of that, which leaves the layer zero and the shading as it was.
    pub detail: &'a [u8],
    /// Layer 3 (Phase 53f): the deep snow's surface over the ground, a byte in R over 2 m, a
    /// quarter of a metre a texel round the window's centre; empty without deep snow.
    pub deep: &'a [u8],
    /// What this image is of, so the renderer can tell a new one from the one it holds without
    /// comparing a quarter of a megabyte. `SurfaceGrid::version` is what the engine passes.
    pub version: u64,
}

/// A surface-state image the renderer holds between the call that set it and the frames that
/// draw with it (Phase 23, step 1): the planes copied out of the engine's loan once, into
/// `Arc`s, so every frame's packet shares them rather than copying a quarter of a megabyte.
///
/// A new one is made only when the image is not the one already held -- a new version, a moved
/// window, or a plane that arrived or went -- which is exactly when the GPU copy is written, so
/// the copy costs nothing the upload did not already cost.
#[derive(Debug)]
pub(crate) struct SurfaceStateImage {
    origin: [f32; 2],
    cell_size: f32,
    resolution: u32,
    rgba: std::sync::Arc<[u8]>,
    exposure: std::sync::Arc<[u8]>,
    detail: std::sync::Arc<[u8]>,
    deep: std::sync::Arc<[u8]>,
    version: u64,
}

impl SurfaceStateImage {
    /// The image a call hands in, if the shaders can use it: `held` again where it is the same
    /// picture, a copy of it otherwise, and `None` (with a warning, as the upload used to give)
    /// for one of the wrong size or with a window that is not finite and positive.
    pub fn accept(
        frame: SurfaceStateFrame<'_>,
        held: Option<&std::sync::Arc<Self>>,
    ) -> Option<std::sync::Arc<Self>> {
        let texels = (SURFACE_RESOLUTION * SURFACE_RESOLUTION) as usize;
        if frame.resolution != SURFACE_RESOLUTION || frame.rgba.len() != texels * 4 {
            ackee_core::log::warn!(
                resolution = frame.resolution,
                bytes = frame.rgba.len(),
                expected = SURFACE_RESOLUTION,
                "a surface-state image has to be SURFACE_RESOLUTION square; it is ignored"
            );
            return None;
        }
        let window_is_finite = frame.origin[0].is_finite()
            && frame.origin[1].is_finite()
            && frame.cell_size.is_finite();
        if !window_is_finite || frame.cell_size <= 0.0 {
            ackee_core::log::warn!(
                origin = ?frame.origin,
                cell_size = frame.cell_size,
                "a surface-state window has to be finite and positive; it is ignored"
            );
            return None;
        }
        let same = held.filter(|held| {
            held.version == frame.version
                && held.origin.map(f32::to_bits) == frame.origin.map(f32::to_bits)
                && held.cell_size.to_bits() == frame.cell_size.to_bits()
                && held.exposure.len() == frame.exposure.len()
                && held.detail.len() == frame.detail.len()
                && held.deep.len() == frame.deep.len()
        });
        if let Some(held) = same {
            return Some(std::sync::Arc::clone(held));
        }
        Some(std::sync::Arc::new(Self {
            origin: frame.origin,
            cell_size: frame.cell_size,
            resolution: frame.resolution,
            rgba: std::sync::Arc::from(frame.rgba),
            exposure: std::sync::Arc::from(frame.exposure),
            detail: std::sync::Arc::from(frame.detail),
            deep: std::sync::Arc::from(frame.deep),
            version: frame.version,
        }))
    }

    /// The image as the upload reads it.
    pub fn frame(&self) -> SurfaceStateFrame<'_> {
        SurfaceStateFrame {
            origin: self.origin,
            cell_size: self.cell_size,
            resolution: self.resolution,
            rgba: &self.rgba,
            exposure: &self.exposure,
            detail: &self.detail,
            deep: &self.deep,
            version: self.version,
        }
    }
}

/// What the last upload was of, to decide whether the next one is the same picture again.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Uploaded {
    version: u64,
    origin: [u32; 2],
    cell_size: u32,
}

/// The texture the shaders read and the window it covers.
pub(crate) struct SurfaceStateGpu {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// x and y: the window's (−X, −Z) corner, z: metres a texel, w: texels across (0: the
    /// scene has no surface state and every shader skips it).
    window: [f32; 4],
    uploaded: Option<Uploaded>,
    /// The exposure layer is the cooked maps rather than the simulation, so it is written on
    /// its own schedule: when the window moves, and not when the rain falls.
    exposure_uploaded: Option<Uploaded>,
    /// Whether layers 2 and 3 hold anything (Phase 53f): written with layer 0 while a scene's
    /// surfaces fill them, and cleared once when they stop, so a scene without them reads the
    /// zeros it always read.
    detail_written: [bool; 2],
}

impl std::fmt::Debug for SurfaceStateGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SurfaceStateGpu")
            .field("window", &self.window)
            .finish_non_exhaustive()
    }
}

impl SurfaceStateGpu {
    /// The texture, zero everywhere, and no window.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee surface state"),
            size: wgpu::Extent3d {
                width: SURFACE_RESOLUTION,
                height: SURFACE_RESOLUTION,
                depth_or_array_layers: SURFACE_LAYERS,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // wgpu does not promise a new texture is zero, and every shader's "is there any
        // surface state here" test is the window's width rather than a texel -- but a debug
        // view reads the texels directly, so they start at something rather than at whatever
        // the allocator had.
        let blank = vec![0u8; (SURFACE_RESOLUTION * SURFACE_RESOLUTION * 4) as usize];
        for layer in 0..SURFACE_LAYERS {
            write_layer(queue, &texture, layer, &blank);
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        Self {
            texture,
            view,
            window: [0.0; 4],
            uploaded: None,
            exposure_uploaded: None,
            detail_written: [false; 2],
        }
    }

    /// The view the frame and terrain bind groups hold. It never changes, which is what lets a
    /// terrain's bind group be built once and a tier be switched under it.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// x and y: the window's (−X, −Z) corner in world space, z: metres a texel, w: texels
    /// across. All zero when there is no surface state, and `w == 0` is what the shaders test.
    pub fn window(&self) -> [f32; 4] {
        self.window
    }

    /// Takes the frame's image, uploading it only where it is not the one already there.
    ///
    /// `None` puts the window back to nothing without touching a texel: the texture keeps
    /// whatever was last written into it and no shader reads it, which is both cheaper and
    /// what makes switching the feature off give the previous frame back exactly.
    pub fn set(&mut self, queue: &wgpu::Queue, frame: Option<SurfaceStateFrame<'_>>) {
        let Some(frame) = frame else {
            self.window = [0.0; 4];
            return;
        };
        let texels = (SURFACE_RESOLUTION * SURFACE_RESOLUTION) as usize;
        if frame.resolution != SURFACE_RESOLUTION || frame.rgba.len() != texels * 4 {
            ackee_core::log::warn!(
                resolution = frame.resolution,
                bytes = frame.rgba.len(),
                expected = SURFACE_RESOLUTION,
                "a surface-state image has to be SURFACE_RESOLUTION square; it is ignored"
            );
            self.window = [0.0; 4];
            return;
        }
        let window_is_finite = frame.origin[0].is_finite()
            && frame.origin[1].is_finite()
            && frame.cell_size.is_finite();
        if !window_is_finite || frame.cell_size <= 0.0 {
            ackee_core::log::warn!(
                origin = ?frame.origin,
                cell_size = frame.cell_size,
                "a surface-state window has to be finite and positive; it is ignored"
            );
            self.window = [0.0; 4];
            return;
        }
        let stamp = Uploaded {
            version: frame.version,
            origin: [frame.origin[0].to_bits(), frame.origin[1].to_bits()],
            cell_size: frame.cell_size.to_bits(),
        };
        if self.uploaded != Some(stamp) {
            write_layer(queue, &self.texture, 0, frame.rgba);
            // Phase 53f's layers ride with the state they were packed with.
            for (slot, plane) in [frame.detail, frame.deep].into_iter().enumerate() {
                let layer = 2 + slot as u32;
                if plane.len() == texels * 4 {
                    write_layer(queue, &self.texture, layer, plane);
                    self.detail_written[slot] = true;
                } else if self.detail_written[slot] {
                    write_layer(queue, &self.texture, layer, &vec![0u8; texels * 4]);
                    self.detail_written[slot] = false;
                }
            }
            self.uploaded = Some(stamp);
        }
        // The exposure is the cooked maps read through the same window: it changes when the
        // window moves or a map arrives, not when it rains, so it is compared on its own.
        if !frame.exposure.is_empty() && self.exposure_uploaded != Some(stamp) {
            if frame.exposure.len() == texels {
                let mut rgba = vec![0u8; texels * 4];
                for (texel, &value) in frame.exposure.iter().enumerate() {
                    rgba[texel * 4] = value;
                }
                write_layer(queue, &self.texture, 1, &rgba);
                self.exposure_uploaded = Some(stamp);
            } else {
                ackee_core::log::warn!(
                    bytes = frame.exposure.len(),
                    expected = texels,
                    "a surface-state exposure plane has to be one byte a texel; it is ignored"
                );
            }
        }
        self.window = [
            frame.origin[0],
            frame.origin[1],
            frame.cell_size,
            SURFACE_RESOLUTION as f32,
        ];
    }
}

fn write_layer(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: u32, rgba: &[u8]) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: 0,
                y: 0,
                z: layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(SURFACE_RESOLUTION * 4),
            rows_per_image: Some(SURFACE_RESOLUTION),
        },
        wgpu::Extent3d {
            width: SURFACE_RESOLUTION,
            height: SURFACE_RESOLUTION,
            depth_or_array_layers: 1,
        },
    );
}
