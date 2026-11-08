//! Audio from gameplay: loops and buses through the request queue, sounds delayed by a
//! distance, and the ambience beds the weather drives.
//!
//! # Why everything goes through the request queue
//!
//! [`ackee_audio::Audio`] can be reached straight from a `&mut World`, and one-shots always
//! could be. Loops do not take that road. A loop is a piece of state that outlives the frame
//! that started it, and a run has to be able to say, afterwards, exactly which loops it
//! started and what it did to them — that is what the game report's sound lines are and what
//! parity compares. So every change is posted as an [`AudioRequest`] into
//! [`EngineRequests::audio`] and applied in one place, [`apply_requests`], in the order it was
//! asked for, whether it came from a script, from the ambience controller or from the editor.
//!
//! # Handles
//!
//! The one thing that cannot wait for the end of the frame is the id: gameplay that starts a
//! loop wants to fade it in the next line it writes. So the handle is allocated when the
//! request is made, from the counter inside [`ackee_audio::Audio`] — the one place that hands
//! out ids, so that ids stay a single run of numbers whether the loop was started through the
//! queue or directly — and travels in the request.
//!
//! # Reverb
//!
//! [`set_bus_reverb`] and [`clear_bus_reverb`] go through the queue too, and reach the scene's
//! reverb zones ([`crate::reverb_zones`]) as well as the audio: a bus gameplay has set is one the
//! zones leave alone until it is handed back.
//!
//! # Positional sounds
//!
//! A sound played at a point (ABI 1.22's `sound_play_at`) goes through the queue like a loop,
//! and [`update_spatial_audio`], after the transforms every frame, puts the listener on the
//! active camera and moves every sound attached to an entity ([`SoundAttachments`]) to where
//! the entity is. A sound whose entity is gone stays where it last was.

use std::collections::BTreeMap;
use std::path::Path;

/// The audio crate itself: [`Audio`], [`Bus`], [`SoundHandle`], `write_wav`. Re-exported here
/// so that this module is the whole of the engine's audio from the outside.
pub use ackee_audio::*;

use ackee_core::FixedTime;
use ackee_core::math::Vec3;
use ackee_ecs::{Entity, World};
use ackee_scene::{AudioRequest, EngineRequests, GlobalTransform, Name, Transform};

/// The speed of sound in dry air at 20 °C, in metres a second: what a strike's distance is
/// turned into a delay with.
pub const SPEED_OF_SOUND: f32 = 343.0;

/// The fixed step assumed when a world has no [`FixedTime`] yet, so that a delay asked for
/// before the first frame still lands on a sensible tick.
const FALLBACK_STEP: f32 = 1.0 / 60.0;

// ----- Asking for sounds ------------------------------------------------------------------

/// Posts a request for the engine to apply at the end of the frame.
fn request(world: &mut World, request: AudioRequest) {
    if let Some(requests) = world.resource_mut::<EngineRequests>() {
        requests.audio.push(request);
    }
}

/// The next loop id, from the counter [`ackee_audio::Audio`] keeps.
///
/// A world with no audio resource at all (a tool that spawned a scene without the game plugin)
/// gets handle 0, which no loop will ever answer to; the requests it names are dropped where
/// they are applied.
fn allocate(world: &mut World) -> SoundHandle {
    world
        .resource_mut::<Audio>()
        .map_or(SoundHandle(0), Audio::next_handle)
}

/// Starts a looping sound on [`Bus::Sfx`] and returns the handle to change it with.
///
/// `path` is relative to the asset directory, as one-shots' paths are.
pub fn play_loop(world: &mut World, path: &str, volume: f32) -> SoundHandle {
    play_loop_on(world, Bus::Sfx, path, volume)
}

/// [`play_loop`] on a chosen bus.
pub fn play_loop_on(world: &mut World, bus: Bus, path: &str, volume: f32) -> SoundHandle {
    let handle = allocate(world);
    request(
        world,
        AudioRequest::Loop {
            handle: handle.0,
            bus: bus.index(),
            path: path.to_owned(),
            volume,
        },
    );
    handle
}

/// Fires a one-shot on a chosen bus. A one-shot on the default bus is `EngineRequests::sounds`,
/// which is older than this and is what the report prints.
pub fn play_on(world: &mut World, bus: Bus, path: &str, volume: f32) {
    if bus == Bus::Sfx {
        if let Some(requests) = world.resource_mut::<EngineRequests>() {
            requests.sounds.push((path.to_owned(), volume));
        }
        return;
    }
    request(
        world,
        AudioRequest::OneShot {
            bus: bus.index(),
            path: path.to_owned(),
            volume,
        },
    );
}

/// Sets a loop's volume at once.
pub fn set_volume(world: &mut World, handle: SoundHandle, volume: f32) {
    request(
        world,
        AudioRequest::Volume {
            handle: handle.0,
            volume,
        },
    );
}

/// Sets a loop's playback rate: 1.0 is the file's own pitch.
pub fn set_pitch(world: &mut World, handle: SoundHandle, rate: f32) {
    request(
        world,
        AudioRequest::Pitch {
            handle: handle.0,
            rate,
        },
    );
}

/// Sends a loop's volume towards `volume` over `seconds`.
pub fn fade_to(world: &mut World, handle: SoundHandle, volume: f32, seconds: f32) {
    request(
        world,
        AudioRequest::Fade {
            handle: handle.0,
            volume,
            seconds,
        },
    );
}

/// Stops a loop, fading out over `seconds` first (0 to stop at once).
pub fn stop(world: &mut World, handle: SoundHandle, seconds: f32) {
    request(
        world,
        AudioRequest::Stop {
            handle: handle.0,
            seconds,
        },
    );
}

pub use ackee_audio::bus_volume_setting;

/// Sets a bus's volume. It multiplies everything playing on that bus. The volume is kept in
/// the player's settings and set again at the next start.
pub fn set_bus_volume(world: &mut World, bus: Bus, volume: f32) {
    let volume = if volume.is_finite() {
        volume.max(0.0)
    } else {
        1.0
    };
    if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
        let key = bus_volume_setting(bus);
        if settings.values.get(&key) != Some(&f64::from(volume)) {
            settings.values.insert(key, f64::from(volume));
            settings.dirty = true;
        }
    }
    request(
        world,
        AudioRequest::BusVolume {
            bus: bus.index(),
            volume,
        },
    );
}

