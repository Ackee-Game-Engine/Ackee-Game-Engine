//! ABI 1.11 and 1.12 engine functions: named graphics settings, the window's resolution, raw
//! mouse motion and capture, looking inside save slots, and quitting.
//!
//! A game that wants an options menu needs to read and write the settings a scene's
//! `environment` sets up, while it runs. Settings are named rather than enumerated because the
//! renderer keeps gaining them and a name costs no ABI; an unknown name reads 0 and writes
//! false, so gameplay built against a later engine degrades instead of breaking.

use crate::api::HostState;
use ackee_abi_core::OptOut;

use ackee_ecs::World;
use ackee_platform::Input;
use ackee_render::backend;
use ackee_render::presentation::{self, present_mode_index};
use ackee_render::{ReflectionMode, Renderer, VsyncMode};
use ackee_scene::{
    EngineRequests, GraphicsOverrides, PendingMouseCapture, PendingResolution, PlayerSettings,
    QuitRequested, SavePeek,
};
use ackee_script_api::*;

/// The settings that are laid over the render-volume blend rather than written to the renderer
/// (see [`GraphicsOverrides`]).
const BLENDED: [&str; 15] = [
    "dynamic_gi",
    "reflections",
    "ray_traced_reflections",
    "reflection_resolution",
    "ambient_occlusion",
    "bloom",
    "tonemapping",
    "anti_aliasing",
    "upscaler_quality",
    "sharpness",
    "ray_reconstruction",
    "exposure",
    "toon",
    "outline",
    "motion_blur",
];

/// The largest `motion_blur` strength: twice the scene's shutter, which the blend then holds
/// to a full one.
const MOTION_BLUR_MAX: f32 = 2.0;

/// Reads a setting: gameplay's own choice where it has made one, and otherwise what the live
/// renderer is doing. Switches read back as 0 or 1.
fn get(world: &World, name: &str) -> f32 {
    // The backend for the next start (Phase 28c): the player's saved choice, or what this run
    // was asked for. 0 auto, 1 Vulkan, 2 D3D12.
    if name == "backend" {
        let saved = world
            .resource::<PlayerSettings>()
            .and_then(|settings| settings.values.get(backend::BACKEND_SETTING).copied())
            .and_then(backend::BackendChoice::from_index);
        let asked = world
            .resource::<Renderer>()
            .and_then(|renderer| renderer.backend_outcome().chosen);
        return saved.or(asked).unwrap_or_default().index() as f32;
    }
    if let Some(value) = world
        .resource::<GraphicsOverrides>()
        .and_then(|overrides| overrides.0.get(name))
    {
        return *value;
    }
    let Some(renderer) = world.resource::<Renderer>() else {
        return 0.0;
    };
    let post = renderer.post_settings();
    match name {
        "dynamic_gi" => f32::from(renderer.probe_settings().enabled),
        "reflections" => f32::from(post.reflections.is_some()),
        "ray_traced_reflections" => f32::from(post.reflections.is_some_and(|r| match r.mode {
            ReflectionMode::RayTraced => true,
            ReflectionMode::Auto => renderer.caps().ray_query,
            ReflectionMode::ScreenSpace => false,
        })),
        "reflection_resolution" => f32::from(
            post.reflections
                .is_some_and(|r| r.resolution == ackee_render::ReflectionResolution::Full),
        ),
        "ambient_occlusion" => f32::from(post.ambient_occlusion.is_some()),
        // Toon shading and ink outlines, as the scene and its volumes left them.
        "toon" => f32::from(renderer.toon().is_some()),
        "outline" => f32::from(renderer.outline().is_some()),
        "bloom" => post.bloom_intensity,
        // The scene's motion blur as a strength: its shutter over the default one, 0 off.
        "motion_blur" => post.motion_blur.map_or(0.0, |blur| {
            blur.shutter / ackee_render::MotionBlur::default().shutter
        }),
        "tonemapping" => f32::from(post.tonemapping),
        "anti_aliasing" => match post.anti_aliasing {
            ackee_render::AntiAliasing::None => 0.0,
            ackee_render::AntiAliasing::Fxaa => 1.0,
            ackee_render::AntiAliasing::Taa => 2.0,
            ackee_render::AntiAliasing::Fsr => 3.0,
            ackee_render::AntiAliasing::Dlss => 4.0,
        },
        "upscaler_quality" => post.upscaler_quality.index() as f32,
        "sharpness" => post.sharpness,
        // Whether each upscaler runs as itself on this machine, rather than falling back.
        "upscaler_available_fsr" => {
            f32::from(renderer.upscaler_available(ackee_render::AntiAliasing::Fsr))
        }
        // What takes a frame to the window's size where no temporal upscaler does (the Downlevel
        // tier): 0 as the anti-aliasing mode has it, 1 FSR 1, 2 Apple MetalFX. And whether this
        // machine has MetalFX.
        "spatial_upscaler" => f32::from(ackee_render::metalfx::wanted() as u8),
        "upscaler_available_metalfx" => f32::from(ackee_render::metalfx::supported()),
        "upscaler_available_dlss" => {
            f32::from(renderer.upscaler_available(ackee_render::AntiAliasing::Dlss))
        }
        // Whether DLSS denoises traced reflections with Ray Reconstruction where it can, and
        // whether it can on this machine (DLSS, ray queries and the library all there).
        "ray_reconstruction" => f32::from(post.ray_reconstruction),
        "upscaler_available_ray_reconstruction" => {
            f32::from(renderer.ray_reconstruction_available())
        }
        // The network DLSS Super Resolution runs: 0 Auto (NVIDIA's default for each quality
        // mode), 1 Transformer, 2 CNN, as set. And what it runs: 1 Transformer or 2 CNN, 0 while
        // DLSS does not draw. A CNN request NGX did not take (a DLSS library without the CNN
        // model, or the NVIDIA app's model override) reads 1, which is what a menu shows as the
        // CNN model not being available.
        "dlss_model" => renderer.dlss_model().index() as f32,
        "dlss_model_active" => renderer
            .dlss_model_active()
            .map_or(0.0, |model| model.index() as f32),
        // Ray Reconstruction's model while it draws: always 1, Transformer, since the DLSS SDK
        // has no CNN model for it. 0 while it does not draw.
        "ray_reconstruction_model_active" => f32::from(renderer.ray_reconstruction_active()),
        // The multiplier of a manual exposure. A physical or a metered one has no single
        // number to give, and reads 0.
        "exposure" => match post.exposure {
            ackee_render::Exposure::Manual(value) => value,
            _ => 0.0,
        },
        "virtual_geometry_error" => renderer.virtual_geometry_settings().error,
        "render_scale" => renderer.render_scale(),
        // Whether rooms and portals cull what their walls hide (ADR 0064), as set; and, read
        // only, how many rooms the last frame reached (0 where it did not cull).
        "room_culling" => f32::from(renderer.room_culling()),
        "rooms_reached" => renderer.room_report().reached.len() as f32,
        // Whether virtual models trace their full-detail clusters where the GPU can (RTX Mega
        // Geometry, ADR 0063), as set; and, read only, whether this machine can at all, and
        // whether the last frame did.
        "mega_geometry" => f32::from(renderer.mega_geometry()),
        "mega_geometry_available" => f32::from(renderer.caps().mega_geometry),
        "mega_geometry_active" => f32::from(renderer.mega_geometry_active()),
        // Whether masked meshes trace through their opacity micromaps where the GPU can
        // (Phase 28h), as set; and, read only, whether this machine can at all.
        "opacity_micromaps" => f32::from(renderer.opacity_micromaps()),
        "opacity_micromaps_available" => f32::from(renderer.caps().opacity_micromaps),
        // Whether the forward pass tests against the pre-pass's depth instead of drawing its
        // own, as set (off by default).
        "depth_reuse" => f32::from(renderer.depth_reuse()),
        // The pipeline that draws the opaque scene (ADR 0069): the setting as set, 0 forward
        // and 1 deferred, or the project's where none is; and, read only, what the last frame
        // drew with and whether this machine can draw deferred at all (the Full tier).
        "render_pipeline" => renderer
            .render_pipeline_setting()
            .or(renderer.project_pipeline())
            .unwrap_or_default()
            .index() as f32,
        "render_pipeline_active" => renderer.render_pipeline_active().index() as f32,
        "render_pipeline_available_deferred" => f32::from(renderer.deferred_available()),
        // Whether a generated frame is presented between every two rendered ones, as set;
        // only a window acts on it. And whether this renderer can: a window, on the Full tier.
        "frame_generation" => f32::from(renderer.frame_generation()),
        "frame_generation_available" => f32::from(renderer.frame_generation_available()),
        // Dynamic resolution, as set: whether it is on, the GPU budget in milliseconds and
        // the render scales it moves between. Only a window acts on it. And the scale in use,
        // which is the fixed scale wherever it does not run.
        "dynamic_resolution" => f32::from(renderer.dynamic_resolution()),
        "dynamic_resolution_budget" => renderer.dynamic_resolution_settings().budget_ms,
        "dynamic_resolution_min" => renderer.dynamic_resolution_settings().min,
        "dynamic_resolution_max" => renderer.dynamic_resolution_settings().max,
        "dynamic_resolution_scale" => renderer.dynamic_resolution_scale(),
        // Presentation (ADR 0058). V-Sync as asked for, as a switch (1 where frames wait for
        // the display: `vsync_mode` 1 or 2) and as the mode, 0 off, 1 on, 2 adaptive and
        // 3 tearing; the frame rate limit in rendered frames a second, 0 for none.
        "vsync" => f32::from(renderer.vsync_mode().waits()),
        "vsync_mode" => renderer.vsync_mode().index() as f32,
        "frame_rate_limit" => renderer.frame_rate_limit(),
        // Read-only: what the display and the window's surface can do. The present mode in use
        // is 1 FIFO, 2 FIFO relaxed, 3 Mailbox and 4 Immediate, and 0 without a window; the
        // refresh rate is in hertz, 0 where it is not known.
        "present_mode" => renderer
            .present_mode()
            .map_or(0.0, |mode| present_mode_index(mode) as f32),
        "display_refresh_rate" => renderer.display_refresh_rate(),
        // The GPU driver's low latency mode (ADR 0126: NVIDIA Reflex): the mode asked for, 0
        // off, 1 on and 2 on with boost; and, read-only, the technology the window has for
        // it, 1 NVIDIA Reflex and 0 none, and the latency figures in milliseconds: the
        // engine's own measure, from a frame's input to its present, and the driver's, from
        // the simulation's start to the GPU finishing the frame (0 until it has reported).
        "low_latency" => renderer.low_latency().mode().index() as f32,
        "low_latency_available" => renderer
            .low_latency()
            .availability()
            .map_or(0.0, |technology| technology.index() as f32),
        "latency_ms" => renderer.low_latency().report().input_to_present_ms,
        "latency_driver_ms" => renderer
            .low_latency()
            .report()
            .driver
            .map_or(0.0, |driver| driver.total_ms),
        // The scalability settings (ADR 0071): what a graphics preset turns down. Each reads
        // what was set; `light_budget` reads what the tier allows of it, and the shadow
        // overrides read 0 where the scene's own settings stand.
        "texture_quality" => renderer.scalability().texture_quality as f32,
        "mesh_quality" => renderer.scalability().mesh_quality as f32,
        "lod_bias" => renderer.scalability().lod_bias,
        "foliage_density" => renderer.scalability().foliage_density,
        "foliage_distance" => renderer.scalability().foliage_distance,
        "terrain_detail" => renderer.scalability().terrain_detail,
        "shadow_resolution" => renderer.scalability().shadow_resolution as f32,
        "shadow_distance" => renderer.scalability().shadow_distance,
        "shadow_cascades" => renderer.scalability().shadow_cascades as f32,
        "light_budget" => renderer.light_budget() as f32,
        "fog_beams" => renderer.scalability().fog_beams as f32,
        "shadow_filter" => renderer.scalability().shadow_filter as f32,
        "particle_density" => renderer.scalability().particle_density,
        // Texture streaming (Phase 28i, ADR 0068): the budget streamed material textures are
        // held to, in MiB (0: off, every level loaded), as set; and read-only, what they take
        // on the GPU now, in MiB, and whether textures uploaded now stream (a budget set, on
        // the Full tier).
        "texture_budget_mb" => renderer.scalability().texture_budget_mb as f32,
        "texture_resident_mb" => {
            renderer.texture_streaming_stats().resident_bytes as f32 / (1u64 << 20) as f32
        }
        "texture_streaming_active" => f32::from(renderer.texture_streaming_active()),
        // Read-only: the GPU's own memory in GiB, which a preset picks its texture size by
        // (DESIGN: 512 under 5 GB). 0 where the driver was not asked (not Windows, or GL).
        "vram_gb" => renderer.caps().native.video_memory as f32 / (1u64 << 30) as f32,
        // Read-only: the rendering tier this machine runs, 2 Full and 1 Downlevel (ADR 0062),
        // so a game can size what it asks for to it -- a shorter far plane, fewer lights. A host
        // that does not know the name reads 0, which a game takes as "not told".
        "tier" => match renderer.caps().tier {
            ackee_render::Tier::Full => 2.0,
            ackee_render::Tier::Downlevel => 1.0,
        },
        // Read-only (Phase 28c): the backend this run renders on, 1 Vulkan, 2 D3D12, 3 GL,
        // 4 Metal, 5 WebGPU; whether it fell back from the one asked for; and whether this
        // machine has a GPU on each backend a menu could offer (asked once, the first time).
        "backend_active" => backend::backend_index(renderer.backend_outcome().active) as f32,
        "backend_fell_back" => f32::from(!renderer.backend_outcome().fell_back.is_empty()),
        "backend_available_vulkan" => f32::from(backend::available(
            ackee_render::wgpu::Backend::Vulkan,
            Some(renderer.backend_outcome().active),
        )),
        "backend_available_dx12" => f32::from(backend::available(
            ackee_render::wgpu::Backend::Dx12,
            Some(renderer.backend_outcome().active),
        )),
        _ => match name
            .strip_prefix("present_mode_available_")
            .and_then(presentation::present_mode_named)
        {
            Some(mode) => f32::from(renderer.supported_present_modes().contains(&mode)),
            None => 0.0,
        },
    }
}

