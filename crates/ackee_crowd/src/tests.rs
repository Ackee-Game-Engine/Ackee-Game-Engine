use super::*;

/// Two rooms 60 by 30 m with a wall between them at x 30 and a 3 m door in its middle.
fn two_rooms() -> Walkable {
    let mut grid = Walkable::open(Vec2::ZERO, 0.5, 120, 60);
    grid.block(Vec2::new(29.5, 0.0), Vec2::new(30.5, 13.4));
    grid.block(Vec2::new(29.5, 16.6), Vec2::new(30.5, 30.0));
    grid
}

const GOAL: Vec2 = Vec2::new(50.0, 15.0);

/// A thousand agents packed into the left room, every 0.8 m.
fn thousand(crowd: &mut Crowd) {
    let mut placed = 0;
    'rows: for row in 0..34 {
        for column in 0..30 {
            if placed == 1000 {
                break 'rows;
            }
            let at = Vec2::new(4.0 + column as f32 * 0.8, 2.0 + row as f32 * 0.8);
            crowd.add(at, GOAL);
            placed += 1;
        }
    }
}

/// The closest any two agents come, as how far they overlap: zero when none touch.
fn worst_overlap(crowd: &Crowd) -> f32 {
    let agents: Vec<Option<Agent>> = (0..crowd.agents.len())
        .map(|slot| crowd.agents[slot])
        .collect();
    let neighbours = grid::Neighbours::build(&agents, 1.0);
    let mut worst = 0.0f32;
    for slot in 0..agents.len() {
        let Some(a) = agents[slot] else { continue };
        for other in neighbours.within(&agents, slot) {
            let Some(b) = agents[other] else { continue };
            let overlap = a.radius + b.radius - a.position.distance(b.position);
            worst = worst.max(overlap);
        }
    }
    worst
}

#[test]
fn a_thousand_agents_go_through_a_door_without_piling_up_and_replay_to_the_bit() {
    let run = || {
        let mut crowd = Crowd::new(CrowdSettings::default(), two_rooms());
        thousand(&mut crowd);
        assert_eq!(crowd.len(), 1000);
        let mut worst = 0.0f32;
        let mut in_walls = 0;
        // Every step, not a sample of them: a pile-up that comes and goes between samples is
        // still a pile-up.
        for _ in 0..1200 {
            crowd.step(1.0 / 20.0, &[]);
            worst = worst.max(worst_overlap(&crowd));
            in_walls += crowd
                .agents()
                .filter(|(_, a)| crowd.walkable().hits(a.position, a.radius * 0.5))
                .count();
        }
        let through = crowd.agents().filter(|(_, a)| a.position.x > 31.0).count();
        (crowd.hash(), worst, in_walls, through)
    };
    let (hash, worst, in_walls, through) = run();
    // A crush at a door squeezes: the walls hold, so the pushes cannot open every gap. But no
    // two agents are ever more than half a radius into each other (it peaks at about 13 cm of
    // the 15 here), at any step.
    let radius = CrowdSettings::default().radius;
    assert!(
        worst < radius * 0.5,
        "no two agents overlap by more than half a radius at any step: {worst}"
    );
    assert_eq!(in_walls, 0, "nobody ends up in the wall");
    assert!(
        through > 150,
        "the door flows: {through} through in a minute"
    );
    assert_eq!(run().0, hash, "the same crowd steps to the same bits");
}

#[test]
fn the_flow_field_goes_round_the_wall_through_the_door() {
    let grid = two_rooms();
    let field = FlowField::towards(&grid, GOAL);
    // From the far corner of the left room the way is towards the door, not straight at the
    // goal through the wall.
    let from = Vec2::new(10.0, 2.0);
    let direction = field.direction_at(&grid, from).unwrap();
    assert!(direction.x > 0.0 && direction.y > 0.0, "{direction}");
    assert!(field.reaches(&grid, from));
    // Walking the field gets there.
    let mut at = Vec2::new(5.0, 28.0);
    for _ in 0..400 {
        match field.direction_at(&grid, at) {
            Some(d) => at += d * 0.25,
            None => break,
        }
    }
    assert!(at.distance(GOAL) < 1.0, "{at}");
    // A wall cell is not reachable.
    assert!(!field.reaches(&grid, Vec2::new(30.0, 5.0)));
}

