//! One skinning pass a frame: blendshapes and joints applied once, on the GPU, into the
//! geometry arena.
//!
//! A vertex shader can deform a skinned mesh, and the renderer's still can — it is the
//! Downlevel tier's only way and the Full tier's fallback. What it cannot do is deform it
//! *once*. A character in a frame with a depth pre-pass, four shadow cascades and two shadowed
//! spot lights is skinned seven times, and a ray cannot read the result of any of them, which
//! is why Phase 16 gave a traced character a posed copy in the arena and a compute pass of its
//! own.
//!
//! This is that pass, generalised. Every skinned draw the frame needs is posed here, into a
//! copy of its mesh in the arena keyed by entity and primitive, and what comes out is an
//! ordinary unskinned mesh: the forward pass draws it, each cascade draws it again, the
//! pre-pass reads it, and the acceleration structure over it is refitted rather than rebuilt.
//! Skinning costs one pass over the vertices rather than one per view.
//!
//! Alongside the copy, the pass writes the positions on their own into one of two small
//! buffers it alternates between. The one it did not write this frame holds last frame's pose,
//! which is where a character's own motion vectors come from: the model matrix says only where
//! it stood. Three floats a vertex rather than a second copy of everything, because that is all
//! the pre-pass asks for and a second copy of a crowd is a hundred megabytes of arena.
//!
//! A crowd is one dispatch. The per-instance numbers — where the copy goes, which palette
//! poses it, which weights shape it — are a table the invocation reads, so a hundred
//! characters sharing a mesh are a hundred entries and one `dispatch_workgroups`.

use std::collections::HashMap;

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::geometry::{ARENA_VERTEX_STRIDE, ArenaRange, GeometryArena};
use crate::gpu_scene::Aabb;
use crate::renderer::GpuMesh;

/// How a vertex is carried by the joints it is bound to.
///
/// Linear blending averages the joint matrices, which is what every real-time skin has done
/// since there were any, and which loses volume where two joints differ by a large rotation: a
/// forearm twisted a half turn pinches to a point, an elbow at a right angle creases. Dual
/// quaternions blend the screw motion between the joints instead, so the section is carried
/// round rather than through. They cost more and cannot carry scale, which is why the choice
/// is the character's rather than the engine's.
///
/// An entity without this component skins linearly, exactly as every character did before.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SkinningMode {
    #[default]
    Linear,
    DualQuaternion,
}

impl ackee_ecs::Component for SkinningMode {}

/// Morph weight slots one entity may drive. The model-level list a
/// [`MorphWeights`](crate::MorphWeights) index refers to is as long as the file's; a file with
/// more shapes than this drives the first of them.
pub const MORPH_WEIGHT_SLOTS: usize = 256;

/// Floats one morph record takes: the weight slot, then the position, normal and tangent
/// deltas. Must match `RECORD_FLOATS` in `skin.wgsl`.
const RECORD_FLOATS: usize = 10;

/// Instances one dispatch may pose. A group past this is split, so a crowd of any size draws.
pub(crate) const MAX_GROUP_INSTANCES: u32 = 4096;

/// What a posed copy is keyed by: the entity, and which draw of its model it is —
/// [`posed_slot`] packs the primitive with the level of detail, because a model crossing
/// between two levels draws both at once and they are different meshes in different poses.
pub(crate) type PosedKey = (Entity, u32);

/// The second half of a [`PosedKey`]: primitive `part` of level `level`.
pub(crate) fn posed_slot(level: usize, part: usize) -> u32 {
    ((level as u32) << 16) | (part as u32 & 0xffff)
}

/// Bytes of the per-dispatch parameters (`SkinGroup` in `skin.wgsl`).
const PARAMS_BYTES: u64 = 16;

/// `flags` in `skin.wgsl`.
const FLAG_SKIN: u32 = 1;
const FLAG_DUAL_QUATERNION: u32 = 2;
const FLAG_MORPH: u32 = 4;

