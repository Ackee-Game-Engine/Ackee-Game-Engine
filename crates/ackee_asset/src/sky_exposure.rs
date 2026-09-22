//! Baked sky exposure: how much of the sky each square metre of ground can see, and where
//! water would stand.
//!
//! A terrain's ground is either under the sky or it is not, and nothing in a frame can answer
//! that: a roof is geometry the terrain knows nothing about, and the runtime occlusion map the
//! renderer draws around the camera only reaches as far as the camera. So it is baked once, by
//! `ackee_bake`, into a flat grid over the terrain's extent, and the weather reads it: rain
//! only wets and snow only settles where the sky is visible.
//!
//! Two bytes a cell, on a one-metre grid (two metres for a terrain over four kilometres
//! across, recorded in the header so a reader never has to guess):
//!
//! - **exposure**, the share of a cosine-weighted hemisphere that reaches the sky unoccluded,
//!   0 under a roof and 255 in the open;
//! - **puddle**, where the height field dips into a hollow flat enough to hold water, blurred
//!   so the edge of a puddle is not the edge of a cell.
//!
//! A two-kilometre terrain is four million cells, so eight megabytes — the same order as one
//! of its tiles' textures, and it never goes to the GPU whole: the renderer draws a window of
//! it around the camera.
//!
//! The cooked form is [`crate::cooked::encode_sky_exposure`].

/// Cells along one axis at most, which a decoder checks so a corrupt header cannot ask for an
/// allocation of terabytes. Four kilometres of terrain at one metre a cell is 4,000.
pub const MAX_SKY_EXPOSURE_CELLS: u32 = 8192;

/// A baked sky-exposure and puddle map over a rectangle of ground.
#[derive(Debug, Clone, PartialEq)]
pub struct SkyExposure {
    /// World-space X and Z of the (−X, −Z) corner of cell (0, 0).
    pub origin: [f32; 2],
    /// Metres a cell.
    pub cell_size: f32,
    /// Cells along X and Z.
    pub size: (u32, u32),
    /// Sky visibility, 0 to 255, row by row from −Z, X fastest.
    pub exposure: Vec<u8>,
    /// The puddle mask, 0 to 255, in the same order.
    pub puddle: Vec<u8>,
}

impl SkyExposure {
    /// An empty map: no cells, so every query answers open sky and no puddle.
    pub fn empty() -> Self {
        Self {
            origin: [0.0, 0.0],
            cell_size: 1.0,
            size: (0, 0),
            exposure: Vec::new(),
            puddle: Vec::new(),
        }
    }

    /// Cells in the map.
    pub fn cells(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize
    }

    /// The map's size in metres along X and Z.
    pub fn extent(&self) -> [f32; 2] {
        [
            self.size.0 as f32 * self.cell_size,
            self.size.1 as f32 * self.cell_size,
        ]
    }

    /// Whether a world point on the ground plane is inside the map.
    pub fn contains(&self, x: f32, z: f32) -> bool {
        let [width, depth] = self.extent();
        (self.origin[0]..self.origin[0] + width).contains(&x)
            && (self.origin[1]..self.origin[1] + depth).contains(&z)
    }

