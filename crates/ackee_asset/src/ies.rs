//! IES photometric profiles: the shape of a real luminaire's light.
//!
//! A spot light with an inner and an outer angle is a cone with a soft edge, and no real lamp
//! is that. A downlight has a bright core and a ring; a wall washer throws forward and not
//! back; a bare bulb in a shade is bright below and dim above. Manufacturers publish that
//! shape as an IESNA LM-63 file — a table of candela against vertical and horizontal angle —
//! and this reads one.
//!
//! The cooked form is a [`IES_WIDTH`] × [`IES_HEIGHT`] table of candela normalized to its
//! peak, which the renderer uploads as an `R16Float` texture and a spot light multiplies by.
//! Normalized because Ackee's lights already carry their own intensity: the profile says what
//! shape the light is, not how much of it there is.

use std::path::Path;

/// Horizontal and vertical samples of a cooked profile. 128 × 64 is finer than any published
/// file's own table and is four kilobytes of texture.
pub const IES_WIDTH: usize = 128;
pub const IES_HEIGHT: usize = 64;

pub const IES_MAGIC: &[u8; 8] = b"ACKIES\0\0";
pub const IES_VERSION: u32 = 1;

/// A photometric profile: candela over the sphere, normalized to its peak.
#[derive(Debug, Clone, PartialEq)]
pub struct IesProfile {
    /// `IES_HEIGHT` rows of `IES_WIDTH`, vertical angle down the rows from 0 (straight down
    /// the light's axis) to 180, horizontal across the columns from 0 to 360.
    pub samples: Vec<f32>,
    /// The brightest candela in the file, before normalizing: what the luminaire actually
    /// puts out along its brightest direction.
    pub peak_candela: f32,
}

impl IesProfile {
    /// The normalized intensity at a vertical and horizontal angle, in radians.
    pub fn sample(&self, vertical: f32, horizontal: f32) -> f32 {
        let v = (vertical / std::f32::consts::PI).clamp(0.0, 1.0) * (IES_HEIGHT - 1) as f32;
        let h = (horizontal / std::f32::consts::TAU).rem_euclid(1.0) * IES_WIDTH as f32;
        let (v0, h0) = (v.floor() as usize, h.floor() as usize % IES_WIDTH);
        let (v1, h1) = ((v0 + 1).min(IES_HEIGHT - 1), (h0 + 1) % IES_WIDTH);
        let (tv, th) = (v - v0 as f32, h - h.floor());
        let at = |r: usize, c: usize| self.samples[r * IES_WIDTH + c];
        let top = at(v0, h0) + (at(v0, h1) - at(v0, h0)) * th;
        let bottom = at(v1, h0) + (at(v1, h1) - at(v1, h0)) * th;
        top + (bottom - top) * tv
    }

    /// The vertical angle the profile is brightest at, in radians.
    pub fn peak_angle(&self) -> f32 {
        let mut best = (0usize, f32::MIN);
        for row in 0..IES_HEIGHT {
            let brightest = (0..IES_WIDTH)
                .map(|c| self.samples[row * IES_WIDTH + c])
                .fold(f32::MIN, f32::max);
            if brightest > best.1 {
                best = (row, brightest);
            }
        }
        best.0 as f32 / (IES_HEIGHT - 1) as f32 * std::f32::consts::PI
    }
}

