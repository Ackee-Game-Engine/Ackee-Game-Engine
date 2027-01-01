//! The building sample (ABI 1.64) in Rust: building tools for players, and sharing what they make.
//! The same as samples/building_cpp.
//!
//! `Builder` does what a player's clicks would. It
//!
//! - draws a closed course through a few points ([`Context::curve_sample`]) and stands gates on it
//!   ([`Context::gate_set`]), which the runner then goes through round after round,
//! - puts blocks on a grid, finds a place taken, and joins fences end to end
//!   ([`Context::place_cast`]), and strews stones under a brush ([`Context::surface_brush`]),
//! - saves it all as a package ([`Context::content_save`]), has it checked by the game's rules
//!   ([`Context::content_validate`]), and builds it again beside the first from the package
//!   ([`Context::content_use`]). One without enough gates is refused.
//!
//! The system `passes` runs when a gate was passed (`gate.Pass`).

use ackee::prelude::*;

/// Metres between the places the course is kept as.
const SPACING: f32 = 0.5;
const GATES: usize = 4;
const RULES: &str = "course.rules.ron";
/// Where the course is built again.
const AGAIN: Vec3 = Vec3::new(36.0, 0.0, 0.0);

#[derive(Component, Debug, Default)]
pub struct Builder {
    ticks: u32,
    course: Vec<Vec3>,
    parts: Vec<Entity>,
    runner: Option<Entity>,
    /// Where the fence ends, and how many pieces were joined to another.
    end: Vec3,
    joined: u32,
}

/// How many gates were passed, and rounds made.
#[repr(C)]
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct Passes {
    passes: u32,
    rounds: u32,
}

/// The ray of a click on the ground there.
fn click(x: f32, z: f32) -> (Vec3, Vec3) {
    (Vec3::new(x, 20.0, z), Vec3::NEG_Y)
}

impl Builder {
    fn draw(&mut self, ctx: &mut Context<'_>) {
        let corners = [
            Vec3::new(-12.0, 0.0, -10.0),
            Vec3::new(10.0, 0.0, -11.0),
            Vec3::new(13.0, 0.0, 8.0),
            Vec3::new(0.0, 0.0, 12.0),
            Vec3::new(-14.0, 0.0, 7.0),
        ];
        self.course = ctx.curve_sample(&corners, SPACING, true);
        let all = self.course.len();
        for order in 0..GATES {
            let at = order * all / GATES + 8;
            let (here, next) = (self.course[at % all], self.course[(at + 1) % all]);
            let (from, way) = click(here.x, here.z);
            // Across the course, to the nearest five degrees.
            let rules = PlaceRules {
                yaw: (here.x - next.x).atan2(here.z - next.z),
                yaw_step: std::f32::consts::PI / 36.0,
                ..Default::default()
            };
            let Some(place) = ctx.place_cast(from, way, &rules) else {
                continue;
            };
            let gate = ctx.spawn_prefab("prefabs/gate.ron", &place.transform);
            ctx.gate_set(
                gate,
                &GateProfile {
                    half_extents: Vec3::new(3.0, 2.0, 0.25),
                    order: order as u32,
                    one_way: true,
                    ..Default::default()
                },
            );
            self.parts.push(gate);
        }
    }

    fn blocks(&mut self, ctx: &mut Context<'_>) {
        let rules = PlaceRules {
            grid: Vec3::new(1.0, 0.0, 1.0),
            half_extents: Vec3::new(0.5, 0.5, 0.5),
            yaw: 0.2,
            yaw_step: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        };
        for i in 0..5 {
            let (from, way) = click(-3.9 + i as f32 * 1.1, -2.2);
            if let Some(place) = ctx.place_cast(from, way, &rules)
                && place.allowed()
            {
                self.parts
                    .push(ctx.spawn_prefab("prefabs/block.ron", &place.transform));
            }
        }
    }

    /// The next piece of fence: the first where it is clicked, each other at the end of the one
    /// before, three straight on (kind 1), one round a corner (kind 2), and three more.
    fn fence(&mut self, ctx: &mut Context<'_>, kind: u32) {
        let (from, way) = click(self.end.x + 0.2, self.end.z - 0.1);
        let rules = PlaceRules {
            snap_radius: if kind == 0 { 0.0 } else { 0.5 },
            snap_kinds: kind,
            ..Default::default()
        };
        let Some(place) = ctx.place_cast(from, way, &rules) else {
            return;
        };
        let at = &place.transform;
        self.end = at.translation + at.rotation * Vec3::new(0.0, 0.0, -2.0);
        self.joined += u32::from(place.snapped.is_some());
        self.parts.push(ctx.spawn_prefab("prefabs/fence.ron", at));
        ctx.set_global("joined", f64::from(self.joined));
    }

