//! The cloth passes: one compute dispatch a garment on the Full tier, and a dynamic vertex
//! buffer for the positions an engine steps itself.
//!
//! Cloth sits between the skinning pass and everything else, and that position is the whole
//! reason it is cheap. The skinning pass has just written this frame's skinned mesh into a copy
//! in the geometry arena; the cloth dispatch reads the copy for the positions it is pinned and
//! leashed to, solves, and writes the result back into the same copy. From there nothing else
//! in the renderer has to learn what cloth is: the forward pass draws the copy, each shadow
//! cascade draws it again, the depth pre-pass reads it, the acceleration structure is refitted
//! over it, and the motion vectors come out of the kept positions the dispatch also overwrote.
//! A cape is skinning that moved further.
//!
//! The Downlevel tier has no compute pass and no arena to pose into, so it takes the other path:
//! the engine steps `ackee_anim::xpbd::ClothSim` on the CPU, hands the world-space particles in,
//! and the renderer writes them -- with the normals rebuilt around them -- into a vertex buffer
//! of that entity's own, which the draw binds instead of the mesh's. That path repeats bit for
//! bit, which is what the simulation report hashes, so it is also what a deterministic replay
//! uses on the Full tier: supplied positions beat the renderer's own simulation everywhere.

use std::collections::HashMap;
use std::sync::Arc;

use ackee_core::Handle;
use ackee_core::math::{Mat4, Vec3};
use ackee_ecs::Entity;
use bytemuck::{Pod, Zeroable};

use crate::cloth::{ClothCapsule, ClothRenderer, ClothStats, ClothTopology, MAX_CLOTH_CAPSULES};
use crate::gpu_scene::Aabb;
use crate::renderer::GpuMesh;
use crate::skinning::PosedRange;

/// Particles one bucket of the self-collision hash holds, plus its count. `BUCKET` in the
/// shader.
const BUCKET_WORDS: u32 = 9;

/// `flags` in `cloth_sim.wgsl`.
const FLAG_RESET: u32 = 1;
const FLAG_SELF_COLLISION: u32 = 2;

/// Stiffness in `[0, 1]` as a compliance, exactly as `ackee_anim::xpbd` maps it: 1 is rigid,
/// and each step down is ten times softer.
fn compliance(stiffness: f32) -> f32 {
    let stiffness = stiffness.clamp(0.0, 1.0);
    if stiffness >= 1.0 {
        0.0
    } else {
        1e-7 * 10f32.powf((1.0 - stiffness) * 5.0)
    }
}

/// What the dispatch is told, capsules and all. `ClothSim` in `cloth_sim.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct SimUniform {
    model: [[f32; 4]; 4],
    inverse_model: [[f32; 4]; 4],
    gravity: [f32; 4],
    wind: [f32; 4],
    step: [f32; 4],
    solve: [f32; 4],
    material: [f32; 4],
    gust: [f32; 4],
    counts: [u32; 4],
    offsets: [u32; 4],
    offsets2: [u32; 4],
    hash: [u32; 4],
    capsules: [[f32; 4]; MAX_CLOTH_CAPSULES * 2],
    /// The wind volume's window (Phase 53d): zero for none.
    wind_volume: [f32; 4],
}

impl Default for SimUniform {
    fn default() -> Self {
        Self {
            model: Mat4::IDENTITY.to_cols_array_2d(),
            inverse_model: Mat4::IDENTITY.to_cols_array_2d(),
            gravity: [0.0; 4],
            wind: [0.0; 4],
            step: [0.0; 4],
            solve: [0.0; 4],
            material: [0.0; 4],
            gust: [0.0; 4],
            counts: [0; 4],
            offsets: [0; 4],
            offsets2: [0; 4],
            hash: [1, 0, 0, 0],
            wind_volume: [0.0; 4],
            capsules: [[0.0; 4]; MAX_CLOTH_CAPSULES * 2],
        }
    }
}

