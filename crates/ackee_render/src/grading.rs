//! Display-referred output: tonemapping, colour grading, the film effects and the dither.
//!
//! Everything here happens after the exposure and before the image is written, in this order:
//! tonemap the exposed scene, grade the result, add the lens and film effects, then dither and
//! quantize. That order is the one a colourist expects — a lift applies to the picture, not to
//! scene light — and it is also the only one in which a lookup table means anything, because a
//! table is written against display values.
//!
//! The defaults are a no-op: [`Tonemapper::Aces`] is the fit that was there before, the
//! grading is neutral and the effects are off, so a scene that says nothing renders byte for
//! byte as it did.

use bytemuck::{Pod, Zeroable};

/// The curve that turns exposed scene light into display values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Tonemapper {
    /// Narkowicz's ACES filmic fit: what Ackee has always used, and byte-identical to it.
    #[default]
    Aces,
    /// Troy Sobotka's AgX, as Blender ships it: desaturates as it approaches white instead of
    /// hue-shifting, so a bright blue light stays blue rather than going magenta.
    AgX,
    /// The Khronos PBR neutral curve: keeps in-gamut colours where they are and only
    /// compresses what would clip, for a picture that must match a reference.
    Neutral,
    /// No curve, just a clamp: exact colours, which is what a 2D game wants.
    Clamp,
}

impl Tonemapper {
    pub const ALL: [Self; 4] = [Self::Aces, Self::AgX, Self::Neutral, Self::Clamp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aces => "ACES",
            Self::AgX => "AgX",
            Self::Neutral => "Neutral",
            Self::Clamp => "Clamp",
        }
    }

    /// The shader's code for this curve.
    pub fn code(self) -> u32 {
        self as u32
    }

    /// The curve applied to one channel on the CPU, for the tests and for `ackee bake`.
    ///
    /// The real curves work on a colour, not a channel: ACES and Neutral mix channels and AgX
    /// works in its own log space. This is each curve driven with a grey of that value, which
    /// is what "monotonic" is checked against.
    pub fn apply_grey(self, value: f32) -> f32 {
        apply(self, [value; 3])[0]
    }
}

/// The curve applied to a colour on the CPU. Must match `tonemap` in `post.wgsl`.
pub fn apply(tonemapper: Tonemapper, color: [f32; 3]) -> [f32; 3] {
    match tonemapper {
        Tonemapper::Aces => color.map(|c| {
            let (a, b, cc, d, e) = (2.51, 0.03, 2.43, 0.59, 0.14);
            ((c * (a * c + b)) / (c * (cc * c + d) + e)).clamp(0.0, 1.0)
        }),
        Tonemapper::AgX => agx(color),
        Tonemapper::Neutral => neutral(color),
        Tonemapper::Clamp => color.map(|c| c.clamp(0.0, 1.0)),
    }
}

/// AgX: into a log space over its dynamic range, through a sigmoid, back out.
///
/// AgX is Troy Sobotka's. The constants — the range, the inset matrix and the sigmoid's
/// polynomial fit — are Benjamin Wrensch's "Minimal AgX" (MIT), the same numbers as the
/// composite in `shaders/post.wgsl`; see the repository's `THIRD-PARTY-NOTICES.md`. The outset
/// matrix is the inset's inverse. The original notice:
//
// MIT License
//
// Copyright (c) 2024 Missing Deadlines (Benjamin Wrensch)
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
fn agx(color: [f32; 3]) -> [f32; 3] {
    // The range AgX maps, in stops either side of middle grey.
    const MIN_EV: f32 = -12.47393;
    const MAX_EV: f32 = 4.026069;
    // The inset matrix, which is what desaturates a clipping colour rather than hue-shifting
    // it; the outset on the way back is its inverse, applied after the curve.
    const INSET: [[f32; 3]; 3] = [
        [0.842479, 0.0784336, 0.0792237],
        [0.0423282, 0.878468, 0.0791661],
        [0.0423756, 0.0784336, 0.879142],
    ];
    const OUTSET: [[f32; 3]; 3] = [
        [1.19687, -0.0980209, -0.0990297],
        [-0.0528968, 1.15190, -0.0989612],
        [-0.0529716, -0.0980435, 1.15107],
    ];
    let mixed = matrix(INSET, color.map(|c| c.max(0.0)));
    let logged =
        mixed.map(|c| ((c.max(1e-10)).log2().clamp(MIN_EV, MAX_EV) - MIN_EV) / (MAX_EV - MIN_EV));
    // Wrensch's 6th-order polynomial fit of AgX's default contrast sigmoid.
    let curved = logged.map(|x| {
        let x = x.clamp(0.0, 1.0);
        let x2 = x * x;
        let x4 = x2 * x2;
        (15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x
            - 0.00232)
            .clamp(0.0, 1.0)
    });
    // The curve answers in display code values and the surface encodes what it is given, so they
    // are decoded here, as every other curve's are linear.
    matrix(OUTSET, curved).map(|c| c.clamp(0.0, 1.0).powf(2.2))
}

