//! The GPU scene: per-object data on the GPU, frustum culling and instanced draw batches.
//!
//! - **Full tier:** every object of a frame sits in one storage buffer, indexed by instance.
//!   Batches draw with indirect draws where the device allows a first instance in them.
//! - **Downlevel tier:** objects go into uniform chunks of [`OBJECT_CHUNK`] entries (16 KiB,
//!   the WebGL2 minimum uniform block size), each bound with a dynamic offset; batches never
//!   span two chunks.
//!
//! Both tiers cull meshes against the view frustum on the CPU and draw runs of the same
//! pipeline, material and mesh as one instanced draw.

use ackee_core::math::{Mat4, Vec3, Vec4};
use bytemuck::{Pod, Zeroable};

use crate::appearance::ObjectAppearance;

/// Objects per uniform chunk on the Downlevel tier. Must match `common/object.wgsl`.
pub const OBJECT_CHUNK: usize = 128;

/// Per-object data: the model matrix and its inverse-transpose for normals.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct ObjectUniform {
    pub model: [[f32; 4]; 4],
    pub normal_matrix: [[f32; 4]; 4],
}

impl ObjectUniform {
    pub fn new(model: &Mat4) -> Self {
        Self::faded(model, 1.0, 0.0)
    }

    /// The same, with how much of the object's dither survives and how far its material sways
    /// in the wind.
    ///
    /// `fade` of 1 draws the object whole. A fraction between 0 and 1 keeps that share of the
    /// dither's cells and discards the rest, and the negative of a fraction keeps exactly the
    /// cells the positive one left -- which is how the two levels of a crossover cover the
    /// silhouette between them instead of both keeping the same half of it.
    ///
    /// `sway` is the meters per meter of height the object's tops move at the reference wind
    /// speed ([`WIND_REFERENCE_SPEED`](crate::WIND_REFERENCE_SPEED)), and zero for a material
    /// the wind does not move -- which is every material that does not ask for it, so a scene
    /// without swaying materials draws exactly what it drew.
    ///
    /// Both ride in the normal matrix's fourth column, which is `[0, 0, 0, 1]` for every
    /// affine transform and which no shader reads -- they all take the upper 3x3. Fields of
    /// their own would be tidier and would not fit: the Downlevel object chunk is already
    /// exactly the sixteen kilobytes a uniform buffer is promised. It is also why the sway is
    /// per object rather than per material: the shadow pass binds a material only for the
    /// masked casters, and a banner has to bend in its own cascade.
    pub fn faded(model: &Mat4, fade: f32, sway: f32) -> Self {
        Self::drawn(model, fade, sway, false, &ObjectAppearance::default())
    }

    /// The same, and whether the object is a first-person view model
    /// ([`MaterialDesc::view_model`](crate::MaterialDesc::view_model)), whose vertex stages
    /// squeeze its depth towards the near plane, and its appearance override
    /// ([`Appearance`](crate::Appearance), ADR 0070).
    ///
    /// They ride in the same column's third component and in the fourth components of all
    /// four columns, for the same reasons: every shader takes the upper 3x3 or multiplies a
    /// direction with a zero w and keeps the xyz, so none of those numbers is read as a
    /// matrix. Each is zero where there is nothing to say, so a plain object is the matrix
    /// with zeros along its bottom row and in that one slot:
    ///
    /// - columns 0 to 2, w: one minus the tint's red, green and blue;
    /// - column 3, w: how much of the base colour the tint colour replaces;
    /// - column 3, z: `v = (1 - opacity) + 2 * dither`, negated and less one for a view model,
    ///   so `-1` is a whole view model and `0` a whole anything else.
    pub fn drawn(
        model: &Mat4,
        fade: f32,
        sway: f32,
        view_model: bool,
        appearance: &ObjectAppearance,
    ) -> Self {
        let mut normal_matrix = model.inverse().transpose().to_cols_array_2d();
        let packed = appearance.transparency.clamp(0.0, 1.0) + 2.0 * appearance.dither;
        let packed = match view_model {
            true => -1.0 - packed,
            false => packed,
        };
        normal_matrix[3] = [fade, sway, packed, appearance.wash];
        for (column, untint) in normal_matrix.iter_mut().zip(appearance.untint) {
            column[3] = untint;
        }
        Self {
            model: model.to_cols_array_2d(),
            normal_matrix,
        }
    }
}

