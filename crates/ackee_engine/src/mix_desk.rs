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
//!   places the listener, and every entity gameplay posted an event or set a parameter on
//!   ([`MiddlewareObjects`]), once a frame. Nothing middleware does is in the game report.
//! - **Modulation and timing** (83e): `[[audio.control]]` control buses, moved on the fixed
//!   tick by [`tick_modulation`], set and gated by gameplay ([`control_set`],
//!   [`control_gate`]), and sounds on the beat ([`play_quantized`]).
//!
//! What gameplay calls (ABI 1.51's mix desk calls, and the engine's own code through the
//! functions here) goes through the request queue as loops do: each is an `AudioRequest` of its
//! own, applied at the end of the frame in the order it was asked for ([`apply_request`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ackee_audio::attenuation::{AirAbsorption, register_curve};
use ackee_audio::convolution::ImpulseResponse;
use ackee_audio::modulation::{LfoShape, ModRoute, ModSource, ModTarget};
use ackee_audio::{Audio, AudioDebugView, AudioTimeline, Bus, Quantize, SoundHandle, SourceShape};
use ackee_audio_middleware::MiddlewareKind;
/// Middleware's backends and what they were told, for tools and tests.
pub use ackee_audio_middleware::{Call as MiddlewareCall, Middleware, NullMiddleware};
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Entity, World};
use ackee_scene::{
    AudioRequest, EngineRequests, GlobalTransform, MiddlewareIds, SoundShapeRequest, Transform,
};

/// The player's setting for binaural sound (headphones): 1 on, 0 off.
pub const HRTF_SETTING: &str = ackee_audio::HRTF_SETTING;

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
        install_middleware(world, backend);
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

/// Places the middleware's listener where the record's is and every object gameplay named
/// where its entity is (forgetting those whose entity is gone), and runs its frame (83d).
pub fn update_middleware(world: &mut World) {
    if world.resource::<AudioMiddleware>().is_none() {
        return;
    }
    let listener = world.resource::<Audio>().map(Audio::listener);
    let objects = world
        .resource::<MiddlewareObjects>()
        .map(|o| o.objects.clone())
        .unwrap_or_default();
    let placed: Vec<(u64, Option<Placement>)> = objects
        .iter()
        .map(|(&id, &entity)| (id, placement(world, entity)))
        .collect();
    let gone: Vec<u64> = placed
        .iter()
        .filter(|(_, at)| at.is_none())
        .map(|(id, _)| *id)
        .collect();
    if !gone.is_empty()
        && let Some(objects) = world.resource_mut::<MiddlewareObjects>()
    {
        for id in &gone {
            objects.objects.remove(id);
        }
    }
    let Some(middleware) = world.resource_mut::<AudioMiddleware>() else {
        return;
    };
    for (id, at) in placed {
        match at {
            Some(at) => middleware.0.set_object(id, at.position, at.forward, at.up),
            None => middleware.0.remove_object(id),
        }
    }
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

// ----- What gameplay calls (ABI 1.51) ---------------------------------------------------------

/// Posts a request for the end of the frame; whether there was a queue to post it to.
fn request(world: &mut World, request: AudioRequest) -> bool {
    match world.resource_mut::<EngineRequests>() {
        Some(requests) => {
            requests.audio.push(request);
            true
        }
        None => false,
    }
}

/// Sets a value control bus (83e) at the end of the frame; whether `name` is one and the value
/// is finite.
pub fn control_set(world: &mut World, name: &str, value: f32) -> bool {
    let known = world
        .resource::<Audio>()
        .is_some_and(|audio| audio.modulation().is_value(name));
    known
        && value.is_finite()
        && request(
            world,
            AudioRequest::ControlSet {
                name: name.to_owned(),
                value,
            },
        )
}

/// Opens or closes an envelope control bus's gate (83e) at the end of the frame; whether `name`
/// is one.
pub fn control_gate(world: &mut World, name: &str, on: bool) -> bool {
    let known = world
        .resource::<Audio>()
        .is_some_and(|audio| audio.modulation().is_envelope(name));
    known
        && request(
            world,
            AudioRequest::ControlGate {
                name: name.to_owned(),
                on,
            },
        )
}

/// A control bus's value now; `None` for one not defined. A set or a gate asked for this frame
/// shows from the next.
pub fn control_value(world: &World, name: &str) -> Option<f32> {
    world
        .resource::<Audio>()
        .and_then(|audio| audio.modulation().get(name).map(|c| c.value()))
}

/// Plays a sound on the music's next beat or bar (83e), at once with no music; the path is
/// relative to the asset root. The handle is taken now, the sound asked for at the end of the
/// frame.
pub fn play_quantized(
    world: &mut World,
    bus: Bus,
    path: &str,
    volume: f32,
    quantize: Quantize,
) -> Option<SoundHandle> {
    let handle = world.resource_mut::<Audio>().map(Audio::next_handle)?;
    request(
        world,
        AudioRequest::Quantized {
            handle: handle.0,
            bus: bus.index(),
            path: path.to_owned(),
            volume,
            quantize: crate::audio::quantize_index(quantize),
        },
    )
    .then_some(handle)
}

/// A shape as a request carries it.
pub fn shape_request(shape: SourceShape) -> SoundShapeRequest {
    match shape {
        SourceShape::Point => SoundShapeRequest::Point,
        SourceShape::Sphere { radius } => SoundShapeRequest::Sphere { radius },
        SourceShape::Box {
            half_extents,
            rotation,
        } => SoundShapeRequest::Box {
            half_extents: half_extents.to_array(),
            rotation: rotation.to_array(),
        },
        SourceShape::Capsule {
            radius,
            half_height,
            rotation,
        } => SoundShapeRequest::Capsule {
            radius,
            half_height,
            rotation: rotation.to_array(),
        },
        SourceShape::Cone {
            forward,
            inner,
            outer,
            outer_gain,
        } => SoundShapeRequest::Cone {
            forward: forward.to_array(),
            inner,
            outer,
            outer_gain,
        },
    }
}

/// The shape a request carries.
pub fn shape_from_request(shape: SoundShapeRequest) -> SourceShape {
    let rotation = |q: [f32; 4]| Quat::from_array(q).normalize();
    match shape {
        SoundShapeRequest::Point => SourceShape::Point,
        SoundShapeRequest::Sphere { radius } => SourceShape::Sphere { radius },
        SoundShapeRequest::Box {
            half_extents,
            rotation: q,
        } => SourceShape::Box {
            half_extents: Vec3::from_array(half_extents),
            rotation: rotation(q),
        },
        SoundShapeRequest::Capsule {
            radius,
            half_height,
            rotation: q,
        } => SourceShape::Capsule {
            radius,
            half_height,
            rotation: rotation(q),
        },
        SoundShapeRequest::Cone {
            forward,
            inner,
            outer,
            outer_gain,
        } => SourceShape::Cone {
            forward: Vec3::from_array(forward).normalize_or(Vec3::NEG_Z),
            inner,
            outer,
            outer_gain,
        },
    }
}

/// Gives a positional sound a shape (83c) at the end of the frame.
pub fn set_sound_shape(world: &mut World, handle: SoundHandle, shape: SourceShape) {
    request(
        world,
        AudioRequest::Shape {
            handle: handle.0,
            shape: shape_request(shape),
        },
    );
}

/// Binaural sound for headphones on or off (83c): kept in the player's settings at once, heard
/// from the end of the frame.
pub fn set_hrtf(world: &mut World, on: bool) {
    if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
        let value = if on { 1.0 } else { 0.0 };
        if settings.values.get(HRTF_SETTING) != Some(&value) {
            settings.values.insert(HRTF_SETTING.into(), value);
            settings.dirty = true;
        }
    }
    request(world, AudioRequest::Hrtf(on));
}