#[test]
fn far_agents_move_only_on_their_turn() {
    let settings = CrowdSettings {
        far_interval: 4,
        ..Default::default()
    };
    let mut crowd = Crowd::new(settings, Walkable::open(Vec2::splat(-200.0), 1.0, 400, 400));
    let near = crowd.add(Vec2::new(10.0, 0.0), Vec2::new(10.0, 50.0));
    let mid = crowd.add(Vec2::new(50.0, 0.0), Vec2::new(50.0, 50.0));
    let far = crowd.add(Vec2::new(150.0, 0.0), Vec2::new(150.0, 50.0));
    let observer = [Vec2::ZERO];
    let mut far_moves = 0;
    for _ in 0..8 {
        let before = crowd.agent(far).unwrap().position;
        crowd.step(0.1, &observer);
        if crowd.agent(far).unwrap().position != before {
            far_moves += 1;
        }
    }
    assert_eq!(crowd.agent(near).unwrap().band, Band::Near);
    assert_eq!(crowd.agent(mid).unwrap().band, Band::Mid);
    assert_eq!(crowd.agent(far).unwrap().band, Band::Far);
    assert_eq!(far_moves, 2, "twice in eight ticks");
    // And it covers as much ground as one that moved every tick.
    let near_walked = crowd.agent(near).unwrap().position.y;
    let far_walked = crowd.agent(far).unwrap().position.y;
    assert!(
        (near_walked - far_walked).abs() < 0.3,
        "{near_walked} {far_walked}"
    );
}

#[test]
fn slots_are_reused_lowest_first_and_goals_change() {
    let mut crowd = Crowd::new(
        CrowdSettings::default(),
        Walkable::open(Vec2::ZERO, 1.0, 20, 20),
    );
    let ids: Vec<AgentId> = (0..4)
        .map(|i| crowd.add(Vec2::new(2.0 + i as f32, 2.0), Vec2::splat(10.0)))
        .collect();
    assert!(crowd.remove(ids[2]) && crowd.remove(ids[0]));
    assert!(!crowd.remove(ids[0]));
    assert_eq!(crowd.add(Vec2::splat(5.0), Vec2::splat(10.0)), 0);
    assert_eq!(crowd.add(Vec2::splat(6.0), Vec2::splat(10.0)), 2);
    assert_eq!(crowd.len(), 4);
    assert!(crowd.set_goal(1, Vec2::new(15.0, 15.0)));
    assert_eq!(crowd.agent(1).unwrap().goal, Vec2::new(15.0, 15.0));
    assert!(!crowd.set_goal(9, Vec2::ZERO));
}

#[test]
fn an_agent_arrives_and_stops() {
    let mut crowd = Crowd::new(
        CrowdSettings::default(),
        Walkable::open(Vec2::ZERO, 0.5, 40, 40),
    );
    let id = crowd.add(Vec2::new(2.0, 2.0), Vec2::new(12.0, 12.0));
    for _ in 0..600 {
        crowd.step(1.0 / 30.0, &[]);
    }
    let agent = crowd.agent(id).unwrap();
    assert!(agent.arrived, "{agent:?}");
    assert!(agent.velocity.length() < 0.05);
}

/// Two hundred agents spread round the middle and sent to three goals, two of them on opposite
/// sides, so two streams meet head on. Reciprocal avoidance alone let an agent caught in an
/// oncoming stream be carried with it to the far side and left behind the crowd gathered there,
/// 40 m from its goal; keeping to one side of oncoming walkers lets the streams pass.
#[test]
fn streams_meeting_head_on_pass_and_everyone_gets_there() {
    let mut crowd = Crowd::new(
        CrowdSettings::default(),
        Walkable::open(Vec2::new(-30.0, -30.0), 0.5, 120, 120),
    );
    let goals = [
        Vec2::new(20.0, 0.0),
        Vec2::new(-20.0, 0.0),
        Vec2::new(0.0, 20.0),
    ];
    // A small linear congruential generator, so the spread is the same everywhere.
    let mut state = 7u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f32 / (1u64 << 31) as f32 * 20.0 - 10.0
    };
    for i in 0..200 {
        let at = Vec2::new(next(), next());
        crowd.add(at, goals[i % 3]);
    }
    // A minute: the farthest start is about 32 m from its goal at 1.4 m/s, with a crowd to
    // pass through.
    for _ in 0..3600 {
        crowd.step(1.0 / 60.0, &[]);
    }
    let farthest = crowd
        .agents()
        .map(|(_, a)| a.position.distance(a.goal))
        .fold(0.0f32, f32::max);
    // Sixty-seven agents of 0.3 m packed round one point reach about 2.6 m out.
    assert!(
        farthest < 6.0,
        "everyone is with their goal's crowd: {farthest} m"
    );
    assert!(worst_overlap(&crowd) < 0.12);
}

