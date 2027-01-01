//! The GPU side of clustered shading: where lights and cluster lists live on each tier, the
//! frame bind group entries that expose them to the forward shader (bindings 3 to 5), and the
//! Full tier's compute passes.

use std::borrow::Cow;

use super::cpu::bin_lights;
use super::{
    BoundsInputs, CLUSTER_COUNT, ClusterBounds, CullLight, DOWNLEVEL_LIGHTS,
    DOWNLEVEL_LIGHTS_PER_CLUSTER, FULL_DECALS_PER_CLUSTER, FULL_FOG_VOLUMES_PER_CLUSTER,
    FULL_LIGHTS, FULL_LIGHTS_PER_CLUSTER, LightClusters,
};
use crate::decals::MAX_DECALS;
use crate::fog::MAX_FOG_VOLUMES;

/// Bytes per light in the shaders' `LocalLight`, and per decal after them (`decals.rs`).
pub(crate) const LIGHT_BYTES: usize = 96;
/// Where the decals start in the Full tier's lights buffer, in lights.
pub(crate) const DECAL_BASE: usize = FULL_LIGHTS;
/// Where the fog volumes' spheres start in the culling pass's spheres, after the decals'.
pub(crate) const FOG_VOLUME_BASE: usize = FULL_LIGHTS + MAX_DECALS;
/// Slots a cluster has in the Full tier's index buffer: lights, decals and fog volumes.
const FULL_SLOTS_PER_CLUSTER: usize =
    FULL_LIGHTS_PER_CLUSTER + FULL_DECALS_PER_CLUSTER + FULL_FOG_VOLUMES_PER_CLUSTER;
/// Downlevel: the cluster lists are one integer texture this wide.
///
/// One and not two. A cluster's slots start at its index times
/// [`DOWNLEVEL_LIGHTS_PER_CLUSTER`], so the offset needs no table, and the count rides in the
/// high sixteen bits of the first slot of each run -- a light index is at most
/// [`DOWNLEVEL_LIGHTS`], which is nowhere near sixteen bits. That freed the one sampled
/// texture the surface state is bound with; `crates/ackee_render/tests/binding_budget.rs` is
/// where the tier's budget is counted.
const INDEX_TEXTURE_WIDTH: u32 = 4096;
/// Where a cluster's count sits in the first slot of its run.
const CLUSTER_COUNT_SHIFT: u32 = 16;

/// The frame bind group layout: frame uniform, cascade shadow maps and their sampler, the
/// lights and cluster lists as storage buffers (Full) or a uniform and integer textures
/// (Downlevel), the spot and point shadow matrices and maps, and image-based lighting (the
/// prefiltered specular cube map, the BRDF lookup table and their sampler), the light probe
/// volume, and screen-space ambient occlusion.
///
/// On the Full tier every entry is visible to compute as well, for the voxel clipmap's
/// injection pass. That puts three storage buffers (the lights and the two cluster lists) on
/// the compute stage of any pipeline layout this group is part of, out of the four
/// `Limits::downlevel_defaults` allows — so a compute pass lighting from this group has one
/// storage buffer left for itself.
pub(crate) fn frame_layout(
    device: &wgpu::Device,
    full: bool,
    ray_query: bool,
    mesh_shaders: bool,
) -> wgpu::BindGroupLayout {
    let entries = frame_layout_entries(full, ray_query, mesh_shaders);
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(if full {
            "ackee frame layout (full)"
        } else {
            "ackee frame layout (downlevel)"
        }),
        entries: &entries,
    })
}

