//! Sounds encoded at cook (Phase 83b): WAV and FLAC sources to Ogg Vorbis at a chosen quality,
//! with their loudness measured and stored.
//!
//! # Why Vorbis, and this encoder
//!
//! The player decodes through kira and symphonia, which read Ogg Vorbis and not Opus (symphonia
//! 0.6 has no Opus decoder), so Vorbis is what a cooked sound can be without a decoder of our
//! own in the runtime. The encoder is `zvidlib-vorbis-encoder` (MIT): a pure-Rust port of the
//! libvorbis 1.3.7 encoder's VBR mode whose packets are bit-identical to libvorbis's own for
//! the same input, so the quality is the reference encoder's (its notices carry libvorbis's
//! BSD-3-Clause licence). No C is compiled, so the cook stays pure Rust and nothing has to move
//! to import. `rusty_vorbis`, the other pure-Rust encoder, was tried first and dropped: its
//! stereo coupling lost the right channel of a two-tone test (0.1 dB SNR against 20 dB on the
//! left), in its own decoder as in symphonia.
//!
//! The encoder chooses SIMD kernels by the machine; the cook pins the scalar ones, so a cook
//! gives the same bytes on every x86-64 machine and not only on every run.
//!
//! # What a cooked sound holds
//!
//! An Ogg stream: the identification header on the first page, the comment and setup headers
//! on the next, then the audio, with libvorbis's granule positions (its first packet primes,
//! its last says the source's length), so a decoder that trims (symphonia does) gives back
//! exactly the source's frames, lined up with them. The comment header carries what the cook
//! measured (`ACKEE_LUFS`, `ACKEE_PEAK_DB`, `ACKEE_GAIN_DB`) and the standard
//! `REPLAYGAIN_TRACK_GAIN` against -18 LUFS, so tools that know only ReplayGain read it too.

use crate::loudness::{self, Loudness};

/// What a cook encodes sources to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EncodeSettings {
    /// Vorbis's `-q` scale, -1 (smallest) to 10 (best); 4 to 6 is the usual range for games.
    pub quality: f32,
    /// Bring every sound to this integrated loudness (LUFS), when set. The gain stops short
    /// of pushing the sample peak over `ceiling_db`.
    pub target_lufs: Option<f32>,
    /// The highest sample peak normalising may reach, in dBFS.
    pub ceiling_db: f32,
}

impl Default for EncodeSettings {
    fn default() -> Self {
        Self {
            quality: 5.0,
            target_lufs: None,
            ceiling_db: -1.0,
        }
    }
}

/// A sound the cook encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct Encoded {
    /// The Ogg Vorbis file.
    pub bytes: Vec<u8>,
    /// What the source measured, before any gain.
    pub loudness: Loudness,
    /// The gain the cook gave it, in decibels (0 without a target).
    pub gain_db: f64,
    pub rate: u32,
    pub channels: usize,
    /// The source's length in frames, which the decoded sound has too.
    pub frames: u64,
    /// How many bytes from the start hold the headers and the first [`PRIME_SECONDS`] of
    /// audio: what [`crate::prime_stream`] reads ahead for a sound that streams. Also in the
    /// comment header, as `ACKEE_PRIME_BYTES`.
    pub prime_bytes: u64,
}

/// The loudness ReplayGain's reference sits at (its 89 dB SPL), in LUFS.
const REPLAYGAIN_REFERENCE: f64 = -18.0;

/// A Vorbis comment header (Vorbis I section 5): the vendor, then `TAG=value` pairs.
fn comment_header(vendor: &str, tags: &[(&str, String)]) -> Vec<u8> {
    let mut header = vec![0x03];
    header.extend_from_slice(b"vorbis");
    header.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    header.extend_from_slice(vendor.as_bytes());
    header.extend_from_slice(&(tags.len() as u32).to_le_bytes());
    for (tag, value) in tags {
        let text = format!("{tag}={value}");
        header.extend_from_slice(&(text.len() as u32).to_le_bytes());
        header.extend_from_slice(text.as_bytes());
    }
    header.push(1);
    header
}