/// One painted mesh, ready for both paths.
///
/// Held by the [`GpuMesh`] and shared by every entity wearing it: two characters in one cape are
/// two simulations over one topology, exactly as two heads in one bob are two simulations over
/// one groom.
#[derive(Debug, Clone)]
pub(crate) struct ClothMesh {
    pub topology: Arc<ClothTopology>,
    /// The mesh's vertices as they were uploaded, [`ARENA_VERTEX_FLOATS`] floats each. Kept
    /// because the Downlevel path rewrites positions and normals into a copy of them and has
    /// nowhere else to read the rest from.
    ///
    /// [`ARENA_VERTEX_FLOATS`]: crate::geometry::ARENA_VERTEX_FLOATS
    pub vertices: Vec<f32>,
    /// The flattened topology and the constraints on the GPU. `None` on a tier with no compute
    /// pass, where nothing would read them.
    gpu: Option<ClothMeshGpu>,
}

#[derive(Debug, Clone)]
struct ClothMeshGpu {
    topology: wgpu::Buffer,
    constraints: wgpu::Buffer,
    /// Where each array starts in `topology`, in words: weld, particle table, colour offsets,
    /// incident offsets, incident list, triangles, paint.
    offsets: [u32; 7],
}

impl ClothMesh {
    pub fn particle_count(&self) -> u32 {
        self.topology.particle_count()
    }
}

/// Flattens a topology into the one word array the shader reads it through, and uploads it.
///
/// One buffer rather than six because a compute stage is promised eight storage bindings and
/// this pass wanted nine: the arena, the topology, the constraints, the positions, the previous
/// positions, the scratch, the kept positions and the self-collision hash is exactly eight.
pub(crate) fn upload_cloth(
    device: &wgpu::Device,
    topology: Arc<ClothTopology>,
    vertices: Vec<f32>,
    compute: bool,
) -> ClothMesh {
    let gpu = compute.then(|| {
        use wgpu::util::DeviceExt;
        let mut words: Vec<u32> = Vec::new();
        let mut offsets = [0u32; 7];
        let mut push = |slot: usize, values: &[u32], words: &mut Vec<u32>| {
            offsets[slot] = words.len() as u32;
            words.extend_from_slice(values);
        };
        push(0, &topology.weld, &mut words);
        push(1, &topology.vertices, &mut words);
        push(2, &topology.colours, &mut words);
        push(3, &topology.incident_offsets, &mut words);
        push(4, &topology.incident, &mut words);
        let triangles: Vec<u32> = topology.triangles.iter().flatten().copied().collect();
        push(5, &triangles, &mut words);
        let paint: Vec<u32> = topology.paint.iter().map(|w| w.to_bits()).collect();
        push(6, &paint, &mut words);

        let constraints: Vec<u32> = topology
            .constraints
            .iter()
            .flat_map(|constraint| {
                [
                    constraint.a,
                    constraint.b,
                    constraint.rest.to_bits(),
                    u32::from(constraint.bending),
                ]
            })
            .collect();
        ClothMeshGpu {
            topology: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ackee cloth topology"),
                contents: bytemuck::cast_slice(&words),
                usage: wgpu::BufferUsages::STORAGE,
            }),
            constraints: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("ackee cloth constraints"),
                contents: bytemuck::cast_slice(&constraints),
                usage: wgpu::BufferUsages::STORAGE,
            }),
            offsets,
        }
    });
    ClothMesh {
        topology,
        vertices,
        gpu,
    }
}

/// One garment in this frame, as the renderer hands it over.
pub(crate) struct ClothEntry<'w> {
    pub entity: Entity,
    /// Which draw of the model it is, the way [`crate::skinning::posed_slot`] packs it.
    pub slot: u32,
    pub cloth: &'w ClothRenderer,
    pub mesh: Handle<GpuMesh>,
    pub model: Mat4,
    /// The capsules it collides with, already in world space.
    pub capsules: Vec<ClothCapsule>,
    /// Where the skinning pass posed it, which is what the dispatch reads and writes.
    pub posed: PosedRange,
}

