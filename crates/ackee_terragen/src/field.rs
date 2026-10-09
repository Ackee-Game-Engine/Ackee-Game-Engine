//! A field: a grid of floats over part of a terrain, in its height samples.
//!
//! Heights are normalized, 0 at the bottom of the terrain's range and 1 at the top, which is
//! what a tile's `u16` samples become. A field knows where it lies in the whole terrain's grid
//! of samples (`origin`), so a node that depends on position gives the same value at a sample
//! however the terrain is cut into regions.

/// A grid of floats, row by row along +X, rows along +Z.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The first sample's position in the terrain's grid.
    pub origin: (i64, i64),
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

impl Field {
    pub fn new(origin: (i64, i64), width: usize, height: usize, value: f32) -> Self {
        Self {
            origin,
            width,
            height,
            data: vec![value; width * height],
        }
    }

    /// A field of `f(global x, global z)` at every sample.
    pub fn from_fn(
        origin: (i64, i64),
        width: usize,
        height: usize,
        f: impl Fn(i64, i64) -> f32 + Sync,
    ) -> Self {
        use rayon::prelude::*;
        let data = ackee_core::tasks::install(|| {
            (0..width * height)
                .into_par_iter()
                .map(|i| f(origin.0 + (i % width) as i64, origin.1 + (i / width) as i64))
                .collect()
        });
        Self {
            origin,
            width,
            height,
            data,
        }
    }

    pub fn same_shape(&self, value: f32) -> Self {
        Self::new(self.origin, self.width, self.height, value)
    }

    pub fn get(&self, x: usize, z: usize) -> f32 {
        self.data[z * self.width + x]
    }

    /// Clamped to the field's edges.
    pub fn get_clamped(&self, x: i64, z: i64) -> f32 {
        let x = x.clamp(0, self.width as i64 - 1) as usize;
        let z = z.clamp(0, self.height as i64 - 1) as usize;
        self.get(x, z)
    }

    pub fn set(&mut self, x: usize, z: usize, value: f32) {
        self.data[z * self.width + x] = value;
    }

    /// Each sample combined with the other field's at the same place.
    pub fn zip(&self, other: &Field, f: impl Fn(f32, f32) -> f32) -> Field {
        assert_eq!((self.width, self.height), (other.width, other.height));
        Field {
            origin: self.origin,
            width: self.width,
            height: self.height,
            data: self
                .data
                .iter()
                .zip(&other.data)
                .map(|(&a, &b)| f(a, b))
                .collect(),
        }
    }

    pub fn map(&self, f: impl Fn(f32) -> f32) -> Field {
        Field {
            data: self.data.iter().map(|&v| f(v)).collect(),
            ..self.clone()
        }
    }

    /// The part `[x, x + width) × [z, z + height)` of this field, in its own samples.
    pub fn crop(&self, x: usize, z: usize, width: usize, height: usize) -> Field {
        let mut data = Vec::with_capacity(width * height);
        for row in z..z + height {
            data.extend_from_slice(&self.data[row * self.width + x..row * self.width + x + width]);
        }
        Field {
            origin: (self.origin.0 + x as i64, self.origin.1 + z as i64),
            width,
            height,
            data,
        }
    }

    /// The sum of every sample, in a fixed order (f64, for conservation checks).
    pub fn sum(&self) -> f64 {
        self.data.iter().map(|&v| f64::from(v)).sum()
    }
}
