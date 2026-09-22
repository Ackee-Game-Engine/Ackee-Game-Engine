//! Time-of-day keyframes: a volume that names hours is baked once per hour, into files whose
//! names come back out of the scene file unchanged, with the sun where the clock puts it.

use std::path::{Path, PathBuf};

use ackee_bake::{SkyTime, bake_scene_file, horizon_fade};
use ackee_scene::format::{LightProbesDesc, format_hour, parse_hour};
use glam::Vec3;

/// A grey floor under a sun the clock turns, with a volume of probes a metre above it. The
/// scene names no `environment.weather`, so the bake places the sun at [`SkyTime`]'s defaults:
/// 45 degrees north on day 172.
const LEVEL: &str = r#"(
    entities: [
        (
            transform: (rotation: (-45.0, 0.0, 0.0)),
            directional_light: Some((intensity: 3.0, ambient: (0.02, 0.02, 0.03), shadows: true, sun: true)),
        ),
        (
            transform: (scale: (40.0, 1.0, 40.0)),
            mesh: Some(Plane(uv_repeat: 1.0)),
            material: Some((base_color: (0.8, 0.8, 0.8, 1.0), roughness: 1.0)),
        ),
        (
            name: Some("Day probes"),
            transform: (translation: (0.0, 1.0, 0.0)),
            light_probes: Some((
                size: (4.0, 2.0, 4.0), spacing: 2.0, samples: 64, bounces: 1,
                file: "lighting/day.probes", times: [6.0, 12.0, 18.0],
            )),
        ),
    ],
)"#;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-keyframes-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_level(dir: &Path) -> PathBuf {
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL).unwrap();
    level
}

/// The band-0 spherical harmonic of every probe, added up: how much light the volume holds.
fn brightness(volume: &ackee_asset::probes::ProbeVolumeData) -> f32 {
    volume
        .probes
        .iter()
        .map(|probe| probe.sh[0].iter().sum::<f32>())
        .sum()
}

#[test]
fn a_volume_with_hours_bakes_one_file_per_hour() {
    let dir = scratch("files");
    let level = write_level(&dir);

    let baked = bake_scene_file(&level).unwrap();
    assert_eq!(baked.len(), 3, "one keyframe per hour");
    let names: Vec<String> = baked
        .iter()
        .map(|volume| {
            volume
                .path
                .strip_prefix(&dir)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    assert_eq!(
        names,
        [
            "lighting/day.06.00.probes",
            "lighting/day.12.00.probes",
            "lighting/day.18.00.probes",
        ],
        "named by the hour, in the day's order, with `.probes` still last",
    );
    for volume in &baked {
        assert!(
            volume.path.is_file(),
            "{} was written",
            volume.path.display()
        );
        assert!(volume.hour.is_some(), "a keyframe knows its hour");
    }
    // The name the scene wrote is never written for a keyframed volume: there is no one hour
    // it could hold.
    assert!(!dir.join("lighting/day.probes").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn noon_is_brighter_than_six_in_the_morning() {
    let dir = scratch("brightness");
    let level = write_level(&dir);

    let baked = bake_scene_file(&level).unwrap();
    let at = |hour: f32| {
        baked
            .iter()
            .find(|volume| volume.hour == Some(hour))
            .unwrap_or_else(|| panic!("a keyframe at {hour}"))
    };
    let (morning, noon, evening) = (
        brightness(&at(6.0).data),
        brightness(&at(12.0).data),
        brightness(&at(18.0).data),
    );
    assert!(
        noon > morning * 1.5,
        "the summer sun is 68 degrees up at noon and 13 at six: {noon} against {morning}",
    );
    // Six in the morning and six in the evening are the same elevation either side of noon, so
    // a flat grey floor bounces about the same light at both. That the two differ at all is
    // the azimuth, and that they differ little is the check that the hour, not the file name,
    // is what moved the sun.
    assert!(
        (morning - evening).abs() < morning * 0.2,
        "mirrored about noon: {morning} against {evening}",
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn two_bakes_of_a_day_are_byte_identical() {
    let dir = scratch("determinism");
    let level = write_level(&dir);

    let read_all = || -> Vec<(PathBuf, Vec<u8>)> {
        let baked = bake_scene_file(&level).unwrap();
        baked
            .iter()
            .map(|volume| {
                (
                    volume.path.clone(),
                    std::fs::read(&volume.path).expect("written"),
                )
            })
            .collect()
    };
    assert_eq!(
        read_all(),
        read_all(),
        "a bake repeats, keyframe by keyframe"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scene_without_hours_bakes_the_one_file_it_always_did() {
    let dir = scratch("still");
    let level = dir.join("level.ron");
    std::fs::write(&level, LEVEL.replace(", times: [6.0, 12.0, 18.0],", ",")).unwrap();

    let baked = bake_scene_file(&level).unwrap();
    assert_eq!(baked.len(), 1);
    assert_eq!(baked[0].hour, None);
    assert_eq!(baked[0].path, dir.join("lighting/day.probes"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_keyframe_hour_comes_back_out_of_its_file_name() {
    let desc = LightProbesDesc {
        file: "lighting/yard.probes".into(),
        times: vec![6.0, 13.5, 24.25, -1.0, 6.004],
        ..Default::default()
    };
    // Wrapped into the day, quantized, sorted and deduplicated: 24.25 is a quarter past
    // midnight, -1.0 is eleven at night, and 6.004 is six o'clock to the nearest 36 seconds.
    let hours = desc.keyframe_hours();
    assert_eq!(hours, [0.25, 6.0, 13.5, 23.0]);
    for hour in hours {
        let file = desc.keyframe_file(hour);
        let spelled = file
            .strip_prefix("lighting/yard.")
            .and_then(|rest| rest.strip_suffix(".probes"))
            .unwrap_or_else(|| panic!("`{file}` keeps the stem and the extension"));
        assert_eq!(parse_hour(spelled), Some(hour), "`{spelled}` round-trips");
    }
    assert_eq!(desc.keyframe_file(6.0), "lighting/yard.06.00.probes");
    assert_eq!(desc.keyframe_file(13.5), "lighting/yard.13.50.probes");
    assert_eq!(format_hour(23.999), "00.00", "a hair before midnight wraps");
    // A file with no extension still gets its hour.
    let bare = LightProbesDesc {
        file: "probes".into(),
        ..Default::default()
    };
    assert_eq!(bare.keyframe_file(9.0), "probes.09.00");
}

#[test]
fn the_sun_is_faded_out_below_the_horizon() {
    // Shining straight down (the sun overhead) is full strength; shining up (the sun under the
    // floor) is nothing at all, which is what keeps a midnight keyframe from being lit through
    // the ground.
    assert_eq!(horizon_fade(Vec3::NEG_Y), 1.0);
    assert_eq!(horizon_fade(Vec3::Y), 0.0);
    assert_eq!(horizon_fade(Vec3::X), 0.0, "exactly on the horizon");
    let dusk = SkyTime {
        hour: 21.0,
        latitude: 45.0,
        date: 172,
    };
    assert!(dusk.sun().y < 0.0, "the sun has set: {:?}", dusk.sun());
    assert_eq!(horizon_fade(-dusk.sun()), 0.0);
}
