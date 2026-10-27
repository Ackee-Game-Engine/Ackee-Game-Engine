//! `cinematics.*`: Phase 81 for an assistant. A sequence read as its timeline (shots, cuts,
//! curve tracks, sub-sequences, fades, takes and captions), changed a step at a time as the
//! Sequencer tab changes it, rendered to frames and EXRs, and gameplay recorded into one.
//!
//! The first two work on the project's files through the editor's history, so an assistant's
//! changes undo like anyone's; the last two run `ackee render` and `ackee run` as `game.*`
//! does.

use ackee_editor_core::sequencer::{
    Moment, add_caption, add_fade, add_shot, add_subsequence, add_take, moment_span, move_moment,
    remove_moment,
};
use ackee_engine::scene::format::{
    CameraCut, CaptionKey, FadeKey, SequenceDesc, ShotDesc, SubSequenceKey, TakeKey,
};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::compact;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const KINDS: &[&str] = &[
    "shot",
    "cut",
    "subsequence",
    "fade",
    "take",
    "caption",
    "curve_key",
];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "cinematics.sequence",
        title: "A sequence's timeline",
        summary: "A `*.sequence.ron` as the Sequencer shows it: its length, shots, camera \
                  cuts, curve tracks, sub-sequences, fades, takes and captions.",
        details: "Its length is what plays, with its sub-sequences played into it. With \
                  `time`, also the shot, camera and fade at that time, as a movie render's \
                  burn-in names them.",
        permission: Permission::Read,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.sequence.ron`, relative to the asset root",
            ),
            Param::optional("time", ParamType::Number, "Seconds into the sequence"),
        ],
        result: "`duration`, `shots` (name, start, end, camera), `cuts`, `curves` (target, \
                 component, field, channel, keys), `properties`, `subsequences`, `fades`, \
                 `takes`, `captions` (time, seconds, speaker, text); with `time`, `at` (shot, \
                 camera, fade).",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "cinematics.edit",
        title: "Change a sequence's timeline",
        summary: "Adds, moves or removes a shot, camera cut, sub-sequence, fade, take, caption \
                  or curve key of a sequence, as one undo step.",
        details: "`add` takes the kind's fields: a shot `name`, `time` (start), `seconds` \
                  (length) and `camera`; a cut `time`, `camera` and `seconds` (blend); a \
                  sub-sequence `time` and `file`; a fade `time`, `seconds` and `to`; a take \
                  `time`, `target` and `file`; a caption `time`, `seconds`, `text` and \
                  `speaker`; a curve key `index` (the curve track), `time` and `value`. `move` \
                  and `remove` name an entry by `kind` and `index` (as `cinematics.sequence` \
                  lists them); `move` takes the new `time`.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "The `*.sequence.ron`, relative to the asset root",
            ),
            Param::required(
                "action",
                ParamType::Enum(&["add", "move", "remove"]),
                "What to do",
            ),
            Param::required("kind", ParamType::Enum(KINDS), "What it is done to"),
            Param::optional("index", ParamType::COUNT, "The entry, for move and remove"),
            Param::optional("time", ParamType::Number, "Seconds"),
            Param::optional("seconds", ParamType::Number, "A length, a blend or a fade"),
            Param::optional("name", ParamType::Text, "A shot's name"),
            Param::optional("camera", ParamType::Text, "A camera entity's path"),
            Param::optional("target", ParamType::Text, "A take's character, by path"),
            Param::optional("file", ParamType::Text, "A sub-sequence's or a take's file"),
            Param::optional("text", ParamType::Text, "A caption's line or string key"),
            Param::optional("speaker", ParamType::Text, "Who speaks a caption"),
            Param::optional("to", ParamType::Number, "A fade's level, 0 clear to 1"),
            Param::optional("value", ParamType::Number, "A curve key's value"),
        ],
        result: "`moment`: the kind and index of what was added or moved, and the sequence \
                 as `cinematics.sequence` reads it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "cinematics.render",
        title: "Render a sequence",
        summary: "`ackee render --sequence`: the movie render, with EXR frames, passes and \
                  burn-ins, into a folder of the project.",
        details: "Each frame is accumulated from `samples` jittered sub-frames (anti-aliasing \
                  and motion blur). `exr` writes OpenEXR frames (`half` or `float`) with the \
                  scene's linear light, the finished frame and the `passes` asked for (depth, \
                  normals, motion, id); `burn_in` draws the title, shot, lens, frame and \
                  timecode into the PNGs; `shot` renders one shot. Two renders of the same \
                  sequence are the same bytes.",
        permission: Permission::Run,
        params: &[
            Param::required(
                "sequence",
                ParamType::Path,
                "The `*.sequence.ron`, relative to the asset root",
            ),
            Param::required(
                "out",
                ParamType::Path,
                "The folder for the frames, relative to the project",
            ),
            Param::optional("frames", ParamType::COUNT, "Frames; the sequence's length"),
            Param::optional(
                "samples",
                ParamType::COUNT,
                "Sub-frames a frame (default 1)",
            ),
            Param::optional("size", ParamType::Text, "`WxH` (default 1920x1080)"),
            Param::optional("fps", ParamType::Number, "Frames a second (default 60)"),
            Param::optional("exr", ParamType::Enum(&["half", "float"]), "EXR precision"),
            Param::optional(
                "passes",
                ParamType::Text,
                "`depth,normals,motion,id` or `all`, with `exr`",
            ),
            Param::optional("burn_in", ParamType::Bool, "Burn-ins on the PNGs"),
            Param::optional("shot", ParamType::Text, "Only this shot"),
        ],
        result: "`ok`, `files` (how many of each kind were written) and `output` (the last \
                 lines, with the frame time in ms and fps).",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "cinematics.record_take",
        title: "Record a take",
        summary: "Runs the game without a window (from a replay, which makes it exact) and \
                  records where things went into a `*.sequence.ron` that plays it back.",
        details: "Every tick, the take recorder keeps the targets' transforms (every named \
                  top-level entity, or `targets`) and the active camera; the sequence keys \
                  each transform that moved on every tick and cuts where the camera changed, \
                  and plays back exactly where nothing else moves those entities.",
        permission: Permission::Run,
        params: &[
            Param::required(
                "out",
                ParamType::Path,
                "The `*.sequence.ron` to write, relative to the asset root",
            ),
            Param::optional("replay", ParamType::Path, "An input recording to replay"),
            Param::optional("frames", ParamType::COUNT, "Frames to run (default 600)"),
            Param::optional(
                "targets",
                ParamType::Array(&ParamType::Text),
                "The entities to record, by path",
            ),
        ],
        result: "`ok`, `ticks`, `tracks` (each target and field) and `cuts`.",
        read_only: false,
        long_running: true,
    },
];

/// The `cinematics.*` tools.
#[derive(Debug)]
pub struct CinematicsTools {
    session: Shared,
}

impl CinematicsTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for CinematicsTools {
    fn area(&self) -> &'static str {
        "cinematics"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "cinematics.sequence" => sequence(&self.session.borrow(), args),
            "cinematics.edit" => edit(&mut self.session.borrow_mut(), args),
            "cinematics.render" => render(&self.session, args, ctx),
            "cinematics.record_take" => record_take(&self.session, args, ctx),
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

/// A sequence as the Sequencer shows it.
fn timeline(desc: &SequenceDesc, played: &SequenceDesc) -> Value {
    json!({
        "duration": round(played.duration()),
        "stop": format!("{:?}", desc.stop),
        "shots": desc.shots.iter().map(|s| json!({
            "name": s.name, "start": round(s.start), "end": round(s.end), "camera": s.camera,
        })).collect::<Vec<_>>(),
        "cuts": desc.camera.iter().map(|c| json!({
            "time": round(c.time), "camera": c.camera, "blend": round(c.blend),
        })).collect::<Vec<_>>(),
        "properties": desc.properties.iter().map(|t| json!({
            "target": t.target, "component": t.component, "field": t.field, "keys": t.keys.len(),
        })).collect::<Vec<_>>(),
        "curves": desc.curves.iter().map(|t| json!({
            "target": t.target, "component": t.component, "field": t.field,
            "channel": t.channel,
            "keys": t.curve.keys.iter().map(|k| json!({
                "time": round(k.time), "value": round(k.value), "mode": format!("{:?}", k.mode),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "subsequences": desc.subsequences.iter().map(|k| json!({
            "time": round(k.time), "sequence": k.sequence, "start": round(k.start),
            "length": round(k.length),
        })).collect::<Vec<_>>(),
        "fades": desc.fades.iter().map(|f| json!({
            "time": round(f.time), "seconds": round(f.seconds), "to": round(f.to),
            "color": f.color,
        })).collect::<Vec<_>>(),
        "takes": desc.takes.iter().map(|k| json!({
            "time": round(k.time), "target": k.target, "take": k.take, "length": round(k.length),
        })).collect::<Vec<_>>(),
        "captions": desc.captions.iter().map(|c| json!({
            "time": round(c.time), "seconds": round(c.seconds), "speaker": c.speaker,
            "text": c.text,
        })).collect::<Vec<_>>(),
    })
}

fn load(session: &Session, relative: &str) -> Result<(SequenceDesc, SequenceDesc), ToolError> {
    let path = session.asset_path(relative)?;
    let desc = SequenceDesc::load(&path).map_err(ToolError::new)?;
    let root = session.asset_root().to_path_buf();
    let played = desc
        .flatten(&mut |p| SequenceDesc::load(&root.join(p)))
        .map_err(ToolError::new)?;
    Ok((desc, played))
}

fn sequence(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = args.text("path")?;
    let time = args.opt_number("time")?.map(|t| t as f32);
    let (desc, played) = load(session, path)?;
    let mut out = timeline(&desc, &played);
    if let Some(time) = time {
        let (fade, _) = played.fade_at(time);
        out["at"] = compact([
            ("time", round(time)),
            (
                "shot",
                played.shot_at(time).map_or(Value::Null, |s| json!(s.name)),
            ),
            (
                "camera",
                ackee_editor_core::sequencer::camera_at(&played, time)
                    .map_or(Value::Null, |c| json!(c)),
            ),
            ("fade", round(fade)),
        ]);
    }
    Ok(ToolOutput::json(out))
}

fn kind_moment(kind: &str, index: usize) -> Option<Moment> {
    Some(match kind {
        "shot" => Moment::Shot(index),
        "cut" => Moment::Cut(index),
        "subsequence" => Moment::SubSequence(index),
        "fade" => Moment::Fade(index),
        "take" => Moment::Take(index),
        "caption" => Moment::Caption(index),
        _ => return None,
    })
}

fn moment_json(moment: Moment) -> Value {
    let (kind, index) = match moment {
        Moment::Shot(i) => ("shot", i),
        Moment::Cut(i) => ("cut", i),
        Moment::SubSequence(i) => ("subsequence", i),
        Moment::Fade(i) => ("fade", i),
        Moment::Take(i) => ("take", i),
        Moment::Caption(i) => ("caption", i),
    };
    json!({ "kind": kind, "index": index })
}

fn edit(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    // Every argument is read before any is acted on.
    let relative = args.text("path")?.to_owned();
    let action = args.text("action")?.to_owned();
    let kind = args.text("kind")?.to_owned();
    let index = args.opt_int("index")?.map(|i| i.max(0) as usize);
    let time = args.opt_number("time")?.map(|t| t as f32);
    let seconds = args.opt_number("seconds")?.map(|t| t as f32);
    let name = args.opt_text("name")?.map(str::to_owned);
    let camera = args.opt_text("camera")?.map(str::to_owned);
    let target = args.opt_text("target")?.map(str::to_owned);
    let file = args.opt_text("file")?.map(str::to_owned);
    let text = args.opt_text("text")?.map(str::to_owned);
    let speaker = args.opt_text("speaker")?.map(str::to_owned);
    let to = args.opt_number("to")?.map(|t| t as f32);
    let value = args.opt_number("value")?.map(|t| t as f32);
    let path = session.asset_path(&relative)?;
    let need = |what: &str, v: Option<String>| {
        v.filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("adding a {kind} needs `{what}`"))
    };
    let at = time.unwrap_or(0.0).max(0.0);
    let mut moment = None;
    let label = format!("{} {kind}", capitalised(&action));
    let editor = session.editor_mut();
    let result = editor.edit_sequence(&path, &label, |desc| {
        match (action.as_str(), kind.as_str()) {
            ("add", "shot") => {
                let length = seconds.unwrap_or(2.0).max(0.0);
                moment = Some(add_shot(
                    desc,
                    ShotDesc {
                        name: need("name", name)?,
                        start: at,
                        end: at + length,
                        camera: need("camera", camera)?,
                    },
                ));
            }
            ("add", "cut") => {
                let cut = CameraCut {
                    time: at,
                    camera: need("camera", camera)?,
                    blend: seconds.unwrap_or(0.0).max(0.0),
                };
                let index = desc.camera.partition_point(|c| c.time <= at);
                desc.camera.insert(index, cut);
                moment = Some(Moment::Cut(index));
            }
            ("add", "subsequence") => {
                moment = Some(add_subsequence(
                    desc,
                    SubSequenceKey {
                        time: at,
                        sequence: need("file", file)?,
                        start: 0.0,
                        length: seconds.unwrap_or(0.0).max(0.0),
                    },
                ));
            }
            ("add", "fade") => {
                moment = Some(add_fade(
                    desc,
                    FadeKey {
                        time: at,
                        seconds: seconds.unwrap_or(1.0).max(0.0),
                        to: to.unwrap_or(1.0).clamp(0.0, 1.0),
                        color: [0.0; 3],
                    },
                ));
            }
            ("add", "take") => {
                moment = Some(add_take(
                    desc,
                    TakeKey {
                        time: at,
                        target: need("target", target)?,
                        take: need("file", file)?,
                        length: seconds.unwrap_or(0.0).max(0.0),
                        until: None,
                    },
                ));
            }
            ("add", "caption") => {
                moment = Some(add_caption(
                    desc,
                    CaptionKey {
                        time: at,
                        speaker: speaker.filter(|s| !s.trim().is_empty()),
                        text: need("text", text)?,
                        seconds: seconds.unwrap_or(2.0).max(0.1),
                    },
                ));
            }
            ("add", "curve_key") => {
                let track = index.ok_or("a curve key needs `index`, its curve track")?;
                let value = value.ok_or("a curve key needs `value`")?;
                let curve = &mut desc
                    .curves
                    .get_mut(track)
                    .ok_or_else(|| format!("the sequence has no curve track {track}"))?
                    .curve;
                curve.set_key(at, value);
            }
            ("move" | "remove", "curve_key") => {
                return Err("curve keys are added here; move and remove them in the \
                            Sequencer"
                    .into());
            }
            ("move", kind) => {
                let m = kind_moment(kind, index.ok_or("`move` needs `index`")?)
                    .ok_or("no such kind")?;
                let time = time.ok_or("`move` needs `time`")?;
                moment = Some(
                    move_moment(desc, m, time)
                        .ok_or_else(|| format!("the sequence has no {kind} {}", m_index(m)))?,
                );
            }
            ("remove", kind) => {
                let m = kind_moment(kind, index.ok_or("`remove` needs `index`")?)
                    .ok_or("no such kind")?;
                if moment_span(desc, m).is_none() || !remove_moment(desc, m) {
                    return Err(format!("the sequence has no {kind} {}", m_index(m)));
                }
            }
            (other, _) => return Err(format!("no action `{other}`")),
        }
        Ok(())
    });
    let desc = result.map_err(ToolError::new)?;
    let root = session.asset_root().to_path_buf();
    let played = desc
        .flatten(&mut |p| SequenceDesc::load(&root.join(p)))
        .unwrap_or_else(|_| desc.clone());
    Ok(ToolOutput::json(json!({
        "moment": moment.map_or(Value::Null, moment_json),
        "sequence": timeline(&desc, &played),
    })))
}

fn m_index(moment: Moment) -> usize {
    match moment {
        Moment::Shot(i)
        | Moment::Cut(i)
        | Moment::SubSequence(i)
        | Moment::Fade(i)
        | Moment::Take(i)
        | Moment::Caption(i) => i,
    }
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn render(session: &Shared, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
    let sequence = args.text("sequence")?.to_owned();
    let out = args.text("out")?.to_owned();
    let frames = args.opt_int("frames")?;
    let samples = args.opt_int("samples")?;
    let size = args.opt_text("size")?.map(str::to_owned);
    let fps = args.opt_number("fps")?;
    let exr = args.opt_text("exr")?.map(str::to_owned);
    let passes = args.opt_text("passes")?.map(str::to_owned);
    let burn_in = args.bool("burn_in", false)?;
    let shot = args.opt_text("shot")?.map(str::to_owned);
    if let Some(passes) = &passes {
        ackee_engine::movie::parse_passes(passes).map_err(ToolError::new)?;
    }
    let (dir, out_dir) = {
        let session = session.borrow();
        session.asset_path(&sequence)?;
        (session.root().to_path_buf(), session.project_path(&out)?)
    };
    let assets_relative = sequence.replace('\\', "/");
    let mut command = super::run::ackee_command()?;
    command
        .arg("render")
        .arg(&dir)
        .arg("--out")
        .arg(&out_dir)
        .args(["--sequence", &assets_relative]);
    for (flag, value) in [
        ("--frames", frames.map(|v| v.to_string())),
        ("--samples", samples.map(|v| v.to_string())),
        ("--size", size),
        ("--fps", fps.map(|v| v.to_string())),
        ("--exr", exr),
        ("--passes", passes),
        ("--shot", shot),
    ] {
        if let Some(value) = value {
            command.args([flag, &value]);
        }
    }
    if burn_in {
        command.arg("--burn-in");
    }
    let (ok, lines) = super::run::stream(command, ctx)?;
    let mut files = serde_json::Map::new();
    if let Ok(entries) = std::fs::read_dir(&out_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = name.rsplit('.').next().unwrap_or("").to_owned();
            let count = files.get(&kind).and_then(Value::as_u64).unwrap_or(0);
            files.insert(kind, json!(count + 1));
        }
    }
    let tail = lines.len().saturating_sub(10);
    Ok(ToolOutput::json(json!({
        "ok": ok,
        "files": files,
        "output": lines[tail..],
    })))
}

fn record_take(session: &Shared, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
    let out = args.text("out")?.to_owned();
    let replay = args.opt_text("replay")?.map(str::to_owned);
    let frames = args.opt_int("frames")?.unwrap_or(600).clamp(1, 100_000);
    let targets: Option<Vec<String>> = args.opt_array("targets")?.map(|list| {
        list.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    });
    if !out.ends_with(".sequence.ron") {
        return Err(ToolError::new("a take is written as a `*.sequence.ron`"));
    }
    let (dir, out_path, replay_path) = {
        let session = session.borrow();
        (
            session.root().to_path_buf(),
            session.asset_path(&out)?,
            replay.map(|r| session.asset_path(&r)).transpose()?,
        )
    };
    let mut command = super::run::ackee_command()?;
    command
        .arg("run")
        .arg(&dir)
        .arg("--simulate")
        .args(["--frames", &frames.to_string()])
        .arg("--record-take")
        .arg(&out_path);
    if let Some(replay) = &replay_path {
        command.arg("--replay").arg(replay);
    }
    if let Some(targets) = &targets {
        command.args(["--take-targets", &targets.join(",")]);
    }
    let (ok, lines) = super::run::stream(command, ctx)?;
    let take = SequenceDesc::load(&out_path).ok();
    let tail = lines.len().saturating_sub(10);
    Ok(ToolOutput::json(compact([
        ("ok", json!(ok && take.is_some())),
        (
            "tracks",
            take.as_ref().map_or(Value::Null, |t| {
                json!(
                    t.properties
                        .iter()
                        .map(|p| json!({
                            "target": p.target, "field": p.field, "keys": p.keys.len(),
                        }))
                        .collect::<Vec<_>>()
                )
            }),
        ),
        (
            "ticks",
            take.as_ref()
                .and_then(|t| t.properties.first())
                .map_or(Value::Null, |p| json!(p.keys.len().saturating_sub(1))),
        ),
        (
            "cuts",
            take.as_ref().map_or(Value::Null, |t| {
                json!(
                    t.camera
                        .iter()
                        .map(|c| json!({
                            "time": round(c.time), "camera": c.camera,
                        }))
                        .collect::<Vec<_>>()
                )
            }),
        ),
        ("output", json!(lines[tail..])),
    ])))
}
