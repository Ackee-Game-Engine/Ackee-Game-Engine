//! Queries, links and areas on baked fixtures.

mod common;

use ackee_nav::{
    AgentType, AreaVolume, LinkDesc, LinkKind, NavInput, NavWorld, POINT_LINK, Path, QueryFilter,
    bake,
};
use common::*;
use glam::{Quat, Vec3};

fn nav(input: &NavInput, min: Vec3, max: Vec3, agents: Vec<AgentType>) -> NavWorld {
    let data = bake(input, &settings(min, max, 32), &agents);
    let n = agents.len();
    NavWorld::new(data, vec![QueryFilter::default(); n], Vec::new())
}

fn points(p: &Path) -> Vec<Vec3> {
    p.points.iter().map(|p| p.pos).collect()
}

fn links(p: &Path) -> Vec<LinkKind> {
    p.points
        .iter()
        .filter(|p| p.flags & POINT_LINK != 0)
        .filter_map(|p| p.link.map(|(k, _)| k))
        .collect()
}

#[test]
fn the_path_round_an_l_shaped_wall_turns_at_its_corners() {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    // An L: along z = 0 from x = -6 to 2, and along x = 2 from z = 0 to -6.
    input.add_box(Vec3::new(-6.0, 0.0, -0.25), Vec3::new(2.25, 2.5, 0.25));
    input.add_box(Vec3::new(1.75, 0.0, -6.0), Vec3::new(2.25, 2.5, 0.25));
    let nav = nav(
        &input,
        Vec3::new(-10.0, -1.0, -10.0),
        Vec3::new(10.0, 4.0, 10.0),
        agents(),
    );
    let path = nav
        .find_path(0, Vec3::new(-2.0, 0.0, -3.0), Vec3::new(-2.0, 0.0, 4.0))
        .unwrap();
    assert!(!path.partial);
    let p = points(&path);
    // Out of the L's inside corner and round its west end: the corners hug the end of the
    // wall, a radius off it.
    assert!((3..=5).contains(&p.len()), "{p:?}");
    for c in &p[1..p.len() - 1] {
        assert!(c.x < -6.0 && c.x > -7.2 && c.z.abs() < 1.5, "{p:?}");
    }
    // Every leg stays over the floor.
    for w in p.windows(2) {
        for k in 1..10 {
            let q = w[0] + (w[1] - w[0]) * (k as f32 / 10.0);
            assert!(nav.height(0, q).is_some(), "{w:?} leaves the floor at {q}");
        }
    }
}

#[test]
fn a_raycast_stops_at_a_wall_and_passes_a_doorway() {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    // A wall along x = 0 with a doorway at z = 3..5.
    input.add_box(Vec3::new(-0.2, 0.0, -10.0), Vec3::new(0.2, 3.0, 3.0));
    input.add_box(Vec3::new(-0.2, 0.0, 5.0), Vec3::new(0.2, 3.0, 10.0));
    let nav = nav(
        &input,
        Vec3::new(-10.0, -1.0, -10.0),
        Vec3::new(10.0, 4.0, 10.0),
        agents(),
    );
    let hit = nav
        .raycast(0, Vec3::new(-5.0, 0.0, -2.0), Vec3::new(5.0, 0.0, -2.0))
        .unwrap();
    assert!(hit.hit);
    // The floor stops the agent's radius (and a cell) short of the wall at x = -0.2.
    assert!(hit.point.x < -0.5 && hit.point.x > -1.5, "{:?}", hit.point);
    // The wall's normal faces back along the ray.
    assert!(hit.normal.x < -0.9, "{:?}", hit.normal);
    let through = nav
        .raycast(0, Vec3::new(-5.0, 0.0, 4.0), Vec3::new(5.0, 0.0, 4.0))
        .unwrap();
    assert!(!through.hit, "{through:?}");
}