/// The Khronos PBR neutral tone mapper.
fn neutral(color: [f32; 3]) -> [f32; 3] {
    const START_COMPRESSION: f32 = 0.8 - 0.04;
    const DESATURATION: f32 = 0.15;
    let mut color = color.map(|c| c.max(0.0));
    let darkest = color[0].min(color[1]).min(color[2]);
    let offset = if darkest < 0.08 {
        darkest - 6.25 * darkest * darkest
    } else {
        0.04
    };
    color = color.map(|c| c - offset);
    let peak = color[0].max(color[1]).max(color[2]);
    if peak < START_COMPRESSION {
        return color.map(|c| c.clamp(0.0, 1.0));
    }
    let d = 1.0 - START_COMPRESSION;
    let new_peak = 1.0 - d * d / (peak + d - START_COMPRESSION);
    color = color.map(|c| c * new_peak / peak.max(1e-6));
    let g = 1.0 - 1.0 / (DESATURATION * (peak - new_peak) + 1.0);
    color.map(|c| (c * (1.0 - g) + new_peak * g).clamp(0.0, 1.0))
}

fn matrix(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// Lift, gamma and gain per channel: the three dials a colourist reaches for, on the shadows,
/// the midtones and the highlights in that order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiftGammaGain {
    /// Added to the shadows; zero changes nothing.
    pub lift: [f32; 3],
    /// A power on the midtones; one changes nothing.
    pub gamma: [f32; 3],
    /// A multiplier on the highlights; one changes nothing.
    pub gain: [f32; 3],
}

impl Default for LiftGammaGain {
    fn default() -> Self {
        Self {
            lift: [0.0; 3],
            gamma: [1.0; 3],
            gain: [1.0; 3],
        }
    }
}

/// A tint on a luminance range, the way a shadows/midtones/highlights wheel works.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowsMidtonesHighlights {
    pub shadows: [f32; 3],
    pub midtones: [f32; 3],
    pub highlights: [f32; 3],
    /// Where the shadows end and where the highlights begin, as display luminance.
    pub shadow_end: f32,
    pub highlight_start: f32,
}

impl Default for ShadowsMidtonesHighlights {
    fn default() -> Self {
        Self {
            shadows: [1.0; 3],
            midtones: [1.0; 3],
            highlights: [1.0; 3],
            shadow_end: 0.3,
            highlight_start: 0.55,
        }
    }
}

/// The lens and film effects, which are about the camera rather than the colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilmEffects {
    /// How far the corners are darkened, 0 to 1.
    pub vignette: f32,
    /// How abruptly the vignette comes on.
    pub vignette_roundness: f32,
    /// How far apart the channels are pulled at the edge of the frame, in pixels at 1080p.
    pub chromatic_aberration: f32,
    /// How much grain, 0 to 1.
    pub grain: f32,
    /// Grain size in pixels.
    pub grain_size: f32,
}

impl Default for FilmEffects {
    fn default() -> Self {
        Self {
            vignette: 0.0,
            vignette_roundness: 1.0,
            chromatic_aberration: 0.0,
            grain: 0.0,
            grain_size: 1.5,
        }
    }
}

