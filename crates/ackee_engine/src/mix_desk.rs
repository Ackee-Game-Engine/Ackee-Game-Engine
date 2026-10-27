//! Tools for sound designers (Phase 83, "Mix Desk"), on the engine's side.
//!
//! - **The debugger** (83a): [`AudioDebugger`] keeps a picture of the mix a frame
//!   ([`ackee_audio::AudioTimeline`]) while something is looking -- the F10 overlay's audio
//!   page, the editor's Audio panel, a replay run with `--audio-timeline` -- so it can be
//!   scrubbed back over the run. [`why_silent`] answers for a sound now or at a past frame.
//! - **Space** (83c): `[[audio.attenuation]]` curves, `air_absorption`, `hrtf` (the player's
//!   `audio.hrtf` setting wins) and `[[audio.convolution]]` rooms, applied by
//!   [`configure`].
//! - **Middleware** (83d): `[audio.middleware]` loads FMOD or Wwise through the shim
//!   ([`ackee_audio_middleware`]), the null backend where it cannot; [`update_middleware`]
//!   places the listener once a frame. Nothing middleware does is in the game report.
//! - **Modulation and timing** (83e): `[[audio.control]]` control buses, moved on the fixed
//!   tick by [`tick_modulation`]; [`control_set`], [`control_gate`] and [`play_quantized`] are
//!   what gameplay will call once ABI 1.51 has them (the final report's ABI needs).
//!
//! The functions gameplay will call act on the record at once rather than through the request
//! queue: no script can reach them before ABI 1.51, which will give them `AudioRequest`s of
//! their own (applied in order, as loops are).

use std::path::PathBuf;

use ackee_audio::attenuation::{AirAbsorption, register_curve};
use ackee_audio::convolution::ImpulseResponse;
use ackee_audio::modulation::{LfoShape, ModRoute, ModSource, ModTarget};
use ackee_audio::{Audio, AudioDebugView, AudioTimeline, Bus, Quantize, SoundHandle, SourceShape};
use ackee_audio_middleware::{Middleware, MiddlewareKind, NullMiddleware};
use ackee_ecs::World;

/// The player's setting for binaural sound (headphones): 1 on, 0 off.
pub const HRTF_SETTING: &str = "audio.hrtf";

/// The audio debugger's state: whether a picture is taken each frame, and the pictures.
#[derive(Debug, Clone, Default)]
pub struct AudioDebugger {
    /// Taken while this is on; the overlay's audio page and the editor's panel turn it on.
    pub recording: bool,
    pub timeline: AudioTimeline,
}

/// The project's middleware, or the null backend.
#[derive(Debug)]
pub struct AudioMiddleware(pub Box<dyn Middleware>);

impl Default for AudioMiddleware {
    fn default() -> Self {
        Self(Box::new(NullMiddleware::new(
            "no [audio.middleware] in ackee.toml",
        )))
    }
}

fn asset_root(world: &World) -> PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|assets| assets.root.clone())
        .unwrap_or_default()
}

