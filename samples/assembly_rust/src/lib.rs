//! The assembly sample (ABI 1.67) in Rust: things built from parts, and a livery. The same as
//! samples/assembly_cpp.
//!
//! `Workshop` has the cart's engine work out how strong it is ([`Context::assembly_sample`]), then
//!
//! - swaps it for a bigger one with a turbo ([`Context::assembly_fit`]) and holds the cart against
//!   the rules of the street before and after ([`Context::assembly_validate`]),
//! - tunes it ([`Context::assembly_tune`], [`Context::assembly_tune_curve`]),
//! - builds the same again on a stand from its text ([`Context::assembly_export`]),
//! - paints a shell and puts one more decal on it ([`Context::livery_layer_set`]),
//! - paints a spare one, and a second later gives it back its own look ([`Context::livery_remove`]), and
//! - drives the cart off until its engine gives up.
//!
//! On the screen are the engine's torque as it was (grey) and as it is (orange), and how worn it is.
//! The system `stiffen` sets the cart's springs by the query term `VehicleSetup`, and `broke` runs
//! when a part failed (`parts.Failed`).

use ackee::prelude::*;

const LIMITS: &str = "parts/street.limits.ron";
/// The graph: its size on the screen, how many bars it has, and newton-metres to a pixel.
const GRAPH: Vec2 = Vec2::new(300.0, 200.0);
const BARS: u32 = 50;
const SCALE: f32 = 2.0;
/// Steps the cart stands before it drives off.
const STANDS: u32 = 330;

/// What the systems count.
#[repr(C)]
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct Tally {
    pub failed: u32,
    pub place: u32,
    pub stiffened: u32,
}

#[derive(Component, Debug, Default)]
pub struct Workshop {
    wheels: Vec<Entity>,
    before: Vec<Vec2>,
    after: Vec<Vec2>,
    ready: bool,
    ticks: u32,
}

fn torque(ctx: &Context<'_>, cart: Entity) -> Vec<Vec2> {
    let input = AssemblyInput {
        from: 800.0,
        to: 7000.0,
        ..Default::default()
    };
    ctx.assembly_sample(cart, "engine.torque", input, BARS)
}

impl Workshop {
    /// Everything that is done to the cart before it drives. What goes wrong is said by name.
    fn work(&mut self, ctx: &mut Context<'_>, cart: Entity) -> Result<(), &'static str> {
        let need = |is: bool, what: &'static str| is.then_some(()).ok_or(what);
        self.before = torque(ctx, cart);
        let allowed = ctx.assembly_validate(cart, LIMITS);
        need(
            allowed.is_ok_and(|all| all.is_empty()),
            "the cart as it comes",
        )?;

        let big = "parts/big_engine.part.ron";
        let turbo = "parts/turbo.part.ron";
        let kind = ctx.assembly_fit(cart, "wing", big);
        need(kind == Fitted::WrongKind, "an engine is no wing")?;
        let place = ctx.assembly_fit(cart, "roof", big);
        need(place == Fitted::NoPlace, "there is no roof")?;
        need(
            ctx.assembly_fit(cart, "engine", big) == Fitted::Ok,
            "the big engine",
        )?;
        need(
            ctx.assembly_fit(cart, "engine/turbo", turbo) == Fitted::Ok,
            "the turbo",
        )?;
        need(ctx.assembly_take(cart, "wing"), "the wing off")?;
        need(!ctx.assembly_take(cart, "wing"), "the wing off twice")?;
        let wing = ctx.assembly_fit(cart, "wing", "parts/wing.part.ron");
        need(wing == Fitted::Ok, "the wing on")?;
        let problems = ctx.assembly_validate(cart, LIMITS).unwrap_or_default();
        for problem in &problems {
            ctx.log(LogLevel::Info, problem);
        }
        ctx.set_global("problems", problems.len() as f64);

        need(ctx.assembly_tune(cart, "vehicle.wing1", 9.0), "its wing")?;
        need(
            !ctx.assembly_tune(cart, "price", 1.0),
            "no part lets its price be tuned",
        )?;
        let later = [Vec2::new(1000.0, -2.0), Vec2::new(7000.0, -6.0)];
        need(
            ctx.assembly_tune_curve(cart, "engine.ignition", &later),
            "its ignition",
        )?;
        need(
            ctx.assembly_untune(cart, "front.camber"),
            "its camber was tuned",
        )?;
        let wing = ctx
            .assembly_value(cart, "vehicle.wing1")
            .unwrap_or_default();
        need(wing.tuned && wing.most == 12.0, "how far its wing goes")?;

        // The same again on the stand.
        let stand = ctx.find_entity("Stand").ok_or("the stand")?;
        need(
            ctx.assembly_load(stand, "parts/cart.assembly.ron"),
            "the cart's file",
        )?;
        need(
            ctx.assembly_hash(stand) != ctx.assembly_hash(cart),
            "they differ",
        )?;
        let text = ctx.assembly_export(cart, false);
        need(ctx.assembly_import(stand, &text), "the text of it")?;
        need(
            ctx.assembly_hash(stand) == ctx.assembly_hash(cart),
            "both are the same",
        )?;
        let tuning = ctx.assembly_export(cart, true);
        need(tuning.len() < text.len(), "the tuning alone")?;
        need(
            ctx.assembly_set_wear(stand, "engine", 0.5, false),
            "the stand's wear",
        )?;
        ctx.set_global("places", ctx.assembly_places(cart).len() as f64);
        ctx.set_global("values", ctx.assembly_values(cart).len() as f64);
        let name = ctx.assembly_place_text(cart, "engine", PlaceText::Name);
        need(name == "Big engine", "its name")?;
        self.after = torque(ctx, cart);

        let shell = ctx.find_entity("Shell").ok_or("the shell")?;
        let count = ctx.livery_layer_count(shell);
        let disc = LiveryLayer {
            at: Vec3::new(0.0, 0.0, 0.5),
            size: Vec3::new(0.34, 0.34, 0.5),
            color: Color::rgb(0.9, 0.9, 0.9),
            disc: true,
            ..Default::default()
        };
        need(
            ctx.livery_layer_set(shell, count, disc, ""),
            "one more decal",
        )?;
        let same = ctx.livery_layer(shell, count) == Some(disc);
        need(
            same && !ctx.livery_layer_image(shell, 1).is_empty(),
            "the decals",
        )?;
        let text = ctx.livery_export(shell);
        need(ctx.livery_import(shell, &text), "the livery's text")?;

        // The spare one is painted too, for a while.
        let spare = ctx.find_entity("Spare").ok_or("the spare shell")?;
        let gold = Paint {
            color: Vec3::new(0.9, 0.6, 0.1),
            metallic: 1.0,
            roughness: 0.3,
            ..Default::default()
        };
        need(
            ctx.livery_load(spare, "liveries/racer.livery.ron")
                && ctx.livery_set_paint(spare, gold)
                && ctx.livery_layer_remove(spare, 0),
            "the spare one's livery",
        )
    }
}

impl Behaviour for Workshop {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        for _ in 0..4 {
            let wheel = ctx.spawn_prefab("prefabs/wheel.ron", &Transform::default());
            self.wheels.push(wheel);
        }
    }

