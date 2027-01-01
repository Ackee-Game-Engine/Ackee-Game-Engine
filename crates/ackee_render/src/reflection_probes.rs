//! Reflection probes: a cube map per probe, traced from the voxel clipmap, which smooth
//! surfaces fall back to where a screen-space reflection has nothing to show
//! ([ADR 0031](../../../docs/adr/0031-screen-space-reflections.md)).
//!
//! A probe is a box of influence in the scene. Its cube map is filled by marching the clipmap
//! with [`voxel_trace`](../shaders/common/voxel.wgsl) — 64 × 64 rays a face, against the six
//! passes of the forward renderer a captured probe would cost — so it follows the scene as the
//! light in it changes. One face of one probe is retraced each frame, round robin, except that
//! a probe traces all six the first time it appears, or a scene would open with black mirrors.
//!
//! What is traced is not what is shaded from. The rays land in one cube, which is box filtered
//! down its mips; a second cube is then prefiltered from it, a GGX lobe a mip, the way the
//! sky's is cooked on the CPU. The lobe is gathered by direction, across the faces' edges, and
//! a retraced face refilters all six faces of its probe, since a rough lobe on any of them
//! reaches into it.
//!
//! The Full tier only: without the clipmap there is nothing to trace.
//!
//! A scene holds [`MAX_REFLECTION_PROBES`], each a slot of the cube arrays. Past that the ones
//! nearest the camera have the slots, and a probe keeps the slot it has for as long as it stays
//! among them, so walking through a level with more probes than slots retraces one probe as it
//! comes into range rather than every probe after it in the scene's order.

use std::borrow::Cow;

use ackee_core::math::Vec3;
use bytemuck::{Pod, Zeroable};

/// Reflection probes a scene holds at once.
///
/// Eight until Phase 25. A studio's level places them by the room -- a probe per room and
/// corridor, more in a hall of mirrors -- which is tens in a level, where Unity's HDRP keeps
/// sixty-four in view and Unreal a few hundred in its capture array. What a probe costs here
/// is memory: two cube maps of [`REFLECTION_PROBE_SIZE`] texels a face in half floats, the one
/// its rays land in with every mip and the prefiltered one the shading reads, about half a
/// megabyte in all (see [`PROBE_BYTES`]). Thirty-two is sixteen megabytes, and six layers a
/// probe is a hundred and ninety-two of the two hundred and fifty-six array layers every device
/// the Full tier runs on is promised, which is where the cap stops -- forty-two would be the
/// most that fit. The shading walks the slots in use and stops at the first empty one, so a
/// scene with a few probes pays for a few.
///
/// Past it the ones nearest the camera (by the distance to their boxes) are kept, a probe
/// keeping its slot while it stays among them, and the renderer says so once.
pub const MAX_REFLECTION_PROBES: usize = 32;
/// Texels across a probe's cube face.
pub const REFLECTION_PROBE_SIZE: u32 = 64;
/// Texels across a face of the last mip, the one a fully rough surface reads. Not one: the
/// lobe is as wide as it gets by then, but a cube of six texels can only be interpolated
/// between three of them at a time, which shows as facets.
const SMALLEST_MIP_SIZE: u32 = 4;
/// Mips a probe's cube map has, from [`REFLECTION_PROBE_SIZE`] down to four texels a face:
/// roughness 0 to 1 in even steps, as the sky's cube map has them.
pub const REFLECTION_PROBE_MIPS: u32 = (REFLECTION_PROBE_SIZE / SMALLEST_MIP_SIZE).ilog2() + 1;
const MIPS: u32 = REFLECTION_PROBE_MIPS;
/// Mips the traced cube has, which is all of them: the widest lobe's samples each stand for a
/// fifth of a steradian, and read a mip whose texels are that wide.
const TRACED_MIPS: u32 = REFLECTION_PROBE_SIZE.ilog2() + 1;
/// GGX samples a texel of the first prefiltered mip gathers. Each reads the traced cube at the
/// mip as wide as the part of the lobe it stands for, which is what lets this few do.
const FILTER_SAMPLES: u32 = 64;
/// Dispatches a probe can need in one frame: each face traced and taken down its mips, then
/// each mip of all six faces filtered.
const DISPATCHES_PER_PROBE: u64 = 6 * TRACED_MIPS as u64 + MIPS as u64;
/// Bytes between two dispatches' uniforms: the largest alignment a device may ask of a
/// dynamic offset.
const ENTRY_STRIDE: u64 = 256;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// What one probe's slot costs on the GPU, in bytes: the traced cube with every mip and the
/// prefiltered one with [`REFLECTION_PROBE_MIPS`], six faces each, eight bytes a texel.
pub const PROBE_BYTES: u64 = {
    let mut texels = 0u64;
    let mut mip = 0;
    while mip < TRACED_MIPS {
        let size = (REFLECTION_PROBE_SIZE >> mip) as u64;
        texels += size * size;
        if mip < MIPS {
            texels += size * size;
        }
        mip += 1;
    }
    texels * 6 * 8
};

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
    /// x: the face, y: texels across it in the mip being written, z: texels across it in
    /// mip 0, w: GGX samples a texel (the filter only)
    face: [u32; 4],
    /// x: how far a ray may travel (the trace), y: the roughness filtered for, z: the traced
    /// cube's last mip (the filter)
    reach: [f32; 4],
}

