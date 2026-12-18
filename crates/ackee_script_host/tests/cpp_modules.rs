//! End-to-end tests with real C++ modules (`test_modules/probe_cpp`), built with CMake.
//!
//! Skipped (with a message) when CMake or a C++20 compiler is unavailable, unless
//! `ACKEE_REQUIRE_CPP=1` is set, as it is in CI.

mod common;

use std::process::Command;

use ackee_ecs::World;
use ackee_reflect::PropertyValue;
use ackee_scene::Transform;
use ackee_script_host::{Language, ScriptHost};

use common::{module_path, probe_cpp_bin};

#[test]
fn cpp20_and_cpp23_modules_run_side_by_side() {
    let Some(bin) = probe_cpp_bin() else { return };
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, module_path(&bin, "probe_cpp20"))
        .unwrap();
    host.load_module(&mut world, module_path(&bin, "probe_cpp23"))
        .unwrap();

    let infos: Vec<_> = host.modules().map(|(_, info)| info.clone()).collect();
    assert_eq!(infos.len(), 2);
    assert!(infos.iter().all(|i| i.language == Language::Cpp));
    assert_eq!(infos[0].language_label(), "C++20");
    assert_ne!(
        infos[1].language_label(),
        "C++20",
        "second module is newer: {}",
        infos[1].language_label()
    );
    assert_eq!(
        host.type_names(),
        [
            "probe_cpp20.CppActor",
            "probe_cpp20.CppAgent",
            "probe_cpp20.CppAlarmWriter",
            "probe_cpp20.CppBolt",
            "probe_cpp20.CppBroadcaster",
            "probe_cpp20.CppCaller",
            "probe_cpp20.CppCartographer",
            "probe_cpp20.CppChoreographer",
            "probe_cpp20.CppChronicler",
            "probe_cpp20.CppCinematographer",
            "probe_cpp20.CppConcierge",
            "probe_cpp20.CppCouch",
            "probe_cpp20.CppCrowded",
            "probe_cpp20.CppCrowder",
            "probe_cpp20.CppDesigner",
            "probe_cpp20.CppDirector",
            "probe_cpp20.CppDiver",
            "probe_cpp20.CppFailsOnFrame",
            "probe_cpp20.CppFlipbook",
            "probe_cpp20.CppFollowUp",
            "probe_cpp20.CppForager",
            "probe_cpp20.CppForecaster",
            "probe_cpp20.CppGamer",
            "probe_cpp20.CppGroundskeeper",
            "probe_cpp20.CppGunner",
            "probe_cpp20.CppHandheld",
            "probe_cpp20.CppHeard",
            "probe_cpp20.CppInventory",
            "probe_cpp20.CppLayouts",
            "probe_cpp20.CppLifeline",
            "probe_cpp20.CppListener",
            "probe_cpp20.CppMechanic",
            "probe_cpp20.CppMedic",
            "probe_cpp20.CppMenus",
            "probe_cpp20.CppMixDesk",
            "probe_cpp20.CppMixer",
            "probe_cpp20.CppNavigator",
            "probe_cpp20.CppNetter",
            "probe_cpp20.CppNotifier",
            "probe_cpp20.CppObserver",
            "probe_cpp20.CppOperator",
            "probe_cpp20.CppPacer",
            "probe_cpp20.CppPainter",
            "probe_cpp20.CppParallel",
            "probe_cpp20.CppPassesQuietly",
            "probe_cpp20.CppPatient",
            "probe_cpp20.CppPlacard",
            "probe_cpp20.CppPlateau",
            "probe_cpp20.CppProbe",
            "probe_cpp20.CppPuppet",
            "probe_cpp20.CppQuartermaster",
            "probe_cpp20.CppRambler",
            "probe_cpp20.CppRanker",
            "probe_cpp20.CppReacher",
            "probe_cpp20.CppReferee",
            "probe_cpp20.CppRig",
            "probe_cpp20.CppRubble",
            "probe_cpp20.CppRuler",
            "probe_cpp20.CppScoper",
            "probe_cpp20.CppScreener",
            "probe_cpp20.CppScribe",
            "probe_cpp20.CppShipper",
            "probe_cpp20.CppShopper",
            "probe_cpp20.CppSketcher",
            "probe_cpp20.CppSkywatcher",
            "probe_cpp20.CppSparker",
            "probe_cpp20.CppStall",
            "probe_cpp20.CppSteward",
            "probe_cpp20.CppStorefront",
            "probe_cpp20.CppStreamer",
            "probe_cpp20.CppStrider",
            "probe_cpp20.CppSurveyor",
            "probe_cpp20.CppSynthesist",
            "probe_cpp20.CppThruster",
            "probe_cpp20.CppTimekeeper",
            "probe_cpp20.CppTypist",
            "probe_cpp20.CppWader",
            "probe_cpp20.CppWaiter",
            "probe_cpp20.CppWayfarer",
            "probe_cpp20.CppWeather",
            "probe_cpp20.CppWoodsman",
            "probe_cpp23.CppActor",
            "probe_cpp23.CppAgent",
            "probe_cpp23.CppAlarmWriter",
            "probe_cpp23.CppBolt",
            "probe_cpp23.CppBroadcaster",
            "probe_cpp23.CppCaller",
            "probe_cpp23.CppCartographer",
            "probe_cpp23.CppChoreographer",
            "probe_cpp23.CppChronicler",
            "probe_cpp23.CppCinematographer",
            "probe_cpp23.CppConcierge",
            "probe_cpp23.CppCouch",
            "probe_cpp23.CppCrowded",
            "probe_cpp23.CppCrowder",
            "probe_cpp23.CppDesigner",
            "probe_cpp23.CppDirector",
            "probe_cpp23.CppDiver",
            "probe_cpp23.CppFailsOnFrame",
            "probe_cpp23.CppFlipbook",
            "probe_cpp23.CppFollowUp",
            "probe_cpp23.CppForager",
            "probe_cpp23.CppForecaster",
            "probe_cpp23.CppGamer",
            "probe_cpp23.CppGroundskeeper",
            "probe_cpp23.CppGunner",
            "probe_cpp23.CppHandheld",
            "probe_cpp23.CppHeard",
            "probe_cpp23.CppInventory",
            "probe_cpp23.CppLayouts",
            "probe_cpp23.CppLifeline",
            "probe_cpp23.CppListener",
            "probe_cpp23.CppMechanic",
            "probe_cpp23.CppMedic",
            "probe_cpp23.CppMenus",
            "probe_cpp23.CppMixDesk",
            "probe_cpp23.CppMixer",
            "probe_cpp23.CppNavigator",
            "probe_cpp23.CppNetter",
            "probe_cpp23.CppNotifier",
            "probe_cpp23.CppObserver",
            "probe_cpp23.CppOperator",
            "probe_cpp23.CppPacer",
            "probe_cpp23.CppPainter",
            "probe_cpp23.CppParallel",
            "probe_cpp23.CppPassesQuietly",
            "probe_cpp23.CppPatient",
            "probe_cpp23.CppPlacard",
            "probe_cpp23.CppPlateau",
            "probe_cpp23.CppProbe",
            "probe_cpp23.CppPuppet",
            "probe_cpp23.CppQuartermaster",
            "probe_cpp23.CppRambler",
            "probe_cpp23.CppRanker",
            "probe_cpp23.CppReacher",
            "probe_cpp23.CppReferee",
            "probe_cpp23.CppRig",
            "probe_cpp23.CppRubble",
            "probe_cpp23.CppRuler",
            "probe_cpp23.CppScoper",
            "probe_cpp23.CppScreener",
            "probe_cpp23.CppScribe",
            "probe_cpp23.CppShipper",
            "probe_cpp23.CppShopper",
            "probe_cpp23.CppSketcher",
            "probe_cpp23.CppSkywatcher",
            "probe_cpp23.CppSparker",
            "probe_cpp23.CppStall",
            "probe_cpp23.CppSteward",
            "probe_cpp23.CppStorefront",
            "probe_cpp23.CppStreamer",
            "probe_cpp23.CppStrider",
            "probe_cpp23.CppSurveyor",
            "probe_cpp23.CppSynthesist",
            "probe_cpp23.CppThruster",
            "probe_cpp23.CppTimekeeper",
            "probe_cpp23.CppTypist",
            "probe_cpp23.CppWader",
            "probe_cpp23.CppWaiter",
            "probe_cpp23.CppWayfarer",
            "probe_cpp23.CppWeather",
            "probe_cpp23.CppWoodsman"
        ]
    );

    let e20 = world.spawn_bundle(Transform::default());
    let e23 = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, e20, "probe_cpp20.CppProbe")
        .unwrap();
    host.add_script(&mut world, e23, "probe_cpp23.CppProbe")
        .unwrap();
    for _ in 0..4 {
        host.update(&mut world, 0.25);
    }

    for (entity, name) in [(e20, "probe_cpp20.CppProbe"), (e23, "probe_cpp23.CppProbe")] {
        assert_eq!(
            host.get_property(&world, entity, name, "ticks"),
            Some(PropertyValue::I32(4)),
            "{name}"
        );
        let t = world.get::<Transform>(entity).unwrap().translation;
        assert_eq!(t.x, 100.0, "{name}: on_begin_play once");
        assert!((t.y - 1.0).abs() < 1e-5, "{name}: moved {t}");
    }
    let Some(PropertyValue::I64(v20)) =
        host.get_property(&world, e20, "probe_cpp20.CppProbe", "cplusplus")
    else {
        panic!("cplusplus property missing");
    };
    let Some(PropertyValue::I64(v23)) =
        host.get_property(&world, e23, "probe_cpp23.CppProbe", "cplusplus")
    else {
        panic!("cplusplus property missing");
    };
    assert_eq!(v20, 202002);
    assert!(v23 > 202002, "C++23 module reports __cplusplus {v23}");

    // Despawn runs on_end_play in C++, which spawns a marker via the engine API.
    assert!(host.despawn(&mut world, e23));
    assert!(
        world
            .query_ref::<&Transform>()
            .any(|t| t.translation.x == 777.0 && t.translation.y == 4.0)
    );
    host.unload_all(&mut world);
}

