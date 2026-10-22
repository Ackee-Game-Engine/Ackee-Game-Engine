//! The GPU bake: [`crate::tracer`]'s path tracer in a WGSL compute shader, on a headless wgpu
//! device of its own.
//!
//! It runs the CPU's algorithm and draws the CPU's random numbers -- the same SplitMix64 stream
//! per probe, each path taking the same draws (`random`) -- so a GPU bake differs from a CPU
//! one only where GPU floating point rounds differently (and, for the atmosphere, by the
//! table it samples instead of the model; see [`sky`]). The BVH, materials, lights and sky go
//! up as storage buffers and are traversed in software, which every GPU of the Full tier can
//! do; no ray-tracing hardware is needed. How the shader turns one probe's sequential stream
//! into parallel work is in `bake.wgsl`'s header.
//!
//! A bake is the same bytes run to run on one GPU and driver: every value is computed by one
//! invocation, every sum is taken in sample order by one invocation, nothing is atomic, and
//! how the work is split into dispatches changes nothing.
//!
//! Large bakes are split twice. The probes go in groups whose work buffers stay inside
//! [`WORK_BUDGET`], which a 4 GB card can spare beside a running editor; and the two heavy
//! passes of a group go in dispatches sized as the bake goes so that each takes about
//! [`TARGET_DISPATCH_MS`] -- far inside the two seconds Windows gives a GPU before it resets
//! the driver (TDR) -- starting from a guess of `FIRST_DISPATCH_RAYS` rays that counts the
//! scene's lights.

pub(crate) mod random;
pub mod sky;
pub mod view;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ackee_asset::probes::{Probe, ProbeVolumeData, SH_L0, SH_L1};
use glam::Vec3;
use wgpu::util::DeviceExt;

use crate::scene::{BakeScene, Sky};
use crate::tracer::{BakeSettings, finish_probe};
use sky::AtmosphereTable;

const SHADER: &str = concat!(include_str!("bake.wgsl"), include_str!("view.wgsl"));

/// How long one dispatch should take. Windows resets a driver whose GPU has been busy with one
/// packet of work for two seconds (TDR); a tenth of a second leaves room for a GPU several times
/// slower than the one a dispatch was sized on.
pub const TARGET_DISPATCH_MS: f32 = 100.0;

/// The most the per-dispatch work buffers (path lengths, sample starts, sample records) may
/// take together.
pub const WORK_BUDGET: u64 = 96 << 20;

/// The largest buffer the bake asks the device for, whatever the adapter allows.
const LARGEST_BUFFER: u64 = 1 << 30;

/// Rays the first dispatch of each heavy pass is sized for, before it has timed anything: a few
/// milliseconds on a fast GPU, far inside the limit on a slow one.
const FIRST_DISPATCH_RAYS: u64 = 1 << 20;

/// The most invocations one dispatch is given, however fast the GPU.
const MAX_SLICE: u64 = 1 << 26;

const WORKGROUP: u32 = 64;

/// A GPU, ready to bake.
pub struct GpuBaker {
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    pipelines: Pipelines,
    lost: Arc<AtomicBool>,
    /// The last atmosphere tabulated, and its table: the volumes of one scene share a sky.
    atmosphere: Option<(Sky, Arc<AtmosphereTable>)>,
    /// The most invocations a dispatch and probes a group may have (for the tests, which
    /// split a bake finely to show that splitting changes nothing).
    split: (u64, u64),
}

impl std::fmt::Debug for GpuBaker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuBaker")
            .field("adapter", &self.adapter_name())
            .finish_non_exhaustive()
    }
}

struct Pipelines {
    lengths: wgpu::ComputePipeline,
    chain: wgpu::ComputePipeline,
    shade: wgpu::ComputePipeline,
    reduce: wgpu::ComputePipeline,
    random: wgpu::ComputePipeline,
    /// The reference view's (Phase 48b, `view.rs`).
    view: wgpu::ComputePipeline,
}

