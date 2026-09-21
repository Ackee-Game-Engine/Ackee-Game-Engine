//! Ground for the levels that are out of doors: a heightfield, the layers painted on it, and
//! the entity that places it in a scene.
//!
//! A level describes its ground as two functions of a place - how high it is and what it is
//! made of - and those are what it keeps, because it needs them again: a dish, a boulder and a
//! pickup each have to be stood on the ground, and the ground is wherever the function says.
//! One tile is plenty: 257 samples across a few hundred metres is a sample every metre or so,
//! and a level is an arena with mountains round it, not a country.

use std::path::Path;

use ackee_terrain::tile::{MAX_LAYERS, VERTEX_RESOLUTION};
use ackee_terrain::{TerrainAsset, TerrainLayer};

use crate::scene::{Scene, entity, num};

/// An integer hash to a float in 0 to 1, so that the ground is the same ground on every machine.
fn hash(seed: u32, x: i32, z: i32) -> f32 {
    let mut h = seed as u64 ^ 0x9E37_79B9_7F4A_7C15;
    for part in [x, z] {
        h = h
            .wrapping_add(part as u32 as u64)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h ^= h >> 31;
    }
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 29;
    (h & 0xFF_FFFF) as f32 / 0xFF_FFFF as f32
}

fn value(seed: u32, x: f32, z: f32) -> f32 {
    let (cx, cz) = (x.floor(), z.floor());
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let (tx, tz) = (smooth(x - cx), smooth(z - cz));
    let corner = |dx: i32, dz: i32| hash(seed, cx as i32 + dx, cz as i32 + dz);
    let near = corner(0, 0) + (corner(1, 0) - corner(0, 0)) * tx;
    let far = corner(0, 1) + (corner(1, 1) - corner(0, 1)) * tx;
    near + (far - near) * tz
}

/// Several noises on top of one another, each twice as fine and half as strong: 0 to 1.
pub fn fbm(seed: u32, x: f32, z: f32, octaves: u32) -> f32 {
    let (mut total, mut weight, mut amplitude, mut frequency) = (0.0, 0.0, 1.0, 1.0);
    for octave in 0..octaves {
        total += amplitude * value(seed + octave * 131, x * frequency, z * frequency);
        weight += amplitude;
        amplitude *= 0.5;
        frequency *= 2.0;
    }
    total / weight
}

pub fn smoothstep(from: f32, to: f32, value: f32) -> f32 {
    let t = ((value - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A level's ground.
pub struct Ground<'a> {
    /// What the terrain's files are called after.
    pub name: &'a str,
    /// Metres across, and deep: one square tile, centred on the scene's origin.
    pub size: f32,
    /// The height of the highest sample the terrain can hold, above its base.
    pub height_scale: f32,
    /// The layers, in the order `paint` weighs them: a name, which is also the texture set's
    /// (`textures/<name>_color.png` and so on), and how many metres one repeat covers.
    pub layers: &'a [(&'a str, f32)],
    /// Metres above the terrain's base at a place.
    pub height: &'a dyn Fn(f32, f32) -> f32,
    /// How much of each layer there is at a place, in any units: they are made to add up.
    pub paint: &'a dyn Fn(f32, f32) -> Vec<f32>,
}

impl Ground<'_> {
    /// Writes the terrain's files and puts it in the scene, its base at `base` metres.
    pub fn write(&self, assets: &Path, scene: &mut Scene, base: f32) {
        let layers: Vec<TerrainLayer> = self
            .layers
            .iter()
            .map(|(name, size)| {
                let mut layer = TerrainLayer::new(*name);
                layer.albedo_texture = Some(format!("textures/{name}_color.png"));
                layer.normal_texture = Some(format!("textures/{name}_normal.png"));
                layer.orm_texture = Some(format!("textures/{name}_orm.png"));
                layer.size = *size;
                layer
            })
            .collect();
        let step = self.size / (VERTEX_RESOLUTION - 1) as f32;
        let place = |column: u32, row: u32| {
            (
                column as f32 * step - self.size / 2.0,
                row as f32 * step - self.size / 2.0,
            )
        };
        let mut terrain = TerrainAsset::from_heights((1, 1), layers, |gx, gz| {
            let (x, z) = place(gx, gz);
            let height = ((self.height)(x, z) / self.height_scale).clamp(0.0, 1.0);
            (height * f32::from(u16::MAX)).round() as u16
        });
        let tile = terrain.tile_mut(0, 0);
        for row in 0..VERTEX_RESOLUTION {
            for column in 0..VERTEX_RESOLUTION {
                let (x, z) = place(column, row);
                let weights = (self.paint)(x, z);
                let total = weights.iter().sum::<f32>().max(1e-4);
                let mut out = [0u8; MAX_LAYERS];
                for (index, weight) in weights.iter().enumerate().take(MAX_LAYERS) {
                    out[index] = (weight / total * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                // Rounding leaves the weights a byte or two over or short; the biggest layer
                // takes the difference, so they add up to 255 the way painted terrain does.
                let biggest = (0..weights.len().min(MAX_LAYERS))
                    .max_by_key(|&i| out[i])
                    .unwrap_or(0);
                let sum: i32 = out.iter().map(|w| i32::from(*w)).sum();
                out[biggest] = (i32::from(out[biggest]) + 255 - sum).clamp(0, 255) as u8;
                tile.set_splat(column, row, out);
            }
        }
        terrain.update_hashes();
        let manifest = assets.join(format!("terrain/{}.terrain.ron", self.name));
        std::fs::create_dir_all(manifest.parent().expect("a folder"))
            .expect("the terrain folder can be made");
        terrain.save(&manifest).expect("the terrain can be saved");
        scene.add(entity(
            &[
                "name: Some(\"Ground\")".into(),
                format!("transform: (translation: (0.0, {}, 0.0))", num(base)),
                format!(
                    "terrain: Some((asset: \"terrain/{}.terrain.ron\", world_size: {}, height_scale: {}, friction: 0.85, load_radius: {}, tile_budget: 4))",
                    self.name,
                    num(self.size),
                    num(self.height_scale),
                    num(self.size * 2.0)
                ),
            ],
            2,
        ));
    }
}
