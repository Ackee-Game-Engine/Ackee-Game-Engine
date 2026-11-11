//! ABI 1.36 engine functions (Phase 53): the weather at a point, storms, forecasts and the
//! season. Like the ABI 1.15 weather calls they go through the [`crate::WeatherApi`] the
//! engine installs, because the weather map lives in `ackee_engine`; without one each answers
//! as for a scene with no weather.

use crate::api::HostState;
use ackee_abi_core::{OptOut, SliceOut};
use ackee_ecs::World;

use ackee_script_api::*;

use crate::api_weather::with_weather;

pub(crate) fn weather_at(
    state: &mut HostState,
    world: &mut World,
    at: AckeeVec3,
    out: OptOut<'_, AckeeWeatherSample>,
) -> bool {
    if ![at.x, at.y, at.z].iter().all(|v| v.is_finite()) {
        return false;
    }
    let Some(sample) = with_weather(state, world, None, |api, world| {
        api.weather_at(world, [at.x, at.y, at.z])
    }) else {
        return false;
    };
    out.set(to_abi_sample(&sample));
    true
}

/// The ABI's struct for a sample of the weather.
fn to_abi_sample(sample: &crate::WeatherSampleValues) -> AckeeWeatherSample {
    let v = sample.values;
    AckeeWeatherSample {
        cloud_cover: v[0],
        cloud_type: v[1],
        precipitation: v[2],
        temperature: v[3],
        humidity: v[4],
        wind_direction: v[5],
        wind_speed: v[6],
        fog_density: v[7],
        lightning_rate: v[8],
        visibility: v[9],
        kind: sample.kind,
    }
}

pub(crate) fn weather_storm_spawn(
    state: &mut HostState,
    world: &mut World,
    x: f32,
    z: f32,
    cell: Option<AckeeStormCell>,
) -> u64 {
    if !x.is_finite() || !z.is_finite() {
        return 0;
    }
    let desc = match cell {
        None => ackee_scene::weather_map::StormCellDesc::default(),
        Some(c) => {
            let values = [
                c.radius,
                c.precipitation,
                c.lightning_rate,
                c.wind,
                c.grow,
                c.hold,
                c.decay,
                c.drift,
                c.chill,
            ];
            if !values.iter().all(|v| v.is_finite()) {
                return 0;
            }
            ackee_scene::weather_map::StormCellDesc {
                radius: c.radius.max(1.0),
                precipitation: c.precipitation.clamp(0.0, 1.0),
                lightning_rate: c.lightning_rate.max(0.0),
                wind: c.wind,
                grow: c.grow.max(0.0),
                hold: c.hold.max(0.0),
                decay: c.decay.max(0.0),
                drift: c.drift,
                chill: c.chill,
            }
        }
    };
    with_weather(state, world, 0, |api, world| {
        api.storm_spawn(world, x, z, desc)
    })
}

pub(crate) fn weather_storms(
    state: &mut HostState,
    world: &mut World,
    out: SliceOut<'_, AckeeStorm>,
) -> u32 {
    let storms = with_weather(state, world, Vec::new(), |api, world| api.storms(world));
    out.fill(storms.iter().map(|storm| AckeeStorm {
        id: storm.id,
        x: storm.x,
        z: storm.z,
        age: storm.age,
        strength: storm.strength,
    }));
    storms.len() as u32
}

pub(crate) fn weather_forecast_set(state: &mut HostState, world: &mut World, path: &str) -> bool {
    with_weather(state, world, false, |api, world| {
        api.forecast_set(world, path)
    })
}

pub(crate) fn season_get(
    state: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeSeason>,
) -> bool {
    let Some(season) = with_weather(state, world, None, |api, world| api.season(world)) else {
        return false;
    };
    out.set(AckeeSeason {
        season: season.season,
        progress: season.progress,
        warmth: season.warmth,
    });
    true
}

// ----- ABI 1.51 (Phases 53f and 54a) ---------------------------------------------------------

/// A surface value at a world point through the weather bridge: 0 for a point that is not
/// finite and without the bridge.
fn surface_at(
    state: &mut HostState,
    world: &mut World,
    at: AckeeVec3,
    read: impl FnOnce(&dyn crate::WeatherApi, &World, [f32; 3]) -> f32,
) -> f32 {
    if ![at.x, at.y, at.z].iter().all(|v| v.is_finite()) {
        return 0.0;
    }
    with_weather(state, world, 0.0, |api, world| {
        read(api, world, [at.x, at.y, at.z])
    })
}

pub(crate) fn weather_deep_snow_resistance(
    state: &mut HostState,
    world: &mut World,
    position: AckeeVec3,
) -> f32 {
    surface_at(state, world, position, |api, world, at| {
        api.deep_snow_resistance(world, at)
    })
}

pub(crate) fn weather_deep_snow_depth(
    state: &mut HostState,
    world: &mut World,
    position: AckeeVec3,
) -> f32 {
    surface_at(state, world, position, |api, world, at| {
        api.deep_snow_depth(world, at)
    })
}

pub(crate) fn weather_mud(state: &mut HostState, world: &mut World, position: AckeeVec3) -> f32 {
    surface_at(state, world, position, |api, world, at| api.mud(world, at))
}

pub(crate) fn weather_for(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    out: OptOut<'_, AckeeWeatherSample>,
) -> bool {
    let entity = crate::from_abi_entity(entity);
    let Some(sample) = with_weather(state, world, None, |api, world| {
        api.weather_for(world, entity)
    }) else {
        return false;
    };
    out.set(to_abi_sample(&sample));
    true
}