/// Parses an IESNA LM-63 file (the 1986, 1991, 1995 and 2002 layouts, which differ only in
/// their header) and resamples it onto the cooked grid.
pub fn parse_ies(text: &str) -> Result<IesProfile, String> {
    // The photometric data begins after the line that starts with TILT; everything before it
    // is keywords, and every revision of the format agrees on that much.
    let body = match text.find("TILT=") {
        Some(at) => {
            let rest = &text[at..];
            let line_end = rest.find('\n').ok_or("the file ends at its TILT line")?;
            // `TILT=INCLUDE` is followed by a tilt table; Ackee does not tilt lamps, and
            // reading past it would take the tilt numbers for photometry.
            if rest[..line_end].contains("INCLUDE") {
                return Err(
                    "`TILT=INCLUDE` is not supported: a tilted lamp is not a profile".into(),
                );
            }
            &rest[at_least(line_end + 1, rest.len())..]
        }
        None => return Err("no `TILT=` line: this is not an IES photometric file".into()),
    };
    let mut numbers = body
        .split_whitespace()
        .filter(|word| !word.is_empty())
        .map(|word| word.trim_end_matches(','))
        .map(|word| word.parse::<f32>());
    let mut next = |what: &str| -> Result<f32, String> {
        numbers
            .next()
            .ok_or_else(|| format!("the file ends where {what} should be"))?
            .map_err(|_| format!("{what} is not a number"))
    };
    let _lamps = next("the lamp count")?;
    let lumens_per_lamp = next("the lumens per lamp")?;
    let multiplier = next("the candela multiplier")?;
    let vertical_count = next("the vertical angle count")? as usize;
    let horizontal_count = next("the horizontal angle count")? as usize;
    let _photometric_type = next("the photometric type")?;
    let _units = next("the units type")?;
    for axis in ["width", "length", "height"] {
        next(&format!("the luminous {axis}"))?;
    }
    let _ballast = next("the ballast factor")?;
    let _future = next("the future-use field")?;
    let _input_watts = next("the input watts")?;
    if vertical_count == 0 || horizontal_count == 0 {
        return Err("a profile with no angles has no shape".into());
    }
    if vertical_count > 4096 || horizontal_count > 4096 {
        return Err(format!(
            "{vertical_count} x {horizontal_count} angles is not a photometric file"
        ));
    }
    let mut vertical = Vec::with_capacity(vertical_count);
    for _ in 0..vertical_count {
        vertical.push(next("a vertical angle")?);
    }
    let mut horizontal = Vec::with_capacity(horizontal_count);
    for _ in 0..horizontal_count {
        horizontal.push(next("a horizontal angle")?);
    }
    let mut candela = vec![0.0f32; vertical_count * horizontal_count];
    for h in 0..horizontal_count {
        for v in 0..vertical_count {
            candela[h * vertical_count + v] = next("a candela value")? * multiplier;
        }
    }
    let _ = lumens_per_lamp;

    let peak = candela.iter().copied().fold(0.0f32, f32::max);
    if peak <= 0.0 {
        return Err("every candela value is zero: the lamp emits nothing".into());
    }

    // Resample onto the cooked grid. The file's angles are in degrees and need not be evenly
    // spaced, so each cooked sample interpolates between the two angles that bracket it.
    let mut samples = vec![0.0f32; IES_WIDTH * IES_HEIGHT];
    for row in 0..IES_HEIGHT {
        let v_deg = row as f32 / (IES_HEIGHT - 1) as f32 * 180.0;
        for column in 0..IES_WIDTH {
            let h_deg = column as f32 / IES_WIDTH as f32 * 360.0;
            let value = lookup(
                &vertical,
                &horizontal,
                &candela,
                vertical_count,
                v_deg,
                h_deg,
            );
            samples[row * IES_WIDTH + column] = (value / peak).clamp(0.0, 1.0);
        }
    }
    Ok(IesProfile {
        samples,
        peak_candela: peak,
    })
}

fn at_least(value: usize, limit: usize) -> usize {
    value.min(limit)
}

/// Bilinear lookup in the file's own, possibly uneven, angle tables.
///
/// A file with one horizontal angle is rotationally symmetric; one that stops at 90 or 180
/// degrees is symmetric about that plane, which is how the format says "the other half is a
/// mirror image" rather than repeating it.
fn lookup(
    vertical: &[f32],
    horizontal: &[f32],
    candela: &[f32],
    vertical_count: usize,
    v_deg: f32,
    h_deg: f32,
) -> f32 {
    let h_deg = mirror_horizontal(horizontal, h_deg);
    let (v0, v1, tv) = bracket(vertical, v_deg);
    let (h0, h1, th) = bracket(horizontal, h_deg);
    let at = |h: usize, v: usize| candela[h * vertical_count + v];
    let a = at(h0, v0) + (at(h0, v1) - at(h0, v0)) * tv;
    let b = at(h1, v0) + (at(h1, v1) - at(h1, v0)) * tv;
    a + (b - a) * th
}