/// Sets a setting. False for a name the engine doesn't know, or a setting this GPU can't do.
///
/// Most settings are not written to the renderer: they become the last layer of the
/// render-volume blend, which is what owns the renderer's settings and is worked out again
/// every frame, this one included. So the change shows in the frame it was asked for, and
/// nothing the scene or a volume does later takes it back.
fn set(world: &mut World, name: &str, value: f32) -> bool {
    // NaN hands a setting back: the override is removed and the scene, its volumes and the
    // weather's presets decide again. A game that sets its exposure at every start otherwise
    // keeps a storm from darkening anything, since the player's choice has the last word and
    // an override, once made, had no way of being unmade. Only a blended setting can be
    // handed back; the others are written to the renderer and have nothing to go back to.
    // The backend takes effect at the next start, so it is kept with the player's settings
    // (`player_settings.ron`) rather than written to anything running; NaN hands the choice
    // back to `[window] backend` (Phase 28c).
    if name == "backend" {
        let choice = match value.is_nan() {
            true => None,
            false => match backend::BackendChoice::from_index(f64::from(value)) {
                Some(choice) => Some(choice),
                None => return false,
            },
        };
        if world.resource::<PlayerSettings>().is_none() {
            world.insert_resource(PlayerSettings::default());
        }
        let settings = world
            .resource_mut::<PlayerSettings>()
            .expect("inserted above");
        let changed = match choice {
            Some(choice) => {
                let value = f64::from(choice.index());
                settings
                    .values
                    .insert(backend::BACKEND_SETTING.to_owned(), value)
                    != Some(value)
            }
            None => settings.values.remove(backend::BACKEND_SETTING).is_some(),
        };
        settings.dirty |= changed;
        return true;
    }
    // The pipeline (ADR 0069) is not blended -- two pipelines do not mix -- and is written
    // straight to the renderer, where NaN hands the choice back to the camera and the project.
    if name == ackee_render::deferred::PIPELINE_SETTING {
        let Some(renderer) = world.resource_mut::<Renderer>() else {
            return false;
        };
        let pipeline = match value.is_nan() {
            true => None,
            false => match ackee_render::RenderPipeline::from_index(value) {
                Some(pipeline) => Some(pipeline),
                None => return false,
            },
        };
        renderer.set_render_pipeline(pipeline);
        return true;
    }
    if value.is_nan() {
        if !BLENDED.contains(&name) {
            return false;
        }
        if let Some(overrides) = world.resource_mut::<GraphicsOverrides>() {
            overrides.0.remove(name);
        }
        return true;
    }
    // Whether the upscaler, or its quality, that gameplay chose last is still to be applied (the
    // blend does it in the next update): a scale asked for now is for that one.
    let upscaler_waits = name == "render_scale" && {
        let chosen = (get(world, "anti_aliasing"), get(world, "upscaler_quality"));
        world.resource::<Renderer>().is_some_and(|renderer| {
            let post = renderer.post_settings();
            let mode = match post.anti_aliasing {
                ackee_render::AntiAliasing::Fsr => 3.0,
                ackee_render::AntiAliasing::Dlss => 4.0,
                _ => 0.0,
            };
            chosen.0 >= 3.0 && chosen != (mode, post.upscaler_quality.index() as f32)
        })
    };
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return false;
    };
    if matches!(name, "anti_aliasing" | "upscaler_quality") {
        renderer.set_waiting_upscale(None);
    }
    let full_tier = renderer.caps().tier == ackee_render::Tier::Full;
    let traces = renderer.caps().ray_query;
    let on = value != 0.0;
    match name {
        "dynamic_gi" => {
            if !full_tier {
                return false;
            }
            // The clipmap is what probes trace where the GPU has no ray queries; it also backs
            // the reflection probes, so it follows the probes rather than being its own switch.
            // Nothing else sets it, so it is written straight to the renderer.
            let voxels = ackee_render::VoxelSettings {
                enabled: on,
                ..renderer.voxel_settings()
            };
            renderer.set_voxel_settings(voxels);
        }
        "reflections" | "reflection_resolution" if !full_tier => return false,
        "ray_traced_reflections" if !full_tier || (on && !traces) => return false,
        // 0 none, 1 FXAA, 2 TAA, 3 FSR, 4 DLSS. An upscaler this GPU cannot run is still
        // accepted: it falls back (DLSS to FSR, and below the Full tier either to TAA with
        // FSR 1), which is what `upscaler_available_*` is there to tell a menu beforehand.
        "anti_aliasing" if !(0.0..5.0).contains(&value) => return false,
        // 0 Native, 1 Quality, 2 Balanced, 3 Performance, 4 Ultra Performance.
        "upscaler_quality" if !(0.0..5.0).contains(&value) => return false,
        "sharpness" if !(0.0..=1.0).contains(&value) => return false,
        // 0 off, else a strength on the scene's shutter (the default one where the scene has
        // none): 1 is as set up.
        "motion_blur" if !(0.0..=MOTION_BLUR_MAX).contains(&value) => return false,
        // Read-only: what the machine can do is not a setting.
        "upscaler_available_fsr"
        | "upscaler_available_metalfx"
        | "upscaler_available_dlss"
        | "upscaler_available_ray_reconstruction"
        | "dlss_model_active"
        | "ray_reconstruction_model_active"
        | "frame_generation_available"
        | "dynamic_resolution_scale"
        | "present_mode"
        | "display_refresh_rate"
        | "low_latency_available"
        | "latency_ms"
        | "latency_driver_ms"
        | "tier"
        | "rooms_reached"
        | "mega_geometry_available"
        | "mega_geometry_active"
        | "backend_active"
        | "backend_fell_back"
        | "backend_available_vulkan"
        | "backend_available_dx12"
        | "vram_gb"
        | "texture_resident_mb"
        | "texture_streaming_active"
        | "render_pipeline_active"
        | "render_pipeline_available_deferred" => return false,
        _ if name.starts_with("present_mode_available_") => return false,
        // Written straight to the renderer, like frame generation: a window's surface takes
        // the present mode at once (ADR 0058), and any other renderer stores it.
        "vsync" => {
            renderer.set_vsync_mode(match on {
                true => VsyncMode::On,
                false => VsyncMode::Off,
            });
            return true;
        }
        "vsync_mode" => {
            let Some(mode) = VsyncMode::from_index(value) else {
                return false;
            };
            renderer.set_vsync_mode(mode);
            return true;
        }
        // The low latency mode: stored on any machine, and acted on by a window whose driver
        // has one, from the next frame.
        "low_latency" => {
            let Some(mode) = ackee_render::LowLatencyMode::from_index(value) else {
                return false;
            };
            renderer.low_latency().set_mode(mode);
            return true;
        }
        // Stored on any machine, and acted on by one that has MetalFX, from the next frame.
        "spatial_upscaler" => {
            let Some(upscaler) = ackee_render::metalfx::SpatialUpscaler::from_index(value) else {
                return false;
            };
            ackee_render::metalfx::set_wanted(upscaler);
            return true;
        }
        // Rendered frames a second, 0 for none; only a window acts on it.
        "frame_rate_limit" => {
            let (low, high) = presentation::FRAME_RATE_LIMIT_RANGE;
            if value != 0.0 && !(low..=high).contains(&value) {
                return false;
            }
            renderer.set_frame_rate_limit(value);
            return true;
        }
        // 0 Auto, 1 Transformer, 2 CNN. Written straight to the renderer, like frame generation:
        // no scene or volume sets it. Stored on any machine and acted on while DLSS draws, from
        // the next frame; `dlss_model_active` says what came of it.
        "dlss_model" => {
            let Some(model) = (value.fract() == 0.0 && value >= 0.0)
                .then(|| ackee_render::DlssModel::from_index(value as u32))
                .flatten()
            else {
                return false;
            };
            renderer.set_dlss_model(model);
            return true;
        }
        // Written straight to the renderer, like the render scale: no scene or volume sets it.
        // Stored everywhere and acted on only by a window, so a game's options menu reads back
        // what it wrote on any machine; `frame_generation_available` says whether it will show.
        "frame_generation" => {
            renderer.set_frame_generation(on);
            return true;
        }
        // Written straight to the renderer and acted on only by a window outside a replay, like
        // frame generation. The budget is in milliseconds (1 to 1000) and the bounds are render
        // scales (0.25 to 2); a bound set past the other one moves the other with it.
        "dynamic_resolution" => {
            renderer.set_dynamic_resolution(on);
            return true;
        }
        "dynamic_resolution_budget" | "dynamic_resolution_min" | "dynamic_resolution_max" => {
            let mut settings = renderer.dynamic_resolution_settings();
            let valid = match name {
                "dynamic_resolution_budget" => {
                    ackee_render::DynamicResolution::BUDGETS.contains(&value)
                }
                _ => ackee_render::DynamicResolution::SCALES.contains(&value),
            };
            if !valid {
                return false;
            }
            match name {
                "dynamic_resolution_budget" => settings.budget_ms = value,
                "dynamic_resolution_min" => {
                    settings.min = value;
                    settings.max = settings.max.max(value);
                }
                _ => {
                    settings.max = value;
                    settings.min = settings.min.min(value);
                }
            }
            renderer.set_dynamic_resolution_settings(settings);
            return true;
        }
        "virtual_geometry_error" => {
            let mut settings = renderer.virtual_geometry_settings();
            settings.error = value.max(0.0);
            renderer.set_virtual_geometry(settings);
            return true;
        }
        // The scene's size over the window's. A game offering "render at 1080p" divides by the
        // window's height; the UI stays at the window's size either way.
        "render_scale" => {
            match upscaler_waits {
                true => renderer.set_waiting_upscale(Some(value)),
                false => renderer.set_render_scale(value),
            }
            return true;
        }
        // Written straight to the renderer: no scene or volume sets it.
        "room_culling" => {
            renderer.set_room_culling(on);
            return true;
        }
        // Likewise: nothing is rebuilt to switch, and a machine without it traces the proxies
        // whatever this says.
        "mega_geometry" => {
            renderer.set_mega_geometry(on);
            return true;
        }
        // Likewise: a device without micromaps alpha tests whatever this says.
        "opacity_micromaps" => {
            renderer.set_opacity_micromaps(on);
            return true;
        }
        // Likewise: a frame that cannot reuse the pre-pass's depth draws its own whatever this
        // says.
        "depth_reuse" => {
            renderer.set_depth_reuse(on);
            return true;
        }
        // The scalability settings (ADR 0071), written straight to the renderer: no scene or
        // volume sets them. A value out of the setting's range is refused rather than clamped,
        // so a menu learns it asked for something that is not there.
        "texture_quality" | "mesh_quality" | "lod_bias" | "foliage_density"
        | "foliage_distance" | "shadow_resolution" | "shadow_distance" | "shadow_cascades"
        | "light_budget" | "fog_beams" | "shadow_filter" | "texture_budget_mb"
        | "particle_density" | "terrain_detail" => {
            let Some(scalability) = scalability_with(renderer.scalability(), name, value) else {
                return false;
            };
            renderer.set_scalability(scalability);
            // Kept with the player's settings, so the next run starts at the preset before
            // its first scene loads anything (`ackee_engine::game`'s `restore_scalability`).
            if world.resource::<PlayerSettings>().is_none() {
                world.insert_resource(PlayerSettings::default());
            }
            let settings = world
                .resource_mut::<PlayerSettings>()
                .expect("inserted above");
            let key = format!("scalability.{name}");
            let value = f64::from(value);
            settings.dirty |= settings.values.insert(key, value) != Some(value);
            return true;
        }
        _ => {}
    }
    if !BLENDED.contains(&name) {
        return false;
    }
    if world.resource::<GraphicsOverrides>().is_none() {
        world.insert_resource(GraphicsOverrides::default());
    }
    world
        .resource_mut::<GraphicsOverrides>()
        .expect("inserted above")
        .0
        .insert(name.to_owned(), value);
    true
}

