//! Image-based lighting on the GPU: the cooked environment's cube maps, the BRDF lookup table,
//! and the skybox pass. Cube maps are `Rgba16Float`, which both tiers can filter; a sky asset's
//! backdrop is BC6H where the device takes it (Phase 50a).
//!
//! Phase 50 added what a sky asset carries and what a blend needs:
//!
//! - **A backdrop of its own**, with mips, up to 4096 a face on the Full tier and
//!   [`DOWNLEVEL_MAX_BACKDROP_SIZE`] on the Downlevel tier (the cooked levels above it are not
//!   uploaded). A plain image's skybox is the 256 cube it always was.
//! - **The tint**, which the cook leaves to the renderer: the sky pass multiplies the backdrop
//!   by it, the frame's harmonics are multiplied by it on the way into the uniform, and the
//!   specular lookups by `frame.environment_tint`.
//! - **A blend on the GPU** ([`EnvironmentGpu::begin_blend`]): the sky arriving is uploaded
//!   once, beside the one leaving. The sky pass draws both and mixes them; the specular cube the
//!   frame binds is the two mixed into a target a face and a mip at a time
//!   (`sky_compose.wgsl`), which is what blending prefiltered cubes is -- prefiltering is
//!   linear -- and the harmonics are mixed on the CPU, nine numbers. A frame of a blend costs
//!   thirty small fragment passes and no upload.
//! - **The ground** (50c), drawn by the sky pass from the side's parameters; its shadows come
//!   from the frame group, which the Full tier's sky pipeline binds beside its own.

use crate::graph::BeginPass as _;
use std::borrow::Cow;
use std::sync::OnceLock;

use ackee_asset::TextureEncoding;
use ackee_asset::environment::{CubeMap, Environment, brdf_lut};
use ackee_asset::sky::{Backdrop, CookedSky, GroundShape, SkyGround};
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

pub use ackee_asset::sky::DOWNLEVEL_MAX_BACKDROP_SIZE;

/// BRDF lookup table size and samples per texel.
const BRDF_LUT_SIZE: u32 = 64;
const BRDF_LUT_SAMPLES: u32 = 128;
/// Bytes between two compose passes' uniforms: the largest alignment a device may ask of a
/// dynamic offset.
const COMPOSE_STRIDE: u64 = 256;
const CUBE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// An IEEE half float from a float, rounding to nearest and saturating to ±65504.
pub(crate) fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    if value.is_nan() {
        return sign | 0x7e00;
    }
    let magnitude = value.abs().min(65504.0);
    if magnitude < 1e-7 {
        return sign;
    }
    let exponent = magnitude.log2().floor() as i32;
    if exponent < -14 {
        // Subnormal: value / 2^-14 in the 10-bit mantissa.
        let mantissa = (magnitude / 2f32.powi(-14) * 1024.0).round() as u16;
        return sign | mantissa.min(0x3ff);
    }
    let mut exponent = exponent;
    let mut mantissa = ((magnitude / 2f32.powi(exponent) - 1.0) * 1024.0).round() as u32;
    if mantissa == 1024 {
        mantissa = 0;
        exponent += 1;
    }
    sign | (((exponent + 15) as u16) << 10) | mantissa as u16
}

/// A 1x1 black texture: what a shader samples where a feature is off, so the binding is
/// always there and the shading reads a zero rather than branching around it.
pub(crate) fn empty_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee empty table"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write_empty(queue, &texture, 1);
    texture.create_view(&Default::default())
}

/// The same, three-dimensional: the aerial-perspective froxels where there is no atmosphere.
/// Black adds nothing, and the fourth channel is one, which takes nothing away.
pub(crate) fn empty_3d_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee empty froxels"),
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D3,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    write_empty(queue, &texture, 1);
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D3),
        ..Default::default()
    })
}

fn write_empty(queue: &wgpu::Queue, texture: &wgpu::Texture, depth: u32) {
    let texels = [half(0.0), half(0.0), half(0.0), half(1.0)];
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: depth,
        },
    );
}

fn cube_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

