//! Erosion: hydraulic by the virtual-pipes model, thermal to an angle of repose, and droplets
//! for fine gullies.
//!
//! All of them work on a field of normalized heights with the sample spacing and height range
//! in metres, so a slope means the same on any terrain. Each runs a fixed number of iterations,
//! and every iteration computes each cell from the previous iteration's state alone (Jacobi
//! style, gathering from its neighbours rather than scattering into them), so the cells can be
//! computed in parallel and in any order and give the same bits.
//!
//! **Reach.** Because a cell only ever reads its neighbours, its value after `n` iterations
//! depends only on the field within a fixed distance of it ([`hydraulic_reach`],
//! [`thermal_reach`], [`droplet_reach`]). A region evaluated with that much margin gives
//! exactly the cells the whole terrain evaluated at once would, which is what lets generator
//! graphs be evaluated a tile at a time without seams (`graph.rs`).
//!
//! Material is moved, never made: what one cell loses its neighbours gain, and the hydraulic
//! pass carries what it holds in suspension until it is deposited.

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

/// How far a hydraulic pass reaches: a cell's outflow reads its neighbours, its water the
/// neighbours' outflow, and its sediment what the neighbours' water carried, so three samples
/// an iteration.
pub fn hydraulic_reach(settings: &Hydraulic) -> usize {
    3 * settings.iterations as usize
}

/// How far a thermal pass reaches: what a cell gains depends on its neighbours' slopes, which
/// read theirs, so two samples an iteration.
pub fn thermal_reach(iterations: u32) -> usize {
    2 * iterations as usize
}

