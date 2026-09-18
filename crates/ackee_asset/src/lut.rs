//! Colour lookup tables: `.cube` files, and the cooked 3D texture they become.
//!
//! A `.cube` file is the format every grading tool exports: a header saying how big the cube
//! is and what range it covers, then one RGB triple per entry with red varying fastest. They
//! come at 17, 32, 33 or 64 a side; the renderer wants one size so that one sampler and one
//! shader constant serve every LUT, so cooking resamples to [`LUT_SIZE`] with trilinear
//! interpolation.
//!
//! The cooked form is `ACKLUT3D`: the size, then `LUT_SIZE³` RGB triples as `f32`, which the
//! renderer uploads as an `Rgba16Float` 3D texture.

use std::path::Path;

/// The side of a cooked lookup cube. 32 is what HDRP and Unreal both settled on: the banding
/// a 16-cube shows on a gradient is gone by 32, and 64 is eight times the memory for a
/// difference nobody has been able to point at.
pub const LUT_SIZE: usize = 32;

pub const LUT_MAGIC: &[u8; 8] = b"ACKLUT3D";
pub const LUT_VERSION: u32 = 1;

/// A colour lookup table: `LUT_SIZE³` RGB entries, red varying fastest.
#[derive(Debug, Clone, PartialEq)]
pub struct Lut {
    pub entries: Vec<[f32; 3]>,
}

impl Default for Lut {
    fn default() -> Self {
        Self::identity()
    }
}

impl Lut {
    /// The table that changes nothing: each entry is its own coordinate.
    pub fn identity() -> Self {
        let n = LUT_SIZE;
        let step = 1.0 / (n - 1) as f32;
        let mut entries = Vec::with_capacity(n * n * n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    entries.push([r as f32 * step, g as f32 * step, b as f32 * step]);
                }
            }
        }
        Self { entries }
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::identity()
    }

    /// The entry at a cube coordinate.
    pub fn at(&self, r: usize, g: usize, b: usize) -> [f32; 3] {
        self.entries[(b * LUT_SIZE + g) * LUT_SIZE + r]
    }

    /// Looks a colour up with trilinear interpolation, as the shader does. Used by the tests
    /// and by `ackee bake`; the renderer lets the sampler do it.
    pub fn sample(&self, color: [f32; 3]) -> [f32; 3] {
        let last = (LUT_SIZE - 1) as f32;
        let coord = color.map(|c| c.clamp(0.0, 1.0) * last);
        let lo = coord.map(|c| c.floor() as usize);
        let hi = coord.map(|c| (c.ceil() as usize).min(LUT_SIZE - 1));
        let t = [
            coord[0] - lo[0] as f32,
            coord[1] - lo[1] as f32,
            coord[2] - lo[2] as f32,
        ];
        let mut out = [0.0; 3];
        for (i, out) in out.iter_mut().enumerate() {
            let corner = |r: usize, g: usize, b: usize| self.at(r, g, b)[i];
            let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
            let c00 = lerp(
                corner(lo[0], lo[1], lo[2]),
                corner(hi[0], lo[1], lo[2]),
                t[0],
            );
            let c10 = lerp(
                corner(lo[0], hi[1], lo[2]),
                corner(hi[0], hi[1], lo[2]),
                t[0],
            );
            let c01 = lerp(
                corner(lo[0], lo[1], hi[2]),
                corner(hi[0], lo[1], hi[2]),
                t[0],
            );
            let c11 = lerp(
                corner(lo[0], hi[1], hi[2]),
                corner(hi[0], hi[1], hi[2]),
                t[0],
            );
            *out = lerp(lerp(c00, c10, t[1]), lerp(c01, c11, t[1]), t[2]);
        }
        out
    }
}

/// Parses a `.cube` file and resamples it to [`LUT_SIZE`].
///
/// `LUT_1D_SIZE` files are refused: a 1D curve is not a colour cube, and reading one as if it
/// were would quietly grade only the neutrals.
pub fn parse_cube(text: &str) -> Result<Lut, String> {
    let mut size = None;
    let mut domain = ([0.0f32; 3], [1.0f32; 3]);
    let mut entries: Vec<[f32; 3]> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        let first = words.next().expect("the line is not empty");
        let at = || format!("line {}", number + 1);
        match first {
            "TITLE" => {}
            "LUT_1D_SIZE" => {
                return Err("this is a 1D curve (`LUT_1D_SIZE`), not a colour cube".into());
            }
            "LUT_3D_SIZE" => {
                let value: usize = words
                    .next()
                    .and_then(|w| w.parse().ok())
                    .ok_or_else(|| format!("{}: `LUT_3D_SIZE` needs a number", at()))?;
                if !(2..=256).contains(&value) {
                    return Err(format!("{}: a cube of {value} a side is not usable", at()));
                }
                size = Some(value);
            }
            "DOMAIN_MIN" | "DOMAIN_MAX" => {
                let values: Vec<f32> = words.filter_map(|w| w.parse().ok()).collect();
                let triple: [f32; 3] = values
                    .try_into()
                    .map_err(|_| format!("{}: `{first}` needs three numbers", at()))?;
                if first == "DOMAIN_MIN" {
                    domain.0 = triple;
                } else {
                    domain.1 = triple;
                }
            }
            _ => {
                let values: Vec<f32> = std::iter::once(first)
                    .chain(words)
                    .map(|w| {
                        w.parse::<f32>()
                            .map_err(|_| format!("{}: `{w}` is not a number", at()))
                    })
                    .collect::<Result<_, _>>()?;
                let triple: [f32; 3] = values
                    .try_into()
                    .map_err(|_| format!("{}: an entry is three numbers", at()))?;
                entries.push(triple);
            }
        }
    }
    let size = size.ok_or("no `LUT_3D_SIZE` in the file")?;
    if entries.len() != size * size * size {
        return Err(format!(
            "a cube of {size} a side has {} entries, and this has {}",
            size * size * size,
            entries.len()
        ));
    }
    // A domain other than 0..1 maps the input before the lookup; entries themselves are
    // whatever the grade produced and are left alone.
    let source = Lut { entries };
    Ok(resample(&source, size, domain))
}