/// Uploads cube map mips as one `Rgba16Float` cube texture.
fn upload_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    mips: &[&CubeMap],
) -> wgpu::TextureView {
    let size = mips[0].size;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 6,
        },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CUBE_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, mip) in mips.iter().enumerate() {
        let face_texels = (mip.size * mip.size) as usize;
        for face in 0..6 {
            let data: Vec<u16> = mip.texels[face * face_texels..(face + 1) * face_texels]
                .iter()
                .flat_map(|t| [half(t[0]), half(t[1]), half(t[2]), half(1.0)])
                .collect();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: face as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(&data),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mip.size * 8),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: mip.size,
                    height: mip.size,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
    cube_view(&texture)
}

/// What limits a backdrop's upload on this device: the largest face it takes and whether it
/// samples BC6H.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackdropLimits {
    pub max_size: u32,
    pub compressed: bool,
}

/// A sky asset's backdrop as a cube texture: the cooked levels from the first that fits
/// `limits.max_size` down, BC6H where the device samples it and decoded to half floats where
/// it does not. Returns the view, the top face's size and the mips uploaded.
fn upload_backdrop(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    backdrop: &Backdrop,
    limits: BackdropLimits,
) -> (wgpu::TextureView, u32, u32) {
    let skip = backdrop.level_for(limits.max_size);
    let faces: Vec<Cow<'_, ackee_asset::CookedTexture>> = backdrop
        .faces
        .iter()
        .map(|face| match skip {
            0 => Cow::Borrowed(face),
            _ => face.limited_to(face.width >> skip),
        })
        .collect();
    let first = &faces[0];
    let (format, decode) = match first.encoding {
        TextureEncoding::Bc6h if limits.compressed => (wgpu::TextureFormat::Bc6hRgbUfloat, false),
        TextureEncoding::Bc6h => (CUBE_FORMAT, true),
        _ => (CUBE_FORMAT, false),
    };
    // Face by face, each with every one of its mips: wgpu's layer-major order.
    let mut data = Vec::new();
    for face in &faces {
        for level in 0..face.levels.len() {
            match decode {
                true => data.extend(face.decode_level_rgba16f(level)),
                false => data.extend_from_slice(&face.levels[level]),
            }
        }
    }
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("ackee sky backdrop"),
            size: wgpu::Extent3d {
                width: first.width,
                height: first.height,
                depth_or_array_layers: 6,
            },
            mip_level_count: first.levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &data,
    );
    (cube_view(&texture), first.width, first.levels.len() as u32)
}

/// What the renderer is given to draw and light from: a cooked sky's parts, borrowed.
#[derive(Clone, Copy)]
pub(crate) struct SkyParts<'a> {
    pub environment: &'a Environment,
    pub backdrop: Option<&'a Backdrop>,
    pub tint: [f32; 3],
    pub ground: Option<SkyGround>,
}

impl<'a> SkyParts<'a> {
    /// A plain environment: drawn from its own skybox, untinted, at infinity.
    pub fn plain(environment: &'a Environment) -> Self {
        Self {
            environment,
            backdrop: None,
            tint: [1.0; 3],
            ground: None,
        }
    }

    pub fn of(sky: &'a CookedSky) -> Self {
        Self {
            environment: &sky.environment,
            backdrop: sky.backdrop.as_ref(),
            tint: sky.tint,
            ground: sky.ground,
        }
    }
}

/// An environment as uploaded: its cube maps and what the frame uniform takes from it.
///
/// The assets half uploads it when the environment is set, and the frame takes it by message
/// (Phase 23, step 3) and rebuilds what binds it. Both cube maps are new textures, so an
/// upload never writes into what a frame in flight is reading.
pub(crate) struct EnvironmentTextures {
    specular: wgpu::TextureView,
    skybox: wgpu::TextureView,
    /// The harmonics, untinted.
    sh: [[f32; 4]; 9],
    /// The specular cube map's last mip.
    max_mip: f32,
    specular_size: u32,
    /// The backdrop's top face and its last mip, for the sky pass's choice of level.
    backdrop_size: u32,
    backdrop_mips: u32,
    tint: [f32; 3],
    ground: Option<SkyGround>,
    present: bool,
}