/// A bus's volume: as last set (this frame included), from the player's settings, or 1.
pub fn bus_volume(world: &World, bus: Bus) -> f32 {
    world
        .resource::<ackee_scene::PlayerSettings>()
        .and_then(|settings| settings.values.get(&bus_volume_setting(bus)).copied())
        .map_or(1.0, |volume| volume as f32)
}

/// Sets every bus to the volume the player's settings keep for it (at start), the project's
/// own buses included once [`configure_mix`] has named them.
pub fn apply_saved_bus_volumes(world: &mut World) {
    for bus in Bus::all() {
        let saved = world
            .resource::<ackee_scene::PlayerSettings>()
            .and_then(|settings| settings.values.get(&bus_volume_setting(bus)).copied());
        if let (Some(volume), Some(audio)) = (saved, world.resource_mut::<Audio>()) {
            audio.set_bus_volume(bus, volume as f32);
        }
    }
}

/// Sounds whose files are larger than `kilobytes` stream rather than being decoded whole
/// (`[audio] stream_over_kb` in `ackee.toml`; `None` streams only sounds marked by a
/// `<sound>.stream` side-car).
pub fn set_stream_over_kb(world: &mut World, kilobytes: Option<u32>) {
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_stream_over(kilobytes.map(|kb| u64::from(kb) * 1024));
    }
}

/// Sets up the project's mix from its `[audio]` section (Phase 40a): its own buses, which
/// buses duck under which, the master bus's compressor and limiter, and its snapshots. A world
/// with no audio does nothing. An error names what the section gets wrong; nothing of it is
/// used then.
pub fn configure_mix(
    world: &mut World,
    section: &ackee_project::AudioSection,
) -> Result<(), String> {
    let config = mix_config(section);
    let Some(audio) = world.resource_mut::<Audio>() else {
        let fixed: Vec<&str> = Bus::ALL.iter().map(|bus| bus.name()).collect();
        return ackee_audio::mix::validate(&config, &fixed);
    };
    audio.configure(&config)?;
    audio.set_doppler(section.doppler.unwrap_or(1.0));
    crate::sound_occlusion::configure(world, section.occlusion.as_ref());
    crate::impact_sounds::configure(world, &section.impacts);
    crate::mix_desk::configure(world, section)?;
    // The player's volumes for the project's own buses: the fixed ones had theirs at start.
    for def in &config.buses {
        let Some(bus) = Bus::parse(&def.name) else {
            continue;
        };
        let saved = world
            .resource::<ackee_scene::PlayerSettings>()
            .and_then(|settings| settings.values.get(&bus_volume_setting(bus)).copied());
        if let (Some(volume), Some(audio)) = (saved, world.resource_mut::<Audio>()) {
            audio.set_bus_volume(bus, volume as f32);
        }
    }
    Ok(())
}

/// The mix an `[audio]` section describes.
pub fn mix_config(section: &ackee_project::AudioSection) -> MixConfig {
    MixConfig {
        buses: section
            .buses
            .iter()
            .map(|bus| BusDef {
                name: bus.name.clone(),
                parent: bus.parent.clone(),
            })
            .collect(),
        ducks: section
            .ducks
            .iter()
            .map(|duck| DuckDef {
                bus: duck.bus.clone(),
                by: duck.by.clone(),
                settings: DuckSettings {
                    amount_db: duck.amount_db,
                    threshold_db: duck.threshold_db,
                    attack: duck.attack,
                    release: duck.release,
                },
            })
            .collect(),
        snapshots: section
            .snapshots
            .iter()
            .map(|(name, buses)| {
                let buses = buses
                    .iter()
                    .map(|(bus, settings)| {
                        (
                            bus.clone(),
                            SnapshotBus {
                                volume: settings.volume,
                                low_pass: settings.low_pass,
                                high_pass: settings.high_pass,
                                eq: [settings.low_shelf, settings.peak, settings.high_shelf].map(
                                    |band| {
                                        band.map(|band| EqBand {
                                            freq: band.freq,
                                            gain_db: band.gain_db,
                                            q: band.q,
                                        })
                                    },
                                ),
                            },
                        )
                    })
                    .collect();
                (name.clone(), Snapshot { buses })
            })
            .collect(),
        master: MasterDynamics {
            compressor: section.master.compressor.map(|c| CompressorSettings {
                threshold_db: c.threshold_db,
                ratio: c.ratio,
                knee_db: c.knee_db,
                attack: c.attack,
                release: c.release,
                makeup_db: c.makeup_db,
            }),
            limiter_db: section.master.limiter_db,
        },
    }
}

/// A filter as a request carries it.
pub fn filter_request(filter: FilterSettings) -> ackee_scene::FilterRequest {
    ackee_scene::FilterRequest {
        low_pass: filter.low_pass,
        high_pass: filter.high_pass,
        eq: filter.eq.map(|band| [band.freq, band.gain_db, band.q]),
    }
}

/// A filter from a request.
pub fn filter_from_request(filter: ackee_scene::FilterRequest) -> FilterSettings {
    FilterSettings {
        low_pass: filter.low_pass,
        high_pass: filter.high_pass,
        eq: filter
            .eq
            .map(|[freq, gain_db, q]| EqBand { freq, gain_db, q }),
    }
    .clamped()
}

/// Sends a bus's filters towards `filter` over `seconds` (Phase 40a).
pub fn set_bus_filter(world: &mut World, bus: Bus, filter: FilterSettings, seconds: f32) {
    request(
        world,
        AudioRequest::BusFilter {
            bus: bus.index(),
            filter: filter_request(filter),
            seconds,
        },
    );
}

/// Sends a loop's or a positional sound's own filters towards `filter` over `seconds`.
pub fn set_voice_filter(
    world: &mut World,
    handle: SoundHandle,
    filter: FilterSettings,
    seconds: f32,
) {
    request(
        world,
        AudioRequest::VoiceFilter {
            handle: handle.0,
            filter: filter_request(filter),
            seconds,
        },
    );
}

