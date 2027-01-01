use ackee_core::math::Vec3;

use crate::*;

const STEP: f32 = 1.0 / 60.0;

fn lane(points: &[[f32; 2]], speed: f32) -> LaneDesc {
    LaneDesc {
        points: points.iter().map(|p| Vec3::new(p[0], 0.0, p[1])).collect(),
        width: 3.5,
        speed,
        kinds: 1,
        priority: 0,
    }
}

fn car(lane: LaneId, distance: f32) -> Car {
    Car::new(
        Driver {
            lane,
            distance,
            ..Driver::default()
        },
        7,
    )
}

fn sent(mut car: Car, lane: LaneId, distance: f32) -> Car {
    (car.driver.goal_lane, car.driver.goal_distance) = (lane, distance);
    car
}

fn run(traffic: &mut Traffic, cars: &mut [Car], seconds: f32) {
    for _ in 0..(seconds / STEP) as u32 {
        traffic.step(cars, STEP);
    }
}

/// Four roads meeting at the origin, two lanes each, every way through but back. Answers the
/// lanes in and out, east first and then clockwise.
fn crossroads(graph: &mut LaneGraph, long: f32) -> ([LaneId; 4], [LaneId; 4]) {
    let (mut into, mut out) = ([0; 4], [0; 4]);
    for (i, (into, out)) in into.iter_mut().zip(&mut out).enumerate() {
        let (x, z) = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][i];
        // To the right of the way each goes.
        let at = |d: f32, side: f32| [x * d - z * side, z * d + x * side];
        *into = graph
            .add(lane(&[at(long, -1.75), at(10.0, -1.75)], 14.0))
            .unwrap();
        *out = graph
            .add(lane(&[at(10.0, 1.75), at(long, 1.75)], 14.0))
            .unwrap();
    }
    for (i, &from) in into.iter().enumerate() {
        for (_, &to) in out.iter().enumerate().filter(|&(o, _)| o != i) {
            graph.connect(from, to, 8.0, 0).unwrap();
        }
    }
    (into, out)
}

#[test]
fn a_lane_is_found_and_measured() {
    let mut graph = LaneGraph::default();
    let bent = graph
        .add(lane(&[[0.0, 0.0], [100.0, 0.0], [100.0, 50.0]], 10.0))
        .unwrap();
    assert_eq!(graph.lane(bent).unwrap().length(), 150.0);
    let (at, way) = graph.lane(bent).unwrap().at(120.0);
    assert!(at.distance(Vec3::new(100.0, 0.0, 20.0)) < 1e-3);
    assert!(way.distance(Vec3::Z) < 1e-5);
    let place = graph
        .nearest(Vec3::new(40.0, 0.0, 3.0), None, 5.0, 1)
        .unwrap();
    assert_eq!(place.lane, bent);
    assert!((place.distance - 40.0).abs() < 1e-3);
    let near = Vec3::new(40.0, 0.0, 3.0);
    assert!(graph.nearest(near, None, 2.0, 1).is_none(), "too far");
    assert!(graph.nearest(near, None, 5.0, 2).is_none(), "not its kind");
    let back = Some(Vec3::NEG_X);
    assert!(graph.nearest(near, back, 5.0, 1).is_none(), "the wrong way");
    assert!(graph.nearest(near, None, 1e9, 1).is_some());
}

#[test]
fn lanes_that_are_no_lanes_are_refused() {
    let mut graph = LaneGraph::default();
    assert!(graph.add(lane(&[[0.0, 0.0]], 10.0)).is_none());
    assert!(graph.add(lane(&[[0.0, 0.0], [0.0, 0.0]], 10.0)).is_none());
    assert!(
        graph
            .add(lane(&[[0.0, 0.0], [f32::NAN, 0.0]], 10.0))
            .is_none()
    );
    assert!(graph.add(lane(&[[0.0, 0.0], [9.0, 0.0]], 0.0)).is_none());
    assert!(graph.is_empty());
}