/// What a dispatch does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Traces a face into mip 0 of the traced cube.
    Trace,
    /// Box filters a face of the traced cube into this mip.
    Downsample(u32),
    /// Prefilters this mip of all six faces of the cube the shading reads.
    Filter(u32),
}

/// One dispatch: the uniform's offset and how many workgroups it needs.
struct Dispatch {
    offset: u32,
    groups: u32,
    step: Step,
}

/// The probes' cube maps on the GPU.
pub(crate) struct ReflectionProbes {
    probes: Vec<PlacedProbe>,
    /// What the shading reads: every probe's box, and whether it is in use.
    uniforms: wgpu::Buffer,
    faces: wgpu::Buffer,
    /// The prefiltered cubes, which the shading samples. The traced ones they are filtered
    /// from, and the per-mip views the passes write and read, live in the bind groups.
    cube: wgpu::Texture,
    view: wgpu::TextureView,
    layout: wgpu::BindGroupLayout,
    filter_layout: wgpu::BindGroupLayout,
    face_pipeline: wgpu::ComputePipeline,
    mip_pipeline: wgpu::ComputePipeline,
    filter_pipeline: wgpu::ComputePipeline,
    /// Per mip, the bind group that writes it in the traced cube (the trace writes mip 0).
    groups: Vec<wgpu::BindGroup>,
    /// Per mip, the bind group that prefilters it from the traced cube.
    filter_groups: Vec<wgpu::BindGroup>,
    dispatches: Vec<Dispatch>,
    /// Which face is retraced next, and which probes have never been traced.
    next: u32,
    traced: [bool; MAX_REFLECTION_PROBES],
    /// Whether a scene has had more probes than slots, which is said once.
    warned: bool,
}