/// A probe to bake: where it is, how far its distances reach, and its index in its volume
/// (which picks its random numbers).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeRequest {
    pub position: Vec3,
    pub max_distance: f32,
    pub index: usize,
}

/// What one bake took, for `ackee bake`'s summary and the measurements in `docs/perf.md`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GpuTimings {
    /// Dispatches submitted.
    pub dispatches: u32,
    /// The slowest of them, in milliseconds.
    pub slowest_ms: f32,
    /// Milliseconds in each pass, summed over the dispatches: the lengths of every possible
    /// path, the chains of starts, the paths themselves and the sums.
    pub lengths_ms: f32,
    pub chain_ms: f32,
    pub shade_ms: f32,
    pub reduce_ms: f32,
    /// Milliseconds tabulating the sky on the CPU (an atmosphere's table; 0 when it was
    /// already made for this sky, or the sky needs none).
    pub sky_ms: f32,
}

impl GpuBaker {
    /// Makes a headless device on the best GPU of the Full tier: the first backend of Vulkan,
    /// Direct3D 12 and Metal that has one, and on it a discrete GPU before an integrated one.
    /// `WGPU_BACKEND` narrows the backends tried. Software adapters (WARP, llvmpipe) are not
    /// used: the CPU bake is faster than a GPU emulated on the CPU.
    pub fn new() -> Result<Self, String> {
        pollster::block_on(Self::create())
    }

