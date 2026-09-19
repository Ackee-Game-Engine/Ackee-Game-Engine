//! The `.ackhair` strand format, version 1: reading it, writing it and checking it.
//!
//! The layout is the one `docs/book/src/reference/character-sidecars.md` specifies, and this
//! module is written against that page rather than against any particular writer, so a file
//! from the Blender add-on and a file from the creator are the same file. Nothing here depends
//! on the rest of the crate, so a renderer can take this module and read grooms with it.
//!
//! ```text
//! offset  type        field
//! 0       [u8; 8]     magic            "ACKHAIR\0"
//! 8       u32         version          1
//! 12      u32         strand_count     S
//! 16      u32         point_count      P
//! 20      f32         root_width       metres
//! 24      f32         tip_width        metres
//! 28      f32         clump            0..1
//! 32      f32         frizz            0..1
//! 36      u32         children         child strands generated per guide at load
//! 40      f32[3]      root_colour      linear RGB
//! 52      f32[3]      tip_colour       linear RGB
//! 64      u32[S]      first_point      strictly increasing; first_point[0] = 0
//! 64+4S   f32[3][P]   positions        strand points, root first
//! ```
//!
//! Little-endian, no padding, no trailing bytes: exactly `64 + 4 * S + 12 * P` long.

/// The eight bytes every groom starts with.
pub const MAGIC: [u8; 8] = *b"ACKHAIR\0";
/// The only version this reads and the only one it writes.
pub const VERSION: u32 = 1;
/// The header's length, and the offset of `first_point`.
pub const HEADER: usize = 64;
/// The suffix a groom's file carries.
pub const SUFFIX: &str = ".ackhair";

/// A groom: guide strands and the parameters the child strands are grown from at load.
#[derive(Debug, Clone, PartialEq)]
pub struct Groom {
    /// What the groom is called. It is not in the file — the file's name carries it — but
    /// everything that holds a groom in memory wants it.
    pub name: String,
    /// Where each strand's points begin, strictly increasing and starting at zero.
    pub first_point: Vec<u32>,
    /// Every strand's points end to end, root first, in the character's space and in metres.
    pub positions: Vec<[f32; 3]>,
    pub root_width: f32,
    pub tip_width: f32,
    pub clump: f32,
    pub frizz: f32,
    pub children: u32,
    pub root_colour: [f32; 3],
    pub tip_colour: [f32; 3],
}

impl Default for Groom {
    /// The defaults the specification gives, and no strands.
    fn default() -> Self {
        Self {
            name: String::new(),
            first_point: Vec::new(),
            positions: Vec::new(),
            root_width: 0.000_08,
            tip_width: 0.000_02,
            clump: 0.4,
            frizz: 0.1,
            children: 16,
            root_colour: [0.09, 0.05, 0.03],
            tip_colour: [0.20, 0.12, 0.07],
        }
    }
}

impl Groom {
    /// A named groom with the default parameters.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn strand_count(&self) -> usize {
        self.first_point.len()
    }

    /// Adds a strand. Strands of fewer than two points are not added: the format does not
    /// allow them and a strand with one point has no direction.
    pub fn push_strand(&mut self, points: &[[f32; 3]]) {
        if points.len() < 2 {
            return;
        }
        self.first_point.push(self.positions.len() as u32);
        self.positions.extend_from_slice(points);
    }

    /// One strand's points.
    pub fn strand(&self, index: usize) -> &[[f32; 3]] {
        let first = self.first_point[index] as usize;
        let end = self
            .first_point
            .get(index + 1)
            .map_or(self.positions.len(), |&next| next as usize);
        &self.positions[first..end]
    }

    /// How long the encoded file is, which is the only length it may be.
    pub fn encoded_len(&self) -> usize {
        HEADER + 4 * self.strand_count() + 12 * self.positions.len()
    }

    /// Moves every point of the groom, which is how a groom is re-rooted onto a morphed scalp.
    pub fn displace(&mut self, deltas: &[glam::Vec3]) {
        for (position, delta) in self.positions.iter_mut().zip(deltas) {
            for k in 0..3 {
                position[k] += delta[k];
            }
        }
    }
}

