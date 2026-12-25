//! `project.*`: what the project is, and the settings `ackee.toml` keeps.

use ackee_engine::physics::CollisionLayers;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ResourceDesc, ToolDesc};
use crate::progress::CallCtx;
use crate::session::Shared;
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ResourceContents, ToolError, ToolOutput, ToolSet};

const TEXT_LIST: ParamType = ParamType::Array(&ParamType::Text);
const PAIR_LIST: ParamType = ParamType::Array(&TEXT_LIST);

const WINDOW: &[Param] = &[
    Param::optional(
        "title",
        ParamType::Text,
        "The window's title; empty falls back to the project name",
    ),
    Param::optional("width", ParamType::COUNT, "Width in pixels"),
    Param::optional("height", ParamType::COUNT, "Height in pixels"),
    Param::optional("vsync", ParamType::Bool, "Wait for the display's refresh"),
    Param::optional(
        "frame_generation",
        ParamType::Bool,
        "Present a generated frame between every two rendered ones, in the windowed player only",
    ),
    Param::optional(
        "low_latency",
        ParamType::Text,
        "The GPU driver's low latency mode in the windowed player (NVIDIA Reflex where the GPU has \
         it): `off`, `on` or `boost`",
    ),
    Param::optional(
        "dynamic_resolution",
        ParamType::Any,
        "Move the render scale to hold a GPU frame budget, in the windowed player outside a \
         replay: true or false, or an object of `budget_ms` (milliseconds), `min` and `max` \
         (render scales from 0.25 to 2) and `enabled`, whose fields left out are kept",
    ),
];

const LAYERS: &[Param] = &[
    Param::optional(
        "names",
        TEXT_LIST,
        "The collision layers besides `default`, which is always layer 0",
    ),
    Param::optional(
        "ignore",
        PAIR_LIST,
        "Pairs of layer names that do not collide, each a two-element array",
    ),
];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "project.info",
        title: "Project",
        summary: "Describes the open project: its manifest, language, scene and modules.",
        details: "Start here. The paths it reports are the ones every other tool takes: \
                  `assetRoot` for `assets.*` and `scene.*`, `dir` for `code.*`.",
        permission: Permission::Read,
        params: &[],
        result: "the project's name, language, directories (`roots` are the only ones any \
                 tool may touch), startup scene and input map, gameplay and graph modules, \
                 window, physics layers, networking and cooking settings.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "project.set_settings",
        title: "Change project settings",
        summary: "Writes the editable parts of `ackee.toml`, keeping its comments and order.",
        details: "Only `[game]`, `[window]` and `[physics.layers]` can be changed; anything \
                  left out is kept. An empty `scene` or `title` clears that key. New \
                  collision layers reach the open scene's physics at once.",
        permission: Permission::Edit,
        params: &[
            Param::optional(
                "scene",
                ParamType::Path,
                "The startup scene, relative to the project directory",
            ),
            Param::optional(
                "input",
                ParamType::Path,
                "The input map, relative to the project directory; empty removes it",
            ),
            Param::optional("window", ParamType::Object(WINDOW), "The game window"),
            Param::optional(
                "physics_layers",
                ParamType::Object(LAYERS),
                "The collision layer table",
            ),
        ],
        result: "the settings as they now stand, the same shape `project.info` reports them.",
        read_only: false,
        long_running: false,
    },
];

const RESOURCES: &[ResourceDesc] = &[ResourceDesc {
    uri: "ackee://project/manifest",
    name: "ackee.toml",
    title: "Project manifest",
    summary: "The project's `ackee.toml`, as it is on disk.",
    mime_type: "text/toml",
}];

/// The `project.*` tools.
#[derive(Debug)]
pub struct ProjectTools {
    session: Shared,
}

impl ProjectTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for ProjectTools {
    fn area(&self) -> &'static str {
        "project"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "project.info" => Ok(ToolOutput::json(info(&self.session)?)),
            "project.set_settings" => set_settings(&self.session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }

    fn resource_descs(&self) -> &'static [ResourceDesc] {
        RESOURCES
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        if uri != "ackee://project/manifest" {
            return None;
        }
        let session = self.session.borrow();
        Some(session.project().and_then(|project| {
            let path = project.manifest_path();
            let text = std::fs::read_to_string(&path).map_err(|error| {
                ToolError::new(format!("cannot read `{}`: {error}", path.display()))
            })?;
            Ok(vec![ResourceContents::text(uri, "text/toml", text)])
        }))
    }
}

