//! `weather.*` (Phase 53h): the weather over the scene, read as a grid, and the volumes and
//! storms that make it.

use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, PrecipitationKindDesc, TransformDesc};
use ackee_engine::scene::weather_map::{
    StormCellDesc, WeatherOverrideDesc, WeatherVolumeDesc, WeatherVolumeShapeDesc,
};
use ackee_engine::weather::Weather;
use ackee_engine::weather_map::{StormCellMarker, WeatherMap, gather_volumes};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const POINT: ParamType = ParamType::Array(&ParamType::Number);
const KINDS: [&str; 7] = ["auto", "rain", "snow", "sleet", "hail", "dust", "ash"];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "weather.map",
        title: "Read the weather map",
        summary: "Samples the weather over a square of the scene: temperature, what falls, wind and cloud.",
        details: "A grid of `cells` × `cells` samples over `extent` metres centred on `center` \
                  ([x, z]) at height `height`: the scene's weather with its volumes, its storm \
                  cells (at full strength) and its climate. Also lists the volumes and storms.",
        permission: Permission::Read,
        params: &[
            Param::optional("center", POINT, "The square's centre, [x, z]"),
            Param::optional(
                "extent",
                ParamType::Number,
                "Its width, metres (default 2000)",
            ),
            Param::optional(
                "cells",
                ParamType::INT,
                "Samples along a side, 1 to 32 (default 8)",
            ),
            Param::optional(
                "height",
                ParamType::Number,
                "The height sampled at (default 0)",
            ),
        ],
        result: "rows of samples (north first) and the volumes and storms.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "weather.volume",
        title: "Add a weather volume",
        summary: "Places a box or sphere in which the weather is different: colder, wetter, windier.",
        details: "Each given value overrides the weather inside; leave one out and the weather \
                  outside holds there. `kind` is what falls (`auto` follows the temperature). \
                  `affects` is a gameplay tag query (`Faction.Undead, !Status.Sheltered`): \
                  only entities whose tags match feel it, and a place (the map, the ground) \
                  has no tags. One undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The entity's name"),
            Param::optional("at", POINT, "Where it stands, [x, y, z]"),
            Param::optional("shape", ParamType::Enum(&["box", "sphere"]), "Its shape"),
            Param::optional("size", POINT, "A box's half extents, [x, y, z]"),
            Param::optional("radius", ParamType::Number, "A sphere's radius, metres"),
            Param::optional("falloff", ParamType::Number, "Metres it fades over outside"),
            Param::optional(
                "priority",
                ParamType::INT,
                "Higher volumes win where they overlap",
            ),
            Param::optional("temperature", ParamType::Number, "Degrees Celsius"),
            Param::optional(
                "precipitation",
                ParamType::Number,
                "How hard it falls, 0 to 1",
            ),
            Param::optional("kind", ParamType::Enum(&KINDS), "What falls"),
            Param::optional("cloud_cover", ParamType::Number, "0 to 1"),
            Param::optional("wind_speed", ParamType::Number, "Metres a second"),
            Param::optional(
                "wind_direction",
                ParamType::Number,
                "Degrees from north it blows to",
            ),
            Param::optional("fog_density", ParamType::Number, "The fog it adds"),
            Param::optional(
                "affects",
                ParamType::Text,
                "Who feels it, as a tag query; everyone when left out",
            ),
        ],
        result: "the entity's scene id.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "weather.storm",
        title: "Add a storm cell",
        summary: "Places a storm cell that drifts with the wind, builds, holds and dies away.",
        details: "Rain, lightning, wind and a chill strongest at its centre over `radius` \
                  metres; it lives `seconds` (a sixth building, half holding, a third dying). \
                  One undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "The entity's name"),
            Param::required("at", POINT, "Where it starts, [x, z]"),
            Param::optional("radius", ParamType::Number, "Metres (default 600)"),
            Param::optional(
                "precipitation",
                ParamType::Number,
                "Rain at its heart, 0 to 1",
            ),
            Param::optional(
                "lightning_rate",
                ParamType::Number,
                "Strikes a minute at its heart",
            ),
            Param::optional("wind", ParamType::Number, "Metres a second it adds"),
            Param::optional(
                "seconds",
                ParamType::Number,
                "How long it lives (default 420)",
            ),
        ],
        result: "the entity's scene id.",
        read_only: false,
        long_running: false,
    },
];