/// Whether sound is binaural: the player's setting, else what the record has.
pub fn hrtf(world: &World) -> bool {
    world
        .resource::<ackee_scene::PlayerSettings>()
        .and_then(|settings| settings.values.get(HRTF_SETTING).copied())
        .map(|value| value != 0.0)
        .or_else(|| world.resource::<Audio>().map(Audio::hrtf))
        .unwrap_or(false)
}

/// The entities middleware hears gameplay's events from, and the backend's playing ids.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MiddlewareObjects {
    /// Every entity named in a post or a parameter, by its object id (the entity's bits),
    /// placed every frame by [`update_middleware`] until it is gone.
    pub objects: BTreeMap<u64, Entity>,
    /// The backend's playing id for each of the engine's numbers ([`MiddlewareIds`]); the
    /// [`MIDDLEWARE_PLAYING_KEPT`] newest are kept.
    pub playing: BTreeMap<u32, u32>,
}

/// How many posted events the engine remembers the backend's ids of, to stop them by.
pub const MIDDLEWARE_PLAYING_KEPT: usize = 4096;

/// Makes `backend` the world's middleware, with its numbers and objects.
pub fn install_middleware(world: &mut World, backend: Box<dyn Middleware>) {
    world.insert_resource(AudioMiddleware(backend));
    if world.resource::<MiddlewareIds>().is_none() {
        world.insert_resource(MiddlewareIds::default());
    }
    world.insert_resource(MiddlewareObjects::default());
}

/// Posts a middleware event on an entity (`None` for none) at the end of the frame; the
/// engine's number for it, 0 without middleware or for an entity that is not alive. Not in the
/// game report.
pub fn middleware_post(world: &mut World, event: &str, entity: Option<Entity>) -> u32 {
    if entity.is_some_and(|e| !world.is_alive(e)) || world.resource::<EngineRequests>().is_none() {
        return 0;
    }
    let Some(id) = world
        .resource_mut::<MiddlewareIds>()
        .map(MiddlewareIds::take)
    else {
        return 0;
    };
    request(
        world,
        AudioRequest::MiddlewarePost {
            id,
            event: event.to_owned(),
            entity,
        },
    );
    id
}

