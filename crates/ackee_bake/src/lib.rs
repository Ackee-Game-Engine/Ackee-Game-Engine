//! Light baking: fills a scene's light probe volumes with the indirect light a path tracer
//! finds in it, on the CPU or on a GPU.
//!
//! - [`scene::gather`] turns a scene file into triangles (material base colors and emissive
//!   factors), lights in the renderer's units, the sky and the volumes to bake.
//! - [`bvh::Bvh`] answers the ray queries.
//! - [`tracer::bake_volume`] traces each probe (in parallel, with fixed seeds, so bakes are
//!   deterministic).
//!
//! [`bake_scene_file`] does all of it for a scene on disk; `ackee bake` and the editor's Bake
//! Lighting call it, through a [`Baker`] when they are asked for the GPU.
//!
//! [`gpu::GpuBaker`] traces the same paths with the same random numbers in a compute shader
//! ([`BakeDevice::Gpu`], `ackee bake --gpu`). The CPU is the default everywhere: its bakes are
//! the same bytes on every machine, which is what the probe files committed beside the samples
//! and the parity runs rely on, while a GPU bake is the same bytes only on one GPU and driver
//! and differs from the CPU's in the last bits of its floating point.
//!
//! A volume that names [`times`](ackee_scene::format::LightProbesDesc::times) is baked once per
//! hour of the day instead of once, with the sun where the clock puts it ([`SkyTime`]), into
//! one file per keyframe (`lighting/yard.06.00.probes`). `ackee_engine::probe_keyframes` loads
//! them and follows the clock between them.
//!
//! The same BVH answers a second question for a different customer:
//! [`sky_exposure::bake_sky_exposure`] fills a terrain's sky-exposure and puddle map, which
//! `ackee cook` writes beside the manifest and the weather's surface grid reads.

pub mod bvh;
pub mod gpu;
pub mod impostor;
pub mod mesh_maps;
pub mod reference;
pub mod scene;
pub mod sky_exposure;
pub mod sky_exposure_gpu;
pub mod tracer;

use std::path::{Path, PathBuf};

use ackee_asset::probes::ProbeVolumeData;
use ackee_scene::format::SceneFile;

/// How a keyframe hour is spelled, for anything that reports on a bake without depending on
/// the scene format itself (`ackee bake`'s listing).
pub use ackee_scene::format::format_hour;
pub use gpu::GpuBaker;
pub use scene::{HORIZON_FADE_DEGREES, SkyTime, horizon_fade};
pub use tracer::BakeSettings;

use glam::Vec3;

/// Where a bake traces its paths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BakeDevice {
    /// The deterministic CPU path tracer, on the engine's thread pool: the same bytes on every
    /// machine. The default.
    #[default]
    Cpu,
    /// The same path tracer in a compute shader ([`gpu`]): the same bytes run to run on one GPU
    /// and driver, within a stated tolerance of the CPU's.
    Gpu,
}

impl BakeDevice {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
        }
    }
}

/// A rate (probes a second) as a bake's summary prints it: whole numbers from 10 up, and two
/// decimals below, where an outdoor bake on the CPU can be.
pub fn format_rate(rate: f64) -> String {
    if rate >= 10.0 {
        format!("{rate:.0}")
    } else {
        format!("{rate:.2}")
    }
}

/// A tracer to bake with: the CPU, or a GPU device made for baking. The GPU's device and
/// shaders are made once, in [`Baker::new`], and serve every volume baked with it.
#[derive(Debug, Default)]
pub struct Baker {
    gpu: Option<GpuBaker>,
    traced: std::time::Duration,
}

impl Baker {
    /// The CPU path tracer.
    pub fn cpu() -> Self {
        Self::default()
    }

    /// A baker on `device`. Asking for the GPU fails, with the reason, where no GPU of the
    /// Full tier can be opened.
    pub fn new(device: BakeDevice) -> Result<Self, String> {
        match device {
            BakeDevice::Cpu => Ok(Self::cpu()),
            BakeDevice::Gpu => GpuBaker::new().map(|gpu| Self {
                gpu: Some(gpu),
                ..Self::default()
            }),
        }
    }