/// The scalability settings with one of them set by name, or `None` for a value it cannot
/// take: a whole number where one is asked for, and within the setting's range.
fn scalability_with(
    current: ackee_render::Scalability,
    name: &str,
    value: f32,
) -> Option<ackee_render::Scalability> {
    let whole = |low: f32, high: f32| {
        (value.fract() == 0.0 && (low..=high).contains(&value)).then_some(value as u32)
    };
    let positive = || (value.is_finite() && value > 0.0).then_some(value);
    let budget = ackee_render::scalability::MAX_BUDGET as f32;
    let mut out = current;
    match name {
        "texture_quality" => out.texture_quality = whole(0.0, 3.0)?,
        "mesh_quality" => out.mesh_quality = whole(0.0, 2.0)?,
        "lod_bias" => out.lod_bias = positive()?,
        "foliage_density" => {
            out.foliage_density = (0.0..=1.0).contains(&value).then_some(value)?;
        }
        "foliage_distance" => out.foliage_distance = positive()?,
        "terrain_detail" => {
            out.terrain_detail = (2.0..=16.0).contains(&value).then_some(value)?;
        }
        "shadow_resolution" => {
            let size = whole(0.0, 4096.0)?;
            if size != 0 && size < 256 {
                return None;
            }
            out.shadow_resolution = size;
        }
        "shadow_distance" => {
            out.shadow_distance = (value.is_finite() && value >= 0.0).then_some(value)?;
        }
        "shadow_cascades" => out.shadow_cascades = whole(0.0, 4.0)?,
        "light_budget" => out.light_budget = whole(0.0, budget)?,
        "fog_beams" => out.fog_beams = whole(0.0, budget)?,
        "shadow_filter" => out.shadow_filter = whole(0.0, 2.0)?,
        "particle_density" => {
            out.particle_density = (0.0..=1.0).contains(&value).then_some(value)?;
        }
        "texture_budget_mb" => {
            out.texture_budget_mb =
                whole(0.0, ackee_render::scalability::MAX_TEXTURE_BUDGET_MB as f32)?;
        }
        _ => return None,
    }
    Some(out)
}