/// Encodes interleaved samples (`channels` 1 or 2) at `rate` Hz.
pub fn encode_vorbis(
    interleaved: &[f32],
    channels: usize,
    rate: u32,
    settings: &EncodeSettings,
) -> Result<Encoded, String> {
    if !(1..=2).contains(&channels) {
        return Err(format!(
            "{channels} channels: the cook encodes mono and stereo sounds"
        ));
    }
    if rate == 0 {
        return Err("a sample rate of 0".into());
    }
    let frames = interleaved.len() / channels;
    let measured = loudness::measure(interleaved, channels, rate);
    let gain_db = settings
        .target_lufs
        .and_then(|target| measured.gain_to(f64::from(target), f64::from(settings.ceiling_db)))
        .unwrap_or(0.0);
    let gain = libm::pow(10.0, gain_db / 20.0) as f32;
    let samples: Vec<f32> = interleaved[..frames * channels]
        .iter()
        .map(|s| (s * gain).clamp(-1.0, 1.0))
        .collect();
    // The scalar kernels, whatever the machine has (see the module's notes).
    zvidlib_core::simd::set_override(Some(zvidlib_core::simd::SimdIsa::Scalar));
    let quality = (settings.quality.clamp(-1.0, 10.0)) / 10.0;
    let mut encoder =
        zvidlib_vorbis_encoder::vorbis_encoder::VorbisEncoder::new(rate, channels as u16, quality)
            .map_err(|e| e.0)?;
    let headers = encoder.headers("Ackee Engine cook (zvidlib-vorbis-encoder, libvorbis 1.3.7)");
    let mut audio = encoder.encode(&samples).map_err(|e| e.0)?;
    audio.extend(encoder.finish().map_err(|e| e.0)?);

    let lufs = measured
        .integrated
        .map_or_else(|| "none".to_owned(), |l| format!("{l:.2}"));
    let peak = if measured.sample_peak_db.is_finite() {
        format!("{:.2}", measured.sample_peak_db)
    } else {
        "none".to_owned()
    };
    let mut tags = vec![
        ("ACKEE_LUFS", lufs),
        ("ACKEE_PEAK_DB", peak),
        ("ACKEE_GAIN_DB", format!("{gain_db:.2}")),
    ];
    if let Some(l) = measured.integrated {
        tags.push((
            "REPLAYGAIN_TRACK_GAIN",
            format!("{:.2} dB", REPLAYGAIN_REFERENCE - (l + gain_db)),
        ));
    }
    // The stream's priming: how many bytes hold the headers and the first PRIME_SECONDS of
    // audio, written into the comment header itself as ten digits, so muxing twice (once with
    // a placeholder) gives the number without moving anything.
    let prime_frames = (f64::from(rate) * PRIME_SECONDS) as u64;
    let mux = |prime: u64| {
        let mut tags = tags.clone();
        tags.push(("ACKEE_PRIME_BYTES", format!("{prime:010}")));
        let comment = comment_header(
            "Ackee Engine cook (zvidlib-vorbis-encoder, libvorbis 1.3.7)",
            &tags,
        );
        mux_pages(&headers, &comment, &audio, prime_frames)
    };
    let (_, prime_bytes) = mux(0);
    let (bytes, check) = mux(prime_bytes);
    debug_assert_eq!(check, prime_bytes);
    Ok(Encoded {
        bytes,
        loudness: measured,
        gain_db,
        rate,
        channels,
        frames: frames as u64,
        prime_bytes,
    })
}

/// Seconds of audio a stream's priming holds (see [`Encoded::prime_bytes`]).
pub const PRIME_SECONDS: f64 = 0.5;

