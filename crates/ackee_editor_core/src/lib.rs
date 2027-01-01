//! Editor logic without a user interface: scene documents with undo/redo, keeping a live
//! world in sync with them, picking, the scene camera, the content browser's asset model,
//! project settings, background builds, play-in-editor, and the graph debugger.
//!
//! The `ackee_editor` crate puts an egui interface on top. Keeping the logic here means it
//! is tested without a window and builds with the same Rust version as the runtime.

pub mod animators;
mod asset_commands;
pub mod asset_db;
pub mod asset_inspector;
pub mod asset_ops;
pub mod assets;
pub mod audio_debugger;
mod autosave;
pub mod bake;
pub mod behaviour_tree;
pub mod build;
pub mod camera;
pub mod character_creator;
pub mod curves;
pub mod data_rules;
mod editor;
pub mod effect_editor;
pub mod extension_actions;
pub mod extensions;
pub mod foliage_paint;
pub mod geometry;
pub mod gizmos;
pub mod graph_arrange;
pub mod graph_debug;
pub mod graph_editor;
pub mod graph_search;
pub mod history;
pub mod import;
pub mod level_design;
pub mod level_tools;
pub mod library;
pub mod live_link;
pub mod material_editor;
pub mod model_inspector;
pub mod navigation;
pub mod particle_editor;
pub mod picking;
pub mod pie;
pub mod pin_values;
pub mod pipeline;
pub mod placement;
pub mod prefab;
pub mod prefab_edit;
pub mod procedural;
pub mod ragdoll;
pub mod reference_view;
pub mod rig_debugger;
pub mod rooms;
mod sandbox;
pub mod sequencer;
pub mod sky_tools;
pub mod source_control;
pub mod starter_pack;
mod sub_levels;
pub use sub_levels::SubLevelFile;
pub mod terrain;
pub mod terrain_files;
pub mod terrain_gpu;
pub mod terrain_stack;
pub mod tile_painter;
pub mod ui_designer;
pub mod water;
pub mod weather_tools;
pub mod world_view;

pub use camera::{EditorCamera, ViewAngle};
pub use character_creator::{CreatorSession, CreatorState};
pub use data_rules::DataRuleRow;
pub use editor::{
    ComponentView, DropTarget, Editor, EditorOptions, EntityKind, HierarchyRow, ModuleResourceRow,
    ModuleSystemRow, PlayState, Preset, PresetCategory, PropertyRow, RuleRow, VatPreview,
    collider_children, transform_desc,
};
pub use history::{Edit, EntityPath, History};
pub use level_tools::{CameraBookmark, Matching, SceneViewState};
pub use pie::{NetPlayMode, NetPlaySettings, NetPlayStats};
