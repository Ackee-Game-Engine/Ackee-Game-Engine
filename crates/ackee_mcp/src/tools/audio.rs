//! `audio.*`: the audio debugger (Phase 83a) on the game being played: why a sound is not
//! heard, and the mix as the debugger sees it, now or at a frame the timeline holds.

use ackee_editor_core::PlayState;
use ackee_editor_core::audio_debugger::AudioScrub;
use ackee_engine::audio::debug::VoiceView;
use ackee_engine::audio::{AudioDebugView, Diagnosis};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::compact;
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const FRAME: Param = Param::optional(
    "frame",
    ParamType::INT,
    "A past frame the debugger's timeline holds; the frame being played when left out",
);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "audio.why_silent",
        title: "Why is a sound silent",
        summary: "Every reason a sound is not heard: culled, virtual, ducked, occluded, bus \
                  muted, out of range, filtered, too quiet.",
        details: "Names a sound by its handle (`12` or `#12`) or by part of its file's path \
                  (the loudest match is taken), in the game being played. The reasons come \
                  from the record the game report is made from, strongest first, each with a \
                  `code` to match on: `not_playing`, `one_shot` (started, then not followed), \
                  `no_device`, `virtual` (past its container's limit), `culled` (past the \
                  voice cap), `out_of_range`, `occluded`, `ducked`, `bus_muted`, \
                  `volume_zero`, `filtered`, `too_quiet`. `frame` asks about a past frame: \
                  the timeline records while the editor's Audio panel or the overlay's audio \
                  page is open, or from the first `audio.*` call.",
        permission: Permission::Live,
        params: &[
            Param::required(
                "sound",
                ParamType::Text,
                "A handle's number, or part of the file's path",
            ),
            FRAME,
        ],
        result: "`heard`, `reasons` (each `code` and `message`), the `voice` it found (handle, \
                 kind, file, bus, real, heard_db, distance, occlusion, low_pass) and the `frame`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "audio.mix",
        title: "The mix",
        summary: "Voices real and virtual with their cost, buses with meters, snapshots and \
                  occlusion rays.",
        details: "What the audio debugger shows, from the game being played: each voice's \
                  heard level and cost to the audio thread, each bus's volume, ducking and \
                  meter (a device's only), the snapshots' weights and the rays from the \
                  listener. `frame` scrubs back over the timeline.",
        permission: Permission::Live,
        params: &[FRAME],
        result: "`frame`, `voices`, `buses`, `snapshots`, `rays`, `real`, `virtual`, \
                 `cost_ms_per_second` and `timeline` (its first and last frames).",
        read_only: true,
        long_running: false,
    },
];

/// The `audio.*` tools.
#[derive(Debug)]
pub struct AudioTools {
    session: Shared,
}

impl AudioTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for AudioTools {
    fn area(&self) -> &'static str {
        "audio"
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
            "audio.why_silent" => why_silent(session, args),
            "audio.mix" => mix(session, args),
            other => Err(ToolError::new(format!("unknown tool `{other}`"))),
        }
    }
}

/// The view asked for, recording from now on so a later call can scrub back.
fn view(session: &mut Session, args: &Args) -> Result<AudioDebugView, ToolError> {
    if session.editor().state() == PlayState::Editing {
        return Err(ToolError::new(
            "nothing is playing: call `editor.play` first",
        ));
    }
    let editor = session.editor_mut();
    if !editor.audio_recording() {
        editor.set_audio_recording(true);
    }
    let scrub = match args.opt_int("frame")? {
        Some(frame) => AudioScrub::Frame(frame.max(0) as u64),
        None => AudioScrub::Live,
    };
    editor.audio_view(scrub).ok_or_else(|| match scrub {
        AudioScrub::Live => ToolError::new("the game has no audio"),
        AudioScrub::Frame(frame) => ToolError::new(format!(
            "the timeline holds no frame at or before {frame}{}",
            editor
                .audio_timeline_range()
                .map_or_else(String::new, |(a, b)| format!(" (it holds {a} to {b})"))
        )),
    })
}

fn round(x: f32) -> Value {
    if x.is_finite() {
        json!((f64::from(x) * 100.0).round() / 100.0)
    } else {
        json!(null)
    }
}

fn voice_json(voice: &VoiceView) -> Value {
    compact([
        ("handle", json!(voice.handle.0)),
        ("kind", json!(voice.kind.name())),
        ("file", json!(voice.path)),
        ("bus", json!(voice.bus.to_string())),
        ("real", json!(voice.real)),
        ("volume", round(voice.volume)),
        ("heard_db", round(voice.heard_db)),
        ("distance", voice.distance.map_or(Value::Null, round)),
        (
            "max_distance",
            voice.max_distance.map_or(Value::Null, round),
        ),
        ("occlusion", round(voice.occlusion)),
        ("through_portal", json!(voice.through_portal)),
        ("low_pass", round(voice.low_pass)),
        ("cost_ms_per_second", round(voice.cost_us / 1_000.0)),
        ("frame", json!(voice.frame)),
    ])
}

fn diagnosis_json(diagnosis: &Diagnosis, frame: u64) -> Value {
    compact([
        ("frame", json!(frame)),
        ("heard", json!(diagnosis.heard)),
        (
            "reasons",
            json!(
                diagnosis
                    .reasons
                    .iter()
                    .map(|r| json!({ "code": r.code(), "message": r.message() }))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "voice",
            diagnosis.voice.as_ref().map_or(Value::Null, voice_json),
        ),
    ])
}

fn why_silent(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let sound = args.text("sound")?.to_owned();
    if sound.trim().is_empty() {
        return Err(ToolError::new("`sound` is empty"));
    }
    let view = view(session, args)?;
    let diagnosis = ackee_engine::audio::why_silent(&view, &sound);
    Ok(ToolOutput::json(diagnosis_json(&diagnosis, view.frame)))
}

fn mix(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let view = view(session, args)?;
    let timeline = session.editor().audio_timeline_range();
    Ok(ToolOutput::json(json!({
        "frame": view.frame,
        "device": view.device,
        "hrtf": view.hrtf,
        "real": view.real_count(),
        "virtual": view.virtual_count(),
        "cost_ms_per_second": round(view.cost_us() / 1_000.0),
        "voices": view.voices.iter().map(voice_json).collect::<Vec<_>>(),
        "buses": view.buses.iter().map(|bus| compact([
            ("bus", json!(bus.bus.to_string())),
            ("parent", bus.parent.map_or(Value::Null, |p| json!(p.to_string()))),
            ("volume", round(bus.volume)),
            ("mixed", round(bus.mixed)),
            ("chain", round(bus.chain)),
            ("duck_db", round(bus.duck_db)),
            ("level_db", bus.level_db.map_or(Value::Null, round)),
            ("muted", json!(bus.muted())),
            ("voices", json!(bus.voices)),
        ])).collect::<Vec<_>>(),
        "snapshots": view.snapshots.iter().map(|(name, weight)| json!({
            "name": name,
            "weight": round(*weight),
        })).collect::<Vec<_>>(),
        "rays": view.rays.iter().map(|ray| json!({
            "handle": ray.handle.0,
            "to": [round(ray.to.x), round(ray.to.y), round(ray.to.z)],
            "occlusion": round(ray.occlusion),
        })).collect::<Vec<_>>(),
        "timeline": timeline.map_or(Value::Null, |(a, b)| json!([a, b])),
    })))
}
