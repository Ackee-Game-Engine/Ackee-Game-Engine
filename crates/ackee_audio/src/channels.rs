//! Speaker layouts beyond stereo (Phase 83c): 5.1 and 7.1, panned and folded down.
//!
//! [`ChannelLayout`] places its speakers where ITU-R BS.775 does (5.1: left and right at ±30°,
//! the centre ahead, the surrounds at ±110°; 7.1: side surrounds at ±90° and rear surrounds at
//! ±150°). [`pan`] spreads a sound at an azimuth over the two speakers either side of it at
//! constant power (two-dimensional vector-base amplitude panning); the LFE channel gets
//! nothing from panning. [`downmix`] folds a layout back to stereo with ITU's coefficients
//! (the centre and the surrounds at -3 dB), which is what plays when the device has two
//! speakers.
//!
//! **The device stays stereo.** kira 0.12 renders `Frame { left, right }` all the way to its
//! cpal backend, so a sound card's 5.1 or 7.1 output needs kira's renderer to carry more
//! channels, which is a patch to kira (ADR 0108). Until then the layouts are used offline:
//! [`render`] mixes positioned mono sources into a layout's channels and [`write_wav`] writes
//! the result with the WAVE_FORMAT_EXTENSIBLE channel mask a player expects.

/// A speaker layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChannelLayout {
    #[default]
    Stereo,
    /// L, R, C, LFE, Ls, Rs (the WAV and SMPTE order).
    Surround51,
    /// L, R, C, LFE, Lrs, Rrs, Lss, Rss (the WAV order: back pair before the side pair).
    Surround71,
}

/// A speaker's azimuth in degrees (0 ahead, positive to the right); `None` for the LFE.
type Speaker = Option<f32>;

impl ChannelLayout {
    /// How many channels.
    pub fn channels(self) -> usize {
        match self {
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Stereo => "stereo",
            Self::Surround51 => "5.1",
            Self::Surround71 => "7.1",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "stereo" | "2.0" => Some(Self::Stereo),
            "5.1" | "surround51" => Some(Self::Surround51),
            "7.1" | "surround71" => Some(Self::Surround71),
            _ => None,
        }
    }

    /// Each channel's speaker, in channel order.
    pub fn speakers(self) -> &'static [Speaker] {
        match self {
            Self::Stereo => &[Some(-30.0), Some(30.0)],
            Self::Surround51 => &[
                Some(-30.0),
                Some(30.0),
                Some(0.0),
                None,
                Some(-110.0),
                Some(110.0),
            ],
            Self::Surround71 => &[
                Some(-30.0),
                Some(30.0),
                Some(0.0),
                None,
                Some(-150.0),
                Some(150.0),
                Some(-90.0),
                Some(90.0),
            ],
        }
    }

    /// The WAVE_FORMAT_EXTENSIBLE channel mask.
    pub fn wav_mask(self) -> u32 {
        match self {
            Self::Stereo => 0x3,
            Self::Surround51 => 0x3F,
            Self::Surround71 => 0x63F,
        }
    }
}

/// The gains, one per channel, for a sound at `azimuth` degrees: the two speakers either side
/// of it at constant power, the rest silent. Stereo pans by the angle clamped to the
/// speakers' ±30° spread and mirrored front to back, as [`crate::spatial`] does.
pub fn pan(layout: ChannelLayout, azimuth: f32) -> Vec<f32> {
    let speakers = layout.speakers();
    let mut gains = vec![0.0; speakers.len()];
    let wrap = |a: f32| {
        let a = libm::fmodf(a + 540.0, 360.0) - 180.0;
        if a <= -180.0 { a + 360.0 } else { a }
    };
    let azimuth = wrap(azimuth);
    if layout == ChannelLayout::Stereo {
        // Mirrored front to back, then the ±90° range spread over the pair.
        let front = if azimuth.abs() > 90.0 {
            azimuth.signum() * (180.0 - azimuth.abs())
        } else {
            azimuth
        };
        let t = (front / 90.0 + 1.0) * 0.5;
        let angle = t * std::f32::consts::FRAC_PI_2;
        gains[0] = libm::cosf(angle);
        gains[1] = libm::sinf(angle);
        return gains;
    }
    // The speakers sorted round the circle.
    let mut ring: Vec<(f32, usize)> = speakers
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.map(|a| (a, i)))
        .collect();
    ring.sort_by(|a, b| a.0.total_cmp(&b.0));
    for k in 0..ring.len() {
        let (a, i) = ring[k];
        let (b, j) = ring[(k + 1) % ring.len()];
        let span = libm::fmodf(b - a + 360.0, 360.0);
        let into = libm::fmodf(azimuth - a + 360.0, 360.0);
        if into <= span {
            let t = if span > 0.0 { into / span } else { 0.0 };
            let angle = t * std::f32::consts::FRAC_PI_2;
            gains[i] = libm::cosf(angle);
            gains[j] = libm::sinf(angle);
            break;
        }
    }
    gains
}