/// Everything `project.info` reports.
fn info(session: &Shared) -> Result<Value, ToolError> {
    let session = session.borrow();
    let project = session.project()?;
    let manifest = &project.manifest;
    let editor = session.editor();
    let scene_path = project.scene_path();
    let layers = &manifest.physics.layers;
    Ok(json!({
        "name": manifest.project.name,
        "language": manifest.project.language.display_name(),
        "dir": project.dir.to_string_lossy(),
        "manifest": project.manifest_path().to_string_lossy(),
        "assetRoot": session.asset_root().to_string_lossy(),
        "roots": session
            .roots()
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        "scene": compact([
            ("startup", maybe(manifest.game.as_ref().map(|game| game.scene.clone()))),
            ("path", maybe(scene_path.map(|path| path.to_string_lossy().into_owned()))),
            ("open", maybe(editor.scene_path().map(|path| session.asset_name(path)))),
            ("title", json!(editor.scene_title())),
            ("dirty", json!(editor.is_dirty())),
        ]),
        "input": maybe(manifest.game.as_ref().and_then(|game| game.input.clone())),
        "modules": editor
            .modules()
            .iter()
            .map(|module| module.to_string_lossy())
            .collect::<Vec<_>>(),
        "graphModules": manifest
            .graphs
            .iter()
            .map(|module| json!({ "name": module.name, "dir": module.dir }))
            .collect::<Vec<_>>(),
        "window": json!({
            "title": maybe(manifest.window.title.clone()),
            "width": manifest.window.width,
            "height": manifest.window.height,
            "vsync": manifest.window.vsync,
            "frameGeneration": manifest.window.frame_generation.name(),
            "lowLatency": manifest.window.low_latency.name(),
            "dynamicResolution": json!({
                "enabled": manifest.window.dynamic_resolution.enabled,
                "budgetMs": manifest.window.dynamic_resolution.budget_ms,
                "min": manifest.window.dynamic_resolution.min,
                "max": manifest.window.dynamic_resolution.max,
            }),
        }),
        "physics": json!({
            "deterministic": manifest.physics.deterministic,
            "layers": { "names": layers.names, "ignore": layers.ignore },
        }),
        "net": json!({
            "tickRate": manifest.net.tick_rate,
            "snapshotRate": manifest.net.snapshot_rate,
            "port": manifest.net.port,
            "maxClients": manifest.net.max_clients,
        }),
        "cook": json!({
            "compressTextures": manifest.cook.compress_textures,
            "quantizeMeshes": manifest.cook.quantize_meshes,
            "compressAnimations": manifest.cook.compress_animations,
        }),
    }))
}