    /// A baker on `device`, or on the CPU with the reason the GPU could not be had.
    pub fn new_or_cpu(device: BakeDevice) -> (Self, Option<String>) {
        match Self::new(device) {
            Ok(baker) => (baker, None),
            Err(reason) => (Self::cpu(), Some(reason)),
        }
    }

    pub fn device(&self) -> BakeDevice {
        match self.gpu {
            Some(_) => BakeDevice::Gpu,
            None => BakeDevice::Cpu,
        }
    }

    /// What it bakes on, for messages: "CPU" or "GPU: NVIDIA GeForce RTX 4070 (Vulkan)".
    pub fn description(&self) -> String {
        match &self.gpu {
            Some(gpu) => format!("GPU: {}", gpu.adapter_name()),
            None => "CPU".to_owned(),
        }
    }

    /// The time spent tracing so far: in [`Self::bake_volume`], which for the GPU includes
    /// uploading the scene and tabulating its sky, but not loading the scene or opening the
    /// device. The measure of a bake's speed, as probes over it.
    pub fn traced(&self) -> std::time::Duration {
        self.traced
    }

    /// The GPU, when baking on one.
    pub fn gpu(&mut self) -> Option<&mut GpuBaker> {
        self.gpu.as_mut()
    }

    /// One volume of a gathered scene: [`tracer::bake_volume`] or [`GpuBaker::bake_volume`].
    pub fn bake_volume(
        &mut self,
        scene: &scene::BakeScene,
        min: Vec3,
        max: Vec3,
        counts: [u32; 3],
        settings: BakeSettings,
    ) -> Result<ProbeVolumeData, String> {
        let started = std::time::Instant::now();
        let volume = match &mut self.gpu {
            Some(gpu) => gpu.bake_volume(scene, min, max, counts, settings),
            None => Ok(tracer::bake_volume(scene, min, max, counts, settings)),
        };
        self.traced += started.elapsed();
        volume
    }

    /// [`bake_scene`] on this baker.
    pub fn bake_scene(
        &mut self,
        scene: &SceneFile,
        asset_root: &Path,
    ) -> Result<Vec<BakedVolume>, String> {
        let scene = scene
            .resolve_prefabs(asset_root)
            .map_err(|e| e.to_string())?;
        let mut baked = Vec::new();
        // The still volumes first, from the scene as it was written: one gather, one sky, no
        // clock.
        let (still, volumes) = scene::gather(&scene, asset_root)?;
        let keyframed: Vec<_> = volumes
            .iter()
            .filter(|volume| !volume.desc.times.is_empty())
            .cloned()
            .collect();
        for volume in volumes.iter().filter(|v| v.desc.times.is_empty()) {
            baked.push(self.bake_one(&still, volume, asset_root, None)?);
        }
        // Then an hour at a time. The scene is gathered again per hour rather than re-lit in
        // place: what an hour changes is the sun, and the sun reaches the atmosphere table and
        // the hemisphere fallback as well as the light itself, so gathering is the one place
        // that knows how to put all three where the hour wants them. It costs a re-read of the
        // meshes per keyframe, which is nothing beside tracing a volume.
        let mut hours: Vec<f32> = keyframed
            .iter()
            .flat_map(|volume| volume.desc.keyframe_hours())
            .collect();
        hours.sort_by(f32::total_cmp);
        hours.dedup();
        for hour in hours {
            let wanted: Vec<_> = keyframed
                .iter()
                .filter(|volume| volume.desc.keyframe_hours().contains(&hour))
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let time = SkyTime::from_scene(&scene, hour);
            let (lit, _) = scene::gather_at(&scene, asset_root, Some(time))?;
            for volume in wanted {
                baked.push(self.bake_one(&lit, volume, asset_root, Some(hour))?);
            }
        }
        Ok(baked)
    }

    /// [`bake_scene_at`] on this baker.
    pub fn bake_scene_at(
        &mut self,
        scene: &SceneFile,
        asset_root: &Path,
        time: SkyTime,
    ) -> Result<Vec<BakedVolume>, String> {
        let scene = scene
            .resolve_prefabs(asset_root)
            .map_err(|e| e.to_string())?;
        let (lit, volumes) = scene::gather_at(&scene, asset_root, Some(time))?;
        volumes
            .iter()
            .map(|volume| self.bake_one(&lit, volume, asset_root, Some(time.hour)))
            .collect()
    }

