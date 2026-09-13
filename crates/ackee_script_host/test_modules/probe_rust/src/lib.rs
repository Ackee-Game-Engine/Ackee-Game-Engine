//! Probe module used by `ackee_script_host` integration tests.
//!
//! Variant `a` (default) exports `Probe` and `Despawner`; variant `b`
//! (`ACKEE_PROBE_VARIANT=b`) changes `Probe`'s behaviour and defaults, drops
//! `Despawner` and adds `Added`, to exercise hot reload.

use ackee::prelude::*;

#[derive(Component, Debug)]
pub struct Probe {
    #[property]
    ticks: i32,
    #[property]
    speed: f32,
    #[property]
    panic_on_tick: bool,
    #[property]
    offset: Vec3,
    #[property]
    variant_b: bool,
    /// Not reflected: reset to its default by a reload.
    scratch: Vec<u32>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            ticks: 0,
            speed: if cfg!(probe_variant_b) { 2.0 } else { 1.0 },
            panic_on_tick: false,
            offset: Vec3::ZERO,
            variant_b: false,
            scratch: Vec::with_capacity(4),
        }
    }
}

impl Behaviour for Probe {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.transform_mut().translation.x += 100.0;
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.ticks += 1;
        self.scratch.push(self.ticks as u32);
        if self.panic_on_tick {
            panic!("probe asked to panic");
        }
        self.variant_b = cfg!(probe_variant_b);
        let step = if cfg!(probe_variant_b) { 10.0 } else { 1.0 };
        ctx.transform_mut().translation.y += self.speed * dt * step;
    }

    fn on_end_play(&mut self, ctx: &mut Context<'_>) {
        // Leave a marker the test can find.
        let marker = ctx.spawn();
        ctx.set_transform_of(marker, &Transform::from_xyz(777.0, self.ticks as f32, 0.0));
    }
}

#[derive(Component, Debug)]
pub struct Despawner {
    #[property]
    after_ticks: i32,
    counted: i32,
}

impl Default for Despawner {
    fn default() -> Self {
        Self {
            after_ticks: 2,
            counted: 0,
        }
    }
}

impl Behaviour for Despawner {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.counted += 1;
        if self.counted >= self.after_ticks {
            let me = ctx.entity();
            ctx.despawn(me);
        }
    }
}

#[derive(Component, Debug, Default)]
pub struct Added {
    #[property]
    value: u64,
}

impl Behaviour for Added {}

#[cfg(not(probe_variant_b))]
ackee::module!("probe_rust", [Probe, Despawner]);

#[cfg(probe_variant_b)]
ackee::module!("probe_rust", [Probe, Added]);