impl EnvironmentTextures {
    /// Uploads an environment, or black placeholders for none.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sky: Option<SkyParts<'_>>,
        limits: BackdropLimits,
    ) -> Self {
        let Some(sky) = sky else {
            return Self::placeholder(device, queue);
        };
        let environment = sky.environment;
        let mips: Vec<&CubeMap> = environment.specular.iter().collect();
        let (skybox, backdrop_size, backdrop_mips) = match sky.backdrop {
            Some(backdrop) => upload_backdrop(device, queue, backdrop, limits),
            None => (
                upload_cube(device, queue, "ackee skybox", &[&environment.skybox]),
                environment.skybox.size,
                1,
            ),
        };
        Self {
            specular: upload_cube(device, queue, "ackee environment specular", &mips),
            skybox,
            sh: environment.irradiance.map(|[r, g, b]| [r, g, b, 0.0]),
            max_mip: (mips.len() - 1) as f32,
            specular_size: mips[0].size,
            backdrop_size,
            backdrop_mips,
            tint: sky.tint,
            ground: sky.ground,
            present: true,
        }
    }

    /// Black placeholders: no environment.
    pub fn placeholder(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let black = CubeMap {
            size: 1,
            texels: vec![[0.0; 3]; 6],
        };
        Self {
            specular: upload_cube(device, queue, "ackee environment specular", &[&black]),
            skybox: upload_cube(device, queue, "ackee skybox", &[&black]),
            sh: [[0.0; 4]; 9],
            max_mip: 0.0,
            specular_size: 1,
            backdrop_size: 1,
            backdrop_mips: 1,
            tint: [1.0; 3],
            ground: None,
            present: false,
        }
    }

    /// Whether an environment was uploaded, rather than the placeholders.
    pub fn present(&self) -> bool {
        self.present
    }

    /// Texels across a face of the backdrop as uploaded.
    pub fn backdrop_size(&self) -> u32 {
        self.backdrop_size
    }

    /// Its harmonics with its tint, as the frame uniform takes them.
    fn tinted_sh(&self) -> [[f32; 4]; 9] {
        self.sh
            .map(|[r, g, b, w]| [r * self.tint[0], g * self.tint[1], b * self.tint[2], w])
    }
}

/// One side of the sky pass's uniform (`BackdropSide` in `sky.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SideUniform {
    tint: [f32; 4],
    ground: [f32; 4],
    shape: [f32; 4],
}