/// One posed copy, as the shader's instance table holds it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
struct SkinInstance {
    source: u32,
    destination: u32,
    palette: u32,
    weights: u32,
    flags: u32,
    _pad: [u32; 3],
}

/// One dispatch: every copy of one mesh in the frame.
struct SkinDispatch {
    group: wgpu::BindGroup,
    /// The dynamic offset of this dispatch's parameters.
    offset: u32,
    workgroups: u32,
}

/// A mesh's blendshapes on the GPU: the deltas as sparse records sorted by vertex, and where
/// each vertex's records begin.
///
/// The file stores them the other way round — a list of moved vertices per target — which is
/// the right shape for reading a file and the wrong one for a shader. A shader has a vertex and
/// wants its deltas; walking every target's index list to find out whether this vertex is in it
/// is the whole table per vertex. So they are turned inside out once, at upload: sorted by
/// vertex, with the target each record belongs to carried in the record. Fifty-two shapes over
/// a face come to a few records for most vertices and none at all for the back of the head.
#[derive(Debug)]
pub(crate) struct MorphTable {
    records: wgpu::Buffer,
    /// Two words a vertex: the first record and how many.
    ranges: wgpu::Buffer,
    /// Records the table holds, for the frame statistic.
    pub count: u32,
    /// The furthest any one target moves a vertex, for the bounds a posed draw is culled by.
    pub displacement: f32,
}

/// Vertices the position buffers start with.
const POSITION_MIN_VERTICES: u32 = 4096;

/// Floats one kept position takes, which is also the stride the pre-pass reads them at.
pub(crate) const POSITION_STRIDE: u64 = 12;

fn create_positions(device: &wgpu::Device, vertices: u32) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("ackee posed positions"),
        size: u64::from(vertices) * POSITION_STRIDE,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
        mapped_at_creation: false,
    })
}

/// Where a joint's vertices are in the bind pose: the sphere containing everything it moves.
///
/// A posed character's bounds cannot be its bind-pose box — an arm raised leaves it — and
/// cannot be recomputed from the posed vertices either, which are on the GPU by the time the
/// CPU wants to cull. So each joint carries the sphere of what it influences, once, at upload;
/// per frame the palette moves the spheres and the union of them is a box conservative enough
/// to cull by and tight enough to be worth culling by.
#[derive(Debug, Clone, Copy)]
pub(crate) struct JointSphere {
    pub centre: Vec3,
    pub radius: f32,
}

/// The bounds of a mesh posed by `palette`, in the model's own space.
///
/// Conservative: every joint's sphere, moved by its matrix and grown by the furthest a
/// blendshape can push a vertex, boxed. A joint nothing is bound to has no sphere and
/// contributes nothing, which is what keeps a hundred helper bones from inflating a face.
pub(crate) fn posed_bounds(
    joints: &[Option<JointSphere>],
    palette: &[Mat4],
    displacement: f32,
) -> Option<Aabb> {
    let mut bounds: Option<Aabb> = None;
    for (index, sphere) in joints.iter().enumerate() {
        let Some(sphere) = sphere else {
            continue;
        };
        let matrix = palette.get(index).copied().unwrap_or(Mat4::IDENTITY);
        let centre = matrix.transform_point3(sphere.centre);
        // The largest a direction can be stretched by, which is what the sphere's radius has
        // to be scaled by for the result still to contain it.
        let scale = [matrix.x_axis, matrix.y_axis, matrix.z_axis]
            .iter()
            .map(|axis| axis.truncate().length())
            .fold(0.0f32, f32::max);
        let radius = sphere.radius * scale + displacement;
        let grown = Aabb {
            min: centre - Vec3::splat(radius),
            max: centre + Vec3::splat(radius),
        };
        bounds = Some(match bounds {
            Some(b) => Aabb {
                min: b.min.min(grown.min),
                max: b.max.max(grown.max),
            },
            None => grown,
        });
    }
    bounds
}

