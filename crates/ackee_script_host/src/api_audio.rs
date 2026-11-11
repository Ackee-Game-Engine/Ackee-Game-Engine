//! ABI 1.19 engine functions: reverb on a mixer bus; and ABI 1.22's positional sounds.
//!
//! Both calls post an [`AudioRequest`] into the frame's [`EngineRequests`], which the engine
//! applies at the end of the frame with every other audio change, in the order they were asked
//! for; the engine's side (`ackee_engine::reverb_zones`) is what keeps the scene's reverb zones
//! off a bus gameplay holds. They change state the whole world hears, so they are refused in a
//! parallel tick, as loops are.

use crate::api::HostState;
use ackee_ecs::World;

use ackee_scene::{AudioRequest, EngineRequests};
use ackee_script_api::*;

use crate::api_gameplay::requests;
use crate::from_abi_entity;

/// The bus index the engine's audio uses (`ackee_audio::Bus::index`), or `None` for a number
/// that names no bus. The ABI's `ACKEE_BUS_*` values are those indices, and a project's own
/// buses (ABI 1.27's `audio_bus_find`) follow them.
pub(crate) fn bus(bus: u32) -> Option<u8> {
    match bus {
        ACKEE_BUS_MASTER | ACKEE_BUS_AMBIENCE | ACKEE_BUS_SFX | ACKEE_BUS_MUSIC => Some(bus as u8),
        index => {
            let index = u8::try_from(index).ok()?;
            (ackee_audio::Bus::from_index(index).index() == index).then_some(index)
        }
    }
}

/// A filter from the ABI's two cutoffs.
fn filter(low_pass: f32, high_pass: f32) -> Option<ackee_scene::FilterRequest> {
    if !(low_pass.is_finite() && high_pass.is_finite()) {
        return None;
    }
    let off = ackee_audio::FilterSettings::OFF;
    Some(ackee_scene::FilterRequest {
        low_pass,
        high_pass,
        eq: off.eq.map(|band| [band.freq, band.gain_db, band.q]),
    })
}