impl SideUniform {
    fn of(textures: &EnvironmentTextures) -> Self {
        let ground = textures.ground;
        Self {
            tint: [
                textures.tint[0],
                textures.tint[1],
                textures.tint[2],
                f32::from(u8::from(textures.present)),
            ],
            ground: ground.map_or([0.0; 4], |g| {
                [g.origin[0], g.origin[1], g.origin[2], g.radius.max(0.0)]
            }),
            shape: ground.map_or([0.0; 4], |g| {
                [
                    g.capture_height,
                    g.blend.max(0.0),
                    g.shadows.clamp(0.0, 1.0),
                    match g.shape {
                        GroundShape::Dome => 1.0,
                        GroundShape::Cylinder => 2.0,
                    },
                ]
            }),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SkyUniform {
    inverse_view_proj: [[f32; 4]; 4],
    /// xyz: camera position, w: intensity
    camera: [f32; 4],
    /// xy: one over the frame's size, z: 1 when there is fog in front of the sky, w: the sky's
    /// rotation in radians
    fog: [f32; 4],
    /// x: how far a blend has come, y and z: the backdrops' last mips, w: a's top face size
    blend: [f32; 4],
    /// x: b's top face size
    sizes: [f32; 4],
    a: SideUniform,
    b: SideUniform,
    /// Where the camera sees what this view draws, in 0 to 1 across the frame: the camera's
    /// is this view's times xy plus zw, for reading the fog. One and nothing for the camera;
    /// a scope's lens ([`crate::scope`]) looks from the same eye.
    remap: [f32; 4],
}

/// One compose pass's uniform (`Compose` in `sky_compose.wgsl`).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ComposeUniform {
    face: [f32; 4],
    tint_a: [f32; 4],
    tint_b: [f32; 4],
}

/// The specular cube a blend draws into, and a view of each face of each mip to draw with.
struct ComposeTarget {
    view: wgpu::TextureView,
    passes: Vec<wgpu::TextureView>,
    size: u32,
    mips: u32,
    group: wgpu::BindGroup,
}

/// The blend's compose pass: its pipeline and what it binds.
struct Compose {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    target: Option<ComposeTarget>,
}

/// Mips a compose target can have: the specular cubes' own, which stop at a handful.
const MAX_COMPOSE_MIPS: u64 = 12;

/// Image-based lighting resources: an environment's (or black placeholders'), and the one a
/// blend is on its way to.
pub(crate) struct EnvironmentGpu {
    current: EnvironmentTextures,
    /// The sky a blend is going to.
    incoming: Option<EnvironmentTextures>,
    pub brdf_lut: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    sky_uniform: wgpu::Buffer,
    sky_layout: wgpu::BindGroupLayout,
    sky_bind_group: wgpu::BindGroup,
    /// A scope's lens's sky ([`crate::scope`], ADR 0154): its own uniform and group, made the
    /// first frame a lens is drawn and again after the group above is.
    scope_sky: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    /// The volumetric fog the sky is seen through. Held so the group can be rebuilt when the
    /// environment changes, which is the only time it is.
    fog_volume: wgpu::TextureView,
    pub sky_pipeline: wgpu::RenderPipeline,
    /// Whether the sky pipeline binds the frame group beside its own (the Full tier's, for the
    /// shadows on a projected ground).
    sky_takes_frame: bool,
    compose: Compose,
    /// Multiplies the sky and its lighting.
    pub intensity: f32,
    /// The sky's rotation around +Y, in radians (Phase 50).
    pub rotation: f32,
    /// How far a blend has come, 0 to 1 (Phase 50d).
    pub blend: f32,
    /// How much of the image sky shows over a computed one, 0 to 1 (Phase 50d).
    pub image_weight: f32,
    /// Reflection probes' captured cubes (Phase 50f), by entity, and the one lighting the
    /// camera now: the Downlevel tier's stand-in for the probes it cannot trace.
    local: std::collections::HashMap<ackee_ecs::Entity, EnvironmentTextures>,
    active_local: Option<ackee_ecs::Entity>,
}

impl EnvironmentGpu {
    /// Black placeholders: no environment.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fog: &wgpu::TextureView,
        shaders: SkyShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let current = EnvironmentTextures::placeholder(device, queue);
        let lut = brdf_lut_texture(device, queue);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee environment sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let sky_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee sky"),
            size: size_of::<SkyUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let cube = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let sky_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee sky layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                cube(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                cube(4),
            ],
        });
        let sky_pipeline = sky_pipeline(device, &sky_layout, &shaders, cache);
        let fog_volume = fog.clone();
        let sky_bind_group = sky_bind_group(
            device,
            &sky_layout,
            &sky_uniform,
            [&current.skybox, &current.skybox],
            &sampler,
            &fog_volume,
        );
        let compose = Compose::new(device, shaders.compose, cache);
        Self {
            current,
            incoming: None,
            brdf_lut: lut,
            sampler,
            sky_uniform,
            fog_volume,
            sky_layout,
            sky_bind_group,
            scope_sky: None,
            sky_pipeline,
            sky_takes_frame: shaders.frame_layout.is_some(),
            compose,
            intensity: 1.0,
            rotation: 0.0,
            blend: 0.0,
            image_weight: 0.0,
            local: Default::default(),
            active_local: None,
        }
    }

    /// Gives a reflection probe its captured cube, or takes it away. Whether the frame group
    /// has to be made again: it does when the probe taken away is the one lighting the camera.
    pub fn set_local(
        &mut self,
        entity: ackee_ecs::Entity,
        textures: Option<EnvironmentTextures>,
    ) -> bool {
        match textures {
            Some(textures) => {
                self.local.insert(entity, textures);
                self.active_local == Some(entity)
            }
            None => {
                self.local.remove(&entity);
                if self.active_local == Some(entity) {
                    self.active_local = None;
                    return true;
                }
                false
            }
        }
    }

    /// Lights the camera from a captured probe's cube from now on, or from the sky again
    /// (`None`). Whether that changed what the frame group binds.
    pub fn choose_local(&mut self, entity: Option<ackee_ecs::Entity>) -> bool {
        let entity = entity.filter(|e| self.local.contains_key(e));
        if entity == self.active_local {
            return false;
        }
        self.active_local = entity;
        true
    }

    /// The captured probe lighting the camera, if one does.
    fn local_probe(&self) -> Option<&EnvironmentTextures> {
        self.active_local.and_then(|entity| self.local.get(&entity))
    }

    fn rebuild_sky_group(&mut self, device: &wgpu::Device) {
        let b = self.incoming.as_ref().unwrap_or(&self.current);
        self.sky_bind_group = sky_bind_group(
            device,
            &self.sky_layout,
            &self.sky_uniform,
            [&self.current.skybox, &b.skybox],
            &self.sampler,
            &self.fog_volume,
        );
        self.scope_sky = None;
    }

    /// Draws with an uploaded environment from now on (or the placeholders for none), ending
    /// any blend.
    pub fn replace(&mut self, device: &wgpu::Device, textures: EnvironmentTextures) {
        self.current = textures;
        self.incoming = None;
        self.compose.target = None;
        self.rebuild_sky_group(device);
    }

    /// Starts a blend to `textures` from the environment drawn now (Phase 50d). The blend is
    /// at [`EnvironmentGpu::blend`] until [`EnvironmentGpu::end_blend`].
    pub fn begin_blend(&mut self, device: &wgpu::Device, textures: EnvironmentTextures) {
        let (size, mips) = match self.current.present || !textures.present {
            true => (self.current.specular_size, self.current.max_mip as u32 + 1),
            false => (textures.specular_size, textures.max_mip as u32 + 1),
        };
        self.compose.target = Some(self.compose.target(
            device,
            &self.sampler,
            [&self.current.specular, &textures.specular],
            size,
            mips,
        ));
        self.incoming = Some(textures);
        self.rebuild_sky_group(device);
    }

    /// Ends a blend: the sky it was going to stays, or (`keep_incoming` false, a blend turned
    /// back) the one it came from.
    pub fn end_blend(&mut self, device: &wgpu::Device, keep_incoming: bool) {
        if let Some(incoming) = self.incoming.take()
            && keep_incoming
        {
            self.current = incoming;
        }
        self.compose.target = None;
        self.rebuild_sky_group(device);
    }

    /// Whether a blend is under way.
    pub fn blending(&self) -> bool {
        self.incoming.is_some()
    }

    /// A sky pipeline from new shader source (for a shader reload).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: SkyShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        self.sky_pipeline = sky_pipeline(device, &self.sky_layout, &shaders, cache);
        self.sky_takes_frame = shaders.frame_layout.is_some();
        self.compose.pipeline =
            compose_pipeline(device, &self.compose.layout, shaders.compose, cache);
    }

    /// Whether there is an environment to draw: the one shown or the one a blend is going to.
    pub fn present(&self) -> bool {
        self.current.present || self.incoming.as_ref().is_some_and(|i| i.present)
    }

    /// The intensity shaders see: 0 without an environment. A captured probe holds the scene's
    /// light as it was captured, sky intensity and all, so it is read at one.
    pub fn shading_intensity(&self) -> f32 {
        if self.local_probe().is_some() {
            return 1.0;
        }
        if self.present() {
            self.intensity.max(1e-6)
        } else {
            0.0
        }
    }

    /// How far the two sides are mixed, and how much of an image there is at all. With a
    /// computed sky under the image (`atmosphere`) a side with no image is the computed sky
    /// rather than black: the side that has one is drawn alone and fades by the second number.
    fn mix(&self, atmosphere: bool) -> (f32, f32) {
        let Some(incoming) = &self.incoming else {
            return (0.0, f32::from(u8::from(self.current.present)));
        };
        let t = self.blend.clamp(0.0, 1.0);
        let (a, b) = (self.current.present, incoming.present);
        match (atmosphere, a, b) {
            (true, true, false) => (0.0, 1.0 - t),
            (true, false, true) => (1.0, t),
            (_, false, false) => (t, 0.0),
            _ => (t, 1.0),
        }
    }

    /// The harmonics the frame uniform takes: tinted, and mixed through a blend.
    pub fn sh(&self, atmosphere: bool) -> [[f32; 4]; 9] {
        if let Some(local) = self.local_probe() {
            return local.sh;
        }
        let a = self.current.tinted_sh();
        let Some(incoming) = &self.incoming else {
            return a;
        };
        let (t, _) = self.mix(atmosphere);
        let b = incoming.tinted_sh();
        std::array::from_fn(|i| std::array::from_fn(|c| a[i][c] + (b[i][c] - a[i][c]) * t))
    }

    /// The specular cube's last mip, as the frame uniform takes it.
    pub fn max_mip(&self) -> f32 {
        if let Some(local) = self.local_probe() {
            return local.max_mip;
        }
        match &self.compose.target {
            Some(target) if self.incoming.is_some() => (target.mips - 1) as f32,
            _ => self.current.max_mip,
        }
    }

    /// What the specular lookups multiply by: the sky's tint, or one through a blend, whose
    /// target has each side's tint in it already.
    pub fn shading_tint(&self) -> [f32; 3] {
        if self.local_probe().is_some() {
            return [1.0; 3];
        }
        match self.incoming {
            Some(_) => [1.0; 3],
            None => self.current.tint,
        }
    }

    /// How much of the image lights and shows over a computed sky (`frame.environment.w`).
    pub fn image_weight_for(&self, atmosphere: bool) -> f32 {
        let (_, present) = self.mix(atmosphere);
        self.image_weight.clamp(0.0, 1.0) * present
    }

    /// The specular cube the frame group binds: the blend's target through a blend.
    pub fn specular_view(&self) -> &wgpu::TextureView {
        if let Some(local) = self.local_probe() {
            return &local.specular;
        }
        match (&self.compose.target, &self.incoming) {
            (Some(target), Some(_)) => &target.view,
            _ => &self.current.specular,
        }
    }

    /// Writes this frame's sky uniform, and the blend's compose uniforms when one is under way.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_sky(
        &self,
        queue: &wgpu::Queue,
        view_proj: &Mat4,
        camera: Vec3,
        size: (u32, u32),
        fog: bool,
        atmosphere: bool,
    ) {
        let uniform = self.sky_uniform(view_proj, camera, size, fog, atmosphere);
        queue.write_buffer(&self.sky_uniform, 0, bytemuck::bytes_of(&uniform));
        let (t, _) = self.mix(atmosphere);
        if let (Some(target), Some(incoming)) = (&self.compose.target, &self.incoming) {
            self.write_compose(queue, target, incoming, t);
        }
    }

    /// Writes a scope's lens's sky uniform ([`crate::scope`], ADR 0154): the camera's, seen
    /// through the lens's `view_proj` on a target `size` across, with the fog read where the
    /// camera sees it (`remap`, in 0 to 1 across the frame). Makes the lens's group the first
    /// time.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_scope_sky(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_proj: &Mat4,
        camera: Vec3,
        size: u32,
        fog: bool,
        atmosphere: bool,
        remap: [f32; 4],
    ) {
        let mut uniform = self.sky_uniform(view_proj, camera, (size, size), fog, atmosphere);
        uniform.remap = remap;
        if self.scope_sky.is_none() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee scope sky"),
                size: size_of::<SkyUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let b = self.incoming.as_ref().unwrap_or(&self.current);
            let group = sky_bind_group(
                device,
                &self.sky_layout,
                &buffer,
                [&self.current.skybox, &b.skybox],
                &self.sampler,
                &self.fog_volume,
            );
            self.scope_sky = Some((buffer, group));
        }
        if let Some((buffer, _)) = &self.scope_sky {
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
        }
    }

    /// The sky pass's uniform for a view.
    fn sky_uniform(
        &self,
        view_proj: &Mat4,
        camera: Vec3,
        size: (u32, u32),
        fog: bool,
        atmosphere: bool,
    ) -> SkyUniform {
        let (t, _) = self.mix(atmosphere);
        let b = self.incoming.as_ref().unwrap_or(&self.current);
        SkyUniform {
            inverse_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera: camera.extend(self.intensity).to_array(),
            fog: [
                1.0 / size.0.max(1) as f32,
                1.0 / size.1.max(1) as f32,
                // Under a computed sky the atmosphere's pass lays the fog over both.
                f32::from(u8::from(fog && !atmosphere)),
                self.rotation,
            ],
            blend: [
                if self.incoming.is_some() { t } else { 0.0 },
                (self.current.backdrop_mips - 1) as f32,
                (b.backdrop_mips - 1) as f32,
                self.current.backdrop_size as f32,
            ],
            sizes: [b.backdrop_size as f32, 0.0, 0.0, 0.0],
            a: SideUniform::of(&self.current),
            b: SideUniform::of(b),
            remap: [1.0, 1.0, 0.0, 0.0],
        }
    }

    /// The blend's compose uniforms, a face and a mip at a time.
    fn write_compose(
        &self,
        queue: &wgpu::Queue,
        target: &ComposeTarget,
        incoming: &EnvironmentTextures,
        t: f32,
    ) {
        let mut bytes = vec![0u8; target.passes.len() * COMPOSE_STRIDE as usize];
        let last = (target.mips - 1).max(1) as f32;
        for mip in 0..target.mips {
            // The roughness this mip stands for, read from each side at its own mip for it.
            let roughness = mip as f32 / last;
            for face in 0..6 {
                let uniform = ComposeUniform {
                    face: [
                        face as f32,
                        (target.size >> mip).max(1) as f32,
                        roughness * self.current.max_mip,
                        roughness * incoming.max_mip,
                    ],
                    tint_a: [
                        self.current.tint[0],
                        self.current.tint[1],
                        self.current.tint[2],
                        t,
                    ],
                    tint_b: [incoming.tint[0], incoming.tint[1], incoming.tint[2], 0.0],
                };
                let at = (mip as usize * 6 + face) * COMPOSE_STRIDE as usize;
                bytes[at..at + size_of::<ComposeUniform>()]
                    .copy_from_slice(bytemuck::bytes_of(&uniform));
            }
        }
        queue.write_buffer(&self.compose.uniforms, 0, &bytes);
    }

    /// Mixes a blend's two specular cubes into the target the frame binds: a fragment pass a
    /// face and a mip at a time. Nothing without a blend.
    pub fn record_blend(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(target) = self.compose.target.as_ref().filter(|_| self.blending()) else {
            return;
        };
        for (index, view) in target.passes.iter().enumerate() {
            let mut pass = encoder.begin_pass(&wgpu::RenderPassDescriptor {
                label: Some("ackee sky blend"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.compose.pipeline);
            pass.set_bind_group(0, &target.group, &[(index as u64 * COMPOSE_STRIDE) as u32]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Draws the sky where nothing else is (at the far plane). Call inside the forward pass,
    /// with the frame group the forward pass binds: the Full tier's sky reads the shadows
    /// through it.
    pub fn draw_sky(&self, pass: &mut wgpu::RenderPass<'_>, frame_group: &wgpu::BindGroup) {
        self.draw_sky_with(pass, frame_group, &self.sky_bind_group);
    }

    /// The same in a scope's lens, with the group [`Self::prepare_scope_sky`] made: nothing
    /// before it has made one.
    pub(crate) fn draw_scope_sky(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
    ) {
        if let Some((_, group)) = &self.scope_sky {
            self.draw_sky_with(pass, frame_group, group);
        }
    }

    fn draw_sky_with(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        frame_group: &wgpu::BindGroup,
        sky_group: &wgpu::BindGroup,
    ) {
        pass.set_pipeline(&self.sky_pipeline);
        match self.sky_takes_frame {
            true => {
                pass.set_bind_group(0, frame_group, &[]);
                pass.set_bind_group(1, sky_group, &[]);
            }
            false => pass.set_bind_group(0, sky_group, &[]),
        }
        pass.draw(0..3, 0..1);
    }
}

/// The sky's shaders: the pass itself, the blend's compose pass, and the frame group's layout
/// where the sky pass reads it (the Full tier).
#[derive(Clone, Copy)]
pub(crate) struct SkyShaders<'a> {
    pub sky: &'a str,
    pub compose: &'a str,
    pub frame_layout: Option<&'a wgpu::BindGroupLayout>,
}

impl Compose {
    fn new(device: &wgpu::Device, shader: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let cube = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee sky blend layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(size_of::<ComposeUniform>() as u64),
                    },
                    count: None,
                },
                cube(1),
                cube(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee sky blend uniforms"),
            size: 6 * MAX_COMPOSE_MIPS * COMPOSE_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            pipeline: compose_pipeline(device, &layout, shader, cache),
            layout,
            uniforms,
            target: None,
        }
    }

    /// A target of `size` and `mips` the two cubes mix into, with its views and bind group.
    fn target(
        &self,
        device: &wgpu::Device,
        sampler: &wgpu::Sampler,
        sides: [&wgpu::TextureView; 2],
        size: u32,
        mips: u32,
    ) -> ComposeTarget {
        let mips = mips.clamp(1, MAX_COMPOSE_MIPS as u32);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee sky blend specular"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 6,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: CUBE_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let passes = (0..mips)
            .flat_map(|mip| (0..6).map(move |face| (mip, face)))
            .map(|(mip, face)| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("ackee sky blend face"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    base_array_layer: face,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee sky blend"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.uniforms,
                        offset: 0,
                        size: wgpu::BufferSize::new(size_of::<ComposeUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(sides[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(sides[1]),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        ComposeTarget {
            view: cube_view(&texture),
            passes,
            size,
            mips,
            group,
        }
    }
}

fn compose_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    source: &str,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee sky blend shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee sky blend layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ackee sky blend pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_compose"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_compose"),
            compilation_options: Default::default(),
            targets: &[Some(CUBE_FORMAT.into())],
        }),
        multiview_mask: None,
        cache,
    })
}

