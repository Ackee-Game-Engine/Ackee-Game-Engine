//! Dents: a mesh pushed in where it was hit.

use serde::{Deserialize, Serialize};

use crate::MeshInput;

/// The dents kept of one mesh: a further one deepens the nearest.
pub const MOST_DENTS: usize = 64;

/// A dent, in the space of what has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Dent {
    pub at: [f32; 3],
    /// Which way and how far it goes in, metres.
    pub push: [f32; 3],
    pub radius: f32,
}

/// Adds a dent to others, `deepest` metres deep at most. One that is mostly within another deepens
/// that.
pub fn add_dent(dents: &mut Vec<Dent>, dent: Dent, deepest: f32) {
    let depth = length(dent.push);
    if depth <= 0.0 || dent.radius <= 0.0 || deepest <= 0.0 {
        return;
    }
    let far = |d: &Dent| length(sub(d.at, dent.at));
    let nearest = (0..dents.len()).min_by(|&a, &b| far(&dents[a]).total_cmp(&far(&dents[b])));
    let held = |push: [f32; 3]| scale(push, (deepest / length(push).max(1e-6)).min(1.0));
    match nearest {
        Some(i) if far(&dents[i]) < 0.4 * dent.radius || dents.len() >= MOST_DENTS => {
            let old = &mut dents[i];
            old.push = held(add(old.push, dent.push));
            old.radius = old.radius.max(dent.radius);
        }
        _ => dents.push(Dent {
            push: held(dent.push),
            ..dent
        }),
    }
}

/// Where a point goes, no further than `deepest` from where it was.
pub fn moved(dents: &[Dent], point: [f32; 3], deepest: f32) -> [f32; 3] {
    let mut off = [0.0f32; 3];
    for dent in dents {
        let away = length(sub(point, dent.at)) / dent.radius.max(1e-3);
        if away < 1.0 {
            let share = 1.0 - away * away;
            off = add(off, scale(dent.push, share * share));
        }
    }
    let far = length(off);
    if far > deepest && far > 0.0 {
        off = scale(off, deepest / far);
    }
    add(point, off)
}

/// Dents a mesh. `into` takes a point of it into the space of the dents, and `back` a way there back
/// into the mesh's. Normals are turned with what they stand on. Whether anything moved.
pub fn dent_mesh(
    mesh: &mut MeshInput,
    dents: &[Dent],
    deepest: f32,
    into: impl Fn([f32; 3]) -> [f32; 3],
    back: impl Fn([f32; 3]) -> [f32; 3],
) -> bool {
    let mut any = false;
    for (i, p) in mesh.positions.iter_mut().enumerate() {
        let at = into(*p);
        let to = moved(dents, at, deepest);
        if to == at {
            continue;
        }
        any = true;
        // By how the space about it bends, so that vertices in one place agree at a seam.
        if let Some(normal) = mesh.normals.get_mut(i) {
            let [a, b] = across(*normal).map(|way| {
                let along = sub(into(add(*p, way)), at);
                add(way, back(slope(dents, at, along, deepest)))
            });
            *normal = unit(cross(a, b)).unwrap_or(*normal);
        }
        *p = add(*p, back(sub(to, at)));
    }
    any
}

/// How [`moved`]'s step changes along a way.
fn slope(dents: &[Dent], point: [f32; 3], way: [f32; 3], deepest: f32) -> [f32; 3] {
    let (mut off, mut by) = ([0.0f32; 3], [0.0f32; 3]);
    for dent in dents {
        let radius = dent.radius.max(1e-3);
        let away = sub(point, dent.at);
        let share = 1.0 - dot(away, away) / (radius * radius);
        if share > 0.0 {
            off = add(off, scale(dent.push, share * share));
            let steep = -4.0 * share * dot(away, way) / (radius * radius);
            by = add(by, scale(dent.push, steep));
        }
    }
    let far = length(off);
    if far > deepest && far > 0.0 {
        // Held at its deepest, it only turns.
        by = sub(by, scale(off, dot(off, by) / (far * far)));
        by = scale(by, deepest / far);
    }
    by
}

/// Two ways along a surface, whose cross product is its normal's.
fn across(normal: [f32; 3]) -> [[f32; 3]; 2] {
    let side = if normal[0].abs() < 0.6 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let a = unit(cross(side, normal)).unwrap_or(side);
    [a, cross(normal, a)]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: [f32; 3], by: f32) -> [f32; 3] {
    a.map(|v| v * by)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    add(a, scale(b, -1.0))
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let size = length(v);
    (size > 1e-12).then(|| scale(v, 1.0 / size))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> MeshInput {
        let mut mesh = MeshInput::default();
        for z in 0..=20 {
            for x in 0..=20 {
                mesh.positions
                    .push([x as f32 * 0.1 - 1.0, 0.0, z as f32 * 0.1 - 1.0]);
                mesh.normals.push([0.0, 1.0, 0.0]);
            }
        }
        for z in 0..20u32 {
            for x in 0..20u32 {
                let i = z * 21 + x;
                mesh.indices
                    .extend([i, i + 21, i + 1, i + 1, i + 21, i + 22]);
            }
        }
        mesh
    }

    const HIT: Dent = Dent {
        at: [0.0; 3],
        push: [0.0, -0.2, 0.0],
        radius: 0.5,
    };

    #[test]
    fn a_sheet_goes_in_where_it_was_hit_and_nowhere_else() {
        let mut mesh = sheet();
        let same = |p: [f32; 3]| p;
        assert!(dent_mesh(&mut mesh, &[HIT], 1.0, same, same));
        let middle = 10 * 21 + 10;
        assert!((mesh.positions[middle][1] + 0.2).abs() < 1e-5);
        assert_eq!(mesh.positions[0], [-1.0, 0.0, -1.0]);
        // Beside the middle it faces inwards, and far off it faces up as it did.
        assert!(mesh.normals[middle + 2][0] < -0.1);
        assert_eq!(mesh.normals[0], [0.0, 1.0, 0.0]);
        assert!(!dent_mesh(&mut sheet(), &[], 1.0, same, same));
        // The slope is the surface's own.
        let (a, b) = (mesh.positions[middle + 1], mesh.positions[middle + 3]);
        let steep = (b[1] - a[1]) / (b[0] - a[0]);
        let n = mesh.normals[middle + 2];
        assert!((-n[0] / n[1] - steep).abs() < 0.05, "{n:?} {steep}");
    }

    #[test]
    fn hits_in_one_place_deepen_one_dent_and_no_further_than_it_goes() {
        let mut dents = Vec::new();
        for _ in 0..10 {
            add_dent(&mut dents, HIT, 0.3);
        }
        assert_eq!(dents.len(), 1);
        assert!((length(dents[0].push) - 0.3).abs() < 1e-5);
        for i in 0..200 {
            let at = [i as f32, 0.0, 0.0];
            add_dent(&mut dents, Dent { at, ..HIT }, 0.3);
        }
        assert_eq!(dents.len(), MOST_DENTS);
        assert!(length(moved(&dents, [0.0; 3], 0.3)) <= 0.3001);
    }
}
