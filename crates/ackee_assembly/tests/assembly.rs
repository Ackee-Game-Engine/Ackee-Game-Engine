//! What parts come to.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use ackee_assembly::livery::{Picture, Skin, bake};
use ackee_assembly::{Built, Input, Parts, Running, Use, hash, problems, sample, setup, wear};
use ackee_scene::assembly::{
    AssemblyDesc, AssemblyFile, FittedDesc, LimitsDesc, PartDesc, TuneDesc,
};
use ackee_scene::livery::LiveryDesc;
use ackee_scene::vehicle::VehicleDesc;
use ackee_scene::vehicle_dynamics::{AeroSurfaceDesc, DynamicsDesc};

fn read<T: AssemblyFile>(text: &str) -> T {
    T::parse(text, Path::new("a test")).unwrap()
}

fn parts(files: &[(&str, &str)]) -> Parts {
    (files.iter())
        .map(|(name, text)| ((*name).to_owned(), Arc::new(read::<PartDesc>(text))))
        .collect()
}

fn on(list: &[(&str, &str)]) -> AssemblyDesc {
    AssemblyDesc {
        parts: (list.iter())
            .map(|(place, part)| FittedDesc {
                place: (*place).into(),
                part: (*part).into(),
                ..FittedDesc::default()
            })
            .collect(),
        ..AssemblyDesc::default()
    }
}

fn tune(name: &str, value: f32) -> TuneDesc {
    TuneDesc {
        name: name.into(),
        value,
    }
}

fn car() -> Parts {
    parts(&[
        (
            "frame",
            r#"(kind: "frame", mass: 800, places: [
                (name: "engine", takes: ["engine"], at: (0, 0.2, -1), needed: true),
                (name: "wing", takes: ["wing"], at: (0, 1, 2)),
            ], tunes: {"front.spring": (20000, 60000)}, values: {"front.spring": Set(30000)})"#,
        ),
        (
            "engine",
            r#"(kind: "engine", mass: 200, centre: (0, 0.1, 0), places: [
                (name: "turbo", takes: ["turbo"]),
            ], values: {"engine.bore": Set(0.086), "engine.stroke": Set(0.086),
                "engine.compression": Set(10.5), "engine.limit": Set(7000), "price": Add(900)},
                tunes: {"engine.ignition": (-20, 5)},
                wear: Some((by: Work, life: 2, heat: 3, knock: 1,
                    worn: {"engine.output": Times(0.8)}, failed: {"engine.output": Times(0)})))"#,
        ),
        (
            "turbo",
            r#"(kind: "turbo", mass: 10, values: {"engine.boost": Add(0.7),
                "engine.octane": Add(5), "engine.charge_cooling": Set(0.7), "price": Add(600)})"#,
        ),
        (
            "wing",
            r#"(kind: "wing", mass: 8, values: {"vehicle.wing1": Set(9)})"#,
        ),
    ])
}

fn vehicle() -> VehicleDesc {
    let mut desc = VehicleDesc {
        dynamics: Some(DynamicsDesc::default()),
        ..VehicleDesc::default()
    };
    (desc.dynamics.as_mut().unwrap().aero.surfaces).push(AeroSurfaceDesc::default());
    desc
}

#[test]
fn parts_add_up_in_any_order() {
    let parts = car();
    let list = [
        ("", "frame"),
        ("engine", "engine"),
        ("engine/turbo", "turbo"),
        ("wing", "wing"),
    ];
    let one = Built::new(&on(&list), &parts, None);
    let mut turned = list;
    turned.reverse();
    let other = Built::new(&on(&turned), &parts, None);
    assert_eq!(one.values, other.values);
    assert_eq!(one.mass, 1018.0);
    assert_eq!(one.values["mass"], 1018.0);
    assert_eq!(one.values["price"], 1500.0);
    // The engine sits forward, the wing far back.
    assert!(one.centre.z < -0.1 && one.centre.y > 0.0, "{}", one.centre);
    assert_eq!(hash(&on(&list), &parts), hash(&on(&turned), &parts));
    assert_ne!(hash(&on(&list), &parts), hash(&on(&list[..3]), &parts));
}

