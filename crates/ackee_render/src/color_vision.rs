//! Colour-vision filters (Phase 59e): what a frame looks like to a player with a colour
//! vision deficiency (simulation, for designers checking their palette), or the frame shifted
//! so the colours they cannot tell apart differ in ones they can (correction, for players).
//!
//! Simulation uses the matrices of Machado, Oliveira and Fernandes, "A Physiologically-based
//! Model for Simulation of Color Vision Deficiency" (IEEE TVCG 2009), at severity 1.0, in
//! linear RGB. Correction is daltonization: the error between the image and its simulation,
//! redistributed into the channels the viewer sees (Fidaner, Lin and Ozguven, 2005).

/// A colour vision deficiency.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColorVision {
    #[default]
    Normal,
    /// No long-wavelength (red) cones.
    Protanopia,
    /// No medium-wavelength (green) cones.
    Deuteranopia,
    /// No short-wavelength (blue) cones.
    Tritanopia,
}

/// Whether the filter shows what the deficiency sees or helps a viewer who has it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VisionFilter {
    #[default]
    Correct,
    Simulate,
}

pub type Matrix = [[f32; 3]; 3];

pub const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

impl ColorVision {
    /// From a player setting's number: 0 normal, 1 protanopia, 2 deuteranopia, 3 tritanopia.
    pub fn from_setting(value: f64) -> Self {
        match value.round() as i64 {
            1 => Self::Protanopia,
            2 => Self::Deuteranopia,
            3 => Self::Tritanopia,
            _ => Self::Normal,
        }
    }

    /// Machado 2009's simulation matrix at severity 1.0 (linear RGB, rows).
    pub fn simulation(self) -> Matrix {
        match self {
            Self::Normal => IDENTITY,
            Self::Protanopia => [
                [0.152_286, 1.052_583, -0.204_868],
                [0.114_503, 0.786_281, 0.099_216],
                [-0.003_882, -0.048_116, 1.051_998],
            ],
            Self::Deuteranopia => [
                [0.367_322, 0.860_646, -0.227_968],
                [0.280_085, 0.672_501, 0.047_413],
                [-0.011_820, 0.042_940, 0.968_881],
            ],
            Self::Tritanopia => [
                [1.255_528, -0.076_749, -0.178_779],
                [-0.078_411, 0.930_809, 0.147_602],
                [0.004_733, 0.691_367, 0.304_900],
            ],
        }
    }

    /// The daltonizing correction: `I + E (I - S)`, where `S` is the simulation and `E` moves
    /// the red-green error into green and blue (or, for tritanopia, the blue error into red
    /// and green).
    pub fn correction(self) -> Matrix {
        if self == Self::Normal {
            return IDENTITY;
        }
        let shift: Matrix = match self {
            Self::Tritanopia => [[1.0, 0.0, 0.7], [0.0, 1.0, 0.7], [0.0, 0.0, 0.0]],
            _ => [[0.0, 0.0, 0.0], [0.7, 1.0, 0.0], [0.7, 0.0, 1.0]],
        };
        let s = self.simulation();
        let error: Matrix =
            std::array::from_fn(|r| std::array::from_fn(|c| IDENTITY[r][c] - s[r][c]));
        let moved = multiply(shift, error);
        std::array::from_fn(|r| std::array::from_fn(|c| IDENTITY[r][c] + moved[r][c]))
    }

    /// The matrix a filter applies, blended toward the identity by `strength` (0 to 1).
    pub fn matrix(self, filter: VisionFilter, strength: f32) -> Matrix {
        let full = match filter {
            VisionFilter::Simulate => self.simulation(),
            VisionFilter::Correct => self.correction(),
        };
        let t = strength.clamp(0.0, 1.0);
        std::array::from_fn(|r| {
            std::array::from_fn(|c| IDENTITY[r][c] + (full[r][c] - IDENTITY[r][c]) * t)
        })
    }
}

pub fn multiply(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

/// A matrix applied to a linear colour.
pub fn apply(m: Matrix, color: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| (0..3).map(|k| m[r][k] * color[k]).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_simulations_are_machados_and_keep_white() {
        // Each row of Machado's matrices sums to one: white stays white.
        for vision in [
            ColorVision::Protanopia,
            ColorVision::Deuteranopia,
            ColorVision::Tritanopia,
        ] {
            let white = apply(vision.simulation(), [1.0; 3]);
            assert!(
                white.iter().all(|c| (c - 1.0).abs() < 1e-3),
                "{vision:?}: {white:?}"
            );
        }
        // Red and green look alike to a protanope and a deuteranope.
        for vision in [ColorVision::Protanopia, ColorVision::Deuteranopia] {
            let red = apply(vision.simulation(), [1.0, 0.0, 0.0]);
            let green = apply(vision.simulation(), [0.0, 1.0, 0.0]);
            let blue_difference = (red[2] - green[2]).abs();
            assert!(
                blue_difference < 0.25,
                "{vision:?}: {red:?} against {green:?}"
            );
        }
        assert_eq!(
            ColorVision::Protanopia.simulation()[0][1],
            1.052_583,
            "the published value"
        );
    }

    #[test]
    fn correction_separates_what_simulation_merges() {
        let vision = ColorVision::Deuteranopia;
        let seen = |c: [f32; 3]| apply(vision.simulation(), apply(vision.correction(), c));
        let distance = |a: [f32; 3], b: [f32; 3]| {
            a.iter()
                .zip(&b)
                .map(|(x, y)| (x - y).powi(2))
                .sum::<f32>()
                .sqrt()
        };
        let (red, green) = ([0.8, 0.2, 0.1], [0.2, 0.7, 0.1]);
        let before = distance(
            apply(vision.simulation(), red),
            apply(vision.simulation(), green),
        );
        let after = distance(seen(red), seen(green));
        assert!(
            after > before * 1.2,
            "corrected colours stand further apart: {before} -> {after}"
        );
        assert_eq!(
            ColorVision::Normal.matrix(VisionFilter::Correct, 1.0),
            IDENTITY
        );
        assert_eq!(vision.matrix(VisionFilter::Simulate, 0.0), IDENTITY);
    }
}
