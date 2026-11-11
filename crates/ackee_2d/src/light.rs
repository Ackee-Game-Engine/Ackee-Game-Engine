//! 2D lights: what a point light sees past occluders (tile chains and sprite outlines), as a
//! polygon the renderer fills with the light's falloff. Everything outside the polygon is in
//! shadow.
//!
//! The polygon is found by casting a ray toward every occluder endpoint (and a hair either
//! side of it) and around the light's circle, keeping the nearest hit of each, in angle
//! order: exact for straight occluders, and the same on every machine.

/// An occluder edge, from one point to another.
pub type Segment = ([f32; 2], [f32; 2]);

/// Rays around the circle where no occluder is.
const CIRCLE_RAYS: usize = 64;
/// The angle either side of an endpoint a ray is also cast at, to see past it.
const NUDGE: f32 = 1.0e-4;

/// The occluder edges of closed chains (tile outlines, sprite outlines), in world units.
pub fn segments_of(chains: &[Vec<[f32; 2]>]) -> Vec<Segment> {
    chains
        .iter()
        .flat_map(|chain| (0..chain.len()).map(move |i| (chain[i], chain[(i + 1) % chain.len()])))
        .collect()
}

/// The distance along a ray (origin, unit direction) to a segment, if it hits it.
fn hit(origin: [f32; 2], direction: [f32; 2], (a, b): Segment) -> Option<f32> {
    let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
    let denom = direction[0] * ey - direction[1] * ex;
    if denom.abs() < 1e-12 {
        return None;
    }
    let (ox, oy) = (a[0] - origin[0], a[1] - origin[1]);
    let t = (ox * ey - oy * ex) / denom;
    let u = (ox * direction[1] - oy * direction[0]) / denom;
    (t >= 0.0 && (-1e-6..=1.0 + 1e-6).contains(&u)).then_some(t)
}

/// The polygon a light at `origin` with `radius` sees, counter-clockwise from angle 0.
pub fn visibility(origin: [f32; 2], radius: f32, occluders: &[Segment]) -> Vec<[f32; 2]> {
    let near: Vec<Segment> = occluders
        .iter()
        .copied()
        .filter(|&(a, b)| {
            // Keep a segment whose box comes within the radius.
            let min = [a[0].min(b[0]), a[1].min(b[1])];
            let max = [a[0].max(b[0]), a[1].max(b[1])];
            let dx = (origin[0] - origin[0].clamp(min[0], max[0])).abs();
            let dy = (origin[1] - origin[1].clamp(min[1], max[1])).abs();
            dx * dx + dy * dy <= radius * radius
        })
        .collect();
    let mut angles: Vec<f32> = (0..CIRCLE_RAYS)
        .map(|i| i as f32 / CIRCLE_RAYS as f32 * std::f32::consts::TAU)
        .collect();
    for &(a, b) in &near {
        for p in [a, b] {
            let angle = (p[1] - origin[1])
                .atan2(p[0] - origin[0])
                .rem_euclid(std::f32::consts::TAU);
            angles.extend([angle - NUDGE, angle, angle + NUDGE]);
        }
    }
    let mut angles: Vec<f32> = angles
        .into_iter()
        .map(|a| a.rem_euclid(std::f32::consts::TAU))
        .collect();
    angles.sort_by(f32::total_cmp);
    angles.dedup();
    angles
        .into_iter()
        .map(|angle| {
            let direction = [angle.cos(), angle.sin()];
            let distance = near
                .iter()
                .filter_map(|&s| hit(origin, direction, s))
                .fold(radius, f32::min);
            [
                origin[0] + direction[0] * distance,
                origin[1] + direction[1] * distance,
            ]
        })
        .collect()
}

/// Whether `point` is inside a polygon (even-odd).
pub fn contains(polygon: &[[f32; 2]], point: [f32; 2]) -> bool {
    let mut inside = false;
    let n = polygon.len();
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + n - 1) % n]);
        if (a[1] > point[1]) != (b[1] > point[1])
            && point[0] < (b[0] - a[0]) * (point[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
    }
    inside
}