/// Sends one of a bus's EQ bands (0 the low shelf, 1 the peak, 2 the high shelf) towards
/// `band` over `seconds`, leaving the bus's cutoffs and its other bands where they were sent
/// (Phase 40a). False for a band index that is not one.
pub fn set_bus_eq(world: &mut World, bus: Bus, index: usize, band: EqBand, seconds: f32) -> bool {
    if index >= 3 {
        return false;
    }
    request(
        world,
        AudioRequest::BusEq {
            bus: bus.index(),
            band: index as u8,
            eq: [band.freq, band.gain_db, band.q],
            seconds,
        },
    );
    true
}

/// [`set_bus_eq`] for a loop's or a positional sound's own filters.
pub fn set_voice_eq(
    world: &mut World,
    handle: SoundHandle,
    index: usize,
    band: EqBand,
    seconds: f32,
) -> bool {
    if index >= 3 {
        return false;
    }
    request(
        world,
        AudioRequest::VoiceEq {
            handle: handle.0,
            band: index as u8,
            eq: [band.freq, band.gain_db, band.q],
            seconds,
        },
    );
    true
}

/// An EQ band from a request, in its range.
fn eq_from_request([freq, gain_db, q]: [f32; 3]) -> EqBand {
    let mut filter = FilterSettings::OFF;
    filter.eq[1] = EqBand { freq, gain_db, q };
    filter.clamped().eq[1]
}

/// Tells the audio record which frame it is (the frame its container, occlusion and ducking
/// lines name), from the engine's clock. Every system that can write one of those calls it
/// first, so a line names the frame it was written in.
pub(crate) fn stamp_frame(world: &mut World) {
    let frame = world
        .resource::<ackee_core::Time>()
        .map_or(0, ackee_core::Time::frame);
    if let Some(audio) = world.resource_mut::<Audio>() {
        audio.set_frame(frame);
    }
}

/// Sends one of the project's snapshots towards `weight` (0 out, 1 in) over `seconds`. Whether
/// the project has it is known at once, so a name it lacks is refused here rather than later.
pub fn blend_snapshot(world: &mut World, name: &str, weight: f32, seconds: f32) -> bool {
    let known = world
        .resource::<Audio>()
        .is_some_and(|audio| audio.snapshot_names().any(|n| n == name));
    if known {
        request(
            world,
            AudioRequest::Snapshot {
                name: name.to_owned(),
                weight,
                seconds,
            },
        );
    }
    known
}

/// Plays the `*.music.ron` track at `path` (relative to the asset directory) on `quantize` of
/// the track playing, fading that one out over `fade` seconds (Phase 40e).
pub fn music_play(world: &mut World, path: &str, quantize: Quantize, fade: f32) {
    request(
        world,
        AudioRequest::MusicPlay {
            path: path.to_owned(),
            quantize: quantize_index(quantize),
            fade,
        },
    );
}

/// Plays a one-shot on `quantize` of the music, on the music's bus.
pub fn music_stinger(world: &mut World, path: &str, quantize: Quantize, volume: f32) {
    request(
        world,
        AudioRequest::MusicStinger {
            path: path.to_owned(),
            quantize: quantize_index(quantize),
            volume,
        },
    );
}

/// Sends the music's intensity towards `value` (0 to 1) over `seconds`.
pub fn music_intensity(world: &mut World, value: f32, seconds: f32) {
    request(world, AudioRequest::MusicIntensity { value, seconds });
}

/// Fades the music out over `fade` seconds from `quantize` of what is playing.
pub fn music_stop(world: &mut World, quantize: Quantize, fade: f32) {
    request(
        world,
        AudioRequest::MusicStop {
            quantize: quantize_index(quantize),
            fade,
        },
    );
}

/// A quantize's number in a request (and the ABI): 0 now, 1 beat, 2 bar.
pub fn quantize_index(quantize: Quantize) -> u8 {
    match quantize {
        Quantize::Now => 0,
        Quantize::Beat => 1,
        Quantize::Bar => 2,
    }
}

/// Plays a voice of the sound container at `path` (a `*.sound.ron` asset, relative to the
/// asset directory) at `volume` times what the container chooses, and returns its handle,
/// stopped like a loop's (Phase 40d).
pub fn play_container(world: &mut World, path: &str, volume: f32) -> SoundHandle {
    let handle = allocate(world);
    request(
        world,
        AudioRequest::Container {
            handle: handle.0,
            path: path.to_owned(),
            position: None,
            volume,
        },
    );
    handle
}

/// [`play_container`] at a point, heard as the container's `spatial` says (the default
/// [`Spatial`] where it says nothing).
pub fn play_container_at(
    world: &mut World,
    path: &str,
    position: Vec3,
    volume: f32,
) -> SoundHandle {
    let handle = allocate(world);
    request(
        world,
        AudioRequest::Container {
            handle: handle.0,
            path: path.to_owned(),
            position: Some(position.to_array()),
            volume,
        },
    );
    handle
}

/// Takes a bus's reverb from the scene's reverb zones and sends it towards `reverb` over
/// `seconds` (ABI 1.19's `sound_set_reverb`). The zones leave the bus alone until
/// [`clear_bus_reverb`] hands it back. [`ReverbSettings::OFF`] silences the reverb and keeps
/// the bus.
pub fn set_bus_reverb(world: &mut World, bus: Bus, reverb: ReverbSettings, seconds: f32) {
    request(
        world,
        AudioRequest::BusReverb {
            bus: bus.index(),
            mix: reverb.mix,
            feedback: reverb.feedback,
            damping: reverb.damping,
            pre_delay: reverb.pre_delay,
            seconds,
        },
    );
}

/// Hands a bus's reverb back to the scene's reverb zones, easing to what they give it over
/// `seconds`. A bus the zones do not drive (`master`, `music`) eases to no reverb.
pub fn clear_bus_reverb(world: &mut World, bus: Bus, seconds: f32) {
    request(
        world,
        AudioRequest::ClearBusReverb {
            bus: bus.index(),
            seconds,
        },
    );
}