/// One entity's own state: where its particles are, where they were, and the scratch the solve
/// works in.
struct ClothInstance {
    positions: wgpu::Buffer,
    previous: wgpu::Buffer,
    scratch: wgpu::Buffer,
    grid: wgpu::Buffer,
    params: wgpu::Buffer,
    /// Particles the buffers hold, so a mesh replaced under the same handle starts over.
    capacity: u32,
    buckets: u32,
    /// Whether anything has been written into them yet.
    started: bool,
    /// Where the entity stood at the last step, which is what a teleport is measured against.
    previous_origin: Vec3,
    /// How long the simulation has run, for the gust.
    time: f32,
    seen: u64,
}

/// One dispatch, laid out before the graph records it.
struct ClothDispatch {
    group: wgpu::BindGroup,
}

pub(crate) struct ClothGpu {
    pipeline: Option<wgpu::ComputePipeline>,
    layout: wgpu::BindGroupLayout,
    /// The wind volume and its window this frame (Phase 53d).
    wind_volume: (wgpu::TextureView, [f32; 4]),
    live: HashMap<(Entity, u32), ClothInstance>,
    dispatches: Vec<ClothDispatch>,
    stats: ClothStats,
    frame: u64,
}

impl std::fmt::Debug for ClothGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClothGpu")
            .field("live", &self.live.len())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

/// The camera-independent numbers one cloth frame is stepped with.
pub(crate) struct ClothFrameInputs {
    pub frame: u64,
    /// The step the simulation advances by, in seconds.
    pub delta: f32,
}