impl ReflectionProbes {
    pub fn new(
        device: &wgpu::Device,
        shaders: &ReflectionShaders<'_>,
        clipmap: [&wgpu::TextureView; 3],
        clipmap_frame: &wgpu::Buffer,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let texture = |label, mips| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: REFLECTION_PROBE_SIZE,
                    height: REFLECTION_PROBE_SIZE,
                    depth_or_array_layers: 6 * MAX_REFLECTION_PROBES as u32,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    // Tests read a face back.
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let cubes = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("ackee reflection probes"),
                dimension: Some(wgpu::TextureViewDimension::CubeArray),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            })
        };
        let traced = texture("ackee reflection probes, traced", TRACED_MIPS);
        let traced_view = cubes(&traced);
        let cube = texture("ackee reflection probes", MIPS);
        let view = cubes(&cube);
        let mip_view = |texture: &wgpu::Texture, mip: u32, storage: bool| {
            texture.create_view(&wgpu::TextureViewDescriptor {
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
        let mip_views: Vec<_> = (0..TRACED_MIPS)
            .map(|mip| mip_view(&traced, mip, true))
            .collect();
        let mip_sources: Vec<_> = (0..TRACED_MIPS)
            .map(|mip| mip_view(&traced, mip, false))
            .collect();
        let filtered_views: Vec<_> = (0..MIPS).map(|mip| mip_view(&cube, mip, true)).collect();
        // Trilinear, and a cube is sampled across its faces' edges: the filter reads the traced
        // cube by direction, at whatever mip a sample's share of the lobe is as wide as.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee reflection probe filter"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee reflection probe boxes"),
            size: (size_of::<ProbeUniform>() * MAX_REFLECTION_PROBES) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // One entry per dispatch a frame can make. A scene's first frame traces and filters
        // every probe in it at once, so this is the product and not the sum: sized as the sum,
        // a second probe in a scene wrote past the end of it.
        let faces = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee reflection probe faces"),
            size: ENTRY_STRIDE * DISPATCHES_PER_PROBE * MAX_REFLECTION_PROBES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = layout(device);
        let filter_layout = filter_layout(device);
        let (face_pipeline, mip_pipeline, filter_pipeline) =
            pipelines(device, &layout, &filter_layout, shaders, cache);
        let face_uniform = || wgpu::BindGroupEntry {
            binding: 3,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &faces,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<FaceUniform>() as u64),
            }),
        };
        let groups = (0..TRACED_MIPS)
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
                        face_uniform(),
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
                                0 => &mip_sources[TRACED_MIPS as usize - 1],
                                _ => &mip_sources[mip as usize - 1],
                            }),
                        },
                    ],
                })
            })
            .collect();
        let filter_groups = filtered_views
            .iter()
            .map(|filtered| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ackee reflection probe filter"),
                    layout: &filter_layout,
                    entries: &[
                        face_uniform(),
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::TextureView(&traced_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 7,
                            resource: wgpu::BindingResource::Sampler(&sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 8,
                            resource: wgpu::BindingResource::TextureView(filtered),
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
            filter_layout,
            face_pipeline,
            mip_pipeline,
            filter_pipeline,
            groups,
            filter_groups,
            dispatches: Vec::new(),
            next: 0,
            traced: [false; MAX_REFLECTION_PROBES],
            warned: false,
        }
    }

    /// What the shading reads: the probes' boxes and their cube maps.
    pub fn frame_resources(&self) -> (&wgpu::Buffer, &wgpu::TextureView) {
        (&self.uniforms, &self.view)
    }

    /// Whether the shading finds a probe to reflect.
    pub fn any(&self) -> bool {
        !self.probes.is_empty()
    }

    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ReflectionShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let (face, mip, filter) =
            pipelines(device, &self.layout, &self.filter_layout, shaders, cache);
        self.face_pipeline = face;
        self.mip_pipeline = mip;
        self.filter_pipeline = filter;
    }

    /// Takes a frame's probes and works out what to trace. A probe traces all six faces the
    /// first time it appears; after that one face of one probe is retraced a frame, and that
    /// probe refiltered, so the cost is flat however many probes a scene has.
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        probes: &[PlacedProbe],
        camera: Vec3,
        reach: f32,
    ) {
        if probes.len() > MAX_REFLECTION_PROBES && !self.warned {
            self.warned = true;
            tracing::warn!(
                probes = probes.len(),
                limit = MAX_REFLECTION_PROBES,
                "more reflection probes than the renderer holds; the ones nearest the camera \
                 are kept"
            );
        }
        let slots = assign_slots(&self.probes, probes, camera);
        let kept = slots.len();
        // A probe that moved, or a slot that changed hands, has to be traced again.
        for (slot, probe) in slots.iter().enumerate() {
            if self.probes.get(slot) != Some(probe) {
                self.traced[slot] = false;
            }
        }
        self.traced[kept..].fill(false);
        self.probes = slots;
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
        let mut push = |entry: FaceUniform, step: Step, size: u32| -> Dispatch {
            let offset = entries.len() as u32;
            entries.extend_from_slice(bytemuck::bytes_of(&entry));
            entries.resize(offset as usize + ENTRY_STRIDE as usize, 0);
            Dispatch {
                offset,
                groups: size.div_ceil(8),
                step,
            }
        };
        // The probes a face of which is retraced. Each is refiltered whole, since a rough lobe
        // on any of its faces reaches into the one that changed.
        let mut retraced: Vec<usize> = Vec::new();
        for (slot, face) in faces {
            if retraced.last() != Some(&slot) {
                retraced.push(slot);
            }
            let probe = self.probes[slot];
            let dispatch = push(
                FaceUniform {
                    probe: [
                        probe.position.x,
                        probe.position.y,
                        probe.position.z,
                        slot as f32,
                    ],
                    face: [face, REFLECTION_PROBE_SIZE, REFLECTION_PROBE_SIZE, 0],
                    reach: [reach, 0.0, 0.0, 0.0],
                },
                Step::Trace,
                REFLECTION_PROBE_SIZE,
            );
            self.dispatches.push(dispatch);
            // Then take that face down its mips, for the filter's wider samples to read.
            for mip in 1..TRACED_MIPS {
                let size = REFLECTION_PROBE_SIZE >> mip;
                let dispatch = push(
                    FaceUniform {
                        probe: [0.0, 0.0, 0.0, slot as f32],
                        face: [face, size, REFLECTION_PROBE_SIZE, 0],
                        reach: [0.0; 4],
                    },
                    Step::Downsample(mip),
                    size,
                );
                self.dispatches.push(dispatch);
            }
        }
        // Once everything is traced, so a lobe that crosses an edge reads this frame's rays on
        // both sides of it.
        for slot in retraced {
            for mip in 0..MIPS {
                let size = REFLECTION_PROBE_SIZE >> mip;
                let dispatch = push(
                    FaceUniform {
                        probe: [0.0, 0.0, 0.0, slot as f32],
                        face: [0, size, REFLECTION_PROBE_SIZE, filter_samples(mip)],
                        reach: [0.0, mip_roughness(mip), (TRACED_MIPS - 1) as f32, 0.0],
                    },
                    Step::Filter(mip),
                    size,
                );
                self.dispatches.push(dispatch);
            }
        }
        assert!(
            entries.len() as u64 <= self.faces.size(),
            "a frame's probe dispatches fit the buffer sized for them"
        );
        queue.write_buffer(&self.faces, 0, &entries);
    }

    /// Records the tracing and filtering of this frame's faces.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.dispatches.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee reflection probes"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        for dispatch in &self.dispatches {
            let (pipeline, group, depth) = match dispatch.step {
                Step::Trace => (&self.face_pipeline, &self.groups[0], 1),
                Step::Downsample(mip) => (&self.mip_pipeline, &self.groups[mip as usize], 1),
                Step::Filter(mip) => (&self.filter_pipeline, &self.filter_groups[mip as usize], 6),
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[dispatch.offset]);
            pass.dispatch_workgroups(dispatch.groups, dispatch.groups, depth);
        }
    }

    /// The cube array, which the frame graph imports so the passes filling it count as work.
    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Reads a face of a probe's prefiltered cube back at one mip, row by row, for tests
    /// (blocks on the GPU).
    pub fn face_texels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        probe: usize,
        face: u32,
        mip: u32,
    ) -> Vec<[f32; 4]> {
        let size = REFLECTION_PROBE_SIZE >> mip;
        // A small mip's row is narrower than a copy's rows may be.
        let bytes_per_row = (size * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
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
                mip_level: mip,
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
        data.chunks(bytes_per_row as usize)
            .flat_map(|row| row[..size as usize * 8].as_chunks::<8>().0)
            .map(|texel| {
                std::array::from_fn(|channel| {
                    let at = channel * 2;
                    crate::voxel::from_half(u16::from_le_bytes([texel[at], texel[at + 1]]))
                })
            })
            .collect()
    }

    /// A face's mean colour as it was traced, for tests (blocks on the GPU).
    pub fn face_colour(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        probe: usize,
        face: u32,
    ) -> [f32; 4] {
        // Mip 0 of the prefiltered cube is the mirror's: the traced texels as they are.
        let texels = self.face_texels(device, queue, probe, face, 0);
        let mut total = [0.0f32; 4];
        for texel in &texels {
            for (channel, value) in total.iter_mut().enumerate() {
                *value += texel[channel];
            }
        }
        total.map(|channel| channel / texels.len() as f32)
    }
}

