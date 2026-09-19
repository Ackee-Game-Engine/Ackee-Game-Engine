//! Reflection probes: a cube map per probe, traced from the voxel clipmap, which smooth
//! surfaces fall back to where a screen-space reflection has nothing to show
//! ([ADR 0031](../../../docs/adr/0031-screen-space-reflections.md)).
//!
//! A probe is a box of influence in the scene. Its cube map is filled by marching the clipmap
//! with [`voxel_trace`](../shaders/common/voxel.wgsl) — 32 × 32 rays a face, against the six
//! passes of the forward renderer a captured probe would cost — so it follows the scene as the
//! light in it changes. One face of one probe is retraced each frame, round robin, except that
//! a probe traces all six the first time it appears, or a scene would open with black mirrors.
//!
//! The Full tier only: without the clipmap there is nothing to trace.

use std::borrow::Cow;

use ackee_core::math::Vec3;
use bytemuck::{Pod, Zeroable};

/// Reflection probes a scene may have. More are ignored, with a warning.
pub const MAX_REFLECTION_PROBES: usize = 8;
/// Texels across a probe's cube face.
pub const REFLECTION_PROBE_SIZE: u32 = 32;
/// Mips a probe's cube map has, from [`REFLECTION_PROBE_SIZE`] down to one texel.
const MIPS: u32 = REFLECTION_PROBE_SIZE.ilog2() + 1;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// A reflection probe as the renderer sees it: where it stands, from its entity's transform,
/// and the box it answers for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedProbe {
    pub position: Vec3,
    /// Half the size of the box it answers for, in meters.
    pub half_extents: Vec3,
    /// How far inside the box's edge the probe fades into whatever is behind it, in meters.
    pub blend: f32,
}

/// The probe shader's preprocessed source.
pub(crate) struct ReflectionShaders<'a> {
    pub probe: &'a str,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct ProbeUniform {
    /// xyz: where the probe stands, w: 1 while it is in use
    position: [f32; 4],
    /// xyz: half the box it answers for, w: the blend distance
    extents: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct FaceUniform {
    /// xyz: where the probe stands, w: its layer
    probe: [f32; 4],
    /// x: the face, y: texels across it, z and w: unused
    face: [u32; 4],
    /// x: how far a ray may travel
    reach: [f32; 4],
}

/// One dispatch: the uniform's offset and how many workgroups it needs.
struct Dispatch {
    offset: u32,
    groups: u32,
    /// The mip this writes, or 0 for the traced face.
    mip: u32,
}

/// The probes' cube maps on the GPU.
pub(crate) struct ReflectionProbes {
    probes: Vec<PlacedProbe>,
    /// What the shading reads: every probe's box, and whether it is in use.
    uniforms: wgpu::Buffer,
    faces: wgpu::Buffer,
    cube: wgpu::Texture,
    /// The cube array the shading samples. The per-mip views the passes write and read live
    /// in the bind groups that use them.
    view: wgpu::TextureView,
    layout: wgpu::BindGroupLayout,
    face_pipeline: wgpu::ComputePipeline,
    mip_pipeline: wgpu::ComputePipeline,
    /// Per mip, the bind group that writes it (the trace writes mip 0).
    groups: Vec<wgpu::BindGroup>,
    dispatches: Vec<Dispatch>,
    /// Which face is retraced next, and which probes have never been traced.
    next: u32,
    traced: [bool; MAX_REFLECTION_PROBES],
}