fn storage_entry(binding: u32, read_only: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

impl ClothGpu {
    /// The wind volume's view and this frame's window (Phase 53d).
    pub(crate) fn set_wind_volume(&mut self, view: &wgpu::TextureView, window: [f32; 4]) {
        self.wind_volume = (view.clone(), window);
    }

    pub fn new(
        device: &wgpu::Device,
        source: &str,
        compute: bool,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ackee cloth layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                storage_entry(1, false),
                storage_entry(2, true),
                storage_entry(3, true),
                storage_entry(4, false),
                storage_entry(5, false),
                storage_entry(6, false),
                storage_entry(7, false),
                storage_entry(8, false),
                // The wind round the camera (Phase 53d).
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline = compute.then(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("ackee cloth"),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("ackee cloth pipeline layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("ackee cloth"),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some("cs_cloth"),
                compilation_options: Default::default(),
                cache,
            })
        });
        Self {
            pipeline,
            layout,
            wind_volume: (crate::wind_volume::still_air(device), [0.0; 4]),
            live: HashMap::new(),
            dispatches: Vec::new(),
            stats: ClothStats::default(),
            frame: 0,
        }
    }

    pub fn stats(&self) -> ClothStats {
        self.stats
    }

    pub fn is_empty(&self) -> bool {
        self.dispatches.is_empty()
    }

    /// Whether this renderer can step cloth at all, which is the Full tier's compute pass and
    /// nothing else.
    pub fn simulates(&self) -> bool {
        self.pipeline.is_some()
    }

    /// Lays out this frame's dispatches: one per garment, over the copies the skinning pass has
    /// just written.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        inputs: &ClothFrameInputs,
        entries: &[ClothEntry<'_>],
        meshes: &crate::shared_pool::PoolSnapshot<GpuMesh>,
        arena: &wgpu::Buffer,
        kept: &wgpu::Buffer,
    ) {
        self.frame = inputs.frame;
        self.dispatches.clear();
        self.stats = ClothStats::default();
        // A tier with no compute pass steps no cloth, whatever a garment asked for: the
        // engine's own simulation is the path there, and it goes through `ClothCpu`.
        if self.pipeline.is_none() {
            self.retire();
            return;
        }
        for entry in entries {
            let Some(cloth) = meshes.get(entry.mesh).and_then(|mesh| mesh.cloth()) else {
                continue;
            };
            let Some(gpu) = cloth.gpu.as_ref() else {
                continue;
            };
            let particles = cloth.particle_count();
            if particles == 0 || entry.cloth.blend <= 0.0 {
                continue;
            }
            let key = (entry.entity, entry.slot);
            let origin = entry.model.w_axis.truncate();
            let stale = self
                .live
                .get(&key)
                .is_some_and(|instance| instance.capacity != particles);
            if stale {
                self.live.remove(&key);
            }
            let fresh = !self.live.contains_key(&key);
            if fresh {
                let instance = self.build_instance(device, particles);
                self.live.insert(key, instance);
            }
            let instance = self.live.get_mut(&key).expect("inserted above");
            // A teleport: the character is somewhere else, and a cloth dragged there from where
            // it was would cross the room at a hundred metres a second. It is put where skinning
            // has it instead, at rest.
            let jumped = instance.started
                && entry.cloth.params.teleport_distance > 0.0
                && instance.previous_origin.distance(origin) > entry.cloth.params.teleport_distance;
            let reset = !instance.started || entry.cloth.reset || jumped;
            instance.previous_origin = origin;
            instance.started = true;
            instance.seen = inputs.frame;
            instance.time += inputs.delta;
            let params = &entry.cloth.params;
            let mut flags = 0;
            if reset {
                flags |= FLAG_RESET;
                instance.time = 0.0;
            }
            if params.self_collision {
                flags |= FLAG_SELF_COLLISION;
            }
            let scale = model_scale(&entry.model);
            let mut uniform = SimUniform {
                model: entry.model.to_cols_array_2d(),
                inverse_model: entry.model.inverse().to_cols_array_2d(),
                gravity: [
                    params.gravity.x,
                    params.gravity.y,
                    params.gravity.z,
                    inputs.delta,
                ],
                wind: [
                    entry.cloth.wind.x,
                    entry.cloth.wind.y,
                    entry.cloth.wind.z,
                    params.wind.max(0.0),
                ],
                step: [
                    params.damping,
                    params.substeps.max(1) as f32,
                    params.iterations.max(1) as f32,
                    entry.cloth.blend.clamp(0.0, 1.0),
                ],
                solve: [
                    params.collision_margin,
                    params.friction,
                    particles as f32,
                    entry.capsules.len().min(MAX_CLOTH_CAPSULES) as f32,
                ],
                material: [
                    compliance(params.stiffness),
                    compliance(params.bending * 0.5),
                    // An infinite leash is a free-standing flag; the shader compares against a
                    // finite bound rather than testing for infinity.
                    match params.max_distance.is_finite() {
                        true => params.max_distance.max(0.0) * scale,
                        false => f32::MAX,
                    },
                    scale,
                ],
                gust: [
                    params.seed as f32,
                    instance.time,
                    // Never wider than half the shortest edge, or self-collision would fight the
                    // distance constraints it sits beside and the cloth would buzz.
                    params
                        .self_collision_distance
                        .clamp(0.0, cloth.topology.shortest_edge * 0.5)
                        * scale,
                    (cloth.topology.shortest_edge * scale).max(1e-4),
                ],
                counts: [
                    entry.posed.vertex_count.min(cloth.topology.vertex_count),
                    cloth.topology.triangles.len() as u32,
                    cloth.topology.colours.len().saturating_sub(1) as u32,
                    flags,
                ],
                offsets: [
                    gpu.offsets[0],
                    gpu.offsets[1],
                    gpu.offsets[2],
                    gpu.offsets[3],
                ],
                offsets2: [
                    gpu.offsets[4],
                    gpu.offsets[5],
                    gpu.offsets[6],
                    entry.posed.current,
                ],
                hash: [instance.buckets, entry.posed.current, 0, 0],
                wind_volume: self.wind_volume.1,
                ..Default::default()
            };
            for (slot, capsule) in entry.capsules.iter().take(MAX_CLOTH_CAPSULES).enumerate() {
                uniform.capsules[slot * 2] =
                    [capsule.a.x, capsule.a.y, capsule.a.z, capsule.radius];
                uniform.capsules[slot * 2 + 1] = [capsule.b.x, capsule.b.y, capsule.b.z, 0.0];
            }
            queue.write_buffer(&instance.params, 0, bytemuck::bytes_of(&uniform));

            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ackee cloth"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: instance.params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: arena.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: gpu.topology.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: gpu.constraints.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: instance.positions.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: instance.previous.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: instance.scratch.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: kept.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: instance.grid.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: wgpu::BindingResource::TextureView(&self.wind_volume.0),
                    },
                ],
            });
            self.dispatches.push(ClothDispatch { group });
            self.stats.cloths += 1;
            self.stats.simulated += particles;
            self.stats.sweeps += (cloth.topology.colours.len().saturating_sub(1) as u32)
                * params.iterations.max(1)
                * params.substeps.max(1);
        }
        self.stats.compute = !self.dispatches.is_empty();
        self.retire();
    }

    fn build_instance(&self, device: &wgpu::Device, particles: u32) -> ClothInstance {
        let particle_buffer = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: u64::from(particles.max(1)) * 16,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })
        };
        // Twice the particles, rounded up: a load factor of a half is where a hash of this shape
        // stops losing contacts to a full bucket.
        let buckets = (particles.max(1) * 2).next_power_of_two();
        ClothInstance {
            positions: particle_buffer("ackee cloth positions"),
            previous: particle_buffer("ackee cloth positions (last step)"),
            scratch: particle_buffer("ackee cloth scratch"),
            grid: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee cloth self-collision hash"),
                size: u64::from(buckets) * u64::from(BUCKET_WORDS) * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee cloth parameters"),
                size: size_of::<SimUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            capacity: particles,
            buckets,
            started: false,
            previous_origin: Vec3::ZERO,
            time: 0.0,
            seen: 0,
        }
    }

    /// Forgets what nothing asked for, so a character that despawns gives its buffers back.
    fn retire(&mut self) {
        let frame = self.frame;
        self.live.retain(|_, instance| instance.seen + 8 >= frame);
    }

    /// The frame's cloth: one dispatch a garment, each of them a single workgroup that solves
    /// the whole of it.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let Some(pipeline) = self
            .pipeline
            .as_ref()
            .filter(|_| !self.dispatches.is_empty())
        else {
            return;
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("ackee cloth"),
            timestamp_writes: crate::gpu_timing::stamp().compute(),
        });
        pass.set_pipeline(pipeline);
        for dispatch in &self.dispatches {
            pass.set_bind_group(0, &dispatch.group, &[]);
            // One workgroup, however large the garment. The solve is a sequence of sweeps with
            // a barrier between them, and a barrier reaches no further than a workgroup: a
            // second one would be two halves of a cloth correcting each other out of order.
            // The threads loop over the particles instead.
            pass.dispatch_workgroups(1, 1, 1);
        }
    }

    /// One garment's particles, read back out of the solver's own buffer.
    ///
    /// Waits for the GPU, which is why it is here for the tests and not for a game. Not built
    /// for browsers, which cannot wait for a buffer to map.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read_particles(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity: Entity,
        slot: u32,
    ) -> Option<Vec<Vec3>> {
        let instance = self.live.get(&(entity, slot))?;
        let bytes = u64::from(instance.capacity) * 16;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee cloth readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ackee cloth readback"),
        });
        encoder.copy_buffer_to_buffer(&instance.positions, 0, &staging, 0, bytes);
        queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let view = staging.slice(..).get_mapped_range().ok()?;
        let floats: &[f32] = bytemuck::cast_slice(&view);
        let particles = floats
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| Vec3::new(p[0], p[1], p[2]))
            .collect();
        drop(view);
        staging.unmap();
        Some(particles)
    }
}