#[test]
fn an_ordinary_engine_is_as_strong_as_one() {
    let parts = car();
    let plain = Built::new(&on(&[("", "frame"), ("engine", "engine")]), &parts, None);
    // Two litres, without a turbo.
    assert!((plain.values["engine.displacement"] - 0.002).abs() < 1e-4);
    let (torque, kilowatts) = (
        plain.values["engine.peak_torque"],
        plain.values["engine.peak_power"] / 1000.0,
    );
    assert!((170.0..230.0).contains(&torque), "{torque}");
    assert!((85.0..130.0).contains(&kilowatts), "{kilowatts}");
    // A turbo makes more of it, and it has the fuel for that.
    let list = [
        ("", "frame"),
        ("engine", "engine"),
        ("engine/turbo", "turbo"),
    ];
    let blown = Built::new(&on(&list), &parts, None);
    let more = blown.values["engine.peak_torque"] / torque;
    assert!((1.4..1.9).contains(&more), "{more}");
    let engine = blown.engine.as_ref().unwrap();
    let now = engine.run(4500.0, 1.0, 90.0, 20.0);
    assert!((now.boost - 0.7).abs() < 1e-3 && now.knock < 3.0, "{now:?}");
    // Poorer fuel knocks, and that costs torque.
    let mut poor = on(&list);
    poor.tuning.push(tune("engine.octane", 88.0));
    let poor = Built::new(&poor, &parts, None)
        .engine
        .unwrap()
        .run(4500.0, 1.0, 90.0, 20.0);
    assert!(
        poor.knock > 8.0 && poor.torque < now.torque * 0.9,
        "{poor:?}"
    );
    // Closed, it holds back.
    assert!(engine.run(5000.0, 0.0, 90.0, 20.0).torque < -10.0);
}

#[test]
fn an_engine_warms_to_its_thermostat_and_past_it_when_it_cannot_cool() {
    let parts = car();
    let built = Built::new(&on(&[("", "frame"), ("engine", "engine")]), &parts, None);
    let engine = built.engine.unwrap();
    let after = |throttle: f32, speed: f32, cooling: f32| {
        let mut engine = engine.clone();
        engine.cooling = cooling;
        let mut heat = 20.0;
        for _ in 0..1200 * 10 {
            let now = engine.run(5000.0, throttle, heat, 20.0);
            heat = engine.warm(heat, now.waste, speed, 20.0, 0.1);
        }
        heat
    };
    let easy = after(0.25, 30.0, engine.cooling);
    assert!((78.0..95.0).contains(&easy), "{easy}");
    let hard = after(1.0, 0.0, 60.0);
    assert!(hard > 200.0, "{hard}");
}

#[test]
fn a_vehicle_is_set_up_by_its_parts_and_put_back_without_them() {
    let parts = car();
    let mut desc = vehicle();
    let whole = on(&[("", "frame"), ("engine", "engine"), ("wing", "wing")]);
    let built = Built::new(&whole, &parts, Some(&mut desc));
    assert_eq!(setup::get(&desc, "front.spring"), Some(30_000.0));
    assert_eq!(setup::get(&desc, "rear.spring"), Some(35_000.0));
    assert_eq!(setup::get(&desc, "vehicle.wing1"), Some(9.0));
    assert_eq!(desc.engine.max_rpm, 7000.0);
    assert_eq!(built.values["vehicle.wing1"], 9.0);

    // Tuned, it is as far as the parts let it go.
    let mut tuned = whole.clone();
    tuned.tuning.push(tune("front.spring", 90_000.0));
    let mut desc = vehicle();
    Built::new(&tuned, &parts, Some(&mut desc));
    assert_eq!(setup::get(&desc, "front.spring"), Some(60_000.0));

    // What is about every axle comes before what is about one.
    let many = crate::parts(&[(
        "all",
        r#"(values: {"axle2.toe": Add(0.1), "axles.toe": Set(0.2), "vehicle.gears": Set(6),
            "vehicle.gear6": Set(0.7), "front.radius": Set(0.3)},
            files: {"axles.tyre": "a.tyre.ron", "rear.tyre": "b.tyre.ron"})"#,
    )]);
    let mut desc = vehicle();
    Built::new(&on(&[("", "all")]), &many, Some(&mut desc));
    assert_eq!(setup::get(&desc, "front.toe"), Some(0.2));
    assert!((setup::get(&desc, "rear.toe").unwrap() - 0.3).abs() < 1e-6);
    assert_eq!((desc.gears.len(), desc.gears[5]), (6, 0.7));
    assert_eq!((desc.wheels[0].radius, desc.wheels[2].radius), (0.3, 0.35));
    let axles = &desc.dynamics.as_ref().unwrap().axles;
    assert_eq!(
        (&axles[0].tyre[..], &axles[1].tyre[..]),
        ("a.tyre.ron", "b.tyre.ron")
    );
}

