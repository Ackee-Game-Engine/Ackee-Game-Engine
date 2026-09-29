//! Phase 27 navigation sample in Rust: three agents chase a target through a two-storey
//! building. `samples/nav_tower_cpp` implements the same components in C++20; both run the
//! shared scene in `samples/nav_tower_assets` and behave identically, number for number.
//!
//! The walker takes the stair up and jumps down off the balcony (a drop link the bake made
//! from the ledge), the brute is too wide for the stair and rides the lift (a `nav_link` the
//! lift car switches on while it stands at a floor), and the wisp flies over everything. A pond
//! in the yard costs four times as much to wade as dry ground. Opening the yard's door (O)
//! despawns it and rebuilds the navigation around it; Space sends the target on early.
//!
//! Both languages must produce the same numbers frame for frame (the parity run compares
//! them), so the code moves in straight lines with the same arithmetic in the same order and
//! keeps every value that carries across a frame in a property or a global.

use ackee::prelude::*;

/// Seconds between re-paths, unless the target moved or the path went stale first.
const REPATH: f32 = 0.5;
/// Metres the target may move from a path's goal before the path is found again.
const TARGET_SLACK: f32 = 1.0;
/// How close to a corner counts as reaching it.
const REACHED: f32 = 0.05;
/// Speed along a link (a climb, a ride, a drop), in metres a second.
const LINK_SPEED: f32 = 2.0;
/// Seconds the target waits at a waypoint before moving on.
const TARGET_DWELL: f32 = 8.0;

/// Moves `from` towards `to` by at most `step`, the same way in both languages.
fn step_towards(from: Vec3, to: Vec3, step: f32) -> (Vec3, bool) {
    let delta = to - from;
    let distance = delta.length();
    if distance <= step || distance <= REACHED {
        return (to, true);
    }
    (from + delta * (step / distance), false)
}

/// Follows the target along the navigation of its agent type.
#[derive(Component, Debug)]
pub struct Seeker {
    /// The agent type, by name.
    #[property]
    agent: AString,
    /// Metres a second on the floor.
    #[property]
    speed: f32,
    /// The global the counts go to (`<name>_repaths`, `<name>_links`, ...).
    #[property]
    report: AString,
    #[property]
    timer: f32,
    #[property]
    cursor: i32,
    /// Where the target was when the path was found.
    #[property]
    aim: Vec3,
    path: Option<NavPath>,
}

impl Default for Seeker {
    fn default() -> Self {
        Self {
            agent: AString::default(),
            speed: 3.0,
            report: AString::default(),
            timer: 0.0,
            cursor: 0,
            aim: Vec3::ZERO,
            path: None,
        }
    }
}

impl Seeker {
    fn count(&self, ctx: &mut Context<'_>, what: &str) {
        let name = format!("{}_{what}", self.report.as_str());
        let value = ctx.global(&name);
        ctx.set_global(&name, value + 1.0);
    }
}

impl Behaviour for Seeker {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let Some(agent) = ctx.nav_agent(self.agent.as_str()) else {
            return;
        };
        let Some(target) = ctx.find_entity("Target").and_then(|t| ctx.transform_of(t)) else {
            return;
        };
        let goal = target.translation;
        let mut transform = ctx.transform();
        let here = transform.translation;

        self.timer += dt;
        let stale = match &self.path {
            None => true,
            Some(path) => {
                self.timer >= REPATH
                    || (self.aim - goal).length() > TARGET_SLACK
                    || ctx.nav_path_stale(agent, path)
            }
        };
        // Never re-path halfway along a link: finish the climb or the ride first.
        let on_link = self.path.as_ref().is_some_and(|path| {
            self.cursor > 0 && path.points[(self.cursor - 1) as usize].link.is_some()
        });
        if stale && !on_link {
            self.path = ctx.nav_path(agent, here, goal);
            self.aim = goal;
            self.cursor = 1;
            self.timer = 0.0;
            self.count(ctx, "repaths");
            if self.path.as_ref().is_some_and(|p| p.partial) {
                self.count(ctx, "partial");
            }
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let mut budget = self.speed * dt;
        let mut position = here;
        while (self.cursor as usize) < path.points.len() && budget > 0.0 {
            let previous = &path.points[(self.cursor - 1) as usize];
            let next = path.points[self.cursor as usize].position;
            let speed_scale = if previous.link.is_some() {
                LINK_SPEED / self.speed
            } else {
                1.0
            };
            let (moved, reached) = step_towards(position, next, budget * speed_scale);
            budget -= (moved - position).length() / speed_scale;
            position = moved;
            if !reached {
                break;
            }
            if previous.link.is_some() {
                self.count(ctx, "links");
            }
            self.cursor += 1;
        }
        transform.translation = position;
        ctx.set_transform(&transform);
    }
}

