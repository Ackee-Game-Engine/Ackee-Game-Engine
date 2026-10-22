//! ABI 1.15 engine functions: the weather, the clock, the sun, the weather events of the step
//! and looping sounds.
//!
//! Every one of these goes through the [`WeatherApi`] the engine installs on the host, for the
//! reason the character calls go through [`crate::CharacterApi`]: the `Weather` resource, the
//! solar clock and the audio request queue all live in `ackee_engine`, which depends on this
//! crate to run scripts at all. Where no implementation has been installed, each call answers
//! exactly as it does in a scene that has no weather — a game with none is a supported thing
//! to be, and a host that cannot reach the systems must not look different from one.
//!
//! None of these reads the renderer. The weather is simulation, so a `--simulate` run raises
//! the same events and hears the same loops a windowed one does.

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;
use crate::{ScriptHost, WeatherApi, WeatherField, WeatherValues};

/// Runs `f` with the weather API the engine installed, or answers `default` without one.
pub(crate) fn with_weather<T>(
    host: *mut c_void,
    default: T,
    f: impl FnOnce(&dyn WeatherApi, &mut World) -> T,
) -> T {
    with_host(host, None, |state, world| {
        // SAFETY: the host outlives the callbacks it runs (see `HostState::script_host`), and
        // the weather API is only read here.
        let api = unsafe { state.script_host.as_ref() }.and_then(ScriptHost::weather_api)?;
        Some(f(api, world))
    })
    .unwrap_or(default)
}

/// The ABI struct a set of values makes.
fn to_abi(values: &WeatherValues) -> AckeeWeather {
    let [
        cloud_cover,
        precipitation_intensity,
        wetness,
        snow_cover,
        fog_density,
        wind_direction,
        wind_speed,
        wind_gustiness,
        lightning_rate,
        temperature,
    ] = values.fields;
    AckeeWeather {
        time_of_day: values.time_of_day,
        day_length: values.day_length,
        latitude: values.latitude,
        date: values.date,
        cloud_cover,
        precipitation_kind: if values.rain {
            ACKEE_PRECIPITATION_RAIN
        } else {
            ACKEE_PRECIPITATION_SNOW
        },
        precipitation_intensity,
        wetness,
        snow_cover,
        fog_density,
        wind_direction,
        wind_speed,
        wind_gustiness,
        lightning_rate,
        temperature,
        _reserved: [0; 5],
    }
}

/// The values an ABI struct holds, or `None` where any of its numbers is not one.
///
/// All or nothing on purpose: a module that passed a NaN for the wind speed and a sensible
/// cloud cover meant one thing, and setting half of it would leave the weather in a state
/// neither side asked for.
fn from_abi(weather: &AckeeWeather) -> Option<WeatherValues> {
    let values = WeatherValues {
        time_of_day: weather.time_of_day,
        day_length: weather.day_length,
        latitude: weather.latitude,
        date: weather.date,
        rain: weather.precipitation_kind != ACKEE_PRECIPITATION_SNOW,
        fields: [
            weather.cloud_cover,
            weather.precipitation_intensity,
            weather.wetness,
            weather.snow_cover,
            weather.fog_density,
            weather.wind_direction,
            weather.wind_speed,
            weather.wind_gustiness,
            weather.lightning_rate,
            weather.temperature,
        ],
    };
    let finite = [values.time_of_day, values.day_length, values.latitude]
        .iter()
        .chain(values.fields.iter())
        .all(|value| value.is_finite());
    finite.then_some(values)
}

pub(crate) unsafe extern "C" fn weather_get(host: *mut c_void, out: *mut AckeeWeather) -> bool {
    if out.is_null() {
        return false;
    }
    let Some(values) = with_weather(host, None, |api, world| api.weather(world)) else {
        return false;
    };
    // SAFETY: the module guarantees a non-null output is writable.
    unsafe { out.write(to_abi(&values)) };
    true
}

pub(crate) unsafe extern "C" fn weather_set(
    host: *mut c_void,
    targets: *const AckeeWeather,
    seconds: f32,
) -> bool {
    if targets.is_null() || !seconds.is_finite() {
        return false;
    }
    // SAFETY: the module guarantees a non-null input is readable.
    let targets = unsafe { *targets };
    let Some(targets) = from_abi(&targets) else {
        return false;
    };
    with_weather(host, false, |api, world| {
        api.set_weather(world, &targets, seconds)
    })
}

