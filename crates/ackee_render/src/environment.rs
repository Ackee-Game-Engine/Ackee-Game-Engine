//! Image-based lighting on the GPU: the cooked environment's cube maps, the BRDF lookup table,
//! and the skybox pass. Cube maps are `Rgba16Float`, which both tiers can filter.

use std::borrow::Cow;
use std::sync::OnceLock;

use ackee_asset::environment::{CubeMap, Environment, brdf_lut};
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

/// BRDF lookup table size and samples per texel.
const BRDF_LUT_SIZE: u32 = 64;
const BRDF_LUT_SAMPLES: u32 = 128;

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

/// Uploads cube map mips as one `Rgba16Float` cube texture.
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
        format: wgpu::TextureFormat::Rgba16Float,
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
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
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
}

/// An environment as uploaded: its cube maps and what the frame uniform takes from it.
///
/// The assets half uploads it when the environment is set, and the frame takes it by message
/// (Phase 23, step 3) and rebuilds what binds it. Both cube maps are new textures, so an
/// upload never writes into what a frame in flight is reading.
pub(crate) struct EnvironmentTextures {
    specular: wgpu::TextureView,
    skybox: wgpu::TextureView,
    sh: [[f32; 4]; 9],
    max_mip: f32,
    present: bool,
}

impl EnvironmentTextures {
    /// Uploads an environment, or black placeholders for none.
    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        environment: Option<&Environment>,
    ) -> Self {
        let black = CubeMap {
            size: 1,
            texels: vec![[0.0; 3]; 6],
        };
        match environment {
            Some(environment) => {
                let mips: Vec<&CubeMap> = environment.specular.iter().collect();
                Self {
                    specular: upload_cube(device, queue, "ackee environment specular", &mips),
                    skybox: upload_cube(device, queue, "ackee skybox", &[&environment.skybox]),
                    sh: environment.irradiance.map(|[r, g, b]| [r, g, b, 0.0]),
                    max_mip: (mips.len() - 1) as f32,
                    present: true,
                }
            }
            None => Self {
                specular: upload_cube(device, queue, "ackee environment specular", &[&black]),
                skybox: upload_cube(device, queue, "ackee skybox", &[&black]),
                sh: [[0.0; 4]; 9],
                max_mip: 0.0,
                present: false,
            },
        }
    }

    /// Whether an environment was uploaded, rather than the placeholders.
    pub fn present(&self) -> bool {
        self.present
    }
}

/// Image-based lighting resources: an environment's (or black placeholders').
pub(crate) struct EnvironmentGpu {
    pub specular: wgpu::TextureView,
    pub brdf_lut: wgpu::TextureView,
    pub sampler: wgpu::Sampler,
    skybox: wgpu::TextureView,
    sky_uniform: wgpu::Buffer,
    sky_layout: wgpu::BindGroupLayout,
    sky_bind_group: wgpu::BindGroup,
    /// The volumetric fog the sky is seen through. Held so the group can be rebuilt when the
    /// environment changes, which is the only time it is.
    fog_volume: wgpu::TextureView,
    pub sky_pipeline: wgpu::RenderPipeline,
    /// Irradiance spherical harmonics, as the frame uniform takes them.
    pub sh: [[f32; 4]; 9],
    /// The specular cube map's last mip.
    pub max_mip: f32,
    /// Multiplies the sky and its lighting.
    pub intensity: f32,
    /// The sky's rotation around +Y, in radians (Phase 50).
    pub rotation: f32,
    pub present: bool,
}

impl EnvironmentGpu {
    /// Black placeholders: no environment.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fog: &wgpu::TextureView,
        sky_shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let black = CubeMap {
            size: 1,
            texels: vec![[0.0; 3]; 6],
        };
        let specular = upload_cube(device, queue, "ackee environment specular", &[&black]);
        let skybox = upload_cube(device, queue, "ackee skybox", &[&black]);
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
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::Cube,
                        multisampled: false,
                    },
                    count: None,
                },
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
            ],
        });
        let sky_pipeline = sky_pipeline(device, &sky_layout, sky_shader, cache);
        let fog_volume = fog.clone();
        let sky_bind_group = sky_bind_group(
            device,
            &sky_layout,
            &sky_uniform,
            &skybox,
            &sampler,
            &fog_volume,
        );
        Self {
            specular,
            brdf_lut: lut,
            sampler,
            skybox,
            sky_uniform,
            fog_volume,
            sky_layout,
            sky_bind_group,
            sky_pipeline,
            sh: [[0.0; 4]; 9],
            max_mip: 0.0,
            intensity: 1.0,
            rotation: 0.0,
            present: false,
        }
    }

    /// Draws with an uploaded environment from now on (or the placeholders for none).
    pub fn replace(&mut self, device: &wgpu::Device, textures: EnvironmentTextures) {
        let EnvironmentTextures {
            specular,
            skybox,
            sh,
            max_mip,
            present,
        } = textures;
        self.specular = specular;
        self.skybox = skybox;
        self.sh = sh;
        self.max_mip = max_mip;
        self.present = present;
        self.sky_bind_group = sky_bind_group(
            device,
            &self.sky_layout,
            &self.sky_uniform,
            &self.skybox,
            &self.sampler,
            &self.fog_volume,
        );
    }

    /// A sky pipeline from new shader source (for a shader reload).
    pub fn create_pipeline(
        &self,
        device: &wgpu::Device,
        sky_shader: &str,
        cache: Option<&wgpu::PipelineCache>,
    ) -> wgpu::RenderPipeline {
        sky_pipeline(device, &self.sky_layout, sky_shader, cache)
    }

    /// The intensity shaders see: 0 without an environment.
    pub fn shading_intensity(&self) -> f32 {
        if self.present {
            self.intensity.max(1e-6)
        } else {
            0.0
        }
    }

    /// Writes this frame's sky uniform.
    pub fn prepare_sky(
        &self,
        queue: &wgpu::Queue,
        view_proj: &Mat4,
        camera: Vec3,
        size: (u32, u32),
        fog: bool,
    ) {
        let uniform = SkyUniform {
            inverse_view_proj: view_proj.inverse().to_cols_array_2d(),
            camera: camera.extend(self.intensity).to_array(),
            fog: [
                1.0 / size.0.max(1) as f32,
                1.0 / size.1.max(1) as f32,
                f32::from(u8::from(fog)),
                self.rotation,
            ],
        };
        queue.write_buffer(&self.sky_uniform, 0, bytemuck::bytes_of(&uniform));
    }

    /// Draws the sky where nothing else is (at the far plane). Call inside the forward pass.
    pub fn draw_sky(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.sky_pipeline);
        pass.set_bind_group(0, &self.sky_bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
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
    skybox: &wgpu::TextureView,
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
                resource: wgpu::BindingResource::TextureView(skybox),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(fog),
            },
        ],
    })
}

fn sky_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    source: &str,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee sky shader"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee sky layout"),
        bind_group_layouts: &[Some(layout)],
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