/// Plays a sound at `position`, heard from the active camera, and returns its handle (ABI
/// 1.22's `sound_play_at`). `looping` makes it a loop, stopped with [`stop`].
pub fn play_at(
    world: &mut World,
    bus: Bus,
    path: &str,
    position: Vec3,
    volume: f32,
    spatial: Spatial,
    looping: bool,
) -> SoundHandle {
    let handle = allocate(world);
    request(
        world,
        AudioRequest::PlayAt {
            handle: handle.0,
            bus: bus.index(),
            path: path.to_owned(),
            position: position.to_array(),
            volume,
            min_distance: spatial.min_distance,
            max_distance: spatial.max_distance,
            rolloff: spatial.rolloff.index(),
            looping,
        },
    );
    handle
}

/// Makes a positional sound follow `entity` from the end of this frame.
pub fn attach(world: &mut World, handle: SoundHandle, entity: Entity) {
    request(
        world,
        AudioRequest::Attach {
            handle: handle.0,
            entity,
        },
    );
}

/// The positional sounds that follow an entity, by handle.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SoundAttachments(pub BTreeMap<SoundHandle, Entity>);

/// Where an entity is in the world.
fn world_position(world: &World, entity: Entity) -> Option<Vec3> {
    if let Some(global) = world.get::<GlobalTransform>(entity) {
        return Some(global.0.translation);
    }
    world.get::<Transform>(entity).map(|t| t.translation)
}

/// How a report names an entity a sound follows: its name, or its index where it has none.
fn entity_label(world: &World, entity: Entity) -> String {
    world
        .get::<Name>(entity)
        .map_or_else(|| format!("#{}", entity.index()), |name| name.0.clone())
}

/// Puts the listener on the active camera and moves every attached sound to its entity; runs
/// after the transforms every frame. Attachments whose sound has ended, or whose entity has
/// gone, are dropped (the sound stays where it last was).
pub fn update_spatial_audio(world: &mut World) {
    if world.resource::<Audio>().is_none() {
        return;
    }
    let camera = world
        .query_ref::<(&Transform, Option<&GlobalTransform>, &ackee_render::Camera)>()
        .find(|(.., camera)| camera.active)
        .map(|(transform, global, _)| global.map_or(*transform, |g| g.0));
    let attachments = world
        .resource::<SoundAttachments>()
        .map(|a| a.0.clone())
        .unwrap_or_default();
    let moves: Vec<(SoundHandle, Option<Vec3>)> = attachments
        .iter()
        .map(|(&handle, &entity)| (handle, world_position(world, entity)))
        .collect();
    let dt = world
        .resource::<ackee_core::Time>()
        .map_or(0.0, ackee_core::Time::delta_secs);
    stamp_frame(world);
    let audio = world.resource_mut::<Audio>().expect("checked above");
    audio.poll();
    // Snapshot blends and bus filter eases move with the frame's time (Phase 40a).
    audio.advance(dt);
    // Velocities are how far things moved this frame (Phase 40c): a camera or an entity that
    // jumps gives a large one, which the Doppler shift's clamp keeps to an octave.
    let velocity = |from: Vec3, to: Vec3| {
        if dt > 0.0 {
            (to - from) / dt
        } else {
            Vec3::ZERO
        }
    };
    if let Some(camera) = camera {
        let before = audio.listener();
        audio.set_listener(Listener {
            position: camera.translation,
            right: (camera.rotation * Vec3::X).normalize_or(Vec3::X),
            forward: (camera.rotation * Vec3::NEG_Z).normalize_or(Vec3::NEG_Z),
            velocity: velocity(before.position, camera.translation),
        });
    }
    let mut gone = Vec::new();
    for (handle, position) in moves {
        match (position, audio.spatial_sound(handle).map(|s| s.position)) {
            (Some(position), Some(before)) => {
                audio.set_velocity(handle, velocity(before, position));
                audio.set_position(handle, position);
            }
            _ => gone.push(handle),
        }
    }
    if !gone.is_empty()
        && let Some(attachments) = world.resource_mut::<SoundAttachments>()
    {
        for handle in gone {
            attachments.0.remove(&handle);
        }
    }
}