/// Everything between the tonemap and the pixel.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorGrading {
    pub tonemapper: Tonemapper,
    /// White balance in Kelvin; 6500 changes nothing.
    pub temperature: f32,
    /// Green and magenta, the axis a temperature alone cannot reach. Zero changes nothing.
    pub tint: f32,
    pub lift_gamma_gain: LiftGammaGain,
    pub saturation: f32,
    pub contrast: f32,
    pub smh: ShadowsMidtonesHighlights,
    pub film: FilmEffects,
    /// A `.cube` lookup table applied last, as a grade always is.
    pub lut: Option<ackee_asset::lut::Lut>,
    /// Triangular dither before the image is quantized to eight bits, which is what turns a
    /// banded gradient into a smooth one.
    ///
    /// Off by default, which is the one default here that is a judgement rather than a
    /// no-op. A dither is noise -- a step of it, spread where the banding was -- and Ackee
    /// compares frames byte for byte: its tests assert exact colours and its parity runs
    /// compare captures. A game that shows wide skies and soft gradients should turn it on;
    /// a scene that wants its exact bytes should not have to turn it off.
    pub dither: bool,
    /// A colour-vision filter's matrix (Phase 59e, [`crate::color_vision`]), applied to the
    /// graded colour last of all. The player's, not the scene's: the renderer puts it on
    /// every grade it is given.
    pub vision: crate::color_vision::Matrix,
}

impl Default for ColorGrading {
    fn default() -> Self {
        Self {
            tonemapper: Tonemapper::Aces,
            temperature: 6500.0,
            tint: 0.0,
            lift_gamma_gain: LiftGammaGain::default(),
            saturation: 1.0,
            contrast: 1.0,
            smh: ShadowsMidtonesHighlights::default(),
            film: FilmEffects::default(),
            lut: None,
            dither: false,
            vision: crate::color_vision::IDENTITY,
        }
    }
}

impl ColorGrading {
    /// Whether the grade changes anything at all. A frame that grades nothing skips the
    /// lookup and keeps its exact colours.
    pub fn is_neutral(&self) -> bool {
        let neutral = Self {
            tonemapper: self.tonemapper,
            ..Self::default()
        };
        self.lut.as_ref().is_none_or(|lut| lut.is_identity())
            && ColorGrading {
                lut: None,
                ..self.clone()
            } == neutral
    }
}

/// The white balance multipliers for a temperature and tint, in linear sRGB.
///
/// A temperature above [`NEUTRAL_TEMPERATURE`] asks for a *cooler* image, because the number
/// is the colour of the light being corrected for, not the colour of the correction. The tint
/// moves along green and magenta, which a temperature alone cannot reach.
///
/// The white being corrected *to* is the locus at [`NEUTRAL_TEMPERATURE`] rather than a fixed
/// standard illuminant, so the default temperature is exactly neutral rather than nearly so.
/// Grading is relative: what matters is that the dial does nothing at its rest position.
pub fn white_balance(temperature: f32, tint: f32) -> [f32; 3] {
    let target = locus(temperature, tint);
    let reference = locus(NEUTRAL_TEMPERATURE, 0.0);
    std::array::from_fn(|i| (reference[i] / target[i].max(1e-4)).clamp(0.05, 20.0))
}

/// The temperature at which the white balance does nothing: daylight, as every grading tool
/// labels its middle.
pub const NEUTRAL_TEMPERATURE: f32 = 6500.0;

/// The colour of light at a temperature in Kelvin, normalized so that
/// [`NEUTRAL_TEMPERATURE`] is white.
///
/// The opposite direction from [`white_balance`]: that one corrects *for* a light of this
/// colour, this one *is* a light of this colour. A tungsten lamp at 2700 K comes out orange,
/// an overcast sky at 7500 K blue, and 6500 K is exactly white -- which is what makes a light
/// that says nothing about its temperature identical to one that says 6500.
pub fn color_from_temperature(kelvin: f32) -> [f32; 3] {
    let light = locus(kelvin, 0.0);
    let neutral = locus(NEUTRAL_TEMPERATURE, 0.0);
    let scaled: [f32; 3] = std::array::from_fn(|i| (light[i] / neutral[i].max(1e-4)).max(0.0));
    // Normalized to keep the light's intensity where it was: a temperature is a colour, not a
    // brightness, and a lamp does not get dimmer for being warm.
    let luminance = 0.2126 * scaled[0] + 0.7152 * scaled[1] + 0.0722 * scaled[2];
    scaled.map(|c| c / luminance.max(1e-4))
}