#[test]
fn the_quickest_way_is_taken_and_not_the_shortest() {
    let mut graph = LaneGraph::default();
    let a = graph.add(lane(&[[0.0, 0.0], [10.0, 0.0]], 10.0)).unwrap();
    let slow = graph.add(lane(&[[10.0, 0.0], [110.0, 0.0]], 5.0)).unwrap();
    let quick = graph
        .add(lane(&[[10.0, 0.0], [60.0, 50.0], [110.0, 0.0]], 30.0))
        .unwrap();
    let b = graph
        .add(lane(&[[110.0, 0.0], [120.0, 0.0]], 10.0))
        .unwrap();
    for (from, to) in [(a, slow), (a, quick), (slow, b), (quick, b)] {
        graph.connect(from, to, 10.0, 0).unwrap();
    }
    let place = |lane, distance| Place { lane, distance };
    let (way, time) = graph.route(place(a, 0.0), place(b, 5.0), 1, &[]).unwrap();
    assert_eq!(way, [a, quick, b]);
    let expected = 1.0 + 2.0 * 50.0 * 2f32.sqrt() / 30.0 + 0.5;
    assert!((time - expected).abs() < 0.01, "{time} for {expected}");
    // Full of cars, the quick way is the slow one.
    let mut busy = vec![0.0; 8];
    busy[quick as usize] = 1.0;
    let fast = graph.route(place(a, 0.0), place(slow, 9.0), 1, &busy);
    assert_eq!(fast.unwrap().0, [a, slow]);
    assert!(graph.route(place(b, 0.0), place(a, 0.0), 1, &[]).is_none());
    graph.remove(quick);
    let (way, _) = graph.route(place(a, 0.0), place(b, 5.0), 1, &[]).unwrap();
    assert_eq!(way, [a, slow, b]);
}

#[test]
fn a_place_behind_is_reached_by_going_round() {
    let mut graph = LaneGraph::default();
    let a = graph.add(lane(&[[0.0, 0.0], [50.0, 0.0]], 10.0)).unwrap();
    let b = graph
        .add(lane(
            &[[50.0, 0.0], [50.0, 50.0], [0.0, 50.0], [0.0, 0.0]],
            10.0,
        ))
        .unwrap();
    graph.connect(a, b, 10.0, 0).unwrap();
    graph.connect(b, a, 10.0, 0).unwrap();
    let from = Place {
        lane: a,
        distance: 30.0,
    };
    let to = Place {
        lane: a,
        distance: 10.0,
    };
    let (way, time) = graph.route(from, to, 1, &[]).unwrap();
    assert_eq!(way, [a, b, a]);
    assert!((time - 18.0).abs() < 1e-3);
    let mut traffic = Traffic::new(graph);
    let mut cars = [sent(car(a, 30.0), a, 10.0)];
    run(&mut traffic, &mut cars, 40.0);
    assert_ne!(cars[0].driver.state & state::ARRIVED, 0);
    assert!((cars[0].driver.distance - 10.0).abs() < 1.0);
}

#[test]
fn a_queue_forms_behind_a_closed_lane_and_goes_when_it_opens() {
    let mut graph = LaneGraph::default();
    let a = graph.add(lane(&[[0.0, 0.0], [200.0, 0.0]], 14.0)).unwrap();
    let b = graph
        .add(lane(&[[200.0, 0.0], [600.0, 0.0]], 14.0))
        .unwrap();
    graph.connect(a, b, 14.0, 0).unwrap();
    graph.set_open(b, false);
    let mut traffic = Traffic::new(graph);
    let mut cars: Vec<Car> = (0..8)
        .map(|i| sent(car(a, 100.0 - 12.0 * i as f32), b, 300.0 - 10.0 * i as f32))
        .collect();
    run(&mut traffic, &mut cars, 40.0);
    assert_ne!(cars[0].driver.state & state::WAITING, 0);
    for pair in cars.windows(2) {
        let between = pair[0].driver.distance - pair[1].driver.distance - 4.5;
        assert!((1.0..4.0).contains(&between), "{between}");
        assert!(pair[1].driver.speed < 0.1);
    }
    let front = cars[0].driver.distance + 2.25;
    assert!((195.0..=200.0).contains(&front), "{front}");
    traffic.graph.set_open(b, true);
    run(&mut traffic, &mut cars, 90.0);
    for c in &cars {
        assert_ne!(c.driver.state & state::ARRIVED, 0, "{c:?}");
    }
}