/// Folds an angle into the range the file covers, which is how LM-63 expresses symmetry.
fn mirror_horizontal(horizontal: &[f32], h_deg: f32) -> f32 {
    let last = horizontal.last().copied().unwrap_or(0.0);
    if horizontal.len() <= 1 || last <= 0.0 {
        return 0.0;
    }
    let mut angle = h_deg.rem_euclid(360.0);
    if last <= 90.5 {
        // Quadrant symmetry: fold into 0..90.
        angle = angle.rem_euclid(180.0);
        if angle > 90.0 {
            angle = 180.0 - angle;
        }
    } else if last <= 180.5 && angle > 180.0 {
        angle = 360.0 - angle;
    }
    angle.min(last)
}

/// The two entries of a sorted table bracketing a value, and where between them it sits.
fn bracket(table: &[f32], value: f32) -> (usize, usize, f32) {
    if table.len() == 1 {
        return (0, 0, 0.0);
    }
    let last = table.len() - 1;
    if value <= table[0] {
        return (0, 0, 0.0);
    }
    if value >= table[last] {
        return (last, last, 0.0);
    }
    let upper = table.iter().position(|&a| a >= value).unwrap_or(last);
    let lower = upper.saturating_sub(1);
    let span = (table[upper] - table[lower]).abs().max(1e-6);
    (lower, upper, (value - table[lower]) / span)
}

pub fn is_ies(bytes: &[u8]) -> bool {
    bytes.starts_with(IES_MAGIC)
}

/// The pack name a cooked profile takes: the `.ies` file's name with `.ackies` appended.
pub fn ies_name(source: &Path) -> std::path::PathBuf {
    let mut name = source.as_os_str().to_owned();
    name.push(".ackies");
    name.into()
}

pub fn encode_ies(profile: &IesProfile) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(20 + profile.samples.len() * 4);
    bytes.extend_from_slice(IES_MAGIC);
    bytes.extend_from_slice(&IES_VERSION.to_le_bytes());
    bytes.extend_from_slice(&(IES_WIDTH as u32).to_le_bytes());
    bytes.extend_from_slice(&(IES_HEIGHT as u32).to_le_bytes());
    bytes.extend_from_slice(&profile.peak_candela.to_le_bytes());
    for sample in &profile.samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

pub fn decode_ies(bytes: &[u8]) -> Result<IesProfile, String> {
    if !is_ies(bytes) || bytes.len() < 20 {
        return Err("not a cooked photometric profile".into());
    }
    let u32_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
    let version = u32_at(8);
    if version != IES_VERSION {
        return Err(format!(
            "photometric profile version {version} is not supported (expected {IES_VERSION}); cook the game again"
        ));
    }
    let (width, height) = (u32_at(12) as usize, u32_at(16) as usize);
    if width != IES_WIDTH || height != IES_HEIGHT {
        return Err(format!(
            "a cooked profile is {IES_WIDTH} x {IES_HEIGHT}, and this one is {width} x {height}"
        ));
    }
    let peak_candela = f32::from_le_bytes(bytes[20..24].try_into().map_err(|_| "truncated")?);
    let body = &bytes[24..];
    if body.len() != width * height * 4 {
        return Err("photometric profile is truncated or has trailing bytes".into());
    }
    let samples = body
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect();
    Ok(IesProfile {
        samples,
        peak_candela,
    })
}

