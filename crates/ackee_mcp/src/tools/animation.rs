//! `animation.*`: the Animator's Desk (Phase 80) for an assistant. What a character's clips
//! say besides their keys, a chain map proposed between two skeletons, and the animation
//! debugger on the game being played.
//!
//! The first two read the project's files, as the editor's Animation panel does; the third
//! reads what [`ackee_engine::animators::AnimationDebugger`] records while something wants it
//! -- the panel, or the first `animation.debug` call -- so a later call can scrub back.

use ackee_editor_core::PlayState;
use ackee_editor_core::animators::{ClipTimeline, load_rig};
use ackee_engine::anim::ChainMap;
use ackee_engine::animators::AnimFrame;
use ackee_engine::scene::character::CharacterAsset;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "animation.clips",
        title: "A character's clips",
        summary: "Each clip of a character with its length, events, sync markers, notify \
                  windows and float curves.",
        details: "Reads the `*.character.ron` and the models it plays (its own and its \
                  `animations` libraries). Notify windows fire `<name>:begin`, `<name>:tick` \
                  and `<name>:end` events in a game; curves are read from the graph's last \
                  tick. `clip` narrows the answer to one clip.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.character.ron`, relative to the asset root",
            ),
            Param::optional("clip", ParamType::Text, "Only this clip"),
        ],
        result: "`clips`: each `name`, `duration`, `events` and `markers` (time and name), \
                 `windows` (begin, end and name) and `curves` (name and keys); and the \
                 character's `chain_map`, `motion_databases` and `layers`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "animation.chain_map",
        title: "Propose a chain map",
        summary: "A chain map between two models' skeletons, found from their shapes: roots, \
                  legs, spines, necks and tails paired for retargeting.",
        details: "What the Animation panel's Retarget view proposes. Any skeleton, \
                  quadrupeds included; legs get IK goals. Nothing is written: save the \
                  returned text as a `*.chainmap.ron` and name it in the character's \
                  `chain_map` for its foreign clip libraries to be retargeted by it.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "source",
                ParamType::Path,
                "The model whose clips are retargeted, relative to the asset root",
            ),
            Param::required("target", ParamType::Path, "The model that plays them"),
        ],
        result: "`map` (the chain map as `*.chainmap.ron` text), `chains` (each name, source \
                 and target ends, IK), and `problems` (empty when both skeletons can play \
                 it).",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "animation.debug",
        title: "The animation debugger",
        summary: "Each character's graph state, blend weights, notifies and motion-matching \
                  choices on a tick of the game being played.",
        details: "The debugger records every animation graph once a fixed tick while the \
                  editor's Animation panel records or after the first call of this tool, \
                  keeping the last minute. `tick` scrubs back to a tick it holds; `name` \
                  narrows the answer to one character.",
        permission: Permission::Live,
        params: &[
            Param::optional(
                "tick",
                ParamType::INT,
                "A tick the debugger holds; the latest when left out",
            ),
            Param::optional("name", ParamType::Text, "Only the character of this name"),
        ],
        result: "`tick`, `timeline` (the first and last ticks held) and `characters`: each \
                 `name`, `graph`, `machines` (state, time in it, weights), `clips` (what plays \
                 each, time, weight), `matches` (clip, searched, switched, the cheapest \
                 `candidates` with their costs by channel), `events`, `curves` and \
                 `parameters`.",
        read_only: true,
        long_running: false,
    },
];

/// The `animation.*` tools.
#[derive(Debug)]
pub struct AnimationTools {
    session: Shared,
}