/// The frame group's entries, without a device to build them into.
///
/// Its own function so the tier's sampled-texture budget can be counted without a GPU. The
/// Downlevel tier is promised sixteen a fragment stage and the forward pass binds this group
/// and the material group, so the two together have to fit. A layout that does not fit is a
/// device that cannot create the forward pipeline at all -- and the devices it happens on are
/// exactly the ones a desktop test machine does not have.
pub(crate) fn frame_layout_entries(
    full: bool,
    ray_query: bool,
    mesh_shaders: bool,
) -> Vec<wgpu::BindGroupLayoutEntry> {
    // The Full tier lights the voxel clipmap from this group in a compute pass
    // (`voxel_inject.wgsl`), so its entries are visible there too. The Downlevel tier has no
    // compute at all, and its GL backend rejects the flag.
    let fragment = if full {
        wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE
    } else {
        wgpu::ShaderStages::FRAGMENT
    };
    // The frame uniform is the one entry a mesh shader reads: it needs the view-projection to
    // place the vertices it emits, and virtual geometry's task stage multiplies it into each
    // batch's model matrices (`virtual_mesh.wgsl`). Asking for the stages on a device without
    // the feature is a validation error, so they are added only where there is one.
    let mesh = if mesh_shaders {
        wgpu::ShaderStages::MESH | wgpu::ShaderStages::TASK
    } else {
        wgpu::ShaderStages::NONE
    };
    let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: if binding == 0 {
            wgpu::ShaderStages::VERTEX_FRAGMENT | (fragment & wgpu::ShaderStages::COMPUTE) | mesh
        } else {
            fragment
        },
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let uint_texture = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fragment,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let storage = wgpu::BufferBindingType::Storage { read_only: true };
    let mut entries = vec![
        buffer(0, wgpu::BufferBindingType::Uniform),
        wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            count: None,
        },
    ];
    if full {
        entries.extend([buffer(3, storage), buffer(4, storage), buffer(5, storage)]);
    } else {
        // One integer texture, not two: the counts ride in the indices (see
        // INDEX_TEXTURE_WIDTH), and binding 5 is the Full tier's alone.
        entries.extend([buffer(3, wgpu::BufferBindingType::Uniform), uint_texture(4)]);
    }
    entries.extend([
        buffer(6, wgpu::BufferBindingType::Uniform),
        wgpu::BindGroupLayoutEntry {
            binding: 7,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 8,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::Cube,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 9,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 10,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 11,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        },
        wgpu::BindGroupLayoutEntry {
            binding: 12,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        },
    ]);
    let atlas = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fragment,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    if full {
        // The dynamic probes: where their cascades sit, their two atlases, and the texel a
        // probe that says where it moved to and whether it counts.
        entries.extend([
            buffer(13, wgpu::BufferBindingType::Uniform),
            atlas(14),
            atlas(15),
            // The screen-space reflections, which the same tier gate covers.
            atlas(16),
            // The reflection probes: their boxes, and their cube maps.
            buffer(17, wgpu::BufferBindingType::Uniform),
            wgpu::BindGroupLayoutEntry {
                binding: 18,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::CubeArray,
                    multisampled: false,
                },
                count: None,
            },
        ]);
    }
    // The ray-traced reflections, denoised. Unlike the rest of the Full tier's bindings this
    // one follows the capability: the WebGPU-class guarantee is sixteen sampled textures a
    // stage, and the terrain's layout is already at it.
    if full && ray_query {
        entries.push(atlas(19));
    }
    // The lit frame, for what a transmissive surface shows through itself; the photometric
    // profiles a spot light can be shaped by; what the contact march left of the main light;
    // and what a transparent caster tinted of it, per cascade.
    if full {
        let array = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        entries.push(atlas(20));
        entries.push(array(21));
        entries.push(atlas(22));
        entries.push(array(23));
    }
    // The sky-view table lights both tiers; the two froxel volumes -- the atmosphere's and
    // the fog's -- are read only by the Full tier's shading, and the Downlevel tier's sixteen
    // sampled textures a stage are too few to spend on ones nothing samples.
    entries.push(atlas(24));
    // The surface state: wetness, snow depth, tracks and the puddle mask in one array texture
    // around the camera, with the baked sky exposure in its second layer (surface_state.rs).
    // Both tiers -- what the Downlevel tier gives up for it is the second cluster texture, not
    // the feature.
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 31,
        visibility: fragment,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2Array,
            multisampled: false,
        },
        count: None,
    });
    entries.push(wgpu::BindGroupLayoutEntry {
        binding: 26,
        visibility: fragment,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    });
    if full {
        let froxels = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D3,
                multisampled: false,
            },
            count: None,
        };
        entries.push(froxels(25));
        entries.push(froxels(27));
        // The planar reflection (planar.rs, ADR 0153): what the frame's mirror shows, or one
        // empty texel. Binding 28, which held the decals as a uniform array when a frame had
        // sixteen.
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 28,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
        // The two arrays the decals' images live in. The decals themselves ride in the lights
        // buffer, binding 3, and their lists in the cluster lists (decals.rs).
        let decal_array = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        entries.push(decal_array(29));
        entries.push(decal_array(30));
        // What the cloud deck leaves of the sun over each square of ground around the camera
        // (clouds.rs). The Full tier's alone, and not because the Downlevel tier does not have
        // clouds -- it does, and it renders the same map -- but because its sixteen sampled
        // textures a stage are spent (`tests/binding_budget.rs`). Its shading evaluates the
        // same field the map was made of instead, which costs ALU rather than a binding.
        entries.push(wgpu::BindGroupLayoutEntry {
            binding: 32,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        });
    }
    entries
}