fn set_settings(shared: &Shared, args: &Args) -> Result<ToolOutput, ToolError> {
    let scene = args.opt_text("scene")?.map(str::to_string);
    let input = args.opt_text("input")?.map(str::to_string);
    let window = args.object("window")?.cloned();
    let layers = args.object("physics_layers")?.cloned();

    let mut session = shared.borrow_mut();
    // The layer table is applied through the editor, which also gives it to the open
    // scene's physics; everything else is a change to the manifest in memory.
    if let Some(layers) = &layers {
        let names: Vec<String> = strings(layers.get("names"));
        let ignore = pairs(layers.get("ignore"))?;
        let table = failed(CollisionLayers::new(&names, &ignore))?;
        failed(session.editor_mut().set_collision_layers(&table))?;
    }

    {
        let project = session.project_mut()?;
        if let Some(scene) = scene {
            match scene.trim() {
                "" => project.manifest.game = None,
                scene => match &mut project.manifest.game {
                    Some(game) => game.scene = scene.into(),
                    none => {
                        *none = Some(ackee_project::GameSection {
                            scene: scene.into(),
                            input: None,
                            save_version: 0,
                        })
                    }
                },
            }
        }
        if let Some(input) = input {
            let game = project.manifest.game.as_mut().ok_or_else(|| {
                ToolError::new("set `scene` first: an input map belongs to `[game]`")
            })?;
            game.input = match input.trim() {
                "" => None,
                input => Some(input.into()),
            };
        }
        if let Some(window) = &window {
            let settings = &mut project.manifest.window;
            if let Some(title) = window.get("title").and_then(Value::as_str) {
                settings.title = (!title.trim().is_empty()).then(|| title.to_string());
            }
            if let Some(width) = window.get("width").and_then(Value::as_u64) {
                settings.width = width.min(u32::MAX as u64) as u32;
            }
            if let Some(height) = window.get("height").and_then(Value::as_u64) {
                settings.height = height.min(u32::MAX as u64) as u32;
            }
            if let Some(vsync) = window.get("vsync").and_then(Value::as_bool) {
                settings.vsync = vsync;
            }
            if let Some(mode) = window.get("frame_generation") {
                use ackee_project::FrameGenerationSetting;
                settings.frame_generation = mode
                    .as_bool()
                    .map(FrameGenerationSetting::from)
                    .or_else(|| mode.as_str().and_then(FrameGenerationSetting::named))
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "window.frame_generation is true, false, `off`, `2x` to `6x` or \
                             `dynamic`, not `{mode}`"
                        ))
                    })?;
            }
            if let Some(mode) = window.get("low_latency").and_then(Value::as_str) {
                use ackee_project::LowLatencySetting::{Boost, Off, On};
                settings.low_latency = [Off, On, Boost]
                    .into_iter()
                    .find(|setting| setting.name() == mode)
                    .ok_or_else(|| {
                        ToolError::new(format!(
                            "window.low_latency is `off`, `on` or `boost`, not `{mode}`"
                        ))
                    })?;
            }
            if let Some(dynamic) = window.get("dynamic_resolution") {
                settings.dynamic_resolution =
                    dynamic_resolution(settings.dynamic_resolution, dynamic)?;
            }
        }
        if project.manifest.window.width == 0 || project.manifest.window.height == 0 {
            return Err(ToolError::new(
                "the window's width and height must be positive",
            ));
        }
        failed(project.manifest.net.validate())?;
    }
    failed(session.editor().save_project_settings())?;
    drop(session);
    Ok(ToolOutput::json(info(shared)?))
}

/// `window.dynamic_resolution` laid over what the project has: a switch, or an object of the
/// fields to change (an object turns it on unless it says `enabled: false`).
fn dynamic_resolution(
    mut setting: ackee_project::DynamicResolutionSetting,
    value: &Value,
) -> Result<ackee_project::DynamicResolutionSetting, ToolError> {
    match value {
        Value::Bool(on) => setting.enabled = *on,
        Value::Object(fields) => {
            let number = |name: &str| -> Result<Option<f32>, ToolError> {
                match fields.get(name) {
                    None => Ok(None),
                    Some(value) => value.as_f64().map(|v| Some(v as f32)).ok_or_else(|| {
                        ToolError::new(format!("dynamic_resolution.{name} is a number"))
                    }),
                }
            };
            if let Some(unknown) = fields
                .keys()
                .find(|key| !["enabled", "budget_ms", "min", "max"].contains(&key.as_str()))
            {
                return Err(ToolError::new(format!(
                    "dynamic_resolution has no `{unknown}`: it takes enabled, budget_ms, min and \
                     max"
                )));
            }
            setting.enabled = match fields.get("enabled") {
                None => true,
                Some(value) => value
                    .as_bool()
                    .ok_or_else(|| ToolError::new("dynamic_resolution.enabled is true or false"))?,
            };
            if let Some(budget) = number("budget_ms")? {
                setting.budget_ms = budget;
            }
            if let Some(min) = number("min")? {
                setting.min = min;
            }
            if let Some(max) = number("max")? {
                setting.max = max;
            }
        }
        _ => {
            return Err(ToolError::new(
                "dynamic_resolution is true, false, or an object of budget_ms, min, max and \
                 enabled",
            ));
        }
    }
    failed(setting.validate())?;
    Ok(setting)
}

/// Reads a list of strings, ignoring anything that is not one.
fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Reads pairs of layer names, naming a row that is not a pair.
fn pairs(value: Option<&Value>) -> Result<Vec<[String; 2]>, ToolError> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let names = strings(Some(row));
            <[String; 2]>::try_from(names).map_err(|names| {
                ToolError::new(format!(
                    "`ignore[{index}]` needs exactly two layer names, not {}",
                    names.len()
                ))
            })
        })
        .collect()
}
