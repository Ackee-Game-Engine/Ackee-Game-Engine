//! The weather map in the editor (Phase 53h): the field drawn over the viewport, and the
//! forecast laid out as a timeline that scrubs.
//!
//! [`Editor::weather_overlay`] samples the scene's weather over a square of ground -- what
//! falls, how hard, how cold, how cloudy -- with the volumes that make it, the storm cells over
//! it and where each storm is going over the rest of its life. The viewport paints it under
//! everything else (`ackee_editor::viewport`), so a designer sees the snow line on the hill and
//! the squall coming in from the sea before pressing Play.
//!
//! [`Editor::forecast_timeline`] runs the scene's forecast ahead on a copy
//! ([`ackee_engine::weather_map::preview_forecast`]) and lists what it does: each preset it
//! takes and each storm it spawns, by the hour. [`Editor::scrub_forecast`] puts the world's
//! weather where the forecast would have it at an hour on that timeline -- the clock, the
//! preset, the storms -- and [`Editor::end_forecast_scrub`] puts it back. Scrubbing is a look,
//! not an edit: the scene file and the history are not touched.

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::PrecipitationKindDesc;
use ackee_engine::scene::weather_map::WeatherVolumeShapeDesc;
use ackee_engine::weather::Weather;
use ackee_engine::weather_map::{
    ForecastStop, StormCellMarker, WeatherMap, gather_volumes, preview_forecast,
};

use crate::editor::Editor;

/// One square of the overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayCell {
    /// World X and Z of its (−X, −Z) corner.
    pub corner: [f32; 2],
    /// What falls there, at the temperature there.
    pub kind: PrecipitationKindDesc,
    /// How hard, 0 to 1.
    pub precipitation: f32,
    pub temperature: f32,
    pub cloud_cover: f32,
    /// Where the wind blows to, metres a second in X and Z.
    pub wind: [f32; 2],
}

/// A volume as the overlay outlines it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayVolume {
    pub center: Vec3,
    pub shape: WeatherVolumeShapeDesc,
    pub falloff: f32,
}

/// A storm as the overlay draws it: where it is, how big and how strong now, and the track it
/// will drift along for the rest of its life.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayStorm {
    pub id: u64,
    pub at: [f32; 2],
    pub radius: f32,
    /// 0 to 1 of its full strength: building, holding or dying.
    pub strength: f32,
    /// Where it will be, every [`STORM_TRACK_SECONDS`], until it dies (at most
    /// [`STORM_TRACK_POINTS`] points). Its leading edge is the front.
    pub track: Vec<[f32; 2]>,
}

/// The weather over a square of ground, for the viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherOverlay {
    /// World X and Z of the square's (−X, −Z) corner, and metres a cell.
    pub origin: [f32; 2],
    pub cell: f32,
    /// Cells along a side; `cells` holds that many squared, row by row from −Z.
    pub size: usize,
    pub cells: Vec<OverlayCell>,
    pub volumes: Vec<OverlayVolume>,
    pub storms: Vec<OverlayStorm>,
}

/// Seconds between the points of a storm's track, and the most points a track has.
pub const STORM_TRACK_SECONDS: f32 = 30.0;
pub const STORM_TRACK_POINTS: usize = 40;

/// The forecast laid out ahead (Phase 53h).
#[derive(Debug, Clone, PartialEq)]
pub struct ForecastTimeline {
    /// The `*.forecast.ron` it is.
    pub path: String,
    /// The forecast's own clock where the timeline starts: game hours since its day 0.
    pub start: f64,
    /// How many hours the timeline covers.
    pub span: f64,
    /// The preset in force at the start, if the scene names one.
    pub preset: Option<String>,
    /// What it does, in order.
    pub stops: Vec<ForecastStop>,
}

/// What the world's weather was before a scrub, to put back.
struct ForecastScrub {
    hours: f64,
    weather: Weather,
    map: WeatherMap,
}

impl Editor {
    /// The map as the scene describes it now: the running map where there is one, its volumes
    /// gathered afresh, and, where a storm entity has not started its storm (editing), that
    /// storm at full strength where the entity stands.
    fn described_map(&self) -> Option<(&Weather, WeatherMap)> {
        let world = self.world();
        let weather = world.resource::<Weather>()?;
        let mut map = world
            .resource::<WeatherMap>()
            .cloned()
            .unwrap_or_else(|| WeatherMap::new(None));
        map.volumes = gather_volumes(world);
        let unstarted: Vec<(
            Entity,
            ackee_engine::scene::weather_map::StormCellDesc,
            Vec3,
        )> = world
            .query_ref::<(Entity, &StormCellMarker)>()
            .filter(|(_, m)| {
                m.storm
                    .is_none_or(|id| !map.storms.iter().any(|s| s.id == id))
            })
            .filter_map(|(e, m)| {
                let at = ackee_engine::scene::hierarchy::world_transform(world, e)?.translation;
                Some((e, m.desc, at))
            })
            .collect();
        if world.resource::<ForecastScrub>().is_none() {
            for (_, desc, at) in unstarted {
                let id = map.spawn_storm(at.x, at.z, desc);
                if let Some(storm) = map.storms.iter_mut().find(|s| s.id == id) {
                    storm.age = desc.grow;
                }
            }
        }
        Some((weather, map))
    }