/// How far a droplet pass reaches: a drop that can touch a cell starts within its lifetime (and
/// the corners it spreads over) of it, and reads the ground as far again beyond its start.
pub fn droplet_reach(lifetime: u32, rounds: u32) -> usize {
    rounds.max(1) as usize * (2 * lifetime as usize + 5)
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

/// Each cell of `out` from its index, in parallel; the result does not depend on how the cells
/// are split between threads.
fn cells<T: Send>(out: &mut [T], f: impl Fn(usize) -> T + Send + Sync) {
    const CHUNK: usize = 8192;
    ackee_core::tasks::par_chunks_mut(out, CHUNK, |start, slice| {
        for (k, cell) in slice.iter_mut().enumerate() {
            *cell = f(start + k);
        }
    });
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
    let neighbours = move |i: usize| -> [Option<usize>; 4] {
        let (x, z) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (z > 0).then(|| i - w),
            (z + 1 < h).then(|| i + w),
        ]
    };
    let mut next_flux = vec![[0.0f32; 4]; n];
    let mut next_water = vec![0.0f32; n];
    let mut speed = vec![0.0f32; n];
    let mut next = vec![(0.0f32, 0.0f32); n];
    let mut leaving = vec![(0.0f32, 0.0f32); n];
    let mut moved = vec![0.0f32; n];
    for _ in 0..settings.iterations {
        for cell in water.iter_mut() {
            *cell += settings.rain * dt;
        }
        // Outflow from the height difference of ground and water.
        {
            let (ground, water, flux) = (&ground, &water, &flux);
            cells(&mut next_flux, |i| {
                let surface = ground[i] + water[i];
                let mut out = [0.0f32; 4];
                for (k, neighbour) in neighbours(i).into_iter().enumerate() {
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
                out.map(|o| o * scale)
            });
        }
        std::mem::swap(&mut flux, &mut next_flux);
        // Water moves; its speed decides what it can carry.
        {
            let (water, flux) = (&water, &flux);
            cells(&mut next_water, |i| {
                let incoming: f32 = neighbours(i)
                    .iter()
                    .enumerate()
                    .filter_map(|(k, j)| j.map(|j| flux[j][k ^ 1]))
                    .sum();
                let outgoing: f32 = flux[i].iter().sum();
                let volume = dt * (incoming - outgoing);
                (water[i] + volume * spacing / area).max(0.0)
            });
        }
        {
            let (water, next_water, flux) = (&water, &next_water, &flux);
            cells(&mut speed, |i| {
                let around = neighbours(i);
                let flow_x = (around[0].map_or(0.0, |j| flux[j][1]) - flux[i][0] + flux[i][1]
                    - around[1].map_or(0.0, |j| flux[j][0]))
                    * 0.5;
                let flow_z = (around[2].map_or(0.0, |j| flux[j][3]) - flux[i][2] + flux[i][3]
                    - around[3].map_or(0.0, |j| flux[j][2]))
                    * 0.5;
                let depth = ((water[i] + next_water[i]) * 0.5).max(1e-4);
                (flow_x * flow_x + flow_z * flow_z).sqrt() / (spacing * depth)
            });
        }
        std::mem::swap(&mut water, &mut next_water);
        // Erode or deposit towards what the water can carry, which grows with the slope.
        {
            let (ground, sediment, speed) = (&ground, &sediment, &speed);
            cells(&mut next, |i| {
                let (x, z) = (i % w, i / w);
                let slope = {
                    let left = ground[z * w + x.saturating_sub(1)];
                    let right = ground[z * w + (x + 1).min(w - 1)];
                    let up = ground[z.saturating_sub(1) * w + x];
                    let down = ground[(z + 1).min(h - 1) * w + x];
                    let gx = (right - left) / (2.0 * spacing);
                    let gz = (down - up) / (2.0 * spacing);
                    (gx * gx + gz * gz).sqrt() / (1.0 + gx * gx + gz * gz).sqrt()
                };
                let capacity = settings.capacity * slope.max(0.05) * speed[i];
                if capacity > sediment[i] {
                    let taken = settings.dissolve * (capacity - sediment[i]) * dt;
                    (ground[i] - taken, sediment[i] + taken)
                } else {
                    let laid = settings.deposit * (sediment[i] - capacity) * dt;
                    (ground[i] + laid, sediment[i] - laid)
                }
            });
        }
        for (i, &(g, s)) in next.iter().enumerate() {
            ground[i] = g;
            sediment[i] = s;
        }
        // Sediment travels with the water, a share of each cell's leaving along its outflow,
        // gathered by each cell from its neighbours so the total is kept.
        {
            let (water, flux, sediment) = (&water, &flux, &sediment);
            cells(&mut leaving, |i| {
                let out: f32 = flux[i].iter().sum();
                let share = if water[i] > 1e-6 {
                    (out * dt / (water[i] * area / spacing)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                (sediment[i] * share, out)
            });
        }
        {
            let (flux, sediment, leaving) = (&flux, &sediment, &leaving);
            cells(&mut moved, |i| {
                let (carried, out) = leaving[i];
                let mut kept = if out > 0.0 {
                    sediment[i] - carried
                } else {
                    sediment[i]
                };
                for (k, j) in neighbours(i).into_iter().enumerate() {
                    if let Some(j) = j {
                        let (theirs, their_out) = leaving[j];
                        if their_out > 0.0 {
                            kept += theirs * flux[j][k ^ 1] / their_out;
                        }
                    }
                }
                kept
            });
        }
        std::mem::swap(&mut sediment, &mut moved);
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
    // Left, right, up (−Z), down (+Z): opposite directions differ in the lowest bit.
    let neighbours = move |i: usize| -> [Option<usize>; 4] {
        let (x, z) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (z > 0).then(|| i - w),
            (z + 1 < h).then(|| i + w),
        ]
    };
    // Per cell: what it sends, and how that is shared among its four neighbours.
    let mut sends = vec![(0.0f32, [0.0f32; 4], 0.0f32); ground.len()];
    let mut next = vec![0.0f32; ground.len()];
    for _ in 0..iterations {
        {
            let ground = &ground;
            cells(&mut sends, |i| {
                let here = ground[i];
                let mut excess = [0.0f32; 4];
                let mut total = 0.0;
                let mut steepest = 0.0f32;
                for (k, j) in neighbours(i).into_iter().enumerate() {
                    if let Some(j) = j {
                        let drop = here - ground[j];
                        if drop > talus {
                            excess[k] = drop - talus;
                            total += excess[k];
                            steepest = steepest.max(drop - talus);
                        }
                    }
                }
                // Half the steepest excess moves, shared by how much each neighbour is below.
                (
                    if total > 0.0 { steepest * 0.5 } else { 0.0 },
                    excess,
                    total,
                )
            });
        }
        {
            let (ground, sends) = (&ground, &sends);
            cells(&mut next, |i| {
                let mut value = ground[i] - sends[i].0;
                for (k, j) in neighbours(i).into_iter().enumerate() {
                    if let Some(j) = j {
                        let (moving, excess, total) = sends[j];
                        if excess[k ^ 1] > 0.0 {
                            value += moving * excess[k ^ 1] / total;
                        }
                    }
                }
                value
            });
        }
        std::mem::swap(&mut ground, &mut next);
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

/// Droplet erosion: drops of water run downhill picking up and setting down sediment for up to
/// `lifetime` steps, carving fine gullies where the virtual pipes make broad valleys.
///
/// A drop starts at a sample when a draw seeded by the sample's place in the whole terrain (the
/// field's `origin` gives it) passes, about `per_tile` drops for every 256 × 256 samples, in
/// `rounds` rounds. In a round every drop runs over the ground as the round began and what they
/// carve is added up drop by drop in the order of their starting samples, so a cell's value
/// depends only on the ground within [`droplet_reach`] of it, however the terrain is cut up.
pub fn droplets(height: &Field, per_tile: u32, lifetime: u32, rounds: u32, seed: u32) -> Eroded {
    let rounds = rounds.max(1);
    let cell = ackee_terrain::CELL_RESOLUTION as f32;
    let chance = per_tile as f32 / (cell * cell) / rounds as f32;
    let mut ground = height.clone();
    for round in 0..rounds {
        let round_seed = seed ^ round.wrapping_mul(0x9E37_79B9);
        let mut starts = Vec::new();
        for z in 0..ground.height {
            for x in 0..ground.width {
                let (gx, gz) = (
                    (ground.origin.0 + x as i64) as i32,
                    (ground.origin.1 + z as i64) as i32,
                );
                if noise::uniform(gx, gz, round_seed) < chance {
                    starts.push((
                        (i64::from(gx), i64::from(gz)),
                        (
                            noise::uniform(gx, gz, round_seed ^ 0x68E3_1DA4),
                            noise::uniform(gx, gz, round_seed ^ 0xB529_7A4D),
                        ),
                    ));
                }
            }
        }
        let snapshot = &ground;
        let carved = ackee_core::tasks::par_map(starts, |(anchor, offset)| {
            run_drop(snapshot, anchor, offset, lifetime)
        });
        for puts in carved {
            for (i, amount) in puts {
                ground.data[i as usize] += amount;
            }
        }
    }
    let (wear, deposition) = wear_and_deposition(height, &ground);
    Eroded {
        height: ground,
        wear,
        deposition,
    }
}

/// One drop over `ground` from sample `anchor` of the whole terrain plus `offset`: what it takes
/// from and lays on each cell, in order. Its position is kept as that whole sample and a small
/// offset from it, never in the field's own coordinates, so the same drop rounds the same way
/// whichever region holds it.
fn run_drop(
    ground: &Field,
    anchor: (i64, i64),
    offset: (f32, f32),
    lifetime: u32,
) -> Vec<(u32, f32)> {
    let width = ground.width;
    let local = |a: i64, o: f32, origin: i64| a + o.floor() as i64 - origin;
    let index = |x: i64, z: i64| (z as usize * width + x as usize) as u32;
    let mut puts = Vec::new();
    let (mut ox, mut oz) = offset;
    let (mut dx, mut dz) = (0.0f32, 0.0f32);
    let mut speed = 1.0f32;
    let mut water = 1.0f32;
    let mut sediment = 0.0f32;
    for _ in 0..lifetime {
        let (cx, cz) = (
            local(anchor.0, ox, ground.origin.0),
            local(anchor.1, oz, ground.origin.1),
        );
        if cx < 0 || cz < 0 || cx + 1 >= ground.width as i64 || cz + 1 >= ground.height as i64 {
            break;
        }
        let (fx, fz) = (ox - ox.floor(), oz - oz.floor());
        let h00 = ground.data[index(cx, cz) as usize];
        let h10 = ground.data[index(cx + 1, cz) as usize];
        let h01 = ground.data[index(cx, cz + 1) as usize];
        let h11 = ground.data[index(cx + 1, cz + 1) as usize];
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
        let (nox, noz) = (ox + dx, oz + dz);
        let (nx, nz) = (
            local(anchor.0, nox, ground.origin.0),
            local(anchor.1, noz, ground.origin.1),
        );
        if nx < 0 || nz < 0 || nx + 1 >= ground.width as i64 || nz + 1 >= ground.height as i64 {
            break;
        }
        let there = ground.data[index(nx, nz) as usize];
        let drop = here - there;
        let capacity = (drop * speed * water * 4.0).max(1e-4);
        // Spread over the four corners by the bilinear weights.
        let mut put = |amount: f32| {
            for (cx2, cz2, weight) in [
                (cx, cz, (1.0 - fx) * (1.0 - fz)),
                (cx + 1, cz, fx * (1.0 - fz)),
                (cx, cz + 1, (1.0 - fx) * fz),
                (cx + 1, cz + 1, fx * fz),
            ] {
                puts.push((index(cx2, cz2), amount * weight));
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
        ox = nox;
        oz = noz;
    }
    // What a drop still carries when it stops settles where it stopped.
    let (cx, cz) = (
        local(anchor.0, ox, ground.origin.0).clamp(0, ground.width as i64 - 1),
        local(anchor.1, oz, ground.origin.1).clamp(0, ground.height as i64 - 1),
    );
    if sediment != 0.0 {
        puts.push((index(cx, cz), sediment));
    }
    puts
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
            ("droplets", droplets(&field, 20_000, 40, 2, 7).height.sum()),
        ] {
            let error = (after - before).abs() / before;
            assert!(error < 1e-3, "{what} changed the material by {error}");
        }
        // And each did something.
        let eroded = thermal(&field, 2.0, 100.0, 20, 25.0);
        assert!(eroded.wear.sum() > 0.0 && eroded.deposition.sum() > 0.0);
        let carved = droplets(&field, 20_000, 40, 2, 7);
        assert!(carved.wear.sum() > 0.0 && carved.deposition.sum() > 0.0);
    }

    #[test]
    fn erosion_is_deterministic() {
        let field = hill(32);
        let settings = Hydraulic {
            iterations: 20,
            ..Default::default()
        };
        let a = hydraulic(&field, 2.0, 100.0, settings);
        let b = hydraulic(&field, 2.0, 100.0, settings);
        assert_eq!(a.height, b.height);
        assert_eq!(
            droplets(&field, 20_000, 30, 2, 1).height,
            droplets(&field, 20_000, 30, 2, 1).height
        );
    }

    /// The reach each pass claims is enough: a window cut out of a field with that much margin
    /// erodes its middle exactly as the whole field does.
    #[test]
    fn a_window_with_the_reach_as_margin_erodes_like_the_whole() {
        let field = Field::from_fn((0, 0), 96, 96, |x, z| {
            0.4 + crate::noise::fractal(
                crate::noise::Fractal::Fbm,
                x as f32 * 0.05,
                z as f32 * 0.05,
                11,
                5,
                2.0,
                0.5,
            ) * 0.3
        });
        let core = crate::field::Rect::new(44, 44, 8, 8);
        let check = |what: &str, reach: usize, erode: &dyn Fn(&Field) -> Field| {
            let whole = erode(&field).window(core);
            let window = field.window(core.grow(reach).intersect(field.rect()));
            assert_eq!(erode(&window).window(core), whole, "{what}");
            // And with no margin it is not the same, so the test can fail.
            assert_ne!(erode(&field.window(core)), whole, "{what} with no margin");
        };
        let settings = Hydraulic {
            iterations: 6,
            ..Default::default()
        };
        check("hydraulic", hydraulic_reach(&settings), &|f| {
            hydraulic(f, 4.0, 300.0, settings).height
        });
        check("thermal", thermal_reach(9), &|f| {
            thermal(f, 4.0, 300.0, 9, 30.0).height
        });
        check("droplets", droplet_reach(8, 2), &|f| {
            droplets(f, 40_000, 8, 2, 5).height
        });
    }
}