/// Resamples a cube of `size` a side onto [`LUT_SIZE`], through its domain.
fn resample(source: &Lut, size: usize, domain: ([f32; 3], [f32; 3])) -> Lut {
    let last = (LUT_SIZE - 1) as f32;
    let step = 1.0 / last;
    let mut entries = Vec::with_capacity(LUT_SIZE * LUT_SIZE * LUT_SIZE);
    for b in 0..LUT_SIZE {
        for g in 0..LUT_SIZE {
            for r in 0..LUT_SIZE {
                let color = [r as f32 * step, g as f32 * step, b as f32 * step];
                entries.push(sample_cube(source, size, domain, color));
            }
        }
    }
    Lut { entries }
}

/// Trilinear lookup in a cube of any size, through its domain.
fn sample_cube(
    source: &Lut,
    size: usize,
    domain: ([f32; 3], [f32; 3]),
    color: [f32; 3],
) -> [f32; 3] {
    let last = (size - 1) as f32;
    let mut coord = [0.0f32; 3];
    for i in 0..3 {
        let span = (domain.1[i] - domain.0[i]).abs().max(1e-6);
        coord[i] = ((color[i] - domain.0[i]) / span).clamp(0.0, 1.0) * last;
    }
    let lo = coord.map(|c| c.floor() as usize);
    let hi = coord.map(|c| (c.ceil() as usize).min(size - 1));
    let t = [
        coord[0] - lo[0] as f32,
        coord[1] - lo[1] as f32,
        coord[2] - lo[2] as f32,
    ];
    let at = |r: usize, g: usize, b: usize| source.entries[(b * size + g) * size + r];
    let mut out = [0.0; 3];
    for (i, out) in out.iter_mut().enumerate() {
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        let c00 = lerp(at(lo[0], lo[1], lo[2])[i], at(hi[0], lo[1], lo[2])[i], t[0]);
        let c10 = lerp(at(lo[0], hi[1], lo[2])[i], at(hi[0], hi[1], lo[2])[i], t[0]);
        let c01 = lerp(at(lo[0], lo[1], hi[2])[i], at(hi[0], lo[1], hi[2])[i], t[0]);
        let c11 = lerp(at(lo[0], hi[1], hi[2])[i], at(hi[0], hi[1], hi[2])[i], t[0]);
        *out = lerp(lerp(c00, c10, t[1]), lerp(c01, c11, t[1]), t[2]);
    }
    out
}

pub fn is_lut(bytes: &[u8]) -> bool {
    bytes.starts_with(LUT_MAGIC)
}

/// The pack name a cooked LUT takes: the `.cube` file's name with `.acklut` appended.
pub fn lut_name(source: &Path) -> std::path::PathBuf {
    let mut name = source.as_os_str().to_owned();
    name.push(".acklut");
    name.into()
}

pub fn encode_lut(lut: &Lut) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(16 + lut.entries.len() * 12);
    bytes.extend_from_slice(LUT_MAGIC);
    bytes.extend_from_slice(&LUT_VERSION.to_le_bytes());
    bytes.extend_from_slice(&(LUT_SIZE as u32).to_le_bytes());
    for entry in &lut.entries {
        for channel in entry {
            bytes.extend_from_slice(&channel.to_le_bytes());
        }
    }
    bytes
}

pub fn decode_lut(bytes: &[u8]) -> Result<Lut, String> {
    if !is_lut(bytes) {
        return Err("not a cooked colour lookup table".into());
    }
    let version = u32::from_le_bytes(bytes[8..12].try_into().map_err(|_| "truncated")?);
    if version != LUT_VERSION {
        return Err(format!(
            "lookup table version {version} is not supported (expected {LUT_VERSION}); cook the game again"
        ));
    }
    let size = u32::from_le_bytes(bytes[12..16].try_into().map_err(|_| "truncated")?) as usize;
    if size != LUT_SIZE {
        return Err(format!(
            "a cooked lookup table is {LUT_SIZE} a side, and this one is {size}"
        ));
    }
    let count = size * size * size;
    let body = &bytes[16..];
    if body.len() != count * 12 {
        return Err("lookup table is truncated or has trailing bytes".into());
    }
    let entries = body
        .as_chunks::<12>()
        .0
        .iter()
        .map(|chunk| {
            let f = |i: usize| f32::from_le_bytes(chunk[i..i + 4].try_into().expect("4 bytes"));
            [f(0), f(4), f(8)]
        })
        .collect();
    Ok(Lut { entries })
}