    /// The weather over `size` × `size` squares of `extent` metres centred on `center` (X, Z),
    /// sampled at `height`: `None` in a scene with no weather.
    pub fn weather_overlay(
        &self,
        center: [f32; 2],
        extent: f32,
        size: usize,
        height: f32,
    ) -> Option<WeatherOverlay> {
        let (weather, map) = self.described_map()?;
        let size = size.clamp(1, 64);
        let extent = extent.max(1.0);
        let cell = extent / size as f32;
        let origin = [center[0] - extent / 2.0, center[1] - extent / 2.0];
        let sampler = map.sampler(weather);
        let mut cells = Vec::with_capacity(size * size);
        for z in 0..size {
            for x in 0..size {
                let corner = [origin[0] + x as f32 * cell, origin[1] + z as f32 * cell];
                let point = Vec3::new(corner[0] + cell / 2.0, height, corner[1] + cell / 2.0);
                let sample = sampler.at(point);
                let wind = sample.wind_vector();
                cells.push(OverlayCell {
                    corner,
                    kind: sample.falling(),
                    precipitation: sample.precipitation,
                    temperature: sample.temperature,
                    cloud_cover: sample.cloud_cover,
                    wind: [wind.x, wind.z],
                });
            }
        }
        let volumes = map
            .volumes
            .iter()
            .map(|v| OverlayVolume {
                center: v.center,
                shape: v.desc.shape,
                falloff: v.desc.falloff,
            })
            .collect();
        let storms = map
            .storms
            .iter()
            .map(|storm| {
                let mut ahead = map.clone();
                ahead.storms = vec![*storm];
                let mut track = vec![storm.position];
                while track.len() < STORM_TRACK_POINTS && !ahead.storms.is_empty() {
                    ahead.drift_storms(weather, STORM_TRACK_SECONDS);
                    if let Some(next) = ahead.storms.first() {
                        track.push(next.position);
                    }
                }
                OverlayStorm {
                    id: storm.id,
                    at: storm.position,
                    radius: storm.desc.radius,
                    strength: storm.desc.strength(storm.age),
                    track,
                }
            })
            .collect();
        Some(WeatherOverlay {
            origin,
            cell,
            size,
            cells,
            volumes,
            storms,
        })
    }

    /// The scene's forecast laid out over the next `span` hours from where it stands now (or
    /// from where a scrub left it), or `None` in a scene without one.
    pub fn forecast_timeline(&self, span: f64) -> Option<ForecastTimeline> {
        let world = self.world();
        let (weather, map) = match world.resource::<ForecastScrub>() {
            Some(scrub) => (&scrub.weather, scrub.map.clone()),
            None => (
                world.resource::<Weather>()?,
                world.resource::<WeatherMap>()?.clone(),
            ),
        };
        let forecast = map.forecast.as_ref()?;
        let (path, start) = (forecast.path.clone(), forecast.hours);
        let preview = preview_forecast(&map, weather, span);
        Some(ForecastTimeline {
            path,
            start,
            span,
            preset: weather.preset_name().map(str::to_owned),
            stops: preview.stops,
        })
    }

    /// Puts the world's weather where the forecast would have it `hours` along the timeline:
    /// the clock moved on, the preset it would be in snapped, its storms where they would be.
    /// The first scrub keeps what was there for [`Editor::end_forecast_scrub`].
    pub fn scrub_forecast(&mut self, hours: f64) -> Result<(), String> {
        let world = self.world();
        let (weather, map) = match world.resource::<ForecastScrub>() {
            Some(scrub) => (scrub.weather.clone(), scrub.map.clone()),
            None => (
                world
                    .resource::<Weather>()
                    .cloned()
                    .ok_or("this scene has no weather")?,
                world
                    .resource::<WeatherMap>()
                    .cloned()
                    .ok_or("this scene has no weather map")?,
            ),
        };
        if map.forecast.is_none() {
            return Err("this scene's weather has no forecast".to_owned());
        }
        let hours = hours.max(0.0);
        let preview = preview_forecast(&map, &weather, hours);
        let world = self.world_mut();
        if world.resource::<ForecastScrub>().is_none() {
            world.insert_resource(ForecastScrub {
                hours,
                weather: weather.clone(),
                map: map.clone(),
            });
        }
        // From the weather as it was, every time, so scrubbing back and forth is the same look
        // at the same hour.
        world.insert_resource(weather.clone());
        let mut scrubbed = preview.map;
        scrubbed.actions.clear();
        world.insert_resource(scrubbed);
        if let Some(scrub) = world.resource_mut::<ForecastScrub>() {
            scrub.hours = hours;
        }
        if let Some(name) = preview.preset {
            ackee_engine::weather::apply_preset_named(world, &name, 0.0)?;
        }
        if let Some(live) = world.resource_mut::<Weather>() {
            let time = (f64::from(weather.time_of_day) + hours).rem_euclid(24.0);
            live.set_time_of_day(time as f32);
            // The local weather where the camera is follows the scrubbed map on the next
            // update; until then it is the global fields, which is what a preview reads.
            live.set_local(None);
        }
        Ok(())
    }

    /// Where a scrub has the forecast, in hours along the timeline; `None` when not scrubbing.
    pub fn forecast_scrub(&self) -> Option<f64> {
        self.world().resource::<ForecastScrub>().map(|s| s.hours)
    }

    /// Puts back the weather a scrub replaced.
    pub fn end_forecast_scrub(&mut self) {
        let world = self.world_mut();
        if let Some(scrub) = world.remove_resource::<ForecastScrub>() {
            world.insert_resource(scrub.weather);
            world.insert_resource(scrub.map);
        }
    }
}