    /// [`bake_scene_file`] on this baker.
    pub fn bake_scene_file(&mut self, path: &Path) -> Result<Vec<BakedVolume>, String> {
        let scene = SceneFile::load(path).map_err(|e| e.to_string())?;
        let root = path.parent().unwrap_or(Path::new("."));
        let baked = self.bake_scene(&scene, root)?;
        for volume in &baked {
            volume.write()?;
        }
        Ok(baked)
    }

    /// One volume, at one hour or at none.
    ///
    /// Every keyframe of a volume traces the same rays: the seed is the volume's, not the
    /// hour's. Correlated noise between two keyframes is noise that mostly cancels when the
    /// runtime blends them, and two independent seeds would make a blend shimmer where a single
    /// bake is merely grainy.
    fn bake_one(
        &mut self,
        scene: &scene::BakeScene,
        volume: &scene::VolumeRequest,
        asset_root: &Path,
        hour: Option<f32>,
    ) -> Result<BakedVolume, String> {
        let counts = ProbeVolumeData::counts_for(volume.desc.size, volume.desc.spacing);
        let settings = BakeSettings {
            samples: volume.desc.samples.max(1),
            bounces: volume.desc.bounces,
            ..Default::default()
        };
        let data = self.bake_volume(scene, volume.min(), volume.max(), counts, settings)?;
        let file = match hour {
            Some(hour) => volume.desc.keyframe_file(hour),
            None => volume.desc.file.clone(),
        };
        Ok(BakedVolume {
            name: volume.name.clone(),
            path: asset_root.join(file),
            hour,
            data,
        })
    }
}

/// A baked volume and the file it belongs in.
#[derive(Debug, Clone, PartialEq)]
pub struct BakedVolume {
    /// The entity's name, if it has one.
    pub name: Option<String>,
    /// Where to write it: the volume's `file` joined to the asset directory.
    pub path: PathBuf,
    /// The hour of the day this is a keyframe for, for a volume with
    /// [`times`](ackee_scene::format::LightProbesDesc::times). `None` is the one bake a volume
    /// without keyframes gets.
    pub hour: Option<f32>,
    pub data: ProbeVolumeData,
}

impl BakedVolume {
    /// Writes the cooked probe data.
    pub fn write(&self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        std::fs::write(
            &self.path,
            ackee_asset::cooked::encode_light_probes(&self.data),
        )
        .map_err(|e| format!("cannot write `{}`: {e}", self.path.display()))
    }
}

/// Bakes every light probe volume of a scene (with its prefabs resolved against
/// `asset_root`) on the CPU. Nothing is written.
///
/// A volume with [`times`](ackee_scene::format::LightProbesDesc::times) is baked once per
/// keyframe hour instead of once, with the lights flagged `sun` and `moon` where that hour
/// puts them; see [`bake_scene_at`]. Volumes without keyframes are baked exactly as before, so
/// a scene that names no hours produces the same bytes it always did.
pub fn bake_scene(scene: &SceneFile, asset_root: &Path) -> Result<Vec<BakedVolume>, String> {
    Baker::cpu().bake_scene(scene, asset_root)
}

/// Bakes every light probe volume of a scene at one hour of the day, whether or not the
/// volumes name keyframes: the lights flagged `sun` and `moon` are turned to where `time` puts
/// their bodies and faded out below the horizon, as `ackee_engine::weather` turns them at run
/// time. Nothing is written.
///
/// What a keyframe approximates, and the bake does not yet: a cooked HDR skybox is the sky it
/// was cooked as at every hour (only a procedural `sky_atmosphere` follows the sun), and at
/// night the atmosphere goes black rather than moonlit, because the sky is the sun scattered
/// and the sun has set. A moon-flagged light still lights surfaces directly, so a night
/// keyframe is moonlight without a moonlit sky.
pub fn bake_scene_at(
    scene: &SceneFile,
    asset_root: &Path,
    time: SkyTime,
) -> Result<Vec<BakedVolume>, String> {
    Baker::cpu().bake_scene_at(scene, asset_root, time)
}

/// Bakes a scene file's volumes (asset paths relative to its directory) and writes them.
pub fn bake_scene_file(path: &Path) -> Result<Vec<BakedVolume>, String> {
    Baker::cpu().bake_scene_file(path)
}