/// Glides between the waypoint entities `Waypoint1` to `Waypoint4`, waiting eight seconds at
/// each; Space
/// sends it on at once.
#[derive(Component, Debug)]
pub struct Target {
    #[property]
    speed: f32,
    #[property]
    waypoint: i32,
    #[property]
    dwell: f32,
}

impl Default for Target {
    fn default() -> Self {
        Self {
            speed: 5.0,
            waypoint: 1,
            dwell: 0.0,
        }
    }
}

impl Behaviour for Target {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let name = format!("Waypoint{}", self.waypoint);
        let Some(to) = ctx.find_entity(&name).and_then(|e| ctx.transform_of(e)) else {
            return;
        };
        let mut transform = ctx.transform();
        let (moved, reached) = step_towards(transform.translation, to.translation, self.speed * dt);
        transform.translation = moved;
        ctx.set_transform(&transform);
        if reached {
            self.dwell += dt;
        }
        if self.dwell >= TARGET_DWELL || ctx.action_pressed("Next") {
            self.dwell = 0.0;
            self.waypoint = self.waypoint % 4 + 1;
            let visits = ctx.global("target_moves");
            ctx.set_global("target_moves", visits + 1.0);
        }
    }
}

/// The lift car: waits at the bottom, rides up, waits at the top, rides down, eight seconds a
/// round, and keeps the `Lift` link on only while it stands at a floor.
#[derive(Component, Debug)]
pub struct Lift {
    #[property]
    clock: f32,
    #[property]
    bottom: f32,
    #[property]
    top: f32,
    #[property]
    enabled: bool,
}

impl Default for Lift {
    fn default() -> Self {
        Self {
            clock: 0.0,
            bottom: 0.1,
            top: 3.1,
            enabled: true,
        }
    }
}

impl Behaviour for Lift {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.clock += dt;
        if self.clock >= 8.0 {
            self.clock -= 8.0;
        }
        let t = self.clock;
        let (height, standing) = if t < 2.0 {
            (self.bottom, true)
        } else if t < 4.0 {
            (
                self.bottom + (self.top - self.bottom) * ((t - 2.0) / 2.0),
                false,
            )
        } else if t < 6.0 {
            (self.top, true)
        } else {
            (
                self.top - (self.top - self.bottom) * ((t - 6.0) / 2.0),
                false,
            )
        };
        let mut transform = ctx.transform();
        transform.translation.y = height;
        ctx.set_transform(&transform);
        if standing != self.enabled {
            self.enabled = standing;
            if let Some(link) = ctx.find_entity("LiftLink") {
                ctx.nav_set_link_enabled(link, standing);
            }
        }
    }
}

/// The yard's door: O despawns it and rebuilds the navigation where it stood.
#[derive(Component, Debug, Default)]
pub struct Door {
    #[property]
    open: bool,
}

impl Behaviour for Door {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if self.open || !ctx.action_pressed("Open") {
            return;
        }
        self.open = true;
        let at = ctx.transform().translation;
        let reach = Vec3::new(3.0, 3.0, 3.0);
        ctx.nav_rebuild(at - reach, at + reach);
        let me = ctx.entity();
        ctx.despawn(me);
        ctx.set_global("door_open", 1.0);
    }
}

ackee::module!("nav_tower_rust", [Seeker, Target, Lift, Door]);
