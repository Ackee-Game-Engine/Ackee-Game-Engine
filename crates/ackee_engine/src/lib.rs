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

pub mod animation_graph;
mod app;
pub mod character_api;
pub mod characters;
pub mod cloth;
pub mod cook;
pub mod engine_components;
mod error;
pub mod faces;
pub mod game;
pub mod hair;
pub mod import_report;
pub mod netplay;
pub mod render_volumes;
pub mod replication;
pub mod rigs;
mod runner;
pub mod schedule;
mod scripting;
pub mod simulation;
pub mod terrain_foliage;
pub mod terrain_physics;
pub mod terrain_streaming;

pub use app::{App, AppExit, Plugin, Simulation};
pub use error::EngineError;
pub use schedule::{Schedule, Stage, SystemSpec, system};
pub use scripting::{
    ModuleId, ReloadReport, ScriptError, ScriptHost, ScriptPlugin, load_graph_module,
};

pub use ackee_anim as anim;
pub use ackee_asset as asset;
pub use ackee_audio as audio;
pub use ackee_core as core;
pub use ackee_ecs as ecs;
pub use ackee_graph as graph;
pub use ackee_net as net;
pub use ackee_physics as physics;
pub use ackee_platform as platform;
pub use ackee_ragdoll as ragdoll;
pub use ackee_reflect as reflect;
pub use ackee_render as render;
pub use ackee_render::animation;
pub use ackee_scene as scene;
pub use ackee_script_host as script_host;
pub use ackee_terrain as terrain;
pub use ackee_vfs as vfs;

/// The types most games need.
pub mod prelude {
    pub use crate::game::{GameAssets, GamePlugin, GameReport, InputReplay, StatusText};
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