/// The frame bind group's resources besides the lights and cluster lists.
pub(crate) struct FrameResources<'a> {
    pub frame: &'a wgpu::Buffer,
    /// The dynamic probes' uniform and their irradiance, distance and state textures (the
    /// Full tier only; `None` leaves bindings 13 to 16 out, as the Downlevel layout does).
    pub probes: Option<(&'a wgpu::Buffer, [&'a wgpu::TextureView; 2])>,
    pub shadows: &'a crate::shadows::ShadowMaps,
    pub shadow_sampler: &'a wgpu::Sampler,
    pub local_shadow_matrices: &'a wgpu::Buffer,
    pub environment: &'a crate::environment::EnvironmentGpu,
    pub light_probes: &'a wgpu::TextureView,
    pub ambient_occlusion: &'a wgpu::TextureView,
    /// The screen-space reflections the forward shader blends into its specular (1x1 empty
    /// when they are off). Bound only with the Full tier's layout, like the probes.
    pub reflections: &'a wgpu::TextureView,
    /// The reflection probes' boxes and cube maps, bound with the same layout.
    pub reflection_probes: Option<(&'a wgpu::Buffer, &'a wgpu::TextureView)>,
    /// The ray-traced reflections, denoised, on a device that has ray queries. `None` leaves
    /// binding 19 out, as a layout built without the capability does.
    pub traced_reflections: Option<&'a wgpu::TextureView>,
    /// The lit frame a transmissive surface shows through itself. The Full tier only, like
    /// the probes; `None` leaves binding 20 out.
    pub scene_colour: Option<&'a wgpu::TextureView>,
    /// The photometric profiles spot lights can be shaped by, as an array texture. The Full
    /// tier only; `None` leaves binding 21 out.
    pub photometric_profiles: Option<&'a wgpu::TextureView>,
    /// What the screen-space contact march left of the main light, or a 1x1 white texture
    /// where it did not run. The Full tier only; `None` leaves binding 22 out.
    pub contact_shadows: Option<&'a wgpu::TextureView>,
    /// What a transparent caster left of the main light, one layer per cascade. The Full tier
    /// only; `None` leaves binding 23 out.
    pub shadow_tint: Option<&'a wgpu::TextureView>,
    /// The procedural sky as a lat-long table, the aerial-perspective froxels, and the sampler
    /// both are read with. Bound on every tier; 1x1 where a scene has no atmosphere.
    pub sky_view: &'a wgpu::TextureView,
    /// The aerial-perspective froxels and the fog's, the Full tier only: `None` leaves
    /// bindings 25 and 27 out, as the Downlevel layout does.
    pub aerial_perspective: Option<&'a wgpu::TextureView>,
    pub sky_sampler: &'a wgpu::Sampler,
    pub fog: Option<&'a wgpu::TextureView>,
    /// The surface state around the camera (surface_state.rs), on every tier. Never `None`:
    /// the texture exists for the life of the renderer and is all zeroes until a scene feeds
    /// it, and what says there is none is the window in the frame uniform.
    pub surface_state: &'a wgpu::TextureView,
    /// What the cloud deck leaves of the sun over the ground around the camera (clouds.rs),
    /// or a 1x1 white where a scene has no clouds. The Full tier only; `None` leaves binding
    /// 32 out, as the Downlevel layout does.
    pub cloud_shadow: Option<&'a wgpu::TextureView>,
    /// The two arrays the decals' images live in, albedo and normal. The Full tier only;
    /// `None` leaves bindings 29 and 30 out. The decals themselves are in the lights buffer.
    pub decals: Option<(&'a wgpu::TextureView, &'a wgpu::TextureView)>,
    /// The planar reflection (planar.rs), or the one empty texel that stands for none. The
    /// Full tier only; `None` leaves binding 28 out, as the Downlevel layout does.
    pub planar: Option<&'a wgpu::TextureView>,
}