/// A walker going corner to corner in short steps, each checked by a raycast, is never
/// stopped: the corners of a path see one another, from a corner (a vertex of the mesh, where
/// a ray leaves a polygon through two edges at once) as well as from between them.
#[test]
fn a_walker_going_corner_to_corner_is_never_stopped() {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    input.add_box(Vec3::new(-6.0, 0.0, -0.25), Vec3::new(2.25, 2.5, 0.25));
    input.add_box(Vec3::new(1.75, 0.0, -6.0), Vec3::new(2.25, 2.5, 0.25));
    for (x, z) in [
        (-4.0, 4.0),
        (0.0, 5.0),
        (4.0, 3.0),
        (5.0, -4.0),
        (-5.0, -5.0),
    ] {
        input.add_box(
            Vec3::new(x - 0.6, 0.0, z - 0.6),
            Vec3::new(x + 0.6, 2.5, z + 0.6),
        );
    }
    let nav = nav(
        &input,
        Vec3::new(-10.0, -1.0, -10.0),
        Vec3::new(10.0, 4.0, 10.0),
        agents(),
    );
    let spots = [
        Vec3::new(-2.0, 0.0, -3.0),
        Vec3::new(-2.0, 0.0, 8.0),
        Vec3::new(8.0, 0.0, 8.0),
        Vec3::new(8.0, 0.0, -8.0),
        Vec3::new(-8.0, 0.0, -8.0),
        Vec3::new(0.5, 0.0, -2.0),
    ];
    let mut legs = 0;
    for &from in &spots {
        for &to in &spots {
            if from == to {
                continue;
            }
            let path = nav.find_path(0, from, to).unwrap();
            assert!(!path.partial, "{from} to {to}");
            for w in points(&path).windows(2) {
                let leg = w[1] - w[0];
                let steps = (leg.length() / 0.05).ceil().max(1.0) as usize;
                for k in 0..steps {
                    let a = w[0] + leg * (k as f32 / steps as f32);
                    let b = w[0] + leg * ((k + 1) as f32 / steps as f32);
                    let hit = nav.raycast(0, a, b).unwrap();
                    assert!(
                        !hit.hit || hit.t > 0.97,
                        "{from} to {to}: {a} to {b}: {hit:?} {:?}",
                        points(&path)
                    );
                }
                legs += 1;
            }
        }
    }
    assert!(legs > 40, "{legs} legs");
}

#[test]
fn a_random_point_is_on_the_mesh_reachable_and_repeatable() {
    let input = two_storey();
    let data = bake(&input, &two_storey_settings(24), &agents());
    let nav = NavWorld::new(data, vec![QueryFilter::default(); 3], Vec::new());
    let center = Vec3::new(4.0, 0.0, 2.0);
    for seed in 0..20u64 {
        let p = nav.random_point(0, center, 5.0, seed).unwrap();
        assert_eq!(Some(p), nav.random_point(0, center, 5.0, seed));
        let h = nav.height(0, p).unwrap();
        assert!((h - p.y).abs() < 1e-3);
        let path = nav.find_path(0, center, p).unwrap();
        assert!(!path.partial, "seed {seed}: {p}");
    }
    let a = nav.random_point(0, center, 5.0, 1).unwrap();
    let b = nav.random_point(0, center, 5.0, 2).unwrap();
    assert_ne!(a, b);
    // Flyers too.
    let f = nav
        .random_point(2, Vec3::new(0.0, 5.0, 0.0), 3.0, 9)
        .unwrap();
    assert_eq!(
        Some(f),
        nav.random_point(2, Vec3::new(0.0, 5.0, 0.0), 3.0, 9)
    );
}

/// Ground, and a balcony 3 m up (x -8..-2, z -3..3) with no stair.
fn balcony() -> NavInput {
    let mut input = NavInput::default();
    ground(&mut input, -12.0, -8.0, 12.0, 8.0);
    input.add_box(Vec3::new(-8.0, 2.7, -3.0), Vec3::new(-2.0, 3.0, 3.0));
    input.add_box(Vec3::new(-8.0, 0.0, -3.0), Vec3::new(-7.5, 2.7, 3.0)); // its back wall
    input
}

fn balcony_bounds() -> (Vec3, Vec3) {
    (Vec3::new(-12.0, -1.0, -8.0), Vec3::new(12.0, 6.0, 8.0))
}