/// Applies a frame's audio requests, in order. Called by `process_requests` after the
/// one-shots, so that a loop started in the same frame as a one-shot is recorded after it.
pub fn apply_requests(world: &mut World, root: &Path, requests: Vec<AudioRequest>) {
    // A positional sound is a noise agents can hear (Phase 45c), as loud as it carries, whether
    // or not this machine has a device to play it on.
    for request in &requests {
        if let AudioRequest::PlayAt {
            position,
            volume,
            max_distance,
            ..
        } = request
        {
            crate::perception::report_noise(
                world,
                Vec3::from_array(*position),
                max_distance * volume.max(0.0),
                None,
            );
        }
    }
    if requests.is_empty() {
        return;
    }
    if world.resource::<Audio>().is_none() {
        // Middleware has no need of the record.
        for request in requests {
            crate::mix_desk::apply_request(world, root, request);
        }
        return;
    }
    stamp_frame(world);
    for request in requests {
        // The mix desk's own (Phase 83, ABI 1.51), in their place in the order.
        let Some(request) = crate::mix_desk::apply_request(world, root, request) else {
            continue;
        };
        // An attachment needs the entity's place and name as well as the audio.
        let request = match request {
            AudioRequest::Attach { handle, entity } => {
                let handle = SoundHandle(handle);
                let position = world_position(world, entity);
                let label = entity_label(world, entity);
                let Some(audio) = world.resource_mut::<Audio>() else {
                    return;
                };
                let Some(position) = position.filter(|_| audio.spatial_sound(handle).is_some())
                else {
                    continue;
                };
                audio.note_attached(handle, label);
                audio.set_position(handle, position);
                if world.resource::<SoundAttachments>().is_none() {
                    world.insert_resource(SoundAttachments::default());
                }
                world
                    .resource_mut::<SoundAttachments>()
                    .expect("inserted above")
                    .0
                    .insert(handle, entity);
                continue;
            }
            request => request,
        };
        // A container's voice draws from the sound random numbers before it reaches the audio.
        let request = match request {
            AudioRequest::MusicPlay {
                path,
                quantize,
                fade,
            } => {
                crate::music::play(world, root, &path, Quantize::from_index(quantize), fade);
                continue;
            }
            AudioRequest::MusicStop { quantize, fade } => {
                let quantize = Quantize::from_index(quantize);
                crate::synths::note_music(world, None, quantize, fade);
                if let Some(audio) = world.resource_mut::<Audio>() {
                    audio.music_stop(quantize, fade);
                }
                continue;
            }
            AudioRequest::Container {
                handle,
                path,
                position,
                volume,
            } => {
                crate::sound_containers::play(
                    world,
                    root,
                    SoundHandle(handle),
                    &path,
                    position.map(Vec3::from_array),
                    volume,
                );
                continue;
            }
            request => request,
        };
        // The reverb requests reach the zones' state as well as the audio.
        let request = match request {
            AudioRequest::BusReverb {
                bus,
                mix,
                feedback,
                damping,
                pre_delay,
                seconds,
            } => {
                let reverb = ReverbSettings {
                    mix,
                    feedback,
                    damping,
                    pre_delay,
                };
                crate::reverb_zones::override_bus(world, Bus::from_index(bus), reverb, seconds);
                continue;
            }
            AudioRequest::ClearBusReverb { bus, seconds } => {
                crate::reverb_zones::clear_bus(world, Bus::from_index(bus), seconds);
                continue;
            }
            request => request,
        };
        let Some(audio) = world.resource_mut::<Audio>() else {
            return;
        };
        match request {
            AudioRequest::Loop {
                handle,
                bus,
                path,
                volume,
            } => audio.play_loop_with_handle(
                SoundHandle(handle),
                Bus::from_index(bus),
                root.join(path),
                volume,
            ),
            AudioRequest::OneShot { bus, path, volume } => {
                audio.play_on(Bus::from_index(bus), root.join(path), volume);
            }
            AudioRequest::Volume { handle, volume } => {
                audio.set_volume(SoundHandle(handle), volume)
            }
            AudioRequest::Pitch { handle, rate } => audio.set_pitch(SoundHandle(handle), rate),
            AudioRequest::Fade {
                handle,
                volume,
                seconds,
            } => audio.fade_to(SoundHandle(handle), volume, seconds),
            AudioRequest::Stop { handle, seconds } => audio.stop(SoundHandle(handle), seconds),
            AudioRequest::BusVolume { bus, volume } => {
                audio.set_bus_volume(Bus::from_index(bus), volume);
            }
            AudioRequest::PlayAt {
                handle,
                bus,
                path,
                position,
                volume,
                min_distance,
                max_distance,
                rolloff,
                looping,
            } => audio.play_at(
                SoundHandle(handle),
                Bus::from_index(bus),
                root.join(path),
                Vec3::from_array(position),
                volume,
                Spatial {
                    min_distance,
                    max_distance,
                    rolloff: Rolloff::from_index(rolloff),
                },
                looping,
            ),
            AudioRequest::BusFilter {
                bus,
                filter,
                seconds,
            } => audio.set_bus_filter(Bus::from_index(bus), filter_from_request(filter), seconds),
            AudioRequest::VoiceFilter {
                handle,
                filter,
                seconds,
            } => audio.set_voice_filter(SoundHandle(handle), filter_from_request(filter), seconds),
            AudioRequest::BusEq {
                bus,
                band,
                eq,
                seconds,
            } => {
                audio.set_bus_eq(
                    Bus::from_index(bus),
                    usize::from(band),
                    eq_from_request(eq),
                    seconds,
                );
            }
            AudioRequest::VoiceEq {
                handle,
                band,
                eq,
                seconds,
            } => {
                audio.set_voice_eq(
                    SoundHandle(handle),
                    usize::from(band),
                    eq_from_request(eq),
                    seconds,
                );
            }
            AudioRequest::Snapshot {
                name,
                weight,
                seconds,
            } => {
                if let Err(error) = audio.blend_snapshot(&name, weight, seconds) {
                    ackee_core::log::warn!(%error, "snapshot not blended");
                }
            }
            AudioRequest::BusReverb { .. }
            | AudioRequest::ClearBusReverb { .. }
            | AudioRequest::Attach { .. }
            | AudioRequest::Container { .. }
            | AudioRequest::MusicPlay { .. }
            | AudioRequest::ControlSet { .. }
            | AudioRequest::ControlGate { .. }
            | AudioRequest::Quantized { .. }
            | AudioRequest::Shape { .. }
            | AudioRequest::Hrtf(_)
            | AudioRequest::MiddlewarePost { .. }
            | AudioRequest::MiddlewareStop { .. }
            | AudioRequest::MiddlewareParameter { .. } => {}
            AudioRequest::MusicStinger {
                path,
                quantize,
                volume,
            } => audio.music_stinger(root.join(path), Quantize::from_index(quantize), volume),
            AudioRequest::MusicIntensity { value, seconds } => {
                audio.music_intensity(value, seconds)
            }
            AudioRequest::MusicStop { .. } => {}
        }
    }
}

// ----- Sounds that arrive late ------------------------------------------------------------

/// A one-shot waiting for its tick.
#[derive(Debug, Clone, PartialEq)]
struct DelayedSound {
    /// The fixed tick this is due on. Ticks, not seconds, because a replay counts ticks and
    /// two runs of it must play the sound on the same one.
    due: u64,
    path: String,
    volume: f32,
}

/// One-shots waiting to be played, in the order they were asked for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DelayedSounds {
    pending: Vec<DelayedSound>,
}

impl DelayedSounds {
    /// How many sounds are still waiting.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }
}

/// The tick a delay of `seconds` lands on, counted from the tick the world is on now.
///
/// Rounded up: a sound is never early. A delay shorter than a step is one step, so that
/// `play_delayed` always goes through the same path and a report reads the same whatever the
/// caller asked for.
fn due_tick(world: &World, seconds: f32) -> u64 {
    let fixed = world.resource::<FixedTime>();
    let step = fixed.map_or(FALLBACK_STEP, FixedTime::step_secs);
    let now = fixed.map_or(0, FixedTime::tick);
    let steps = (seconds.max(0.0) / step).ceil();
    now + steps as u64
}