/// What a Full-tier frame bins into the cluster grid besides its lights.
#[derive(Default)]
pub(crate) struct SceneLists<'a> {
    /// The decals' records, [`LIGHT_BYTES`] each, written after the lights (decals.rs).
    pub decal_bytes: &'a [u8],
    /// The decals' spheres, grown, in the same order. Empty where the decals are not binned
    /// (an orthographic camera), and then the shader walks every one.
    pub decals: &'a [CullLight],
    /// The fog volumes' spheres, grown, in the order `fog.rs` wrote the volumes in.
    pub fog_volumes: &'a [CullLight],
}

/// The compute shaders' preprocessed sources.
pub(crate) struct ClusterShaders<'a> {
    pub bounds: &'a str,
    pub cull: &'a str,
}

/// Lights and cluster lists on the GPU.
pub(crate) enum ClusterData {
    Full(Box<FullClusters>),
    Downlevel(DownlevelClusters),
}

pub(crate) struct FullClusters {
    lights: wgpu::Buffer,
    ranges: wgpu::Buffer,
    indices: wgpu::Buffer,
    bounds: wgpu::Buffer,
    cull_lights: wgpu::Buffer,
    bounds_inputs: wgpu::Buffer,
    cull_params: wgpu::Buffer,
    pipelines: ComputePipelines,
    /// The inputs the bounds were last built from.
    built_inputs: Option<BoundsInputs>,
}

struct ComputePipelines {
    bounds: wgpu::ComputePipeline,
    cull: wgpu::ComputePipeline,
    bounds_group: wgpu::BindGroup,
    cull_group: wgpu::BindGroup,
}

pub(crate) struct DownlevelClusters {
    lights: wgpu::Buffer,
    indices: wgpu::Texture,
    /// CPU cluster boxes and the inputs they were built from.
    bounds: Option<Box<(BoundsInputs, Vec<ClusterBounds>)>>,
}

/// What a frame's compute passes have to do (Full tier).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ComputeWork {
    pub bounds: bool,
    pub cull: bool,
}