    /// Sky visibility at a world point, 0 to 1, bilinear between cell centres and clamped to
    /// the edge outside the map.
    pub fn exposure_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.exposure, x, z)
    }

    /// The puddle mask at a world point, 0 to 1, sampled like [`Self::exposure_at`].
    pub fn puddle_at(&self, x: f32, z: f32) -> f32 {
        self.sample(&self.puddle, x, z)
    }

    /// One cell's exposure byte, or 255 (open sky) outside the map.
    pub fn exposure_cell(&self, x: u32, z: u32) -> u8 {
        self.cell(&self.exposure, x, z).unwrap_or(u8::MAX)
    }

    /// One cell's puddle byte, or 0 (no puddle) outside the map.
    pub fn puddle_cell(&self, x: u32, z: u32) -> u8 {
        self.cell(&self.puddle, x, z).unwrap_or(0)
    }

    fn cell(&self, plane: &[u8], x: u32, z: u32) -> Option<u8> {
        (x < self.size.0 && z < self.size.1)
            .then(|| plane[(z * self.size.0 + x) as usize])
            .filter(|_| plane.len() == self.cells())
    }

    /// Bilinear over a plane, in the units the plane is stored in divided by 255. An empty map
    /// answers 1 for exposure and, since its puddle plane is empty too, the caller has to know
    /// which plane it asked for — which is why the two wrappers above exist.
    fn sample(&self, plane: &[u8], x: f32, z: f32) -> f32 {
        if self.size.0 == 0 || self.size.1 == 0 || plane.len() != self.cells() {
            return 1.0;
        }
        // Cell centres sit half a cell in from the corner, so the sample position in cell
        // space is the offset from the corner less half a cell.
        let u = (x - self.origin[0]) / self.cell_size - 0.5;
        let v = (z - self.origin[1]) / self.cell_size - 0.5;
        let last = (self.size.0 as i32 - 1, self.size.1 as i32 - 1);
        let x0 = (u.floor() as i32).clamp(0, last.0);
        let z0 = (v.floor() as i32).clamp(0, last.1);
        let x1 = (x0 + 1).min(last.0);
        let z1 = (z0 + 1).min(last.1);
        let fx = (u - x0 as f32).clamp(0.0, 1.0);
        let fz = (v - z0 as f32).clamp(0.0, 1.0);
        let at = |x: i32, z: i32| f32::from(plane[(z * self.size.0 as i32 + x) as usize]) / 255.0;
        let top = at(x0, z0) + (at(x1, z0) - at(x0, z0)) * fx;
        let bottom = at(x0, z1) + (at(x1, z1) - at(x0, z1)) * fx;
        top + (bottom - top) * fz
    }

    /// Checks that the planes match the header. A map read from a file goes through this
    /// before anything samples it.
    pub fn validate(&self) -> Result<(), String> {
        if self.size.0 > MAX_SKY_EXPOSURE_CELLS || self.size.1 > MAX_SKY_EXPOSURE_CELLS {
            return Err(format!(
                "a sky-exposure map is at most {MAX_SKY_EXPOSURE_CELLS} cells a side, not {} × {}",
                self.size.0, self.size.1
            ));
        }
        if !(self.cell_size.is_finite() && self.cell_size > 0.0) {
            return Err(format!(
                "a sky-exposure map needs a positive cell size, not {}",
                self.cell_size
            ));
        }
        if !self.origin.iter().all(|v| v.is_finite()) {
            return Err("a sky-exposure map's origin is not finite".into());
        }
        let cells = self.cells();
        if self.exposure.len() != cells || self.puddle.len() != cells {
            return Err(format!(
                "a sky-exposure map of {cells} cells needs {cells} exposure and puddle bytes, not {} and {}",
                self.exposure.len(),
                self.puddle.len()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map() -> SkyExposure {
        SkyExposure {
            origin: [-2.0, -2.0],
            cell_size: 1.0,
            size: (4, 4),
            exposure: (0..16).map(|i| if i % 4 == 0 { 0 } else { 255 }).collect(),
            puddle: vec![0; 16],
        }
    }

    #[test]
    fn samples_are_bilinear_and_clamp_at_the_edge() {
        let map = map();
        // A cell centre is exactly its own value.
        assert_eq!(map.exposure_at(-1.5, -1.5), 0.0);
        assert_eq!(map.exposure_at(-0.5, -1.5), 1.0);
        // Halfway between the two is half of each.
        assert!((map.exposure_at(-1.0, -1.5) - 0.5).abs() < 1e-6);
        // Outside clamps rather than wrapping or reading past the plane.
        assert_eq!(map.exposure_at(-100.0, -100.0), 0.0);
        assert_eq!(map.exposure_at(100.0, 100.0), 1.0);
    }

    #[test]
    fn an_empty_map_is_open_sky() {
        let empty = SkyExposure::empty();
        assert_eq!(empty.exposure_at(0.0, 0.0), 1.0);
        assert!(!empty.contains(0.0, 0.0));
        empty.validate().unwrap();
    }

    #[test]
    fn a_plane_that_does_not_match_the_header_is_refused() {
        let mut map = map();
        map.puddle.pop();
        assert!(map.validate().is_err());
    }
}