/// An axis-aligned box in a mesh's local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    /// The bounds of some points; a point at the origin when there are none.
    pub fn from_points(points: impl IntoIterator<Item = [f32; 3]>) -> Self {
        let mut points = points.into_iter().map(Vec3::from);
        let Some(first) = points.next() else {
            return Self {
                min: Vec3::ZERO,
                max: Vec3::ZERO,
            };
        };
        points.fold(
            Self {
                min: first,
                max: first,
            },
            |b, p| Self {
                min: b.min.min(p),
                max: b.max.max(p),
            },
        )
    }
}

/// The six planes of a view-projection's frustum (wgpu clip space: depth 0 to 1), as
/// `(normal, distance)` with the inside positive.
#[derive(Debug, Clone, Copy)]
pub struct Frustum([Vec4; 6]);

impl Frustum {
    pub fn new(view_proj: &Mat4) -> Self {
        let [r0, r1, r2, r3] = [0, 1, 2, 3].map(|i| view_proj.row(i));
        Self([r3 + r0, r3 - r0, r3 + r1, r3 - r1, r2, r3 - r2])
    }

    /// The planes, facing inward: `dot(xyz, point) + w >= 0` inside (not normalized).
    ///
    /// Right for a point or a box, whose two sides scale together. A sphere is tested against
    /// [`Frustum::sphere_planes`]: here a normal is up to a few units long, and a bare radius
    /// compared with a distance that many times too large drops spheres still crossing a plane.
    pub fn planes(&self) -> [Vec4; 6] {
        self.0
    }

    /// The planes with unit normals, so that `dot(xyz, center) + w` is a distance in world
    /// units and `>= -radius` says a sphere is inside or crossing.
    pub fn sphere_planes(&self) -> [Vec4; 6] {
        self.0
            .map(|plane| plane / plane.truncate().length().max(f32::EPSILON))
    }

    /// Whether a box transformed by `model` may be inside. Conservative: boxes crossing a
    /// plane count as visible.
    pub fn intersects(&self, model: &Mat4, bounds: &Aabb) -> bool {
        let center = model.transform_point3((bounds.min + bounds.max) * 0.5);
        let half = (bounds.max - bounds.min) * 0.5;
        // The world-space half extents of the transformed box, per axis.
        let axes = [model.x_axis, model.y_axis, model.z_axis].map(|a| a.truncate().abs());
        let extents = axes[0] * half.x + axes[1] * half.y + axes[2] * half.z;
        self.0.iter().all(|plane| {
            let normal = plane.truncate();
            normal.dot(center) + plane.w >= -normal.abs().dot(extents)
        })
    }
}

/// One mesh draw before batching: what it draws with and its object data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DrawItem<K: Copy + Eq> {
    /// The pipeline (and anything else, such as a material) that must match to share a batch.
    pub key: K,
    /// Skinned meshes can't be instanced; each gets its own batch.
    pub instanced: bool,
}

/// A run of objects drawn with one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Batch<K> {
    pub key: K,
    /// The first object's index in the frame's object list.
    pub first: u32,
    pub count: u32,
}

/// Groups consecutive items with the same key into batches, one object per item in order,
/// starting at object index `start`. With `chunk`, a batch never crosses a multiple of it.
pub(crate) fn batch<K: Copy + Eq>(
    items: &[DrawItem<K>],
    start: u32,
    chunk: Option<u32>,
) -> Vec<Batch<K>> {
    let mut batches: Vec<Batch<K>> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let index = start + i as u32;
        let chunk_start = chunk.is_some_and(|chunk| index.is_multiple_of(chunk));
        match batches.last_mut() {
            Some(last)
                if item.instanced
                    && items[i - 1].instanced
                    && last.key == item.key
                    && !chunk_start =>
            {
                last.count += 1;
            }
            _ => batches.push(Batch {
                key: item.key,
                first: index,
                count: 1,
            }),
        }
    }
    batches
}