pub(crate) unsafe extern "C" fn weather_set_preset(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    seconds: f32,
) -> bool {
    // SAFETY: the module passes a valid string.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_weather(host, false, |api, world| {
        api.set_preset(world, name, seconds)
    })
}

pub(crate) unsafe extern "C" fn time_of_day_get(host: *mut c_void) -> f32 {
    with_weather(host, 0.0, |api, world| {
        api.weather(world).map_or(0.0, |w| w.time_of_day)
    })
}

pub(crate) unsafe extern "C" fn time_of_day_set(host: *mut c_void, hours: f32) -> bool {
    if !hours.is_finite() {
        return false;
    }
    with_weather(host, false, |api, world| api.set_time_of_day(world, hours))
}

pub(crate) unsafe extern "C" fn sun_direction(host: *mut c_void, out: *mut AckeeVec3) -> bool {
    if out.is_null() {
        return false;
    }
    let Some([x, y, z]) = with_weather(host, None, |api, world| api.sun_direction(world)) else {
        return false;
    };
    // SAFETY: the module guarantees a non-null output is writable.
    unsafe { out.write(AckeeVec3 { x, y, z }) };
    true
}

pub(crate) unsafe extern "C" fn weather_event_count(host: *mut c_void) -> u32 {
    with_weather(host, 0, |api, world| {
        u32::try_from(api.weather_events(world).len()).unwrap_or(u32::MAX)
    })
}

pub(crate) unsafe extern "C" fn weather_event(
    host: *mut c_void,
    index: u32,
    out: *mut AckeeWeatherEvent,
) -> bool {
    if out.is_null() {
        return false;
    }
    let event = with_weather(host, None, |api, world| {
        api.weather_events(world).get(index as usize).copied()
    });
    let Some(event) = event else {
        return false;
    };
    let [x, y, z] = event.position;
    // SAFETY: the module guarantees a non-null output is writable.
    unsafe {
        out.write(AckeeWeatherEvent {
            kind: event.kind,
            position: AckeeVec3 { x, y, z },
            distance: event.distance,
            tick: event.tick,
        })
    };
    true
}

pub(crate) unsafe extern "C" fn sound_play_loop(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
    volume: f32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(path) = (unsafe { text(path, length) }) else {
        return 0;
    };
    with_weather(host, 0, |api, world| api.play_loop(world, path, volume))
}

pub(crate) unsafe extern "C" fn sound_set_volume(host: *mut c_void, handle: u32, volume: f32) {
    with_weather(host, (), |api, world| {
        api.set_loop_volume(world, handle, volume)
    });
}

pub(crate) unsafe extern "C" fn sound_stop(host: *mut c_void, handle: u32, fade_seconds: f32) {
    with_weather(host, (), |api, world| {
        api.stop_loop(world, handle, fade_seconds)
    });
}

/// The enum a graph's weather-field pin is compiled against.
///
/// It is built here rather than looked up in the graph registry because the field list is the
/// ABI's, not a module's: a game that loads no modules at all still has ten weather fields, and
/// a pin that resolved through the registry would be missing in exactly the scene that has
/// nothing but weather in it.
pub(crate) fn weather_field_enum() -> std::sync::Arc<ackee_reflect::EnumDesc> {
    std::sync::Arc::new(ackee_reflect::EnumDesc {
        name: "WeatherField".to_owned(),
        values: WeatherField::ALL
            .iter()
            .enumerate()
            .map(|(index, field)| (field.name().to_owned(), index as i32))
            .collect(),
    })
}

// ----- ABI 1.49 (Phase 53): the drops on the lens ----------------------------------------------

pub(crate) unsafe extern "C" fn weather_lens_drops_set(host: *mut c_void, enabled: bool) {
    with_weather(host, (), |api, world| api.set_lens_drops(world, enabled));
}

pub(crate) unsafe extern "C" fn weather_lens_drops_get(host: *mut c_void) -> bool {
    with_weather(host, false, |api, world| api.lens_drops(world))
}