/// Which probe has which slot this frame, given who had them last frame.
///
/// Up to [`MAX_REFLECTION_PROBES`] the slots are the scene's own order, as they always were.
/// Past it, the probes nearest the camera by the distance to their boxes are kept; each keeps
/// the slot it had if it had one, and the newcomers take the slots left over in the scene's
/// order. The slots in use are always the first ones, with no gaps, which the shading relies on
/// to stop at the first empty one.
fn assign_slots(
    previous: &[PlacedProbe],
    probes: &[PlacedProbe],
    camera: Vec3,
) -> Vec<PlacedProbe> {
    if probes.len() <= MAX_REFLECTION_PROBES {
        return probes.to_vec();
    }
    let distance = |probe: &PlacedProbe| {
        let outside = ((camera - probe.position).abs() - probe.half_extents).max(Vec3::ZERO);
        outside.length()
    };
    let kept = crate::clustered::nearest_kept(probes, MAX_REFLECTION_PROBES, distance);
    let mut slots: Vec<Option<PlacedProbe>> = vec![None; MAX_REFLECTION_PROBES];
    let mut placed = vec![false; kept.len()];
    // Those that had a slot keep it. Matched by value, so a probe that moved is a newcomer --
    // it has to be retraced anyway.
    for (slot, old) in previous.iter().enumerate().take(MAX_REFLECTION_PROBES) {
        if let Some(i) = (0..kept.len()).find(|&i| !placed[i] && kept[i] == *old) {
            placed[i] = true;
            slots[slot] = Some(*old);
        }
    }
    let mut newcomers = (0..kept.len()).filter(|&i| !placed[i]);
    for slot in slots.iter_mut().filter(|slot| slot.is_none()) {
        *slot = newcomers.next().map(|i| kept[i]);
    }
    slots.into_iter().flatten().collect()
}