fn seconds(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

pub(crate) fn audio_bus_find(name: &str) -> i32 {
    ackee_audio::Bus::parse(name).map_or(-1, |bus| i32::from(bus.index()))
}

pub(crate) fn audio_bus_filter_set(
    state: &mut HostState,
    world: &mut World,
    bus_index: u32,
    low_pass: f32,
    high_pass: f32,
    time: f32,
) -> AckeeStatus {
    let request = bus(bus_index)
        .zip(filter(low_pass, high_pass))
        .map(|(bus, filter)| AudioRequest::BusFilter {
            bus,
            filter,
            seconds: seconds(time),
        });
    post(state, world, request)
}

/// An equaliser band from the ABI's numbers (ABI 1.49): its index and `[freq, gain_db, q]`,
/// clamped as the mixer clamps them; `None` for a band there isn't or a value that is not
/// finite.
fn eq_band(band: u32, freq_hz: f32, gain_db: f32, q: f32) -> Option<(u8, [f32; 3])> {
    if band > ACKEE_EQ_HIGH_SHELF || ![freq_hz, gain_db, q].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some((
        band as u8,
        [
            freq_hz.clamp(20.0, 20_000.0),
            gain_db.clamp(-24.0, 24.0),
            q.clamp(0.1, 10.0),
        ],
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn audio_bus_eq_set(
    state: &mut HostState,
    world: &mut World,
    bus_index: u32,
    band: u32,
    freq_hz: f32,
    gain_db: f32,
    q: f32,
    time: f32,
) -> AckeeStatus {
    let request =
        bus(bus_index)
            .zip(eq_band(band, freq_hz, gain_db, q))
            .map(|(bus, (band, eq))| AudioRequest::BusEq {
                bus,
                band,
                eq,
                seconds: seconds(time),
            });
    post(state, world, request)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sound_eq_set(
    state: &mut HostState,
    world: &mut World,
    sound: u32,
    band: u32,
    freq_hz: f32,
    gain_db: f32,
    q: f32,
    time: f32,
) -> AckeeStatus {
    let request = eq_band(band, freq_hz, gain_db, q)
        .filter(|_| sound != 0)
        .map(|(band, eq)| AudioRequest::VoiceEq {
            handle: sound,
            band,
            eq,
            seconds: seconds(time),
        });
    post(state, world, request)
}

pub(crate) fn audio_snapshot_blend(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    weight: f32,
    time: f32,
) -> AckeeStatus {
    if !weight.is_finite() {
        return ACKEE_ERROR;
    }
    let known = world
        .resource::<ackee_audio::Audio>()
        .is_some_and(|audio| audio.snapshot_names().any(|n| n == name));
    if !known {
        return ACKEE_ERROR;
    }
    post(
        state,
        world,
        Some(AudioRequest::Snapshot {
            name: name.to_owned(),
            weight: weight.clamp(0.0, 1.0),
            seconds: seconds(time),
        }),
    )
}

pub(crate) fn sound_filter_set(
    state: &mut HostState,
    world: &mut World,
    handle: u32,
    low_pass: f32,
    high_pass: f32,
    time: f32,
) -> AckeeStatus {
    let request = filter(low_pass, high_pass).map(|filter| AudioRequest::VoiceFilter {
        handle,
        filter,
        seconds: seconds(time),
    });
    post(state, world, request)
}

/// Posts a container's voice under a handle from the audio's counter.
fn container(
    _: &mut HostState,
    world: &mut World,
    path: &str,
    position: Option<[f32; 3]>,
    volume: f32,
) -> u32 {
    if !volume.is_finite() || position.is_some_and(|p| !p.iter().all(|v| v.is_finite())) {
        return 0;
    }
    let Some(audio) = world.resource_mut::<ackee_audio::Audio>() else {
        return 0;
    };
    let handle = audio.next_handle().0;
    requests(world).audio.push(AudioRequest::Container {
        handle,
        path: path.to_owned(),
        position,
        volume: volume.max(0.0),
    });
    handle
}

pub(crate) fn sound_container_play(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    volume: f32,
) -> u32 {
    container(state, world, path, None, volume)
}

pub(crate) fn sound_container_play_at(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    position: AckeeVec3,
    volume: f32,
) -> u32 {
    container(
        state,
        world,
        path,
        Some([position.x, position.y, position.z]),
        volume,
    )
}

pub(crate) fn quantize(value: u32) -> Option<u8> {
    match value {
        ACKEE_QUANTIZE_NOW | ACKEE_QUANTIZE_BEAT | ACKEE_QUANTIZE_BAR => Some(value as u8),
        _ => None,
    }
}

pub(crate) fn music_play(
    state: &mut HostState,
    world: &mut World,
    path: Option<&str>,
    at: u32,
    fade: f32,
) -> AckeeStatus {
    let request = path
        .zip(quantize(at))
        .map(|(path, quantize)| AudioRequest::MusicPlay {
            path: path.to_owned(),
            quantize,
            fade: seconds(fade),
        });
    post(state, world, request)
}

pub(crate) fn music_stinger(
    state: &mut HostState,
    world: &mut World,
    path: Option<&str>,
    at: u32,
    volume: f32,
) -> AckeeStatus {
    let request = path
        .zip(quantize(at))
        .filter(|_| volume.is_finite())
        .map(|(path, quantize)| AudioRequest::MusicStinger {
            path: path.to_owned(),
            quantize,
            volume: volume.max(0.0),
        });
    post(state, world, request)
}

pub(crate) fn music_intensity_set(state: &mut HostState, world: &mut World, value: f32, time: f32) {
    if value.is_finite() {
        post(
            state,
            world,
            Some(AudioRequest::MusicIntensity {
                value: value.clamp(0.0, 1.0),
                seconds: seconds(time),
            }),
        );
    }
}

pub(crate) fn music_stop(state: &mut HostState, world: &mut World, at: u32, fade: f32) {
    if let Some(quantize) = quantize(at) {
        post(
            state,
            world,
            Some(AudioRequest::MusicStop {
                quantize,
                fade: seconds(fade),
            }),
        );
    }
}

fn post(_: &mut HostState, world: &mut World, request: Option<AudioRequest>) -> AckeeStatus {
    let Some(request) = request else {
        return ACKEE_ERROR;
    };
    let requests: &mut EngineRequests = requests(world);
    requests.audio.push(request);
    ACKEE_OK
}

pub(crate) fn audio_bus_volume_set(
    state: &mut HostState,
    world: &mut World,
    bus_index: u32,
    volume: f32,
) -> AckeeStatus {
    let Some(index) = bus(bus_index) else {
        return ACKEE_ERROR;
    };
    let volume = if volume.is_finite() {
        volume.max(0.0)
    } else {
        1.0
    };
    // Kept in the player's settings, as the engine's own `audio::set_bus_volume` keeps it.
    if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
        let key = ackee_audio::bus_volume_setting(ackee_audio::Bus::from_index(index));
        if settings.values.get(&key) != Some(&f64::from(volume)) {
            settings.values.insert(key, f64::from(volume));
            settings.dirty = true;
        }
    }
    post(
        state,
        world,
        Some(AudioRequest::BusVolume { bus: index, volume }),
    )
}

pub(crate) fn audio_bus_volume_get(_: &mut HostState, world: &mut World, bus_index: u32) -> f32 {
    let Some(index) = bus(bus_index) else {
        return 1.0;
    };
    let key = ackee_audio::bus_volume_setting(ackee_audio::Bus::from_index(index));
    world
        .resource::<ackee_scene::PlayerSettings>()
        .and_then(|settings| settings.values.get(&key).copied())
        .map_or(1.0, |volume| volume as f32)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn sound_set_reverb(
    state: &mut HostState,
    world: &mut World,
    bus_index: u32,
    mix: f32,
    feedback: f32,
    damping: f32,
    pre_delay: f32,
    seconds: f32,
) -> AckeeStatus {
    post(
        state,
        world,
        bus(bus_index).map(|bus| AudioRequest::BusReverb {
            bus,
            mix,
            feedback,
            damping,
            pre_delay,
            seconds,
        }),
    )
}

pub(crate) fn sound_clear_reverb(
    state: &mut HostState,
    world: &mut World,
    bus_index: u32,
    seconds: f32,
) -> AckeeStatus {
    post(
        state,
        world,
        bus(bus_index).map(|bus| AudioRequest::ClearBusReverb { bus, seconds }),
    )
}

/// The spatial settings a module passed, or the defaults for null: 1 m to 50 m, inverse, the
/// effects bus, a one-shot.
fn spatial_or_default(spatial: Option<&AckeeSoundSpatial>) -> AckeeSoundSpatial {
    spatial.copied().unwrap_or(AckeeSoundSpatial {
        min_distance: 1.0,
        max_distance: 50.0,
        rolloff: ACKEE_ROLLOFF_INVERSE,
        bus: ACKEE_BUS_SFX,
        flags: 0,
    })
}

/// The rolloff a module asked for, as `ackee_audio::Rolloff::index` numbers it: from ABI 1.51
/// the logarithmic law and the project's curves too; a module built before hears what 1.50 gave
/// it (linear, or else the inverse law).
fn rolloff(caller_minor: u32, rolloff: u32) -> u8 {
    if caller_minor < ACKEE_MIX_DESK_MINOR {
        return u8::from(rolloff == ACKEE_ROLLOFF_LINEAR);
    }
    match rolloff {
        ACKEE_ROLLOFF_LINEAR | ACKEE_ROLLOFF_LOGARITHMIC => rolloff as u8,
        curve
            if curve >= ACKEE_ROLLOFF_CURVE_BASE
                && curve - ACKEE_ROLLOFF_CURVE_BASE
                    < ackee_audio::attenuation::MAX_CURVES as u32 =>
        {
            curve as u8
        }
        _ => 0,
    }
}

pub(crate) fn sound_play_at(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    position: AckeeVec3,
    volume: f32,
    spatial: Option<AckeeSoundSpatial>,
) -> u32 {
    let spatial = spatial_or_default(spatial.as_ref());
    let position = [position.x, position.y, position.z];
    let Some(bus) = bus(spatial.bus) else {
        return 0;
    };
    if !position.iter().all(|v| v.is_finite()) || !volume.is_finite() {
        return 0;
    }
    // The handle comes from the audio's own counter, as a loop's does, so that ids stay one
    // run of numbers.
    let Some(audio) = world.resource_mut::<ackee_audio::Audio>() else {
        return 0;
    };
    let handle = audio.next_handle().0;
    requests(world).audio.push(AudioRequest::PlayAt {
        handle,
        bus,
        path: path.to_owned(),
        position,
        volume,
        min_distance: spatial.min_distance,
        max_distance: spatial.max_distance,
        rolloff: rolloff(state.caller_minor, spatial.rolloff),
        looping: spatial.flags & ACKEE_SOUND_LOOP != 0,
    });
    handle
}

pub(crate) fn sound_attach(
    _: &mut HostState,
    world: &mut World,
    handle: u32,
    entity: AckeeEntity,
) -> AckeeStatus {
    if handle == 0 {
        return ACKEE_ERROR;
    }
    let entity = from_abi_entity(entity);
    if !world.is_alive(entity) {
        return ACKEE_ERROR;
    }
    requests(world)
        .audio
        .push(AudioRequest::Attach { handle, entity });
    ACKEE_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{c_char, c_void};

    #[test]
    fn the_abi_s_buses_are_the_audio_s_indices_and_nothing_else_is_a_bus() {
        assert_eq!(bus(ACKEE_BUS_MASTER), Some(0));
        assert_eq!(bus(ACKEE_BUS_AMBIENCE), Some(1));
        assert_eq!(bus(ACKEE_BUS_SFX), Some(2));
        assert_eq!(bus(ACKEE_BUS_MUSIC), Some(3));
        assert_eq!(bus(4), None);
        assert_eq!(bus(u32::MAX), None);
    }

    #[test]
    fn a_module_built_before_1_51_hears_the_rolloffs_it_knew() {
        for minor in [50, ACKEE_API_VERSION_MINOR] {
            assert_eq!(rolloff(minor, ACKEE_ROLLOFF_INVERSE), 0);
            assert_eq!(rolloff(minor, ACKEE_ROLLOFF_LINEAR), 1);
            assert_eq!(rolloff(minor, 7), 0);
        }
        assert_eq!(rolloff(50, ACKEE_ROLLOFF_LOGARITHMIC), 0);
        assert_eq!(rolloff(50, ACKEE_ROLLOFF_CURVE_BASE + 3), 0);
        assert_eq!(rolloff(51, ACKEE_ROLLOFF_LOGARITHMIC), 2);
        assert_eq!(rolloff(51, ACKEE_ROLLOFF_CURVE_BASE + 3), 19);
        assert_eq!(rolloff(51, ACKEE_ROLLOFF_CURVE_BASE + 239), 255);
        assert_eq!(rolloff(51, ACKEE_ROLLOFF_CURVE_BASE + 240), 0);
    }

    #[test]
    fn a_bus_that_is_not_one_is_refused_before_the_host_is_touched() {
        // SAFETY: a refused bus never reads the host pointer.
        let status = unsafe {
            (crate::api::HOST_API.sound_set_reverb)(
                std::ptr::null_mut(),
                7,
                0.3,
                0.5,
                0.5,
                0.0,
                0.0,
            )
        };
        assert_eq!(status, ACKEE_ERROR);
        // SAFETY: as above.
        let status =
            unsafe { (crate::api::HOST_API.sound_clear_reverb)(std::ptr::null_mut(), 7, 0.0) };
        assert_eq!(status, ACKEE_ERROR);
    }

    /// ABI 1.27's calls change what the whole world hears, so a parallel tick refuses them as
    /// it refuses 31a's loops: each returns its default, posts nothing, and the type is named
    /// as having reached outside the parallel subset. Finding a bus by name reads a table that
    /// never changes during a tick, so it answers there too.
    #[test]
    fn the_1_27_calls_are_refused_in_a_parallel_tick() {
        let mut world = ackee_ecs::World::new();
        let mut audio = ackee_audio::Audio::silent();
        audio
            .configure(&ackee_audio::MixConfig {
                snapshots: [("pause".to_owned(), ackee_audio::Snapshot::default())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            })
            .unwrap();
        world.insert_resource(audio);
        let script_host = crate::ScriptHost::new();
        // SAFETY: the world outlives the state, and nothing else runs callbacks on it.
        let mut state =
            unsafe { crate::api::HostState::for_chunk(&script_host, &mut world, "probe.Parallel") };
        let host = (&mut state as *mut crate::api::HostState).cast::<c_void>();
        let api = &crate::api::HOST_API;
        let text = |s: &'static str| (s.as_ptr().cast::<c_char>(), s.len());
        let (container, container_len) = text("sounds/steps.sound.ron");
        let (track, track_len) = text("music/explore.music.ron");
        let (sting, sting_len) = text("music/hit.wav");
        let (pause, pause_len) = text("pause");
        let (sfx, sfx_len) = text("sfx");
        let at = AckeeVec3 {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        };
        // SAFETY: a live host pointer and valid strings and values, as a module passes them.
        unsafe {
            assert_eq!(
                (api.audio_bus_filter_set)(host, ACKEE_BUS_MUSIC, 800.0, 0.0, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (api.audio_snapshot_blend)(host, pause, pause_len, 1.0, 0.5),
                ACKEE_ERROR
            );
            assert_eq!(
                (api.sound_filter_set)(host, 1, 900.0, 0.0, 0.25),
                ACKEE_ERROR
            );
            assert_eq!(
                (api.sound_container_play)(host, container, container_len, 1.0),
                0
            );
            assert_eq!(
                (api.sound_container_play_at)(host, container, container_len, &at, 1.0),
                0
            );
            assert_eq!(
                (api.music_play)(host, track, track_len, ACKEE_QUANTIZE_BAR, 1.0),
                ACKEE_ERROR
            );
            assert_eq!(
                (api.music_stinger)(host, sting, sting_len, ACKEE_QUANTIZE_BEAT, 0.8),
                ACKEE_ERROR
            );
            (api.music_intensity_set)(host, 0.5, 1.0);
            (api.music_stop)(host, ACKEE_QUANTIZE_NOW, 0.5);
            assert_eq!(
                (api.audio_bus_find)(host, sfx, sfx_len),
                i32::from(ackee_audio::Bus::Sfx.index())
            );
        }
        assert_eq!(state.refused, ["probe.Parallel"]);
        drop(state);
        assert!(
            world
                .resource::<EngineRequests>()
                .is_none_or(|requests| requests.audio.is_empty()),
            "nothing was posted"
        );
        let audio = world.resource::<ackee_audio::Audio>().unwrap();
        assert!(audio.events().is_empty(), "and nothing reached the audio");
    }
}