    fn stones(&mut self, ctx: &mut Context<'_>) {
        let middle = Vec3::new(5.0, 0.0, 3.0);
        for hit in ctx.surface_brush(middle, Vec3::Y, 2.5, 0.9, 7, LayerMask::ALL) {
            let at = Transform::from_translation(hit.point);
            self.parts.push(ctx.spawn_prefab("prefabs/stone.ron", &at));
        }
        ctx.set_global("parts", self.parts.len() as f64);
    }

    /// A block where there is one already, which the placing says.
    fn taken(&mut self, ctx: &mut Context<'_>) {
        let rules = PlaceRules {
            half_extents: Vec3::new(0.5, 0.5, 0.5),
            ..Default::default()
        };
        // Beside a block, not on it, and half into it.
        let (from, way) = click(-4.7, -2.0);
        let blocked = ctx.place_cast(from, way, &rules).is_some_and(|p| p.blocked);
        ctx.set_global("blocked", f64::from(u8::from(blocked)));
    }

    fn share(&mut self, ctx: &mut Context<'_>) {
        let info = ContentInfo {
            title: "First course".into(),
            kind: "course".into(),
            version: "1".into(),
            author: "Builder".into(),
            description: "Four gates, a wall and a fence.".into(),
        };
        // A wall alone is no course.
        ctx.content_save("wall", &info, &self.parts[GATES..GATES + 5], "");
        match ctx.content_validate("wall", RULES) {
            Ok(problems) => {
                for problem in &problems {
                    ctx.info(format!("the wall: {problem}"));
                }
                ctx.set_global("problems", problems.len() as f64);
            }
            Err(error) => ctx.info(error),
        }
        let refused = ctx.content_use("wall", RULES).is_none();
        ctx.set_global("refused", f64::from(u8::from(refused)));
        ctx.content_save("first-course", &info, &self.parts, "par: 21.5");
        let Some(prefab) = ctx.content_use("first-course", RULES) else {
            return;
        };
        ctx.spawn_prefab(&prefab, &Transform::from_translation(AGAIN));
        ctx.info(format!(
            "{}: {}, by {}",
            ctx.content_info("first-course").unwrap_or_default().title,
            ctx.content_data("first-course"),
            ctx.content_info("first-course").unwrap_or_default().author,
        ));
        let packages = ctx.content_list().len();
        ctx.set_global("shared", packages as f64);
    }
}

impl Behaviour for Builder {
    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if !ctx.has_building() {
            return;
        }
        // What is put down has its collider after the next step.
        match self.ticks {
            1 => {
                self.runner = ctx.find_entity("Runner");
                self.draw(ctx);
            }
            2 => self.blocks(ctx),
            4 => self.taken(ctx),
            5 => self.end = Vec3::new(-8.0, 0.0, 5.0),
            // One a tick: what was put down has its snap points from the next on.
            tick @ 6..14 => self.fence(ctx, [0, 1, 1, 1, 2, 1, 1, 1][tick as usize - 6]),
            14 => self.stones(ctx),
            20 => self.share(ctx),
            _ => {}
        }
        if let Some(runner) = self.runner
            && !self.course.is_empty()
        {
            // Half a metre each tick: 30 metres a second.
            let at = self.course[self.ticks as usize % self.course.len()];
            ctx.set_transform_of(
                runner,
                &Transform::from_translation(at + Vec3::new(0.0, 0.5, 0.0)),
            );
            if let Some(progress) = ctx.gate_progress(runner, 0) {
                ctx.set_global("rounds", f64::from(progress.rounds));
                ctx.set_global("best", f64::from(progress.best_round.unwrap_or(0.0)));
            }
        }
        if let Some(passes) = ctx.resource::<Passes>().copied() {
            ctx.set_global("passes", f64::from(passes.passes));
            ctx.set_global("rounds_heard", f64::from(passes.rounds));
        }
        self.ticks += 1;
    }
}

#[system(stage = fixed_update, after = "gates", on_event = "gate.Pass")]
fn passes(events: Events, mut all: ResMut<Passes>) {
    for pass in events.iter().filter_map(|event| event.data::<GatePass>()) {
        all.passes += 1;
        all.rounds += u32::from(pass.round());
    }
}

ackee::module!("building_rust", [Builder], resources: [Passes], systems: [passes]);
