//! Baked light probe volumes: a grid of probes, each with the irradiance arriving at it as L1
//! spherical harmonics and how far away the surrounding geometry is.
//!
//! `ackee_bake` computes them; the renderer interpolates them for diffuse indirect light. The
//! cooked form is written by [`crate::cooked::encode_light_probes`].

use glam::Vec3;

/// Probes along one axis at most.
pub const MAX_PROBES_PER_AXIS: u32 = 64;

/// The spherical-harmonic basis constants for bands 0 and 1.
pub const SH_L0: f32 = 0.282_095;
pub const SH_L1: f32 = 0.488_603;

/// One probe.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Probe {
    /// Irradiance divided by π, as L1 spherical harmonics in the order of
    /// [`crate::environment::sh_basis`] (constant, y, z, x), per RGB channel.
    pub sh: [[f32; 3]; 4],
    /// Mean distance to the geometry around the probe, in meters (rays that hit nothing count
    /// as [`ProbeVolumeData::max_distance`]).
    pub distance: f32,
    /// 1 for a probe in open space, 0 for one inside geometry (its rays mostly hit back faces).
    pub validity: f32,
}

impl Probe {
    /// Irradiance divided by π arriving at a surface facing `normal`.
    pub fn irradiance(&self, normal: Vec3) -> Vec3 {
        let [c0, y, z, x] = self.sh.map(Vec3::from);
        c0 * SH_L0 + (y * normal.y + z * normal.z + x * normal.x) * SH_L1
    }
}

/// An axis-aligned grid of probes from `min` to `max` (corner probes sit on the corners).
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeVolumeData {
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// Probes along X, Y and Z (at least 2 each).
    pub counts: [u32; 3],
    /// `counts[0] * counts[1] * counts[2]` probes, X fastest, then Y, then Z.
    pub probes: Vec<Probe>,
}

impl ProbeVolumeData {
    /// Probe counts for a volume of `size` meters with probes about `spacing` meters apart.
    pub fn counts_for(size: [f32; 3], spacing: f32) -> [u32; 3] {
        let spacing = spacing.max(0.01);
        size.map(|s| {
            let cells = (s.max(0.0) / spacing).round();
            (cells as u32 + 1).clamp(2, MAX_PROBES_PER_AXIS)
        })
    }

    /// Distance between neighboring probes along each axis.
    pub fn cell_size(&self) -> Vec3 {
        (Vec3::from(self.max) - Vec3::from(self.min))
            / Vec3::new(
                (self.counts[0] - 1) as f32,
                (self.counts[1] - 1) as f32,
                (self.counts[2] - 1) as f32,
            )
    }

    /// Where the probe at `cell` sits.
    pub fn position(&self, cell: [u32; 3]) -> Vec3 {
        Vec3::from(self.min)
            + self.cell_size() * Vec3::new(cell[0] as f32, cell[1] as f32, cell[2] as f32)
    }

    pub fn index(&self, cell: [u32; 3]) -> usize {
        let [nx, ny, _] = self.counts.map(|c| c as usize);
        cell[0] as usize + cell[1] as usize * nx + cell[2] as usize * nx * ny
    }

    /// The cell of probe `index`.
    pub fn cell(&self, index: usize) -> [u32; 3] {
        let [nx, ny, _] = self.counts.map(|c| c as usize);
        [
            (index % nx) as u32,
            (index / nx % ny) as u32,
            (index / (nx * ny)) as u32,
        ]
    }

    /// Mean distances are capped here: twice the diagonal of a cell.
    pub fn max_distance(&self) -> f32 {
        2.0 * self.cell_size().length()
    }

    pub fn probe_count(counts: [u32; 3]) -> usize {
        counts.iter().map(|&c| c as usize).product()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_follow_the_spacing_and_stay_in_range() {
        assert_eq!(
            ProbeVolumeData::counts_for([16.0, 6.0, 0.5], 2.0),
            [9, 4, 2]
        );
        assert_eq!(
            ProbeVolumeData::counts_for([1000.0, 0.0, 3.0], 1.0),
            [MAX_PROBES_PER_AXIS, 2, 4]
        );
    }

    #[test]
    fn cells_positions_and_indices_agree() {
        let volume = ProbeVolumeData {
            min: [-4.0, 0.0, 2.0],
            max: [4.0, 3.0, 6.0],
            counts: [5, 4, 3],
            probes: vec![Probe::default(); 60],
        };
        assert_eq!(volume.cell_size(), Vec3::new(2.0, 1.0, 2.0));
        assert_eq!(volume.position([4, 3, 2]), Vec3::new(4.0, 3.0, 6.0));
        for index in 0..60 {
            assert_eq!(volume.index(volume.cell(index)), index);
        }
        assert_eq!(volume.index([1, 2, 1]), 1 + 2 * 5 + 20);
    }

    #[test]
    fn irradiance_is_constant_plus_a_linear_lobe() {
        let probe = Probe {
            sh: [
                [1.0 / SH_L0, 0.0, 0.0],
                [0.5 / SH_L1, 0.0, 0.0],
                [0.0; 3],
                [0.0; 3],
            ],
            distance: 1.0,
            validity: 1.0,
        };
        assert!((probe.irradiance(Vec3::Y).x - 1.5).abs() < 1e-5);
        assert!((probe.irradiance(Vec3::NEG_Y).x - 0.5).abs() < 1e-5);
        assert!((probe.irradiance(Vec3::X).x - 1.0).abs() < 1e-5);
    }
}