/// The path an engine's own simulation takes: a vertex buffer of this entity's own, rewritten
/// each frame from the particles it handed in.
///
/// It is the Downlevel tier's only path and the deterministic one everywhere, so it is written
/// to be exactly reproducible: the positions arrive already stepped, the normals are the same
/// area-weighted sum the compute shader makes, and nothing here reads a clock or a frame number.
///
/// This half is only the registry -- which entity has a copy of which mesh, and what has gone
/// stale. Making the copy needs the renderer's mesh pool, which is the renderer's, so the
/// renderer does that part and this keeps the book.
#[derive(Debug, Default)]
pub(crate) struct ClothCpu {
    live: HashMap<(Entity, u32), CpuInstance>,
    /// Meshes whose particle count is past what this tier will carry, said once each.
    warned: std::collections::HashSet<u64>,
    stats: ClothStats,
    frame: u64,
}

#[derive(Debug)]
struct CpuInstance {
    /// The mesh the draw is swapped for: the source mesh with a vertex buffer of its own.
    mesh: Handle<GpuMesh>,
    /// Which mesh it was cloned from, so a model swapped under one entity starts over.
    source: Handle<GpuMesh>,
    seen: u64,
}

impl ClothCpu {
    pub fn stats(&self) -> ClothStats {
        self.stats
    }