/// The roughness a mip of the prefiltered cube is filtered for: 0 to 1 in even steps, which is
/// what `probe_reflection` in lighting.wgsl assumes when it picks a mip.
fn mip_roughness(mip: u32) -> f32 {
    mip as f32 / (MIPS - 1) as f32
}

/// GGX samples a texel of a prefiltered mip gathers. They double a mip up to four times over,
/// while the texels quarter: a wider lobe needs more of them to come out smooth, and costs
/// less however many it takes.
fn filter_samples(mip: u32) -> u32 {
    FILTER_SAMPLES << mip.saturating_sub(1).min(2)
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

/// What the prefilter binds: the dispatch's uniform where the other passes have it, the traced
/// cubes to gather from, and the mip it writes.
fn filter_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let compute = wgpu::ShaderStages::COMPUTE;
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("ackee reflection probe filter"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: compute,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<FaceUniform>() as u64),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: compute,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::CubeArray,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: compute,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: compute,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                },
                count: None,
            },
        ],
    })
}

fn pipelines(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    filter_layout: &wgpu::BindGroupLayout,
    shaders: &ReflectionShaders<'_>,
    cache: Option<&wgpu::PipelineCache>,
) -> (
    wgpu::ComputePipeline,
    wgpu::ComputePipeline,
    wgpu::ComputePipeline,
) {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("ackee reflection probes"),
        source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(shaders.probe)),
    });
    let pipeline_layout = |layout| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee reflection probes"),
            bind_group_layouts: &[Some(layout)],
            immediate_size: 0,
        })
    };
    let (trace_layout, filter_layout) = (pipeline_layout(layout), pipeline_layout(filter_layout));
    let pipeline = |label, entry, layout| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache,
        })
    };
    (
        pipeline("ackee reflection probe face", "cs_face", &trace_layout),
        pipeline("ackee reflection probe mip", "cs_mip", &trace_layout),
        pipeline("ackee reflection probe filter", "cs_filter", &filter_layout),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(x: f32) -> PlacedProbe {
        PlacedProbe {
            position: Vec3::new(x, 0.0, 0.0),
            half_extents: Vec3::splat(0.5),
            blend: 0.1,
        }
    }

    #[test]
    fn up_to_the_cap_the_slots_are_the_scenes_order() {
        let probes: Vec<_> = (0..MAX_REFLECTION_PROBES)
            .map(|i| probe(i as f32))
            .collect();
        assert_eq!(assign_slots(&[], &probes, Vec3::ZERO), probes);
        // Whatever held the slots before.
        let reversed: Vec<_> = probes.iter().rev().copied().collect();
        assert_eq!(assign_slots(&reversed, &probes, Vec3::ZERO), probes);
    }

    #[test]
    fn past_the_cap_the_nearest_are_kept_and_keep_their_slots() {
        let probes: Vec<_> = (0..MAX_REFLECTION_PROBES * 2)
            .map(|i| probe(i as f32 * 2.0))
            .collect();
        // From the start of the row, the first half are the nearest.
        let first = assign_slots(&[], &probes, Vec3::ZERO);
        assert_eq!(first, probes[..MAX_REFLECTION_PROBES]);
        // A step along, the nearest probe behind drops out and the next one ahead comes in: it
        // takes the slot that freed up, and nobody else moves.
        let camera = Vec3::new(2.0 * MAX_REFLECTION_PROBES as f32 / 2.0 + 1.0, 0.0, 0.0);
        let second = assign_slots(&first, &probes, camera);
        assert_eq!(second.len(), MAX_REFLECTION_PROBES);
        let moved = (0..MAX_REFLECTION_PROBES)
            .filter(|&slot| first[slot] != second[slot])
            .count();
        assert!(moved >= 1, "someone came into range");
        for (slot, probe) in second.iter().enumerate() {
            if first.contains(probe) {
                assert_eq!(
                    first[slot], *probe,
                    "a probe kept in range keeps slot {slot}"
                );
            }
        }
        let farthest = |slots: &[PlacedProbe]| {
            slots
                .iter()
                .map(|p| p.position.distance(camera))
                .fold(0.0, f32::max)
        };
        let dropped = probes.iter().filter(|p| !second.contains(p));
        for probe in dropped {
            assert!(probe.position.distance(camera) >= farthest(&second) - 1e-3);
        }
    }

    #[test]
    fn thirty_two_probes_fit_the_array_layers_every_device_has() {
        assert!(
            6 * MAX_REFLECTION_PROBES as u32
                <= wgpu::Limits::downlevel_defaults().max_texture_array_layers
        );
        // About half a megabyte a probe: 262,128 bytes traced and 261,888 prefiltered.
        assert_eq!(PROBE_BYTES, 524_016);
    }

    #[test]
    fn a_probes_cube_has_a_mip_for_every_roughness() {
        // 64 texels down to 4, a mirror's mip to a fully rough surface's.
        assert_eq!(MIPS, 5);
        assert_eq!(REFLECTION_PROBE_SIZE >> (MIPS - 1), SMALLEST_MIP_SIZE);
        assert_eq!(mip_roughness(0), 0.0);
        assert_eq!(mip_roughness(MIPS - 1), 1.0);
    }
}
