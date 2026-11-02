//! Phase 53f: surfaces that change. Mud takes ruts and keeps them dry, rain smooths them; snow
//! lies on the roof of a barn whose floor stays dry; the lee of a wall drifts deeper than the
//! ground in front of it; and a path ploughed through deep snow is a trench with a berm beside
//! it that stays in the surface hash and comes back from a save. A grid without any of it
//! hashes as it always did. No GPU.

use ackee_engine::prelude::*;
use ackee_engine::scene::weather_map::{DeepSnowDesc, SurfaceFeaturesDesc};
use ackee_engine::surface::{Ground, MAX_SNOW_DEPTH, Precipitation, SurfaceGrid, SurfaceSettings};

const STEP: f32 = 1.0 / 60.0;

fn open(_x: f32, _z: f32) -> Ground {
    Ground {
        height: Some(0.0),
        ..Default::default()
    }
}

fn rain() -> Precipitation {
    Precipitation {
        rain: 1.0,
        temperature: 12.0,
        wind: 2.0,
        wind_direction: [1.0, 0.0],
        ..Default::default()
    }
}

fn dry() -> Precipitation {
    Precipitation {
        temperature: 20.0,
        wind: 4.0,
        wind_direction: [1.0, 0.0],
        sun: 1.0,
        ..Default::default()
    }
}

fn snow(wind: f32) -> Precipitation {
    Precipitation {
        snow: 1.0,
        temperature: -6.0,
        wind,
        wind_direction: [1.0, 0.0],
        ..Default::default()
    }
}

fn nothing(_x: f32, _z: f32, _from: f32) -> Option<f32> {
    Some(0.0)
}

fn step(grid: &mut SurfaceGrid, weather: &Precipitation, seconds: f32) {
    step_with(grid, weather, seconds, &open, &nothing);
}

fn step_with(
    grid: &mut SurfaceGrid,
    weather: &Precipitation,
    seconds: f32,
    ground: &dyn Fn(f32, f32) -> Ground,
    top: &dyn Fn(f32, f32, f32) -> Option<f32>,
) {
    for _ in 0..(seconds / STEP).round() as u32 {
        grid.advance(weather, STEP, Vec3::ZERO, &ground);
        grid.advance_details(weather, STEP, Vec3::ZERO, top);
    }
}

fn with(features: SurfaceFeaturesDesc) -> SurfaceGrid {
    let mut grid = SurfaceGrid::new(&Precipitation::default(), SurfaceSettings::default());
    grid.set_features(Some(features));
    grid
}

/// Nothing on, nothing different: a grid told `None` and a grid never told anything step to
/// the same hash, through rain, snow, tracks and a camera that moves.
#[test]
fn a_grid_without_surfaces_hashes_as_it_always_did() {
    let mut plain = SurfaceGrid::default();
    let mut told = SurfaceGrid::default();
    told.set_features(None);
    for (i, weather) in [rain(), snow(6.0), dry()].iter().enumerate() {
        for tick in 0..120 {
            let camera = Vec3::new(i as f32 * 7.0 + tick as f32 * 0.1, 1.7, 0.0);
            for grid in [&mut plain, &mut told] {
                grid.advance(weather, STEP, camera, &open);
                grid.advance_details(weather, STEP, camera, &nothing);
                grid.stamp_track(camera, 0.3, 0.6);
                grid.plough(camera, camera + Vec3::X, 0.4);
            }
        }
        assert_eq!(plain.hash(), told.hash(), "after weather {i}");
    }
    let image = plain.pack(Vec3::ZERO, plain.extent(), 256);
    assert!(image.detail.is_empty() && image.deep.is_empty());
}

