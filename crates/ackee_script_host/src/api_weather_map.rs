//! ABI 1.36 engine functions (Phase 53): the weather at a point, storms, forecasts and the
//! season. Like the ABI 1.15 weather calls they go through the [`crate::WeatherApi`] the
//! engine installs, because the weather map lives in `ackee_engine`; without one each answers
//! as for a scene with no weather.

use std::ffi::{c_char, c_void};

use ackee_script_api::*;

use crate::api_gameplay::text;
use crate::api_weather::with_weather;

pub(crate) unsafe extern "C" fn weather_at(
    host: *mut c_void,
    at: AckeeVec3,
    out: *mut AckeeWeatherSample,
) -> bool {
    if ![at.x, at.y, at.z].iter().all(|v| v.is_finite()) {
        return false;
    }
    let Some(sample) = with_weather(host, None, |api, world| {
        api.weather_at(world, [at.x, at.y, at.z])
    }) else {
        return false;
    };
    if !out.is_null() {
        let v = sample.values;
        // SAFETY: the module passes a writable sample or null.
        unsafe {
            out.write(AckeeWeatherSample {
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
            });
        }
    }
    true
}

pub(crate) unsafe extern "C" fn weather_storm_spawn(
    host: *mut c_void,
    x: f32,
    z: f32,
    cell: *const AckeeStormCell,
) -> u64 {
    if !x.is_finite() || !z.is_finite() {
        return 0;
    }
    let desc = if cell.is_null() {
        ackee_scene::weather_map::StormCellDesc::default()
    } else {
        // SAFETY: the module passes a readable cell or null.
        let c = unsafe { *cell };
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
    };
    with_weather(host, 0, |api, world| api.storm_spawn(world, x, z, desc))
}

pub(crate) unsafe extern "C" fn weather_storms(
    host: *mut c_void,
    out: *mut AckeeStorm,
    capacity: u32,
) -> u32 {
    let storms = with_weather(host, Vec::new(), |api, world| api.storms(world));
    if !out.is_null() {
        for (i, storm) in storms.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module passes room for `capacity` storms.
            unsafe {
                out.add(i).write(AckeeStorm {
                    id: storm.id,
                    x: storm.x,
                    z: storm.z,
                    age: storm.age,
                    strength: storm.strength,
                });
            }
        }
    }
    storms.len() as u32
}

pub(crate) unsafe extern "C" fn weather_forecast_set(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> bool {
    let path = if length == 0 {
        ""
    } else {
        // SAFETY: the module passes a valid string.
        let Some(path) = (unsafe { text(path, length) }) else {
            return false;
        };
        path
    };
    with_weather(host, false, |api, world| api.forecast_set(world, path))
}

pub(crate) unsafe extern "C" fn season_get(host: *mut c_void, out: *mut AckeeSeason) -> bool {
    let Some(season) = with_weather(host, None, |api, world| api.season(world)) else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the module passes a writable season or null.
        unsafe {
            out.write(AckeeSeason {
                season: season.season,
                progress: season.progress,
                warmth: season.warmth,
            });
        }
    }
    true
}
