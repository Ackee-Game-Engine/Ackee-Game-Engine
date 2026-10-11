//! The reach probe in Rust (Phase 36). `samples/reach_cpp` is the same `Prober` in C++20 and
//! `samples/reach_graph` the same as a graph; all three run `samples/reach_assets` and must
//! write the same globals, which is how the graph's engine nodes are held to the SDKs.

use ackee::prelude::*;

/// Spawns and parents a child, pushes the crate on the tenth tick, and from then on writes a
/// ray's hit (whether it hit, the entity, where and how far), the crate's velocity and position
/// and its own children into globals; the crate's velocity on the twelfth tick, while it is
/// sliding, is kept apart, so the report holds one that is not zero.
#[derive(Component, Debug, Default)]
pub struct Prober {
    ticks: i32,
    child: Option<Entity>,
}

impl Behaviour for Prober {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        let child = ctx.spawn();
        let probe = ctx.find_entity("Probe");
        ctx.set_parent(child, probe, true);
        self.child = Some(child);
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        self.ticks += 1;
        if self.ticks < 10 {
            return;
        }
        let Some(crate_) = ctx.find_entity("Crate") else {
            return;
        };
        if self.ticks == 10 {
            ctx.apply_impulse(crate_, Vec3::new(0.0, 0.0, 2.0));
            ctx.set_global("pushed", 1.0);
        }
        let me = ctx.entity();
        let hit = ctx.raycast_layers(
            Vec3::new(2.0, 5.0, 0.0),
            Vec3::new(0.0, -1.0, 0.0),
            10.0,
            Some(me),
            LayerMask::ALL,
        );
        ctx.set_global("ray_distance", f64::from(hit.map_or(0.0, |h| h.distance)));
        ctx.set_global("ray_normal_y", f64::from(hit.map_or(0.0, |h| h.normal.y)));
        ctx.set_global("ray_hit", if hit.is_some() { 1.0 } else { 0.0 });
        let point = hit.map_or(Vec3::ZERO, |h| h.point);
        ctx.set_global("ray_x", f64::from(point.x));
        ctx.set_global("ray_y", f64::from(point.y));
        ctx.set_global("ray_z", f64::from(point.z));
        let on_crate = hit.is_some_and(|h| h.entity == crate_);
        ctx.set_global("ray_on_crate", if on_crate { 1.0 } else { 0.0 });
        let velocity = ctx.velocity(crate_).unwrap_or(Vec3::ZERO);
        ctx.set_global("crate_vz", f64::from(velocity.z));
        if self.ticks == 12 {
            ctx.set_global("crate_vz_moving", f64::from(velocity.z));
        }
        let at = ctx.transform_of(crate_).map_or(0.0, |t| t.translation.x);
        ctx.set_global("crate_x", f64::from(at));
        let children = ctx.children_of(me).len() as i32;
        ctx.set_global("children", f64::from(children));
        let alive = self.child.is_some_and(|c| ctx.is_alive(c));
        ctx.set_global("child_alive", if alive { 1.0 } else { 0.0 });
    }
}

ackee::module!("reach_rust", [Prober]);