/// A rut in wet ground stays when the ground dries and is smoothed away by rain; dry ground
/// and snowy ground take none.
#[test]
fn mud_keeps_its_ruts_until_the_rain_smooths_them() {
    let features = SurfaceFeaturesDesc {
        mud: true,
        mud_smoothing_seconds: 60.0,
        ..Default::default()
    };
    let mut grid = with(features);
    // Dry ground first: a boot leaves nothing.
    step(&mut grid, &dry(), 1.0);
    grid.stamp_track(Vec3::new(-20.0, 0.0, 0.0), 0.3, 0.6);
    assert_eq!(grid.mud_at(-20.0, 0.0), 0.0, "dry ground takes no rut");
    // Soaked.
    step(&mut grid, &rain(), 20.0);
    assert!(grid.wetness_at(0.0, 0.0) > 0.9);
    for x in 0..10 {
        grid.stamp_track(Vec3::new(x as f32, 0.0, 0.0), 0.3, 0.6);
    }
    let rut = grid.mud_at(4.0, 0.0);
    assert!(rut >= 0.25, "a walk through wet ground ruts it: {rut}");
    assert_eq!(grid.mud_at(4.0, 30.0), 0.0, "and only where it walked");
    // Five minutes of sun and wind: dry, and the rut is still there.
    step(&mut grid, &dry(), 300.0);
    assert!(grid.wetness_at(4.0, 0.0) < 0.5);
    assert_eq!(grid.mud_at(4.0, 0.0), rut, "drying does not smooth a rut");
    // A minute of full rain smooths a full rut away: nine seconds take off nine sixtieths.
    step(&mut grid, &rain(), 9.0);
    let part = grid.mud_at(4.0, 0.0);
    assert!(
        (part - (rut - 9.0 / 60.0)).abs() < 0.02,
        "smoothed by the rain: {part} from {rut}"
    );
    step(&mut grid, &rain(), 60.0);
    assert_eq!(grid.mud_at(4.0, 0.0), 0.0, "and then gone");
}

/// A barn roof over x -10..10 at 5 m: the floor under it sees no sky and gathers no snow, the
/// roof is the top of the world over those cells and gathers the open sky's, and the packed
/// layer carries both the snow and the roof's height to the shading.
#[test]
fn snow_lies_on_the_roof_of_a_barn_whose_floor_stays_dry() {
    let features = SurfaceFeaturesDesc {
        mesh_snow: true,
        ..Default::default()
    };
    let mut grid = with(features);
    let under = |x: f32| (-10.0..=10.0).contains(&x);
    let ground = move |x: f32, _z: f32| Ground {
        sky: if under(x) { 0.0 } else { 1.0 },
        height: Some(0.0),
        ..Default::default()
    };
    let top = move |x: f32, _z: f32, _from: f32| Some(if under(x) { 5.0 } else { 0.0 });
    step_with(&mut grid, &snow(0.0), 30.0, &ground, &top);
    assert_eq!(grid.snow_depth_at(0.0, 0.0), 0.0, "the floor is dry");
    let roof = grid.open_snow_at(0.0, 0.0);
    let yard = grid.snow_depth_at(40.0, 0.0);
    assert!(roof > 0.2, "the roof is white: {roof} m");
    assert!(
        (roof - yard).abs() < 1e-4,
        "as white as the yard: {roof} {yard}"
    );
    assert_eq!(grid.top_at(0.0, 0.0), Some(5.0));
    assert_eq!(grid.top_at(40.0, 0.0), Some(0.0));
    // The shading's layer: the roof's height in B and A, its snow in R.
    let image = grid.pack(Vec3::ZERO, grid.extent(), 256);
    assert_eq!(image.detail.len(), 256 * 256 * 4);
    let texel = |x: f32, z: f32| {
        let u = ((x - image.origin[0]) / image.cell_size) as usize;
        let v = ((z - image.origin[1]) / image.cell_size) as usize;
        let i = (v * 256 + u) * 4;
        [
            image.detail[i],
            image.detail[i + 1],
            image.detail[i + 2],
            image.detail[i + 3],
        ]
    };
    let [snow_byte, _, hi, lo] = texel(1.0, 1.0);
    let height = f32::from(u16::from_be_bytes([hi, lo])) / 32.0 - 1024.0;
    assert_eq!(height, 5.0, "the roof's height to the shading");
    assert_eq!(
        snow_byte,
        ((roof / MAX_SNOW_DEPTH).min(1.0) * 255.0).round() as u8
    );
    // And the floor's own snow, layer 0's G, is none.
    let i = ((1.0 - image.origin[1]) / image.cell_size) as usize * 256
        + ((1.0 - image.origin[0]) / image.cell_size) as usize;
    assert_eq!(image.rgba[i * 4 + 1], 0);
}

