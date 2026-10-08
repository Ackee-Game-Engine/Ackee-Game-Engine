//! ABI 1.19 engine functions: reverb on a mixer bus; and ABI 1.22's positional sounds.
//!
//! Both calls post an [`AudioRequest`] into the frame's [`EngineRequests`], which the engine
//! applies at the end of the frame with every other audio change, in the order they were asked
//! for; the engine's side (`ackee_engine::reverb_zones`) is what keeps the scene's reverb zones
//! off a bus gameplay holds. They change state the whole world hears, so they are refused in a
//! parallel tick, as loops are.

use std::ffi::{c_char, c_void};

use ackee_scene::{AudioRequest, EngineRequests};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::{requests, text};
use crate::from_abi_entity;

/// The bus index the engine's audio uses (`ackee_audio::Bus::index`), or `None` for a number
/// that names no bus. The ABI's `ACKEE_BUS_*` values are those indices.
fn bus(bus: u32) -> Option<u8> {
    match bus {
        ACKEE_BUS_MASTER | ACKEE_BUS_AMBIENCE | ACKEE_BUS_SFX | ACKEE_BUS_MUSIC => Some(bus as u8),
        _ => None,
    }
}

fn post(host: *mut c_void, request: Option<AudioRequest>) -> AckeeStatus {
    let Some(request) = request else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        let requests: &mut EngineRequests = requests(world);
        requests.audio.push(request);
        ACKEE_OK
    })
}

pub(crate) unsafe extern "C" fn audio_bus_volume_set(
    host: *mut c_void,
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
    with_host(host, (), |_, world| {
        if let Some(settings) = world.resource_mut::<ackee_scene::PlayerSettings>() {
            let key = ackee_audio::bus_volume_setting(ackee_audio::Bus::from_index(index));
            if settings.values.get(&key) != Some(&f64::from(volume)) {
                settings.values.insert(key, f64::from(volume));
                settings.dirty = true;
            }
        }
    });
    post(host, Some(AudioRequest::BusVolume { bus: index, volume }))
}

pub(crate) unsafe extern "C" fn audio_bus_volume_get(host: *mut c_void, bus_index: u32) -> f32 {
    let Some(index) = bus(bus_index) else {
        return 1.0;
    };
    with_host(host, 1.0, |_, world| {
        let key = ackee_audio::bus_volume_setting(ackee_audio::Bus::from_index(index));
        world
            .resource::<ackee_scene::PlayerSettings>()
            .and_then(|settings| settings.values.get(&key).copied())
            .map_or(1.0, |volume| volume as f32)
    })
}

pub(crate) unsafe extern "C" fn sound_set_reverb(
    host: *mut c_void,
    bus_index: u32,
    mix: f32,
    feedback: f32,
    damping: f32,
    pre_delay: f32,
    seconds: f32,
) -> AckeeStatus {
    post(
        host,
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

pub(crate) unsafe extern "C" fn sound_clear_reverb(
    host: *mut c_void,
    bus_index: u32,
    seconds: f32,
) -> AckeeStatus {
    post(
        host,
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

pub(crate) unsafe extern "C" fn sound_play_at(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
    position: *const AckeeVec3,
    volume: f32,
    spatial: *const AckeeSoundSpatial,
) -> u32 {
    // SAFETY: the module passes a valid string, and null or readable values.
    let (Some(path), Some(position)) =
        (unsafe { text(path, length) }, unsafe { position.as_ref() })
    else {
        return 0;
    };
    // SAFETY: as above.
    let spatial = spatial_or_default(unsafe { spatial.as_ref() });
    let position = [position.x, position.y, position.z];
    let Some(bus) = bus(spatial.bus) else {
        return 0;
    };
    if !position.iter().all(|v| v.is_finite()) || !volume.is_finite() {
        return 0;
    }
    with_host(host, 0, |_, world| {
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
            rolloff: u8::from(spatial.rolloff == ACKEE_ROLLOFF_LINEAR),
            looping: spatial.flags & ACKEE_SOUND_LOOP != 0,
        });
        handle
    })
}

pub(crate) unsafe extern "C" fn sound_attach(
    host: *mut c_void,
    handle: u32,
    entity: AckeeEntity,
) -> AckeeStatus {
    if handle == 0 {
        return ACKEE_ERROR;
    }
    let entity = from_abi_entity(entity);
    with_host(host, ACKEE_ERROR, |_, world| {
        if !world.is_alive(entity) {
            return ACKEE_ERROR;
        }
        requests(world)
            .audio
            .push(AudioRequest::Attach { handle, entity });
        ACKEE_OK
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn a_bus_that_is_not_one_is_refused_before_the_host_is_touched() {
        // SAFETY: a refused bus never reads the host pointer.
        let status = unsafe { sound_set_reverb(std::ptr::null_mut(), 7, 0.3, 0.5, 0.5, 0.0, 0.0) };
        assert_eq!(status, ACKEE_ERROR);
        // SAFETY: as above.
        let status = unsafe { sound_clear_reverb(std::ptr::null_mut(), 7, 0.0) };
        assert_eq!(status, ACKEE_ERROR);
    }
}