/// What a groom's bytes can be wrong about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AckhairError {
    NotAGroom,
    UnknownVersion(u32),
    /// The file's length is not what its counts say it should be.
    WrongLength {
        expected: usize,
        found: usize,
    },
    /// `first_point` is not strictly increasing from zero, or a strand has under two points.
    BadStrands,
}

impl std::fmt::Display for AckhairError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAGroom => write!(f, "not an `.ackhair` file: the magic is wrong"),
            Self::UnknownVersion(version) => {
                write!(f, "`.ackhair` version {version}; this reads version 1")
            }
            Self::WrongLength { expected, found } => write!(
                f,
                "an `.ackhair` of these counts is {expected} bytes long, and this one is {found}"
            ),
            Self::BadStrands => write!(
                f,
                "a groom's strands must start at point zero, begin one after another and have \
                 at least two points each"
            ),
        }
    }
}

impl std::error::Error for AckhairError {}

/// Writes a groom.
pub fn encode(groom: &Groom) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(groom.encoded_len());
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&(groom.strand_count() as u32).to_le_bytes());
    bytes.extend_from_slice(&(groom.positions.len() as u32).to_le_bytes());
    for value in [groom.root_width, groom.tip_width, groom.clump, groom.frizz] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(&groom.children.to_le_bytes());
    for colour in [groom.root_colour, groom.tip_colour] {
        for channel in colour {
            bytes.extend_from_slice(&channel.to_le_bytes());
        }
    }
    debug_assert_eq!(bytes.len(), HEADER);
    for &first in &groom.first_point {
        bytes.extend_from_slice(&first.to_le_bytes());
    }
    for point in &groom.positions {
        for coordinate in point {
            bytes.extend_from_slice(&coordinate.to_le_bytes());
        }
    }
    debug_assert_eq!(bytes.len(), groom.encoded_len());
    bytes
}

/// Reads a groom, checking the magic, the version and the length before it trusts anything.
pub fn decode(bytes: &[u8], name: impl Into<String>) -> Result<Groom, AckhairError> {
    if bytes.len() < HEADER || bytes[..8] != MAGIC {
        return Err(AckhairError::NotAGroom);
    }
    let u32_at = |offset: usize| {
        u32::from_le_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("four bytes inside the header"),
        )
    };
    let f32_at = |offset: usize| f32::from_bits(u32_at(offset));
    let version = u32_at(8);
    if version != VERSION {
        return Err(AckhairError::UnknownVersion(version));
    }
    let strands = u32_at(12) as usize;
    let points = u32_at(16) as usize;
    let expected = HEADER + 4 * strands + 12 * points;
    if bytes.len() != expected {
        return Err(AckhairError::WrongLength {
            expected,
            found: bytes.len(),
        });
    }
    let mut groom = Groom {
        name: name.into(),
        root_width: f32_at(20),
        tip_width: f32_at(24),
        clump: f32_at(28),
        frizz: f32_at(32),
        children: u32_at(36),
        root_colour: [f32_at(40), f32_at(44), f32_at(48)],
        tip_colour: [f32_at(52), f32_at(56), f32_at(60)],
        first_point: Vec::with_capacity(strands),
        positions: Vec::with_capacity(points),
    };
    for strand in 0..strands {
        groom.first_point.push(u32_at(HEADER + strand * 4));
    }
    let base = HEADER + 4 * strands;
    for point in 0..points {
        let at = base + point * 12;
        groom
            .positions
            .push([f32_at(at), f32_at(at + 4), f32_at(at + 8)]);
    }
    if !strands_are_sound(&groom) {
        return Err(AckhairError::BadStrands);
    }
    Ok(groom)
}