impl ReflectionProbes {
    pub fn new(
        device: &wgpu::Device,
        shaders: &ReflectionShaders<'_>,
        clipmap: [&wgpu::TextureView; 3],
        clipmap_frame: &wgpu::Buffer,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee reflection probes"),
            size: wgpu::Extent3d {
                width: REFLECTION_PROBE_SIZE,
                height: REFLECTION_PROBE_SIZE,
                depth_or_array_layers: 6 * MAX_REFLECTION_PROBES as u32,
            },
            mip_level_count: MIPS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Tests read a face back.
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = cube.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ackee reflection probes"),
            dimension: Some(wgpu::TextureViewDimension::CubeArray),
            ..Default::default()
        });
        let mip_view = |mip: u32, storage: bool| {
            cube.create_view(&wgpu::TextureViewDescriptor {
                label: Some("ackee reflection probe mip"),
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                base_mip_level: mip,
                mip_level_count: Some(1),
                usage: Some(if storage {
                    wgpu::TextureUsages::STORAGE_BINDING
                } else {
                    wgpu::TextureUsages::TEXTURE_BINDING
                }),
                ..Default::default()
            })
        };
        let mip_views: Vec<_> = (0..MIPS).map(|mip| mip_view(mip, true)).collect();
        let mip_sources: Vec<_> = (0..MIPS).map(|mip| mip_view(mip, false)).collect();
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee reflection probe boxes"),
            size: (size_of::<ProbeUniform>() * MAX_REFLECTION_PROBES) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // One entry per dispatch a frame can make: every face of every probe, and each of
        // its mips after it. A scene's first frame traces them all at once, so this is the
        // product and not the sum: sized as the sum, a second probe in a scene wrote past the
        // end of it.
        let faces = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee reflection probe faces"),
            size: 256 * MIPS as u64 * 6 * MAX_REFLECTION_PROBES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = layout(device);
        let (face_pipeline, mip_pipeline) = pipelines(device, &layout, shaders, cache);
        let groups = (0..MIPS)
            .map(|mip| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee reflection probe"),
                    layout: &layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: clipmap_frame.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(clipmap[0]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(clipmap[2]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &faces,
                                offset: 0,
                                size: wgpu::BufferSize::new(size_of::<FaceUniform>() as u64),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::TextureView(&mip_views[mip as usize]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            // The mip above, which this one is filtered from. Mip 0 is traced
                            // rather than filtered, and binding its own view here would put
                            // the same sub-resource in a dispatch twice, which wgpu refuses;
                            // it takes the smallest mip, which it never writes.
                            resource: wgpu::BindingResource::TextureView(match mip {
                                0 => &mip_sources[MIPS as usize - 1],
                                _ => &mip_sources[mip as usize - 1],
                            }),
                        },
                    ],
                })
            })
            .collect();
        Self {
            probes: Vec::new(),
            uniforms,
            faces,
            cube,
            view,
            layout,
            face_pipeline,
            mip_pipeline,
            groups,
            dispatches: Vec::new(),
            next: 0,
            traced: [false; MAX_REFLECTION_PROBES],
        }
    }

    /// What the shading reads: the probes' boxes and their cube maps.
    pub fn frame_resources(&self) -> (&wgpu::Buffer, &wgpu::TextureView) {
        (&self.uniforms, &self.view)
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ReflectionShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let (face, mip) = pipelines(device, &self.layout, shaders, cache);
        self.face_pipeline = face;
        self.mip_pipeline = mip;
    }

    /// Takes a frame's probes and works out what to trace. A probe traces all six faces the
    /// first time it appears; after that one face of one probe is retraced a frame, so the
    /// cost is flat however many probes a scene has.
    pub fn prepare(&mut self, queue: &wgpu::Queue, probes: &[PlacedProbe], reach: f32) {
        let kept = probes.len().min(MAX_REFLECTION_PROBES);
        if probes.len() > MAX_REFLECTION_PROBES {
            tracing::warn!(
                probes = probes.len(),
                kept,
                "more reflection probes than the renderer holds; the rest are ignored"
            );
        }
        // A probe that moved, or a slot that changed hands, has to be traced again.
        for (slot, probe) in probes[..kept].iter().enumerate() {
            if self.probes.get(slot) != Some(probe) {
                self.traced[slot] = false;
            }
        }
        for slot in kept..MAX_REFLECTION_PROBES {
            self.traced[slot] = false;
        }
        self.probes = probes[..kept].to_vec();
        let mut boxes = [ProbeUniform::default(); MAX_REFLECTION_PROBES];
        for (slot, probe) in self.probes.iter().enumerate() {
            boxes[slot] = ProbeUniform {
                position: [probe.position.x, probe.position.y, probe.position.z, 1.0],
                extents: [
                    probe.half_extents.x.max(0.01),
                    probe.half_extents.y.max(0.01),
                    probe.half_extents.z.max(0.01),
                    probe.blend.max(0.0),
                ],
            };
        }
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&boxes));

        self.dispatches.clear();
        if self.probes.is_empty() {
            return;
        }
        // The faces to trace this frame: every face of a probe that has never been traced,
        // else the next one in the round robin.
        let mut faces: Vec<(usize, u32)> = Vec::new();
        for (slot, _) in self.probes.iter().enumerate() {
            if !self.traced[slot] {
                faces.extend((0..6).map(|face| (slot, face)));
                self.traced[slot] = true;
            }
        }
        if faces.is_empty() {
            let total = self.probes.len() as u32 * 6;
            self.next %= total;
            faces.push(((self.next / 6) as usize, self.next % 6));
            self.next = (self.next + 1) % total;
        }
        let mut entries: Vec<u8> = Vec::new();
        let mut push = |entry: FaceUniform, mip: u32, size: u32| -> Dispatch {
            let offset = entries.len() as u32;
            entries.extend_from_slice(bytemuck::bytes_of(&entry));
            entries.resize(offset as usize + 256, 0);
            Dispatch {
                offset,
                groups: size.div_ceil(8),
                mip,
            }
        };
        for (slot, face) in faces {
            let probe = self.probes[slot];
            let dispatch = push(
                FaceUniform {
                    probe: [
                        probe.position.x,
                        probe.position.y,
                        probe.position.z,
                        slot as f32,
                    ],
                    face: [face, REFLECTION_PROBE_SIZE, 0, 0],
                    reach: [reach, 0.0, 0.0, 0.0],
                },
                0,
                REFLECTION_PROBE_SIZE,
            );
            self.dispatches.push(dispatch);
            // Then filter that face down its mips, so rough surfaces have something to read.
            for mip in 1..MIPS {
                let size = REFLECTION_PROBE_SIZE >> mip;
                let dispatch = push(
                    FaceUniform {
                        probe: [0.0, 0.0, 0.0, slot as f32],
                        face: [face, size, 0, 0],
                        reach: [0.0; 4],
                    },
                    mip,
                    size,
                );
                self.dispatches.push(dispatch);
            }
        }
        queue.write_buffer(&self.faces, 0, &entries);
    }

    /// Records the tracing and filtering of this frame's faces.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.dispatches.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee reflection probes"),
            timestamp_writes: None,
        });
        for dispatch in &self.dispatches {
            let pipeline = match dispatch.mip {
                0 => &self.face_pipeline,
                _ => &self.mip_pipeline,
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &self.groups[dispatch.mip as usize], &[dispatch.offset]);
            pass.dispatch_workgroups(dispatch.groups, dispatch.groups, 1);
        }
    }

    /// The cube array, which the frame graph imports so the passes filling it count as work.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Reads a probe's brightest face back, for tests (blocks on the GPU).
    pub fn face_colour(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        probe: usize,
        face: u32,
    ) -> [f32; 4] {
        let size = REFLECTION_PROBE_SIZE;
        let bytes_per_row = size * 8;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee reflection probe readback"),
            size: u64::from(bytes_per_row * size),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.cube,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: probe as u32 * 6 + face,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(size),
                },
            },
            wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);
        staging.map_async(wgpu::MapMode::Read, .., |_| {});
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the device polls");
        let data = staging.get_mapped_range(..).expect("mapped").to_vec();
        let texels = data.as_chunks::<8>().0;
        let mut total = [0.0f32; 4];
        for texel in texels {
            for (channel, value) in total.iter_mut().enumerate() {
                let at = channel * 2;
                *value += crate::voxel::from_half(u16::from_le_bytes([texel[at], texel[at + 1]]));
            }
        }
        total.map(|channel| channel / texels.len() as f32)
    }
}

fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    let uniform = |binding, dynamic, size| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: compute,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: wgpu::BufferSize::new(size),
        },
        count: None,
    };
    let texture = |binding, dimension| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: compute,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee reflection probes"),
        entries: &[
            uniform(0, false, size_of::<crate::voxel::FrameUniform>() as u64),
            texture(1, wgpu::TextureViewDimension::D3),
            texture(2, wgpu::TextureViewDimension::D3),
            uniform(3, true, size_of::<FaceUniform>() as u64),
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: compute,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                },
                count: None,
            },
            texture(5, wgpu::TextureViewDimension::D2Array),
        ],
    })
}

fn pipelines(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shaders: &ReflectionShaders<'_>,
    cache: Option<&wgpu::PipelineCache>,
) -> (wgpu::ComputePipeline, wgpu::ComputePipeline) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee reflection probes"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shaders.probe)),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee reflection probes"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    let pipeline = |label, entry| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache,
        })
    };
    (
        pipeline("ackee reflection probe face", "cs_face"),
        pipeline("ackee reflection probe mip", "cs_mip"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_probes_cube_has_a_mip_for_every_roughness() {
        // 32 texels down to 1, so a fully rough surface reads one texel a face.
        assert_eq!(MIPS, 6);
        assert_eq!(REFLECTION_PROBE_SIZE >> (MIPS - 1), 1);
    }
}
