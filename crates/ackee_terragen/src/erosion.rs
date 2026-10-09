//! Erosion: hydraulic by the virtual-pipes model, thermal to an angle of repose, and droplets
//! for fine gullies.
//!
//! All of them work on a field of normalized heights with the sample spacing and height range
//! in metres, so a slope means the same on any terrain. Each runs a fixed number of iterations
//! in a fixed order, and the hydraulic and thermal passes update every cell from the previous
//! iteration's state (Jacobi style), so the result does not depend on the order cells are
//! visited in. Material is moved, never made: what one cell loses its neighbours gain, and the
//! hydraulic pass carries what it holds in suspension until it is deposited.

use crate::field::Field;
use crate::noise;

/// The virtual-pipes model's settings (Mei, Decaudin and Hu 2007).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Hydraulic {
    pub iterations: u32,
    /// Water added to every cell each iteration, in metres.
    pub rain: f32,
    /// The fraction of water that evaporates each iteration.
    pub evaporation: f32,
    /// How much sediment a unit of water moving at unit speed can carry.
    pub capacity: f32,
    /// How fast the ground dissolves where the water can carry more, and how fast sediment
    /// settles where it carries too much.
    pub dissolve: f32,
    pub deposit: f32,
    /// The time step, in seconds.
    pub step: f32,
}

impl Default for Hydraulic {
    fn default() -> Self {
        Self {
            iterations: 80,
            rain: 0.01,
            evaporation: 0.02,
            capacity: 0.05,
            dissolve: 0.3,
            deposit: 0.3,
            step: 0.05,
        }
    }
}

/// What an erosion pass leaves: the new heights, and where it wore ground away and laid it
/// down (normalized heights), for masks.
#[derive(Debug, Clone)]
pub struct Eroded {
    pub height: Field,
    pub wear: Field,
    pub deposition: Field,
}

fn wear_and_deposition(before: &Field, after: &Field) -> (Field, Field) {
    (
        before.zip(after, |b, a| (b - a).max(0.0)),
        before.zip(after, |b, a| (a - b).max(0.0)),
    )
}