    async fn create() -> Result<Self, String> {
        let allowed = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        // One backend at a time, in order, stopping at the first with a GPU: listing
        // Direct3D 12's adapters takes two seconds on this machine, four times what Vulkan
        // takes, and a machine with Vulkan never needs it.
        let mut chosen = None;
        for backend in [
            wgpu::Backends::VULKAN,
            wgpu::Backends::DX12,
            wgpu::Backends::METAL,
        ] {
            if !allowed.contains(backend) {
                continue;
            }
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: backend,
                ..wgpu::InstanceDescriptor::new_without_display_handle_from_env()
            });
            let mut adapters: Vec<wgpu::Adapter> = instance
                .enumerate_adapters(backend)
                .await
                .into_iter()
                .filter(full_tier)
                .collect();
            adapters.sort_by_key(|adapter| match adapter.get_info().device_type {
                wgpu::DeviceType::DiscreteGpu => 0,
                wgpu::DeviceType::IntegratedGpu => 1,
                wgpu::DeviceType::VirtualGpu => 2,
                _ => 3,
            });
            if let Some(adapter) = adapters.into_iter().next() {
                chosen = Some(adapter);
                break;
            }
        }
        let Some(adapter) = chosen else {
            return Err(
                "no GPU of the Full tier was found (Vulkan, Direct3D 12 or Metal with compute \
                 shaders and eight storage buffers a stage); bake on the CPU instead"
                    .to_owned(),
            );
        };
        let info = adapter.get_info();
        let adapter_limits = adapter.limits();
        let mut limits = wgpu::Limits::default();
        limits.max_storage_buffer_binding_size = limits.max_storage_buffer_binding_size.max(
            adapter_limits
                .max_storage_buffer_binding_size
                .min(LARGEST_BUFFER),
        );
        limits.max_buffer_size = limits
            .max_buffer_size
            .max(adapter_limits.max_buffer_size.min(LARGEST_BUFFER));
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("ackee bake"),
                required_features: wgpu::Features::empty(),
                required_limits: limits,
                ..Default::default()
            })
            .await
            .map_err(|e| format!("cannot open {} for baking: {e}", describe(&info)))?;
        let lost = Arc::new(AtomicBool::new(false));
        {
            let lost = Arc::clone(&lost);
            device.set_device_lost_callback(move |_, _| lost.store(true, Ordering::SeqCst));
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ackee bake"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipelines = Pipelines {
            lengths: pipeline("lengths_pass"),
            chain: pipeline("chain_pass"),
            shade: pipeline("shade_pass"),
            reduce: pipeline("reduce_pass"),
            random: pipeline("random_pass"),
            view: pipeline("view_pass"),
        };
        if let Some(error) = scope.pop().await {
            return Err(format!(
                "the bake shader does not build on {}: {error}",
                describe(&info)
            ));
        }
        Ok(Self {
            device,
            queue,
            info,
            pipelines,
            lost,
            atmosphere: None,
            split: (MAX_SLICE, u64::MAX),
        })
    }

    /// Splits every bake into dispatches of at most `invocations` invocations and groups of at
    /// most `probes` probes, however fast the GPU and however much memory it has. For the
    /// tests: the results are the same bytes however a bake is split.
    #[doc(hidden)]
    pub fn split_finely(&mut self, invocations: u64, probes: u64) {
        self.split = (invocations.max(u64::from(WORKGROUP)), probes.max(1));
    }

    /// The GPU and backend, for messages: "NVIDIA GeForce RTX 4070 (Vulkan)".
    pub fn adapter_name(&self) -> String {
        describe(&self.info)
    }

    /// Bakes the probes of a volume from `min` to `max`, as [`crate::tracer::bake_volume`]
    /// does on the CPU.
    pub fn bake_volume(
        &mut self,
        scene: &BakeScene,
        min: Vec3,
        max: Vec3,
        counts: [u32; 3],
        settings: BakeSettings,
    ) -> Result<ProbeVolumeData, String> {
        self.bake_volume_timed(scene, min, max, counts, settings)
            .map(|(volume, _)| volume)
    }

    /// [`Self::bake_volume`], and how the work was split.
    pub fn bake_volume_timed(
        &mut self,
        scene: &BakeScene,
        min: Vec3,
        max: Vec3,
        counts: [u32; 3],
        settings: BakeSettings,
    ) -> Result<(ProbeVolumeData, GpuTimings), String> {
        let mut volume = ProbeVolumeData {
            min: min.to_array(),
            max: max.max(min + Vec3::splat(1e-3)).to_array(),
            counts,
            probes: Vec::new(),
        };
        let count = ProbeVolumeData::probe_count(counts);
        let probes: Vec<ProbeRequest> = (0..count)
            .map(|index| ProbeRequest {
                position: volume.position(volume.cell(index)),
                max_distance: volume.max_distance(),
                index,
            })
            .collect();
        let (probes, timings) = self.bake_probes_timed(scene, &probes, settings)?;
        volume.probes = probes;
        Ok((volume, timings))
    }

    /// One probe, as [`crate::tracer::bake_probe`] bakes it on the CPU.
    pub fn bake_probe(
        &mut self,
        scene: &BakeScene,
        position: Vec3,
        max_distance: f32,
        index: usize,
        settings: BakeSettings,
    ) -> Result<Probe, String> {
        let request = ProbeRequest {
            position,
            max_distance,
            index,
        };
        let (probes, _) = self.bake_probes_timed(scene, &[request], settings)?;
        Ok(probes[0])
    }

    /// Any probes, each with the position, maximum distance and index (which picks its random
    /// numbers) [`crate::tracer::bake_probe`] would be given.
    pub fn bake_probes_timed(
        &mut self,
        scene: &BakeScene,
        requests: &[ProbeRequest],
        settings: BakeSettings,
    ) -> Result<(Vec<Probe>, GpuTimings), String> {
        if requests.is_empty() {
            return Ok((Vec::new(), GpuTimings::default()));
        }
        let samples = settings.samples.max(1);
        let bounces = settings.bounces;
        let candidates = u64::from(samples) * (u64::from(bounces) + 1);
        if candidates > u64::from(u32::MAX / 2) {
            return Err(format!(
                "{samples} samples of {bounces} bounces are more than the GPU bake can count; \
                 bake on the CPU"
            ));
        }

        let probes: Vec<u32> = requests
            .iter()
            .flat_map(|probe| {
                let (lo, hi) = random::split(random::probe_seed(settings.seed, probe.index));
                [
                    probe.position.x.to_bits(),
                    probe.position.y.to_bits(),
                    probe.position.z.to_bits(),
                    probe.max_distance.to_bits(),
                    lo,
                    hi,
                    0,
                    0,
                ]
            })
            .collect();
        let uploaded = self.upload(scene, &probes)?;

        let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let memory = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = self.dispatch(
            &uploaded,
            requests.len() as u64,
            samples,
            bounces,
            candidates,
        );
        let out_of_memory = pollster::block_on(memory.pop());
        let invalid = pollster::block_on(scope.pop());
        if let Some(error) = out_of_memory {
            return Err(format!(
                "{} ran out of memory baking: {error}",
                self.adapter_name()
            ));
        }
        if let Some(error) = invalid {
            return Err(format!("the GPU bake failed: {error}"));
        }
        let (sums, mut timings) = result?;
        timings.sky_ms = uploaded.sky_ms;
        let probes = sums
            .as_chunks::<16>()
            .0
            .iter()
            .map(|s| {
                let sh = [0, 4, 8, 12].map(|i| Vec3::new(s[i], s[i + 1], s[i + 2]));
                finish_probe(sh, s[3], s[7].to_bits(), samples)
            })
            .collect();
        Ok((probes, timings))
    }

    /// The scene's buffers.
    fn upload(&mut self, scene: &BakeScene, probes: &[u32]) -> Result<Uploaded, String> {
        let nodes = scene.bvh.gpu_nodes();
        let triangles: Vec<u32> = scene
            .bvh
            .triangles()
            .iter()
            .flat_map(|t| {
                let (e1, e2, n) = (t.b - t.a, t.c - t.a, t.normal());
                [
                    t.a.x.to_bits(),
                    t.a.y.to_bits(),
                    t.a.z.to_bits(),
                    t.material,
                    e1.x.to_bits(),
                    e1.y.to_bits(),
                    e1.z.to_bits(),
                    0,
                    e2.x.to_bits(),
                    e2.y.to_bits(),
                    e2.z.to_bits(),
                    0,
                    n.x.to_bits(),
                    n.y.to_bits(),
                    n.z.to_bits(),
                    0,
                ]
            })
            .collect();

        let mut table: Vec<[f32; 4]> = Vec::new();
        let material_offset = table.len() as u32;
        for m in &scene.materials {
            table.push(
                m.albedo
                    .extend(f32::from(u8::from(m.double_sided)))
                    .to_array(),
            );
            table.push(m.emissive.extend(0.0).to_array());
        }
        let directional_offset = table.len() as u32;
        for light in &scene.directional {
            table.push(light.direction.extend(0.0).to_array());
            table.push(light.radiance.extend(0.0).to_array());
        }
        let local_offset = table.len() as u32;
        for light in &scene.local {
            let (direction, scale, offset) = light.cone.unwrap_or((Vec3::ZERO, 0.0, 0.0));
            table.push(light.position.extend(light.range).to_array());
            table.push(light.color.extend(offset).to_array());
            table.push(direction.extend(scale).to_array());
        }

        let mut sky_ms = 0.0;
        let (sky_kind, sky_size, sky_rows, sky_vector, sky_data) = match &scene.sky {
            Sky::None => (0, 0, 0, [0.0; 4], Vec::new()),
            Sky::Hemisphere(ambient) => (1, 0, 0, ambient.extend(0.0).to_array(), Vec::new()),
            Sky::Environment(cube, intensity) => (
                2,
                cube.size,
                0,
                [*intensity, 0.0, 0.0, 0.0],
                sky::cube_floats(cube),
            ),
            Sky::Atmosphere {
                air,
                altitude_km,
                sun,
                sun_colour,
            } => {
                let table = match &self.atmosphere {
                    Some((cached, table)) if *cached == scene.sky => Arc::clone(table),
                    _ => {
                        let started = Instant::now();
                        let table =
                            Arc::new(AtmosphereTable::build(air, *altitude_km, *sun, *sun_colour));
                        self.atmosphere = Some((scene.sky.clone(), Arc::clone(&table)));
                        sky_ms = started.elapsed().as_secs_f32() * 1000.0;
                        table
                    }
                };
                let [x, z] = table.sun_across;
                (
                    3,
                    sky::COLUMNS,
                    sky::HALF_ROWS,
                    [x, table.horizon, z, 0.0],
                    table.texels.iter().flatten().copied().collect(),
                )
            }
        };

        let header = [
            0u32, // probe_base, per dispatch
            0,    // probe_count, per dispatch
            0,    // samples
            0,    // bounces
            0,    // candidates
            nodes.len() as u32 / 8,
            material_offset,
            directional_offset,
            scene.directional.len() as u32,
            local_offset,
            scene.local.len() as u32,
            sky_kind,
            sky_size,
            sky_rows,
            0,
            0,
        ];

        let limit = self.device.limits().max_storage_buffer_binding_size;
        let storage = |label: &str, bytes: &[u8]| -> Result<wgpu::Buffer, String> {
            // Bindings may not be empty: an empty table is one zero element.
            let padded;
            let contents = if bytes.is_empty() {
                padded = [0u8; 64];
                &padded[..]
            } else {
                bytes
            };
            if contents.len() as u64 > limit {
                return Err(format!(
                    "the scene's {label} take {} MiB, more than the {} MiB a buffer may have \
                     on {}; bake on the CPU",
                    contents.len() >> 20,
                    limit >> 20,
                    describe(&self.info)
                ));
            }
            Ok(self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some(label),
                    contents,
                    usage: wgpu::BufferUsages::STORAGE,
                }))
        };
        Ok(Uploaded {
            header,
            sky_ms,
            sky: sky_vector,
            nodes: storage("BVH nodes", bytemuck::cast_slice(&nodes))?,
            triangles: storage("triangles", bytemuck::cast_slice(&triangles))?,
            table: storage("materials and lights", bytemuck::cast_slice(&table))?,
            sky_data: storage("sky", bytemuck::cast_slice(&sky_data))?,
            probes: storage("probes", bytemuck::cast_slice(probes))?,
        })
    }

    /// Runs the four passes over every probe, a dispatch of whole probes at a time, and reads
    /// back each probe's sums (16 floats).
    fn dispatch(
        &self,
        scene: &Uploaded,
        count: u64,
        samples: u32,
        bounces: u32,
        candidates: u64,
    ) -> Result<(Vec<f32>, GpuTimings), String> {
        let limits = self.device.limits();
        let binding = limits.max_storage_buffer_binding_size;
        // Bytes a probe needs in each work buffer.
        let lengths_bytes = candidates * 4;
        let starts_bytes = u64::from(samples) * 4;
        let records_bytes = u64::from(samples) * 16;
        let per_probe = lengths_bytes + starts_bytes + records_bytes;
        let most = (WORK_BUDGET / per_probe)
            .min(binding / records_bytes)
            .min(binding / lengths_bytes)
            // Invocation indices stay inside 31 bits, and probe indices inside a dispatch's
            // one dimension.
            .min((1u64 << 31) / candidates)
            .min(u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(WORKGROUP))
            .min(self.split.1)
            .min(count);
        if most == 0 {
            return Err(format!(
                "one probe of {samples} samples and {bounces} bounces needs {} MiB of work \
                 buffers, more than the GPU bake allows itself; lower the samples or bake on \
                 the CPU",
                per_probe >> 20
            ));
        }
        let work = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: size.max(16),
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let lengths = work("bake lengths", most * lengths_bytes, storage);
        let starts = work("bake starts", most * starts_bytes, storage);
        let records = work("bake records", most * records_bytes, storage);
        let sums_size = count * 64;
        let sums = work(
            "bake sums",
            sums_size,
            storage | wgpu::BufferUsages::COPY_SRC,
        );
        let params = work(
            "bake params",
            80,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let entries = Bindings {
            params: &params,
            scene,
            lengths: &lengths,
            starts: &starts,
            records: &records,
            sums: &sums,
        };
        let groups = [
            entries.group(&self.device, &self.pipelines.lengths, &[0, 1, 2, 3, 5, 6]),
            entries.group(&self.device, &self.pipelines.chain, &[0, 6, 7]),
            entries.group(
                &self.device,
                &self.pipelines.shade,
                &[0, 1, 2, 3, 4, 5, 7, 8],
            ),
            entries.group(&self.device, &self.pipelines.reduce, &[0, 5, 7, 8, 9]),
        ];

        let mut timings = GpuTimings::default();
        // How many invocations of each heavy pass go in one dispatch, learned as the bake goes.
        // A path of the lengths pass is at most `bounces` closest-hit rays; a path of the shade
        // pass is up to `bounces + 1` of them, each with a shadow ray to every light.
        let lights = (scene.header[8] + scene.header[10]) as u64;
        let mut lengths_slice = FIRST_DISPATCH_RAYS / u64::from(bounces.max(1));
        let mut shade_slice = FIRST_DISPATCH_RAYS / ((u64::from(bounces) + 1) * (1 + lights));
        let mut base = 0u64;
        while base < count {
            let probes = most.min(count - base);
            let mut header = scene.header;
            header[0] = base as u32;
            header[1] = probes as u32;
            header[2] = samples;
            header[3] = bounces;
            header[4] = candidates as u32;
            let sliced = Sliced {
                params: &params,
                header,
                sky: scene.sky,
            };
            timings.lengths_ms += self.run_sliced(
                &self.pipelines.lengths,
                &groups[0],
                &sliced,
                probes * candidates,
                &mut lengths_slice,
                &mut timings,
            )?;
            sliced.write(&self.queue, 0, 0);
            timings.chain_ms +=
                self.run(&self.pipelines.chain, &groups[1], probes, &mut timings)?;
            timings.shade_ms += self.run_sliced(
                &self.pipelines.shade,
                &groups[2],
                &sliced,
                probes * u64::from(samples),
                &mut shade_slice,
                &mut timings,
            )?;
            sliced.write(&self.queue, 0, 0);
            timings.reduce_ms +=
                self.run(&self.pipelines.reduce, &groups[3], probes, &mut timings)?;
            base += probes;
        }

        let staging = work(
            "bake readback",
            sums_size,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("bake readback"),
            });
        encoder.copy_buffer_to_buffer(&sums, 0, &staging, 0, sums_size);
        self.queue.submit([encoder.finish()]);
        let (sender, receiver) = std::sync::mpsc::channel();
        staging
            .slice(..sums_size)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = sender.send(result);
            });
        self.wait()?;
        receiver
            .recv()
            .map_err(|_| "the GPU bake's results never arrived".to_owned())?
            .map_err(|e| format!("cannot read the GPU bake's results: {e}"))?;
        let view = staging
            .slice(..sums_size)
            .get_mapped_range()
            .map_err(|e| format!("cannot read the GPU bake's results: {e}"))?;
        let floats: Vec<f32> = bytemuck::cast_slice(&view).to_vec();
        drop(view);
        staging.unmap();
        Ok((floats, timings))
    }

    /// One heavy pass over `threads` invocations, in dispatches of `slice` that each take
    /// about [`TARGET_DISPATCH_MS`]: the slice is resized on every dispatch from how long the
    /// last one took. The timings change how the work is split, never what it computes.
    /// Returns the time the pass took in all.
    fn run_sliced(
        &self,
        pipeline: &wgpu::ComputePipeline,
        group: &wgpu::BindGroup,
        sliced: &Sliced,
        threads: u64,
        slice: &mut u64,
        timings: &mut GpuTimings,
    ) -> Result<f32, String> {
        let mut total = 0.0;
        let mut offset = 0u64;
        while offset < threads {
            let largest = self.split.0;
            let count = (*slice)
                .clamp(u64::from(WORKGROUP), largest)
                .min(threads - offset);
            sliced.write(&self.queue, offset as u32, count as u32);
            let ms = self.run(pipeline, group, count, timings)?;
            total += ms;
            offset += count;
            // Only a full slice says how long one takes.
            if count == (*slice).clamp(u64::from(WORKGROUP), largest) {
                let scale = (TARGET_DISPATCH_MS / ms.max(0.05)).clamp(0.5, 4.0);
                *slice = ((count as f32 * scale) as u64).clamp(u64::from(WORKGROUP), largest);
            }
        }
        Ok(total)
    }

    /// One pass over `threads` invocations, waited for; returns how long it took.
    fn run(
        &self,
        pipeline: &wgpu::ComputePipeline,
        group: &wgpu::BindGroup,
        threads: u64,
        timings: &mut GpuTimings,
    ) -> Result<f32, String> {
        let workgroups = threads.div_ceil(u64::from(WORKGROUP));
        let width = workgroups.min(u64::from(
            self.device.limits().max_compute_workgroups_per_dimension,
        ));
        let height = workgroups.div_ceil(width.max(1));
        let started = Instant::now();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("bake"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.dispatch_workgroups(width as u32, height as u32, 1);
        }
        self.queue.submit([encoder.finish()]);
        self.wait()?;
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        timings.dispatches += 1;
        timings.slowest_ms = timings.slowest_ms.max(ms);
        Ok(ms)
    }

    fn wait(&self) -> Result<(), String> {
        let result = self.device.poll(wgpu::PollType::wait_indefinitely());
        if self.lost.load(Ordering::SeqCst) {
            return Err(format!(
                "{} stopped responding during the bake (the driver may have reset it); bake \
                 on the CPU, or with fewer samples",
                self.adapter_name()
            ));
        }
        result
            .map(|_| ())
            .map_err(|e| format!("waiting for the GPU bake failed: {e}"))
    }

    /// The first `count` draws of the stream probe `index` of a bake seeded `seed` takes, as
    /// the shader computes them. For the tests, which hold them to the CPU's generator.
    #[doc(hidden)]
    pub fn random_draws(
        &mut self,
        seed: u64,
        index: usize,
        count: u32,
    ) -> Result<Vec<f32>, String> {
        let (lo, hi) = random::split(random::probe_seed(seed, index));
        let probes = [0u32, 0, 0, 0, lo, hi, 0, 0];
        let scene = BakeScene {
            bvh: crate::bvh::Bvh::new(Vec::new()),
            materials: Vec::new(),
            directional: Vec::new(),
            local: Vec::new(),
            sky: Sky::None,
        };
        let uploaded = self.upload(&scene, &probes)?;
        let size = u64::from(count.max(1)) * 16;
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let records = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bake random"),
            size,
            usage,
            mapped_at_creation: false,
        });
        let mut header = uploaded.header;
        header[2] = count;
        let mut bytes: Vec<u8> = bytemuck::cast_slice(&header).to_vec();
        bytes.extend_from_slice(bytemuck::cast_slice(&uploaded.sky));
        let params = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bake params"),
                contents: &bytes,
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let dummy = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let entries = Bindings {
            params: &params,
            scene: &uploaded,
            lengths: &dummy,
            starts: &dummy,
            records: &records,
            sums: &dummy,
        };
        let group = entries.group(&self.device, &self.pipelines.random, &[0, 5, 8]);
        let mut timings = GpuTimings::default();
        self.run(
            &self.pipelines.random,
            &group,
            u64::from(count),
            &mut timings,
        )?;
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bake random readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_buffer_to_buffer(&records, 0, &staging, 0, size);
        self.queue.submit([encoder.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.wait()?;
        let view = staging
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let values: Vec<f32> = bytemuck::cast_slice::<u8, f32>(&view)
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| v[0])
            .take(count as usize)
            .collect();
        Ok(values)
    }
}