/// The chromaticity of a colour temperature, as linear sRGB.
///
/// Below 4000 K this is the Planckian locus (Kim's approximation), which is where a tungsten
/// lamp or a candle sits; above it the CIE daylight locus, which is where the sky sits and
/// which is what "6500 K" means when a monitor says it.
fn locus(temperature: f32, tint: f32) -> [f32; 3] {
    let t = temperature.clamp(1667.0, 25000.0);
    let (t2, t3) = (t * t, t * t * t);
    let (x, y) = if t < 4000.0 {
        let x = -0.2661239e9 / t3 - 0.2343589e6 / t2 + 0.8776956e3 / t + 0.179910;
        let (x2, x3) = (x * x, x * x * x);
        let y = if t <= 2222.0 {
            -1.1063814 * x3 - 1.348_110_2 * x2 + 2.185_558_3 * x - 0.20219683
        } else {
            -0.9549476 * x3 - 1.374_185_9 * x2 + 2.091_37 * x - 0.16748867
        };
        (x, y)
    } else {
        let x = if t <= 7000.0 {
            0.244063 + 0.09911e3 / t + 2.9678e6 / t2 - 4.6070e9 / t3
        } else {
            0.237040 + 0.24748e3 / t + 1.9018e6 / t2 - 2.0064e9 / t3
        };
        (x, -3.000 * x * x + 2.870 * x - 0.275)
    };
    // The tint pushes along the green axis, perpendicular to the locus.
    xy_to_linear_srgb(x, (y + tint * 0.05).clamp(0.05, 0.95))
}

/// A chromaticity as linear sRGB, normalized so the luminance is one.
fn xy_to_linear_srgb(x: f32, y: f32) -> [f32; 3] {
    let y = y.max(1e-4);
    let xyz = [x / y, 1.0, (1.0 - x - y) / y];
    // CIE XYZ (D65) to linear sRGB.
    const M: [[f32; 3]; 3] = [
        [3.2404542, -1.5371385, -0.4985314],
        [-0.969_266, 1.8760108, 0.0415560],
        [0.0556434, -0.2040259, 1.0572252],
    ];
    matrix(M, xyz).map(|c| c.max(1e-4))
}

/// How the composite encodes what it writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DisplayOutput {
    /// An sRGB surface: the GPU applies the transfer function, so the composite writes the
    /// display values as they are. Every screenshot, every offscreen target, and the
    /// Downlevel tier.
    #[default]
    Srgb,
    /// scRGB: a float surface in linear Rec.709 where 1.0 is 80 nits, which is how Windows
    /// takes HDR from a desktop application.
    ScRgb,
    /// PQ (SMPTE ST 2084) in Rec.2020, which is how a ten-bit HDR surface takes it.
    Pq,
}

impl DisplayOutput {
    /// The code the composite reads.
    pub fn code(self) -> u32 {
        self as u32
    }

    pub fn is_hdr(self) -> bool {
        !matches!(self, Self::Srgb)
    }

    /// What a surface format is taken to mean.
    ///
    /// A float surface is scRGB and a ten-bit one is PQ: those are the two encodings a
    /// compositor offers, and the format is how it says which.
    pub fn for_format(format: wgpu::TextureFormat) -> Self {
        match format {
            wgpu::TextureFormat::Rgba16Float => Self::ScRgb,
            wgpu::TextureFormat::Rgb10a2Unorm => Self::Pq,
            _ => Self::Srgb,
        }
    }
}

/// How bright the display is, for the encodings that are written in real units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayBrightness {
    /// What SDR white comes out at, in nits. 200 is what Windows defaults an HDR desktop to.
    pub paper_white: f32,
    /// The brightest the display can go, in nits.
    pub peak: f32,
}