/// Draw counts from the last frame, for tests and profiling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderStats {
    /// Meshes the forward pass was given: those in the camera's view, plus every one the GPU
    /// culls for itself, which is offered whether the camera can see it or not.
    pub visible: u32,
    /// Meshes the CPU dropped because they were outside the camera's view. Nothing the GPU
    /// drives is counted here — it is culled per meshlet instead; see
    /// [`RenderStats::meshlets_culled`].
    pub culled: u32,
    /// Draw calls in the forward pass, on the vertex path. The GPU-driven path's are one per
    /// bucket and phase, whatever the counts in them come to.
    pub forward_draws: u32,
    /// Mesh draws into shadow maps, summed over the shadow views, on the vertex path.
    pub shadow_casters: u32,
    /// Draw calls in the shadow passes, on the vertex path.
    pub shadow_draws: u32,
    /// Cascades the main light's shadow used.
    pub shadow_cascades: u32,
    /// Spot and point lights that cast shadows.
    pub local_shadows: u32,
    /// Whether the forward pass used indirect draws.
    pub indirect: bool,
    /// Point and spot lights shading the frame (those reaching into the view).
    pub local_lights: u32,
    /// Live particles drawn.
    pub particles: u32,
    /// Whether a compute pass simulated them (Full tier).
    pub gpu_particles: bool,
    /// Debug line segments drawn.
    pub debug_lines: u32,
    /// Whether the frame's static meshes were culled and drawn by the GPU (the meshlet path).
    pub gpu_driven: bool,
    /// Whether the forward pass tested against the pre-pass's depth rather than drawing its own
    /// (`Renderer::set_depth_reuse`).
    pub depth_reused: bool,
    /// Whether the ground and the foliage were lit by the shaders without what the frame had none
    /// of: toon bands, clouds, tunnels, light and reflection probes, and reflections.
    pub plain_light: bool,
    /// Whether task and mesh shaders drew them, rather than a compute cull writing indirect
    /// arguments. The two draw the same frame; this says which one did.
    pub mesh_shader_draws: bool,
    /// Meshlets the frame offered the GPU, over every static draw.
    pub meshlets: u32,
    /// Meshlets the GPU dropped: outside the view, facing away, or behind something.
    /// Counted on the GPU and read back a frame or two late, so it is a number from a recent
    /// frame rather than this one.
    pub meshlets_culled: u32,
    /// Of those, the ones the depth pyramid dropped.
    pub meshlets_occluded: u32,
    /// Virtual geometry: cluster pages in the resident buffer. Multiply by
    /// [`PAGE_BYTES`](crate::PAGE_BYTES) for what they cost.
    pub vg_pages_resident: u32,
    /// Cluster pages the traversal asked for and could not have, from a frame or two ago.
    /// A number that stays high through a still frame is page thrash; one that settles to
    /// nothing is streaming that has caught up.
    pub vg_pages_requested: u32,
    /// Cluster pages the budget allows, after the device's storage binding limit was taken
    /// into account — which is what `docs/perf.md` should report rather than what a scene
    /// asked for.
    pub vg_page_budget: u32,
    /// Virtual models the frame offered the traversal.
    pub vg_instances: u32,
    /// Clusters the traversal's cut came to, counted on the GPU and read back a frame or two
    /// late. This is what a virtual model costs a frame: not the triangles its file holds.
    pub vg_clusters: u32,
    /// Of those, the ones drawn coarser than the cut asked for because a child's page had not
    /// arrived. A number that stays above zero while the camera is still is a budget too
    /// small or a disk too slow.
    pub vg_clusters_coarse: u32,
    /// How the cut split between the two rasterizers: large clusters through the mesh or
    /// vertex pipeline, small ones through the compute rasterizer.
    pub vg_clusters_hardware: u32,
    pub vg_clusters_software: u32,
    /// Clusters of cut-out and two-sided materials, which are drawn a material at a time with
    /// the material bound (Phase 86a).
    pub vg_clusters_material: u32,
    /// Whether the frame drew virtual geometry's clusters through mesh shaders rather than as
    /// indirect draws through a vertex shader ([`crate::VirtualRasterPath`]); and whether a task
    /// stage launched them. Both false for a frame without virtual geometry.
    pub vg_raster_mesh: bool,
    pub vg_raster_amplified: bool,
    /// Clusters drawn into the shadow cascades, summed over them. Coarser than the camera's
    /// cut, because a shadow edge is a few texels of blur wide.
    pub vg_shadow_clusters: u32,
    /// Terrain quadtree nodes drawn in the forward pass.
    pub terrain_nodes: u32,
    /// Terrain nodes drawn into the shadow cascades, summed over the cascades.
    pub terrain_shadow_nodes: u32,
    /// Foliage instances in patches near enough and in view.
    pub foliage_candidates: u32,
    /// Foliage instances drawn (Downlevel), or culled on the GPU (Full: the candidates).
    pub foliage_instances: u32,
    /// Foliage instances drawn into the shadow cascades, summed over the cascades.
    pub foliage_shadow_instances: u32,
    /// Foliage instances drawn as their layer's impostor (Phase 51g).
    pub foliage_impostors: u32,
    /// VAT crowds' instances in the view (Phase 63b).
    pub vat_instances: u32,
    /// VAT crowds' instances drawn into the shadow maps.
    pub vat_shadow_instances: u32,
    /// Instanced draws the forward pass made for VAT crowds: one a crowd in view.
    pub vat_draws: u32,
    /// Models and crowd members drawn as impostors in the view (Phase 51g, 67c), foliage's
    /// aside.
    pub impostor_instances: u32,
    /// Those drawn into the sun's shadow cascades, once for every cascade.
    pub impostor_shadow_instances: u32,
    /// Whether the lens flares read their occlusion from the depth pyramid this frame (Phase
    /// 63a), rather than from the depth target.
    pub flares_from_pyramid: bool,
    /// Meshes in this frame's top-level acceleration structure (0 when nothing traced).
    pub ray_instances: u32,
    /// Bottom-level acceleration structures built or refitted this frame: one per mesh the
    /// first time it is traced and again whenever the geometry arena moves under it, one per
    /// skinned character every frame, and one per terrain tile as it streams in or is edited.
    pub blas_builds: u32,
    /// Skinned characters posed into the geometry arena for the ray scene.
    pub ray_skinned: u32,
    /// Draws the frame offered from skinned models: one per primitive of a character, and one
    /// more for each level of detail it is crossing between.
    pub skinned_draws: u32,
    /// Of those, the ones outside the camera's view. A skinned draw is culled by the bounds its
    /// palette gives it, so a character with its arm raised is culled by where the arm is.
    pub skinned_culled: u32,
    /// Compute dispatches the skinning pass ran: one per mesh, whatever the crowd wearing it.
    pub skinning_dispatches: u32,
    /// Copies those dispatches posed. A character of six primitives is six; a hundred of them
    /// are six hundred, in six dispatches.
    pub skinned_instances: u32,
    /// Blendshape records the frame read: the sparse deltas of every target of every posed
    /// mesh, whether its weight was zero or not.
    pub morph_records: u32,
    /// What the posed copies cost in the geometry arena, both frames of them. A character is
    /// kept twice over, because last frame's pose is where its motion vectors come from.
    pub posed_bytes: u64,
    /// Terrain tiles in the ray scene.
    pub ray_terrain_tiles: u32,
    /// What the hair passes came to: grooms, strands, points, and which paths ran.
    pub hair: crate::hair::HairStats,
    /// What the cloth pass came to: garments, particles, sweeps, and which path ran.
    pub cloth: crate::cloth::ClothStats,
    /// What RTX Mega Geometry's cluster acceleration structures came to: models traced
    /// through their clusters and through their proxies, CLAS and cluster BLAS built and held,
    /// and the GPU time of their builds.
    pub mega_geometry: crate::mega_geometry::MegaGeometryStats,
    /// What the ray scene's opacity micromaps came to this frame: masked meshes traced through
    /// one, micromaps and BLAS built, and the bytes they hold (Phase 28h).
    pub opacity_micromaps: crate::opacity_micromap::MicromapStats,
    /// Which pipeline drew the opaque scene, and what the deferred one drew (ADR 0069).
    pub deferred: crate::deferred::DeferredStats,
}