/// The first `count` draws probe `index` of a bake seeded `seed` takes on the CPU
/// ([`crate::tracer`]'s generator), for the tests to hold [`GpuBaker::random_draws`] to.
#[doc(hidden)]
pub fn cpu_draws(seed: u64, index: usize, count: u32) -> Vec<f32> {
    let mut rng = crate::tracer::Rng::new(random::probe_seed(seed, index));
    (0..count).map(|_| rng.next_f32()).collect()
}

/// Whether an adapter can run the bake: the Full tier's compute shaders and storage buffers,
/// on hardware.
fn full_tier(adapter: &wgpu::Adapter) -> bool {
    let info = adapter.get_info();
    let downlevel = adapter.get_downlevel_capabilities();
    let limits = adapter.limits();
    // `ACKEE_BAKE_SOFTWARE=1` lets a software adapter bake, for machines (and CI containers)
    // with no GPU, where it is slow but checks the shader.
    let software_allowed = std::env::var_os("ACKEE_BAKE_SOFTWARE").is_some_and(|v| v == "1");
    (info.device_type != wgpu::DeviceType::Cpu || software_allowed)
        && info.backend != wgpu::Backend::Gl
        && downlevel
            .flags
            .contains(wgpu::DownlevelFlags::COMPUTE_SHADERS)
        && limits.max_storage_buffers_per_shader_stage >= 8
        && limits.max_compute_workgroup_size_x >= WORKGROUP
        && limits.max_compute_invocations_per_workgroup >= WORKGROUP
}