/// Per joint, the sphere containing every vertex it moves.
///
/// A vertex counts for a joint where its weight is above nothing at all: a weight of a
/// thousandth moves a vertex by a thousandth of the joint's motion, and a bound that ignored it
/// would be wrong by exactly that much when the joint swings a long way.
pub(crate) fn joint_spheres(mesh: &ackee_asset::MeshData) -> Vec<Option<JointSphere>> {
    let mut boxes: Vec<Option<Aabb>> = Vec::new();
    let note = |joint: u16, position: Vec3, boxes: &mut Vec<Option<Aabb>>| {
        let index = usize::from(joint);
        if boxes.len() <= index {
            boxes.resize(index + 1, None);
        }
        boxes[index] = Some(match boxes[index] {
            Some(b) => Aabb {
                min: b.min.min(position),
                max: b.max.max(position),
            },
            None => Aabb {
                min: position,
                max: position,
            },
        });
    };
    for (vertex, position) in mesh.positions.iter().enumerate() {
        let position = Vec3::from(*position);
        let sets = [
            (mesh.joints.get(vertex), mesh.weights.get(vertex)),
            (mesh.joints1.get(vertex), mesh.weights1.get(vertex)),
        ];
        for (joints, weights) in sets {
            let (Some(joints), Some(weights)) = (joints, weights) else {
                continue;
            };
            for (joint, weight) in joints.iter().zip(weights) {
                if *weight > 0.0 {
                    note(*joint, position, &mut boxes);
                }
            }
        }
    }
    boxes
        .into_iter()
        .map(|b| {
            b.map(|b| JointSphere {
                centre: (b.min + b.max) * 0.5,
                radius: ((b.max - b.min) * 0.5).length(),
            })
        })
        .collect()
}

/// One vertex moved by one target, on its way to the buffer.
struct MorphRecord {
    vertex: u32,
    /// The model-level weight that drives it.
    slot: u32,
    position: [f32; 3],
    normal: [f32; 3],
    tangent: [f32; 3],
}

/// A mesh's blendshapes, turned inside out and uploaded.
///
/// `slots` gives each of the mesh's targets the model-level weight index it answers to, which
/// is what lets one set of weights on an entity drive the head, the eyelashes and the teeth at
/// once: they are separate primitives with separate target lists, and a name is what they share.
pub(crate) fn upload_morphs(
    device: &wgpu::Device,
    mesh: &ackee_asset::MeshData,
    slots: &[u32],
) -> Option<MorphTable> {
    if mesh.morph_targets.is_empty() {
        return None;
    }
    let vertex_count = mesh.vertex_count();
    // Gathered target by target and then sorted by vertex: what the shader reads is one run
    // per vertex.
    let mut records: Vec<MorphRecord> = Vec::new();
    for (index, target) in mesh.morph_targets.iter().enumerate() {
        let slot = slots.get(index).copied().unwrap_or(index as u32);
        for (at, &vertex) in target.indices.iter().enumerate() {
            if vertex as usize >= vertex_count {
                continue;
            }
            records.push(MorphRecord {
                vertex,
                slot,
                position: target.positions.get(at).copied().unwrap_or_default(),
                normal: target.normals.get(at).copied().unwrap_or_default(),
                tangent: target.tangents.get(at).copied().unwrap_or_default(),
            });
        }
    }
    if records.is_empty() {
        return None;
    }
    // Sorted by vertex and then by slot: the order records are added in is the order the file
    // named the shapes, whatever order the GPU runs them in, so a frame is the same frame
    // every time it is drawn.
    records.sort_unstable_by_key(|record| (record.vertex, record.slot));

    let mut floats: Vec<f32> = Vec::with_capacity(records.len() * RECORD_FLOATS);
    let mut ranges: Vec<u32> = vec![0; vertex_count * 2];
    let mut at = 0usize;
    while at < records.len() {
        let vertex = records[at].vertex as usize;
        let start = at;
        while at < records.len() && records[at].vertex as usize == vertex {
            at += 1;
        }
        ranges[vertex * 2] = start as u32;
        ranges[vertex * 2 + 1] = (at - start) as u32;
    }
    let displacement = records
        .iter()
        .map(|record| Vec3::from(record.position).length())
        .fold(0.0f32, f32::max);
    for record in &records {
        floats.push(f32::from_bits(record.slot));
        floats.extend_from_slice(&record.position);
        floats.extend_from_slice(&record.normal);
        floats.extend_from_slice(&record.tangent);
    }
    use wgpu::util::DeviceExt;
    Some(MorphTable {
        records: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee morph records"),
            contents: bytemuck::cast_slice(&floats),
            usage: wgpu::BufferUsages::STORAGE,
        }),
        ranges: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("ackee morph ranges"),
            contents: bytemuck::cast_slice(&ranges),
            usage: wgpu::BufferUsages::STORAGE,
        }),
        count: records.len() as u32,
        displacement,
    })
}

