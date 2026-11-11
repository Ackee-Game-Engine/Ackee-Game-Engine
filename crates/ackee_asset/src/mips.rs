//! Better mip levels (Phase 75b): a Kaiser-windowed sinc filter, normal maps renormalised at
//! every level, and alpha coverage kept for masked foliage.
//!
//! A 2×2 box average blurs: a level made by it is softer than the same picture photographed
//! smaller, and the blur adds up down the chain. The Kaiser filter is the one NVIDIA's texture
//! tools default to: a sinc, which is the ideal low-pass for halving, windowed by a Kaiser
//! window three texels of the smaller level wide (α = 4). It is applied separably, in linear
//! light for colour, with the image's edges clamped. An axis whose size is odd is halved by
//! the box filter instead, exactly as [`crate::ImageData::downsample`] does it, so every size
//! has a chain and the level sizes are the box chain's.
//!
//! The weights are found with the four arithmetic operations and a square root, which IEEE
//! 754 rounds exactly, and the texels are summed in a fixed order: the same source gives the
//! same bytes on every machine. For halving the sinc is only ever evaluated at odd multiples
//! of a quarter, where `sin(πx)` is ±√½, so no library sine is needed.
//!
//! A normal map whose box mips average unit vectors gets shorter ones, and its bumps flatten
//! out towards the distance in a way lighting reads as dull; renormalised, each level is the
//! average direction. Masked foliage loses the other way: a leaf's alpha averaged with the
//! gaps around it falls under the cutoff, and a tree thins out at distance. With a cutoff,
//! each level's alpha is scaled until as many of its texels pass the cutoff as did on the top
//! level (Castaño's alpha-to-coverage mips).

use crate::source_image::FloatLevel;
use crate::texture::MipFilter;

/// What a mip chain is made with, beyond its colour space.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MipOptions {
    pub filter: MipFilter,
    /// The texture is a normal map (X, Y and Z in red, green and blue, 0 to 1 for -1 to 1):
    /// every level's vectors are made unit length again.
    pub normals: bool,
    /// The alpha cutoff a masked material tests against: every level's alpha is scaled to keep
    /// the share of texels at or above it that the top level has.
    pub alpha_coverage: Option<f32>,
}

impl MipOptions {
    /// Whether these are the options every chain had before Phase 75b: a box or nearest
    /// filter and nothing more, which the eight-bit integer path builds exactly.
    pub fn is_plain(&self) -> bool {
        self.filter != MipFilter::Kaiser && !self.normals && self.alpha_coverage.is_none()
    }
}

/// The Kaiser window's width, in texels of the smaller level, on each side.
const KAISER_WIDTH: f64 = 3.0;
/// The Kaiser window's shape: larger is a narrower main lobe in frequency and less ringing.
const KAISER_ALPHA: f64 = 4.0;