#[test]
fn what_is_wrong_is_said_with_where() {
    let parts = car();
    let limits: LimitsDesc = read(
        r#"(needs: ["wing"], most: {"engine": 1}, not: ["turbo"],
            values: {"mass": (0, 900), "engine.peak_power": (0, 1e9)})"#,
    );
    let mut desc = on(&[
        ("", "frame"),
        ("engine", "engine"),
        ("engine/turbo", "turbo"),
        ("roof", "wing"),
    ]);
    desc.tuning.push(tune("front.spring", 1e6));
    let wrong =
        |desc: &AssemblyDesc| problems(desc, &parts, &Built::new(desc, &parts, None), &limits);
    let all = wrong(&desc);
    for said in [
        "engine/turbo: `turbo` is not allowed",
        "roof: there is no such place for `wing`",
        "a `wing` is needed",
        "`front.spring` is tuned to 1000000, and goes from 20000 to 60000",
        "`mass` is 1010, and must be from 0 to 900",
    ] {
        assert!(all.iter().any(|line| line == said), "{said}: {all:#?}");
    }
    assert_eq!(all.len(), 5, "{all:#?}");
    let bare = problems(
        &on(&[("", "frame")]),
        &parts,
        &Built::new(&on(&[("", "frame")]), &parts, None),
        &LimitsDesc::default(),
    );
    assert_eq!(bare, ["engine: a part is needed here"]);
    let wrong_kind = on(&[("", "frame"), ("engine", "wing")]);
    let built = Built::new(&wrong_kind, &parts, None);
    let said = problems(&wrong_kind, &parts, &built, &LimitsDesc::default());
    assert_eq!(said, ["engine: `wing` is a `wing`, and `engine` goes here"]);
}

#[test]
fn work_wears_an_engine_until_it_gives_nothing() {
    let parts = car();
    let mut desc = on(&[("", "frame"), ("engine", "engine")]);
    let built = Built::new(&desc, &parts, None);
    let fresh = built.values["engine.peak_power"];
    let engine = built.engine.clone().unwrap();
    let used = |rpm: f32, throttle: f32, heat: f32| Use {
        seconds: 1800.0,
        distance: 0.0,
        running: engine.run(rpm, throttle, heat, 20.0),
        rpm,
        heat,
    };
    let after = |used: Use| {
        let mut desc = desc.clone();
        assert!(wear(&mut desc, &built, &parts, &used).is_empty());
        desc.parts[1].wear
    };
    let idle = after(used(900.0, 0.02, 90.0));
    let hard = after(used(6000.0, 1.0, 90.0));
    let (cool, hot) = (
        after(used(6000.0, 0.4, 90.0)),
        after(used(6000.0, 0.4, 130.0)),
    );
    assert!(
        idle < 0.01 && (0.2..0.3).contains(&hard) && hot > cool * 5.0,
        "{idle} {hard} {hot}"
    );

    desc.parts[1].wear = 0.5;
    let half = Built::new(&desc, &parts, None).values["engine.peak_power"];
    assert!((0.85..0.92).contains(&(half / fresh)), "{}", half / fresh);
    let gone = wear(
        &mut desc,
        &built,
        &parts,
        &Use {
            seconds: 1e5,
            ..used(6000.0, 1.0, 90.0)
        },
    );
    assert_eq!(gone, [1]);
    assert!(desc.parts[1].failed);
    assert_eq!(
        Built::new(&desc, &parts, None).values["engine.peak_power"],
        0.0
    );
}