/// Hydraulic erosion. `spacing` is metres between samples, `range` the metres a normalized
/// height of 1 is.
pub fn hydraulic(height: &Field, spacing: f32, range: f32, settings: Hydraulic) -> Eroded {
    const GRAVITY: f32 = 9.81;
    let (w, h) = (height.width, height.height);
    let n = w * h;
    // In metres for the physics, back to normalized at the end.
    let mut ground: Vec<f32> = height.data.iter().map(|&v| v * range).collect();
    let mut water = vec![0.0f32; n];
    let mut sediment = vec![0.0f32; n];
    // Outflow to the left, right, up (−Z) and down (+Z) neighbours.
    let mut flux = vec![[0.0f32; 4]; n];
    let dt = settings.step;
    let area = spacing * spacing;
    let index = |x: usize, z: usize| z * w + x;
    let neighbours = |x: usize, z: usize| -> [Option<usize>; 4] {
        [
            (x > 0).then(|| index(x - 1, z)),
            (x + 1 < w).then(|| index(x + 1, z)),
            (z > 0).then(|| index(x, z - 1)),
            (z + 1 < h).then(|| index(x, z + 1)),
        ]
    };
    for _ in 0..settings.iterations {
        for cell in water.iter_mut() {
            *cell += settings.rain * dt;
        }
        // Outflow from the height difference of ground and water.
        let mut next_flux = flux.clone();
        for z in 0..h {
            for x in 0..w {
                let i = index(x, z);
                let surface = ground[i] + water[i];
                let mut out = [0.0f32; 4];
                for (k, neighbour) in neighbours(x, z).into_iter().enumerate() {
                    if let Some(j) = neighbour {
                        let drop = surface - (ground[j] + water[j]);
                        out[k] = (flux[i][k] + dt * GRAVITY * drop / spacing).max(0.0);
                    }
                }
                // No cell sends more water than it has.
                let total: f32 = out.iter().sum::<f32>() * dt;
                let scale = if total > water[i] * area / spacing && total > 0.0 {
                    (water[i] * area / spacing / total).min(1.0)
                } else {
                    1.0
                };
                next_flux[i] = out.map(|o| o * scale);
            }
        }
        flux = next_flux;
        // Water moves; its speed decides what it can carry.
        let mut next_water = water.clone();
        let mut speed = vec![0.0f32; n];
        for z in 0..h {
            for x in 0..w {
                let i = index(x, z);
                let around = neighbours(x, z);
                let incoming: f32 = around
                    .iter()
                    .enumerate()
                    .filter_map(|(k, j)| j.map(|j| flux[j][k ^ 1]))
                    .sum();
                let outgoing: f32 = flux[i].iter().sum();
                let volume = dt * (incoming - outgoing);
                next_water[i] = (water[i] + volume * spacing / area).max(0.0);
                let flow_x = (around[0].map_or(0.0, |j| flux[j][1]) - flux[i][0] + flux[i][1]
                    - around[1].map_or(0.0, |j| flux[j][0]))
                    * 0.5;
                let flow_z = (around[2].map_or(0.0, |j| flux[j][3]) - flux[i][2] + flux[i][3]
                    - around[3].map_or(0.0, |j| flux[j][2]))
                    * 0.5;
                let depth = ((water[i] + next_water[i]) * 0.5).max(1e-4);
                speed[i] = (flow_x * flow_x + flow_z * flow_z).sqrt() / (spacing * depth);
            }
        }
        water = next_water;
        // Erode or deposit towards what the water can carry, which grows with the slope.
        for z in 0..h {
            for x in 0..w {
                let i = index(x, z);
                let slope = {
                    let left = ground[index(x.saturating_sub(1), z)];
                    let right = ground[index((x + 1).min(w - 1), z)];
                    let up = ground[index(x, z.saturating_sub(1))];
                    let down = ground[index(x, (z + 1).min(h - 1))];
                    let gx = (right - left) / (2.0 * spacing);
                    let gz = (down - up) / (2.0 * spacing);
                    (gx * gx + gz * gz).sqrt() / (1.0 + gx * gx + gz * gz).sqrt()
                };
                let capacity = settings.capacity * slope.max(0.05) * speed[i];
                if capacity > sediment[i] {
                    let taken = settings.dissolve * (capacity - sediment[i]) * dt;
                    ground[i] -= taken;
                    sediment[i] += taken;
                } else {
                    let laid = settings.deposit * (sediment[i] - capacity) * dt;
                    ground[i] += laid;
                    sediment[i] -= laid;
                }
            }
        }
        // Sediment travels with the water, carried back along the flow (semi-Lagrangian),
        // gathered so the total is kept.
        let mut moved = vec![0.0f32; n];
        for z in 0..h {
            for x in 0..w {
                let i = index(x, z);
                let out: f32 = flux[i].iter().sum();
                let leaving = if water[i] > 1e-6 {
                    (out * dt / (water[i] * area / spacing)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let carried = sediment[i] * leaving;
                moved[i] += sediment[i] - carried;
                if out > 0.0 {
                    for (k, j) in neighbours(x, z).into_iter().enumerate() {
                        if let Some(j) = j {
                            moved[j] += carried * flux[i][k] / out;
                        }
                    }
                } else {
                    moved[i] += carried;
                }
            }
        }
        sediment = moved;
        for cell in water.iter_mut() {
            *cell *= 1.0 - settings.evaporation;
        }
    }
    // What is still in suspension settles where it is.
    for (g, s) in ground.iter_mut().zip(&sediment) {
        *g += s;
    }
    let after = Field {
        data: ground.iter().map(|&g| g / range).collect(),
        ..height.clone()
    };
    let (wear, deposition) = wear_and_deposition(height, &after);
    Eroded {
        height: after,
        wear,
        deposition,
    }
}

/// Thermal erosion: wherever ground is steeper than `angle` degrees, a share of the excess
/// slides to the lower neighbours.
pub fn thermal(height: &Field, spacing: f32, range: f32, iterations: u32, angle: f32) -> Eroded {
    let (w, h) = (height.width, height.height);
    let talus = crate::math::tan(angle.to_radians()) * spacing / range;
    let mut ground = height.data.clone();
    const OFFSETS: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
    for _ in 0..iterations {
        let mut change = vec![0.0f32; ground.len()];
        for z in 0..h as i64 {
            for x in 0..w as i64 {
                let i = (z as usize) * w + x as usize;
                let here = ground[i];
                let mut excess = [0.0f32; 4];
                let mut total = 0.0;
                let mut steepest = 0.0f32;
                for (k, (dx, dz)) in OFFSETS.iter().enumerate() {
                    let (nx, nz) = (x + dx, z + dz);
                    if nx < 0 || nz < 0 || nx >= w as i64 || nz >= h as i64 {
                        continue;
                    }
                    let drop = here - ground[nz as usize * w + nx as usize];
                    if drop > talus {
                        excess[k] = drop - talus;
                        total += excess[k];
                        steepest = steepest.max(drop - talus);
                    }
                }
                if total <= 0.0 {
                    continue;
                }
                // Half the steepest excess moves, shared by how much each neighbour is below.
                let moving = steepest * 0.5;
                change[i] -= moving;
                for (k, (dx, dz)) in OFFSETS.iter().enumerate() {
                    if excess[k] > 0.0 {
                        let j = (z + dz) as usize * w + (x + dx) as usize;
                        change[j] += moving * excess[k] / total;
                    }
                }
            }
        }
        for (g, c) in ground.iter_mut().zip(&change) {
            *g += c;
        }
    }
    let after = Field {
        data: ground,
        ..height.clone()
    };
    let (wear, deposition) = wear_and_deposition(height, &after);
    Eroded {
        height: after,
        wear,
        deposition,
    }
}

/// Droplet erosion: `droplets` drops of water, each from a seeded place, run downhill picking
/// up and setting down sediment for up to `lifetime` steps. Fine gullies where the virtual
/// pipes make broad valleys. The drops run one after another in a fixed order.
pub fn droplets(height: &Field, droplets: u32, lifetime: u32, seed: u32) -> Eroded {
    let (w, h) = (height.width as f32, height.height as f32);
    let mut ground = height.clone();
    let index = |x: usize, z: usize, width: usize| z * width + x;
    for drop in 0..droplets {
        let mut x = noise::uniform(drop as i32, 1, seed) * (w - 2.0) + 0.5;
        let mut z = noise::uniform(drop as i32, 2, seed) * (h - 2.0) + 0.5;
        let (mut dx, mut dz) = (0.0f32, 0.0f32);
        let mut speed = 1.0f32;
        let mut water = 1.0f32;
        let mut sediment = 0.0f32;
        for _ in 0..lifetime {
            let (cx, cz) = (x as usize, z as usize);
            if cx + 1 >= ground.width || cz + 1 >= ground.height {
                break;
            }
            let (fx, fz) = (x - cx as f32, z - cz as f32);
            let width = ground.width;
            let h00 = ground.data[index(cx, cz, width)];
            let h10 = ground.data[index(cx + 1, cz, width)];
            let h01 = ground.data[index(cx, cz + 1, width)];
            let h11 = ground.data[index(cx + 1, cz + 1, width)];
            let gx = (h10 - h00) * (1.0 - fz) + (h11 - h01) * fz;
            let gz = (h01 - h00) * (1.0 - fx) + (h11 - h10) * fx;
            let here = h00 * (1.0 - fx) * (1.0 - fz)
                + h10 * fx * (1.0 - fz)
                + h01 * (1.0 - fx) * fz
                + h11 * fx * fz;
            // Inertia: keep some of the last direction.
            dx = dx * 0.3 - gx * 0.7;
            dz = dz * 0.3 - gz * 0.7;
            let length = (dx * dx + dz * dz).sqrt();
            if length < 1e-7 {
                break;
            }
            dx /= length;
            dz /= length;
            let (nx, nz) = (x + dx, z + dz);
            if nx < 0.0 || nz < 0.0 || nx >= w - 1.0 || nz >= h - 1.0 {
                break;
            }
            let there = ground.get_clamped(nx as i64, nz as i64);
            let drop = here - there;
            let capacity = (drop * speed * water * 4.0).max(1e-4);
            let mut put = |amount: f32| {
                // Spread over the four corners by the bilinear weights.
                for (cx2, cz2, weight) in [
                    (cx, cz, (1.0 - fx) * (1.0 - fz)),
                    (cx + 1, cz, fx * (1.0 - fz)),
                    (cx, cz + 1, (1.0 - fx) * fz),
                    (cx + 1, cz + 1, fx * fz),
                ] {
                    ground.data[index(cx2, cz2, width)] += amount * weight;
                }
            };
            if sediment > capacity || drop < 0.0 {
                let laid = if drop < 0.0 {
                    (-drop).min(sediment)
                } else {
                    (sediment - capacity) * 0.3
                };
                put(laid);
                sediment -= laid;
            } else {
                let taken = ((capacity - sediment) * 0.3).min(drop.max(0.0));
                put(-taken);
                sediment += taken;
            }
            speed = (speed * speed + drop.max(0.0) * 4.0).sqrt();
            water *= 0.99;
            x = nx;
            z = nz;
        }
        // What a drop still carries when it stops settles where it stopped.
        let (cx, cz) = (
            (x as usize).min(ground.width - 1),
            (z as usize).min(ground.height - 1),
        );
        let width = ground.width;
        ground.data[index(cx, cz, width)] += sediment;
    }
    let (wear, deposition) = wear_and_deposition(height, &ground);
    Eroded {
        height: ground,
        wear,
        deposition,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hill(size: usize) -> Field {
        Field::from_fn((0, 0), size, size, |x, z| {
            let (dx, dz) = (x as f32 - size as f32 / 2.0, z as f32 - size as f32 / 2.0);
            (1.0 - (dx * dx + dz * dz).sqrt() / (size as f32 * 0.5)).max(0.0) * 0.8
                + crate::noise::perlin(x as f32 * 0.2, z as f32 * 0.2, 3) * 0.02
        })
    }

    #[test]
    fn erosion_conserves_material() {
        let field = hill(48);
        let before = field.sum();
        for (what, after) in [
            (
                "hydraulic",
                hydraulic(
                    &field,
                    2.0,
                    100.0,
                    Hydraulic {
                        iterations: 40,
                        ..Default::default()
                    },
                )
                .height
                .sum(),
            ),
            (
                "thermal",
                thermal(&field, 2.0, 100.0, 20, 35.0).height.sum(),
            ),
            ("droplets", droplets(&field, 500, 40, 7).height.sum()),
        ] {
            let error = (after - before).abs() / before;
            assert!(error < 1e-3, "{what} changed the material by {error}");
        }
        // And it did something.
        let eroded = thermal(&field, 2.0, 100.0, 20, 25.0);
        assert!(eroded.wear.sum() > 0.0 && eroded.deposition.sum() > 0.0);
    }

    #[test]
    fn erosion_is_deterministic() {
        let field = hill(32);
        let a = hydraulic(
            &field,
            2.0,
            100.0,
            Hydraulic {
                iterations: 20,
                ..Default::default()
            },
        );
        let b = hydraulic(
            &field,
            2.0,
            100.0,
            Hydraulic {
                iterations: 20,
                ..Default::default()
            },
        );
        assert_eq!(a.height, b.height);
        assert_eq!(
            droplets(&field, 200, 30, 1).height,
            droplets(&field, 200, 30, 1).height
        );
    }
}
