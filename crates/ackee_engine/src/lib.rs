//! Application, plugin system and main loop that tie the engine subsystems together.
//!
//! ```no_run
//! use ackee_engine::prelude::*;
//!
//! let mut app = App::new();
//! app.add_startup_system(|world| {
//!     world.spawn_bundle((Transform::from_xyz(0.0, 1.0, 5.0), Camera::default()));
//! });
//! app.add_system(|world| {
//!     let dt = world.resource::<Time>().unwrap().delta_secs();
//!     for transform in world.query::<&mut Transform>() {
//!         transform.rotate_y(dt);
//!     }
//! });
//! app.run().unwrap();
//! ```

pub mod abilities;
pub mod action_api;
pub mod added_scenes;
pub mod agent_api;
pub mod animation_graph;
pub mod animators;
mod app;
pub mod atlases;
pub mod audio;
pub mod behaviour;
pub mod blackboard;
pub mod character_api;
pub mod characters;
pub mod cine_cameras;
pub mod cloth;
pub mod cloud_settings;
pub mod connection_api;
pub mod cook;
pub mod data_layers;
pub mod data_systems;
/// The script host's types the editor and tools read (Phase 26's systems among them).
pub mod scripting_host {
    pub use ackee_script_host::SystemSummary;
}
pub mod destruction;
pub mod destruction_api;
pub mod dev_console;
mod display;
#[cfg(windows)]
mod display_windows;
pub mod effects;
pub mod engine_components;
pub mod entity_materials;
pub mod env_query;
mod error;
pub mod faces;
pub mod far_field_api;
pub mod far_field_build;
pub mod frame_pacing;
// Heat and battery in a running game (Phase 100A12); the web has no clock to step it by.
#[cfg(not(target_arch = "wasm32"))]
pub mod device_counters;
pub mod device_link;
pub mod full_body_api;
pub mod game;
pub mod game_rules;
pub mod game_rules_api;
pub mod gameplay_cameras;
#[cfg(not(target_arch = "wasm32"))]
pub mod gpu_capture;
#[cfg(not(target_arch = "wasm32"))]
mod heat;
#[cfg(not(target_arch = "wasm32"))]
pub mod mobile_profile;
/// Gameplay frameworks (Phase 54): the components, libraries and systems live in `ackee_scene`,
/// where the script host reaches them too.
pub use ackee_scene::gameplay;
pub mod accessibility;
pub mod crowd_agents_api;
pub mod crowds;
pub mod hair;
pub mod impact_sounds;
pub mod import_report;
pub mod impostors;
#[cfg(windows)]
mod key_labels_windows;
pub mod level_streaming;
pub mod lightning;
pub mod limits;
pub mod local_players;
pub mod material_graphs;
pub mod memory_report;
pub mod mix_desk;
pub mod movie;
pub mod music;
pub mod navigation;
pub mod netplay;
pub mod painted_foliage;
pub mod perception;
pub mod perf_overlay;
pub mod perf_run;
pub mod platform_services;
pub mod preload;
pub mod privacy_prompt;
pub mod probe_keyframes;
pub mod procedural;
pub mod profile_stream;
pub mod property_animation;
pub mod reactivity_api;
pub mod reflection_capture;
pub mod render_extras;
pub mod render_extras_api;
pub mod render_volumes;
pub mod replication;
pub mod reverb_zones;
pub mod rigs;
pub mod rollback;
mod runner;
#[cfg(windows)]
mod timer_windows;
pub mod value_json;
#[cfg(target_os = "ios")]
pub use runner::run_beside_a_window;
pub mod scene_change;
pub mod schedule;
#[cfg(not(target_arch = "wasm32"))]
pub mod screen_reader;
mod scripting;
pub mod sequences;
pub mod simulation;
pub mod sky;
pub mod soft_bodies;
pub mod sound_containers;
pub mod sound_occlusion;
pub mod splines;
pub mod state_machines;
pub mod strings;
pub mod surface;
pub mod surface_details;
pub mod synth_api;
pub mod synths;
pub mod take_recorder;
pub mod terrain_foliage;
pub mod terrain_physics;
pub mod terrain_streaming;
pub mod terrain_trees;
pub mod testing;
pub mod texture_settings;
pub mod touch_controls;
pub mod two_d;
pub mod typed_saves;
pub mod ui_assets;
pub mod voice_chat;
pub mod wall_clock;
pub mod water;
pub mod weather;
pub mod weather_map;
pub mod weather_sounds;
pub mod wind;
pub mod wind_volume;
pub mod world_grid;
pub mod world_origin;

pub use app::{App, AppExit, Plugin, Simulation};
pub use error::EngineError;
pub use schedule::{Schedule, Stage, SystemSpec, system};
pub use scripting::{
    ModuleId, ReloadReport, ScriptError, ScriptHost, ScriptPlugin, load_graph_module,
};

pub use ackee_anim as anim;
pub use ackee_asset as asset;
pub use ackee_assetdb as assetdb;
// `audio` is a module of this crate (the engine's side of the audio: loops through the request
// queue, delays, ambience) and it re-exports `ackee_audio` whole, so `ackee_engine::audio::Audio`
// and `ackee_engine::audio::write_wav` are what they always were.
/// Whether this build drives the machine's speakers and microphone (Phase 88a: a dedicated
/// server is built without them).
pub const AUDIO_DEVICES: bool = cfg!(feature = "audio-devices");

pub use ackee_core as core;
pub use ackee_ecs as ecs;
pub use ackee_fx as fx;
pub use ackee_graph as graph;
pub use ackee_material as materials;
pub use ackee_nav as nav;
pub use ackee_net as net;
pub use ackee_pcg as pcg;
pub use ackee_physics as physics;
pub use ackee_platform as platform;
pub use ackee_ragdoll as ragdoll;
pub use ackee_reflect as reflect;
pub use ackee_render as render;
pub use ackee_render::animation;
pub use ackee_report as report;
pub use ackee_scene as scene;
pub use ackee_script_host as script_host;
pub use ackee_terragen as terragen;
pub use ackee_terrain as terrain;
pub use ackee_vfs as vfs;
pub use ackee_water as water_core;

/// The types most games need.
pub mod prelude {
    pub use crate::game::{
        GameAssets, GamePlugin, GameReport, InputReplay, SaveSettings, StatusText,
    };
    pub use crate::{App, AppExit, EngineError, Plugin, ScriptHost, ScriptPlugin, Stage, system};
    pub use ackee_asset::{ImageData, MeshData, ModelData, load_gltf};
    pub use ackee_core::math::{Mat4, Quat, Vec2, Vec3, Vec4};
    pub use ackee_core::{FixedTime, Handle, Time};
    pub use ackee_ecs::{Added, Changed, CommandQueue, Component, Entity, With, Without, World};
    pub use ackee_platform::{Input, KeyCode, MouseButton, WindowConfig};
    pub use ackee_render::{
        Camera, DirectionalLight, MaterialDesc, MaterialTexture, MeshRenderer, Renderer,
        TextureOptions,
    };
    pub use ackee_scene::{Children, GlobalTransform, Interpolated, Parent, Transform};
}
