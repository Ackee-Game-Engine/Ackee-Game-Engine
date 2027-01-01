//! The tunnels sample (ABI 1.60) in Rust: a road through the island's highest hill.
//!
//! `Diggings` surveys the two ends of a road either side of the hill, levels a short approach
//! to each ([`Context::terrain_flatten_path`]) and builds the tunnel between them
//! ([`Context::terrain_tunnel_create`]). The engine cuts the hillside open where the road runs
//! into it, lines the tube and frames both openings.
//!
//! - X fades the ground away and back ([`Context::terrain_set_xray`]), to see the tunnel in the
//!   hill.
//! - R removes the tunnel, which fills its openings, and builds it again.
//! - The system `widths` finds tunnels with a query, as any system may: it keeps their total
//!   length in the global `tunnel_metres`.

use ackee::prelude::*;

/// Points along the road.
const POINTS: usize = 33;

/// Digs the tunnel.
#[derive(Component, Debug)]
pub struct Diggings {
    /// The road's ends; their heights are the ground's.
    #[property]
    from: Vec3,
    #[property]
    to: Vec3,
    /// How far the road bows sideways in the middle, in metres.
    #[property]
    bow: f32,
    /// Half the tunnel's width, in metres.
    #[property]
    radius: f32,
    /// How much of the ground is seen through at the start, 0 to 1.
    #[property]
    xray: f32,
    path: Vec<Vec3>,
    tunnel: Option<Entity>,
    done: bool,
}

impl Default for Diggings {
    fn default() -> Self {
        Self {
            from: Vec3::new(-135.0, 0.0, 0.0),
            to: Vec3::new(135.0, 0.0, 0.0),
            bow: 18.0,
            radius: 5.0,
            xray: 0.0,
            path: Vec::new(),
            tunnel: None,
            done: false,
        }
    }
}

/// The road: from one end to the other, bowing `bow` metres sideways, climbing evenly.
pub fn road(from: Vec3, to: Vec3, bow: f32) -> Vec<Vec3> {
    let along = to - from;
    let side = Vec3::new(-along.z, 0.0, along.x).normalize_or_zero();
    (0..POINTS)
        .map(|i| {
            let t = i as f32 / (POINTS - 1) as f32;
            from + along * t + side * bow * (std::f32::consts::PI * t).sin()
        })
        .collect()
}

impl Diggings {
    fn survey(&self, ctx: &Context<'_>) -> Option<Vec<Vec3>> {
        let on_ground = |p: Vec3| Some(Vec3::new(p.x, ctx.terrain_height_at(p.x, p.z)?, p.z));
        Some(road(on_ground(self.from)?, on_ground(self.to)?, self.bow))
    }

    fn dig(&mut self, ctx: &mut Context<'_>) {
        self.tunnel = ctx.terrain_tunnel_create(&self.path, self.radius, &[]);
        if self.tunnel.is_none() {
            ctx.log(LogLevel::Warn, "no hill on the road");
        }
    }

    /// Lamps under the crown, every 24 metres. The engine's own query data could dim them.
    fn hang_lamps(&self, ctx: &mut Context<'_>) {
        for point in self.path.iter().skip(4).step_by(3).take(9) {
            let at = Transform::from_translation(*point + Vec3::Y * (self.radius * 1.1));
            ctx.spawn_prefab("prefabs/tunnel_lamp.ron", &at);
        }
    }

    /// What the tunnel did, for the report: whether the road is clear from end to end, and the
    /// floor and the hilltop over its middle.
    fn measure(&self, ctx: &mut Context<'_>) {
        let middle = self.path[POINTS / 2];
        let mut clear = true;
        for pair in self.path.windows(2) {
            let (a, b) = (pair[0] + Vec3::Y * 1.5, pair[1] + Vec3::Y * 1.5);
            let way = b - a;
            clear &= ctx
                .raycast(a, way.normalize(), way.length(), None)
                .is_none();
        }
        let down = ctx.raycast(middle + Vec3::Y * 2.0, -Vec3::Y, 10.0, None);
        let up = ctx.raycast(middle + Vec3::Y * 2.0, Vec3::Y, 40.0, None);
        ctx.set_global("road_clear", f64::from(u8::from(clear)));
        ctx.set_global(
            "floor",
            down.map_or(-1.0, |hit| f64::from(2.0 - hit.distance)),
        );
        ctx.set_global(
            "headroom",
            up.map_or(-1.0, |hit| f64::from(2.0 + hit.distance)),
        );
        let hill = ctx.terrain_height_at(middle.x, middle.z);
        ctx.set_global("hill_over", hill.map_or(-1.0, |h| f64::from(h - middle.y)));
    }
}

impl Behaviour for Diggings {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        if !ctx.has_tunnels() {
            return;
        }
        if self.path.is_empty() {
            // The ground streams in over the first frames.
            let Some(path) = self.survey(ctx) else {
                return;
            };
            // A level approach to each end, cleared of trees.
            let last = path.len() - 1;
            for end in [&path[..3], &path[last - 2..]] {
                ctx.terrain_flatten_path(end, self.radius * 2.0 + 4.0, 10.0, TerrainClear::ALL);
            }
            self.path = path;
            self.dig(ctx);
            self.hang_lamps(ctx);
            ctx.terrain_set_xray(self.xray);
        } else if !self.done {
            self.done = true;
        } else {
            self.measure(ctx);
        }
        if ctx.key_pressed(Key::X) {
            self.xray = if self.xray > 0.0 { 0.0 } else { 0.8 };
            ctx.terrain_set_xray(self.xray);
        }
        if ctx.key_pressed(Key::R) {
            match self.tunnel.take() {
                Some(tunnel) => {
                    ctx.terrain_tunnel_remove(tunnel);
                }
                None => self.dig(ctx),
            }
        }
    }
}

/// How much tunnel there is, from the components.
#[system(stage = update, main_thread)]
fn widths(ctx: &SystemCtx, mut tunnels: Query<&Tunnel>) {
    let metres: f32 = tunnels.iter().map(|tunnel| tunnel.length).sum();
    ctx.engine().set_global("tunnel_metres", f64::from(metres));
}

ackee::module!("tunnels_rust", [Diggings], systems: [widths]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_road_bows_between_its_ends() {
        let (from, to) = (Vec3::new(-10.0, 1.0, 0.0), Vec3::new(10.0, 3.0, 0.0));
        let path = road(from, to, 4.0);
        assert!((path[0] - from).length() < 1e-4 && (path[POINTS - 1] - to).length() < 1e-4);
        let middle = path[POINTS / 2];
        assert!((middle.y - 2.0).abs() < 1e-4 && (middle.z - 4.0).abs() < 1e-4);
    }
}