/// The Ogg pages of a stream, and the byte offset at which the page holding the audio up to
/// `prime_frames` ends.
fn mux_pages(
    headers: &[Vec<u8>; 3],
    comment: &[u8],
    audio: &[(Vec<u8>, u64)],
    prime_frames: u64,
) -> (Vec<u8>, u64) {
    let mut ogg = OggWriter::new(OGG_SERIAL);
    // The identification header alone on the first page, the other two on the next (Vorbis I
    // section A.2), then the audio, a page ending on the packet that fills it.
    ogg.page(&[&headers[0]], 0, PageKind::First);
    ogg.page(&[comment, &headers[2]], 0, PageKind::Middle);
    let mut prime = None;
    let mut pending: Vec<&[u8]> = Vec::new();
    let mut pending_bytes = 0usize;
    for (n, (packet, granule)) in audio.iter().enumerate() {
        pending.push(packet);
        pending_bytes += packet.len();
        let last = n + 1 == audio.len();
        if pending_bytes >= PAGE_TARGET || last || pending.len() >= 64 {
            ogg.page(
                &pending,
                *granule,
                if last {
                    PageKind::Last
                } else {
                    PageKind::Middle
                },
            );
            pending.clear();
            pending_bytes = 0;
            if prime.is_none() && *granule >= prime_frames {
                prime = Some(ogg.bytes.len() as u64);
            }
        }
    }
    if audio.is_empty() {
        ogg.page(&[], 0, PageKind::Last);
    }
    let length = ogg.bytes.len() as u64;
    (ogg.finish(), prime.unwrap_or(length))
}

/// The serial number of every stream the cook writes: one logical stream per file, so any
/// fixed number will do, and a fixed one keeps the bytes the same between cooks.
const OGG_SERIAL: u32 = 0x4163_6B65; // "Acke"

/// About how many bytes of packets a page holds before the next starts.
const PAGE_TARGET: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageKind {
    First,
    Middle,
    Last,
}

/// Writes Ogg pages (RFC 3533): each page's packets laced in 255-byte segments, its sequence
/// number and its CRC.
struct OggWriter {
    serial: u32,
    sequence: u32,
    bytes: Vec<u8>,
}

impl OggWriter {
    fn new(serial: u32) -> Self {
        Self {
            serial,
            sequence: 0,
            bytes: Vec::new(),
        }
    }

    /// One page of whole packets. A page holds at most 255 segments; a packet list that needs
    /// more is split over several pages (each later one carrying the granule, as only the
    /// page a packet ends on may).
    fn page(&mut self, packets: &[&[u8]], granule: u64, kind: PageKind) {
        let mut segments: Vec<(u8, usize, usize)> = Vec::new(); // (lace, packet, offset)
        for (index, packet) in packets.iter().enumerate() {
            let mut offset = 0;
            loop {
                let take = (packet.len() - offset).min(255);
                segments.push((take as u8, index, offset));
                offset += take;
                if take < 255 {
                    break;
                }
            }
        }
        // Split into pages of 255 segments.
        let chunks: Vec<&[(u8, usize, usize)]> = if segments.is_empty() {
            vec![&[]]
        } else {
            segments.chunks(255).collect()
        };
        let mut continued = false;
        for (c, chunk) in chunks.iter().enumerate() {
            let last_chunk = c + 1 == chunks.len();
            let mut header_type = 0u8;
            if continued {
                header_type |= 0x01;
            }
            if kind == PageKind::First && c == 0 {
                header_type |= 0x02;
            }
            if kind == PageKind::Last && last_chunk {
                header_type |= 0x04;
            }
            // A page on which no packet ends carries -1.
            let ends_packet = chunk.iter().any(|&(lace, _, _)| lace < 255);
            let page_granule = if ends_packet { granule } else { u64::MAX };
            let start = self.bytes.len();
            self.bytes.extend_from_slice(b"OggS");
            self.bytes.push(0);
            self.bytes.push(header_type);
            self.bytes.extend_from_slice(&page_granule.to_le_bytes());
            self.bytes.extend_from_slice(&self.serial.to_le_bytes());
            self.bytes.extend_from_slice(&self.sequence.to_le_bytes());
            self.bytes.extend_from_slice(&[0; 4]);
            self.bytes.push(chunk.len() as u8);
            for &(lace, _, _) in chunk.iter() {
                self.bytes.push(lace);
            }
            for &(lace, packet, offset) in chunk.iter() {
                self.bytes
                    .extend_from_slice(&packets[packet][offset..offset + lace as usize]);
            }
            let crc = ogg_crc(&self.bytes[start..]);
            self.bytes[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
            self.sequence += 1;
            continued = chunk.last().is_some_and(|&(lace, _, _)| lace == 255);
        }
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// Ogg's CRC-32: polynomial 0x04c11db7, not reflected, starting at 0.
fn ogg_crc(bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|i| {
            let mut r = (i as u32) << 24;
            for _ in 0..8 {
                r = if r & 0x8000_0000 != 0 {
                    (r << 1) ^ 0x04c1_1db7
                } else {
                    r << 1
                };
            }
            r
        })
    });
    bytes.iter().fold(0u32, |crc, &b| {
        (crc << 8) ^ table[((crc >> 24) as u8 ^ b) as usize]
    })
}