impl ClusterData {
    pub fn new(
        device: &wgpu::Device,
        full: bool,
        shaders: &ClusterShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let buffer = |label, size: usize, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size as u64,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as U;
        if full {
            // The lights, then the decals (decals.rs).
            let lights = buffer(
                "ackee lights",
                (FULL_LIGHTS + MAX_DECALS) * LIGHT_BYTES,
                U::STORAGE | U::COPY_DST,
            );
            // Per cluster: where its lights start, and how many lights, decals and fog volumes
            // it lists.
            let ranges = buffer(
                "ackee cluster ranges",
                CLUSTER_COUNT * 16,
                U::STORAGE | U::COPY_SRC,
            );
            let indices = buffer(
                "ackee cluster indices",
                CLUSTER_COUNT * FULL_SLOTS_PER_CLUSTER * 4,
                U::STORAGE | U::COPY_SRC,
            );
            let bounds = buffer(
                "ackee cluster bounds",
                CLUSTER_COUNT * size_of::<ClusterBounds>(),
                U::STORAGE,
            );
            // The lights' spheres and cones, then the decals', then the fog volumes'.
            let cull_lights = buffer(
                "ackee cull lights",
                (FULL_LIGHTS + MAX_DECALS + MAX_FOG_VOLUMES) * size_of::<CullLight>(),
                U::STORAGE | U::COPY_DST,
            );
            let bounds_inputs = buffer(
                "ackee cluster bounds inputs",
                size_of::<BoundsInputs>(),
                U::UNIFORM | U::COPY_DST,
            );
            let cull_params = buffer("ackee light cull params", 16, U::UNIFORM | U::COPY_DST);
            let pipelines = ComputePipelines::new(
                device,
                shaders,
                [
                    &bounds_inputs,
                    &bounds,
                    &cull_params,
                    &cull_lights,
                    &ranges,
                    &indices,
                ],
                cache,
            );
            Self::Full(Box::new(FullClusters {
                lights,
                ranges,
                indices,
                bounds,
                cull_lights,
                bounds_inputs,
                cull_params,
                pipelines,
                built_inputs: None,
            }))
        } else {
            let texture = |label, width, height, format| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
            };
            Self::Downlevel(DownlevelClusters {
                lights: buffer(
                    "ackee lights",
                    DOWNLEVEL_LIGHTS * LIGHT_BYTES,
                    U::UNIFORM | U::COPY_DST,
                ),
                indices: texture(
                    "ackee cluster indices",
                    INDEX_TEXTURE_WIDTH,
                    ((CLUSTER_COUNT * DOWNLEVEL_LIGHTS_PER_CLUSTER) as u32)
                        .div_ceil(INDEX_TEXTURE_WIDTH),
                    wgpu::TextureFormat::R32Uint,
                ),
                bounds: None,
            })
        }
    }

    pub fn is_full(&self) -> bool {
        matches!(self, Self::Full(_))
    }

    /// Lights shaded per frame at most.
    pub fn light_budget(&self) -> usize {
        if self.is_full() {
            FULL_LIGHTS
        } else {
            DOWNLEVEL_LIGHTS
        }
    }

    /// Lights listed per cluster at most.
    pub fn per_cluster(&self) -> usize {
        if self.is_full() {
            FULL_LIGHTS_PER_CLUSTER
        } else {
            DOWNLEVEL_LIGHTS_PER_CLUSTER
        }
    }

    /// Rebuilds the compute pipelines from new shaders (Full tier).
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &ClusterShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        if let Self::Full(full) = self {
            full.pipelines = ComputePipelines::new(
                device,
                shaders,
                [
                    &full.bounds_inputs,
                    &full.bounds,
                    &full.cull_params,
                    &full.cull_lights,
                    &full.ranges,
                    &full.indices,
                ],
                cache,
            );
        }
    }

    pub fn frame_bind_group(
        &self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: FrameResources<'_>,
    ) -> wgpu::BindGroup {
        let FrameResources {
            frame,
            probes,
            shadows,
            shadow_sampler,
            local_shadow_matrices,
            environment,
            light_probes,
            ambient_occlusion,
            reflections,
            reflection_probes,
            traced_reflections,
            scene_colour,
            photometric_profiles,
            contact_shadows,
            shadow_tint,
            sky_view,
            aerial_perspective,
            sky_sampler,
            fog,
            decals,
            surface_state,
            cloud_shadow,
            planar,
        } = resources;
        let views;
        let cluster_entries: [wgpu::BindingResource<'_>; 3] = match self {
            Self::Full(full) => [
                full.lights.as_entire_binding(),
                full.ranges.as_entire_binding(),
                full.indices.as_entire_binding(),
            ],
            Self::Downlevel(downlevel) => {
                views = [downlevel.indices.create_view(&Default::default())];
                [
                    downlevel.lights.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&views[0]),
                    // Binding 5 is the Full tier's alone now that one texture carries both the
                    // offsets and the counts.
                    wgpu::BindingResource::TextureView(&views[0]),
                ]
            }
        };
        let [lights, ranges, indices] = cluster_entries;
        let mut entries = vec![
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&shadows.cascade_array),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(shadow_sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: lights,
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: ranges,
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: local_shadow_matrices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&shadows.local_array),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(environment.specular_view()),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: wgpu::BindingResource::TextureView(&environment.brdf_lut),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: wgpu::BindingResource::Sampler(&environment.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(light_probes),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(ambient_occlusion),
            },
        ];
        if self.is_full() {
            entries.push(wgpu::BindGroupEntry {
                binding: 5,
                resource: indices,
            });
        }
        // The surface state: how wet the ground is, how deep the snow lies and what has walked
        // through it (surface_state.rs). Bound on every tier, and the texture is the same one
        // for the life of the renderer, so a tier switch never invalidates a bind group that
        // points at it.
        entries.push(wgpu::BindGroupEntry {
            binding: 31,
            resource: wgpu::BindingResource::TextureView(surface_state),
        });
        if probes.is_some() {
            entries.push(wgpu::BindGroupEntry {
                binding: 16,
                resource: wgpu::BindingResource::TextureView(reflections),
            });
            let (boxes, cubes) = reflection_probes.expect("the Full tier has reflection probes");
            entries.extend([
                wgpu::BindGroupEntry {
                    binding: 17,
                    resource: boxes.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 18,
                    resource: wgpu::BindingResource::TextureView(cubes),
                },
            ]);
        }
        if let Some(traced_reflections) = traced_reflections {
            entries.push(wgpu::BindGroupEntry {
                binding: 19,
                resource: wgpu::BindingResource::TextureView(traced_reflections),
            });
        }
        if let Some(scene_colour) = scene_colour {
            entries.push(wgpu::BindGroupEntry {
                binding: 20,
                resource: wgpu::BindingResource::TextureView(scene_colour),
            });
        }
        if let Some(profiles) = photometric_profiles {
            entries.push(wgpu::BindGroupEntry {
                binding: 21,
                resource: wgpu::BindingResource::TextureView(profiles),
            });
        }
        if let Some(contact) = contact_shadows {
            entries.push(wgpu::BindGroupEntry {
                binding: 22,
                resource: wgpu::BindingResource::TextureView(contact),
            });
        }
        if let Some(tint) = shadow_tint {
            entries.push(wgpu::BindGroupEntry {
                binding: 23,
                resource: wgpu::BindingResource::TextureView(tint),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: 24,
            resource: wgpu::BindingResource::TextureView(sky_view),
        });
        entries.push(wgpu::BindGroupEntry {
            binding: 26,
            resource: wgpu::BindingResource::Sampler(sky_sampler),
        });
        if let Some(aerial) = aerial_perspective {
            entries.push(wgpu::BindGroupEntry {
                binding: 25,
                resource: wgpu::BindingResource::TextureView(aerial),
            });
        }
        if let Some(fog) = fog {
            entries.push(wgpu::BindGroupEntry {
                binding: 27,
                resource: wgpu::BindingResource::TextureView(fog),
            });
        }
        if let Some((albedo, normal)) = decals {
            entries.push(wgpu::BindGroupEntry {
                binding: 29,
                resource: wgpu::BindingResource::TextureView(albedo),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: 30,
                resource: wgpu::BindingResource::TextureView(normal),
            });
        }
        if let Some(cloud_shadow) = cloud_shadow {
            entries.push(wgpu::BindGroupEntry {
                binding: 32,
                resource: wgpu::BindingResource::TextureView(cloud_shadow),
            });
        }
        if let Some(planar) = planar {
            entries.push(wgpu::BindGroupEntry {
                binding: 28,
                resource: wgpu::BindingResource::TextureView(planar),
            });
        }
        if let Some((probe_frame, atlases)) = probes {
            entries.push(wgpu::BindGroupEntry {
                binding: 13,
                resource: probe_frame.as_entire_binding(),
            });
            entries.extend(
                atlases
                    .iter()
                    .enumerate()
                    .map(|(i, view)| wgpu::BindGroupEntry {
                        binding: 14 + i as u32,
                        resource: wgpu::BindingResource::TextureView(view),
                    }),
            );
        }
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee frame bind group"),
            layout,
            entries: &entries,
        })
    }

    /// Uploads a frame's lights (`light_bytes`, [`LIGHT_BYTES`] each) and, on the Full tier,
    /// its decals and fog volumes (`scene`), and builds or schedules the cluster lists.
    /// Returns the compute work for the Full tier.
    pub fn prepare(
        &mut self,
        queue: &wgpu::Queue,
        light_bytes: &[u8],
        cull_lights: &[CullLight],
        inputs: &BoundsInputs,
        scene: &SceneLists<'_>,
    ) -> ComputeWork {
        match self {
            Self::Full(full) => {
                let write = |buffer: &wgpu::Buffer, offset: usize, bytes: &[u8]| {
                    if !bytes.is_empty() {
                        queue.write_buffer(buffer, offset as u64, bytes);
                    }
                };
                let decals = scene.decals.len().min(MAX_DECALS);
                let fog_volumes = scene.fog_volumes.len().min(MAX_FOG_VOLUMES);
                let sphere = size_of::<CullLight>();
                write(&full.lights, 0, light_bytes);
                write(&full.lights, DECAL_BASE * LIGHT_BYTES, scene.decal_bytes);
                write(&full.cull_lights, 0, bytemuck::cast_slice(cull_lights));
                write(
                    &full.cull_lights,
                    DECAL_BASE * sphere,
                    bytemuck::cast_slice(&scene.decals[..decals]),
                );
                write(
                    &full.cull_lights,
                    FOG_VOLUME_BASE * sphere,
                    bytemuck::cast_slice(&scene.fog_volumes[..fog_volumes]),
                );
                let params = [
                    cull_lights.len() as u32,
                    FULL_LIGHTS_PER_CLUSTER as u32,
                    decals as u32,
                    fog_volumes as u32,
                ];
                queue.write_buffer(&full.cull_params, 0, bytemuck::cast_slice(&params));
                let bounds = full.built_inputs.as_ref() != Some(inputs);
                if bounds {
                    queue.write_buffer(&full.bounds_inputs, 0, bytemuck::bytes_of(inputs));
                    full.built_inputs = Some(*inputs);
                }
                ComputeWork { bounds, cull: true }
            }
            Self::Downlevel(downlevel) => {
                // Decals and fog volumes are the Full tier's; nothing hands this tier any.
                debug_assert!(scene.decals.is_empty() && scene.fog_volumes.is_empty());
                if !light_bytes.is_empty() {
                    queue.write_buffer(&downlevel.lights, 0, light_bytes);
                }
                if downlevel
                    .bounds
                    .as_deref()
                    .is_none_or(|(built, _)| built != inputs)
                {
                    downlevel.bounds = Some(Box::new((*inputs, inputs.all_bounds())));
                }
                let (_, bounds) = downlevel.bounds.as_deref().expect("built above");
                let clusters = bin_lights(bounds, cull_lights, DOWNLEVEL_LIGHTS_PER_CLUSTER);
                // The count of each run into the high bits of the run's first slot, which is
                // how one texture carries what used to take two. A cluster with no lights in
                // it leaves a zero there, which reads back as a count of zero.
                let mut indices = clusters.indices;
                for (cluster, &count) in clusters.counts.iter().enumerate() {
                    let at = cluster * DOWNLEVEL_LIGHTS_PER_CLUSTER;
                    if let Some(slot) = indices.get_mut(at) {
                        *slot |= count << CLUSTER_COUNT_SHIFT;
                    }
                }
                write_texels(queue, &downlevel.indices, &indices, 1);
                ComputeWork::default()
            }
        }
    }

    /// The Full tier's per-cluster ranges (where each cluster's lights start, and how many
    /// lights, decals and fog volumes it lists), for the frame debugger to show (Phase 47c).
    pub fn ranges_buffer(&self) -> Option<&wgpu::Buffer> {
        match self {
            Self::Full(full) => Some(&full.ranges),
            Self::Downlevel(_) => None,
        }
    }

    /// Records the Full tier's compute passes.
    pub fn run_compute(&self, encoder: &mut wgpu::CommandEncoder, work: ComputeWork) {
        let Self::Full(full) = self else {
            return;
        };
        let groups = (2, 2, 6);
        if work.bounds {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee cluster bounds"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&full.pipelines.bounds);
            pass.set_bind_group(0, &full.pipelines.bounds_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, groups.2);
        }
        if work.cull {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("ackee light cull"),
                timestamp_writes: crate::gpu_timing::stamp().compute(),
            });
            pass.set_pipeline(&full.pipelines.cull);
            pass.set_bind_group(0, &full.pipelines.cull_group, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, groups.2);
        }
    }

    /// Reads the last frame's compute-built cluster lists back (Full tier; blocks).
    pub fn read_lists(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<LightClusters> {
        let Self::Full(full) = self else {
            return None;
        };
        let read = |buffer: &wgpu::Buffer| -> Vec<u32> {
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee cluster readback"),
                size: buffer.size(),
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, buffer.size());
            queue.submit([encoder.finish()]);
            staging.map_async(wgpu::MapMode::Read, .., |_| {});
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the device polls");
            let data = staging.get_mapped_range(..).expect("mapped").to_vec();
            bytemuck::cast_slice(&data).to_vec()
        };
        let ranges = read(&full.ranges);
        Some(LightClusters {
            per_cluster: FULL_LIGHTS_PER_CLUSTER,
            counts: ranges.chunks(4).map(|r| r[1]).collect(),
            indices: read(&full.indices),
        })
    }
}