/// Loads a lookup table from a `.cube` file or a cooked one, whichever is there.
pub fn load_lut(path: &Path) -> Result<Lut, String> {
    let bytes = ackee_vfs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if is_lut(&bytes) {
        return decode_lut(&bytes);
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{}: not a cooked table and not text either", path.display()))?;
    parse_cube(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `.cube` file of `size` a side that swaps red and blue, so a test can tell whether the
    /// table was applied and which way round.
    fn swap_cube(size: usize) -> String {
        let mut text = format!("TITLE \"swap\"\nLUT_3D_SIZE {size}\n");
        let step = 1.0 / (size - 1) as f32;
        for b in 0..size {
            for g in 0..size {
                for r in 0..size {
                    let (r, g, b) = (r as f32 * step, g as f32 * step, b as f32 * step);
                    text.push_str(&format!("{b} {g} {r}\n"));
                }
            }
        }
        text
    }

    #[test]
    fn an_identity_cube_round_trips() {
        let mut text = String::from("LUT_3D_SIZE 17\n");
        let step = 1.0 / 16.0;
        for b in 0..17 {
            for g in 0..17 {
                for r in 0..17 {
                    text.push_str(&format!(
                        "{} {} {}\n",
                        r as f32 * step,
                        g as f32 * step,
                        b as f32 * step
                    ));
                }
            }
        }
        let lut = parse_cube(&text).expect("parses");
        for color in [
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
            [0.5, 0.25, 0.75],
            [0.18, 0.18, 0.18],
        ] {
            let back = lut.sample(color);
            for i in 0..3 {
                assert!(
                    (back[i] - color[i]).abs() < 1.0 / 255.0,
                    "{color:?} came back as {back:?}"
                );
            }
        }
    }

    #[test]
    fn a_cube_is_resampled_to_the_cooked_size() {
        for size in [2, 17, 32, 33] {
            let lut = parse_cube(&swap_cube(size)).expect("parses");
            assert_eq!(lut.entries.len(), LUT_SIZE * LUT_SIZE * LUT_SIZE);
            let swapped = lut.sample([0.8, 0.4, 0.1]);
            assert!(
                (swapped[0] - 0.1).abs() < 0.02 && (swapped[2] - 0.8).abs() < 0.02,
                "a {size}-cube that swaps red and blue gave {swapped:?}"
            );
        }
    }

    #[test]
    fn cooked_tables_round_trip() {
        let lut = parse_cube(&swap_cube(17)).expect("parses");
        let bytes = encode_lut(&lut);
        assert_eq!(decode_lut(&bytes).expect("decodes"), lut);
        assert!(is_lut(&bytes));
        assert!(!is_lut(b"LUT_3D_SIZE 17"));
        assert!(decode_lut(b"ACKLUT3Dxxxx").is_err(), "truncated");
    }

    #[test]
    fn a_domain_maps_the_input_before_the_lookup() {
        // A cube that is black over 0..0.5 and white over 0.5..1, declared over 0..2: a
        // colour of 1.0 is then the middle of the cube.
        let mut text = String::from("LUT_3D_SIZE 2\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\n");
        for _ in 0..8 {
            text.push_str("0.25 0.25 0.25\n");
        }
        let lut = parse_cube(&text).expect("parses");
        assert!((lut.sample([1.0; 3])[0] - 0.25).abs() < 1e-4);
    }

    #[test]
    fn broken_files_say_what_is_wrong() {
        assert!(parse_cube("LUT_1D_SIZE 16\n").unwrap_err().contains("1D"));
        assert!(
            parse_cube("0.0 0.0 0.0\n")
                .unwrap_err()
                .contains("LUT_3D_SIZE")
        );
        assert!(
            parse_cube("LUT_3D_SIZE 2\n0.0 0.0 0.0\n")
                .unwrap_err()
                .contains("8 entries")
        );
        assert!(
            parse_cube("LUT_3D_SIZE 2\nred green blue\n")
                .unwrap_err()
                .contains("not a number")
        );
    }

    #[test]
    fn the_identity_table_is_the_one_that_changes_nothing() {
        let lut = Lut::identity();
        assert!(lut.is_identity());
        for color in [[0.0; 3], [1.0; 3], [0.31, 0.62, 0.93]] {
            let back = lut.sample(color);
            for i in 0..3 {
                assert!((back[i] - color[i]).abs() < 1e-5, "{color:?} -> {back:?}");
            }
        }
    }
}