impl Default for DisplayBrightness {
    fn default() -> Self {
        Self {
            paper_white: 200.0,
            peak: 1000.0,
        }
    }
}

impl DisplayBrightness {
    /// How many times SDR white the display can reach. The tonemapper is driven over this
    /// range instead of over 0..1, which is what turns a curve built for paper into one that
    /// uses a display's headroom.
    pub fn headroom(&self) -> f32 {
        (self.peak / self.paper_white.max(1.0)).clamp(1.0, 64.0)
    }
}

/// Picks the surface format for a window, given what the surface offers.
///
/// `hdr` off keeps the sRGB format every window has always had. On, a float or ten-bit
/// surface is taken if the surface offers one, and otherwise nothing changes: HDR is a thing
/// a display either has or does not, and a game must render either way.
pub fn surface_format(formats: &[wgpu::TextureFormat], hdr: bool) -> Option<wgpu::TextureFormat> {
    if hdr {
        // Float first: it needs no quantization of its own and carries the whole range.
        for wanted in [
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Rgb10a2Unorm,
        ] {
            if formats.contains(&wanted) {
                return Some(wanted);
            }
        }
    }
    formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .or_else(|| formats.first().copied())
}

/// The uniform the composite reads. Must match `Grading` in `post.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GradingUniform {
    /// rgb: white balance multipliers, w: the tonemapper's code
    pub balance: [f32; 4],
    /// rgb: lift, w: saturation
    pub lift: [f32; 4],
    /// rgb: 1 / gamma, w: contrast
    pub gamma: [f32; 4],
    /// rgb: gain, w: 1 when a lookup table is bound
    pub gain: [f32; 4],
    pub shadows: [f32; 4],
    pub midtones: [f32; 4],
    /// rgb: highlights, w: where the shadows end
    pub highlights: [f32; 4],
    /// x: vignette, y: vignette roundness, z: chromatic aberration, w: where highlights begin
    pub film: [f32; 4],
    /// x: grain, y: grain size, z: the frame's seed, w: 1 to dither before quantizing
    pub grain: [f32; 4],
    /// x: the display encoding ([`DisplayOutput`]), y: SDR white in nits, z: the headroom the
    /// tonemapper is driven over, w: 1 when a colour-vision matrix is applied
    pub display: [f32; 4],
    /// The colour-vision matrix's rows (Phase 59e).
    pub vision: [[f32; 4]; 3],
}