fn describe(info: &wgpu::AdapterInfo) -> String {
    let backend = match info.backend {
        wgpu::Backend::Vulkan => "Vulkan",
        wgpu::Backend::Dx12 => "Direct3D 12",
        wgpu::Backend::Metal => "Metal",
        _ => "other backend",
    };
    format!("{} ({backend})", info.name)
}

/// The uniform header of one group of probes, written before each dispatch with the first of
/// its invocations and how many there are.
struct Sliced<'a> {
    params: &'a wgpu::Buffer,
    header: [u32; 16],
    sky: [f32; 4],
}

impl Sliced<'_> {
    fn write(&self, queue: &wgpu::Queue, offset: u32, count: u32) {
        let mut header = self.header;
        header[14] = offset;
        header[15] = count;
        let mut bytes: Vec<u8> = bytemuck::cast_slice(&header).to_vec();
        bytes.extend_from_slice(bytemuck::cast_slice(&self.sky));
        queue.write_buffer(self.params, 0, &bytes);
    }
}

/// A scene on the GPU.
struct Uploaded {
    /// The uniform header's 16 words; the per-dispatch ones are filled in as it goes.
    header: [u32; 16],
    /// The sky's vector (see `Params::sky` in `bake.wgsl`).
    sky: [f32; 4],
    /// How long tabulating the sky took, in milliseconds.
    sky_ms: f32,
    nodes: wgpu::Buffer,
    triangles: wgpu::Buffer,
    table: wgpu::Buffer,
    sky_data: wgpu::Buffer,
    probes: wgpu::Buffer,
}