/// Sets a middleware parameter (FMOD) or RTPC (Wwise), on an entity or globally for `None`, at
/// the end of the frame.
pub fn middleware_parameter(world: &mut World, name: &str, value: f32, entity: Option<Entity>) {
    request(
        world,
        AudioRequest::MiddlewareParameter {
            name: name.to_owned(),
            value,
            entity,
        },
    );
}

/// Stops a posted middleware event, fading over `fade` seconds, at the end of the frame.
pub fn middleware_stop(world: &mut World, id: u32, fade: f32) {
    request(world, AudioRequest::MiddlewareStop { id, fade });
}

/// Where an entity is and which way it faces, for middleware.
struct Placement {
    position: [f32; 3],
    forward: [f32; 3],
    up: [f32; 3],
}

fn placement(world: &World, entity: Entity) -> Option<Placement> {
    if !world.is_alive(entity) {
        return None;
    }
    let transform = match world.get::<GlobalTransform>(entity) {
        Some(global) => global.0,
        None => *world.get::<Transform>(entity)?,
    };
    Some(Placement {
        position: transform.translation.to_array(),
        forward: (transform.rotation * Vec3::NEG_Z).to_array(),
        up: (transform.rotation * Vec3::Y).to_array(),
    })
}

/// The object an entity is to middleware, placed now when it is new so that the backend knows
/// it before the call that names it; 0 for none or an entity that is gone.
fn middleware_object(world: &mut World, entity: Option<Entity>) -> u64 {
    let Some(entity) = entity else {
        return 0;
    };
    let Some(at) = placement(world, entity) else {
        return 0;
    };
    let id = entity.to_bits();
    if world.resource::<MiddlewareObjects>().is_none() {
        world.insert_resource(MiddlewareObjects::default());
    }
    let objects = world
        .resource_mut::<MiddlewareObjects>()
        .expect("inserted above");
    let new = objects.objects.insert(id, entity).is_none();
    if new && let Some(middleware) = world.resource_mut::<AudioMiddleware>() {
        middleware.0.set_object(id, at.position, at.forward, at.up);
    }
    id
}

/// Applies one of the mix desk's requests (called by [`crate::audio::apply_requests`] in the
/// frame's order); any other request is handed back.
pub fn apply_request(
    world: &mut World,
    root: &Path,
    request: AudioRequest,
) -> Option<AudioRequest> {
    match request {
        AudioRequest::ControlSet { name, value } => {
            if let Some(audio) = world.resource_mut::<Audio>() {
                audio.control_set(&name, value);
            }
        }
        AudioRequest::ControlGate { name, on } => {
            if let Some(audio) = world.resource_mut::<Audio>() {
                audio.control_gate(&name, on);
            }
        }
        AudioRequest::Quantized {
            handle,
            bus,
            path,
            volume,
            quantize,
        } => {
            if let Some(audio) = world.resource_mut::<Audio>() {
                audio.play_quantized_with_handle(
                    SoundHandle(handle),
                    Bus::from_index(bus),
                    root.join(path),
                    volume,
                    Quantize::from_index(quantize),
                );
            }
        }
        AudioRequest::Shape { handle, shape } => {
            if let Some(audio) = world.resource_mut::<Audio>() {
                audio.set_shape(SoundHandle(handle), shape_from_request(shape));
            }
        }
        AudioRequest::Hrtf(on) => {
            if let Some(audio) = world.resource_mut::<Audio>() {
                audio.set_hrtf(on);
            }
        }
        AudioRequest::MiddlewarePost { id, event, entity } => {
            let object = middleware_object(world, entity);
            let playing = world
                .resource_mut::<AudioMiddleware>()
                .map(|middleware| middleware.0.post_event(&event, object));
            if let Some(playing) = playing
                && let Some(objects) = world.resource_mut::<MiddlewareObjects>()
            {
                objects.playing.insert(id, playing);
                while objects.playing.len() > MIDDLEWARE_PLAYING_KEPT {
                    objects.playing.pop_first();
                }
            }
        }
        AudioRequest::MiddlewareStop { id, fade } => {
            let playing = world
                .resource_mut::<MiddlewareObjects>()
                .and_then(|objects| objects.playing.remove(&id));
            if let (Some(playing), Some(middleware)) =
                (playing, world.resource_mut::<AudioMiddleware>())
            {
                middleware.0.stop(playing, fade);
            }
        }
        AudioRequest::MiddlewareParameter {
            name,
            value,
            entity,
        } => {
            let object = middleware_object(world, entity);
            if let Some(middleware) = world.resource_mut::<AudioMiddleware>() {
                middleware.0.set_parameter(&name, value, object);
            }
        }
        other => return Some(other),
    }
    None
}
