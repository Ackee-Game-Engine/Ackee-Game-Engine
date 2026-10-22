//! A field: a grid of floats over part of a terrain, in its height samples.
//!
//! Heights are normalized, 0 at the bottom of the terrain's range and 1 at the top, which is
//! what a tile's `u16` samples become. A field knows where it lies in the whole terrain's grid
//! of samples (`origin`), so a node that depends on position gives the same value at a sample
//! however the terrain is cut into regions.

/// A rectangle of a terrain's samples in its grid: `[x, x + width) × [z, z + height)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i64,
    pub z: i64,
    pub width: usize,
    pub height: usize,
}

impl Rect {
    pub fn new(x: i64, z: i64, width: usize, height: usize) -> Self {
        Self {
            x,
            z,
            width,
            height,
        }
    }

    /// Tile `(x, z)`'s 257 × 257 samples, its shared edges included.
    pub fn tile(x: u32, z: u32) -> Self {
        let cell = ackee_terrain::CELL_RESOLUTION;
        let n = ackee_terrain::VERTEX_RESOLUTION as usize;
        Self::new(i64::from(x * cell), i64::from(z * cell), n, n)
    }

    /// Every sample of a terrain of `tiles` tiles.
    pub fn terrain(tiles: (u32, u32)) -> Self {
        let cell = ackee_terrain::CELL_RESOLUTION;
        Self::new(
            0,
            0,
            (tiles.0 * cell) as usize + 1,
            (tiles.1 * cell) as usize + 1,
        )
    }

    /// Grown by `by` samples on every side.
    pub fn grow(self, by: usize) -> Self {
        let b = by as i64;
        Self::new(
            self.x - b,
            self.z - b,
            self.width + 2 * by,
            self.height + 2 * by,
        )
    }

    /// The part inside `other` (empty when they do not meet).
    pub fn intersect(self, other: Rect) -> Self {
        let x0 = self.x.max(other.x);
        let z0 = self.z.max(other.z);
        let x1 = self.end_x().min(other.end_x());
        let z1 = self.end_z().min(other.end_z());
        Self::new(x0, z0, (x1 - x0).max(0) as usize, (z1 - z0).max(0) as usize)
    }

    pub fn end_x(self) -> i64 {
        self.x + self.width as i64
    }

    pub fn end_z(self) -> i64 {
        self.z + self.height as i64
    }

    pub fn contains(self, other: Rect) -> bool {
        other.x >= self.x
            && other.z >= self.z
            && other.end_x() <= self.end_x()
            && other.end_z() <= self.end_z()
    }

    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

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

    /// A field of `value` over a rectangle.
    pub fn over(rect: Rect, value: f32) -> Self {
        Self::new((rect.x, rect.z), rect.width, rect.height, value)
    }

    /// The samples it covers.
    pub fn rect(&self) -> Rect {
        Rect::new(self.origin.0, self.origin.1, self.width, self.height)
    }

    /// The part over `rect` (in the terrain's grid), which it must cover.
    pub fn window(&self, rect: Rect) -> Field {
        assert!(
            self.rect().contains(rect),
            "a field over {:?} has no {rect:?}",
            self.rect()
        );
        if rect == self.rect() {
            return self.clone();
        }
        self.crop(
            (rect.x - self.origin.0) as usize,
            (rect.z - self.origin.1) as usize,
            rect.width,
            rect.height,
        )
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