/// A wall three metres high across the wind at x = 0: downwind of it the snow lies deeper than
/// anywhere, upwind and far away it lies thinner than calm air would leave it, and in still air
/// there is no drift at all.
#[test]
fn the_lee_of_a_wall_drifts_deepest() {
    let features = SurfaceFeaturesDesc {
        drifts: true,
        drift_reach: 6.0,
        ..Default::default()
    };
    let wall = |x: f32| (-1.0..1.0).contains(&x);
    let top = move |x: f32, _z: f32, _from: f32| Some(if wall(x) { 3.0 } else { 0.0 });
    let mut windy = with(features);
    step_with(&mut windy, &snow(10.0), 40.0, &open, &top);
    let lee = windy.snow_depth_at(6.0, 0.0);
    let windward = windy.snow_depth_at(-6.0, 0.0);
    let away = windy.snow_depth_at(60.0, 0.0);
    assert!(windy.lee_at(6.0, 0.0) > 0.5, "{}", windy.lee_at(6.0, 0.0));
    assert_eq!(windy.lee_at(-6.0, 0.0), 0.0);
    assert!(
        lee > windward * 1.5,
        "the lee drifts: {lee} against {windward}"
    );
    assert!(lee > away, "deeper than open ground: {lee} against {away}");
    // In still air the same snowfall lies evenly.
    let mut calm = with(features);
    step_with(&mut calm, &snow(0.0), 40.0, &open, &top);
    let even = calm.snow_depth_at(6.0, 0.0);
    assert!((even - calm.snow_depth_at(-6.0, 0.0)).abs() < 1e-6);
    assert!(
        away < even,
        "the wind scours open ground: {away} against {even}"
    );
}

/// Half a metre of snow, and a path ploughed through it: the path is down to its packed floor,
/// the snow beside it is higher than it was, wading the path is easier than wading beside it,
/// and the hash and a save both keep it.
#[test]
fn a_path_ploughed_through_deep_snow_stays_in_the_hash_and_a_save() {
    let features = SurfaceFeaturesDesc {
        deep_snow: Some(DeepSnowDesc::default()),
        ..Default::default()
    };
    let mut grid = with(features);
    // Snow to 0.4 m and more: a minute of full snowfall at 1 cm a second.
    step(&mut grid, &snow(0.0), 50.0);
    let cover = grid.snow_depth_at(5.0, 0.0);
    assert!(cover > 0.4, "{cover}");
    let untouched = grid.hash();
    let was_beside = grid.deep_snow_at(5.0, 0.7);
    for i in 0..20 {
        let from = Vec3::new(i as f32 * 0.5, 0.0, 0.0);
        grid.plough(from, from + Vec3::new(0.5, 0.0, 0.0), 0.35);
    }
    let path = grid.deep_snow_at(5.0, 0.0);
    let beside = grid.deep_snow_at(5.0, 0.55);
    assert!(
        path < cover * 0.2,
        "the path is cut down: {path} of {cover}"
    );
    assert!(
        beside > was_beside,
        "the berm is piled: {beside} against {was_beside}"
    );
    assert!(
        grid.deep_snow_resistance_at(5.0, 0.0) < grid.deep_snow_resistance_at(5.0, 3.0),
        "the path wades easier than the drift"
    );
    assert_ne!(grid.hash(), untouched, "the path is in the hash");
    // A save and a fresh grid that takes it back: the same hash.
    let save = grid.deep_snow_save().expect("deep snow saves");
    assert!(!save.runs.is_empty());
    // Through the scene file a save is, and back.
    let mut file = ackee_engine::scene::format::SceneFile::default();
    file.environment.weather = Some(ackee_engine::scene::format::WeatherDesc {
        deep_snow_save: Some(save.clone()),
        ..Default::default()
    });
    let text = file.to_ron();
    let read =
        ackee_engine::scene::format::SceneFile::parse(&text, std::path::Path::new("save.ron"))
            .expect("the save parses");
    let back = read.environment.weather.unwrap().deep_snow_save.unwrap();
    assert_eq!(back, save, "the trench survives the scene file");
    let mut loaded = with(features);
    step(&mut loaded, &snow(0.0), 50.0);
    assert_eq!(loaded.hash(), untouched, "the same snow without the path");
    loaded.restore_deep_snow(&back);
    assert_eq!(loaded.hash(), grid.hash(), "the save brings the path back");
    // Snowfall fills the trench in again.
    step(&mut grid, &snow(0.0), 30.0);
    assert!(grid.deep_snow_at(5.0, 0.0) > path + 0.1);
    // The packed layer carries the trench to the terrain.
    let image = grid.pack(Vec3::ZERO, grid.extent(), 256);
    assert_eq!(image.deep.len(), 256 * 256 * 4);
}