/// Loads a profile from a `.ies` file or a cooked one, whichever is there.
pub fn load_ies(path: &Path) -> Result<IesProfile, String> {
    let bytes = ackee_vfs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if is_ies(&bytes) {
        return decode_ies(&bytes);
    }
    // LM-63 files are ASCII, and some are written with bytes that are not valid UTF-8 in
    // their keyword block; the photometry itself is always plain.
    let text = String::from_utf8_lossy(&bytes);
    parse_ies(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose candela peak is at `peak_deg` from the axis, rotationally symmetric.
    fn cone_file(peak_deg: f32) -> String {
        let angles: Vec<f32> = (0..=18).map(|i| i as f32 * 10.0).collect();
        let values: Vec<String> = angles
            .iter()
            .map(|a| {
                let d = (a - peak_deg).abs();
                format!("{:.3}", (1.0 - d / 45.0).max(0.02) * 1000.0)
            })
            .collect();
        format!(
            "IESNA:LM-63-2002\n[TEST] a cone\nTILT=NONE\n1 1000 1 19 1 1 2 0 0 0\n1 1 100\n{}\n0\n{}\n",
            angles
                .iter()
                .map(|a| format!("{a:.1}"))
                .collect::<Vec<_>>()
                .join(" "),
            values.join(" ")
        )
    }

    #[test]
    fn a_profile_peaks_where_the_file_says() {
        for peak_deg in [0.0f32, 30.0, 60.0] {
            let profile = parse_ies(&cone_file(peak_deg)).expect("parses");
            let got = profile.peak_angle().to_degrees();
            assert!(
                (got - peak_deg).abs() < 4.0,
                "the file peaks at {peak_deg} degrees and the profile at {got}"
            );
            // And the peak is where the normalized value reaches one.
            let at_peak = profile.sample(peak_deg.to_radians(), 0.0);
            assert!((at_peak - 1.0).abs() < 0.05, "{at_peak} at the peak");
        }
    }

    #[test]
    fn the_peak_candela_is_what_the_file_put_out() {
        let profile = parse_ies(&cone_file(0.0)).expect("parses");
        assert!(
            (profile.peak_candela - 1000.0).abs() < 1.0,
            "the brightest value in the file is 1000 cd, got {}",
            profile.peak_candela
        );
        // The samples themselves are normalized, so a profile says shape and not amount.
        assert!(profile.samples.iter().all(|&s| (0.0..=1.0).contains(&s)));
    }

    #[test]
    fn cooked_profiles_round_trip() {
        let profile = parse_ies(&cone_file(20.0)).expect("parses");
        let bytes = encode_ies(&profile);
        assert!(is_ies(&bytes));
        assert_eq!(decode_ies(&bytes).expect("decodes"), profile);
        assert!(decode_ies(b"ACKIES\0\0xxxx").is_err(), "truncated");
        assert!(!is_ies(b"IESNA:LM-63-2002"));
    }

    #[test]
    fn broken_files_say_what_is_wrong() {
        assert!(parse_ies("IESNA91\n").unwrap_err().contains("TILT"));
        assert!(
            parse_ies("TILT=INCLUDE\n1 1 1\n")
                .unwrap_err()
                .contains("tilted"),
        );
        assert!(
            parse_ies("TILT=NONE\n1 1000 1 0 1 1 2 0 0 0\n1 1 100\n")
                .unwrap_err()
                .contains("no angles")
        );
        assert!(
            parse_ies("TILT=NONE\n1 1000 1 2 1 1 2 0 0 0\n1 1 100\n0 90\n0\n0 0\n")
                .unwrap_err()
                .contains("zero")
        );
    }

    #[test]
    fn a_rotationally_symmetric_file_is_the_same_all_the_way_round() {
        let profile = parse_ies(&cone_file(30.0)).expect("parses");
        let at = |h: f32| profile.sample(30f32.to_radians(), h.to_radians());
        for angle in [0.0f32, 90.0, 180.0, 270.0, 359.0] {
            assert!(
                (at(angle) - at(0.0)).abs() < 1e-3,
                "a file with one horizontal angle is the same at {angle} degrees"
            );
        }
    }
}