impl ComputePipelines {
    /// `buffers`: bounds inputs, bounds, cull params, cull lights, ranges, indices.
    fn new(
        device: &wgpu::Device,
        shaders: &ClusterShaders<'_>,
        buffers: [&wgpu::Buffer; 6],
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let pipeline = |label, source: &str, entry| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(source)),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache,
            })
        };
        let bounds = pipeline("ackee cluster bounds", shaders.bounds, "cs_bounds");
        let cull = pipeline("ackee light cull", shaders.cull, "cs_cull");
        let group = |pipeline: &wgpu::ComputePipeline, label, buffers: &[&wgpu::Buffer]| {
            let entries: Vec<wgpu::BindGroupEntry<'_>> = buffers
                .iter()
                .enumerate()
                .map(|(i, buffer)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let [
            bounds_inputs,
            bounds_buffer,
            cull_params,
            cull_lights,
            ranges,
            indices,
        ] = buffers;
        Self {
            bounds_group: group(
                &bounds,
                "ackee cluster bounds",
                &[bounds_inputs, bounds_buffer],
            ),
            cull_group: group(
                &cull,
                "ackee light cull",
                &[cull_params, bounds_buffer, cull_lights, ranges, indices],
            ),
            bounds,
            cull,
        }
    }
}

/// Writes `values` (`channels` per texel) into the first rows of an integer texture.
fn write_texels(queue: &wgpu::Queue, texture: &wgpu::Texture, values: &[u32], channels: usize) {
    let width = texture.width() as usize;
    let texels = values.len() / channels;
    let rows = texels.div_ceil(width);
    let mut data = vec![0u32; rows * width * channels];
    data[..values.len()].copy_from_slice(values);
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&data),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some((width * channels * 4) as u32),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: width as u32,
            height: rows as u32,
            depth_or_array_layers: 1,
        },
    );
}
