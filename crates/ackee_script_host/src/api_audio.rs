//! ABI 1.19 engine functions: reverb on a mixer bus.
//!
//! Both calls post an [`AudioRequest`] into the frame's [`EngineRequests`], which the engine
//! applies at the end of the frame with every other audio change, in the order they were asked
//! for; the engine's side (`ackee_engine::reverb_zones`) is what keeps the scene's reverb zones
//! off a bus gameplay holds. They change state the whole world hears, so they are refused in a
//! parallel tick, as loops are.

use std::ffi::c_void;

use ackee_scene::{AudioRequest, EngineRequests};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::requests;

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