/// Where per-object data lives on the GPU.
pub(crate) struct ObjectBuffers {
    /// Full tier: one storage buffer. Otherwise uniform chunks with dynamic offsets.
    storage: bool,
    buffer: wgpu::Buffer,
    pub bind_group: wgpu::BindGroup,
    /// Objects the buffer holds.
    capacity: usize,
    /// Downlevel: bytes per chunk, aligned for dynamic offsets.
    chunk_stride: u64,
    /// Changes whenever the buffer is replaced (bind groups that use it must follow).
    generation: u64,
}

impl ObjectBuffers {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        storage: bool,
        capacity: usize,
    ) -> Self {
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment);
        let chunk_bytes = (OBJECT_CHUNK * size_of::<ObjectUniform>()) as u64;
        let chunk_stride = chunk_bytes.div_ceil(alignment) * alignment;
        let capacity = capacity.max(1).next_power_of_two();
        let size = if storage {
            (capacity * size_of::<ObjectUniform>()) as u64
        } else {
            capacity.div_ceil(OBJECT_CHUNK) as u64 * chunk_stride
        };
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee objects"),
            size,
            usage: if storage {
                wgpu::BufferUsages::STORAGE
            } else {
                wgpu::BufferUsages::UNIFORM
            } | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee objects bind group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: (!storage).then(|| wgpu::BufferSize::new(chunk_bytes).expect("non-zero")),
                }),
            }],
        });
        static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            storage,
            buffer,
            bind_group,
            capacity,
            chunk_stride,
            generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Downlevel: the bytes a chunk binding covers.
    pub fn chunk_bytes(&self) -> u64 {
        (OBJECT_CHUNK * size_of::<ObjectUniform>()) as u64
    }

    /// Whether objects are uniform chunks (the Downlevel tier).
    pub fn chunked(&self) -> bool {
        !self.storage
    }

    /// Writes the frame's objects, growing the buffer when needed.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        objects: &[ObjectUniform],
    ) {
        if objects.len() > self.capacity {
            *self = Self::new(device, layout, self.storage, objects.len());
        }
        if objects.is_empty() {
            return;
        }
        if self.storage {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(objects));
        } else {
            let mut bytes =
                vec![0u8; objects.len().div_ceil(OBJECT_CHUNK) * self.chunk_stride as usize];
            for (chunk, objects) in objects.chunks(OBJECT_CHUNK).enumerate() {
                let at = chunk * self.chunk_stride as usize;
                let data: &[u8] = bytemuck::cast_slice(objects);
                bytes[at..at + data.len()].copy_from_slice(data);
            }
            queue.write_buffer(&self.buffer, 0, &bytes);
        }
    }

    /// The dynamic offsets to bind for an object, and its instance index in that binding.
    pub fn locate(&self, object: u32) -> (Option<u32>, u32) {
        if self.storage {
            (None, object)
        } else {
            let chunk = object / OBJECT_CHUNK as u32;
            (
                Some((u64::from(chunk) * self.chunk_stride) as u32),
                object % OBJECT_CHUNK as u32,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_core::math::camera::rh::{proj::directx::perspective, view::look_to_mat4};

    /// A sphere is inside or crossing where its centre is no further out than its radius, in
    /// metres: the planes it is tested against have to measure metres.
    #[test]
    fn spheres_are_tested_against_planes_with_unit_normals() {
        // Sixty degrees up and down: the top and bottom planes' normals come out two long.
        let view_proj = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 100.0);
        let frustum = Frustum::new(&view_proj);
        let top = frustum.planes()[3];
        assert!((top.truncate().length() - 2.0).abs() < 1e-4);
        let planes = frustum.sphere_planes();
        for plane in planes {
            assert!((plane.truncate().length() - 1.0).abs() < 1e-5);
        }
        let inside = |center: Vec3, radius: f32| {
            planes
                .iter()
                .all(|plane| plane.truncate().dot(center) + plane.w >= -radius)
        };
        // Ten metres ahead the top of the view is at 5.77 m. A centre at 7.5 m is 1.5 m outside
        // the plane, which leans thirty degrees: a 1.6 m sphere crosses it and a 1.4 m one does
        // not. Against the planes as they come, the first would be dropped.
        let above = Vec3::new(0.0, 7.5, -10.0);
        assert!(inside(above, 1.6));
        assert!(!inside(above, 1.4));
        assert!(top.truncate().dot(above) + top.w < -1.6);
    }

    #[test]
    fn frustum_culling_is_conservative() {
        let view_proj = perspective(60f32.to_radians(), 1.0, 0.1, 100.0)
            * look_to_mat4(Vec3::ZERO, Vec3::NEG_Z, Vec3::Y);
        let frustum = Frustum::new(&view_proj);
        let cube = Aabb {
            min: Vec3::splat(-0.5),
            max: Vec3::splat(0.5),
        };
        let at = |x, y, z| Mat4::from_translation(Vec3::new(x, y, z));
        assert!(frustum.intersects(&at(0.0, 0.0, -5.0), &cube));
        assert!(!frustum.intersects(&at(0.0, 0.0, 5.0), &cube), "behind");
        assert!(
            !frustum.intersects(&at(0.0, 0.0, -101.0), &cube),
            "beyond far"
        );
        assert!(
            !frustum.intersects(&at(20.0, 0.0, -5.0), &cube),
            "to the right"
        );
        // Straddling the left edge: tan 30 * 5 = 2.89.
        assert!(frustum.intersects(&at(-3.2, 0.0, -5.0), &cube));
        // A long thin box rotated into view.
        let rod = Aabb {
            min: Vec3::new(-10.0, -0.1, -0.1),
            max: Vec3::new(10.0, 0.1, 0.1),
        };
        let rotated = at(12.0, 0.0, -5.0) * Mat4::from_rotation_y(0.3);
        assert!(frustum.intersects(&rotated, &rod));
        assert!(!frustum.intersects(
            &(at(0.0, 0.0, 5.0) * Mat4::from_scale(Vec3::splat(3.0))),
            &cube
        ));
    }

    #[test]
    fn bounds_cover_points() {
        let b = Aabb::from_points([[1.0, -2.0, 0.0], [-1.0, 4.0, 0.5]]);
        assert_eq!(
            (b.min, b.max),
            (Vec3::new(-1.0, -2.0, 0.0), Vec3::new(1.0, 4.0, 0.5))
        );
    }

    #[test]
    fn batches_merge_equal_keys_and_respect_chunks() {
        let item = |key, instanced| DrawItem { key, instanced };
        let items = [
            item(1, true),
            item(1, true),
            item(2, true),
            item(2, false),
            item(2, false),
            item(1, true),
        ];
        assert_eq!(
            batch(&items, 10, None),
            [
                Batch {
                    key: 1,
                    first: 10,
                    count: 2
                },
                Batch {
                    key: 2,
                    first: 12,
                    count: 1
                },
                Batch {
                    key: 2,
                    first: 13,
                    count: 1
                },
                Batch {
                    key: 2,
                    first: 14,
                    count: 1
                },
                Batch {
                    key: 1,
                    first: 15,
                    count: 1
                },
            ]
        );
        let many = vec![item(7, true); 300];
        let chunked = batch(&many, 100, Some(128));
        assert_eq!(
            chunked,
            [
                Batch {
                    key: 7,
                    first: 100,
                    count: 28
                },
                Batch {
                    key: 7,
                    first: 128,
                    count: 128
                },
                Batch {
                    key: 7,
                    first: 256,
                    count: 128
                },
                Batch {
                    key: 7,
                    first: 384,
                    count: 16
                },
            ]
        );
        assert_eq!(batch(&many, 0, None).len(), 1);
    }
}