fn strands_are_sound(groom: &Groom) -> bool {
    if groom.first_point.is_empty() {
        return groom.positions.is_empty();
    }
    if groom.first_point[0] != 0 {
        return false;
    }
    for strand in 0..groom.strand_count() {
        let first = groom.first_point[strand] as usize;
        let end = groom
            .first_point
            .get(strand + 1)
            .map_or(groom.positions.len(), |&next| next as usize);
        if end <= first + 1 || end > groom.positions.len() {
            return false;
        }
    }
    true
}

/// A name safe to put in a file name: anything outside `A-Z a-z 0-9 _ -` becomes `_`, the rule
/// the side-car reference gives for a groom's file.
pub fn safe_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groom() -> Groom {
        let mut groom = Groom::new("Hair");
        groom.push_strand(&[[0.0, 1.7, 0.0], [0.0, 1.72, -0.01], [0.0, 1.73, -0.03]]);
        groom.push_strand(&[[0.01, 1.7, 0.0], [0.01, 1.72, -0.01]]);
        groom.root_colour = [0.2, 0.1, 0.05];
        groom.children = 24;
        groom
    }

    #[test]
    fn a_groom_round_trips_through_the_bytes_the_specification_gives() {
        let groom = groom();
        let bytes = encode(&groom);
        // Two strands, five points: 64 + 4 * 2 + 12 * 5.
        assert_eq!(bytes.len(), 64 + 8 + 60);
        assert_eq!(&bytes[..8], b"ACKHAIR\0");
        assert_eq!(&bytes[8..12], &1u32.to_le_bytes());
        assert_eq!(&bytes[12..16], &2u32.to_le_bytes());
        assert_eq!(&bytes[16..20], &5u32.to_le_bytes());
        assert_eq!(&bytes[20..24], &0.000_08f32.to_le_bytes());
        assert_eq!(&bytes[36..40], &24u32.to_le_bytes());
        assert_eq!(&bytes[40..44], &0.2f32.to_le_bytes());
        // `first_point` sits at 64 and the positions at 64 + 4 * 2.
        assert_eq!(&bytes[64..68], &0u32.to_le_bytes());
        assert_eq!(&bytes[68..72], &3u32.to_le_bytes());
        assert_eq!(&bytes[72..76], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[76..80], &1.7f32.to_le_bytes());

        assert_eq!(decode(&bytes, "Hair").unwrap(), groom);
        assert_eq!(groom.strand(0).len(), 3);
        assert_eq!(groom.strand(1).len(), 2);
    }

    #[test]
    fn an_empty_groom_is_a_header_and_nothing_else() {
        let bytes = encode(&Groom::new("Bald"));
        assert_eq!(bytes.len(), 64);
        assert_eq!(decode(&bytes, "Bald").unwrap().strand_count(), 0);
    }

    #[test]
    fn bad_bytes_are_refused_rather_than_trusted() {
        let bytes = encode(&groom());
        assert_eq!(decode(b"nonsense", "x"), Err(AckhairError::NotAGroom));
        let mut wrong = bytes.clone();
        wrong[8] = 2;
        assert_eq!(decode(&wrong, "x"), Err(AckhairError::UnknownVersion(2)));
        let short = &bytes[..bytes.len() - 12];
        assert!(matches!(
            decode(short, "x"),
            Err(AckhairError::WrongLength { .. })
        ));
        // A strand that starts somewhere other than point zero.
        let mut wrong = bytes.clone();
        wrong[64..68].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(decode(&wrong, "x"), Err(AckhairError::BadStrands));
    }

    #[test]
    fn a_grooms_file_name_keeps_only_what_a_file_name_may_hold() {
        assert_eq!(safe_name("Long Straight"), "Long_Straight");
        assert_eq!(safe_name("bob-2"), "bob-2");
        assert_eq!(safe_name("Ada"), "Ada");
    }
}