/// Cars crossing from every side: none touches another, and all get through.
#[test]
fn a_junction_lets_everyone_through_one_after_another() {
    let mut graph = LaneGraph::default();
    let (into, out) = crossroads(&mut graph, 300.0);
    let mut traffic = Traffic::new(graph);
    let mut cars: Vec<Car> = (0..40)
        .map(|i| {
            let (from, to) = (i % 4, (i + 1 + (i / 4) % 3) % 4);
            let c = car(into[from], 250.0 - 12.0 * (i / 4) as f32);
            let mut c = sent(c, out[to], 280.0);
            c.driver.state |= state::PULLED_OVER;
            c
        })
        .collect();
    for _ in 0..(180.0 / STEP) as u32 {
        traffic.step(&mut cars, STEP);
        let at: Vec<Option<Vec3>> = (cars.iter())
            .map(|c| {
                let moving = c.driver.state & state::ARRIVED == 0;
                let lane = traffic.graph.lane(c.driver.lane)?;
                moving.then(|| lane.at(c.driver.distance).0)
            })
            .collect();
        for i in 0..at.len() {
            for j in 0..i {
                if let (Some(a), Some(b)) = (at[i], at[j]) {
                    assert!(a.distance(b) > 1.9, "{i} and {j} at {a} and {b}");
                }
            }
        }
    }
    let there = cars.iter().filter(|c| c.driver.state & state::ARRIVED != 0);
    assert_eq!(there.count(), cars.len());
}

#[test]
fn a_car_held_by_a_light_goes_when_it_opens_however_busy_the_junction() {
    let mut graph = LaneGraph::default();
    let (into, out) = crossroads(&mut graph, 400.0);
    let ways = graph.lane(into[0]).unwrap().next.clone();
    let mut traffic = Traffic::new(graph);
    let mut cars = vec![sent(car(into[0], 380.0), out[2], 100.0)];
    for i in 0..50 {
        let (from, to) = if i % 2 == 0 { (1, 3) } else { (3, 1) };
        let c = car(into[from], 385.0 - 9.0 * (i / 2) as f32);
        let mut c = sent(c, out[to], 380.0);
        c.driver.state |= state::PULLED_OVER;
        cars.push(c);
    }
    let mut crossed = None;
    for step in 0..(60.0 / STEP) as u32 {
        let seconds = step as f32 * STEP;
        let green = (seconds / 6.0) as u32 % 2 == 1;
        for &way in &ways {
            traffic.graph.set_open(way, green);
        }
        traffic.step(&mut cars, STEP);
        if cars[0].driver.lane == out[2] {
            crossed = crossed.or(Some(seconds));
        }
    }
    let crossed = crossed.expect("it got over");
    assert!(crossed < 26.0, "only after {crossed} s");
}