    fn on_fixed_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let Some(cart) = ctx.find_entity("Cart") else {
            return;
        };
        if !self.ready {
            self.ready = true;
            if let Err(what) = self.work(ctx, cart) {
                ctx.log(LogLevel::Error, format!("the workshop: {what}"));
            }
            return;
        }
        self.ticks += 1;
        if self.ticks == 60
            && let Some(spare) = ctx.find_entity("Spare")
        {
            ctx.livery_remove(spare);
        }
        let off = self.ticks > STANDS;
        let controls = VehicleControls {
            throttle: if off { 1.0 } else { 0.0 },
            brake: if off { 0.0 } else { 1.0 },
            ..Default::default()
        };
        ctx.vehicle_set_controls(cart, controls);
        if let Some(engine) = ctx.get::<EngineModel>(cart).copied() {
            ctx.set_global("rpm", f64::from(engine.rpm));
            ctx.set_global("heat", f64::from(engine.heat));
            ctx.set_global("torque", f64::from(engine.torque));
            ctx.set_global("boost", f64::from(engine.boost));
        }
        if let Some(all) = ctx.get::<Assembly>(cart).copied() {
            ctx.set_global("mass", f64::from(all.mass));
            ctx.set_global("wear", f64::from(all.wear));
        }
        if let Some(setup) = ctx.get::<VehicleSetup>(cart).copied() {
            ctx.set_global("spring", f64::from(setup.front_spring));
            ctx.set_global("wing", f64::from(setup.wing1));
        }
        if let Some(tally) = ctx.resource::<Tally>().copied() {
            ctx.set_global("failed", f64::from(tally.failed));
            ctx.set_global("place", f64::from(tally.place));
        }
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let Some(cart) = ctx.find_entity("Cart") else {
            return;
        };
        for (i, &body) in (0u32..).zip(&self.wheels) {
            let Some(wheel) = ctx.vehicle_wheel(cart, i) else {
                continue;
            };
            let place = Transform {
                translation: wheel.position,
                rotation: wheel.rotation,
                scale: Vec3::new(0.3, 0.7, 0.7),
            };
            ctx.set_transform_of(body, &place);
        }

        let screen = ctx.ui_screen_size();
        let (left, foot) = (30.0, screen.y - 30.0);
        let back = Color::rgba(0.03, 0.05, 0.08, 0.85);
        let board = Rect::new(20.0, foot - GRAPH.y, GRAPH.x + 50.0, GRAPH.y + 10.0);
        ctx.ui_rect(board, back);
        for (points, color, wide) in [
            (&self.after, Color::rgb(0.95, 0.55, 0.15), 5.0),
            (&self.before, Color::rgb(0.6, 0.62, 0.66), 2.0),
        ] {
            let mut x = left;
            for point in points {
                let high = (point.y / SCALE).floor().clamp(0.0, GRAPH.y - 10.0);
                ctx.ui_rect(Rect::new(x, foot - high, wide, high), color);
                x += 6.0;
            }
        }
        let place = ctx.assembly_place(cart, "engine").unwrap_or_default();
        let high = (place.wear * (GRAPH.y - 10.0)).floor();
        let color = if place.failed {
            Color::rgb(1.0, 0.25, 0.2)
        } else {
            Color::rgb(0.3, 0.9, 0.35)
        };
        let bar = Rect::new(left + GRAPH.x + 8.0, foot - high, 22.0, high);
        ctx.ui_rect(bar, color);
    }
}

/// Sets springs until they are as stiff as the parts allow.
#[system(stage = fixed_update, after = "assembly state")]
fn stiffen(mut carts: Query<&mut VehicleSetup>, mut tally: ResMut<Tally>) {
    for setup in &mut carts {
        if setup.front_spring < 45_000.0 {
            setup.front_spring = 60_000.0;
            tally.stiffened += 1;
        }
    }
}

#[system(stage = fixed_update, after = "parts.wear", on_event = "parts.Failed")]
fn broke(events: Events, mut tally: ResMut<Tally>) {
    for part in events.iter().filter_map(|e| e.data::<PartFailed>()) {
        tally.failed += 1;
        tally.place = part.place;
    }
}

ackee::module!("assembly_rust", [Workshop], resources: [Tally], systems: [stiffen, broke]);