/// The `weather.*` tools.
#[derive(Debug)]
pub struct WeatherMapTools {
    session: Shared,
}

impl WeatherMapTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for WeatherMapTools {
    fn area(&self) -> &'static str {
        "weather"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let mut session = self.session.borrow_mut();
        match desc.name {
            "weather.map" => map(&session, args),
            "weather.volume" => volume(&mut session, args),
            "weather.storm" => storm(&mut session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn numbers(value: Option<&[Value]>, n: usize, what: &str) -> Result<Option<Vec<f32>>, ToolError> {
    let Some(list) = value else {
        return Ok(None);
    };
    if list.len() != n {
        return Err(ToolError::new(format!("`{what}` has {n} numbers")));
    }
    list.iter()
        .map(|v| {
            v.as_f64()
                .map(|f| f as f32)
                .ok_or_else(|| ToolError::new(format!("`{what}` is a list of numbers")))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

fn kind_name(kind: PrecipitationKindDesc) -> &'static str {
    match kind {
        PrecipitationKindDesc::Rain => "rain",
        PrecipitationKindDesc::Snow => "snow",
        PrecipitationKindDesc::Auto => "auto",
        PrecipitationKindDesc::Sleet => "sleet",
        PrecipitationKindDesc::Hail => "hail",
        PrecipitationKindDesc::Dust => "dust",
        PrecipitationKindDesc::Ash => "ash",
    }
}

fn map(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let center = numbers(args.opt_array("center")?, 2, "center")?.unwrap_or(vec![0.0, 0.0]);
    let extent = args.opt_number("extent")?.unwrap_or(2000.0).max(1.0) as f32;
    let cells = args.opt_int("cells")?.unwrap_or(8).clamp(1, 32) as usize;
    let height = args.opt_number("height")?.unwrap_or(0.0) as f32;
    let world = session.editor().world();
    let weather = world
        .resource::<Weather>()
        .ok_or_else(|| ToolError::new("this scene has no weather"))?;
    // The map as the scene describes it: its volumes, and its storm cells at full strength.
    let mut map = world
        .resource::<WeatherMap>()
        .cloned()
        .unwrap_or_else(|| WeatherMap::new(None));
    map.volumes = gather_volumes(world);
    let storms: Vec<(Entity, StormCellDesc, Vec3)> = world
        .query_ref::<(Entity, &StormCellMarker)>()
        .filter_map(|(e, m)| {
            let at = ackee_engine::scene::hierarchy::world_transform(world, e)?.translation;
            Some((e, m.desc, at))
        })
        .collect();
    for (_, desc, at) in &storms {
        let id = map.spawn_storm(at.x, at.z, *desc);
        if let Some(storm) = map.storms.iter_mut().find(|s| s.id == id) {
            storm.age = desc.grow;
        }
    }
    let step = extent / cells as f32;
    let rows: Vec<Value> = (0..cells)
        .map(|j| {
            let z = center[1] - extent / 2.0 + (j as f32 + 0.5) * step;
            Value::Array(
                (0..cells)
                    .map(|i| {
                        let x = center[0] - extent / 2.0 + (i as f32 + 0.5) * step;
                        let s = map.sample(weather, Vec3::new(x, height, z));
                        json!({
                            "temperature": s.temperature,
                            "precipitation": s.precipitation,
                            "kind": kind_name(s.falling()),
                            "cloud_cover": s.cloud_cover,
                            "wind": [s.wind_direction, s.wind_speed],
                        })
                    })
                    .collect(),
            )
        })
        .collect();
    let volumes: Vec<Value> = map
        .volumes
        .iter()
        .map(|v| {
            json!({
                "at": v.center.to_array(),
                "priority": v.desc.priority,
                "affects": v.desc.affects.to_string(),
            })
        })
        .collect();
    let storm_list: Vec<Value> = storms
        .iter()
        .map(|(e, d, at)| {
            json!({
                "id": session.editor().scene_id(*e),
                "at": [at.x, at.z],
                "radius": d.radius,
            })
        })
        .collect();
    Ok(ToolOutput::json(json!({
        "rows": rows,
        "volumes": volumes,
        "storms": storm_list,
    })))
}

fn place(
    session: &mut Session,
    name: &str,
    desc: EntityDesc,
    label: &str,
) -> Result<ToolOutput, ToolError> {
    let editor = session.editor_mut();
    let entity = failed(editor.create(desc, label))?;
    editor.end_interaction();
    let _ = name;
    let id = session.editor().scene_id(entity);
    Ok(ToolOutput::json(compact([("id", maybe(id))])))
}

fn volume(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?.to_owned();
    let at = numbers(args.opt_array("at")?, 3, "at")?.unwrap_or(vec![0.0; 3]);
    let shape = match args.opt_text("shape")?.unwrap_or("box") {
        "sphere" => WeatherVolumeShapeDesc::Sphere {
            radius: args.opt_number("radius")?.unwrap_or(100.0) as f32,
        },
        _ => WeatherVolumeShapeDesc::Box {
            half_extents: numbers(args.opt_array("size")?, 3, "size")?
                .map_or([100.0; 3], |v| [v[0], v[1], v[2]]),
        },
    };
    let number = |key: &str| -> Result<Option<f32>, ToolError> {
        Ok(args.opt_number(key)?.map(|v| v as f32))
    };
    let kind = args.opt_text("kind")?.map(|name| match name {
        "rain" => PrecipitationKindDesc::Rain,
        "snow" => PrecipitationKindDesc::Snow,
        "sleet" => PrecipitationKindDesc::Sleet,
        "hail" => PrecipitationKindDesc::Hail,
        "dust" => PrecipitationKindDesc::Dust,
        "ash" => PrecipitationKindDesc::Ash,
        _ => PrecipitationKindDesc::Auto,
    });
    let affects = ackee_engine::gameplay::rules::tags::TagQuery::parse(
        args.opt_text("affects")?.unwrap_or(""),
    );
    if let Some(bad) = affects
        .all
        .iter()
        .chain(&affects.any)
        .chain(&affects.none)
        .find(|t| !ackee_engine::gameplay::rules::tags::is_valid(t))
    {
        return Err(ToolError::new(format!("`{bad}` is not a tag")));
    }
    let desc = EntityDesc {
        name: Some(name.clone()),
        transform: TransformDesc {
            translation: [at[0], at[1], at[2]],
            ..Default::default()
        },
        weather_volume: Some(WeatherVolumeDesc {
            affects,
            shape,
            priority: args.opt_int("priority")?.unwrap_or(0) as i32,
            falloff: number("falloff")?.unwrap_or(50.0),
            weather: WeatherOverrideDesc {
                temperature: number("temperature")?,
                precipitation: number("precipitation")?,
                kind,
                cloud_cover: number("cloud_cover")?,
                wind_speed: number("wind_speed")?,
                wind_direction: number("wind_direction")?,
                fog_density: number("fog_density")?,
                ..Default::default()
            },
        }),
        ..Default::default()
    };
    place(session, &name, desc, &format!("Add weather volume {name}"))
}

fn storm(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?.to_owned();
    let at = numbers(args.opt_array("at")?, 2, "at")?.unwrap_or(vec![0.0; 2]);
    let life = args.opt_number("seconds")?.unwrap_or(420.0).max(1.0) as f32;
    let defaults = StormCellDesc::default();
    let cell = StormCellDesc {
        radius: args
            .opt_number("radius")?
            .map_or(defaults.radius, |v| v as f32),
        precipitation: args
            .opt_number("precipitation")?
            .map_or(defaults.precipitation, |v| v as f32),
        lightning_rate: args
            .opt_number("lightning_rate")?
            .map_or(defaults.lightning_rate, |v| v as f32),
        wind: args.opt_number("wind")?.map_or(defaults.wind, |v| v as f32),
        grow: life / 6.0,
        hold: life / 2.0,
        decay: life / 3.0,
        ..defaults
    };
    let desc = EntityDesc {
        name: Some(name.clone()),
        transform: TransformDesc {
            translation: [at[0], 0.0, at[1]],
            ..Default::default()
        },
        storm_cell: Some(cell),
        ..Default::default()
    };
    place(session, &name, desc, &format!("Add storm {name}"))
}