impl AnimationTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for AnimationTools {
    fn area(&self) -> &'static str {
        "animation"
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
        let mut session = self.session.borrow_mut();
        let session = &mut session;
        match desc.name {
            "animation.clips" => clips(session, args),
            "animation.chain_map" => chain_map(session, args),
            "animation.debug" => debug(session, args),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

fn round(x: f32) -> Value {
    if x.is_finite() {
        json!((f64::from(x) * 1000.0).round() / 1000.0)
    } else {
        json!(null)
    }
}

fn clips(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = session.asset_path(args.text("path")?)?;
    let only = args.opt_text("clip")?.map(str::to_owned);
    let asset = CharacterAsset::load(&path).map_err(|e| ToolError::new(e.to_string()))?;
    let mut clips = Vec::new();
    for model in asset.models() {
        let Ok(file) = session.asset_path(model) else {
            continue;
        };
        let Ok((_, list)) = load_rig(&file) else {
            continue;
        };
        for clip in list {
            if only.as_ref().is_some_and(|o| *o != clip.name) {
                continue;
            }
            let t = ClipTimeline::of(&asset, &clip.name, clip.duration);
            let pairs = |list: &[(f32, String)]| {
                list.iter()
                    .map(|(time, name)| json!({ "time": round(*time), "name": name }))
                    .collect::<Vec<_>>()
            };
            clips.push(json!({
                "name": clip.name,
                "model": model,
                "duration": round(clip.duration),
                "events": pairs(&t.events),
                "markers": pairs(&t.markers),
                "windows": t.windows.iter().map(|(b, e, n)| json!({
                    "name": n, "begin": round(*b), "end": round(*e),
                })).collect::<Vec<_>>(),
                "curves": t.curves.iter().map(|(n, keys)| json!({
                    "name": n,
                    "keys": keys.iter().map(|(t, v)| [round(*t), round(*v)]).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }));
        }
    }
    if let Some(only) = only
        && clips.is_empty()
    {
        return Err(ToolError::new(format!(
            "no model of the character has a clip `{only}`"
        )));
    }
    Ok(ToolOutput::json(json!({
        "clips": clips,
        "chain_map": asset.chain_map,
        "motion_databases": asset.motion_databases,
        "layers": asset.layers,
    })))
}

fn chain_map(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let source = session.asset_path(args.text("source")?)?;
    let target = session.asset_path(args.text("target")?)?;
    let (source, _) = load_rig(&source).map_err(ToolError::new)?;
    let (target, _) = load_rig(&target).map_err(ToolError::new)?;
    let map = ChainMap::detect(&source, &target);
    Ok(ToolOutput::json(json!({
        "map": map.to_ron(),
        "source_root": map.source_root,
        "target_root": map.target_root,
        "chains": map.chains.iter().map(|c| json!({
            "name": c.name,
            "source": [c.source.0, c.source.1],
            "target": [c.target.0, c.target.1],
            "ik": c.ik,
        })).collect::<Vec<_>>(),
        "problems": map.problems(&source, &target),
    })))
}

fn frame_json(frame: &AnimFrame, name: Option<&str>) -> Value {
    json!({
        "tick": frame.tick,
        "characters": frame
            .characters
            .iter()
            .filter(|c| name.is_none_or(|n| c.name == n))
            .map(|c| json!({
                "name": c.name,
                "entity": c.entity,
                "graph": c.graph,
                "machines": c.machines.iter().map(|m| json!({
                    "machine": m.machine,
                    "state": m.state,
                    "time_in_state": round(m.time_in_state),
                    "weights": m.weights.iter().map(|(s, w)| json!([s, round(*w)])).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "clips": c.clips.iter().map(|k| json!({
                    "owner": k.owner, "clip": k.clip, "time": round(k.time), "weight": round(k.weight),
                })).collect::<Vec<_>>(),
                "matches": c.matches.iter().map(|m| json!({
                    "node": m.node,
                    "clip": m.clip,
                    "time": round(m.time),
                    "searched": m.searched,
                    "switched": m.switched,
                    "candidates": m.candidates.iter().map(|k| json!({
                        "clip": k.clip,
                        "time": round(k.time),
                        "cost": round(k.cost),
                        "channels": k.channels.iter().map(|v| round(*v)).collect::<Vec<_>>(),
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "events": c.events,
                "curves": c.curves.iter().map(|(k, v)| (k.clone(), round(*v))).collect::<serde_json::Map<_, _>>(),
                "parameters": c.parameters,
            }))
            .collect::<Vec<_>>(),
    })
}

fn debug(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    if session.editor().state() == PlayState::Editing {
        return Err(ToolError::new(
            "nothing is playing: call `editor.play` first",
        ));
    }
    let editor = session.editor_mut();
    if !editor.animation_recording() {
        editor.set_animation_recording(true);
    }
    let tick = args.opt_int("tick")?.map(|t| t.max(0) as u64);
    let name = args.opt_text("name")?;
    let range = editor.animation_timeline_range();
    let Some(frame) = editor.animation_frame(tick) else {
        return Ok(ToolOutput::json(json!({
            "tick": null,
            "timeline": null,
            "characters": [],
            "note": "recording has just begun: step the game and ask again",
        })));
    };
    let mut out = frame_json(&frame, name);
    out["timeline"] = range.map_or(Value::Null, |(a, b)| json!([a, b]));
    Ok(ToolOutput::json(out))
}