#[test]
fn a_car_gives_its_turn_back_when_its_light_closes_ahead_of_it() {
    let mut graph = LaneGraph::default();
    let (into, out) = crossroads(&mut graph, 300.0);
    let lights = [0, 1].map(|from| graph.lane(into[from]).unwrap().next.clone());
    for &way in &lights[1] {
        graph.set_open(way, false);
    }
    let mut traffic = Traffic::new(graph);
    // One comes at speed and has the turn from afar; the other stands at its red light.
    let mut first = sent(car(into[0], 230.0), out[2], 100.0);
    first.driver.speed = 14.0;
    let mut cars = vec![first, sent(car(into[1], 287.0), out[3], 100.0)];
    for _ in 0..(1.0 / STEP) as u32 {
        traffic.step(&mut cars, STEP);
    }
    for (way, open) in [(&lights[0], false), (&lights[1], true)] {
        for &way in way {
            traffic.graph.set_open(way, open);
        }
    }
    for _ in 0..(2.0 / STEP) as u32 {
        traffic.step(&mut cars, STEP);
    }
    assert!(cars[1].driver.speed > 1.0, "{:?}", cars[1].driver);
    for _ in 0..(20.0 / STEP) as u32 {
        traffic.step(&mut cars, STEP);
    }
    let d = &cars[0].driver;
    assert!(d.lane == into[0] && d.speed < 0.1 && d.state & state::WAITING != 0);
}

#[test]
fn a_way_is_free_once_who_crosses_it_is_past_where_they_meet() {
    let mut graph = LaneGraph::default();
    // A long way over, crossed near its start.
    let a = (graph.add(lane(&[[-100.0, 0.0], [0.0, 0.0]], 10.0))).unwrap();
    let b = (graph.add(lane(&[[100.0, 0.0], [200.0, 0.0]], 10.0))).unwrap();
    let c = (graph.add(lane(&[[10.0, 100.0], [10.0, 10.0]], 10.0))).unwrap();
    let d = (graph.add(lane(&[[10.0, -10.0], [10.0, -100.0]], 10.0))).unwrap();
    let over = graph.connect(a, b, 10.0, 0).unwrap();
    let across = graph.connect(c, d, 10.0, 0).unwrap();
    assert_eq!(graph.lane(over).unwrap().crossing, [across]);
    let mut traffic = Traffic::new(graph);
    let mut first = sent(car(a, 90.0), b, 90.0);
    first.driver.speed = 10.0;
    let mut cars = vec![first, sent(car(c, 75.0), d, 80.0)];
    while cars[0].driver.lane != b {
        traffic.step(&mut cars, STEP);
    }
    assert_eq!(cars[1].driver.lane, d, "it did not wait for the whole way");
}

#[test]
fn a_car_changes_lanes_for_its_way_and_to_pass() {
    let mut graph = LaneGraph::default();
    let right = graph
        .add(lane(&[[0.0, 1.75], [600.0, 1.75]], 20.0))
        .unwrap();
    let left = graph
        .add(lane(&[[0.0, -1.75], [600.0, -1.75]], 20.0))
        .unwrap();
    let off = graph
        .add(lane(&[[600.0, -1.75], [800.0, -1.75]], 20.0))
        .unwrap();
    let on = graph
        .add(lane(&[[600.0, 1.75], [800.0, 1.75]], 20.0))
        .unwrap();
    graph.connect(left, off, 20.0, 0).unwrap();
    graph.connect(right, on, 20.0, 0).unwrap();
    assert!(graph.set_beside(left, right));
    let mut traffic = Traffic::new(graph);
    let mut cars = [sent(car(right, 10.0), off, 100.0)];
    run(&mut traffic, &mut cars, 60.0);
    assert_ne!(cars[0].driver.state & state::ARRIVED, 0, "{:?}", cars[0]);

    // A slow one in front: the one behind is past it at the end.
    let mut slow = car(right, 60.0);
    slow.driver.pace = 0.3;
    let mut cars = [slow, car(right, 20.0)];
    run(&mut traffic, &mut cars, 22.0);
    assert!(cars[1].driver.distance > cars[0].driver.distance + 10.0 || cars[1].driver.lane > 2);
    assert!(cars[1].driver.side.abs() < 0.1);
}