/// ABI 1.51: the scripts' weather bridge reads deep snow and mud where the grid has them (and
/// nothing where there is no grid), and the weather an entity feels through its tags.
#[test]
fn the_script_bridge_reads_the_surfaces_and_the_weather_an_entity_feels() {
    use ackee_engine::script_host::WeatherApi;
    use ackee_engine::weather::EngineWeather;
    let mut world = World::new();
    assert_eq!(EngineWeather.deep_snow_depth(&world, [5.0, 0.0, 0.0]), 0.0);
    assert_eq!(EngineWeather.mud(&world, [5.0, 0.0, 0.0]), 0.0);
    let features = SurfaceFeaturesDesc {
        deep_snow: Some(DeepSnowDesc::default()),
        mud: true,
        ..Default::default()
    };
    let mut grid = with(features);
    step(&mut grid, &rain(), 20.0);
    grid.stamp_track(Vec3::new(4.0, 0.0, 0.0), 0.3, 0.6);
    step(&mut grid, &snow(0.0), 20.0);
    let (depth, resistance, mud) = (
        grid.deep_snow_at(4.0, 0.0),
        grid.deep_snow_resistance_at(4.0, 0.0),
        grid.mud_at(4.0, 0.0),
    );
    assert!(depth > 0.0 && mud > 0.0, "snow {depth}, a rut {mud}");
    world.insert_resource(grid);
    assert_eq!(
        EngineWeather.deep_snow_depth(&world, [4.0, 9.0, 0.0]),
        depth
    );
    assert_eq!(
        EngineWeather.deep_snow_resistance(&world, [4.0, 9.0, 0.0]),
        resistance
    );
    assert_eq!(EngineWeather.mud(&world, [4.0, 9.0, 0.0]), mud);

    // Without weather nobody feels any; with it, an entity feels the global weather here.
    let placed = world.spawn_bundle((Transform::from_xyz(4.0, 0.0, 0.0),));
    assert!(EngineWeather.weather_for(&world, placed).is_none());
    let desc = ackee_engine::scene::format::WeatherDesc {
        temperature: 9.0,
        ..Default::default()
    };
    ackee_engine::weather::insert_weather(&mut world, &desc, 1, std::path::Path::new("."));
    let felt = EngineWeather
        .weather_for(&world, placed)
        .expect("placed and weathered");
    assert_eq!(felt.values[3], 9.0, "the temperature");
    let unplaced = world.spawn();
    assert!(EngineWeather.weather_for(&world, unplaced).is_none());
}