/// The zeroth-order modified Bessel function of the first kind, by its power series.
fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0f64, 1.0f64);
    let quarter = x * x / 4.0;
    for k in 1..64 {
        term *= quarter / f64::from(k * k);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// The weights of a halving's taps, for source texels at offsets -5.5 to 5.5 from the centre
/// of the texel they make (in source texels), normalised to sum to one.
pub(crate) fn kaiser_taps() -> [f32; 12] {
    let mut weights = [0.0f64; 12];
    for (i, weight) in weights.iter_mut().enumerate() {
        // Offsets -5.5, -4.5, ... 5.5 source texels: x = offset / 2 in the smaller level's.
        let offset = i as f64 - 5.5;
        let x = offset / 2.0;
        // |x| is an odd number of quarters, 2k + 1, and sin(π(2k + 1)/4) is ±√½: positive
        // for k = 0, 1, negative for 2, 3, positive for 4, 5.
        let k = ((x.abs() * 4.0 - 1.0) / 2.0) as u32;
        let sign = if (k / 2).is_multiple_of(2) { 1.0 } else { -1.0 };
        let sinc = sign * 0.5f64.sqrt() / (std::f64::consts::PI * x.abs());
        let r = x / KAISER_WIDTH;
        let window =
            bessel_i0(KAISER_ALPHA * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(KAISER_ALPHA);
        *weight = sinc * window;
    }
    let total: f64 = weights.iter().sum();
    weights.map(|w| (w / total) as f32)
}

/// One axis of a halving: for each texel of the smaller level, the source texels it reads
/// and their weights.
fn axis_taps(size: u32, filter: MipFilter) -> Vec<Vec<(u32, f32)>> {
    let half = (size / 2).max(1);
    let last = size - 1;
    let kaiser = kaiser_taps();
    (0..half)
        .map(|i| match filter {
            MipFilter::Kaiser if size.is_multiple_of(2) => (0..12)
                .map(|t| {
                    let source = (2 * i64::from(i) + t as i64 - 5).clamp(0, i64::from(last));
                    (source as u32, kaiser[t])
                })
                .collect(),
            MipFilter::Nearest => vec![(2 * i, 1.0)],
            _ => vec![(2 * i, 0.5), ((2 * i + 1).min(last), 0.5)],
        })
        .collect()
}

/// The next smaller level by `filter`, separably: rows, then columns.
fn halve(level: &FloatLevel, filter: MipFilter) -> FloatLevel {
    if filter == MipFilter::Nearest {
        return level.downsample(MipFilter::Nearest);
    }
    let (width, height) = ((level.width / 2).max(1), (level.height / 2).max(1));
    let columns = axis_taps(level.width, filter);
    let rows = axis_taps(level.height, filter);
    // Across: every source row to the new width.
    let mut across = Vec::with_capacity((width * level.height) as usize);
    for y in 0..level.height {
        let row = &level.texels[(y * level.width) as usize..((y + 1) * level.width) as usize];
        for taps in &columns {
            let mut sum = [0.0f32; 4];
            for &(x, weight) in taps {
                let texel = row[x as usize];
                for c in 0..4 {
                    sum[c] += weight * texel[c];
                }
            }
            across.push(sum);
        }
    }
    // Down: every new column to the new height.
    let mut texels = Vec::with_capacity((width * height) as usize);
    for taps in &rows {
        for x in 0..width {
            let mut sum = [0.0f32; 4];
            for &(y, weight) in taps {
                let texel = across[(y * width + x) as usize];
                for c in 0..4 {
                    sum[c] += weight * texel[c];
                }
            }
            texels.push(sum);
        }
    }
    FloatLevel {
        width,
        height,
        texels,
    }
}

/// Every vector of a normal map made unit length again, in place. A texel whose vector is
/// (near) zero is left as it is.
fn renormalize(level: &mut FloatLevel) {
    for texel in &mut level.texels {
        let n = [0, 1, 2].map(|c| texel[c] * 2.0 - 1.0);
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if length > 1e-6 {
            for c in 0..3 {
                texel[c] = (n[c] / length + 1.0) * 0.5;
            }
        }
    }
}

/// The share of a level's texels whose alpha reaches `cutoff`.
pub fn coverage(texels: &[[f32; 4]], cutoff: f32) -> f32 {
    let passing = texels.iter().filter(|t| t[3] >= cutoff).count();
    passing as f32 / texels.len().max(1) as f32
}

/// Scales a level's alpha so its coverage at `cutoff` is as near `target` as a scale can
/// make it: a bisection of fixed length over scales from 0 to 64.
fn keep_coverage(level: &mut FloatLevel, cutoff: f32, target: f32) {
    let covered = |scale: f32| {
        let passing = level
            .texels
            .iter()
            .filter(|t| (t[3] * scale).min(1.0) >= cutoff)
            .count();
        passing as f32 / level.texels.len().max(1) as f32
    };
    let (mut low, mut high) = (0.0f32, 64.0f32);
    for _ in 0..24 {
        let mid = (low + high) * 0.5;
        if covered(mid) < target {
            low = mid;
        } else {
            high = mid;
        }
    }
    // The smallest scale found that reaches the target, or the closer of the two ends.
    let scale = match (covered(high) - target).abs() <= (covered(low) - target).abs() {
        true => high,
        false => low,
    };
    for texel in &mut level.texels {
        texel[3] = (texel[3] * scale).min(1.0);
    }
}

/// `top` followed by every smaller level, down to 1×1, made as `options` say. The levels are
/// floating point: colour in linear light, data as stored. The top level is `top` itself.
pub(crate) fn chain(top: FloatLevel, options: &MipOptions) -> Vec<FloatLevel> {
    let target = options
        .alpha_coverage
        .map(|cutoff| (cutoff, coverage(&top.texels, cutoff)));
    let mut levels = vec![top.clone()];
    // What the next level is filtered from: renormalised, but with its alpha as filtered, so
    // a scale on one level is not scaled again on the next.
    let mut previous = top;
    while previous.width > 1 || previous.height > 1 {
        let mut next = halve(&previous, options.filter);
        if options.filter == MipFilter::Kaiser {
            // The sinc's negative lobes can take a value past the ends of its range.
            for texel in &mut next.texels {
                for value in texel.iter_mut() {
                    *value = value.max(0.0);
                }
                texel[3] = texel[3].min(1.0);
            }
        }
        if options.normals {
            renormalize(&mut next);
        }
        let mut out = next.clone();
        if let Some((cutoff, target)) = target {
            keep_coverage(&mut out, cutoff, target);
        }
        levels.push(out);
        previous = next;
    }
    levels
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_are_symmetric_and_sum_to_one() {
        let taps = kaiser_taps();
        let sum: f32 = taps.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "{sum}");
        for i in 0..6 {
            assert_eq!(taps[i], taps[11 - i]);
        }
        // The two nearest carry most, the next pair is negative (the sinc's first lobe).
        assert!(taps[5] > 0.3 && taps[4] > 0.0 && taps[3] < 0.0, "{taps:?}");
    }

    #[test]
    fn bessel_matches_its_known_values() {
        assert!((bessel_i0(0.0) - 1.0).abs() < 1e-15);
        assert!((bessel_i0(1.0) - 1.266_065_877_752_008_4).abs() < 1e-14);
        assert!((bessel_i0(4.0) - 11.301_921_952_136_33).abs() < 1e-12);
    }
}