/// Applies Phase 83's parts of `[audio]`: curves, the air, the HRTF, rooms, control buses and
/// middleware. Called by [`crate::audio::configure_mix`].
pub fn configure(world: &mut World, section: &ackee_project::AudioSection) -> Result<(), String> {
    for curve in &section.attenuations {
        let points: Vec<(f32, f32)> = curve.points.iter().map(|[t, g]| (*t, *g)).collect();
        register_curve(&curve.name, &points)?;
    }
    let root = asset_root(world);
    let saved_hrtf = world
        .resource::<ackee_scene::PlayerSettings>()
        .and_then(|settings| settings.values.get(HRTF_SETTING).copied())
        .map(|v| v != 0.0);
    let mut rooms = Vec::new();
    for room in &section.convolutions {
        let bus = Bus::parse(&room.bus).ok_or_else(|| {
            format!(
                "[[audio.convolution]] names a bus `{}` that is not one",
                room.bus
            )
        })?;
        let (label, response) = match &room.response {
            Some(file) => {
                let bytes = ackee_vfs::read(root.join(file))
                    .map_err(|e| format!("[[audio.convolution]] `{file}`: {e}"))?;
                let (channels, rate, samples) = ackee_audio::encode::decode_source(&bytes)
                    .map_err(|e| format!("[[audio.convolution]] `{file}`: {e}"))?;
                (
                    file.replace('\\', "/"),
                    ImpulseResponse::from_samples(rate, channels, &samples),
                )
            }
            None => {
                let seconds = room.seconds.unwrap_or(1.5);
                (
                    format!("generated {seconds}"),
                    ImpulseResponse::generated(48_000, seconds, 1),
                )
            }
        };
        rooms.push((bus, label, response, room.mix));
    }
    let mut controls = Vec::new();
    for control in &section.controls {
        controls.push((
            control.name.clone(),
            control_source(control)?,
            control_routes(control)?,
        ));
    }
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_air_absorption(AirAbsorption {
            scale: section.air_absorption.unwrap_or(0.0).max(0.0),
        });
        if let Some(on) = saved_hrtf.or(section.hrtf) {
            audio.set_hrtf(on);
        }
        for (bus, label, response, mix) in &rooms {
            audio.set_bus_convolution(*bus, Some((label, response)), *mix);
        }
        for (name, source, routes) in controls {
            audio.define_control(&name, source, routes);
        }
    }
    if let Some(middleware) = &section.middleware {
        let kind = MiddlewareKind::parse(&middleware.backend).ok_or_else(|| {
            format!(
                "[audio.middleware] backend `{}` is not fmod or wwise",
                middleware.backend
            )
        })?;
        let banks = root.join(&middleware.banks);
        let mut backend = ackee_audio_middleware::load(
            kind,
            &ackee_audio_middleware::search_directories(),
            &banks,
        );
        for bank in &middleware.load {
            if let Err(error) = backend.load_bank(bank) {
                ackee_core::log::warn!(%error, "middleware bank not loaded");
            }
        }
        world.insert_resource(AudioMiddleware(backend));
    }
    Ok(())
}

fn control_source(control: &ackee_project::AudioControlSection) -> Result<ModSource, String> {
    Ok(match control.source.as_str() {
        "lfo" => ModSource::Lfo {
            shape: LfoShape::parse(&control.shape).ok_or_else(|| {
                format!(
                    "[[audio.control]] `{}`: `{}` is not sine, triangle, square, saw or \
                     sample_and_hold",
                    control.name, control.shape
                )
            })?,
            rate: control.rate,
            depth: control.depth,
            offset: control.offset,
            phase: control.phase,
            seed: control.seed,
        },
        "envelope" => ModSource::Envelope {
            attack: control.attack,
            decay: control.decay,
            sustain: control.sustain,
            release: control.release,
            depth: control.depth,
            offset: control.offset,
        },
        "value" => ModSource::Value {
            initial: control.initial,
        },
        other => {
            return Err(format!(
                "[[audio.control]] `{}`: source `{other}` is not lfo, envelope or value",
                control.name
            ));
        }
    })
}

fn control_routes(control: &ackee_project::AudioControlSection) -> Result<Vec<ModRoute>, String> {
    control
        .routes
        .iter()
        .map(|route| {
            Ok(ModRoute {
                target: ModTarget::parse_bus(&route.target).ok_or_else(|| {
                    format!(
                        "[[audio.control]] `{}`: `{}` is not <bus>.volume, <bus>.low_pass or \
                         <bus>.high_pass",
                        control.name, route.target
                    )
                })?,
                from: route.from,
                to: route.to,
            })
        })
        .collect()
}

// ----- Systems --------------------------------------------------------------------------------

/// Moves the control buses a fixed tick on (83e). A fixed-update system.
pub fn tick_modulation(world: &mut World) {
    let dt = world
        .resource::<ackee_core::FixedTime>()
        .map_or(1.0 / 60.0, |time| f64::from(time.step_secs()));
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.tick_modulation(dt);
    }
}

/// Takes the frame's picture of the mix while the debugger is recording (83a).
pub fn record_audio_timeline(world: &mut World) {
    if !world
        .resource::<AudioDebugger>()
        .is_some_and(|debugger| debugger.recording)
    {
        return;
    }
    let Some(view) = world.resource_mut::<Audio>().map(Audio::debug_view) else {
        return;
    };
    if let Some(debugger) = world.resource_mut::<AudioDebugger>() {
        debugger.timeline.record(view);
    }
}