    pub fn begin(&mut self, frame: u64) {
        self.frame = frame;
        self.stats = ClothStats::default();
    }

    /// The copy this entity's garment already has, where it is a copy of the same source.
    pub fn copy_of(
        &self,
        entity: Entity,
        slot: u32,
        source: Handle<GpuMesh>,
    ) -> Option<Handle<GpuMesh>> {
        self.live
            .get(&(entity, slot))
            .filter(|instance| instance.source == source)
            .map(|instance| instance.mesh)
    }

    /// Records a copy the renderer has just made, dropping whatever was there for a source that
    /// has changed.
    pub fn insert(
        &mut self,
        entity: Entity,
        slot: u32,
        source: Handle<GpuMesh>,
        mesh: Handle<GpuMesh>,
    ) {
        self.live.insert(
            (entity, slot),
            CpuInstance {
                mesh,
                source,
                seen: self.frame,
            },
        );
    }

    /// Says that this frame drew the copy, and counts it.
    pub fn touch(&mut self, entity: Entity, slot: u32, particles: u32) {
        if let Some(instance) = self.live.get_mut(&(entity, slot)) {
            instance.seen = self.frame;
        }
        self.stats.cloths += 1;
        self.stats.supplied += particles;
    }

    /// Whether this is the first time anything has complained about `mesh`.
    pub fn warn_once(&mut self, mesh: Handle<GpuMesh>) -> bool {
        self.warned.insert(mesh.to_bits())
    }

    /// Copies whose entity has gone, so the renderer can drop them from its pool.
    pub fn retire(&mut self) -> Vec<Handle<GpuMesh>> {
        let frame = self.frame;
        let mut dropped = Vec::new();
        self.live.retain(|_, instance| {
            let kept = instance.seen + 8 >= frame;
            if !kept {
                dropped.push(instance.mesh);
            }
            kept
        });
        dropped
    }
}

/// The buffers the CPU path reuses between garments and between frames, so a cape costs no
/// allocation a frame.
#[derive(Debug, Default)]
pub(crate) struct ClothCpuScratch {
    local: Vec<Vec3>,
    normals: Vec<Vec3>,
    vertices: Vec<f32>,
}

impl ClothCpuScratch {
    pub fn vertices(&self) -> &[f32] {
        &self.vertices
    }
}