/// Every binding of `bake.wgsl`, by number.
struct Bindings<'a> {
    params: &'a wgpu::Buffer,
    scene: &'a Uploaded,
    lengths: &'a wgpu::Buffer,
    starts: &'a wgpu::Buffer,
    records: &'a wgpu::Buffer,
    sums: &'a wgpu::Buffer,
}

impl Bindings<'_> {
    fn buffer(&self, binding: u32) -> &wgpu::Buffer {
        match binding {
            0 => self.params,
            1 => &self.scene.nodes,
            2 => &self.scene.triangles,
            3 => &self.scene.table,
            4 => &self.scene.sky_data,
            5 => &self.scene.probes,
            6 => self.lengths,
            7 => self.starts,
            8 => self.records,
            _ => self.sums,
        }
    }

    /// A bind group of the bindings a pass uses (its layout is the one the shader implies).
    fn group(
        &self,
        device: &wgpu::Device,
        pipeline: &wgpu::ComputePipeline,
        bindings: &[u32],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = bindings
            .iter()
            .map(|&binding| wgpu::BindGroupEntry {
                binding,
                resource: self.buffer(binding).as_entire_binding(),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bake"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }
}

/// The shader writes the spherical harmonic constants out; they must still be the asset's.
const _: () = {
    assert!(SH_L0 == 0.282_095);
    assert!(SH_L1 == 0.488_603);
};