#[test]
fn a_timetable_goes_round_and_keeps_its_cars_apart() {
    let mut graph = LaneGraph::default();
    let a = graph.add(lane(&[[0.0, 0.0], [200.0, 0.0]], 14.0)).unwrap();
    let b = graph
        .add(lane(
            &[[200.0, 0.0], [200.0, 60.0], [0.0, 60.0], [0.0, 0.0]],
            14.0,
        ))
        .unwrap();
    graph.connect(a, b, 14.0, 0).unwrap();
    graph.connect(b, a, 14.0, 0).unwrap();
    let stop = |lane, distance| Stop {
        place: Place { lane, distance },
        dwell: 5.0,
    };
    let mut traffic = Traffic::new(graph);
    traffic
        .schedules
        .push(Schedule::new(vec![stop(a, 100.0), stop(b, 150.0)], 30.0));
    let mut cars = [car(a, 60.0), car(a, 40.0)];
    for c in &mut cars {
        c.schedule = Some((0, 0));
    }
    let mut left: Vec<f64> = Vec::new();
    for _ in 0..(240.0 / STEP) as u32 {
        let before = [0, 1].map(|i| cars[i].schedule.unwrap().1);
        traffic.step(&mut cars, STEP);
        for (c, stop) in cars.iter().zip(before) {
            if stop == 0 && c.schedule.unwrap().1 == 1 {
                left.push(traffic.time);
            }
        }
    }
    assert!(left.len() >= 4, "{left:?}");
    assert!(left.windows(2).all(|w| w[1] - w[0] >= 29.9), "{left:?}");
}

#[test]
fn a_lane_taken_away_sends_its_users_another_way() {
    let mut graph = LaneGraph::default();
    let (into, out) = crossroads(&mut graph, 200.0);
    let mut traffic = Traffic::new(graph);
    let mut cars = [sent(car(into[0], 20.0), out[2], 100.0)];
    run(&mut traffic, &mut cars, 2.0);
    traffic.graph.remove(out[2]);
    run(&mut traffic, &mut cars, 1.0);
    assert_ne!(cars[0].driver.state & state::LOST, 0);
    (cars[0].driver.goal_lane, cars[0].driver.goal_distance) = (out[1], 100.0);
    run(&mut traffic, &mut cars, 60.0);
    assert_ne!(cars[0].driver.state & state::ARRIVED, 0);
    traffic.graph.remove(out[1]);
    traffic.step(&mut cars, STEP);
    assert_eq!(cars[0].driver.lane, NO_LANE);
}

#[test]
fn lanes_come_back_under_the_ids_they_had() {
    let mut graph = LaneGraph::default();
    graph.reserve(9);
    let line = lane(&[[0.0, 0.0], [50.0, 0.0]], 10.0);
    assert_eq!(graph.add_as(4, line.clone()), Some(4));
    assert_eq!(graph.add_as(4, line.clone()), None, "taken");
    assert_eq!(graph.add_as(NO_LANE, line), None);
    let b = graph.add(lane(&[[60.0, 0.0], [90.0, 0.0]], 10.0)).unwrap();
    assert_eq!(b, 10, "past every id there was");
    assert_eq!(graph.connect_as(6, 4, b, 5.0, 0), Some(6));
    assert_eq!(graph.len(), 3);
}