pub(crate) fn graphics_get(_: &mut HostState, world: &mut World, name: &str) -> f32 {
    get(world, name)
}

pub(crate) fn graphics_set(_: &mut HostState, world: &mut World, name: &str, value: f32) -> bool {
    set(world, name, value)
}

pub(crate) fn resolution_get(_: &mut HostState, world: &mut World, out: OptOut<'_, AckeeVec2>) {
    let size = world.resource::<Renderer>().map_or([0.0, 0.0], |r| {
        let (width, height) = r.size();
        [width as f32, height as f32]
    });
    out.set(AckeeVec2 {
        x: size[0],
        y: size[1],
    });
}

pub(crate) fn resolution_set(
    _: &mut HostState,
    world: &mut World,
    width: u32,
    height: u32,
) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    // The runner owns the window; it picks the request up at the end of the frame. Without a
    // renderer there is no window to ask, so the request would go nowhere.
    if ackee_render::is_headless(world) {
        return false;
    }
    world.insert_resource(PendingResolution(Some((width, height))));
    true
}

pub(crate) fn mouse_delta(_: &mut HostState, world: &mut World, out: OptOut<'_, AckeeVec2>) {
    let delta = world.resource::<Input>().map_or([0.0, 0.0], |input| {
        let motion = input.mouse_motion();
        [motion.x, motion.y]
    });
    out.set(AckeeVec2 {
        x: delta[0],
        y: delta[1],
    });
}

pub(crate) fn mouse_capture(_: &mut HostState, world: &mut World, captured: bool) {
    world.insert_resource(PendingMouseCapture(Some(captured)));
}

pub(crate) fn save_peek(
    _: &mut HostState,
    world: &mut World,
    slot: &str,
    name: Option<&str>,
    out: OptOut<'_, f64>,
) -> bool {
    let name = name.unwrap_or_default();
    let found = world
        .resource::<SavePeek>()
        .and_then(|peek| (peek.0)(slot, name));
    match found {
        Some(value) => {
            out.set(value);
            true
        }
        None => false,
    }
}

pub(crate) fn quit(_: &mut HostState, world: &mut World) {
    world.insert_resource(QuitRequested);
}

// ----- ABI 1.13: settings that outlive saves, and putting the scene back ---------------------

pub(crate) fn setting_get(
    _: &mut HostState,
    world: &mut World,
    name: &str,
    out: OptOut<'_, f64>,
) -> bool {
    let found = world
        .resource::<PlayerSettings>()
        .and_then(|settings| settings.values.get(name).copied());
    match found {
        Some(value) => {
            out.set(value);
            true
        }
        None => false,
    }
}

pub(crate) fn setting_set(_: &mut HostState, world: &mut World, name: &str, value: f64) {
    if world.resource::<PlayerSettings>().is_none() {
        world.insert_resource(PlayerSettings::default());
    }
    let settings = world
        .resource_mut::<PlayerSettings>()
        .expect("inserted above");
    // Only a change is worth a write to disk: a game may well store all it has each time
    // an options screen is left.
    let changed = if value.is_nan() {
        settings.values.remove(name).is_some()
    } else {
        settings.values.insert(name.to_owned(), value) != Some(value)
    };
    settings.dirty |= changed;
}

/// Whether the world's scene is the server's to change (ADR 0157): on a networked client in a
/// game. Loading another would leave it in a world its server knows nothing of.
fn scene_is_the_servers(world: &World) -> bool {
    let held =
        world.resource::<ackee_net::LocalClient>().is_some() && !crate::api_scenes::leaving(world);
    if held {
        ackee_core::log::warn!(
            "a networked client goes where its server goes; its own load is ignored"
        );
    }
    held
}

pub(crate) fn scene_reload(_: &mut HostState, world: &mut World) {
    if scene_is_the_servers(world) {
        return;
    }
    if let Some(requests) = world.resource_mut::<EngineRequests>() {
        requests.reload = true;
    }
}