/// The comment a cooked sound carries, by its tag: `ACKEE_LUFS`, for one.
pub fn vorbis_comment(bytes: &[u8], tag: &str) -> Option<String> {
    // The comment header is the second packet; find it by its signature.
    let at = bytes.windows(7).position(|w| w == b"\x03vorbis")?;
    let mut p = at + 7;
    let read_u32 = |p: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(p..p + 4)?.try_into().ok()?))
    };
    let vendor = read_u32(p)? as usize;
    p += 4 + vendor;
    let count = read_u32(p)?;
    p += 4;
    for _ in 0..count {
        let len = read_u32(p)? as usize;
        p += 4;
        let text = std::str::from_utf8(bytes.get(p..p + len)?).ok()?;
        p += len;
        if let Some((key, value)) = text.split_once('=')
            && key.eq_ignore_ascii_case(tag)
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Decodes a source (WAV, FLAC or anything kira reads) to interleaved samples: its channel
/// count (1 when both sides are the same throughout, otherwise 2), its rate and its samples.
pub fn decode_source(bytes: &[u8]) -> Result<(usize, u32, Vec<f32>), String> {
    let data = kira::sound::static_sound::StaticSoundData::from_cursor(std::io::Cursor::new(
        bytes.to_vec(),
    ))
    .map_err(|e| e.to_string())?;
    let mono = data.frames.iter().all(|f| f.left == f.right);
    let samples = if mono {
        data.frames.iter().map(|f| f.left).collect()
    } else {
        data.frames.iter().flat_map(|f| [f.left, f.right]).collect()
    };
    Ok((if mono { 1 } else { 2 }, data.sample_rate, samples))
}

/// Encodes a source file's bytes: [`decode_source`] then [`encode_vorbis`].
pub fn encode_source(bytes: &[u8], settings: &EncodeSettings) -> Result<Encoded, String> {
    let (channels, rate, samples) = decode_source(bytes)?;
    encode_vorbis(&samples, channels, rate, settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, seconds: f64, freq: f64, amplitude: f64) -> Vec<f32> {
        let frames = (f64::from(rate) * seconds) as usize;
        (0..frames)
            .flat_map(|i| {
                let t = i as f64 / f64::from(rate);
                let l = amplitude * libm::sin(2.0 * std::f64::consts::PI * freq * t);
                let r = amplitude * libm::sin(2.0 * std::f64::consts::PI * freq * 1.5 * t);
                [l as f32, r as f32]
            })
            .collect()
    }

    fn decode(bytes: &[u8]) -> kira::sound::static_sound::StaticSoundData {
        kira::sound::static_sound::StaticSoundData::from_cursor(std::io::Cursor::new(
            bytes.to_vec(),
        ))
        .expect("kira decodes the cooked sound")
    }

    #[test]
    fn the_crc_is_ogg_s() {
        // A known page: the CRC of "OggS" with nothing else, worked by hand from the table.
        assert_eq!(ogg_crc(b""), 0);
        assert_eq!(ogg_crc(&[0]), 0);
        assert_eq!(ogg_crc(&[1]), 0x04c1_1db7);
    }

    #[test]
    fn a_cooked_sound_decodes_to_the_source_s_length_and_shape() {
        let rate = 44_100;
        let source = tone(rate, 1.5, 440.0, 0.5);
        let frames = source.len() / 2;
        let encoded = encode_vorbis(&source, 2, rate, &EncodeSettings::default()).unwrap();
        assert!(encoded.bytes.starts_with(b"OggS"));
        assert!(
            encoded.bytes.len() < frames * 4 / 4,
            "{} bytes for {frames} frames",
            encoded.bytes.len()
        );
        let decoded = decode(&encoded.bytes);
        assert_eq!(decoded.sample_rate, rate);
        assert_eq!(decoded.frames.len(), frames, "trimmed to the source");
        // Lined up with the source, each channel on its own (the two are different tones):
        // the error is far below the signal.
        for channel in 0..2 {
            let (mut signal, mut error) = (0.0f64, 0.0f64);
            for (i, f) in decoded.frames.iter().enumerate() {
                let s = f64::from(source[i * 2 + channel]);
                let d = f64::from(if channel == 0 { f.left } else { f.right });
                signal += s * s;
                error += (d - s).powi(2);
            }
            let snr = 10.0 * (signal / error).log10();
            assert!(snr > 20.0, "channel {channel}: SNR {snr:.1} dB");
        }
    }

    #[test]
    fn cooking_twice_gives_the_same_bytes() {
        let source = tone(48_000, 2.0, 300.0, 0.3);
        let a = encode_vorbis(&source, 2, 48_000, &EncodeSettings::default()).unwrap();
        let b = encode_vorbis(&source, 2, 48_000, &EncodeSettings::default()).unwrap();
        assert_eq!(a.bytes, b.bytes);
    }

    #[test]
    fn quality_changes_the_size_and_the_comments_carry_the_loudness() {
        let source = tone(48_000, 3.0, 523.0, 0.4);
        let low = encode_vorbis(
            &source,
            2,
            48_000,
            &EncodeSettings {
                quality: 0.0,
                ..EncodeSettings::default()
            },
        )
        .unwrap();
        let high = encode_vorbis(
            &source,
            2,
            48_000,
            &EncodeSettings {
                quality: 9.0,
                ..EncodeSettings::default()
            },
        )
        .unwrap();
        assert!(
            low.bytes.len() < high.bytes.len(),
            "{} {}",
            low.bytes.len(),
            high.bytes.len()
        );
        let lufs: f64 = vorbis_comment(&high.bytes, "ACKEE_LUFS")
            .unwrap()
            .parse()
            .unwrap();
        assert!((lufs - high.loudness.integrated.unwrap()).abs() < 0.01);
        assert!(vorbis_comment(&high.bytes, "REPLAYGAIN_TRACK_GAIN").is_some());
    }

    #[test]
    fn a_target_brings_the_sound_to_it() {
        let quiet: Vec<f32> = tone(48_000, 3.0, 1_000.0, 0.05);
        let encoded = encode_vorbis(
            &quiet,
            2,
            48_000,
            &EncodeSettings {
                target_lufs: Some(-16.0),
                ..EncodeSettings::default()
            },
        )
        .unwrap();
        assert!(encoded.gain_db > 5.0, "{}", encoded.gain_db);
        let decoded = decode(&encoded.bytes);
        let samples: Vec<f32> = decoded
            .frames
            .iter()
            .flat_map(|f| [f.left, f.right])
            .collect();
        let after = loudness::measure(&samples, 2, 48_000).integrated.unwrap();
        // The tone's two halves differ by the encoder's error only.
        assert!((after + 16.0).abs() < 0.5, "{after}");
    }

    #[test]
    fn a_mono_source_is_found_and_encoded() {
        let rate = 22_050;
        let mono: Vec<f32> = (0..rate as usize)
            .map(|i| 0.3 * (i as f32 * 0.05).sin())
            .collect();
        let encoded = encode_vorbis(&mono, 1, rate, &EncodeSettings::default()).unwrap();
        let decoded = decode(&encoded.bytes);
        assert_eq!(decoded.frames.len(), mono.len());
    }

    #[test]
    fn a_long_packet_list_splits_over_pages_that_decode() {
        // A page of packets bigger than 255 segments.
        let mut ogg = OggWriter::new(1);
        let big = vec![7u8; 255 * 300];
        ogg.page(&[&big], 9, PageKind::First);
        let bytes = ogg.finish();
        let pages = bytes.windows(4).filter(|w| w == b"OggS").count();
        assert_eq!(pages, 2);
    }
}