/// A grid of streets with cars that wander it: nobody is stuck for good, the same every time.
#[test]
fn a_city_keeps_moving_and_runs_the_same_twice() {
    let run_once = || {
        let mut graph = LaneGraph::default();
        let n = 5;
        let block = 120.0;
        // in[x][z][side], out[x][z][side], by crossing.
        let mut ins = vec![Vec::new(); n * n];
        let mut outs = vec![Vec::new(); n * n];
        for x in 0..n {
            for z in 0..n {
                for (dx, dz) in [(1usize, 0usize), (0, 1)] {
                    let (tx, tz) = (x + dx, z + dz);
                    if tx >= n || tz >= n {
                        continue;
                    }
                    let (a, b) = (x * n + z, tx * n + tz);
                    let (fx, fz) = (dx as f32, dz as f32);
                    let at = |d: f32, side: f32| {
                        [
                            x as f32 * block + fx * d - fz * side,
                            z as f32 * block + fz * d + fx * side,
                        ]
                    };
                    let on = graph
                        .add(lane(&[at(10.0, 1.75), at(block - 10.0, 1.75)], 14.0))
                        .unwrap();
                    let back = graph
                        .add(lane(&[at(block - 10.0, -1.75), at(10.0, -1.75)], 14.0))
                        .unwrap();
                    outs[a].push((on, b));
                    ins[b].push((on, a));
                    outs[b].push((back, a));
                    ins[a].push((back, b));
                }
            }
        }
        for c in 0..n * n {
            for &(i, from) in &ins[c] {
                for &(o, to) in &outs[c] {
                    if from != to {
                        graph.connect(i, o, 8.0, 0).unwrap();
                    }
                }
            }
        }
        let lanes: Vec<LaneId> = (graph.lanes())
            .filter(|(_, l)| !l.connector)
            .map(|(id, _)| id)
            .collect();
        let mut traffic = Traffic::new(graph);
        let mut cars: Vec<Car> = (0..240)
            .map(|i| {
                let mut c = car(
                    lanes[i % lanes.len()],
                    10.0 + 20.0 * (i / lanes.len()) as f32,
                );
                c.seed = i as u32 * 7919 + 1;
                c
            })
            .collect();
        let mut gone = vec![0.0f32; cars.len()];
        for step in 0..(300.0 / STEP) as u32 {
            traffic.step(&mut cars, STEP);
            if step as f32 * STEP > 200.0 {
                for (gone, c) in gone.iter_mut().zip(&cars) {
                    *gone += c.driver.speed * STEP;
                }
            }
        }
        (cars, gone)
    };
    let (cars, gone) = run_once();
    let stuck = gone.iter().filter(|g| **g < 20.0).count();
    let mean = gone.iter().sum::<f32>() / gone.len() as f32 / 100.0;
    assert_eq!(stuck, 0, "cars stand for good; the mean speed is {mean}");
    assert!(mean > 3.0, "{mean}");
    let bits = |cars: &[Car]| -> Vec<(u32, u32, u32)> {
        (cars.iter())
            .map(|c| {
                (
                    c.driver.lane,
                    c.driver.distance.to_bits(),
                    c.driver.speed.to_bits(),
                )
            })
            .collect()
    };
    assert_eq!(bits(&cars), bits(&run_once().0));
}

/// The cost of a step, by hand: `cargo test --release -p ackee_traffic -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn ten_thousand_cars() {
    let mut graph = LaneGraph::default();
    let mut lanes = Vec::new();
    for i in 0..400 {
        let z = i as f32 * 8.0;
        let a = graph.add(lane(&[[0.0, z], [1000.0, z]], 14.0)).unwrap();
        let b = graph
            .add(lane(
                &[[1000.0, z], [1000.0, z + 4.0], [0.0, z + 4.0], [0.0, z]],
                14.0,
            ))
            .unwrap();
        graph.connect(a, b, 14.0, 0).unwrap();
        graph.connect(b, a, 14.0, 0).unwrap();
        lanes.push(a);
    }
    let mut traffic = Traffic::new(graph);
    let mut cars: Vec<Car> = (0..10_000)
        .map(|i| car(lanes[i % 400], 30.0 * (i / 400) as f32 + 5.0))
        .collect();
    run(&mut traffic, &mut cars, 2.0);
    let start = std::time::Instant::now();
    run(&mut traffic, &mut cars, 5.0);
    println!(
        "{:.3} ms a step",
        start.elapsed().as_secs_f64() * 1000.0 / 300.0
    );
}