/// Rewrites one garment's vertices from the particles an engine handed in, and says what box
/// they came to.
///
/// World space in, object space out: the draw still carries the model matrix, exactly as a
/// posed copy does. Every render vertex of a welded particle takes the same position and the
/// same normal, which is why a seam cannot open however the cloth folds.
pub(crate) fn write_cloth_vertices(
    cloth: &ClothMesh,
    positions: &[Vec3],
    model: Mat4,
    scratch: &mut ClothCpuScratch,
) -> Aabb {
    let topology = &cloth.topology;
    let particles = topology.particle_count() as usize;
    let inverse = model.inverse();
    scratch.local.clear();
    scratch.local.extend(
        (0..particles).map(|particle| match positions.get(particle) {
            Some(point) if point.is_finite() => inverse.transform_point3(*point),
            // A list left over from another garment, or a particle the simulation lost: where
            // the mesh was authored, which is a stiff cape rather than a hole in one.
            _ => topology.rest[particle],
        }),
    );
    crate::cloth::particle_normals(topology, &scratch.local, &mut scratch.normals);

    scratch.vertices.clear();
    scratch.vertices.extend_from_slice(&cloth.vertices);
    let floats = crate::geometry::ARENA_VERTEX_FLOATS as usize;
    let mut bounds: Option<Aabb> = None;
    for (vertex, &particle) in topology.weld.iter().enumerate() {
        let base = vertex * floats;
        if base + floats > scratch.vertices.len() || particle as usize >= particles {
            break;
        }
        let position = scratch.local[particle as usize];
        scratch.vertices[base] = position.x;
        scratch.vertices[base + 1] = position.y;
        scratch.vertices[base + 2] = position.z;
        // Kept at the length the mesh was uploaded with: everything downstream normalizes after
        // interpolating, and a normal of a different length would be a difference between the
        // two paths for nothing.
        let authored = Vec3::new(
            cloth.vertices[base + 3],
            cloth.vertices[base + 4],
            cloth.vertices[base + 5],
        );
        let length = authored.length();
        let normal = scratch.normals[particle as usize] * if length > 1e-12 { length } else { 1.0 };
        scratch.vertices[base + 3] = normal.x;
        scratch.vertices[base + 4] = normal.y;
        scratch.vertices[base + 5] = normal.z;
        // The tangent follows the normal rather than being rebuilt: the UVs did not move, so
        // the direction the texture runs in is the authored one with the new normal taken out.
        let unit = normal.normalize_or(Vec3::Y);
        let tangent = Vec3::new(
            cloth.vertices[base + 8],
            cloth.vertices[base + 9],
            cloth.vertices[base + 10],
        );
        let flattened = tangent - unit * tangent.dot(unit);
        if flattened.length_squared() > 1e-12 {
            scratch.vertices[base + 8] = flattened.x;
            scratch.vertices[base + 9] = flattened.y;
            scratch.vertices[base + 10] = flattened.z;
        }
        bounds = Some(match bounds {
            Some(grown) => Aabb {
                min: grown.min.min(position),
                max: grown.max.max(position),
            },
            None => Aabb {
                min: position,
                max: position,
            },
        });
    }
    bounds.unwrap_or(Aabb {
        min: Vec3::ZERO,
        max: Vec3::ZERO,
    })
}

/// The largest a direction can be stretched by, which is what a rest length has to be scaled by
/// for the cloth to hang the same on a model that was authored in centimetres.
fn model_scale(model: &Mat4) -> f32 {
    [model.x_axis, model.y_axis, model.z_axis]
        .iter()
        .map(|axis| axis.truncate().length())
        .fold(0.0f32, f32::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stiffness_maps_to_the_same_compliance_the_cpu_simulation_uses() {
        assert_eq!(compliance(1.0), 0.0);
        assert!(compliance(0.9) > 0.0 && compliance(0.9) < compliance(0.5));
        assert_eq!(compliance(2.0), 0.0, "clamped rather than extrapolated");
        assert!(compliance(-1.0).is_finite());
    }

    #[test]
    fn the_uniform_is_the_size_the_shader_declares() {
        // Sixteen floats of matrices twice, ten vec4s of numbers, the capsules, and the wind
        // volume's window (Phase 53d).
        assert_eq!(
            size_of::<SimUniform>(),
            2 * 64 + 10 * 16 + MAX_CLOTH_CAPSULES * 2 * 16 + 16
        );
        assert!(size_of::<SimUniform>() <= 16 * 1024, "a uniform block");
    }

    /// Threads one dispatch runs, which is also the workgroup the whole garment is solved in.
    /// Only the shader needs the number; this is here to say so out loud.
    const THREADS: u32 = 256;

    /// The whole garment is solved in one workgroup, and the sweeps only cover it because the
    /// threads loop over the particles by exactly that stride: a shader that disagreed about
    /// how many there were would leave the tail of a cape unsolved with nothing to say so.
    #[test]
    fn the_workgroup_is_the_size_both_sides_think_it_is() {
        let source = include_str!("shaders/cloth_sim.wesl");
        assert!(source.contains(&format!("@workgroup_size({THREADS})")));
        assert!(source.contains(&format!("const THREADS: u32 = {THREADS}u;")));
        assert!(source.contains(&format!("const BUCKET: u32 = {}u;", BUCKET_WORDS - 1)));
    }

    #[test]
    fn a_model_scale_is_the_longest_its_axes_stretch() {
        assert_eq!(model_scale(&Mat4::IDENTITY), 1.0);
        assert_eq!(
            model_scale(&Mat4::from_scale(Vec3::new(1.0, 3.0, 2.0))),
            3.0
        );
    }
}
