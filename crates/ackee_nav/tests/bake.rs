//! Whole bakes: floors over floors, tiles, rebakes, the file, and determinism.

mod common;

use ackee_nav::{AgentNav, NavData, NavWorld, QueryFilter, bake, format};
use common::*;
use glam::Vec3;

fn walk(data: &NavData, agent: usize) -> &ackee_nav::NavMesh {
    match &data.navs[agent] {
        AgentNav::Walk(mesh) => mesh,
        AgentNav::Fly(_) => panic!("agent {agent} flies"),
    }
}

fn world(data: NavData) -> NavWorld {
    let n = data.agents.len();
    NavWorld::new(data, vec![QueryFilter::default(); n], Vec::new())
}

#[test]
fn a_two_storey_building_bakes_to_two_floors_joined_by_the_stair() {
    let input = two_storey();
    let data = bake(&input, &two_storey_settings(48), &agents());
    let mesh = walk(&data, 0);
    // Both floors exist over the same ground.
    let under = mesh.floor_height(Vec3::new(-5.0, 0.5, 0.0), 1.0).unwrap();
    let over = mesh.floor_height(Vec3::new(-5.0, 3.2, 0.0), 1.0).unwrap();
    assert!(under.abs() < 0.25, "{under}");
    assert!((over - 3.0).abs() < 0.25, "{over}");
    // And a path from under the upper floor to straight above goes round by the stair.
    let nav = world(data);
    let path = nav
        .find_path(0, Vec3::new(-5.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    assert!(!path.partial);
    let pts: Vec<Vec3> = path.points.iter().map(|p| p.pos).collect();
    assert!(pts.iter().any(|p| p.x > 2.0 && p.z < -3.5), "{pts:?}");
    assert!((pts.last().unwrap().y - 3.0).abs() < 0.25);
    assert!(length(&pts) > 14.0);
}

#[test]
fn the_big_agent_does_not_fit_the_stair() {
    let input = two_storey();
    let nav = world(bake(&input, &two_storey_settings(48), &agents()));
    let path = nav
        .find_path(1, Vec3::new(-5.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    // It is snapped to the ground floor under the goal and cannot climb: partial or short.
    assert!(path.points.last().unwrap().pos.y < 0.5);
}

#[test]
fn many_tiles_bake_the_same_floor_as_one() {
    let input = two_storey();
    let agents = agents();
    let one = world(bake(&input, &two_storey_settings(256), &agents));
    let many = world(bake(&input, &two_storey_settings(16), &agents));
    assert_eq!(walk(&one.data, 0).tiles.len(), 1);
    assert!(walk(&many.data, 0).tiles.len() >= 9);
    let area = |mesh: &ackee_nav::NavMesh| -> f32 {
        let mut a = 0.0;
        for t in &mesh.tiles {
            for p in 0..t.polys.len() {
                let c: Vec<Vec3> = t.poly_verts(p).collect();
                for i in 1..c.len() - 1 {
                    let (u, v) = (c[i] - c[0], c[i + 1] - c[0]);
                    a += (u.x * v.z - u.z * v.x).abs() * 0.5;
                }
            }
        }
        a
    };
    let (a1, a2) = (area(walk(&one.data, 0)), area(walk(&many.data, 0)));
    assert!((a1 - a2).abs() / a1 < 0.05, "{a1} {a2}");
    for (from, to) in [
        (Vec3::new(-10.0, 0.0, 6.5), Vec3::new(10.0, 0.0, -6.5)),
        (Vec3::new(-5.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0)),
        (Vec3::new(10.0, 0.0, 6.0), Vec3::new(-8.0, 3.0, 4.0)),
    ] {
        let p1 = one.find_path(0, from, to).unwrap();
        let p2 = many.find_path(0, from, to).unwrap();
        assert!(!p1.partial && !p2.partial, "{from} -> {to}");
        let l1 = length(&p1.points.iter().map(|p| p.pos).collect::<Vec<_>>());
        let l2 = length(&p2.points.iter().map(|p| p.pos).collect::<Vec<_>>());
        assert!((l1 - l2).abs() / l1 < 0.05, "{from} -> {to}: {l1} {l2}");
    }
}

#[test]
fn a_straight_walk_across_tile_seams_stays_straight() {
    let mut input = ackee_nav::NavInput::default();
    ground(&mut input, -20.0, -4.0, 20.0, 4.0);
    let s = settings(Vec3::new(-20.0, -1.0, -4.0), Vec3::new(20.0, 4.0, 4.0), 12);
    let nav = world(bake(&input, &s, &agents()));
    let path = nav
        .find_path(0, Vec3::new(-18.0, 0.0, 0.3), Vec3::new(18.0, 0.0, 0.3))
        .unwrap();
    assert_eq!(path.points.len(), 2, "{:?}", path.points);
}

#[test]
fn rebaking_a_tile_opens_a_path_and_leaves_the_others_alone() {
    // A yard cut by a wall; the way round goes north past the ends of a divider.
    let mut input = ackee_nav::NavInput::default();
    ground(&mut input, -20.0, -12.0, 20.0, 12.0);
    input.add_box(Vec3::new(-18.0, 0.0, 2.0), Vec3::new(18.0, 3.0, 3.0)); // divider, open at both ends
    let wall_min = Vec3::new(-0.5, 0.0, -12.0);
    let wall_max = Vec3::new(0.5, 3.0, 2.0);
    let mut closed = input.clone();
    closed.add_box(wall_min, wall_max);
    let s = settings(
        Vec3::new(-20.0, -1.0, -12.0),
        Vec3::new(20.0, 5.0, 12.0),
        16,
    );
    let mut nav = world(bake(&closed, &s, &agents()));
    let (a, b) = (Vec3::new(-10.0, 0.0, -5.0), Vec3::new(10.0, 0.0, -5.0));
    let before = nav.find_path(0, a, b).unwrap();
    let before_len = length(&before.points.iter().map(|p| p.pos).collect::<Vec<_>>());
    assert!(!before.partial);
    assert!(before_len > 40.0, "{before_len}");
    let version = nav.version;
    let old_tiles = walk(&nav.data, 0).tiles.clone();

    nav.request_rebuild(wall_min, wall_max);
    let rebaked = nav.serve_requests(&input);
    assert!(rebaked > 0);
    let after = nav.find_path(0, a, b).unwrap();
    let after_len = length(&after.points.iter().map(|p| p.pos).collect::<Vec<_>>());
    assert!(!after.partial);
    assert!((after_len - 20.0).abs() < 0.5, "{after_len}");

    let mesh = walk(&nav.data, 0);
    let mut changed = 0;
    for (t, (old, new)) in old_tiles.iter().zip(&mesh.tiles).enumerate() {
        if mesh.versions[t] > version {
            changed += 1;
        } else {
            assert_eq!(old, new, "tile {t} was not asked for and changed");
        }
    }
    assert!(changed > 0 && changed < mesh.tiles.len());
    // The old path crossed the rebaked tiles; a path far away did not.
    let old_points: Vec<Vec3> = before.points.iter().map(|p| p.pos).collect();
    assert!(nav.path_stale(0, &old_points, version));
    let far = [Vec3::new(-18.0, 0.0, 8.0), Vec3::new(-14.0, 0.0, 8.0)];
    assert!(!nav.path_stale(0, &far, version));
}

#[test]
fn the_file_round_trips_to_the_same_bytes_and_paths() {
    let input = two_storey();
    let data = bake(&input, &two_storey_settings(24), &agents());
    let bytes = format::write(&data);
    let mut back = format::read(&bytes).unwrap();
    back.connect(&input);
    assert_eq!(format::write(&back), bytes);
    let (a, b) = (world(data), world(back));
    let (from, to) = (Vec3::new(-5.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0));
    assert_eq!(a.find_path(0, from, to), b.find_path(0, from, to));
    assert!(format::read(&bytes[..bytes.len() - 3]).is_err());
    assert!(format::read(b"not a navmesh").is_err());
}

/// The bake's hash for the two-storey fixture, printed for the thread-count test.
fn fixture_hash() -> u64 {
    bake(&two_storey(), &two_storey_settings(16), &agents()).hash()
}

#[test]
fn bake_hash_child() {
    // Run by `a_bake_is_the_same_on_one_thread_and_many` in a child process.
    if std::env::var("ACKEE_NAV_CHILD").is_ok() {
        println!("NAV_HASH={:016x}", fixture_hash());
    }
}

#[test]
fn a_bake_is_the_same_on_one_thread_and_many() {
    // `ACKEE_THREADS` is read once per process, so this re-runs the test binary with it set.
    let here = fixture_hash();
    assert_eq!(here, fixture_hash(), "two bakes in one process differ");
    let exe = std::env::current_exe().unwrap();
    for threads in ["1", "4"] {
        let out = std::process::Command::new(&exe)
            .args([
                "--exact",
                "bake_hash_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("ACKEE_NAV_CHILD", "1")
            .env("ACKEE_THREADS", threads)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text
            .lines()
            .find_map(|l| l.find("NAV_HASH=").map(|i| &l[i + 9..]))
            .unwrap_or_else(|| panic!("no hash from the child: {text}"));
        assert_eq!(
            u64::from_str_radix(&line.trim()[..16], 16).unwrap(),
            here,
            "with ACKEE_THREADS={threads}"
        );
    }
}

#[test]
fn golden_hashes() {
    // The baked bytes of the fixtures. A change here is a change to every scene's .nav file:
    // bump FORMAT_VERSION and update these on purpose, never to make a test pass.
    let two_storey = bake(&two_storey(), &two_storey_settings(16), &agents()).hash();
    let mut flat = ackee_nav::NavInput::default();
    ground(&mut flat, -10.0, -10.0, 10.0, 10.0);
    let flat = bake(
        &flat,
        &settings(
            Vec3::new(-10.0, -1.0, -10.0),
            Vec3::new(10.0, 4.0, 10.0),
            32,
        ),
        &agents(),
    )
    .hash();
    println!("two_storey {two_storey:#018x}, flat {flat:#018x}");
    assert_eq!(
        two_storey, GOLDEN_TWO_STOREY,
        "two_storey {two_storey:#018x}"
    );
    assert_eq!(flat, GOLDEN_FLAT, "flat {flat:#018x}");
}

const GOLDEN_TWO_STOREY: u64 = 0x6de8b6896f7950c0;
const GOLDEN_FLAT: u64 = 0x70e1504af9c50953;