/// An agent slows down over the last metre before its goal's circle instead of walking into it
/// at full speed and stopping dead.
#[test]
fn an_agent_slows_down_as_it_reaches_its_goal() {
    let settings = CrowdSettings::default();
    let mut crowd = Crowd::new(settings, Walkable::open(Vec2::ZERO, 0.5, 40, 40));
    let id = crowd.add(Vec2::new(2.0, 10.0), Vec2::new(12.0, 10.0));
    let mut speeds = Vec::new();
    for _ in 0..600 {
        crowd.step(1.0 / 60.0, &[]);
        let agent = crowd.agent(id).unwrap();
        speeds.push((agent.position.distance(agent.goal), agent.velocity.length()));
    }
    let at = |distance: f32| {
        speeds
            .iter()
            .find(|(d, _)| *d <= distance)
            .map(|(_, speed)| *speed)
            .unwrap()
    };
    assert!(
        (at(5.0) - settings.max_speed).abs() < 1e-3,
        "full speed far out"
    );
    assert!(
        at(1.0) < settings.max_speed * 0.75,
        "slower a metre out: {}",
        at(1.0)
    );
    assert!(
        at(0.6) < settings.max_speed * 0.45,
        "slower still at the circle: {}",
        at(0.6)
    );
    let agent = crowd.agent(id).unwrap();
    assert!(
        agent.arrived && agent.position.distance(agent.goal) > 0.3,
        "{agent:?}"
    );
}

/// A near agent steering by ORCA takes the whole way out of a mid-band agent's path: the mid
/// agent only pushes away from close neighbours and does not take its half, so the near agent's
/// new velocity must clear it on its own. Against a near neighbour, which takes its half, it
/// takes only half.
#[test]
fn a_near_agent_takes_the_whole_way_out_of_a_mid_agents_path() {
    let settings = CrowdSettings::default();
    let walker = |x: f32, vx: f32, band: Band| Agent {
        position: Vec2::new(x, 0.0),
        velocity: Vec2::new(vx, 0.0),
        radius: settings.radius,
        goal: Vec2::new(x + vx.signum() * 20.0, 0.0),
        arrived: false,
        band,
    };
    let me = walker(0.0, 1.4, Band::Near);
    // How near the two come within the time horizon if `other` keeps its velocity.
    let closest = |mine: Vec2, other: &Agent| {
        let offset = other.position - me.position;
        let closing = mine - other.velocity;
        let t = (offset.dot(closing) / closing.length_squared().max(1e-9))
            .clamp(0.0, settings.time_horizon);
        (offset - closing * t).length()
    };
    let combined = settings.radius * 2.0;
    let mid = walker(2.0, -1.4, Band::Mid);
    let chosen = orca::choose(&me, &[mid], Vec2::new(1.4, 0.0), &settings, 1.0 / 60.0);
    assert!(
        closest(chosen, &mid) >= combined - 1e-3,
        "clears a mid agent on its own: {} m at the closest",
        closest(chosen, &mid)
    );
    let near = walker(2.0, -1.4, Band::Near);
    let shared = orca::choose(&me, &[near], Vec2::new(1.4, 0.0), &settings, 1.0 / 60.0);
    assert!(
        closest(shared, &near) < combined,
        "and only half the way out of a near one, which steers too: {}",
        closest(shared, &near)
    );
}

/// Whether an agent has arrived is decided after the pushes: a newcomer that shoves an agent
/// standing on its goal out of the goal's circle leaves it not arrived, and it walks back.
#[test]
fn an_agent_pushed_off_its_goal_has_not_arrived() {
    let mut crowd = Crowd::new(
        CrowdSettings::default(),
        Walkable::open(Vec2::ZERO, 0.5, 40, 40),
    );
    let goal = Vec2::new(10.0, 10.0);
    let standing = crowd.add(goal, goal);
    crowd.step(1.0 / 60.0, &[]);
    assert!(crowd.agent(standing).unwrap().arrived);
    // Dropped right on top of it, a little to its left.
    crowd.add(goal - Vec2::new(0.05, 0.0), Vec2::new(10.0, 30.0));
    crowd.step(1.0 / 60.0, &[]);
    let pushed = *crowd.agent(standing).unwrap();
    assert_eq!(
        pushed.arrived,
        pushed.position.distance(goal) <= CrowdSettings::default().arrive_distance,
        "{pushed:?}"
    );
    for _ in 0..120 {
        crowd.step(1.0 / 60.0, &[]);
    }
    assert!(crowd.agent(standing).unwrap().arrived);
}