#[test]
fn a_motor_has_the_torque_it_says() {
    let parts = parts(&[(
        "motor",
        r#"(values: {"engine.limit": Set(12000), "engine.output": Times(0.5)},
            curves: {"engine.torque": Set([(0, 300), (6000, 300), (12000, 150)])})"#,
    )]);
    let built = Built::new(&on(&[("", "motor")]), &parts, None);
    let engine = built.engine.as_ref().unwrap();
    assert_eq!(engine.run(3000.0, 1.0, 20.0, 20.0).torque, 150.0);
    assert_eq!(engine.holds_back(6000.0), 0.0);
}

#[test]
fn what_it_would_do_is_told_without_a_world() {
    let parts = car();
    let list = [("", "frame"), ("engine", "engine"), ("wing", "wing")];
    let mut desc = vehicle();
    let built = Built::new(&on(&list), &parts, Some(&mut desc));
    let input = Input {
        from: 1000.0,
        to: 7000.0,
        throttle: 1.0,
        heat: 90.0,
        air: 20.0,
        gear: 0,
    };
    let power = sample(&built, Some(&desc), "engine.power", &input, 61);
    assert_eq!(
        (power.len(), power[0][0], power[60][0]),
        (61, 1000.0, 7000.0)
    );
    let best = power.iter().map(|p| p[1]).fold(0.0, f32::max);
    assert!((best / built.values["engine.peak_power"] - 1.0).abs() < 0.02);
    let along = Input {
        from: 0.0,
        to: 70.0,
        ..input
    };
    let force = sample(&built, Some(&desc), "vehicle.force", &along, 15);
    assert!(
        force[0][1] > force[7][1] && force[7][1] > force[14][1],
        "{force:?}"
    );
    let drag = sample(&built, Some(&desc), "vehicle.drag", &along, 15);
    assert!(drag[0][1] == 0.0 && drag[14][1] > drag[7][1]);
    assert!(sample(&built, Some(&desc), "nothing", &along, 15).is_empty());
}

