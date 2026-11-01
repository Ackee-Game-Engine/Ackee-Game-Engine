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

use crate::api::HostState;
use ackee_abi_core::Out;

use ackee_ecs::World;
use ackee_script_api::*;

use crate::{ScriptHost, WeatherApi, WeatherField, WeatherValues};

/// Runs `f` with the weather API the engine installed, or answers `default` without one.
pub(crate) fn with_weather<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn WeatherApi, &mut World) -> T,
) -> T {
    match state.script_host().and_then(ScriptHost::weather_api) {
        Some(api) => f(api, world),
        None => default,
    }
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

pub(crate) fn weather_get(
    state: &mut HostState,
    world: &mut World,
    out: Out<'_, AckeeWeather>,
) -> bool {
    let Some(values) = with_weather(state, world, None, |api, world| api.weather(world)) else {
        return false;
    };
    out.write(to_abi(&values));
    true
}

pub(crate) fn weather_set(
    state: &mut HostState,
    world: &mut World,
    targets: AckeeWeather,
    seconds: f32,
) -> bool {
    if !seconds.is_finite() {
        return false;
    }
    let Some(targets) = from_abi(&targets) else {
        return false;
    };
    with_weather(state, world, false, |api, world| {
        api.set_weather(world, &targets, seconds)
    })
}

pub(crate) fn weather_set_preset(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    seconds: f32,
) -> bool {
    with_weather(state, world, false, |api, world| {
        api.set_preset(world, name, seconds)
    })
}

pub(crate) fn time_of_day_get(state: &mut HostState, world: &mut World) -> f32 {
    with_weather(state, world, 0.0, |api, world| {
        api.weather(world).map_or(0.0, |w| w.time_of_day)
    })
}

pub(crate) fn time_of_day_set(state: &mut HostState, world: &mut World, hours: f32) -> bool {
    if !hours.is_finite() {
        return false;
    }
    with_weather(state, world, false, |api, world| {
        api.set_time_of_day(world, hours)
    })
}

pub(crate) fn sun_direction(
    state: &mut HostState,
    world: &mut World,
    out: Out<'_, AckeeVec3>,
) -> bool {
    let Some([x, y, z]) = with_weather(state, world, None, |api, world| api.sun_direction(world))
    else {
        return false;
    };
    out.write(AckeeVec3 { x, y, z });
    true
}

pub(crate) fn weather_event_count(state: &mut HostState, world: &mut World) -> u32 {
    with_weather(state, world, 0, |api, world| {
        u32::try_from(api.weather_events(world).len()).unwrap_or(u32::MAX)
    })
}

pub(crate) fn weather_event(
    state: &mut HostState,
    world: &mut World,
    index: u32,
    out: Out<'_, AckeeWeatherEvent>,
) -> bool {
    let event = with_weather(state, world, None, |api, world| {
        api.weather_events(world).get(index as usize).copied()
    });
    let Some(event) = event else {
        return false;
    };
    let [x, y, z] = event.position;
    out.write(AckeeWeatherEvent {
        kind: event.kind,
        position: AckeeVec3 { x, y, z },
        distance: event.distance,
        tick: event.tick,
    });
    true
}

pub(crate) fn sound_play_loop(
    state: &mut HostState,
    world: &mut World,
    path: &str,
    volume: f32,
) -> u32 {
    with_weather(state, world, 0, |api, world| {
        api.play_loop(world, path, volume)
    })
}

pub(crate) fn sound_set_volume(state: &mut HostState, world: &mut World, handle: u32, volume: f32) {
    with_weather(state, world, (), |api, world| {
        api.set_loop_volume(world, handle, volume)
    })
}

pub(crate) fn sound_stop(state: &mut HostState, world: &mut World, handle: u32, fade_seconds: f32) {
    with_weather(state, world, (), |api, world| {
        api.stop_loop(world, handle, fade_seconds)
    })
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

pub(crate) fn weather_lens_drops_set(state: &mut HostState, world: &mut World, enabled: bool) {
    with_weather(state, world, (), |api, world| {
        api.set_lens_drops(world, enabled)
    })
}

pub(crate) fn weather_lens_drops_get(state: &mut HostState, world: &mut World) -> bool {
    with_weather(state, world, false, |api, world| api.lens_drops(world))
}