/// Plays a one-shot `seconds` from now, on the first fixed tick at or after it.
///
/// A delay of zero or less plays this frame.
pub fn play_delayed(world: &mut World, path: &str, volume: f32, seconds: f32) {
    if seconds <= 0.0 {
        if let Some(requests) = world.resource_mut::<EngineRequests>() {
            requests.sounds.push((path.to_owned(), volume));
        }
        return;
    }
    let due = due_tick(world, seconds);
    let sound = DelayedSound {
        due,
        path: path.to_owned(),
        volume,
    };
    match world.resource_mut::<DelayedSounds>() {
        Some(delayed) => delayed.pending.push(sound),
        None => {
            world.insert_resource(DelayedSounds {
                pending: vec![sound],
            });
        }
    }
}

/// Plays a sound delayed by how long it takes to travel `distance_m`: thunder, an explosion
/// across a valley, a distant shot.
pub fn play_thunder(world: &mut World, path: &str, volume: f32, distance_m: f32) {
    play_delayed(world, path, volume, distance_m / SPEED_OF_SOUND);
}

/// Fixed update: plays the delayed sounds whose tick has come.
pub fn update_delayed_sounds(world: &mut World) {
    let Some(delayed) = world.resource::<DelayedSounds>() else {
        return;
    };
    if delayed.pending.is_empty() {
        return;
    }
    let tick = world.resource::<FixedTime>().map_or(0, FixedTime::tick);
    let mut due = Vec::new();
    if let Some(delayed) = world.resource_mut::<DelayedSounds>() {
        delayed.pending.retain(|sound| {
            let ready = sound.due <= tick;
            if ready {
                due.push((sound.path.clone(), sound.volume));
            }
            !ready
        });
    }
    if let Some(requests) = world.resource_mut::<EngineRequests>() {
        requests.sounds.extend(due);
    }
}

// ----- Ambience -----------------------------------------------------------------------------

/// One of the beds the weather drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AmbienceLayer {
    Wind,
    Rain,
    Snow,
    /// Sleet, hail, dust and ash each have a bed of their own (Phase 53c).
    Sleet,
    Hail,
    Dust,
    Ash,
}

impl AmbienceLayer {
    pub const ALL: [AmbienceLayer; 7] = [
        AmbienceLayer::Wind,
        AmbienceLayer::Rain,
        AmbienceLayer::Snow,
        AmbienceLayer::Sleet,
        AmbienceLayer::Hail,
        AmbienceLayer::Dust,
        AmbienceLayer::Ash,
    ];

    fn index(self) -> usize {
        match self {
            AmbienceLayer::Wind => 0,
            AmbienceLayer::Rain => 1,
            AmbienceLayer::Snow => 2,
            AmbienceLayer::Sleet => 3,
            AmbienceLayer::Hail => 4,
            AmbienceLayer::Dust => 5,
            AmbienceLayer::Ash => 6,
        }
    }
}

/// How loud each bed should be, from 0 (silent) to 1 (full).
///
/// Anyone may write this; the weather writes it from its wind speed and precipitation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AmbienceInputs {
    pub wind: f32,
    pub rain: f32,
    pub snow: f32,
    pub sleet: f32,
    pub hail: f32,
    pub dust: f32,
    pub ash: f32,
}

impl AmbienceInputs {
    /// One layer's level, clamped to 0..1.
    pub fn get(&self, layer: AmbienceLayer) -> f32 {
        match layer {
            AmbienceLayer::Wind => self.wind,
            AmbienceLayer::Rain => self.rain,
            AmbienceLayer::Snow => self.snow,
            AmbienceLayer::Sleet => self.sleet,
            AmbienceLayer::Hail => self.hail,
            AmbienceLayer::Dust => self.dust,
            AmbienceLayer::Ash => self.ash,
        }
        .clamp(0.0, 1.0)
    }
}

/// The file each bed plays, relative to the asset directory. A bed with no file is never
/// started.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AmbienceLoops {
    pub wind: Option<String>,
    pub rain: Option<String>,
    pub snow: Option<String>,
    pub sleet: Option<String>,
    pub hail: Option<String>,
    pub dust: Option<String>,
    pub ash: Option<String>,
}

impl AmbienceLoops {
    pub fn path(&self, layer: AmbienceLayer) -> Option<&str> {
        match layer {
            AmbienceLayer::Wind => self.wind.as_deref(),
            AmbienceLayer::Rain => self.rain.as_deref(),
            AmbienceLayer::Snow => self.snow.as_deref(),
            AmbienceLayer::Sleet => self.sleet.as_deref(),
            AmbienceLayer::Hail => self.hail.as_deref(),
            AmbienceLayer::Dust => self.dust.as_deref(),
            AmbienceLayer::Ash => self.ash.as_deref(),
        }
    }

    /// These loops with the engine's own sleet, hail, dust and ash beds in the slots that have
    /// none (Phase 53c): the synth renders `content/weather/sounds/` ships, under a game's
    /// asset root. A game that has its own keeps them.
    pub fn with_weather_beds(mut self) -> Self {
        use crate::weather_sounds::bed_path;
        self.sleet.get_or_insert_with(|| bed_path("sleet_bed"));
        self.hail.get_or_insert_with(|| bed_path("hail_bed"));
        self.dust.get_or_insert_with(|| bed_path("dust_bed"));
        self.ash.get_or_insert_with(|| bed_path("ash_bed"));
        self
    }
}

/// A bed that is playing, and the volume it was last told to go to.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bed {
    handle: SoundHandle,
    volume: f32,
}

/// The ambience beds and what drives them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Ambience {
    /// How loud each bed should be. Written by the weather (or by gameplay, or by a test).
    pub inputs: AmbienceInputs,
    /// What each bed plays.
    pub loops: AmbienceLoops,
    /// What is playing, by [`AmbienceLayer::index`].
    playing: [Option<Bed>; 7],
}