#[test]
fn files_that_make_no_sense_are_refused() {
    let bad = |text: &str| {
        PartDesc::parse(text, Path::new("x"))
            .unwrap_err()
            .to_string()
    };
    assert!(bad(r#"(places: [(name: "a"), (name: "a")])"#).contains("two places"));
    assert!(bad(r#"(places: [(name: "a/b")])"#).contains("without `/`"));
    assert!(bad(r#"(curves: {"c": Set([(1, 1), (1, 2)])})"#).contains("rising x"));
    assert!(bad(r#"(tunes: {"c": (2, 1)})"#).contains("least"));
    assert!(bad(r#"(wear: Some((life: 0)))"#).contains("life"));
    assert!(LiveryDesc::parse("(size: 300)", Path::new("x")).is_err());
}

type Square = ([[f32; 3]; 8], [[f32; 3]; 8], [[f32; 2]; 8], [u32; 12]);

/// A square of two metres, facing +Z, whose coordinates are cut in two halves that lie apart and the
/// second of them on its side.
fn cut_square() -> Square {
    let positions = [
        [-1.0, -1.0, 0.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0],
        [0.0, -1.0, 0.0],
        [1.0, -1.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
    ];
    let uvs = [
        [0.1, 0.9],
        [0.3, 0.9],
        [0.3, 0.5],
        [0.1, 0.5],
        [0.9, 0.3],
        [0.9, 0.1],
        [0.5, 0.1],
        [0.5, 0.3],
    ];
    let indices = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
    (positions, [[0.0, 0.0, 1.0]; 8], uvs, indices)
}

#[test]
fn a_decal_goes_across_a_seam_and_not_onto_what_faces_away() {
    let (positions, normals, uvs, indices) = cut_square();
    let skin = |normals| Skin {
        positions: &positions,
        normals,
        uvs: &uvs,
        indices: &indices,
    };
    // Red to the left of the middle, blue to the right.
    let picture = Picture::new(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255]).unwrap();
    let pictures = HashMap::from([("flag".to_owned(), Arc::new(picture))]);
    let desc: LiveryDesc = read(
        r#"(size: 256, paint: (color: (0, 1, 0)), layers: [(image: "flag", size: (1, 1, 1))])"#,
    );
    let at = |rows: &[u8], u: f32, v: f32| {
        let (x, y) = ((u * 256.0) as usize, (v * 256.0) as usize);
        [0, 1, 2].map(|c| rows[(y * 256 + x) * 4 + c])
    };
    let rows = bake(&desc, &[skin(&normals)], &pictures);
    // The middle of the left half, near the left edge of the decal; then that of the right.
    assert_eq!(at(&rows, 0.21, 0.7), [255, 0, 0]);
    assert_eq!(at(&rows, 0.7, 0.22), [0, 0, 255]);
    assert_eq!(at(&rows, 0.12, 0.7), [0, 255, 0]);
    assert_eq!(at(&rows, 0.7, 0.12), [0, 255, 0]);
    let away = [[0.0, 0.0, -1.0]; 8];
    assert_eq!(
        at(&bake(&desc, &[skin(&away)], &pictures), 0.21, 0.7),
        [0, 255, 0]
    );

    let flat: LiveryDesc = read(
        r#"(size: 256, layers: [(way: Flat, shape: Disc, color: (0, 0, 0, 1), at: (0.5, 0.5, 0), size: (0.2, 0.2, 1))])"#,
    );
    let rows = bake(&flat, &[], &pictures);
    assert_eq!(at(&rows, 0.5, 0.5), [0, 0, 0]);
    assert_ne!(at(&rows, 0.59, 0.59), [0, 0, 0]);
}

#[test]
fn an_idle_use_is_none() {
    assert_eq!(Use::default().running, Running::default());
}

/// `cargo test --release -p ackee_assembly how_long -- --ignored --nocapture`
#[test]
#[ignore = "a measurement"]
fn how_long_it_takes() {
    let parts = car();
    let all = on(&[
        ("", "frame"),
        ("engine", "engine"),
        ("engine/turbo", "turbo"),
        ("wing", "wing"),
    ]);
    let time = |times: u32, what: &mut dyn FnMut()| {
        let from = std::time::Instant::now();
        (0..times).for_each(|_| what());
        from.elapsed().as_secs_f64() * 1e6 / f64::from(times)
    };
    let mut desc = vehicle();
    let built = time(200, &mut || {
        std::hint::black_box(Built::new(&all, &parts, Some(&mut desc)));
    });
    println!("four parts on a vehicle: {built:.0} us");
    // A sheet of 20,000 triangles, and ten layers over all of it.
    let side = 101u32;
    let spot = |i: u32| [(i % side) as f32 / 100.0, (i / side) as f32 / 100.0];
    let uvs: Vec<[f32; 2]> = (0..side * side).map(spot).collect();
    let positions: Vec<[f32; 3]> = uvs.iter().map(|uv| [uv[0], uv[1], 0.0]).collect();
    let normals = vec![[0.0, 0.0, 1.0]; positions.len()];
    let indices: Vec<u32> = (0..100 * 100)
        .flat_map(|i| {
            let a = i / 100 * side + i % 100;
            [a, a + 1, a + side, a + 1, a + side + 1, a + side]
        })
        .collect();
    let skin = Skin {
        positions: &positions,
        normals: &normals,
        uvs: &uvs,
        indices: &indices,
    };
    for size in [512, 1024, 2048] {
        let layer = "(at: (0.5, 0.5, 0), size: (1, 1, 1), color: (1, 0, 0, 0.5)), ".repeat(10);
        let desc: LiveryDesc =
            ron::from_str(&format!("(size: {size}, layers: [{layer}])")).unwrap();
        let took = time(5, &mut || {
            std::hint::black_box(bake(&desc, &[skin], &HashMap::new()));
        });
        println!("a livery of {size}: {:.1} ms", took / 1000.0);
    }
}