pub(crate) fn scene_load(_: &mut HostState, world: &mut World, path: &str) -> AckeeStatus {
    if path.is_empty() || scene_is_the_servers(world) {
        return ACKEE_ERROR;
    }
    match world.resource_mut::<EngineRequests>() {
        Some(requests) => {
            requests.load_scene = Some(path.to_owned());
            ACKEE_OK
        }
        None => ACKEE_ERROR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_render::{AntiAliasing, UpscalerQuality};

    /// A world with a headless renderer, a scene environment and a camera to be inside of,
    /// which is what the render-volume blend needs to lay gameplay's settings over. `None`
    /// (with a message) where there is no GPU, unless `ACKEE_REQUIRE_GPU=1`.
    fn world_with_renderer() -> Option<World> {
        let renderer = match pollster::block_on(Renderer::headless(192, 128)) {
            Ok(renderer) => renderer,
            Err(ackee_render::RenderError::NoAdapter(e))
                if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() =>
            {
                eprintln!("skipping GPU test: no adapter available ({e})");
                return None;
            }
            Err(e) => panic!("failed to create headless renderer: {e}"),
        };
        let mut world = World::new();
        ackee_render::insert_renderer(&mut world, renderer);
        world.insert_resource(ackee_engine::game::SceneEnvironment(Default::default()));
        world.spawn_bundle((
            ackee_scene::Transform::default(),
            ackee_render::Camera::default(),
        ));
        Some(world)
    }

    fn apply(world: &mut World) {
        ackee_engine::render_volumes::update_render_volumes(world);
    }

    /// `motion_blur`: 0 off, else a strength on the scene's shutter, the default one where the
    /// scene has none; a full shutter at most, and handed back with NaN.
    #[test]
    fn motion_blur_is_a_strength_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "motion_blur"), 0.0, "the scene has none");
        let shutter = |world: &World| {
            world
                .resource::<Renderer>()
                .unwrap()
                .post_settings()
                .motion_blur
                .map(|blur| blur.shutter)
        };
        assert!(set(&mut world, "motion_blur", 1.0));
        apply(&mut world);
        let default = ackee_render::MotionBlur::default().shutter;
        assert_eq!(shutter(&world), Some(default), "the default shutter");
        assert!(set(&mut world, "motion_blur", 0.5));
        apply(&mut world);
        assert_eq!(shutter(&world), Some(default * 0.5));
        assert_eq!(get(&world, "motion_blur"), 0.5);
        assert!(set(&mut world, "motion_blur", 2.0));
        apply(&mut world);
        assert_eq!(shutter(&world), Some((default * 2.0).min(1.0)));
        assert!(!set(&mut world, "motion_blur", 2.5));
        assert!(!set(&mut world, "motion_blur", -0.1));
        assert_eq!(
            get(&world, "motion_blur"),
            2.0,
            "a refused value changes nothing"
        );
        assert!(set(&mut world, "motion_blur", 0.0));
        apply(&mut world);
        assert_eq!(shutter(&world), None, "off");
        // Handed back: the scene's own, which is none.
        assert!(set(&mut world, "motion_blur", f32::NAN));
        apply(&mut world);
        assert_eq!(shutter(&world), None);
        assert_eq!(get(&world, "motion_blur"), 0.0);
    }

    /// Phase 22's names: the two upscalers are more values of `anti_aliasing`, their quality and
    /// sharpness are blended settings like it, and what the machine can run is read-only.
    #[test]
    fn the_upscalers_are_settings_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        // FSR runs everywhere (FSR 1 below the Full tier); DLSS where the renderer can drive it.
        let dlss = world.resource::<Renderer>().unwrap().dlss();
        assert_eq!(get(&world, "upscaler_available_fsr"), 1.0);
        assert_eq!(
            get(&world, "upscaler_available_dlss"),
            f32::from(u8::from(dlss))
        );
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .set_dlss(false)
            .unwrap();
        assert_eq!(
            get(&world, "upscaler_available_dlss"),
            0.0,
            "DLSS turned off"
        );
        assert!(!set(&mut world, "upscaler_available_fsr", 1.0));
        assert!(!set(&mut world, "upscaler_available_dlss", 0.0));

        assert!(set(&mut world, "anti_aliasing", 4.0));
        assert_eq!(get(&world, "anti_aliasing"), 4.0);
        assert!(set(&mut world, "anti_aliasing", 3.0));
        assert!(!set(&mut world, "anti_aliasing", 5.0));
        assert!(!set(&mut world, "anti_aliasing", -1.0));
        assert_eq!(
            get(&world, "anti_aliasing"),
            3.0,
            "a refused value changes nothing"
        );
        assert!(set(&mut world, "upscaler_quality", 3.0));
        assert!(!set(&mut world, "upscaler_quality", 5.0));
        assert!(set(&mut world, "sharpness", 0.25));
        assert!(!set(&mut world, "sharpness", 1.5));
        assert_eq!(get(&world, "upscaler_quality"), 3.0);
        assert_eq!(get(&world, "sharpness"), 0.25);

        // The blend picks them up in the next update, and the quality sets the render size.
        apply(&mut world);
        let renderer = world.resource::<Renderer>().unwrap();
        let post = renderer.post_settings();
        assert_eq!(post.anti_aliasing, AntiAliasing::Fsr);
        assert_eq!(post.upscaler_quality, UpscalerQuality::Performance);
        assert_eq!(post.sharpness, 0.25);
        // On either tier: below the Full tier FSR draws with TAA at the size the quality asks
        // for, and FSR 1 takes it to the window's.
        assert_eq!(renderer.render_size(), (96, 64));

        // A render scale by name after the quality has the last word, held to 1...
        assert!(set(&mut world, "render_scale", 0.75));
        assert_eq!(get(&world, "render_scale"), 0.75);
        assert_eq!(
            world.resource::<Renderer>().unwrap().render_size(),
            (144, 96)
        );
        assert!(set(&mut world, "render_scale", 2.0));
        assert_eq!(get(&world, "render_scale"), 1.0);
        // ...until the quality is chosen again.
        assert!(set(&mut world, "upscaler_quality", 1.0));
        apply(&mut world);
        assert_eq!(
            world.resource::<Renderer>().unwrap().render_size(),
            (128, 85)
        );
        // Back to TAA, at the scale the game had before the upscaler.
        assert!(set(&mut world, "anti_aliasing", 2.0));
        apply(&mut world);
        let renderer = world.resource::<Renderer>().unwrap();
        assert_eq!(renderer.render_size(), (192, 128));
        assert_eq!(get(&world, "render_scale"), 1.0);
    }

    /// A game puts its saved settings back in one go, the mode and then the scale, before any of
    /// them is applied: the scale is the upscaler's, not lost to the mode's own quality. One
    /// chosen before the quality still gives way to it.
    #[test]
    fn a_render_scale_put_back_with_its_upscaler_is_kept() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert!(set(&mut world, "anti_aliasing", 3.0));
        assert!(set(&mut world, "upscaler_quality", 1.0));
        assert!(set(&mut world, "render_scale", 0.5));
        apply(&mut world);
        let size = |world: &World| world.resource::<Renderer>().unwrap().render_size();
        assert_eq!(size(&world), (96, 64));
        apply(&mut world);
        assert_eq!(size(&world), (96, 64), "and stays");
        assert!(set(&mut world, "render_scale", 0.75));
        assert!(set(&mut world, "upscaler_quality", 3.0));
        apply(&mut world);
        assert_eq!(size(&world), (96, 64), "the quality chosen last");
        // Without an upscaler the scale is the plain one, as it was.
        assert!(set(&mut world, "anti_aliasing", 2.0));
        apply(&mut world);
        assert_eq!(size(&world), (192, 128));
    }

    /// The scalability settings by name (ADR 0071): their defaults are the renderer's own,
    /// each takes what is in its range and refuses what is not, and the shadow overrides lie
    /// over the scene's settings without replacing them.
    #[test]
    fn the_scalability_settings_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        let full = world.resource::<Renderer>().unwrap().caps().tier == ackee_render::Tier::Full;
        let tier_budget = if full { 4096.0 } else { 170.0 };
        for (name, default) in [
            ("texture_quality", 0.0),
            ("mesh_quality", 0.0),
            ("lod_bias", 1.0),
            ("foliage_density", 1.0),
            ("foliage_distance", 1.0),
            ("shadow_resolution", 0.0),
            ("shadow_distance", 0.0),
            ("shadow_cascades", 0.0),
            ("light_budget", tier_budget),
            ("fog_beams", 4096.0),
            ("shadow_filter", 0.0),
            ("particle_density", 1.0),
            ("terrain_detail", 3.0),
            ("texture_budget_mb", 0.0),
            ("texture_resident_mb", 0.0),
            ("texture_streaming_active", 0.0),
        ] {
            assert_eq!(get(&world, name), default, "{name}'s default");
        }
        // Low, from the Veilwood's preset table.
        for (name, value) in [
            ("texture_quality", 2.0),
            ("mesh_quality", 2.0),
            ("lod_bias", 0.5),
            ("foliage_density", 0.4),
            ("foliage_distance", 0.55),
            ("shadow_resolution", 1024.0),
            ("shadow_distance", 50.0),
            ("shadow_cascades", 2.0),
            ("light_budget", 48.0),
            ("fog_beams", 1.0),
            ("shadow_filter", 2.0),
            ("particle_density", 0.25),
            ("terrain_detail", 6.0),
            ("texture_budget_mb", 3000.0),
        ] {
            assert!(set(&mut world, name, value), "{name} takes {value}");
            assert_eq!(get(&world, name), value, "{name} reads back");
        }
        for (name, value) in [
            ("texture_quality", 4.0),
            ("texture_quality", 1.5),
            ("mesh_quality", 3.0),
            ("lod_bias", 0.0),
            ("lod_bias", f32::INFINITY),
            ("foliage_density", 1.2),
            ("foliage_distance", -1.0),
            ("shadow_resolution", 100.0),
            ("shadow_resolution", 8192.0),
            ("shadow_cascades", 5.0),
            ("light_budget", -1.0),
            ("fog_beams", 0.5),
            ("shadow_filter", 3.0),
            ("particle_density", 1.5),
            ("particle_density", -0.1),
            ("particle_density", f32::NAN),
            ("terrain_detail", 1.5),
            ("terrain_detail", 17.0),
            ("texture_budget_mb", -1.0),
            ("texture_budget_mb", 12.5),
            ("texture_resident_mb", 100.0),
            ("texture_streaming_active", 1.0),
        ] {
            assert!(!set(&mut world, name, value), "{name} refuses {value}");
        }
        assert_eq!(
            get(&world, "texture_quality"),
            2.0,
            "a refused value changes nothing"
        );
        // The GPU's memory reads where the driver was asked, and is not a setting.
        let vram = get(&world, "vram_gb");
        eprintln!("vram_gb reads {vram}");
        assert!(vram >= 0.0);
        if world.resource::<Renderer>().unwrap().caps().native.queried {
            assert!(vram > 0.5, "a GPU with its own memory: {vram} GiB");
        }
        assert!(!set(&mut world, "vram_gb", 4.0));
        // A budget streams the textures uploaded from now on, on the Full tier.
        assert_eq!(get(&world, "texture_streaming_active"), f32::from(full));
        // The scene's shadows stand under the overrides, and come back when they are lifted.
        let renderer = world.resource_mut::<Renderer>().unwrap();
        renderer.set_shadow_settings(ackee_render::shadows::ShadowSettings {
            distance: 120.0,
            cascades: 4,
            resolution: 2048,
            ..Default::default()
        });
        let drawn = renderer.effective_shadow_settings();
        assert_eq!(
            (drawn.distance, drawn.cascades, drawn.resolution),
            (50.0, 2, 1024)
        );
        assert_eq!(renderer.shadow_settings().distance, 120.0);
        for name in ["shadow_resolution", "shadow_distance", "shadow_cascades"] {
            assert!(set(&mut world, name, 0.0));
        }
        let drawn = world
            .resource::<Renderer>()
            .unwrap()
            .effective_shadow_settings();
        assert_eq!(
            (drawn.distance, drawn.cascades, drawn.resolution),
            (120.0, 4, 2048)
        );
    }

    /// The tier reads as the renderer's, 2 Full or 1 Downlevel, follows it when it changes,
    /// and cannot be written.
    #[test]
    fn the_tier_is_read_only_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        let full = world.resource::<Renderer>().unwrap().caps().tier == ackee_render::Tier::Full;
        assert_eq!(get(&world, "tier"), if full { 2.0 } else { 1.0 });
        assert!(!set(&mut world, "tier", 1.0));
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .set_tier(ackee_render::Tier::Downlevel)
            .unwrap();
        assert_eq!(get(&world, "tier"), 1.0);
    }

    /// Room culling (ADR 0064) is a switch by name, on by default; how many rooms the last
    /// frame reached is read-only.
    #[test]
    fn room_culling_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "room_culling"), 1.0, "on by default");
        assert!(set(&mut world, "room_culling", 0.0));
        assert_eq!(get(&world, "room_culling"), 0.0);
        assert!(!world.resource::<Renderer>().unwrap().room_culling());
        assert!(set(&mut world, "room_culling", 1.0));
        assert!(world.resource::<Renderer>().unwrap().room_culling());
        assert_eq!(get(&world, "rooms_reached"), 0.0, "no frame, no rooms");
        assert!(!set(&mut world, "rooms_reached", 3.0));
    }

    /// The forward pass's depth reuse is a switch by name, off by default.
    #[test]
    fn depth_reuse_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "depth_reuse"), 0.0, "off by default");
        assert!(set(&mut world, "depth_reuse", 1.0));
        assert_eq!(get(&world, "depth_reuse"), 1.0);
        assert!(world.resource::<Renderer>().unwrap().depth_reuse());
        assert!(set(&mut world, "depth_reuse", 0.0));
        assert!(!world.resource::<Renderer>().unwrap().depth_reuse());
    }

    /// The pipeline is a setting by name (ADR 0069): 0 forward, 1 deferred, NaN hands it back,
    /// anything else refused; what drew and whether deferred can are read-only.
    #[test]
    fn render_pipeline_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        let project = world.resource::<Renderer>().unwrap().project_pipeline();
        let expected = project.unwrap_or_default().index() as f32;
        assert_eq!(
            get(&world, "render_pipeline"),
            expected,
            "the project's by default"
        );
        assert!(set(&mut world, "render_pipeline", 1.0));
        assert_eq!(get(&world, "render_pipeline"), 1.0);
        assert_eq!(
            world
                .resource::<Renderer>()
                .unwrap()
                .render_pipeline_setting(),
            Some(ackee_render::RenderPipeline::Deferred)
        );
        assert!(set(&mut world, "render_pipeline", 0.0));
        assert_eq!(get(&world, "render_pipeline"), 0.0);
        assert!(set(&mut world, "render_pipeline", f32::NAN));
        assert_eq!(
            world
                .resource::<Renderer>()
                .unwrap()
                .render_pipeline_setting(),
            None,
            "NaN hands it back"
        );
        assert!(!set(&mut world, "render_pipeline", 2.0));
        assert!(!set(&mut world, "render_pipeline", 0.5));
        assert_eq!(
            get(&world, "render_pipeline_active"),
            0.0,
            "no frame drawn yet"
        );
        assert!(!set(&mut world, "render_pipeline_active", 1.0));
        let full = world.resource::<Renderer>().unwrap().caps().tier == ackee_render::Tier::Full;
        assert_eq!(
            get(&world, "render_pipeline_available_deferred"),
            f32::from(full)
        );
        assert!(!set(&mut world, "render_pipeline_available_deferred", 1.0));
    }

    /// RTX Mega Geometry (ADR 0063) is a switch by name, on by default; whether the machine can
    /// and whether the last frame did are read-only. A test renderer never asks for the device
    /// extensions, so it is never available or active here.
    #[test]
    fn mega_geometry_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "mega_geometry"), 1.0, "on by default");
        assert!(set(&mut world, "mega_geometry", 0.0));
        assert_eq!(get(&world, "mega_geometry"), 0.0);
        assert!(!world.resource::<Renderer>().unwrap().mega_geometry());
        assert!(set(&mut world, "mega_geometry", 1.0));
        assert!(world.resource::<Renderer>().unwrap().mega_geometry());
        assert_eq!(
            get(&world, "mega_geometry_available"),
            0.0,
            "never asked for"
        );
        assert_eq!(
            get(&world, "mega_geometry_active"),
            0.0,
            "no frame, nothing traced"
        );
        assert!(!set(&mut world, "mega_geometry_active", 1.0));
        assert!(!set(&mut world, "mega_geometry_available", 1.0));
    }

    /// Opacity micromaps (Phase 28h) are a switch by name, on by default; whether the machine
    /// can is read-only. A test renderer never asks for them, so they are never available here.
    #[test]
    fn opacity_micromaps_are_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "opacity_micromaps"), 1.0, "on by default");
        assert!(set(&mut world, "opacity_micromaps", 0.0));
        assert!(!world.resource::<Renderer>().unwrap().opacity_micromaps());
        assert!(set(&mut world, "opacity_micromaps", 1.0));
        assert!(world.resource::<Renderer>().unwrap().opacity_micromaps());
        assert_eq!(
            get(&world, "opacity_micromaps_available"),
            0.0,
            "never asked for"
        );
        assert!(!set(&mut world, "opacity_micromaps_available", 1.0));
    }

    /// Phase 22g: frame generation is written to the renderer and read back as written on
    /// any renderer, and whether this one can generate is read-only. A headless renderer never
    /// can, so it stays off in fact whatever is set.
    #[test]
    fn frame_generation_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "frame_generation"), 0.0, "off by default");
        let available = world
            .resource::<Renderer>()
            .unwrap()
            .frame_generation_available();
        assert!(!available, "an offscreen renderer never generates");
        assert_eq!(
            get(&world, "frame_generation_available"),
            f32::from(available)
        );
        assert!(!set(&mut world, "frame_generation_available", 1.0));
        assert_eq!(get(&world, "frame_generation_available"), 0.0);

        assert!(set(&mut world, "frame_generation", 1.0));
        assert_eq!(get(&world, "frame_generation"), 1.0);
        assert!(world.resource::<Renderer>().unwrap().frame_generation());
        // The blend leaves it alone: it is not one of the blended settings.
        apply(&mut world);
        assert_eq!(get(&world, "frame_generation"), 1.0);
        assert!(set(&mut world, "frame_generation", 0.0));
        assert_eq!(get(&world, "frame_generation"), 0.0);
        assert!(!world.resource::<Renderer>().unwrap().frame_generation());
    }

    /// The DLSS model is written to the renderer and read back as written on any renderer;
    /// what runs is read-only, and 0 while DLSS does not draw -- as on a headless renderer
    /// drawing with TAA, or one without DLSS at all.
    #[test]
    fn the_dlss_model_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "dlss_model"), 0.0, "Auto by default");
        for (value, model) in [
            (1.0, ackee_render::DlssModel::Transformer),
            (2.0, ackee_render::DlssModel::Cnn),
            (0.0, ackee_render::DlssModel::Auto),
        ] {
            assert!(set(&mut world, "dlss_model", value));
            assert_eq!(get(&world, "dlss_model"), value);
            assert_eq!(world.resource::<Renderer>().unwrap().dlss_model(), model);
        }
        for refused in [3.0, -1.0, 1.5] {
            assert!(!set(&mut world, "dlss_model", refused), "{refused}");
        }
        assert_eq!(
            get(&world, "dlss_model"),
            0.0,
            "a refused value changes nothing"
        );
        // The blend leaves it alone: it is not one of the blended settings.
        assert!(set(&mut world, "dlss_model", 2.0));
        apply(&mut world);
        assert_eq!(get(&world, "dlss_model"), 2.0);

        assert_eq!(get(&world, "dlss_model_active"), 0.0, "DLSS does not draw");
        assert_eq!(get(&world, "ray_reconstruction_model_active"), 0.0);
        assert!(!set(&mut world, "dlss_model_active", 2.0));
        assert!(!set(&mut world, "ray_reconstruction_model_active", 1.0));
    }

    /// Phase 22h: dynamic resolution is written to the renderer and read back as written on
    /// any renderer, with its budget and bounds; the scale in use is read-only, and on a
    /// renderer that does not present it is the fixed scale whatever is set.
    #[test]
    fn dynamic_resolution_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "dynamic_resolution"), 0.0, "off by default");
        assert_eq!(get(&world, "dynamic_resolution_budget"), 16.6);
        assert_eq!(get(&world, "dynamic_resolution_min"), 0.5);
        assert_eq!(get(&world, "dynamic_resolution_max"), 1.0);
        assert_eq!(get(&world, "dynamic_resolution_scale"), 1.0);

        assert!(set(&mut world, "dynamic_resolution", 1.0));
        assert!(set(&mut world, "dynamic_resolution_budget", 8.3));
        assert!(set(&mut world, "dynamic_resolution_max", 0.9));
        assert!(set(&mut world, "dynamic_resolution_min", 0.6));
        assert_eq!(get(&world, "dynamic_resolution"), 1.0);
        assert_eq!(get(&world, "dynamic_resolution_budget"), 8.3);
        assert_eq!(get(&world, "dynamic_resolution_min"), 0.6);
        assert_eq!(get(&world, "dynamic_resolution_max"), 0.9);
        let renderer = world.resource::<Renderer>().unwrap();
        assert!(renderer.dynamic_resolution());
        assert_eq!(renderer.dynamic_resolution_settings().budget_ms, 8.3);
        // Out of range, and read-only, is refused and changes nothing.
        assert!(!set(&mut world, "dynamic_resolution_budget", 0.0));
        assert!(!set(&mut world, "dynamic_resolution_min", 0.1));
        assert!(!set(&mut world, "dynamic_resolution_max", 3.0));
        assert!(!set(&mut world, "dynamic_resolution_scale", 0.5));
        assert_eq!(get(&world, "dynamic_resolution_budget"), 8.3);
        // A bound past the other moves it.
        assert!(set(&mut world, "dynamic_resolution_min", 0.95));
        assert_eq!(get(&world, "dynamic_resolution_max"), 0.95);
        assert!(set(&mut world, "dynamic_resolution_max", 0.7));
        assert_eq!(get(&world, "dynamic_resolution_min"), 0.7);

        // An offscreen renderer draws at the fixed scale whatever is set, frames and all.
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .render_world(&World::new())
            .unwrap();
        let renderer = world.resource::<Renderer>().unwrap();
        assert!(!renderer.dynamic_resolution_running());
        assert_eq!(get(&world, "dynamic_resolution_scale"), 1.0);
        assert_eq!(renderer.render_size(), renderer.size());

        // The blend leaves it alone, and it turns off again.
        apply(&mut world);
        assert_eq!(get(&world, "dynamic_resolution"), 1.0);
        assert!(set(&mut world, "dynamic_resolution", 0.0));
        assert_eq!(get(&world, "dynamic_resolution"), 0.0);
        // The numbers are kept while it is off.
        assert_eq!(get(&world, "dynamic_resolution_budget"), 8.3);
    }

    /// Phase 28c: the backend is chosen for the next start, so it is kept with the player's
    /// settings rather than written to the renderer, and needs no renderer at all; NaN hands
    /// the choice back to `[window] backend`.
    #[test]
    fn the_backend_is_a_setting_for_the_next_start() {
        let mut world = World::new();
        assert_eq!(
            get(&world, "backend"),
            0.0,
            "auto until something says otherwise"
        );
        assert!(set(&mut world, "backend", 2.0));
        assert_eq!(get(&world, "backend"), 2.0);
        let settings = world
            .resource::<PlayerSettings>()
            .expect("made on first write");
        assert_eq!(settings.values.get(backend::BACKEND_SETTING), Some(&2.0));
        assert!(settings.dirty, "written to disk at the end of the frame");
        assert!(!set(&mut world, "backend", 1.5));
        assert!(!set(&mut world, "backend", 3.0));
        assert!(!set(&mut world, "backend", -1.0));
        assert_eq!(
            get(&world, "backend"),
            2.0,
            "a refused value changes nothing"
        );
        assert!(set(&mut world, "backend", 1.0));
        assert_eq!(get(&world, "backend"), 1.0);
        assert!(set(&mut world, "backend", f32::NAN));
        assert_eq!(get(&world, "backend"), 0.0);
        assert!(
            !world
                .resource::<PlayerSettings>()
                .unwrap()
                .values
                .contains_key(backend::BACKEND_SETTING)
        );
        // What is running is not a setting.
        for name in [
            "backend_active",
            "backend_fell_back",
            "backend_available_vulkan",
            "backend_available_dx12",
        ] {
            assert!(!set(&mut world, name, 1.0), "{name}");
        }
    }

    /// The backend a renderer runs on reads back by name.
    #[test]
    fn the_active_backend_reads_back() {
        let Some(world) = world_with_renderer() else {
            return;
        };
        let renderer = world.resource::<Renderer>().unwrap();
        let active = renderer.adapter().get_info().backend;
        assert_eq!(
            get(&world, "backend_active"),
            backend::backend_index(active) as f32
        );
        assert_eq!(get(&world, "backend_fell_back"), 0.0);
        assert_eq!(
            get(&world, "backend"),
            0.0,
            "a headless renderer was told, not asked"
        );
        let available = match active {
            ackee_render::wgpu::Backend::Vulkan => "backend_available_vulkan",
            ackee_render::wgpu::Backend::Dx12 => "backend_available_dx12",
            _ => return,
        };
        assert_eq!(
            get(&world, available),
            1.0,
            "the running backend is available"
        );
    }

    /// Phase 22f: Ray Reconstruction is a blended switch, on by default, and whether this
    /// machine can run it is read-only and says what the renderer says.
    #[test]
    fn ray_reconstruction_is_a_setting_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        let renderer = world.resource::<Renderer>().unwrap();
        let available = renderer.ray_reconstruction_available();
        assert_eq!(
            get(&world, "upscaler_available_ray_reconstruction"),
            f32::from(available)
        );
        if !renderer.caps().dlss {
            // A renderer made without DLSS asked for has nothing to reconstruct with.
            assert!(!available && !renderer.caps().ray_reconstruction);
        }
        assert!(!set(
            &mut world,
            "upscaler_available_ray_reconstruction",
            f32::from(!available)
        ));
        assert_eq!(get(&world, "ray_reconstruction"), 1.0, "on by default");
        assert!(set(&mut world, "ray_reconstruction", 0.0));
        assert_eq!(get(&world, "ray_reconstruction"), 0.0);
        apply(&mut world);
        assert!(
            !world
                .resource::<Renderer>()
                .unwrap()
                .post_settings()
                .ray_reconstruction
        );
        assert!(set(&mut world, "ray_reconstruction", 1.0));
        apply(&mut world);
        assert!(
            world
                .resource::<Renderer>()
                .unwrap()
                .post_settings()
                .ray_reconstruction
        );
    }

    /// V-Sync and the frame rate limit are written to the renderer and read back as written on
    /// any renderer; what the surface and display can do is read-only, and a renderer without
    /// a window has no present mode and knows no refresh rate.
    #[test]
    fn presentation_is_set_by_name() {
        let Some(mut world) = world_with_renderer() else {
            return;
        };
        assert_eq!(get(&world, "vsync"), 1.0, "on by default");
        assert_eq!(get(&world, "vsync_mode"), 1.0);
        assert_eq!(get(&world, "frame_rate_limit"), 0.0, "no limit by default");
        assert_eq!(get(&world, "present_mode"), 0.0, "no surface");
        assert_eq!(get(&world, "display_refresh_rate"), 0.0);
        for mode in ["fifo", "fifo_relaxed", "mailbox", "immediate"] {
            let name = format!("present_mode_available_{mode}");
            assert_eq!(get(&world, &name), 0.0, "{name}");
            assert!(!set(&mut world, &name, 1.0), "{name} is read-only");
        }
        assert_eq!(get(&world, "present_mode_available_sometimes"), 0.0);
        assert!(!set(&mut world, "present_mode", 3.0));
        assert!(!set(&mut world, "display_refresh_rate", 144.0));

        assert!(set(&mut world, "vsync", 0.0));
        assert_eq!(get(&world, "vsync"), 0.0);
        assert_eq!(get(&world, "vsync_mode"), 0.0);
        assert_eq!(
            world.resource::<Renderer>().unwrap().vsync_mode(),
            VsyncMode::Off
        );
        assert!(set(&mut world, "vsync_mode", 2.0));
        assert_eq!(get(&world, "vsync"), 1.0, "adaptive waits for the display");
        assert!(set(&mut world, "vsync_mode", 3.0));
        assert_eq!(get(&world, "vsync"), 0.0, "tearing does not");
        assert!(!set(&mut world, "vsync_mode", 4.0));
        assert!(!set(&mut world, "vsync_mode", 1.5));
        assert_eq!(
            get(&world, "vsync_mode"),
            3.0,
            "a refused value changes nothing"
        );
        assert!(set(&mut world, "vsync", 1.0));
        assert_eq!(get(&world, "vsync_mode"), 1.0);

        assert!(set(&mut world, "frame_rate_limit", 144.0));
        assert_eq!(get(&world, "frame_rate_limit"), 144.0);
        assert!(set(&mut world, "frame_rate_limit", 59.94));
        assert!(!set(&mut world, "frame_rate_limit", -30.0));
        assert!(!set(&mut world, "frame_rate_limit", 0.5));
        assert!(!set(&mut world, "frame_rate_limit", 5000.0));
        assert!(!set(&mut world, "frame_rate_limit", f32::INFINITY));
        assert!(!set(&mut world, "frame_rate_limit", f32::NAN));
        assert_eq!(get(&world, "frame_rate_limit"), 59.94);
        assert!(set(&mut world, "frame_rate_limit", 0.0));
        assert_eq!(get(&world, "frame_rate_limit"), 0.0);

        // The low latency mode: off by default, kept as set, and a renderer without a window
        // has no technology for it and no figures.
        assert_eq!(get(&world, "low_latency"), 0.0, "off by default");
        assert_eq!(get(&world, "low_latency_available"), 0.0, "no window");
        assert_eq!(get(&world, "latency_ms"), 0.0);
        assert_eq!(get(&world, "latency_driver_ms"), 0.0);
        assert!(set(&mut world, "low_latency", 2.0));
        assert_eq!(get(&world, "low_latency"), 2.0);
        assert!(set(&mut world, "low_latency", 1.0));
        for refused in [3.0, -1.0, 0.5, f32::NAN] {
            assert!(!set(&mut world, "low_latency", refused), "{refused}");
        }
        assert_eq!(
            get(&world, "low_latency"),
            1.0,
            "a refused value changes nothing"
        );
        assert!(set(&mut world, "low_latency", 0.0));
        for name in ["low_latency_available", "latency_ms", "latency_driver_ms"] {
            assert!(!set(&mut world, name, 1.0), "{name} is read-only");
        }

        // The blend leaves them alone, and a frame drawn with them changes nothing.
        apply(&mut world);
        world
            .resource_mut::<Renderer>()
            .unwrap()
            .render_world(&World::new())
            .unwrap();
        assert_eq!(get(&world, "vsync"), 1.0);
    }

    #[test]
    fn nan_hands_a_blended_setting_back_and_nothing_else() {
        let mut world = World::new();
        let mut overrides = GraphicsOverrides::default();
        overrides.0.insert("exposure".to_owned(), 1.4);
        overrides.0.insert("bloom".to_owned(), 0.3);
        world.insert_resource(overrides);
        assert!(set(&mut world, "exposure", f32::NAN));
        let left = &world.resource::<GraphicsOverrides>().expect("kept").0;
        assert!(
            !left.contains_key("exposure"),
            "the exposure is the scene's again"
        );
        assert_eq!(
            left.get("bloom").copied(),
            Some(0.3),
            "and the bloom is still the player's"
        );
        // A setting that is written to the renderer has no override to remove.
        assert!(!set(&mut world, "render_scale", f32::NAN));
        // Handing back what was never taken is not an error.
        assert!(set(&mut world, "exposure", f32::NAN));
    }
}