impl Ambience {
    /// The loop playing a layer, if it is playing.
    pub fn handle(&self, layer: AmbienceLayer) -> Option<SoundHandle> {
        self.playing[layer.index()].map(|bed| bed.handle)
    }
}

/// A bed starts once its level is over this. Above the floor, so that a trace of wind in an
/// otherwise still scene does not start a loop nobody can hear.
pub(crate) const AMBIENCE_START: f32 = 0.05;
/// And stops once it is back under this. Lower than the start, so that a level hovering around
/// the threshold does not start and stop the loop every tick.
pub(crate) const AMBIENCE_STOP: f32 = 0.02;
/// The smallest change worth a fade, for the same reason: a level that drifts by a thousandth
/// a tick should not post a request a tick.
pub(crate) const AMBIENCE_STEP: f32 = 0.05;
/// How long a bed takes to reach a new level, and to fade out when it stops.
pub(crate) const AMBIENCE_FADE: f32 = 1.5;

/// Fixed update, after the delayed sounds: starts, fades and stops the ambience beds as their
/// levels change.
///
/// Every change goes through the request queue, so an ambience that came up in a storm is in
/// the report and replays.
pub fn update_ambience(world: &mut World) {
    if world.resource::<Ambience>().is_none() {
        return;
    }
    world.resource_scope::<Ambience, _>(|world, ambience| {
        for layer in AmbienceLayer::ALL {
            let target = ambience.inputs.get(layer);
            let slot = layer.index();
            match ambience.playing[slot] {
                Some(bed) if target <= AMBIENCE_STOP => {
                    stop(world, bed.handle, AMBIENCE_FADE);
                    ambience.playing[slot] = None;
                }
                Some(bed) if (target - bed.volume).abs() >= AMBIENCE_STEP => {
                    fade_to(world, bed.handle, target, AMBIENCE_FADE);
                    ambience.playing[slot] = Some(Bed {
                        volume: target,
                        ..bed
                    });
                }
                Some(_) => {}
                None if target >= AMBIENCE_START => {
                    let Some(path) = ambience.loops.path(layer).map(str::to_owned) else {
                        continue;
                    };
                    let handle = play_loop_on(world, Bus::Ambience, &path, target);
                    ambience.playing[slot] = Some(Bed {
                        handle,
                        volume: target,
                    });
                }
                None => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world_with_requests() -> World {
        let mut world = World::new();
        world.insert_resource(EngineRequests::default());
        world.insert_resource(Audio::silent());
        world.insert_resource(FixedTime::default());
        world
    }

    /// A camera at the origin looking down -Z, and a walker at `x` that a loop is attached to.
    fn scene_with_walker(world: &mut World, x: f32) -> Entity {
        world.spawn_bundle((
            Transform::default(),
            ackee_render::Camera {
                active: true,
                ..Default::default()
            },
        ));
        world.spawn_bundle((Transform::from_xyz(x, 0.0, -1.0), Name("Walker".to_owned())))
    }

    /// Runs `frames` frames of a walker moving 0.5 m to the right a frame with a loop on it,
    /// and a shot played to the left; returns the report lines and the loop's mix each frame.
    fn walk(frames: usize) -> (Vec<String>, Vec<SpatialMix>) {
        let mut world = world_with_requests();
        let walker = scene_with_walker(&mut world, -6.0);
        let steps = play_at(
            &mut world,
            Bus::Sfx,
            "sounds/steps.ogg",
            Vec3::ZERO,
            1.0,
            Spatial::default(),
            true,
        );
        attach(&mut world, steps, walker);
        play_at(
            &mut world,
            Bus::Sfx,
            "sounds/shot.wav",
            Vec3::new(-3.0, 0.0, 0.0),
            0.8,
            Spatial::default(),
            false,
        );
        let mut mixes = Vec::new();
        for _ in 0..frames {
            let requests = std::mem::take(world.resource_mut::<EngineRequests>().unwrap());
            apply_requests(&mut world, Path::new("assets"), requests.audio);
            update_spatial_audio(&mut world);
            let audio = world.resource::<Audio>().unwrap();
            mixes.push(audio.spatial_mix(steps).unwrap());
            world.get_mut::<Transform>(walker).unwrap().translation.x += 0.5;
        }
        let lines = world
            .resource::<Audio>()
            .unwrap()
            .event_lines(Path::new("assets"));
        (lines, mixes)
    }

    #[test]
    fn an_attached_sound_follows_its_entity() {
        let (lines, mixes) = walk(25);
        // From well to the left, through the middle, to the right: the pan follows the walker.
        assert!(mixes[0].left > mixes[0].right, "{:?}", mixes[0]);
        assert!(mixes[24].right > mixes[24].left, "{:?}", mixes[24]);
        let mut world = world_with_requests();
        let walker = scene_with_walker(&mut world, 2.0);
        let handle = play_at(
            &mut world,
            Bus::Sfx,
            "sounds/steps.ogg",
            Vec3::ZERO,
            1.0,
            Spatial::default(),
            true,
        );
        attach(&mut world, handle, walker);
        let requests = std::mem::take(world.resource_mut::<EngineRequests>().unwrap());
        apply_requests(&mut world, Path::new("assets"), requests.audio);
        let at = |world: &World| {
            world
                .resource::<Audio>()
                .unwrap()
                .spatial_sound(handle)
                .unwrap()
                .position
        };
        assert_eq!(
            at(&world),
            Vec3::new(2.0, 0.0, -1.0),
            "placed on its entity at once"
        );
        world.get_mut::<Transform>(walker).unwrap().translation = Vec3::new(5.0, 1.0, 3.0);
        update_spatial_audio(&mut world);
        assert_eq!(at(&world), Vec3::new(5.0, 1.0, 3.0), "and moved with it");
        // Gone, the entity leaves its sound where it last was.
        world.despawn(walker);
        update_spatial_audio(&mut world);
        assert_eq!(at(&world), Vec3::new(5.0, 1.0, 3.0));
        assert!(world.resource::<SoundAttachments>().unwrap().0.is_empty());
        // The report says where each sound started and what it follows, nothing per frame.
        assert_eq!(
            lines,
            [
                "spatial 1 loop sfx sounds/steps.ogg 1 at 0 0 0 range 1 50 inverse",
                "spatial 1 attach Walker",
                "spatial 2 once sfx sounds/shot.wav 0.8 at -3 0 0 range 1 50 inverse",
            ]
        );
    }

    #[test]
    fn a_replay_s_sound_lines_are_byte_identical() {
        let (first, first_mixes) = walk(40);
        let (second, second_mixes) = walk(40);
        assert_eq!(first, second);
        let bits = |mixes: &[SpatialMix]| -> Vec<[u32; 2]> {
            mixes
                .iter()
                .map(|m| [m.left.to_bits(), m.right.to_bits()])
                .collect()
        };
        assert_eq!(bits(&first_mixes), bits(&second_mixes));
    }

    #[test]
    fn the_listener_is_the_active_camera() {
        let mut world = world_with_requests();
        world.spawn_bundle((
            Transform {
                translation: Vec3::new(1.0, 2.0, 3.0),
                rotation: ackee_core::math::Quat::from_rotation_y(std::f32::consts::PI),
                scale: Vec3::ONE,
            },
            ackee_render::Camera {
                active: true,
                ..Default::default()
            },
        ));
        update_spatial_audio(&mut world);
        let listener = world.resource::<Audio>().unwrap().listener();
        assert_eq!(listener.position, Vec3::new(1.0, 2.0, 3.0));
        // Turned round, its right is the world's left.
        assert!(
            (listener.right - Vec3::NEG_X).length() < 1e-6,
            "{listener:?}"
        );
    }

    #[test]
    fn a_thunder_a_kilometre_away_is_due_three_seconds_later() {
        let mut world = world_with_requests();
        play_thunder(&mut world, "sounds/thunder.wav", 1.0, 1000.0);
        let delayed = world.resource::<DelayedSounds>().unwrap();
        // 1000 / 343 = 2.915 s, which is 174.9 steps of a sixtieth, rounded up.
        assert_eq!(delayed.pending[0].due, 175);
    }

    #[test]
    fn a_delay_of_nothing_plays_this_frame() {
        let mut world = world_with_requests();
        play_delayed(&mut world, "sounds/crack.wav", 1.0, 0.0);
        assert!(world.resource::<DelayedSounds>().is_none());
        let requests = world.resource::<EngineRequests>().unwrap();
        assert_eq!(requests.sounds, [("sounds/crack.wav".to_owned(), 1.0)]);
    }

    #[test]
    fn a_loop_gets_its_handle_before_the_engine_applies_it() {
        let mut world = world_with_requests();
        let first = play_loop(&mut world, "sounds/fire.wav", 1.0);
        let second = play_loop_on(&mut world, Bus::Ambience, "sounds/rain.ogg", 0.5);
        assert_eq!((first, second), (SoundHandle(1), SoundHandle(2)));
        set_volume(&mut world, first, 0.2);
        let requests = std::mem::take(world.resource_mut::<EngineRequests>().unwrap());
        assert_eq!(requests.audio.len(), 3);
        apply_requests(&mut world, Path::new("assets"), requests.audio);
        let audio = world.resource::<Audio>().unwrap();
        assert_eq!(
            audio.event_lines(Path::new("assets")),
            [
                "loop 1 start sfx sounds/fire.wav 1",
                "loop 2 start ambience sounds/rain.ogg 0.5",
                "loop 1 volume 0.2",
            ]
        );
    }

    #[test]
    fn an_ambience_bed_starts_when_its_level_rises_and_stops_when_it_falls() {
        let mut world = world_with_requests();
        world.insert_resource(Ambience {
            loops: AmbienceLoops {
                rain: Some("sounds/rain.ogg".into()),
                ..Default::default()
            },
            ..Default::default()
        });

        // Nothing at rest.
        update_ambience(&mut world);
        assert!(world.resource::<EngineRequests>().unwrap().audio.is_empty());

        // A trace of rain is not worth a loop.
        world.resource_mut::<Ambience>().unwrap().inputs.rain = 0.01;
        update_ambience(&mut world);
        assert!(world.resource::<EngineRequests>().unwrap().audio.is_empty());

        // Real rain starts one.
        world.resource_mut::<Ambience>().unwrap().inputs.rain = 0.4;
        update_ambience(&mut world);
        world
            .resource::<Ambience>()
            .unwrap()
            .handle(AmbienceLayer::Rain)
            .expect("the rain bed is playing");

        // A drift too small to hear does not post anything; a real change fades.
        world.resource_mut::<Ambience>().unwrap().inputs.rain = 0.41;
        update_ambience(&mut world);
        assert_eq!(world.resource::<EngineRequests>().unwrap().audio.len(), 1);
        world.resource_mut::<Ambience>().unwrap().inputs.rain = 0.8;
        update_ambience(&mut world);

        // And it stops when the rain does.
        world.resource_mut::<Ambience>().unwrap().inputs.rain = 0.0;
        update_ambience(&mut world);
        assert!(
            world
                .resource::<Ambience>()
                .unwrap()
                .handle(AmbienceLayer::Rain)
                .is_none()
        );
        let requests = std::mem::take(world.resource_mut::<EngineRequests>().unwrap());
        apply_requests(&mut world, Path::new("assets"), requests.audio);
        assert_eq!(
            world
                .resource::<Audio>()
                .unwrap()
                .event_lines(Path::new("assets")),
            [
                "loop 1 start ambience sounds/rain.ogg 0.4",
                "loop 1 fade 0.8 1.5",
                "loop 1 stop 1.5",
            ]
        );
    }

    #[test]
    fn a_bed_with_no_file_never_starts() {
        let mut world = world_with_requests();
        world.insert_resource(Ambience::default());
        world.resource_mut::<Ambience>().unwrap().inputs.wind = 1.0;
        update_ambience(&mut world);
        assert!(world.resource::<EngineRequests>().unwrap().audio.is_empty());
        assert!(
            world
                .resource::<Ambience>()
                .unwrap()
                .handle(AmbienceLayer::Wind)
                .is_none()
        );
    }
}