/// Places the middleware's listener where the record's is, and runs its frame (83d).
pub fn update_middleware(world: &mut World) {
    let listener = world.resource::<Audio>().map(Audio::listener);
    let Some(middleware) = world.resource_mut::<AudioMiddleware>() else {
        return;
    };
    if let Some(listener) = listener {
        let up = listener.right.cross(listener.forward);
        middleware.0.set_listener(
            listener.position.to_array(),
            listener.forward.to_array(),
            up.to_array(),
        );
    }
    middleware.0.update();
}

// ----- What the debugger and tools ask --------------------------------------------------------

/// The mix now, or at a past frame the timeline holds.
pub fn debug_view(world: &mut World, frame: Option<u64>) -> Option<AudioDebugView> {
    match frame {
        Some(frame) => world
            .resource::<AudioDebugger>()
            .and_then(|debugger| debugger.timeline.at(frame).cloned()),
        None => world.resource_mut::<Audio>().map(Audio::debug_view),
    }
}

/// Why a sound (a handle's number or part of its file) is not heard, now or at a past frame.
pub fn why_silent(
    world: &mut World,
    sound: &str,
    frame: Option<u64>,
) -> Option<ackee_audio::Diagnosis> {
    debug_view(world, frame).map(|view| ackee_audio::why_silent(&view, sound))
}

/// Starts (or stops) recording the debugger's timeline.
pub fn set_recording(world: &mut World, on: bool) {
    if world.resource::<AudioDebugger>().is_none() {
        world.insert_resource(AudioDebugger::default());
    }
    if let Some(debugger) = world.resource_mut::<AudioDebugger>() {
        debugger.recording = on;
    }
}

// ----- What gameplay will call (ABI needs) ----------------------------------------------------

/// Sets a value control bus (83e); whether it exists.
pub fn control_set(world: &mut World, name: &str, value: f32) -> bool {
    world
        .resource_mut::<Audio>()
        .is_some_and(|audio| audio.control_set(name, value))
}

/// Gates a control bus's envelope on or off (83e); whether it exists.
pub fn control_gate(world: &mut World, name: &str, on: bool) -> bool {
    world
        .resource_mut::<Audio>()
        .is_some_and(|audio| audio.control_gate(name, on))
}

/// A control bus's value now; `None` for one not defined.
pub fn control_value(world: &World, name: &str) -> Option<f32> {
    world
        .resource::<Audio>()
        .and_then(|audio| audio.modulation().get(name).map(|c| c.value()))
}

/// Plays a sound on the music's next beat or bar (83e); the path is relative to the asset
/// root.
pub fn play_quantized(
    world: &mut World,
    bus: Bus,
    path: &str,
    volume: f32,
    quantize: Quantize,
) -> Option<SoundHandle> {
    let root = asset_root(world);
    world
        .resource_mut::<Audio>()
        .map(|audio| audio.play_quantized(bus, root.join(path), volume, quantize))
}

/// Gives a positional sound a shape (83c).
pub fn set_sound_shape(world: &mut World, handle: SoundHandle, shape: SourceShape) {
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_shape(handle, shape);
    }
}

/// Binaural sound for headphones on or off (83c), kept in the player's settings.
pub fn set_hrtf(world: &mut World, on: bool) {
    if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
        let value = if on { 1.0 } else { 0.0 };
        if settings.values.get(HRTF_SETTING) != Some(&value) {
            settings.values.insert(HRTF_SETTING.into(), value);
            settings.dirty = true;
        }
    }
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_hrtf(on);
    }
}

/// Posts a middleware event on an object (0 for none); a playing id, 0 when nothing started.
/// Not in the game report.
pub fn middleware_post(world: &mut World, event: &str, object: u64) -> u32 {
    world
        .resource_mut::<AudioMiddleware>()
        .map_or(0, |m| m.0.post_event(event, object))
}

/// Sets a middleware parameter (FMOD) or RTPC (Wwise), globally for object 0.
pub fn middleware_parameter(world: &mut World, name: &str, value: f32, object: u64) {
    if let Some(m) = world.resource_mut::<AudioMiddleware>() {
        m.0.set_parameter(name, value, object);
    }
}

/// Stops a middleware event.
pub fn middleware_stop(world: &mut World, playing: u32, fade: f32) {
    if let Some(m) = world.resource_mut::<AudioMiddleware>() {
        m.0.stop(playing, fade);
    }
}
