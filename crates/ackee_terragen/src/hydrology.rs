//! Hydrology (Phase 51b): where water gathers.
//!
//! [`flow_accumulation`] fills the field's pits (Planchon–Darboux, so every sample drains to
//! the edge), then routes each sample's rain to its steepest lower neighbour (D8), highest
//! sample first, summing what passes through. The result is log-scaled to 0..1 by the most
//! any sample gathers, so a threshold of 0.7 picks the larger streams whatever the field's
//! size.

use crate::field::Field;

const NEIGHBOURS: [(i64, i64); 8] = [
    (-1, -1),
    (0, -1),
    (1, -1),
    (-1, 0),
    (1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// The field with its pits filled, each by a tiny slope so water still finds the way out.
pub fn fill_pits(height: &Field) -> Field {
    let (w, h) = (height.width as i64, height.height as i64);
    let epsilon = 1e-6;
    let mut water = height.same_shape(f32::MAX);
    for z in 0..h {
        for x in 0..w {
            if x == 0 || z == 0 || x == w - 1 || z == h - 1 {
                water.set(x as usize, z as usize, height.get(x as usize, z as usize));
            }
        }
    }
    // Lower the water surface towards the ground until nothing changes; alternate the sweep
    // direction so it converges in a few passes.
    loop {
        let mut changed = false;
        for pass in 0..2 {
            for i in 0..h {
                for j in 0..w {
                    let (x, z) = if pass == 0 {
                        (j, i)
                    } else {
                        (w - 1 - j, h - 1 - i)
                    };
                    let here = water.get(x as usize, z as usize);
                    let ground = height.get(x as usize, z as usize);
                    if here <= ground {
                        continue;
                    }
                    for (dx, dz) in NEIGHBOURS {
                        let (nx, nz) = (x + dx, z + dz);
                        if nx < 0 || nz < 0 || nx >= w || nz >= h {
                            continue;
                        }
                        let neighbour = water.get(nx as usize, nz as usize) + epsilon;
                        if ground >= neighbour {
                            water.set(x as usize, z as usize, ground);
                            changed = true;
                            break;
                        }
                        if here > neighbour {
                            water.set(x as usize, z as usize, neighbour);
                            changed = true;
                        }
                    }
                }
            }
        }
        if !changed {
            return water;
        }
    }
}

/// How much water passes each sample, log-scaled to 0..1.
pub fn flow_accumulation(height: &Field) -> Field {
    let filled = fill_pits(height);
    let (w, h) = (filled.width, filled.height);
    let mut order: Vec<usize> = (0..w * h).collect();
    // Highest first; ties by index so the order is the same every run.
    order.sort_by(|&a, &b| filled.data[b].total_cmp(&filled.data[a]).then(a.cmp(&b)));
    let mut flow = vec![1.0f32; w * h];
    for &i in &order {
        let (x, z) = ((i % w) as i64, (i / w) as i64);
        let here = filled.data[i];
        let mut best = None;
        let mut steepest = 0.0;
        for (dx, dz) in NEIGHBOURS {
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0 || nz < 0 || nx >= w as i64 || nz >= h as i64 {
                continue;
            }
            let j = nz as usize * w + nx as usize;
            let drop = (here - filled.data[j]) / ((dx * dx + dz * dz) as f32).sqrt();
            if drop > steepest {
                steepest = drop;
                best = Some(j);
            }
        }
        if let Some(j) = best {
            flow[j] += flow[i];
        }
    }
    let most = crate::math::ln(flow.iter().copied().fold(1.0f32, f32::max)).max(1e-6);
    Field {
        data: flow.iter().map(|&f| crate::math::ln(f) / most).collect(),
        ..filled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valley_gathers_its_water() {
        // A V-shaped valley sloping down along +Z: the floor carries the most.
        let field = Field::from_fn((0, 0), 33, 33, |x, z| {
            (x as f32 - 16.0).abs() * 0.01 + (32 - z) as f32 * 0.001
        });
        let flow = flow_accumulation(&field);
        assert!(flow.get(16, 31) > 0.9, "{}", flow.get(16, 31));
        assert!(flow.get(2, 16) < 0.2);
    }

    #[test]
    fn filled_pits_drain() {
        let mut field = Field::new((0, 0), 9, 9, 1.0);
        field.set(4, 4, 0.0);
        let filled = fill_pits(&field);
        assert!(filled.get(4, 4) >= 1.0);
    }
}