/// The BRDF lookup table, computed once per process.
fn brdf_lut_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    static LUT: OnceLock<Vec<u16>> = OnceLock::new();
    let data = LUT.get_or_init(|| {
        brdf_lut(BRDF_LUT_SIZE, BRDF_LUT_SAMPLES)
            .into_iter()
            .flat_map(|[scale, bias]| [half(scale), half(bias), 0, half(1.0)])
            .collect()
    });
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("ackee brdf lut"),
        size: wgpu::Extent3d {
            width: BRDF_LUT_SIZE,
            height: BRDF_LUT_SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(BRDF_LUT_SIZE * 8),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: BRDF_LUT_SIZE,
            height: BRDF_LUT_SIZE,
            depth_or_array_layers: 1,
        },
    );
    texture.create_view(&Default::default())
}

fn sky_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    skyboxes: [&wgpu::TextureView; 2],
    sampler: &wgpu::Sampler,
    fog: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("ackee sky bind group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(skyboxes[0]),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(fog),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(skyboxes[1]),
            },
        ],
    })
}

fn sky_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shaders: &SkyShaders<'_>,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee sky shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shaders.sky)),
    });
    let layouts: Vec<Option<&wgpu::BindGroupLayout>> = match shaders.frame_layout {
        Some(frame) => vec![Some(frame), Some(layout)],
        None => vec![Some(layout)],
    };
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee sky layout"),
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ackee sky pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_sky"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_sky"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: crate::post::HDR_FORMAT,
                blend: Some(wgpu::BlendState::REPLACE),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(h: u16) -> f32 {
        let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = i32::from((h >> 10) & 0x1f);
        let mantissa = f32::from(h & 0x3ff);
        sign * match exponent {
            0 => mantissa / 1024.0 * 2f32.powi(-14),
            _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
        }
    }

    #[test]
    fn half_floats_round_trip() {
        for value in [0.0, 1.0, -1.0, 0.5, 3.25, 1000.0, 65504.0, 1e-4, 0.1, 7.7] {
            let back = decode(half(value));
            assert!(
                (back - value).abs() <= value.abs() * 1e-3 + 1e-5,
                "{value} -> {back}"
            );
        }
        assert_eq!(decode(half(1e9)), 65504.0, "saturates");
        assert_eq!(half(1.0), 0x3c00);
    }
}
