//! The engine's tool sets, one module per area.
//!
//! Each registers its tools through a `&'static [ToolDesc]` table (see [`crate::desc`]) and
//! reaches the project through the shared [`crate::session::Session`].

pub mod animation;
pub mod assets;
pub mod audio;
pub mod characters;
pub mod cinematics;
pub mod code;
pub mod console;
pub mod effects;
pub mod gameplay;
pub mod graph;
pub mod launcher;
pub mod live;
pub mod nav;
pub mod pcg;
pub mod pipeline;
pub mod project;
pub mod rooms;
pub mod run;
pub mod scene;
pub mod sky;
pub mod terrain;
pub mod two_d;
pub mod ui;
pub mod vcs;
pub mod water;
pub mod weather_map;
pub mod world;

use serde_json::{Map, Value, json};

use crate::session::Shared;

/// Registers every engine area with a server, in the order a client should meet them.
///
/// `ackee mcp`, `ackee edit --mcp` and `ackee run --mcp` all serve the same tools; what
/// differs is the session behind them and what the permissions allow.
pub fn add_all(
    server: &mut crate::server::Server,
    session: Shared,
    logs: Option<ackee_core::log::LogBuffer>,
) {
    server
        .add(Box::new(project::ProjectTools::new(session.clone())))
        .add(Box::new(launcher::LauncherTools))
        .add(Box::new(assets::AssetTools::new(session.clone())))
        .add(Box::new(assets::database::AssetDbTools::new(
            session.clone(),
        )))
        .add(Box::new(scene::SceneTools::new(session.clone())))
        .add(Box::new(sky::SkyTools::new(session.clone())))
        .add(Box::new(terrain::TerrainTools::new(session.clone())))
        .add(Box::new(pcg::PcgTools::new(session.clone())))
        .add(Box::new(water::WaterTools::new(session.clone())))
        .add(Box::new(weather_map::WeatherMapTools::new(session.clone())))
        .add(Box::new(two_d::TilemapTools::new(session.clone())))
        .add(Box::new(gameplay::GameplayTools::new(session.clone())))
        .add(Box::new(nav::NavTools::new(session.clone())))
        .add(Box::new(rooms::RoomTools::new(session.clone())))
        .add(Box::new(code::CodeTools::new(session.clone())))
        .add(Box::new(graph::GraphTools::new(session.clone())))
        .add(Box::new(characters::CharacterTools::new(session.clone())))
        .add(Box::new(
            run::RunTools::new(session.clone()).with_logs(logs),
        ))
        .add(Box::new(console::ConsoleTools::new(session.clone())))
        .add(Box::new(live::LiveTools::new(session.clone())))
        .add(Box::new(audio::AudioTools::new(session.clone())))
        .add(Box::new(pipeline::PipelineTools::new(session.clone())))
        .add(Box::new(vcs::VcsTools::new(session.clone())))
        .add(Box::new(animation::AnimationTools::new(session.clone())))
        .add(Box::new(ui::UiTools::new(session.clone())))
        .add(Box::new(world::WorldTools::new(session.clone())))
        .add(Box::new(cinematics::CinematicsTools::new(session.clone())))
        .add(Box::new(effects::EffectTools::new(session)));
}

use crate::toolset::ToolError;

/// Every tool the engine offers, in the order the areas are registered.
///
/// The book's reference and the table's own tests read this, so a new area that is added to
/// [`add_all`] and not to this shows up as a tool the book does not document.
pub fn all() -> Vec<&'static crate::desc::ToolDesc> {
    project::TOOLS
        .iter()
        .chain(launcher::TOOLS)
        .chain(assets::TOOLS)
        .chain(assets::database::TOOLS)
        .chain(scene::TOOLS)
        .chain(sky::TOOLS)
        .chain(terrain::TOOLS)
        .chain(pcg::TOOLS)
        .chain(water::TOOLS)
        .chain(weather_map::TOOLS)
        .chain(two_d::TOOLS)
        .chain(gameplay::TOOLS)
        .chain(nav::TOOLS)
        .chain(rooms::TOOLS)
        .chain(code::TOOLS)
        .chain(graph::TOOLS)
        .chain(characters::TOOLS)
        .chain(run::TOOLS)
        .chain(console::TOOLS)
        .chain(live::TOOLS)
        .chain(audio::TOOLS)
        .chain(pipeline::TOOLS)
        .chain(vcs::TOOLS)
        .chain(animation::TOOLS)
        .chain(ui::TOOLS)
        .chain(world::TOOLS)
        .chain(cinematics::TOOLS)
        .chain(effects::TOOLS)
        .collect()
}

/// Turns a `Result<_, String>` from the editor into a tool failure.
pub fn failed<T>(result: Result<T, String>) -> Result<T, ToolError> {
    result.map_err(ToolError::new)
}

/// An object with the null entries dropped, so a result carries only what it knows.
pub fn compact(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut object = Map::new();
    for (key, value) in entries {
        if !value.is_null() {
            object.insert(key.into(), value);
        }
    }
    Value::Object(object)
}

/// `Some(value)` as JSON, or null.
pub fn maybe<T: Into<Value>>(value: Option<T>) -> Value {
    value.map_or(Value::Null, Into::into)
}

/// How many entries a listing returns when the call does not say.
pub const DEFAULT_LIMIT: i64 = 200;
/// The most entries one call can ask for.
pub const MAX_LIMIT: i64 = 2000;

/// One page of a list, with the offset to continue from.
pub fn page<T>(items: &[T], offset: i64, limit: Option<i64>) -> (&[T], Value) {
    let start = (offset.max(0) as usize).min(items.len());
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let end = (start + limit).min(items.len());
    let next = if end < items.len() {
        json!(end)
    } else {
        Value::Null
    };
    (&items[start..end], next)
}