/// A character's copy of its mesh in the arena.
#[derive(Debug)]
struct PosedCopy {
    /// The mesh it was posed from, so a mesh replaced under the same handle starts over.
    mesh: Handle<GpuMesh>,
    range: ArenaRange,
    /// The last frame the pass actually posed it, which is what says whether the other position
    /// buffer holds a previous pose. Reserving is not posing: a character culled for a frame
    /// and back the next has positions two frames old in there, and a motion vector from those
    /// is a smear across the screen. Its first frame back has no motion instead.
    posed_frame: Option<u64>,
    /// The last frame it was asked for at all, so a character that despawns gives its space
    /// back.
    seen: u64,
}

/// What a frame asks the pass to pose.
pub(crate) struct SkinRequest {
    pub key: PosedKey,
    pub mesh: Handle<GpuMesh>,
    /// The entity's palette, counted in matrices from the start of the skin buffer. `None` for
    /// a mesh that only morphs.
    pub palette: Option<u32>,
    /// The entity's morph weights, counted in floats. `None` where it drives none.
    pub weights: Option<u32>,
    pub mode: SkinningMode,
}

/// Where a posed copy sits: its first vertex in the arena, which is also its first vertex in
/// the position buffers, since those run parallel to the arena's own vertex region.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PosedRange {
    pub current: u32,
    pub vertex_count: u32,
    /// Whether last frame's positions are really there. A copy made this frame reads its own
    /// positions instead, which is no motion rather than the wrong motion.
    pub warm: bool,
}

/// What the pass did this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SkinningCounts {
    pub dispatches: u32,
    pub instances: u32,
    pub morph_records: u32,
    pub posed_bytes: u64,
}

pub(crate) struct SkinningPass {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    /// A stand-in for a buffer a mesh has not got: an unskinned mesh's influences, a mesh
    /// without blendshapes' records. A binding has to be something.
    empty: wgpu::Buffer,
    params: wgpu::Buffer,
    params_stride: u64,
    params_capacity: u32,
    instances: wgpu::Buffer,
    instance_capacity: u32,
    /// This frame's posed positions and last frame's, three floats a vertex at the copy's own
    /// arena index. Which is which alternates with `parity`.
    positions: [wgpu::Buffer; 2],
    /// Vertices the position buffers hold.
    position_capacity: u32,
    parity: usize,
    /// Whether the position buffers were replaced this frame, after the draws had already been
    /// told where last frame pose sat. Nothing is there any more, so everything reads its own
    /// positions instead and the frame has no motion rather than the wrong motion.
    regrown: bool,
    posed: HashMap<PosedKey, PosedCopy>,
    /// This frame's requests, in the order they were made, and which of them are wanted.
    requests: Vec<(SkinRequest, PosedRange)>,
    wanted: std::collections::HashSet<PosedKey>,
    dispatches: Vec<SkinDispatch>,
    counts: SkinningCounts,
    frame: u64,
    /// Whether the arena has run out of room for copies; said once, not once a frame.
    full: bool,
    /// Instances one dispatch may pose. Lowered by a test to force a crowd apart, so that what
    /// one dispatch over a hundred copies draws can be compared with what a hundred do.
    group_limit: u32,
}