/// Whether a light at `origin` with `radius` reaches `point`: in range and seen past the
/// occluders.
pub fn lit(origin: [f32; 2], radius: f32, occluders: &[Segment], point: [f32; 2]) -> bool {
    let (dx, dy) = (point[0] - origin[0], point[1] - origin[1]);
    let distance = (dx * dx + dy * dy).sqrt();
    if distance > radius {
        return false;
    }
    if distance == 0.0 {
        return true;
    }
    let direction = [dx / distance, dy / distance];
    occluders
        .iter()
        .filter_map(|&s| hit(origin, direction, s))
        .all(|t| t >= distance - 1e-4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_casts_a_shadow() {
        let wall = vec![([2.0, -1.0], [2.0, 1.0])];
        assert!(lit([0.0, 0.0], 10.0, &wall, [1.0, 0.0]));
        assert!(!lit([0.0, 0.0], 10.0, &wall, [3.0, 0.0]), "behind the wall");
        assert!(lit([0.0, 0.0], 10.0, &wall, [3.0, 3.0]), "past its end");
        let polygon = visibility([0.0, 0.0], 10.0, &wall);
        assert!(contains(&polygon, [1.5, 0.0]));
        assert!(!contains(&polygon, [3.0, 0.0]));
        assert!(contains(&polygon, [3.0, 3.0]));
        assert!(!contains(&polygon, [11.0, 0.0]), "out of range");
    }

    #[test]
    fn a_mask_reaches_into_the_walls_it_meets() {
        let wall = vec![([2.0, -1.0], [2.0, 1.0])];
        let mask = mask_polygon([0.0, 0.0], 10.0, 0.5, &wall);
        assert!(contains(&mask, [2.25, 0.0]), "half a unit into the wall");
        assert!(!contains(&mask, [2.75, 0.0]), "no further");
        assert!(
            contains(&mask, [3.0, 3.0]),
            "past the wall's end, as before"
        );
        let open = mask_polygon([0.0, 0.0], 10.0, 0.5, &[]);
        assert!(
            open.iter()
                .all(|p| ((p[0] * p[0] + p[1] * p[1]).sqrt() - 10.0).abs() < 1e-3)
        );
    }

    #[test]
    fn a_light_in_a_box_sees_the_box() {
        let chain = vec![vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]];
        let polygon = visibility([0.0, 0.0], 5.0, &segments_of(&chain));
        assert!(
            polygon
                .iter()
                .all(|p| p[0].abs() <= 1.0 + 1e-4 && p[1].abs() <= 1.0 + 1e-4)
        );
        assert!(contains(&polygon, [0.9, 0.9]));
        assert_eq!(
            visibility([0.0, 0.0], 5.0, &segments_of(&chain)),
            polygon,
            "deterministic"
        );
    }
}

/// A 2D light as a scene says it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Light2dDesc {
    /// Linear RGB.
    pub color: [f32; 3],
    pub intensity: f32,
    /// How far it reaches, in world units.
    pub radius: f32,
    /// Whether tile and sprite occluders cast its shadows.
    pub shadows: bool,
    /// World units above the plane, which normal-mapped sprites are shaded from (Phase 58c).
    pub height: f32,
    /// World units the shadows' edges soften over at the light's radius; none at the light.
    pub softness: f32,
    /// World units the light reaches into the occluders it falls on, so the faces of walls
    /// toward it are lit rather than dark to their edges.
    pub penetration: f32,
}

impl Default for Light2dDesc {
    fn default() -> Self {
        Self {
            color: [1.0; 3],
            intensity: 1.0,
            radius: 5.0,
            shadows: true,
            height: 1.0,
            softness: 0.4,
            penetration: 0.5,
        }
    }
}

/// A light's mask polygon: its visibility polygon with every point where a ray met an
/// occluder pushed `penetration` further along that ray (to the radius at most), so the faces
/// of walls toward the light are lit to that depth. Rays that met nothing stay at the radius.
pub fn mask_polygon(
    origin: [f32; 2],
    radius: f32,
    penetration: f32,
    occluders: &[Segment],
) -> Vec<[f32; 2]> {
    visibility(origin, radius, occluders)
        .into_iter()
        .map(|p| {
            let (dx, dy) = (p[0] - origin[0], p[1] - origin[1]);
            let d = (dx * dx + dy * dy).sqrt();
            if d <= 0.0 || d >= radius * (1.0 - 1e-5) {
                return p;
            }
            let reach = (d + penetration.max(0.0)).min(radius) / d;
            [origin[0] + dx * reach, origin[1] + dy * reach]
        })
        .collect()
}