/// Folds a frame of a layout to stereo: ITU-R BS.775's downmix, the centre and each
/// surround at -3 dB into its side, the LFE left out.
pub fn downmix(layout: ChannelLayout, frame: &[f32]) -> [f32; 2] {
    let g = std::f32::consts::FRAC_1_SQRT_2;
    match layout {
        ChannelLayout::Stereo => [frame[0], frame[1]],
        ChannelLayout::Surround51 => [
            frame[0] + g * frame[2] + g * frame[4],
            frame[1] + g * frame[2] + g * frame[5],
        ],
        ChannelLayout::Surround71 => [
            frame[0] + g * frame[2] + g * (frame[4] + frame[6]),
            frame[1] + g * frame[2] + g * (frame[5] + frame[7]),
        ],
    }
}

/// A mono source placed in a layout for an offline render: its samples, its azimuth, and its
/// gain.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed<'a> {
    pub samples: &'a [f32],
    pub azimuth: f32,
    pub gain: f32,
}

/// Mixes sources into a layout's channels, interleaved.
pub fn render(layout: ChannelLayout, sources: &[Placed<'_>]) -> Vec<f32> {
    let channels = layout.channels();
    let frames = sources.iter().map(|s| s.samples.len()).max().unwrap_or(0);
    let mut out = vec![0.0f32; frames * channels];
    for source in sources {
        let gains = pan(layout, source.azimuth);
        for (n, x) in source.samples.iter().enumerate() {
            for (c, g) in gains.iter().enumerate() {
                out[n * channels + c] += x * g * source.gain;
            }
        }
    }
    out
}

/// Writes interleaved samples of a layout as a 16-bit WAVE_FORMAT_EXTENSIBLE file's bytes.
pub fn write_wav(layout: ChannelLayout, rate: u32, interleaved: &[f32]) -> Vec<u8> {
    let channels = layout.channels() as u16;
    let data_len = (interleaved.len() * 2) as u32;
    let mut b = Vec::with_capacity(68 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(60 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&40u32.to_le_bytes());
    b.extend_from_slice(&0xFFFEu16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(&22u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(&layout.wav_mask().to_le_bytes());
    // KSDATAFORMAT_SUBTYPE_PCM.
    b.extend_from_slice(&[
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B,
        0x71,
    ]);
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in interleaved {
        let v = (s.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(gains: &[f32]) -> f32 {
        gains.iter().map(|g| g * g).sum()
    }

    #[test]
    fn a_sound_at_a_speaker_plays_from_it_alone() {
        for layout in [ChannelLayout::Surround51, ChannelLayout::Surround71] {
            for (channel, speaker) in layout.speakers().iter().enumerate() {
                let Some(azimuth) = speaker else { continue };
                let gains = pan(layout, *azimuth);
                assert!(
                    (gains[channel] - 1.0).abs() < 1e-5,
                    "{layout:?} {azimuth}: {gains:?}"
                );
                assert!((power(&gains) - 1.0).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn panning_keeps_the_power_all_the_way_round_and_never_feeds_the_lfe() {
        for layout in [
            ChannelLayout::Stereo,
            ChannelLayout::Surround51,
            ChannelLayout::Surround71,
        ] {
            for step in 0..72 {
                let azimuth = step as f32 * 5.0 - 180.0;
                let gains = pan(layout, azimuth);
                assert!((power(&gains) - 1.0).abs() < 1e-4, "{layout:?} {azimuth}");
                if layout != ChannelLayout::Stereo {
                    assert_eq!(gains[3], 0.0);
                }
            }
        }
        // Between the left and the left surround of 5.1, half way, both at -3 dB.
        let gains = pan(ChannelLayout::Surround51, -70.0);
        assert!((gains[0] - gains[4]).abs() < 1e-5, "{gains:?}");
    }

    #[test]
    fn a_rear_sound_folds_down_to_its_side() {
        let frame = render(
            ChannelLayout::Surround71,
            &[Placed {
                samples: &[1.0],
                azimuth: -150.0,
                gain: 1.0,
            }],
        );
        let [l, r] = downmix(ChannelLayout::Surround71, &frame);
        assert!(l > 0.7 && r == 0.0, "{l} {r}");
        // The centre goes to both at -3 dB.
        let centre = render(
            ChannelLayout::Surround51,
            &[Placed {
                samples: &[1.0],
                azimuth: 0.0,
                gain: 1.0,
            }],
        );
        let [l, r] = downmix(ChannelLayout::Surround51, &centre);
        assert!((l - r).abs() < 1e-6 && (l - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
    }

    #[test]
    fn a_7_1_wav_says_what_it_is() {
        let bytes = write_wav(ChannelLayout::Surround71, 48_000, &[0.0; 16]);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 8);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 0x63F);
        assert_eq!(bytes.len(), 68 + 32);
    }
}