impl std::fmt::Debug for SkinningPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkinningPass")
            .field("posed", &self.posed.len())
            .field("counts", &self.counts)
            .finish()
    }
}

impl SkinningPass {
    pub fn new(device: &wgpu::Device, source: &str, cache: Option<&wgpu::PipelineCache>) -> Self {
        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee skinning layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_BYTES),
                    },
                    count: None,
                },
                storage(1, false),
                storage(2, true),
                storage(3, true),
                storage(4, true),
                storage(5, true),
                storage(6, true),
                storage(7, true),
                storage(8, false),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee skinning"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ackee skinning pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("ackee skinning"),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some("cs_skin"),
            compilation_options: Default::default(),
            cache,
        });
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        Self {
            pipeline,
            layout,
            empty: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee skinning placeholder"),
                size: 64,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee skinning parameters"),
                size: PARAMS_BYTES.max(alignment),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            params_stride: PARAMS_BYTES.div_ceil(alignment) * alignment,
            params_capacity: 1,
            instances: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee skinning instances"),
                size: size_of::<SkinInstance>() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            instance_capacity: 1,
            positions: [
                create_positions(device, POSITION_MIN_VERTICES),
                create_positions(device, POSITION_MIN_VERTICES),
            ],
            position_capacity: POSITION_MIN_VERTICES,
            parity: 0,
            regrown: false,
            posed: HashMap::new(),
            requests: Vec::new(),
            wanted: std::collections::HashSet::new(),
            dispatches: Vec::new(),
            counts: SkinningCounts::default(),
            frame: 0,
            full: false,
            group_limit: MAX_GROUP_INSTANCES,
        }
    }

    /// Splits dispatches at `limit` instances rather than at the usual one.
    pub fn set_group_limit(&mut self, limit: u32) {
        self.group_limit = limit.max(1);
    }

    /// Starts a frame: what the last one asked for is forgotten, and the copies it made are
    /// kept until [`SkinningPass::finish`] finds nobody asked for them.
    pub fn begin(&mut self, frame: u64) {
        self.frame = frame;
        self.parity ^= 1;
        self.regrown = false;
        self.requests.clear();
        self.wanted.clear();
        self.dispatches.clear();
        self.counts = SkinningCounts::default();
    }

    /// Reserves a copy for one draw and returns where it sits, or nothing when the arena has
    /// no room left for one. Reserving does not pose: a draw nobody can see is reserved (so
    /// that its space stays its own) and never dispatched.
    ///
    /// A crowd large enough fills the arena, and what it fills it against is not memory but the
    /// largest storage buffer the device will bind — past that the bind group is refused, which
    /// is a validation error rather than a slow frame. So the pass stops handing out copies
    /// before it gets there and says so once; the characters that missed out are skinned in the
    /// vertex shader, as they were before there was a pass.
    pub fn reserve(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        arena: &mut GeometryArena,
        request: SkinRequest,
        source: &ArenaRange,
    ) -> Option<PosedRange> {
        let key = request.key;
        // A mesh replaced under the same handle changes its vertex count, so the copies are
        // made again rather than written past their end.
        let stale = self.posed.get(&key).is_some_and(|posed| {
            posed.mesh != request.mesh || posed.range.vertex_count != source.vertex_count
        });
        if stale && let Some(posed) = self.posed.remove(&key) {
            arena.remove_reserved(posed.range);
        }
        let fresh = !self.posed.contains_key(&key);
        if fresh && !arena.fits_vertices(source.vertex_count) {
            if !self.full {
                self.full = true;
                tracing::warn!(
                    "the geometry arena has no room left for posed characters; the rest of \
                     this crowd is skinned in the vertex shader instead",
                );
            }
            return None;
        }
        let frame = self.frame;
        let copy = self.posed.entry(key).or_insert_with(|| PosedCopy {
            mesh: request.mesh,
            range: arena.reserve(device, queue, source),
            posed_frame: None,
            seen: frame,
        });
        let first_this_frame = fresh || copy.seen != frame;
        copy.seen = frame;
        // A copy posed on the frame before this one has that pose in the other position buffer;
        // anything else has something older, or nothing at all.
        let range = PosedRange {
            current: copy.range.vertex_offset,
            vertex_count: source.vertex_count,
            warm: copy.posed_frame.is_some_and(|posed| posed + 1 == frame),
        };
        if first_this_frame {
            self.requests.push((request, range));
        }
        Some(range)
    }

    /// Says that something this frame reads the copy: the camera, a shadow cascade or the ray
    /// scene. A copy nobody wants costs no dispatch.
    pub fn request(&mut self, key: PosedKey) {
        self.wanted.insert(key);
    }

    /// Lays out this frame's dispatches: one per mesh, covering every copy of it that was
    /// wanted. Copies nobody reserved give their arena space back.
    pub fn finish(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        arena: &mut GeometryArena,
        meshes: &ackee_core::Pool<GpuMesh>,
        palettes: &wgpu::Buffer,
        weights: &wgpu::Buffer,
    ) {
        // Grouped by mesh, keeping the order the frame met them in, so two runs of the same
        // scene lay the table out the same way.
        let mut groups: Vec<(Handle<GpuMesh>, Vec<SkinInstance>)> = Vec::new();
        let mut posed_bytes = 0u64;
        let mut morph_records = 0u32;
        let mut top = 0u32;
        for (request, range) in &self.requests {
            posed_bytes += u64::from(range.vertex_count) * (ARENA_VERTEX_STRIDE + 12);
            top = top.max(range.current + range.vertex_count);
            if !self.wanted.contains(&request.key) {
                continue;
            }
            let Some(mesh) = meshes.get(request.mesh) else {
                continue;
            };
            let Some(source) = mesh.arena() else {
                continue;
            };
            let morphs = mesh.morphs().filter(|_| request.weights.is_some());
            morph_records += morphs.map_or(0, |table| table.count);
            let mut flags = 0;
            if request.palette.is_some() && mesh.skin_buffer().is_some() {
                flags |= FLAG_SKIN;
                if request.mode == SkinningMode::DualQuaternion {
                    flags |= FLAG_DUAL_QUATERNION;
                }
            }
            if morphs.is_some() {
                flags |= FLAG_MORPH;
            }
            if let Some(copy) = self.posed.get_mut(&request.key) {
                copy.posed_frame = Some(self.frame);
            }
            let instance = SkinInstance {
                source: source.vertex_offset,
                destination: range.current,
                palette: request.palette.unwrap_or(0),
                weights: request.weights.unwrap_or(0),
                flags,
                _pad: [0; 3],
            };
            match groups.iter_mut().find(|(mesh, _)| *mesh == request.mesh) {
                Some((_, instances)) => instances.push(instance),
                None => groups.push((request.mesh, vec![instance])),
            }
        }
        // Copies nobody reserved are gone with the characters that had them.
        let frame = self.frame;
        let stale: Vec<PosedKey> = self
            .posed
            .iter()
            .filter(|(_, copy)| copy.seen != frame)
            .map(|(key, _)| *key)
            .collect();
        for key in stale {
            if let Some(copy) = self.posed.remove(&key) {
                arena.remove_reserved(copy.range);
            }
        }
        // The position buffers run parallel to the arena's vertex region, so they have to reach
        // as far as the furthest copy. Growing them loses last frame's poses, which is one frame
        // of no motion for everything: better than a frame of motion vectors read out of a
        // buffer that has been replaced.
        if top > self.position_capacity {
            self.position_capacity = top.next_power_of_two();
            self.positions = [
                create_positions(device, self.position_capacity),
                create_positions(device, self.position_capacity),
            ];
            self.regrown = true;
            self.posed
                .values_mut()
                .for_each(|copy| copy.posed_frame = None);
        }

        let table: Vec<SkinInstance> = groups
            .iter()
            .flat_map(|(_, instances)| instances.iter().copied())
            .collect();
        self.counts = SkinningCounts {
            dispatches: 0,
            instances: table.len() as u32,
            morph_records,
            posed_bytes,
        };
        if table.is_empty() {
            return;
        }
        if table.len() as u32 > self.instance_capacity {
            self.instance_capacity = (table.len() as u32).next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee skinning instances"),
                size: u64::from(self.instance_capacity) * size_of::<SkinInstance>() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&table));

        // One dispatch per mesh, split where a group is larger than a dispatch may be.
        let mut chunks: Vec<(Handle<GpuMesh>, u32, u32)> = Vec::new();
        let mut first = 0u32;
        for (mesh, instances) in &groups {
            let mut left = instances.len() as u32;
            let mut at = first;
            while left > 0 {
                let take = left.min(self.group_limit);
                chunks.push((*mesh, at, take));
                at += take;
                left -= take;
            }
            first += instances.len() as u32;
        }
        let needed = chunks.len() as u32;
        if needed > self.params_capacity {
            self.params_capacity = needed.next_power_of_two();
            self.params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee skinning parameters"),
                size: u64::from(self.params_capacity) * self.params_stride,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        for (index, (handle, first, count)) in chunks.iter().enumerate() {
            let Some(mesh) = meshes.get(*handle) else {
                continue;
            };
            let vertices = mesh.arena().map_or(0, |range| range.vertex_count);
            if vertices == 0 {
                continue;
            }
            let offset = index as u64 * self.params_stride;
            queue.write_buffer(
                &self.params,
                offset,
                bytemuck::bytes_of(&[*first, vertices, *count, 0u32]),
            );
            let morphs = mesh.morphs();
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee skinning group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.params,
                            offset: 0,
                            size: wgpu::BufferSize::new(PARAMS_BYTES),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: arena.vertex_buffer().as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: self.instances.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: palettes.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: weights.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: mesh
                            .skin_buffer()
                            .unwrap_or(&self.empty)
                            .as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: morphs
                            .map_or(&self.empty, |table| &table.records)
                            .as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: morphs
                            .map_or(&self.empty, |table| &table.ranges)
                            .as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: self.positions[self.parity].as_entire_binding(),
                    },
                ],
            });
            self.dispatches.push(SkinDispatch {
                group,
                offset: u32::try_from(offset).expect("the parameter buffer is small"),
                workgroups: (vertices * count).div_ceil(64),
            });
        }
        self.counts.dispatches = self.dispatches.len() as u32;
    }

    /// Where this frame's positions are, which is what cloth overwrites its own vertices in:
    /// a cape that flutters has to say so here or its motion vectors are the body's alone.
    pub fn current_positions(&self) -> &wgpu::Buffer {
        &self.positions[self.parity]
    }

    /// Where last frame's positions are, for a draw that has them and for one that does not:
    /// a copy first met this frame reads its own, which is no motion rather than wrong motion.
    pub fn previous_positions(&self, warm: bool) -> &wgpu::Buffer {
        let previous = warm && !self.regrown;
        &self.positions[if previous {
            self.parity ^ 1
        } else {
            self.parity
        }]
    }

    /// Where one draw's copy sits, for a test that wants to read the vertices back. Nothing
    /// in a browser reads its own geometry back, which is why this is not built there.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn posed_range(&self, key: PosedKey) -> Option<PosedRange> {
        let copy = self.posed.get(&key)?;
        Some(PosedRange {
            current: copy.range.vertex_offset,
            vertex_count: copy.range.vertex_count,
            warm: copy
                .posed_frame
                .is_some_and(|posed| posed + 1 == self.frame),
        })
    }

    pub fn counts(&self) -> SkinningCounts {
        self.counts
    }

    pub fn is_empty(&self) -> bool {
        self.dispatches.is_empty()
    }

    /// The frame's one skinning pass.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.dispatches.is_empty() {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee skinning"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pipeline);
        for dispatch in &self.dispatches {
            pass.set_bind_group(0, &dispatch.group, &[dispatch.offset]);
            pass.dispatch_workgroups(dispatch.workgroups, 1, 1);
        }
    }
}