#[test]
fn cpp_fixed_ticks_and_hierarchy() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_rig(&mut host, &mut world, &format!("{target}.CppRig"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_physics_forces_queries_and_joints() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_thruster(&mut host, &mut world, &format!("{target}.CppThruster"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_ragdoll_control() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_puppet(&mut host, &mut world, &format!("{target}.CppPuppet"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_networking_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_net(&mut host, &mut world, &format!("{target}.CppNetter"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.14: a real character driven from C++ gameplay code, through the same scenario the
/// Rust probe runs (`characters_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_characters_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_character(&mut host, &mut world, &format!("{target}.CppActor"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.24 from C++ gameplay code, through the same check the Rust probe runs; and what the two
/// did is the same, to the bit: the same answers, the same features left on each foot and the
/// same pinned point read back.
#[test]
fn cpp_feet_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    let rust = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let run = common::check_feet(&mut host, &mut world, "probe_rust.Strider");
        host.unload_all(&mut world);
        run
    };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let cpp = common::check_feet(&mut host, &mut world, &format!("{target}.CppStrider"));
        assert_eq!(cpp.features, rust.features, "{target}");
        for ((name, a), (_, b)) in cpp.properties.iter().zip(&rust.properties) {
            match (a, b) {
                (PropertyValue::F32(a), PropertyValue::F32(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{target}.{name}")
                }
                _ => assert_eq!(a, b, "{target}.{name}"),
            }
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.15: the weather from C++ gameplay code, through the same scenario the Rust probe runs
/// (`weather_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_weather_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_weather(&mut host, &mut world, &format!("{target}.CppWeather"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.17: gamepads from C++ gameplay code, through the same scenario the Rust probe runs
/// (`pads_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_pads_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_pads(&mut host, &mut world, &format!("{target}.CppGamer"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.22 from C++ gameplay code, through the same check the Rust probe runs; and what the
/// two did is the same, to the bit: the same sounds, the same text drawn, the same debug lines
/// (boxes, spheres, capsules and arrows built by each SDK) and the same easing.
#[test]
fn cpp_front_of_house_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    let rust = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let run = common::check_front_of_house(&mut host, &mut world, "probe_rust.Concierge");
        host.unload_all(&mut world);
        run
    };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let cpp =
            common::check_front_of_house(&mut host, &mut world, &format!("{target}.CppConcierge"));
        assert_eq!(cpp.audio, rust.audio, "{target}");
        assert_eq!(cpp.canvas, rust.canvas, "{target}");
        let bits = |lines: &[ackee_scene::DebugLineRequest]| -> Vec<u32> {
            lines
                .iter()
                .flat_map(|line| line.from.iter().chain(&line.to).chain(&line.color))
                .map(|v| v.to_bits())
                .collect()
        };
        assert_eq!(
            bits(&cpp.lines),
            bits(&rust.lines),
            "{target}: debug lines to the bit"
        );
        assert_eq!(cpp.lines, rust.lines, "{target}");
        assert_eq!(cpp.properties, rust.properties, "{target}");
        assert_eq!(cpp.capture, rust.capture, "{target}");
        host.unload_all(&mut world);
    }
}

/// ABI 1.23 from C++ gameplay code, through the same check the Rust probe runs; and what the two
/// did is the same, to the bit: the same answers, the same clock left behind and the same
/// preloads asked for, in the same order.
#[test]
fn cpp_timekeeping_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    let rust = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let run = common::check_timekeeper(&mut host, &mut world, "probe_rust.Timekeeper");
        host.unload_all(&mut world);
        run
    };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let cpp =
            common::check_timekeeper(&mut host, &mut world, &format!("{target}.CppTimekeeper"));
        assert_eq!(cpp.paused, rust.paused, "{target}");
        assert_eq!(cpp.scale.to_bits(), rust.scale.to_bits(), "{target}");
        assert_eq!(cpp.requests, rust.requests, "{target}");
        for ((name, a), (_, b)) in cpp.properties.iter().zip(&rust.properties) {
            match (a, b) {
                (PropertyValue::F32(a), PropertyValue::F32(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{target}.{name}")
                }
                _ => assert_eq!(a, b, "{target}.{name}"),
            }
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.54: touch and the phone as a platform from C++ gameplay code, through the check the
/// Rust probe runs, and every number the two report the same to the bit.
#[test]
fn cpp_touch_and_the_phone_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    let rust = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let run = common::check_handheld(&mut host, &mut world, "probe_rust.Handheld");
        host.unload_all(&mut world);
        run
    };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let cpp = common::check_handheld(&mut host, &mut world, &format!("{target}.CppHandheld"));
        common::check_shopper(&mut host, &mut world, &format!("{target}.CppShopper"));
        assert_eq!(cpp.len(), rust.len(), "{target}");
        for ((name, a), (_, b)) in cpp.iter().zip(&rust) {
            match (a, b) {
                (PropertyValue::F32(a), PropertyValue::F32(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{target}.{name}")
                }
                _ => assert_eq!(a, b, "{target}.{name}"),
            }
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.57: a thermal sight from C++ gameplay code, through the check the Rust probe runs.
#[test]
fn cpp_a_thermal_view_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let type_name = format!("{target}.CppGunner");
        common::check_gunner(&mut host, &mut world, &type_name, false);
        if common::scope_world(&mut world) {
            common::check_gunner(&mut host, &mut world, &type_name, true);
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.58: filled triangles from C++ gameplay code, through the check the Rust probe runs.
#[test]
fn cpp_triangles_in_the_ui_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_sketcher(&mut host, &mut world, &format!("{target}.CppSketcher"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.57: joining a server, hosting and leaving from C++ gameplay code, through the check the
/// Rust probe runs.
#[test]
fn cpp_joining_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_caller(&mut host, &mut world, &format!("{target}.CppCaller"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.57: a painted tree told from the ground and felled from C++ gameplay code, through the
/// check the Rust probe runs.
#[test]
fn cpp_painted_trees_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_woodsman(&mut host, &mut world, &format!("{target}.CppWoodsman"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.55: a scope's lens from C++ gameplay code, through the check the Rust probe runs:
/// refused in a headless world, and shown and taken away where a Full-tier renderer draws it.
#[test]
fn cpp_a_scope_view_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let type_name = format!("{target}.CppScoper");
        common::check_scoper(&mut host, &mut world, &type_name, false);
        if common::scope_world(&mut world) {
            common::check_scoper(&mut host, &mut world, &type_name, true);
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.53: a navigation link's ends and the wall clock from C++ gameplay code, through the
/// check the Rust probe runs, and every number the two report the same to the bit.
#[test]
fn cpp_link_ends_and_the_clock_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    let rust = {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, common::probe_rust("a"))
            .unwrap();
        let run = common::check_chronicler(&mut host, &mut world, "probe_rust.Chronicler");
        host.unload_all(&mut world);
        run
    };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        let cpp =
            common::check_chronicler(&mut host, &mut world, &format!("{target}.CppChronicler"));
        assert_eq!(cpp.len(), rust.len(), "{target}");
        for ((name, a), (_, b)) in cpp.iter().zip(&rust) {
            match (a, b) {
                (PropertyValue::F32(a), PropertyValue::F32(b)) => {
                    assert_eq!(a.to_bits(), b.to_bits(), "{target}.{name}")
                }
                _ => assert_eq!(a, b, "{target}.{name}"),
            }
        }
        host.unload_all(&mut world);
    }
}

/// ABI 1.21: consent from C++ gameplay code, through the same check the Rust probe runs.
#[test]
fn cpp_consent_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_consent(&mut host, &mut world, &format!("{target}.CppSteward"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.20: the window's mode and the monitors from C++ gameplay code, through the same check
/// the Rust probe runs.
#[test]
fn cpp_display_modes_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_display(&mut host, &mut world, &format!("{target}.CppScreener"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.19: reverb on a bus from C++ gameplay code, through the same check the Rust probe
/// runs (`bus_reverb_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_bus_reverb_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_reverb(&mut host, &mut world, &format!("{target}.CppMixer"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.27: the mix, sound containers and music from C++ gameplay code, through the same
/// check the Rust probe runs (`heard_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_heard_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_heard(&mut host, &mut world, &format!("{target}.CppHeard"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.26: bus volumes, overlap queries and a crouch from C++ gameplay code, through the
/// same check the Rust probe runs (`shipshape_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_shipshape_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_shipshape(&mut host, &mut world, &format!("{target}.CppShipper"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.18: navigation from C++ gameplay code, through the same check the Rust probe runs
/// (`navigation_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_navigation_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_navigation(&mut host, &mut world, &format!("{target}.CppNavigator"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_terrain_queries_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_terrain(&mut host, &mut world, &format!("{target}.CppSurveyor"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_exceptions_are_contained() {
    let Some(bin) = probe_cpp_bin() else { return };
    let dir = common::scratch_dir("cpp_exceptions");
    let module = dir.join(format!("probe_cpp20{}", std::env::consts::DLL_SUFFIX));
    common::copy(&module_path(&bin, "probe_cpp20"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &module).unwrap();
    let good = world.spawn_bundle(Transform::default());
    let bad = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, good, "probe_cpp20.CppProbe")
        .unwrap();
    host.add_script(&mut world, bad, "probe_cpp20.CppProbe")
        .unwrap();
    host.set_property(
        &mut world,
        bad,
        "probe_cpp20.CppProbe",
        "throw_on_tick",
        PropertyValue::Bool(true),
    )
    .unwrap();

    host.update(&mut world, 1.0);
    host.update(&mut world, 1.0);
    assert_eq!(
        host.get_property(&world, good, "probe_cpp20.CppProbe", "ticks"),
        Some(PropertyValue::I32(2))
    );
    assert_eq!(
        world.get::<Transform>(bad).unwrap().translation.y,
        0.0,
        "throwing tick did not move"
    );
    assert!((world.get::<Transform>(good).unwrap().translation.y - 2.0).abs() < 1e-5);
    host.unload_all(&mut world);
}

#[test]
fn cpp_hot_reload_preserves_properties() {
    let Some(bin) = probe_cpp_bin() else { return };
    let dir = common::scratch_dir("cpp_hot_reload");
    let module = dir.join(format!("probe_cpp20{}", std::env::consts::DLL_SUFFIX));
    common::copy(&module_path(&bin, "probe_cpp20"), &module);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    let id = host.load_module(&mut world, &module).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "probe_cpp20.CppProbe")
        .unwrap();
    host.set_property(
        &mut world,
        entity,
        "probe_cpp20.CppProbe",
        "speed",
        PropertyValue::F32(3.0),
    )
    .unwrap();
    host.update(&mut world, 0.1);
    host.update(&mut world, 0.1);

    // "Rebuild": the variant-b library (same module name) replaces the file on disk.
    common::copy(&module_path(&bin, "probe_cpp20_b"), &module);
    let report = host.reload_module(&mut world, id).unwrap();
    assert_eq!(report.instances_migrated, 1);

    let name = "probe_cpp20.CppProbe";
    assert_eq!(
        host.get_property(&world, entity, name, "speed"),
        Some(PropertyValue::F32(3.0)),
        "kept, not 2.0"
    );
    assert_eq!(
        host.get_property(&world, entity, name, "ticks"),
        Some(PropertyValue::I32(2))
    );
    let y_before = world.get::<Transform>(entity).unwrap().translation.y;
    host.update(&mut world, 0.1);
    assert_eq!(
        host.get_property(&world, entity, name, "saw_variant_b"),
        Some(PropertyValue::Bool(true))
    );
    assert_eq!(
        host.get_property(&world, entity, name, "ticks"),
        Some(PropertyValue::I32(3))
    );
    let y_after = world.get::<Transform>(entity).unwrap().translation.y;
    assert!(
        (y_after - y_before - 3.0).abs() < 1e-4,
        "new code moves 10x: {y_before} -> {y_after}"
    );
    host.unload_all(&mut world);
}

#[test]
fn spinner_samples_share_behaviour() {
    let Some(_) = probe_cpp_bin() else { return };
    // Build the C++ sample the way `ackee build` does, and the Rust sample with cargo.
    let root = common::workspace_root();
    let cpp_build = root.join("target/ackee-test-modules/spinner_cpp");
    // One CMake build of a directory at a time across processes (cargo-nextest runs each test as
    // a process of its own); whoever waited finds the build up to date.
    std::fs::create_dir_all(&cpp_build).unwrap();
    let lock = std::fs::File::create(cpp_build.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    let ok = |cmd: &mut Command| assert!(cmd.status().unwrap().success(), "{cmd:?} failed");
    ok(Command::new("cmake")
        .arg("-S")
        .arg(root.join("samples/spinner_cpp"))
        .arg("-B")
        .arg(&cpp_build));
    ok(Command::new("cmake")
        .arg("--build")
        .arg(&cpp_build)
        .args(["--config", "Debug"]));
    let rust_target = root.join("target/ackee-test-modules/spinner_rust");
    ok(Command::new(env!("CARGO"))
        .args(["build", "-p", "spinner_rust", "--target-dir"])
        .arg(&rust_target)
        .current_dir(&root));

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(
        &mut world,
        module_path(&cpp_build.join("bin"), "spinner_cpp"),
    )
    .unwrap();
    host.load_module(
        &mut world,
        rust_target
            .join("debug")
            .join(common::library_file_name("spinner_rust")),
    )
    .unwrap();

    let cpp = world.spawn_bundle(Transform::default());
    let rust = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, cpp, "spinner_cpp.Spinner")
        .unwrap();
    host.add_script(&mut world, rust, "spinner_rust.Spinner")
        .unwrap();
    for _ in 0..30 {
        host.update(&mut world, 1.0 / 30.0);
    }
    let a = world.get::<Transform>(cpp).unwrap();
    let b = world.get::<Transform>(rust).unwrap();
    assert!(
        a.rotation.abs_diff_eq(b.rotation, 1e-4),
        "same rotation: {:?} vs {:?}",
        a.rotation,
        b.rotation
    );
    assert!(
        (a.translation.y - b.translation.y).abs() < 1e-4,
        "same bob height"
    );
    let angle = a.rotation.to_axis_angle().1.to_degrees();
    assert!(
        (angle - 90.0).abs() < 0.1,
        "1 second at 90 deg/s, got {angle}"
    );
    host.unload_all(&mut world);
}

/// ABI 1.31: blackboards, behaviour trees, perception and queries from C++ gameplay code,
/// through the same check the Rust probe runs (`agents_from_gameplay_code`).
#[test]
fn cpp_agents_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_agents(&mut host, &mut world, &format!("{target}.CppAgent"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.38: a floating origin from C++ gameplay code, through the same check the Rust probe
/// runs (`world_origin_from_gameplay_code`).
#[test]
fn cpp_world_origin_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_world_origin(&mut host, &mut world, &format!("{target}.CppWayfarer"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.37: gameplay frameworks from C++ gameplay code, through the same check the Rust
/// probe runs (`frameworks_from_gameplay_code`).
#[test]
fn cpp_frameworks_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_frameworks(&mut host, &mut world, &format!("{target}.CppRuler"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.36: the weather over the world from C++ gameplay code, through the same check the
/// Rust probe runs (`weather_map_from_gameplay_code`).
#[test]
fn cpp_weather_map_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_weather_map(&mut host, &mut world, &format!("{target}.CppForecaster"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.35: water from C++ gameplay code, through the same check the Rust probe runs
/// (`water_from_gameplay_code`).
#[test]
fn cpp_water_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_water(&mut host, &mut world, &format!("{target}.CppDiver"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.34: procedural terrain from C++ gameplay code, through the same check the Rust probe
/// runs (`terrain_gen_from_gameplay_code`).
#[test]
fn cpp_terrain_gen_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_terrain_gen(&mut host, &mut world, &format!("{target}.CppForager"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.33: the sky from C++ gameplay code, through the same check the Rust probe runs
/// (`sky_from_gameplay_code`).
#[test]
fn cpp_sky_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_sky(&mut host, &mut world, &format!("{target}.CppSkywatcher"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.32: vehicles from C++ gameplay code, through the same check the Rust probe runs
/// (`vehicles_from_gameplay_code`).
#[test]
fn cpp_vehicles_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_vehicles(&mut host, &mut world, &format!("{target}.CppMechanic"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.50: DLC from C++ gameplay code, through the same check the Rust probe runs
/// (`dlc_from_gameplay_code`).
#[test]
fn cpp_dlc_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_dlc(&mut host, &mut world, &format!("{target}.CppStall"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.30: platform services from C++ gameplay code, through the same check the Rust probe
/// runs (`storefront_from_gameplay_code` in `rust_modules.rs`), and the module's tests.
#[test]
fn cpp_storefront_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        let id = host
            .load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_storefront(&mut host, &mut world, &format!("{target}.CppStorefront"));
        let (_, info) = host.modules().find(|(m, _)| *m == id).unwrap();
        let tests: Vec<(&str, String, u32)> = info
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.component.clone(), t.frames))
            .collect();
        assert_eq!(
            tests,
            [
                ("CppFailsOnFrame", format!("{target}.CppFailsOnFrame"), 30),
                ("CppPassesQuietly", format!("{target}.CppPassesQuietly"), 10),
            ]
        );
        host.unload_all(&mut world);
    }
}

/// ABI 1.29: additive scenes and scene changes from C++ gameplay code, through the same check
/// the Rust probe runs (`streaming_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_streaming_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_streaming(&mut host, &mut world, &format!("{target}.CppStreamer"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.28: sequences, property clips and montages from C++ gameplay code, through the same
/// check the Rust probe runs (`action_from_gameplay_code` in `rust_modules.rs`).
#[test]
fn cpp_action_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_action(&mut host, &mut world, &format!("{target}.CppDirector"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.41: local players and the pads' extras from C++ gameplay code, through the same check
/// the Rust probe runs (`players_from_gameplay_code`).
#[test]
fn cpp_players_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_players(&mut host, &mut world, &format!("{target}.CppCouch"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.48: a walking crowd's agents from C++ gameplay code, through the same check the Rust
/// probe runs (`crowd_agents_from_gameplay_code`).
#[test]
fn cpp_crowd_agents_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_crowd_agents(&mut host, &mut world, &format!("{target}.CppCrowder"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.47: required components and observers from C++ gameplay code, through the same check
/// the Rust probe runs (`reactivity_from_gameplay_code`).
#[test]
fn cpp_reactivity_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_reactivity(&mut host, &mut world, &format!("{target}.CppObserver"));
        common::check_requirements_end_with_modules(&mut host, &mut world);
    }
}

/// ABI 1.46: full-body IK from C++ gameplay code, through the same check the Rust probe runs
/// (`full_body_from_gameplay_code`).
#[test]
fn cpp_full_body_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_full_body(&mut host, &mut world, &format!("{target}.CppReacher"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.45: synths from C++ gameplay code, through the same check the Rust probe runs
/// (`synths_from_gameplay_code`).
#[test]
fn cpp_synths_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_synth(&mut host, &mut world, &format!("{target}.CppSynthesist"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.44: crowds and post effects from C++ gameplay code, through the same check the Rust
/// probe runs (`render_extras_from_gameplay_code`).
#[test]
fn cpp_render_extras_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_render_extras(&mut host, &mut world, &format!("{target}.CppCrowded"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.43: destruction and soft bodies from C++ gameplay code, through the same check the
/// Rust probe runs (`destruction_from_gameplay_code`).
#[test]
fn cpp_destruction_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_destruction(&mut host, &mut world, &format!("{target}.CppRubble"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.49: every call the phases since 1.44 left for one, from C++ gameplay code, through the
/// same check the Rust probe runs (`follow_ups_from_gameplay_code`).
#[test]
fn cpp_follow_ups_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_follow_ups(&mut host, &mut world, &format!("{target}.CppFollowUp"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.49 (Phase 66a): `ACKEE_REQUIRE` in C++, through the check the Rust module runs
/// (`declared_requirements_from_a_rust_module`).
#[test]
fn cpp_declared_requirements() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        common::check_declared_requirements(
            &module_path(&bin, target),
            target,
            ["CppPatient", "CppMedic", "CppWaiter"],
        );
    }
}

/// ABI 1.42: voice chat's controls and the connection's events from C++ gameplay code, through
/// the same check the Rust probe runs (`connection_from_gameplay_code`).
#[test]
fn cpp_connection_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_connection(&mut host, &mut world, &format!("{target}.CppLifeline"));
        host.unload_all(&mut world);
    }
}

/// The widget kit's scripted run from C++ (Phase 59f): the log and the draws the Rust run
/// makes (`widgets_run_a_script`).
#[test]
fn cpp_widgets_run_the_same() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_widgets(&mut host, &mut world, &format!("{target}.CppMenus"));
        host.unload_all(&mut world);
    }
}

/// A text field's editing from C++ (Phase 70d): the log and the draws the Rust session makes
/// (`typing_runs_a_script`).
#[test]
fn cpp_typing_runs_the_same() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_typing(&mut host, &mut world, &format!("{target}.CppTypist"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.40: UI and accessibility from C++ gameplay code, through the same check the Rust probe
/// runs (`ui_from_gameplay_code`).
#[test]
fn cpp_ui_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_ui(&mut host, &mut world, &format!("{target}.CppPlacard"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.39: 2D from C++ gameplay code, through the same check the Rust probe runs
/// (`two_d_from_gameplay_code`).
#[test]
fn cpp_two_d_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_two_d(&mut host, &mut world, &format!("{target}.CppPlateau"));
        host.unload_all(&mut world);
    }
}

/// Phase 59c on the GPU in both languages: the Rust probe's UI calls and both C++ probes' draw
/// the same pixels, with the world canvas tested against the scene's depth (part of it behind a
/// block) and drawn over it, which differ.
#[test]
fn rust_and_cpp_ui_draw_the_same_pixels() {
    let Some(bin) = probe_cpp_bin() else { return };
    let draw = |path: std::path::PathBuf, type_name: &str| {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, &path).unwrap();
        common::check_ui(&mut host, &mut world, type_name);
        let images = common::draw_ui(&mut world);
        host.unload_all(&mut world);
        images
    };
    let Some((tested, over)) = draw(common::probe_rust("a"), "probe_rust.Placard") else {
        return;
    };
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = std::path::PathBuf::from(dir);
        tested.save_png(dir.join("ui_tested.png")).unwrap();
        over.save_png(dir.join("ui_over.png")).unwrap();
    }
    assert_ne!(
        tested.rgba8, over.rgba8,
        "the block hides part of a tested canvas and none of an untested one"
    );
    for target in ["probe_cpp20", "probe_cpp23"] {
        let (cpp_tested, cpp_over) =
            draw(module_path(&bin, target), &format!("{target}.CppPlacard"))
                .expect("drawn once already");
        assert!(
            cpp_tested.rgba8 == tested.rgba8,
            "{target}: the tested canvas differs from Rust's"
        );
        assert!(
            cpp_over.rgba8 == over.rgba8,
            "{target}: the untested canvas differs from Rust's"
        );
    }
}

/// UI layouts (Phase 82) from C++: the engine's rectangles, the widget run and the screens the
/// Rust probe makes (`layouts_lay_out_the_same`).
#[test]
fn cpp_layouts_lay_out_the_same() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let type_name = format!("{target}.CppLayouts");
        for check in [
            common::check_layouts as fn(&mut ScriptHost, &mut World, &str),
            common::check_layout_draws,
            common::check_screens,
        ] {
            let mut world = World::new();
            let mut host = ScriptHost::new();
            host.load_module(&mut world, module_path(&bin, target))
                .unwrap();
            check(&mut host, &mut world, &type_name);
            host.unload_all(&mut world);
        }
    }
}

// ----- ABI 1.51 ------------------------------------------------------------------------------

/// ABI 1.51: 2D extras from C++ gameplay code, through the same check the Rust probe runs
/// (`two_d_extras_from_gameplay_code`).
#[test]
fn cpp_two_d_extras_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_two_d_extras(&mut host, &mut world, &format!("{target}.CppFlipbook"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: weather surfaces from C++ gameplay code, through the same check the Rust probe
/// runs (`weather_surfaces_from_gameplay_code`).
#[test]
fn cpp_weather_surfaces_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_weather_surfaces(&mut host, &mut world, &format!("{target}.CppWader"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: the far field from C++ gameplay code, through the same check the Rust probe runs
/// (`far_field_from_gameplay_code`).
#[test]
fn cpp_far_field_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_far_field(&mut host, &mut world, &format!("{target}.CppCartographer"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: material parameters on one entity from C++ gameplay code, through the same check
/// the Rust probe runs (`entity_materials_from_gameplay_code`).
#[test]
fn cpp_entity_materials_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_entity_materials(&mut host, &mut world, &format!("{target}.CppPainter"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: effects' data channels from C++ gameplay code, through the same check the Rust
/// probe runs (`fx_channels_from_gameplay_code`).
#[test]
fn cpp_fx_channels_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_fx_channels(&mut host, &mut world, &format!("{target}.CppSparker"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: text from C++ gameplay code, through the same check the Rust probe runs
/// (`text_extras_from_gameplay_code`).
#[test]
fn cpp_text_extras_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_text_extras(&mut host, &mut world, &format!("{target}.CppScribe"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: leaderboard rows, lobby search and the refusal from C++ gameplay code, through the
/// same check the Rust probe runs (`online_from_gameplay_code`): Phase 69b's C++ half.
#[test]
fn cpp_online_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_online(&mut host, &mut world, &format!("{target}.CppRanker"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: console variables and commands from C++ gameplay code, through the same check the
/// Rust probe runs (`instruments_from_gameplay_code`).
#[test]
fn cpp_instruments_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_instruments(&mut host, &mut world, &format!("{target}.CppOperator"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: the server calls and the replication field flags from C++ gameplay code, through
/// the same check the Rust probe runs (`servers_from_gameplay_code`).
#[test]
fn cpp_servers_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let path = module_path(&bin, target);
        let load = |app: &mut ackee_engine::App| {
            app.load_module(&path).unwrap();
        };
        common::check_servers(
            target,
            &load,
            common::ServersProbe::one(&format!("{target}.CppBroadcaster")),
        );
    }
}

/// ABI 1.51: the game rules from C++ gameplay code, through the same check the Rust probe runs
/// (`game_rules_from_gameplay_code`).
#[test]
fn cpp_game_rules_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_game_rules(&mut host, &mut world, &format!("{target}.CppReferee"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: the mix desk from C++ gameplay code, through the same check the Rust probe runs
/// (`mix_desk_from_gameplay_code`).
#[test]
fn cpp_mix_desk_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_mix_desk(&mut host, &mut world, &format!("{target}.CppMixDesk"));
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: splines from C++ gameplay code, through the same check the Rust probe runs
/// (`splines_from_gameplay_code`).
#[test]
fn cpp_splines_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_splines(&mut host, &mut world, &format!("{target}.CppRambler"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_animators_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_animators(&mut host, &mut world, &format!("{target}.CppChoreographer"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_procedural_volumes_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_procedural(&mut host, &mut world, &format!("{target}.CppGroundskeeper"));
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_prefab_spawned_with_values_has_them_when_it_begins_to_play() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_spawn_with(
            &mut host,
            &mut world,
            &format!("{target}.CppQuartermaster"),
            &format!("{target}.CppBolt"),
        );
        host.unload_all(&mut world);
    }
}

#[test]
fn cpp_cinematics_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_cinematics(
            &mut host,
            &mut world,
            &format!("{target}.CppCinematographer"),
        );
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: the UI designer from C++ gameplay code, C++20 and C++23: a layout read from the
/// assets and reloaded, and the engine's own layouts and screens drawing what the C++ SDK's
/// `Ui` and `Screens` draw. The Rust half is `ui_designer_from_gameplay_code`.
#[test]
fn cpp_ui_designer_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_ui_designer(
            &mut host,
            &mut world,
            &format!("{target}.CppDesigner"),
            target,
        );
        host.unload_all(&mut world);
    }
}

/// ABI 1.51: the window's low latency mode from C++ gameplay code (ADR 0126), C++20 and C++23,
/// through the same check the Rust probe runs (`low_latency_from_gameplay_code`).
#[test]
fn cpp_low_latency_from_gameplay_code() {
    let Some(bin) = probe_cpp_bin() else { return };
    for target in ["probe_cpp20", "probe_cpp23"] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module_path(&bin, target))
            .unwrap();
        common::check_low_latency(&mut host, &mut world, &format!("{target}.CppPacer"));
        host.unload_all(&mut world);
    }
}