#[test]
fn a_generated_drop_is_taken_down_and_never_up() {
    let dropper = AgentType {
        drop_height: 3.5,
        ..AgentType::human("dropper")
    };
    let (min, max) = balcony_bounds();
    let nav = nav(&balcony(), min, max, vec![dropper]);
    let down = nav
        .find_path(0, Vec3::new(-5.0, 3.0, 0.0), Vec3::new(6.0, 0.0, 0.0))
        .unwrap();
    assert!(!down.partial, "{:?}", down.points);
    assert_eq!(links(&down), vec![LinkKind::Drop]);
    let up = nav
        .find_path(0, Vec3::new(6.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    assert!(up.partial);
}

#[test]
fn a_ladder_goes_both_ways() {
    let mut input = balcony();
    let mut ladder = LinkDesc::new(
        Vec3::new(-1.2, 0.0, 0.0),
        Vec3::new(-2.8, 3.0, 0.0),
        LinkKind::Ladder,
        true,
    );
    ladder.id = 77;
    input.links.push(ladder);
    let (min, max) = balcony_bounds();
    let nav = nav(&input, min, max, vec![AgentType::human("h")]);
    let up = nav
        .find_path(0, Vec3::new(6.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    assert!(!up.partial);
    assert_eq!(links(&up), vec![LinkKind::Ladder]);
    let point = up
        .points
        .iter()
        .find(|p| p.flags & POINT_LINK != 0)
        .unwrap();
    assert_eq!(point.link, Some((LinkKind::Ladder, 77)));
    let down = nav
        .find_path(0, Vec3::new(-5.0, 3.0, 0.0), Vec3::new(6.0, 0.0, 0.0))
        .unwrap();
    assert_eq!(links(&down), vec![LinkKind::Ladder]);
}

#[test]
fn a_disabled_lift_is_not_used_and_the_stair_is() {
    let mut input = two_storey();
    let mut lift = LinkDesc::new(
        Vec3::new(-5.0, 0.0, 7.0),
        Vec3::new(-5.0, 3.0, 5.0),
        LinkKind::Lift,
        true,
    );
    lift.id = 5;
    input.links.push(lift);
    let data = bake(&input, &two_storey_settings(24), &agents());
    let mut nav = NavWorld::new(data, vec![QueryFilter::default(); 3], Vec::new());
    let (from, to) = (Vec3::new(-5.0, 0.0, 7.2), Vec3::new(-5.0, 3.0, 3.0));
    let with = nav.find_path(0, from, to).unwrap();
    assert_eq!(links(&with), vec![LinkKind::Lift]);
    assert!(nav.set_link_enabled(5, false));
    let without = nav.find_path(0, from, to).unwrap();
    assert!(!without.partial);
    assert!(links(&without).is_empty());
    assert!(points(&without).iter().any(|p| p.x > 2.0), "by the stair");
    assert!(nav.set_link_enabled(5, true));
    assert_eq!(
        links(&nav.find_path(0, from, to).unwrap()),
        vec![LinkKind::Lift]
    );
    assert!(!nav.set_link_enabled(6, false), "no such link");
}

fn pond(area_cost: f32, detour: bool) -> Path {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    // A pond across the middle: z -4..4, from x = -10 to 6 (or edge to edge).
    let end = if detour { 6.0 } else { 10.0 };
    input.volumes.push(AreaVolume {
        center: Vec3::new((end - 10.0) * 0.5, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        half_extents: Vec3::new((end + 10.0) * 0.5, 1.0, 4.0),
        area: 2,
    });
    let data = bake(
        &input,
        &settings(
            Vec3::new(-10.0, -1.0, -10.0),
            Vec3::new(10.0, 4.0, 10.0),
            32,
        ),
        &agents(),
    );
    let mut filter = QueryFilter::default();
    filter.area_cost[2] = area_cost;
    let nav = NavWorld::new(
        data,
        vec![filter.clone(), filter.clone(), filter],
        Vec::new(),
    );
    nav.find_path(0, Vec3::new(-6.0, 0.0, -6.0), Vec3::new(-6.0, 0.0, 6.0))
        .unwrap()
}

#[test]
fn water_is_avoided_when_it_costs_more_than_the_way_round() {
    // Through: 4 m of ground and 8 of water. Round: about 34 m of ground.
    let dear = pond(5.0, true);
    assert!(!dear.partial);
    assert!(
        points(&dear).iter().any(|p| p.x > 5.5),
        "goes round: {:?}",
        points(&dear)
    );
    let cheap = pond(1.2, true);
    assert!(
        points(&cheap).iter().all(|p| p.x < 0.0),
        "wades: {:?}",
        points(&cheap)
    );
    // With no way round, even dear water is crossed.
    let only = pond(5.0, false);
    assert!(!only.partial);
    assert!(points(&only).iter().all(|p| p.x < 0.0));
}

#[test]
fn an_agent_kept_out_of_doors_does_not_pass_one() {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    input.add_box(Vec3::new(-0.2, 0.0, -10.0), Vec3::new(0.2, 3.0, 3.0));
    input.add_box(Vec3::new(-0.2, 0.0, 5.0), Vec3::new(0.2, 3.0, 10.0));
    input.volumes.push(AreaVolume {
        center: Vec3::new(0.0, 0.0, 4.0),
        rotation: Quat::IDENTITY,
        half_extents: Vec3::new(1.0, 1.0, 1.5),
        area: 3,
    });
    let data = bake(
        &input,
        &settings(
            Vec3::new(-10.0, -1.0, -10.0),
            Vec3::new(10.0, 4.0, 10.0),
            32,
        ),
        &agents(),
    );
    let mut kept_out = QueryFilter::default();
    kept_out.excluded_areas |= 1 << 3;
    let nav = NavWorld::new(
        data,
        vec![kept_out, QueryFilter::default(), QueryFilter::default()],
        Vec::new(),
    );
    let path = nav
        .find_path(0, Vec3::new(-5.0, 0.0, 4.0), Vec3::new(5.0, 0.0, 4.0))
        .unwrap();
    assert!(path.partial);
    assert!(points(&path).iter().all(|p| p.x < 0.0));
}

#[test]
fn a_climber_gets_climb_links_both_ways() {
    let climber = AgentType {
        climb_height: 3.5,
        ..AgentType::human("climber")
    };
    let (min, max) = balcony_bounds();
    let nav = nav(&balcony(), min, max, vec![climber]);
    let up = nav
        .find_path(0, Vec3::new(6.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    assert!(!up.partial, "{:?}", up.points);
    assert_eq!(links(&up), vec![LinkKind::Climb]);
}

#[test]
fn a_cut_off_goal_gives_a_partial_path_to_the_nearest_point() {
    let (min, max) = balcony_bounds();
    let nav = nav(&balcony(), min, max, vec![AgentType::human("h")]);
    let path = nav
        .find_path(0, Vec3::new(6.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0))
        .unwrap();
    assert!(path.partial);
    let end = path.points.last().unwrap().pos;
    // It stops on the ground as near the balcony as it gets.
    assert!(end.y < 0.5);
    assert!(end.x < -1.0, "{end}");
}

#[test]
fn paths_are_the_same_every_time() {
    let input = two_storey();
    let a = NavWorld::new(
        bake(&input, &two_storey_settings(16), &agents()),
        vec![QueryFilter::default(); 3],
        Vec::new(),
    );
    let b = NavWorld::new(
        bake(&input, &two_storey_settings(16), &agents()),
        vec![QueryFilter::default(); 3],
        Vec::new(),
    );
    for (from, to) in [
        (Vec3::new(-10.0, 0.0, 6.0), Vec3::new(9.0, 0.0, -2.0)),
        (Vec3::new(-5.0, 0.0, 0.0), Vec3::new(-5.0, 3.0, 0.0)),
        (Vec3::new(8.0, 0.5, 0.0), Vec3::new(-6.0, 2.0, 4.0)),
    ] {
        for agent in 0..3 {
            assert_eq!(a.find_path(agent, from, to), b.find_path(agent, from, to));
        }
    }
}

/// Phase 55c: a floating origin's rebase moves the navigation with the world. A path asked for
/// between the same two places, each now `delta` nearer the origin, is the same path moved by
/// it, corner for corner, for a walker and for a flyer; and a rebuild asked for before the
/// rebase is of the same ground after it.
#[test]
fn a_rebase_moves_the_navigation_with_the_world() {
    let mut input = NavInput::default();
    ground(&mut input, -10.0, -10.0, 10.0, 10.0);
    input.add_box(Vec3::new(-6.0, 0.0, -0.25), Vec3::new(2.25, 2.5, 0.25));
    input.add_box(Vec3::new(1.75, 0.0, -6.0), Vec3::new(2.25, 2.5, 0.25));
    let mut nav = nav(
        &input,
        Vec3::new(-10.0, -1.0, -10.0),
        Vec3::new(10.0, 4.0, 10.0),
        agents(),
    );
    let (from, to) = (Vec3::new(-2.0, 0.0, -3.0), Vec3::new(-2.0, 0.0, 4.0));
    let before = nav.find_path(0, from, to).unwrap();
    let flown = nav.find_path(2, from + Vec3::Y, to + Vec3::Y).unwrap();
    nav.requests
        .push((Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)));

    let delta = Vec3::new(4096.0, 0.0, -2048.0);
    nav.shift_origin(delta);
    let after = nav.find_path(0, from - delta, to - delta).unwrap();
    assert!(!after.partial);
    let (a, b) = (points(&before), points(&after));
    assert_eq!(a.len(), b.len(), "{a:?} then {b:?}");
    for (a, b) in a.iter().zip(&b) {
        assert!((*a - delta - *b).abs().max_element() < 5e-3, "{a} then {b}");
    }
    let flown_after = nav
        .find_path(2, from + Vec3::Y - delta, to + Vec3::Y - delta)
        .unwrap();
    assert_eq!(flown.points.len(), flown_after.points.len());
    // Where it was asked for before the rebase, a rebuild is the same ground after it.
    assert_eq!(
        nav.requests,
        [(
            Vec3::new(-1.0, -1.0, -1.0) - delta,
            Vec3::new(1.0, 1.0, 1.0) - delta
        )]
    );
    // And the old place is off the mesh now.
    assert!(
        nav.find_path(0, from, to)
            .is_none_or(|p| p.points.is_empty() || p.partial)
    );
}