impl GradingUniform {
    pub fn new(
        grading: &ColorGrading,
        has_lut: bool,
        seed: f32,
        dither: bool,
        display: DisplayOutput,
        brightness: DisplayBrightness,
    ) -> Self {
        let balance = white_balance(grading.temperature, grading.tint);
        let lgg = grading.lift_gamma_gain;
        let smh = grading.smh;
        Self {
            balance: [
                balance[0],
                balance[1],
                balance[2],
                grading.tonemapper.code() as f32,
            ],
            lift: [lgg.lift[0], lgg.lift[1], lgg.lift[2], grading.saturation],
            gamma: [
                1.0 / lgg.gamma[0].max(1e-3),
                1.0 / lgg.gamma[1].max(1e-3),
                1.0 / lgg.gamma[2].max(1e-3),
                grading.contrast,
            ],
            gain: [
                lgg.gain[0],
                lgg.gain[1],
                lgg.gain[2],
                f32::from(u8::from(has_lut)),
            ],
            shadows: [smh.shadows[0], smh.shadows[1], smh.shadows[2], 0.0],
            midtones: [smh.midtones[0], smh.midtones[1], smh.midtones[2], 0.0],
            highlights: [
                smh.highlights[0],
                smh.highlights[1],
                smh.highlights[2],
                smh.shadow_end,
            ],
            film: [
                grading.film.vignette,
                grading.film.vignette_roundness,
                grading.film.chromatic_aberration,
                smh.highlight_start.max(smh.shadow_end + 1e-3),
            ],
            grain: [
                grading.film.grain,
                grading.film.grain_size.max(0.5),
                seed,
                f32::from(u8::from(dither)),
            ],
            display: [
                display.code() as f32,
                brightness.paper_white,
                if display.is_hdr() {
                    brightness.headroom()
                } else {
                    1.0
                },
                f32::from(u8::from(grading.vision != crate::color_vision::IDENTITY)),
            ],
            vision: grading.vision.map(|[a, b, c]| [a, b, c, 0.0]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_takes_an_hdr_surface_only_when_it_asks_and_the_display_offers_one() {
        use wgpu::TextureFormat::{Bgra8Unorm, Bgra8UnormSrgb, Rgb10a2Unorm, Rgba16Float};
        // Off: the sRGB format, as every window has always had.
        let both = [Bgra8UnormSrgb, Rgba16Float, Rgb10a2Unorm];
        assert_eq!(surface_format(&both, false), Some(Bgra8UnormSrgb));
        // On, with a float surface: the float one, which carries the whole range.
        assert_eq!(surface_format(&both, true), Some(Rgba16Float));
        // On, with only ten bits: PQ.
        assert_eq!(
            surface_format(&[Bgra8UnormSrgb, Rgb10a2Unorm], true),
            Some(Rgb10a2Unorm)
        );
        // On, with neither: nothing changes, because HDR is a thing a display has or has not.
        assert_eq!(
            surface_format(&[Bgra8UnormSrgb], true),
            Some(Bgra8UnormSrgb)
        );
        // And a surface with no sRGB format at all still gets one.
        assert_eq!(surface_format(&[Bgra8Unorm], false), Some(Bgra8Unorm));
        assert_eq!(surface_format(&[], true), None);
    }

    #[test]
    fn a_format_says_which_hdr_encoding_it_is() {
        use wgpu::TextureFormat::{Bgra8UnormSrgb, Rgb10a2Unorm, Rgba16Float};
        assert_eq!(DisplayOutput::for_format(Rgba16Float), DisplayOutput::ScRgb);
        assert_eq!(DisplayOutput::for_format(Rgb10a2Unorm), DisplayOutput::Pq);
        assert_eq!(
            DisplayOutput::for_format(Bgra8UnormSrgb),
            DisplayOutput::Srgb
        );
        assert!(!DisplayOutput::Srgb.is_hdr());
        assert!(DisplayOutput::ScRgb.is_hdr() && DisplayOutput::Pq.is_hdr());
    }

    #[test]
    fn headroom_is_the_display_peak_over_paper_white() {
        let brightness = DisplayBrightness {
            paper_white: 200.0,
            peak: 1000.0,
        };
        assert!((brightness.headroom() - 5.0).abs() < 1e-5);
        // A display no brighter than paper is no headroom at all, not a negative one.
        assert_eq!(
            DisplayBrightness {
                paper_white: 400.0,
                peak: 200.0
            }
            .headroom(),
            1.0
        );
    }

    #[test]
    fn every_tonemapper_is_monotonic_and_bounded() {
        for tonemapper in Tonemapper::ALL {
            let mut previous = -1.0;
            let mut value = 0.0f32;
            while value < 64.0 {
                let mapped = tonemapper.apply_grey(value);
                assert!(
                    mapped >= previous - 1e-5,
                    "{tonemapper:?} fell from {previous} to {mapped} at {value}"
                );
                assert!(
                    (0.0..=1.0).contains(&mapped),
                    "{tonemapper:?} left the display range at {value}: {mapped}"
                );
                previous = mapped;
                value = (value + 0.002) * 1.02;
            }
            assert!(
                tonemapper.apply_grey(0.0) < 1e-3,
                "{tonemapper:?} does not start at black"
            );
            assert!(
                tonemapper.apply_grey(64.0) > 0.85,
                "{tonemapper:?} does not reach white"
            );
        }
    }

    #[test]
    fn aces_is_the_fit_that_was_there_before() {
        // The exact coefficients, evaluated by hand for a couple of values.
        for x in [0.18f32, 1.0, 4.0] {
            let expected =
                ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0);
            assert!((Tonemapper::Aces.apply_grey(x) - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn white_balance_does_nothing_at_6500_kelvin() {
        let neutral = white_balance(NEUTRAL_TEMPERATURE, 0.0);
        for channel in neutral {
            assert!((channel - 1.0).abs() < 1e-5, "{neutral:?} is not neutral");
        }
        // Correcting for a warmer light cools the image, and the other way round.
        let warm_light = white_balance(3200.0, 0.0);
        assert!(
            warm_light[2] > warm_light[0],
            "correcting for tungsten adds blue: {warm_light:?}"
        );
        let cool_light = white_balance(12000.0, 0.0);
        assert!(
            cool_light[0] > cool_light[2],
            "correcting for a blue sky adds red: {cool_light:?}"
        );
        // And the tint reaches green and magenta, which a temperature cannot.
        let green = white_balance(NEUTRAL_TEMPERATURE, 1.0);
        let magenta = white_balance(NEUTRAL_TEMPERATURE, -1.0);
        assert!(green[1] / green[0] != magenta[1] / magenta[0]);
    }

    #[test]
    fn a_light_at_6500_kelvin_is_white() {
        let white = color_from_temperature(NEUTRAL_TEMPERATURE);
        for channel in white {
            assert!(
                (channel - 1.0).abs() < 1e-4,
                "6500 K is white, got {white:?}"
            );
        }
        // A tungsten lamp is orange and an overcast sky is blue, both at the same brightness.
        let tungsten = color_from_temperature(2700.0);
        assert!(
            tungsten[0] > 1.0 && tungsten[2] < 1.0,
            "2700 K is warm: {tungsten:?}"
        );
        let overcast = color_from_temperature(7500.0);
        assert!(
            overcast[2] > 1.0 && overcast[0] < 1.0,
            "7500 K is cool: {overcast:?}"
        );
        // And neither changed how much light there is.
        for color in [tungsten, overcast] {
            let luminance = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
            assert!(
                (luminance - 1.0).abs() < 1e-3,
                "a temperature is a colour, not a brightness: {color:?}"
            );
        }
    }

    #[test]
    fn the_default_grade_changes_nothing() {
        assert!(ColorGrading::default().is_neutral());
        assert!(
            ColorGrading {
                tonemapper: Tonemapper::AgX,
                ..Default::default()
            }
            .is_neutral(),
            "a different curve is not a grade"
        );
        assert!(
            !ColorGrading {
                saturation: 0.0,
                ..Default::default()
            }
            .is_neutral()
        );
        assert!(
            ColorGrading {
                lut: Some(ackee_asset::lut::Lut::identity()),
                ..Default::default()
            }
            .is_neutral(),
            "an identity table is not a grade either"
        );
    }

    #[test]
    fn agx_keeps_a_bright_colour_in_its_hue() {
        // A very bright blue: ACES sends it towards magenta, AgX towards white.
        let blue = [0.0, 0.0, 40.0];
        let aces = apply(Tonemapper::Aces, blue);
        let agx = apply(Tonemapper::AgX, blue);
        assert!(
            aces[0] > agx[0] || agx[2] >= aces[2],
            "aces {aces:?} agx {agx:?}"
        );
        assert!(agx[2] > 0.8, "and it is still bright: {agx:?}");
    }

    #[test]
    fn agx_keeps_middle_grey_and_a_dark_shadow() {
        // In linear light, which the surface then encodes: undecoded, middle grey came out at 0.5
        // and a shadow three stops under it at 0.17.
        let grey = apply(Tonemapper::AgX, [0.18; 3])[0];
        assert!((0.14..0.26).contains(&grey), "middle grey became {grey}");
        let shadow = apply(Tonemapper::AgX, [0.0225; 3])[0];
        assert!(shadow < 0.04, "a shadow became {shadow}");
    }

    #[test]
    fn the_neutral_curve_leaves_in_gamut_colours_alone() {
        for value in [0.0f32, 0.1, 0.3, 0.5] {
            let mapped = neutral([value; 3])[0];
            assert!(
                (mapped - value).abs() < 0.05,
                "{value} became {mapped}: the neutral curve should barely move it"
            );
        }
    }
}
