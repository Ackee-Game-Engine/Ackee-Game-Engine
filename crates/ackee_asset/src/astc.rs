//! ASTC, the block compression of phones and tablets (Phase 100A11, ADR 0134).
//!
//! Every Apple GPU since the A8 and every Vulkan or GLES 3.2 phone samples ASTC, and most of
//! them sample no BC format at all, so the cook writes ASTC for iOS, iPadOS and Android where it
//! writes BC for the desktop. The cook is pure Rust, so this is an encoder written for Ackee:
//! the low dynamic range profile, two-dimensional blocks, one partition and one weight plane,
//! with the endpoints stored directly (RGB, or RGBA where a block has alpha). That is a small
//! part of what ASTC can say; the rest (partitions, dual planes, the other endpoint modes) buys
//! quality at the cost of a search a cook should not wait for, and can be added mode by mode
//! without a change to the format, since every decoder reads all of it.
//!
//! Each block tries a few weight grids and weight precisions and keeps the one whose decoded
//! texels are nearest the source. The endpoints come from the texels' principal axis and are
//! fitted again by least squares to the quantized weights. Everything is integer or IEEE
//! arithmetic with no fused or transcendental operations, so a cook writes the same bytes on
//! every machine.
//!
//! [`decode_block`] decodes what this encoder writes, as a GPU does, for the error budgets and
//! for GPUs without ASTC (the desktop's), which get the levels decoded on the CPU.

use std::sync::OnceLock;

/// Bytes in one block, whatever its size in texels.
pub const BLOCK_BYTES: usize = 16;

/// A block's size in texels. The cook uses 4×4 and 8×8: wgpu takes a compressed texture only
/// in whole blocks, and a power-of-two texture is whole 4×4 and 8×8 blocks but not 5×5 or 6×6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AstcBlock {
    pub width: u32,
    pub height: u32,
}

impl AstcBlock {
    /// 8 bits a texel: the quality of BC7.
    pub const B4X4: Self = Self {
        width: 4,
        height: 4,
    };
    /// 2 bits a texel, for what the player sees least closely.
    pub const B8X8: Self = Self {
        width: 8,
        height: 8,
    };

    pub fn texels(self) -> usize {
        (self.width * self.height) as usize
    }

    /// Blocks across and down a `width` × `height` level.
    pub fn blocks(self, width: u32, height: u32) -> (u32, u32) {
        (width.div_ceil(self.width), height.div_ceil(self.height))
    }

    /// The stored size of a `width` × `height` level.
    pub fn level_bytes(self, width: u32, height: u32) -> usize {
        let (x, y) = self.blocks(width, height);
        x as usize * y as usize * BLOCK_BYTES
    }
}

// ----- Integer sequence encoding -------------------------------------------------------------

/// One of ASTC's twenty-one value ranges: `2^bits` values, times three with a trit, or five
/// with a quint. Index 0 is 2 values, 20 is 256, as the specification numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Range {
    trit: bool,
    quint: bool,
    bits: u32,
}

const fn range(trit: bool, quint: bool, bits: u32) -> Range {
    Range { trit, quint, bits }
}

const RANGES: [Range; 21] = [
    range(false, false, 1), // 2
    range(true, false, 0),  // 3
    range(false, false, 2), // 4
    range(false, true, 0),  // 5
    range(true, false, 1),  // 6
    range(false, false, 3), // 8
    range(false, true, 1),  // 10
    range(true, false, 2),  // 12
    range(false, false, 4), // 16
    range(false, true, 2),  // 20
    range(true, false, 3),  // 24
    range(false, false, 5), // 32
    range(false, true, 3),  // 40
    range(true, false, 4),  // 48
    range(false, false, 6), // 64
    range(false, true, 4),  // 80
    range(true, false, 5),  // 96
    range(false, false, 7), // 128
    range(false, true, 5),  // 160
    range(true, false, 6),  // 192
    range(false, false, 8), // 256
];

impl Range {
    fn levels(self) -> u32 {
        let base = 1 << self.bits;
        if self.trit {
            base * 3
        } else if self.quint {
            base * 5
        } else {
            base
        }
    }

    /// Bits `count` values take.
    fn sequence_bits(self, count: u32) -> u32 {
        count * self.bits
            + if self.trit {
                (8 * count).div_ceil(5)
            } else if self.quint {
                (7 * count).div_ceil(3)
            } else {
                0
            }
    }
}

/// The five trits eight bits hold, as the specification decodes them.
fn decode_trits(t: u32) -> [u32; 5] {
    let bit = |n: u32| (t >> n) & 1;
    let (c, t4, t3);
    if (t >> 2) & 7 == 7 {
        c = ((t >> 5) & 7) << 2 | (t & 3);
        t4 = 2;
        t3 = 2;
    } else {
        c = t & 0x1F;
        if (t >> 5) & 3 == 3 {
            t4 = 2;
            t3 = bit(7);
        } else {
            t4 = bit(7);
            t3 = (t >> 5) & 3;
        }
    }
    let cb = |n: u32| (c >> n) & 1;
    let (t2, t1, t0);
    if c & 3 == 3 {
        t2 = 2;
        t1 = cb(4);
        t0 = cb(3) << 1 | (cb(2) & !cb(3) & 1);
    } else if (c >> 2) & 3 == 3 {
        t2 = 2;
        t1 = 2;
        t0 = c & 3;
    } else {
        t2 = cb(4);
        t1 = (c >> 2) & 3;
        t0 = cb(1) << 1 | (cb(0) & !cb(1) & 1);
    }
    [t0, t1, t2, t3, t4]
}

/// The three quints seven bits hold, as the specification decodes them.
fn decode_quints(q: u32) -> [u32; 3] {
    let bit = |n: u32| (q >> n) & 1;
    if (q >> 1) & 3 == 3 && (q >> 5) & 3 == 0 {
        let q2 = bit(0) << 2 | (bit(4) & !bit(0) & 1) << 1 | (bit(3) & !bit(0) & 1);
        return [4, 4, q2];
    }
    let (q2, c);
    if (q >> 1) & 3 == 3 {
        q2 = 4;
        c = ((q >> 3) & 3) << 3 | (!(q >> 5) & 3) << 1 | bit(0);
    } else {
        q2 = (q >> 5) & 3;
        c = q & 0x1F;
    }
    let (q1, q0) = if c & 7 == 5 {
        (4, (c >> 3) & 3)
    } else {
        ((c >> 3) & 3, c & 7)
    };
    [q0, q1, q2]
}

/// For each packed value of five trits (`t0 + 3 t1 + 9 t2 + 27 t3 + 81 t4`) eight bits that
/// decode to it, and for three quints seven bits: found by decoding every pattern.
fn packings() -> &'static ([u8; 243], [u8; 125]) {
    static TABLES: OnceLock<([u8; 243], [u8; 125])> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut trits = [0u8; 243];
        let mut seen = [false; 243];
        for t in 0..256u32 {
            let [a, b, c, d, e] = decode_trits(t);
            let index = (a + 3 * b + 9 * c + 27 * d + 81 * e) as usize;
            if !seen[index] {
                seen[index] = true;
                trits[index] = t as u8;
            }
        }
        let mut quints = [0u8; 125];
        let mut seen = [false; 125];
        for q in 0..128u32 {
            let [a, b, c] = decode_quints(q);
            let index = (a + 5 * b + 25 * c) as usize;
            if !seen[index] {
                seen[index] = true;
                quints[index] = q as u8;
            }
        }
        (trits, quints)
    })
}

/// A little-endian stream of bits in a block.
#[derive(Default, Clone, Copy)]
struct Bits(u128);

impl Bits {
    fn put(&mut self, at: u32, count: u32, value: u32) {
        // Bits past the block's 128 are not there to write.
        let count = count.min(128u32.saturating_sub(at)).min(32);
        if count == 0 {
            return;
        }
        let mask = (1u128 << count) - 1;
        self.0 = (self.0 & !(mask << at)) | ((u128::from(value) & mask) << at);
    }

    fn get(self, at: u32, count: u32) -> u32 {
        let count = count.min(128u32.saturating_sub(at)).min(32);
        if count == 0 {
            return 0;
        }
        ((self.0 >> at) & ((1u128 << count) - 1)) as u32
    }
}

/// Writes `values` in `range` at bit `at`; each is `(trit or quint) << bits | low bits`.
fn encode_sequence(out: &mut Bits, at: u32, values: &[u32], range: Range) {
    let m = range.bits;
    let mut pos = at;
    if range.trit {
        let (trits, _) = packings();
        for group in values.chunks(5) {
            let mut digits = [0u32; 5];
            for (i, v) in group.iter().enumerate() {
                digits[i] = v >> m;
            }
            let packed = u32::from(
                trits[(digits[0] + 3 * digits[1] + 9 * digits[2] + 27 * digits[3] + 81 * digits[4])
                    as usize],
            );
            // Each value's low bits, then its share of the packed trits.
            const SHARES: [(u32, u32); 5] = [(0, 2), (2, 2), (4, 1), (5, 2), (7, 1)];
            for (i, v) in group.iter().enumerate() {
                out.put(pos, m, v & ((1 << m) - 1));
                pos += m;
                let (from, count) = SHARES[i];
                out.put(pos, count, packed >> from);
                pos += count;
            }
        }
    } else if range.quint {
        let (_, quints) = packings();
        for group in values.chunks(3) {
            let mut digits = [0u32; 3];
            for (i, v) in group.iter().enumerate() {
                digits[i] = v >> m;
            }
            let packed = u32::from(quints[(digits[0] + 5 * digits[1] + 25 * digits[2]) as usize]);
            const SHARES: [(u32, u32); 3] = [(0, 3), (3, 2), (5, 2)];
            for (i, v) in group.iter().enumerate() {
                out.put(pos, m, v & ((1 << m) - 1));
                pos += m;
                let (from, count) = SHARES[i];
                out.put(pos, count, packed >> from);
                pos += count;
            }
        }
    } else {
        for v in values {
            out.put(pos, m, *v);
            pos += m;
        }
    }
}

/// Reads `count` values in `range` from bit `at`.
fn decode_sequence(bits: Bits, at: u32, count: usize, range: Range) -> Vec<u32> {
    let m = range.bits;
    let mut out = Vec::with_capacity(count);
    let mut pos = at;
    if range.trit {
        const SHARES: [(u32, u32); 5] = [(0, 2), (2, 2), (4, 1), (5, 2), (7, 1)];
        while out.len() < count {
            let n = (count - out.len()).min(5);
            let mut low = [0u32; 5];
            let mut packed = 0;
            for i in 0..n {
                low[i] = bits.get(pos, m);
                pos += m;
                let (from, width) = SHARES[i];
                packed |= bits.get(pos, width) << from;
                pos += width;
            }
            let digits = decode_trits(packed);
            for i in 0..n {
                out.push(digits[i] << m | low[i]);
            }
        }
    } else if range.quint {
        const SHARES: [(u32, u32); 3] = [(0, 3), (3, 2), (5, 2)];
        while out.len() < count {
            let n = (count - out.len()).min(3);
            let mut low = [0u32; 3];
            let mut packed = 0;
            for i in 0..n {
                low[i] = bits.get(pos, m);
                pos += m;
                let (from, width) = SHARES[i];
                packed |= bits.get(pos, width) << from;
                pos += width;
            }
            let digits = decode_quints(packed);
            for i in 0..n {
                out.push(digits[i] << m | low[i]);
            }
        }
    } else {
        for _ in 0..count {
            out.push(bits.get(pos, m));
            pos += m;
        }
    }
    out
}

// ----- Unquantization ------------------------------------------------------------------------

/// An endpoint value in `range` as the 0..=255 it stands for.
fn unquantize_color(range: Range, value: u32) -> u32 {
    let m = range.bits;
    if !range.trit && !range.quint {
        // The bits repeated down to eight.
        let mut out = 0u32;
        let mut filled = 0;
        while filled < 8 {
            out = (out << m) | value;
            filled += m;
        }
        return out >> (filled - 8);
    }
    let d = value >> m;
    let low = value & ((1 << m) - 1);
    let bit = |n: u32| (low >> n) & 1;
    let a = if low & 1 == 1 { 0x1FF } else { 0 };
    let (b, c) = match (range.trit, m) {
        (true, 1) => (0, 204),
        (false, 1) => (0, 113),
        (true, 2) => (bit(1) * 0x116, 93),
        (false, 2) => (bit(1) * 0x10C, 54),
        (true, 3) => (bit(2) * 0x10A + bit(1) * 0x085, 44),
        (false, 3) => (bit(2) * 0x105 + bit(1) * 0x082, 26),
        (true, 4) => (bit(3) * 0x104 + bit(2) * 0x082 + bit(1) * 0x041, 22),
        (false, 4) => (bit(3) * 0x102 + bit(2) * 0x081 + bit(1) * 0x040, 13),
        (true, 5) => (
            bit(4) * 0x102 + bit(3) * 0x081 + bit(2) * 0x040 + bit(1) * 0x020,
            11,
        ),
        (false, 5) => (
            bit(4) * 0x101 + bit(3) * 0x080 + bit(2) * 0x040 + bit(1) * 0x020,
            6,
        ),
        (true, 6) => (
            bit(5) * 0x101 + bit(4) * 0x080 + bit(3) * 0x040 + bit(2) * 0x020 + bit(1) * 0x010,
            5,
        ),
        _ => unreachable!("endpoint ranges below 6 values are never used"),
    };
    let t = (d * c + b) ^ a;
    (a & 0x80) | (t >> 2)
}

/// A weight in `range` as the 0..=64 it stands for.
fn unquantize_weight(range: Range, value: u32) -> u32 {
    let m = range.bits;
    let unscaled = if !range.trit && !range.quint {
        let mut out = 0u32;
        let mut filled = 0;
        while filled < 6 {
            out = (out << m) | value;
            filled += m;
        }
        out >> (filled - 6)
    } else if m == 0 {
        if range.trit {
            [0, 32, 63][value as usize]
        } else {
            [0, 16, 32, 47, 63][value as usize]
        }
    } else {
        let d = value >> m;
        let low = value & ((1 << m) - 1);
        let bit = |n: u32| (low >> n) & 1;
        let a = if low & 1 == 1 { 0x7F } else { 0 };
        let (b, c) = match (range.trit, m) {
            (true, 1) => (0, 50),
            (false, 1) => (0, 28),
            (true, 2) => (bit(1) * 0x45, 23),
            (false, 2) => (bit(1) * 0x42, 13),
            (true, 3) => (bit(2) * 0x42 + bit(1) * 0x21, 11),
            _ => unreachable!("weight ranges stop at 32 values"),
        };
        let t = (d * c + b) ^ a;
        (a & 0x20) | (t >> 2)
    };
    if unscaled > 32 {
        unscaled + 1
    } else {
        unscaled
    }
}

/// Every value of a range unquantized, for the nearest-value search: `(unquantized, value)`
/// sorted by the first.
struct Lookup {
    sorted: Vec<(u32, u32)>,
}

impl Lookup {
    fn new(range: Range, weight: bool) -> Self {
        let mut sorted: Vec<(u32, u32)> = (0..range.levels())
            .map(|v| {
                let real = if weight {
                    unquantize_weight(range, v)
                } else {
                    unquantize_color(range, v)
                };
                (real, v)
            })
            .collect();
        sorted.sort_unstable();
        Self { sorted }
    }

    /// The value whose unquantized form is nearest `target` (the lower on a tie).
    fn nearest(&self, target: f32) -> (u32, u32) {
        let mut best = self.sorted[0];
        let mut best_distance = f32::MAX;
        for &(real, value) in &self.sorted {
            let distance = (real as f32 - target).abs();
            if distance < best_distance {
                best = (real, value);
                best_distance = distance;
            }
        }
        best
    }
}

fn lookups() -> &'static (Vec<Lookup>, Vec<Lookup>) {
    static TABLES: OnceLock<(Vec<Lookup>, Vec<Lookup>)> = OnceLock::new();
    TABLES.get_or_init(|| {
        let colors = RANGES
            .iter()
            .enumerate()
            .map(|(i, r)| {
                if i >= 4 {
                    Lookup::new(*r, false)
                } else {
                    Lookup { sorted: Vec::new() }
                }
            })
            .collect();
        let weights = RANGES[..12].iter().map(|r| Lookup::new(*r, true)).collect();
        (colors, weights)
    })
}

// ----- Block modes ---------------------------------------------------------------------------

/// What an 11-bit block mode says: the weight grid, whether there are two planes, and the
/// weights' range (an index into [`RANGES`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockMode {
    grid_width: u32,
    grid_height: u32,
    dual_plane: bool,
    weight_range: usize,
}

/// The block mode a two-dimensional block's 11 bits say, or `None` for a reserved pattern
/// (and for the void extent, which this decoder does not read).
fn decode_block_mode(mode: u32) -> Option<BlockMode> {
    let mut quant = (mode >> 4) & 1;
    let mut high = (mode >> 9) & 1;
    let mut dual = (mode >> 10) & 1;
    let a = (mode >> 5) & 3;
    let (x, y);
    if mode & 3 != 0 {
        quant |= (mode & 3) << 1;
        let b = (mode >> 7) & 3;
        match (mode >> 2) & 3 {
            0 => (x, y) = (b + 4, a + 2),
            1 => (x, y) = (b + 8, a + 2),
            2 => (x, y) = (a + 2, b + 8),
            _ => {
                let b = b & 1;
                if mode & 0x100 != 0 {
                    (x, y) = (b + 2, a + 2);
                } else {
                    (x, y) = (a + 2, b + 6);
                }
            }
        }
    } else {
        quant |= ((mode >> 2) & 3) << 1;
        if (mode >> 2) & 3 == 0 {
            return None;
        }
        let b = (mode >> 9) & 3;
        match (mode >> 7) & 3 {
            0 => (x, y) = (12, a + 2),
            1 => (x, y) = (a + 2, 12),
            2 => {
                (x, y) = (a + 6, b + 6);
                dual = 0;
                high = 0;
            }
            _ => match (mode >> 5) & 3 {
                0 => (x, y) = (6, 10),
                1 => (x, y) = (10, 6),
                _ => return None,
            },
        }
    }
    if quant < 2 {
        return None;
    }
    let weight_range = (quant - 2 + 6 * high) as usize;
    let count = x * y * (dual + 1);
    let bits = RANGES[weight_range].sequence_bits(count);
    (count <= 64 && (24..=96).contains(&bits)).then_some(BlockMode {
        grid_width: x,
        grid_height: y,
        dual_plane: dual != 0,
        weight_range,
    })
}

/// The block mode bits for a grid in a weight range on one plane or two, found by decoding
/// every pattern.
fn encode_block_mode(
    grid_width: u32,
    grid_height: u32,
    weight_range: usize,
    dual_plane: bool,
) -> Option<u32> {
    let wanted = BlockMode {
        grid_width,
        grid_height,
        dual_plane,
        weight_range,
    };
    (0..2048u32).find(|mode| decode_block_mode(*mode) == Some(wanted))
}

// ----- The weight grid -----------------------------------------------------------------------

/// For each texel of a block, the four grid weights it reads and their factors (summing to
/// 16), as the specification's infill does.
fn infill(block: AstcBlock, grid_width: u32, grid_height: u32) -> Vec<[(usize, u32); 4]> {
    let ds = (1024 + block.width / 2) / (block.width - 1);
    let dt = (1024 + block.height / 2) / (block.height - 1);
    let mut out = Vec::with_capacity(block.texels());
    for t in 0..block.height {
        for s in 0..block.width {
            let gs = (ds * s * (grid_width - 1) + 32) >> 6;
            let gt = (dt * t * (grid_height - 1) + 32) >> 6;
            let (js, fs) = (gs >> 4, gs & 0xF);
            let (jt, ft) = (gt >> 4, gt & 0xF);
            let w11 = (fs * ft + 8) >> 4;
            let w10 = ft - w11;
            let w01 = fs - w11;
            let w00 = 16 + w11 - fs - ft;
            let at = |x: u32, y: u32| {
                (y.min(grid_height - 1) * grid_width + x.min(grid_width - 1)) as usize
            };
            out.push([
                (at(js, jt), w00),
                (at(js + 1, jt), w01),
                (at(js, jt + 1), w10),
                (at(js + 1, jt + 1), w11),
            ]);
        }
    }
    out
}

fn texel_weight(grid: &[u32], taps: &[(usize, u32); 4]) -> u32 {
    let sum: u32 = taps.iter().map(|(i, f)| grid[*i] * f).sum();
    (sum + 8) >> 4
}

// ----- Endpoints and texels ------------------------------------------------------------------

/// Color endpoint mode 8 (RGB, direct) and 12 (RGBA, direct).
const CEM_RGB: u32 = 8;
const CEM_RGBA: u32 = 12;

/// The two endpoints `values` say in `cem`, after blue contraction.
fn endpoints(cem: u32, v: &[u32]) -> [[u32; 4]; 2] {
    let alpha = if cem == CEM_RGBA {
        [v[6], v[7]]
    } else {
        [255, 255]
    };
    if v[1] + v[3] + v[5] >= v[0] + v[2] + v[4] {
        [[v[0], v[2], v[4], alpha[0]], [v[1], v[3], v[5], alpha[1]]]
    } else {
        [
            [(v[1] + v[5]) >> 1, (v[3] + v[5]) >> 1, v[5], alpha[1]],
            [(v[0] + v[4]) >> 1, (v[2] + v[4]) >> 1, v[4], alpha[0]],
        ]
    }
}

/// One channel between two endpoints at a weight of 0..=64, as an eight-bit result: sRGB
/// textures expand the endpoints as the specification's sRGB decode does.
fn interpolate(e0: u32, e1: u32, weight: u32, srgb: bool) -> u8 {
    let expand = |e: u32| if srgb { e << 8 | 0x80 } else { e << 8 | e };
    let c = (expand(e0) * (64 - weight) + expand(e1) * weight + 32) >> 6;
    if srgb {
        (c >> 8) as u8
    } else {
        ((c * 255 + 32767) / 65535) as u8
    }
}

/// What a block's header says, once read: its mode, endpoint mode, and with two weight planes
/// the channel the second one drives.
struct Header {
    mode: BlockMode,
    cem: u32,
    ccs: Option<usize>,
    color_range: usize,
}

fn header(bits: Bits, block: AstcBlock) -> Option<Header> {
    let mode = decode_block_mode(bits.get(0, 11))?;
    let cem = bits.get(13, 4);
    if bits.get(11, 2) != 0
        || !(cem == CEM_RGB || cem == CEM_RGBA)
        || mode.grid_width > block.width
        || mode.grid_height > block.height
    {
        return None;
    }
    let planes = if mode.dual_plane { 2 } else { 1 };
    let weight_bits =
        RANGES[mode.weight_range].sequence_bits(mode.grid_width * mode.grid_height * planes);
    // With two planes, the two bits below the weights say which channel the second drives.
    let (ccs, below) = if mode.dual_plane {
        let ccs = bits.get(128 - weight_bits - 2, 2) as usize;
        (Some(ccs), 2)
    } else {
        (None, 0)
    };
    let values = if cem == CEM_RGBA { 8 } else { 6 };
    if ccs == Some(3) && cem != CEM_RGBA {
        return None;
    }
    let color_range = color_range(values, 128 - 17 - weight_bits - below)?;
    Some(Header {
        mode,
        cem,
        ccs,
        color_range,
    })
}

/// A block's weights as each texel reads them, 0..=64, for the first plane and (with two) the
/// second.
fn texel_weights(bits: Bits, header: &Header, block: AstcBlock) -> [Vec<u32>; 2] {
    let mode = header.mode;
    let range = RANGES[mode.weight_range];
    let points = (mode.grid_width * mode.grid_height) as usize;
    let planes = if mode.dual_plane { 2 } else { 1 };
    // The weights run downwards from the top bit, the planes' interleaved.
    let all: Vec<u32> = decode_sequence(Bits(bits.0.reverse_bits()), 0, points * planes, range)
        .into_iter()
        .map(|v| unquantize_weight(range, v))
        .collect();
    let taps = infill(block, mode.grid_width, mode.grid_height);
    let plane = |p: usize| -> Vec<u32> {
        let grid: Vec<u32> = (0..points).map(|i| all[i * planes + p]).collect();
        taps.iter().map(|t| texel_weight(&grid, t)).collect()
    };
    let first = plane(0);
    let second = if mode.dual_plane {
        plane(1)
    } else {
        Vec::new()
    };
    [first, second]
}

/// The texels of one block, row by row: what a GPU reads from it.
///
/// It reads the single-partition blocks with direct RGB or RGBA endpoints, on one weight plane
/// or two, that this encoder writes; anything else decodes as magenta, the colour of a missing
/// texture.
pub fn decode_block(data: &[u8; BLOCK_BYTES], block: AstcBlock, srgb: bool) -> Vec<[u8; 4]> {
    let bits = Bits(u128::from_le_bytes(*data));
    let Some(header) = header(bits, block) else {
        return vec![[255, 0, 255, 255]; block.texels()];
    };
    let values = if header.cem == CEM_RGBA { 8 } else { 6 };
    let range = RANGES[header.color_range];
    let v: Vec<u32> = decode_sequence(bits, 17, values, range)
        .into_iter()
        .map(|v| unquantize_color(range, v))
        .collect();
    let [e0, e1] = endpoints(header.cem, &v);
    let [first, second] = texel_weights(bits, &header, block);
    (0..block.texels())
        .map(|i| {
            std::array::from_fn(|c| {
                let w = match header.ccs {
                    Some(ccs) if ccs == c => second[i],
                    _ => first[i],
                };
                interpolate(e0[c], e1[c], w, srgb && c < 3)
            })
        })
        .collect()
}

/// Whether a block gives one channel weights of its own (two weight planes): for tests and
/// tools that report what the encoder chose.
pub fn is_dual_plane(data: &[u8; BLOCK_BYTES]) -> bool {
    decode_block_mode(Bits(u128::from_le_bytes(*data)).get(0, 11)).is_some_and(|m| m.dual_plane)
}

/// The finest range `values` endpoint values fit in `bits`, at least 6 values.
fn color_range(values: u32, bits: u32) -> Option<usize> {
    (4..RANGES.len())
        .rev()
        .find(|i| RANGES[*i].sequence_bits(values) <= bits)
}

// ----- The encoder ---------------------------------------------------------------------------

/// A weight grid, weight range and plane count a block may be written with.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    grid_width: u32,
    grid_height: u32,
    weight_range: usize,
    dual_plane: bool,
    mode: u32,
}

/// The grids and ranges each block size tries. One plane holds colours along a line; two
/// planes give one channel weights of its own, which is what a normal map's independent X and
/// Y, or an alpha unrelated to colour, need.
fn candidates(block: AstcBlock) -> &'static [Candidate] {
    static FOUR: OnceLock<Vec<Candidate>> = OnceLock::new();
    static EIGHT: OnceLock<Vec<Candidate>> = OnceLock::new();
    // (grid width, grid height, weight range index, two planes)
    let (cell, grids): (_, &[(u32, u32, usize, bool)]) = match (block.width, block.height) {
        // One plane: a 4×4 grid in 8 to 24 values (indices 5 to 10), the finer the weights the
        // coarser the endpoints left room for. Two planes: 3 to 6 values (1 to 4).
        (4, 4) => (
            &FOUR,
            &[
                (4, 4, 10, false),
                (4, 4, 9, false),
                (4, 4, 8, false),
                (4, 4, 7, false),
                (4, 4, 5, false),
                (4, 4, 4, true),
                (4, 4, 3, true),
                (4, 4, 2, true),
                (4, 4, 1, true),
            ],
        ),
        // One plane: 6×6 in 3 or 4 values, 5×5 in 4 or 5, 4×4 in 8 to 16. Two: 4×4 in 3 or 4.
        _ => (
            &EIGHT,
            &[
                (6, 6, 2, false),
                (6, 6, 1, false),
                (5, 5, 3, false),
                (5, 5, 2, false),
                (4, 4, 8, false),
                (4, 4, 7, false),
                (4, 4, 5, false),
                (4, 4, 2, true),
                (4, 4, 1, true),
            ],
        ),
    };
    cell.get_or_init(|| {
        grids
            .iter()
            .filter_map(|&(w, h, r, dual)| {
                encode_block_mode(w, h, r, dual).map(|mode| Candidate {
                    grid_width: w,
                    grid_height: h,
                    weight_range: r,
                    dual_plane: dual,
                    mode,
                })
            })
            .collect()
    })
}

/// The principal axis of `points` about `mean` over the channels `used` marks, by power
/// iteration (no transcendental functions, so the same on every machine).
fn principal_axis(points: &[[f32; 4]], mean: [f32; 4], used: [bool; 4]) -> [f32; 4] {
    let mut cov = [[0f32; 4]; 4];
    for p in points {
        for i in 0..4 {
            for j in 0..4 {
                if used[i] && used[j] {
                    cov[i][j] += (p[i] - mean[i]) * (p[j] - mean[j]);
                }
            }
        }
    }
    let mut axis = used.map(|u| if u { 1.0f32 } else { 0.0 });
    for _ in 0..8 {
        let mut next = [0f32; 4];
        for i in 0..4 {
            for j in 0..4 {
                next[i] += cov[i][j] * axis[j];
            }
        }
        let length = next.iter().map(|v| v * v).sum::<f32>().sqrt();
        if length < 1e-6 {
            break;
        }
        axis = next.map(|v| v / length);
    }
    axis
}

fn squared_error(a: &[[u8; 4]], b: &[[f32; 4]], channels: usize) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| {
            (0..channels)
                .map(|c| {
                    let d = f32::from(a[c]) - b[c];
                    d * d
                })
                .sum::<f32>()
        })
        .sum()
}

/// Writes one block of a candidate's kind from endpoints in 0..=255 and grid weights in 0..=64
/// (the second plane's empty with one plane), quantizing both.
fn pack(
    candidate: &Candidate,
    cem: u32,
    ccs: Option<usize>,
    ends: [[f32; 4]; 2],
    grids: [&[f32]; 2],
) -> Option<[u8; BLOCK_BYTES]> {
    let (colors, weights) = lookups();
    let weight_range = RANGES[candidate.weight_range];
    let points = (candidate.grid_width * candidate.grid_height) as usize;
    let planes = if candidate.dual_plane { 2 } else { 1 };
    let weight_bits = weight_range.sequence_bits((points * planes) as u32);
    let below = if candidate.dual_plane { 2 } else { 0 };
    let values = if cem == CEM_RGBA { 8 } else { 6 };
    let color_index = color_range(values, 128 - 17 - weight_bits - below)?;
    let color_lookup = &colors[color_index];
    let channels = if cem == CEM_RGBA { 4 } else { 3 };
    let mut quantized = [[(0u32, 0u32); 4]; 2];
    for (e, end) in ends.iter().enumerate() {
        for c in 0..channels {
            quantized[e][c] = color_lookup.nearest(end[c].clamp(0.0, 255.0));
        }
    }
    let sum = |e: usize| quantized[e][0].0 + quantized[e][1].0 + quantized[e][2].0;
    // Endpoint 1 must not be darker in sum than endpoint 0, or the decoder contracts blue:
    // swap them, and turn every weight over.
    let swapped = sum(1) < sum(0);
    if swapped {
        quantized.swap(0, 1);
    }
    let weight_lookup = &weights[candidate.weight_range];
    let mut weight_values = Vec::with_capacity(points * planes);
    for i in 0..points {
        for grid in grids.iter().take(planes) {
            let w = if swapped { 64.0 - grid[i] } else { grid[i] };
            weight_values.push(weight_lookup.nearest(w.clamp(0.0, 64.0)).1);
        }
    }
    let mut color_values = Vec::with_capacity(values as usize);
    for (low, high) in quantized[0].iter().zip(&quantized[1]).take(channels) {
        color_values.push(low.1);
        color_values.push(high.1);
    }
    let mut bits = Bits::default();
    bits.put(0, 11, candidate.mode);
    bits.put(11, 2, 0);
    bits.put(13, 4, cem);
    encode_sequence(&mut bits, 17, &color_values, RANGES[color_index]);
    if let Some(ccs) = ccs {
        bits.put(128 - weight_bits - 2, 2, ccs as u32);
    }
    let mut weights_bits = Bits::default();
    encode_sequence(&mut weights_bits, 0, &weight_values, weight_range);
    let mask = !0u128 << (128 - weight_bits);
    bits.0 = (bits.0 & !mask) | (weights_bits.0.reverse_bits() & mask);
    Some(bits.0.to_le_bytes())
}

/// Grid weights for texels' ideal weights: spread back over the grid by the factors the
/// decoder interpolates with, then corrected twice by what it would read.
fn fit_grid(taps: &[[(usize, u32); 4]], ideal: &[f32], points: usize) -> Vec<f32> {
    let mut grid = vec![0f32; points];
    let mut total = vec![0f32; points];
    for (taps, w) in taps.iter().zip(ideal) {
        for &(i, f) in taps {
            grid[i] += w * f as f32;
            total[i] += f as f32;
        }
    }
    for (g, t) in grid.iter_mut().zip(&total) {
        if *t > 0.0 {
            *g /= t;
        }
    }
    for _ in 0..2 {
        let mut correction = vec![0f32; points];
        for (taps, w) in taps.iter().zip(ideal) {
            let read: f32 = taps.iter().map(|&(i, f)| grid[i] * f as f32).sum::<f32>() / 16.0;
            for &(i, f) in taps {
                correction[i] += (w - read) * f as f32;
            }
        }
        for i in 0..points {
            if total[i] > 0.0 {
                grid[i] = (grid[i] + correction[i] / total[i]).clamp(0.0, 64.0);
            }
        }
    }
    grid
}

/// Endpoints along a line through the channels `used` marks, and each texel's place on it
/// (0..=64). A channel not used is left at 0 in both.
fn line_fit(points: &[[f32; 4]], used: [bool; 4]) -> ([[f32; 4]; 2], Vec<f32>) {
    let n = points.len() as f32;
    let mut mean = [0f32; 4];
    for p in points {
        for c in 0..4 {
            if used[c] {
                mean[c] += p[c] / n;
            }
        }
    }
    let axis = principal_axis(points, mean, used);
    let along: Vec<f32> = points
        .iter()
        .map(|p| {
            (0..4)
                .filter(|c| used[*c])
                .map(|c| (p[c] - mean[c]) * axis[c])
                .sum()
        })
        .collect();
    let low = along.iter().copied().fold(f32::MAX, f32::min);
    let high = along.iter().copied().fold(f32::MIN, f32::max);
    let end = |t: f32| -> [f32; 4] {
        std::array::from_fn(|c| if used[c] { mean[c] + axis[c] * t } else { 0.0 })
    };
    let span = high - low;
    let ideal = along
        .iter()
        .map(|t| {
            if span > 1e-6 {
                (t - low) / span * 64.0
            } else {
                0.0
            }
        })
        .collect();
    ([end(low), end(high)], ideal)
}

/// One way of writing a block, tried: the block and its error.
fn attempt(
    candidate: &Candidate,
    ccs: Option<usize>,
    points: &[[f32; 4]],
    cem: u32,
    block: AstcBlock,
    srgb: bool,
) -> Option<([u8; BLOCK_BYTES], f32)> {
    let channels = if cem == CEM_RGBA { 4 } else { 3 };
    let taps = infill(block, candidate.grid_width, candidate.grid_height);
    let count = (candidate.grid_width * candidate.grid_height) as usize;
    // The first plane's channels on a line; with two planes, the second's one channel alone.
    let first_used: [bool; 4] = std::array::from_fn(|c| c < channels && Some(c) != ccs);
    let (mut ends, first_ideal) = line_fit(points, first_used);
    let mut second = Vec::new();
    if let Some(ccs) = ccs {
        let (low, high) = points.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| {
            (lo.min(p[ccs]), hi.max(p[ccs]))
        });
        ends[0][ccs] = low;
        ends[1][ccs] = high;
        let ideal: Vec<f32> = points
            .iter()
            .map(|p| {
                if high - low > 1e-6 {
                    (p[ccs] - low) / (high - low) * 64.0
                } else {
                    0.0
                }
            })
            .collect();
        second = fit_grid(&taps, &ideal, count);
    }
    for end in &mut ends {
        if channels == 3 {
            end[3] = 255.0;
        }
    }
    let first = fit_grid(&taps, &first_ideal, count);
    let initial = pack(candidate, cem, ccs, ends, [&first, &second])?;
    let mut tries = vec![initial];

    // The endpoints fitted again, channel by channel, by least squares to the weights the
    // block will read: in read order, so the grid goes back as read.
    let bits = Bits(u128::from_le_bytes(initial));
    if let Some(header) = header(bits, block) {
        let read = texel_weights(bits, &header, block);
        let mut refit = [[255f32; 4]; 2];
        let mut solved = true;
        for c in 0..channels {
            let weights = match header.ccs {
                Some(ccs) if ccs == c => &read[1],
                _ => &read[0],
            };
            let (mut aa, mut ab, mut bb, mut ax, mut bx) = (0f32, 0f32, 0f32, 0f32, 0f32);
            for (w, p) in weights.iter().zip(points) {
                let u = *w as f32 / 64.0;
                let (a, b) = (1.0 - u, u);
                aa += a * a;
                ab += a * b;
                bb += b * b;
                ax += a * p[c];
                bx += b * p[c];
            }
            let det = aa * bb - ab * ab;
            if det.abs() < 1e-3 {
                solved = false;
                break;
            }
            refit[0][c] = (bb * ax - ab * bx) / det;
            refit[1][c] = (aa * bx - ab * ax) / det;
        }
        if solved {
            let range = RANGES[header.mode.weight_range];
            let planes = if header.mode.dual_plane { 2 } else { 1 };
            let all: Vec<f32> =
                decode_sequence(Bits(bits.0.reverse_bits()), 0, count * planes, range)
                    .into_iter()
                    .map(|v| unquantize_weight(range, v) as f32)
                    .collect();
            let grid = |p: usize| -> Vec<f32> { (0..count).map(|i| all[i * planes + p]).collect() };
            let (first, second) = (grid(0), if planes == 2 { grid(1) } else { Vec::new() });
            if let Some(again) = pack(candidate, cem, header.ccs, refit, [&first, &second]) {
                tries.push(again);
            }
        }
    }
    tries
        .into_iter()
        .map(|b| {
            let error = squared_error(&decode_block(&b, block, srgb), points, channels);
            (b, error)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Encodes one block of texels (row by row, RGBA in 0..=255; texels outside the level repeat
/// its edge).
pub fn encode_block(texels: &[[u8; 4]], block: AstcBlock, srgb: bool) -> [u8; BLOCK_BYTES] {
    let points: Vec<[f32; 4]> = texels.iter().map(|t| t.map(f32::from)).collect();
    let alpha = texels.iter().any(|t| t[3] != 255);
    let (cem, channels) = if alpha { (CEM_RGBA, 4) } else { (CEM_RGB, 3) };
    let mut best: Option<([u8; BLOCK_BYTES], f32)> = None;
    for candidate in candidates(block) {
        let planes: Vec<Option<usize>> = if candidate.dual_plane {
            (0..channels).map(Some).collect()
        } else {
            vec![None]
        };
        for ccs in planes {
            if let Some(found) = attempt(candidate, ccs, &points, cem, block, srgb)
                && best.is_none_or(|(_, e)| found.1 < e)
            {
                best = Some(found);
            }
        }
    }
    best.expect("every block size has a candidate").0
}

/// Encodes a `width` × `height` level of RGBA texels, row by row, into blocks row by row.
pub fn encode_level(rgba: &[u8], width: u32, height: u32, block: AstcBlock, srgb: bool) -> Vec<u8> {
    let (across, down) = block.blocks(width, height);
    let mut out = Vec::with_capacity(block.level_bytes(width, height));
    let mut texels = Vec::with_capacity(block.texels());
    for by in 0..down {
        for bx in 0..across {
            texels.clear();
            for y in 0..block.height {
                for x in 0..block.width {
                    let sx = (bx * block.width + x).min(width - 1);
                    let sy = (by * block.height + y).min(height - 1);
                    let at = ((sy * width + sx) * 4) as usize;
                    texels.push([rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]);
                }
            }
            out.extend_from_slice(&encode_block(&texels, block, srgb));
        }
    }
    out
}

/// Decodes a level written by [`encode_level`] back to RGBA texels, row by row.
pub fn decode_level(data: &[u8], width: u32, height: u32, block: AstcBlock, srgb: bool) -> Vec<u8> {
    let (across, _) = block.blocks(width, height);
    let mut out = vec![0u8; (width * height * 4) as usize];
    for (index, chunk) in data.as_chunks::<BLOCK_BYTES>().0.iter().enumerate() {
        let (bx, by) = (index as u32 % across, index as u32 / across);
        let texels = decode_block(chunk, block, srgb);
        for y in 0..block.height {
            for x in 0..block.width {
                let (px, py) = (bx * block.width + x, by * block.height + y);
                if px < width && py < height {
                    let at = ((py * width + px) * 4) as usize;
                    out[at..at + 4].copy_from_slice(&texels[(y * block.width + x) as usize]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trit_and_quint_packing_round_trips() {
        let (trits, quints) = packings();
        for (index, t) in trits.iter().enumerate() {
            let [a, b, c, d, e] = decode_trits(u32::from(*t));
            assert_eq!((a + 3 * b + 9 * c + 27 * d + 81 * e) as usize, index);
        }
        for (index, q) in quints.iter().enumerate() {
            let [a, b, c] = decode_quints(u32::from(*q));
            assert_eq!((a + 5 * b + 25 * c) as usize, index);
        }
    }

    #[test]
    fn sequences_round_trip_in_every_range() {
        for (index, range) in RANGES.iter().enumerate() {
            for count in [1usize, 2, 3, 5, 6, 8, 16] {
                if 9 + range.sequence_bits(count as u32) > 128 {
                    continue;
                }
                let values: Vec<u32> = (0..count as u32)
                    .map(|i| (i * 7 + index as u32) % range.levels())
                    .collect();
                let mut bits = Bits::default();
                encode_sequence(&mut bits, 9, &values, *range);
                assert_eq!(
                    decode_sequence(bits, 9, count, *range),
                    values,
                    "range {index}, {count} values"
                );
                let used = range.sequence_bits(count as u32);
                if 9 + used < 128 {
                    assert_eq!(bits.0 >> (9 + used), 0, "range {index} stays in its bits");
                }
            }
        }
    }

    #[test]
    fn unquantized_values_span_their_whole_scale_in_order_of_size() {
        for (index, range) in RANGES.iter().enumerate().skip(4) {
            let lookup = Lookup::new(*range, false);
            assert_eq!(lookup.sorted.first().unwrap().0, 0, "color range {index}");
            assert_eq!(lookup.sorted.last().unwrap().0, 255, "color range {index}");
            let distinct: std::collections::BTreeSet<u32> =
                lookup.sorted.iter().map(|(r, _)| *r).collect();
            assert_eq!(distinct.len() as u32, range.levels(), "color range {index}");
        }
        for (index, range) in RANGES[..12].iter().enumerate() {
            let lookup = Lookup::new(*range, true);
            assert_eq!(lookup.sorted.first().unwrap().0, 0, "weight range {index}");
            assert_eq!(lookup.sorted.last().unwrap().0, 64, "weight range {index}");
        }
    }

    #[test]
    fn the_block_modes_used_exist_and_decode_to_what_they_were_chosen_for() {
        for block in [AstcBlock::B4X4, AstcBlock::B8X8] {
            let found = candidates(block);
            assert!(!found.is_empty());
            for c in found {
                let mode = decode_block_mode(c.mode).unwrap();
                assert_eq!(
                    (
                        mode.grid_width,
                        mode.grid_height,
                        mode.weight_range,
                        mode.dual_plane
                    ),
                    (c.grid_width, c.grid_height, c.weight_range, c.dual_plane)
                );
            }
        }
        assert_eq!(candidates(AstcBlock::B4X4).len(), 9);
        assert_eq!(candidates(AstcBlock::B8X8).len(), 9);
    }

    #[test]
    fn infill_factors_sum_to_sixteen_and_an_exact_grid_reads_itself() {
        for (block, w, h) in [
            (AstcBlock::B4X4, 4, 4),
            (AstcBlock::B8X8, 6, 6),
            (AstcBlock::B8X8, 5, 5),
            (AstcBlock::B8X8, 4, 4),
        ] {
            for taps in infill(block, w, h) {
                assert_eq!(taps.iter().map(|(_, f)| f).sum::<u32>(), 16);
            }
        }
        let grid: Vec<u32> = (0..16).map(|i| i * 4).collect();
        let read: Vec<u32> = infill(AstcBlock::B4X4, 4, 4)
            .iter()
            .map(|t| texel_weight(&grid, t))
            .collect();
        assert_eq!(read, grid);
    }

    /// Colours along one line, from dark red to light teal, across the block and down it:
    /// what one partition holds.
    fn gradient(block: AstcBlock, alpha: bool) -> Vec<[u8; 4]> {
        let (from, to) = ([90.0f32, 20.0, 30.0, 255.0], [140.0f32, 230.0, 210.0, 40.0]);
        (0..block.texels() as u32)
            .map(|i| {
                let (x, y) = (i % block.width, i / block.width);
                let t = (x + y) as f32 / (block.width + block.height - 2) as f32;
                std::array::from_fn(|c| {
                    if c == 3 && !alpha {
                        255
                    } else {
                        (from[c] + (to[c] - from[c]) * t).round() as u8
                    }
                })
            })
            .collect()
    }

    #[test]
    fn a_flat_block_decodes_to_its_colour() {
        for block in [AstcBlock::B4X4, AstcBlock::B8X8] {
            for colour in [[0, 0, 0, 255], [255, 255, 255, 255], [200, 30, 90, 128]] {
                let texels = vec![colour; block.texels()];
                let decoded = decode_block(&encode_block(&texels, block, false), block, false);
                for texel in decoded {
                    for c in 0..4 {
                        assert!(
                            texel[c].abs_diff(colour[c]) <= 1,
                            "{block:?} {colour:?} read {texel:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_gradient_comes_back_close() {
        for block in [AstcBlock::B4X4, AstcBlock::B8X8] {
            for alpha in [false, true] {
                let texels = gradient(block, alpha);
                let decoded = decode_block(&encode_block(&texels, block, false), block, false);
                let worst = texels
                    .iter()
                    .zip(&decoded)
                    .flat_map(|(a, b)| (0..4).map(move |c| a[c].abs_diff(b[c])))
                    .max()
                    .unwrap();
                // Within a few steps of the weights' and endpoints' precision.
                let allowed = if block == AstcBlock::B4X4 { 8 } else { 12 };
                assert!(worst <= allowed, "{block:?} alpha {alpha}: worst {worst}");
            }
        }
    }

    #[test]
    fn a_level_that_is_not_whole_blocks_round_trips_its_size() {
        let (w, h) = (6, 3);
        let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i * 13 % 256) as u8).collect();
        let data = encode_level(&rgba, w, h, AstcBlock::B4X4, false);
        assert_eq!(data.len(), AstcBlock::B4X4.level_bytes(w, h));
        assert_eq!(data.len(), 2 * BLOCK_BYTES);
        assert_eq!(
            decode_level(&data, w, h, AstcBlock::B4X4, false).len(),
            rgba.len()
        );
    }

    #[test]
    fn encoding_is_deterministic() {
        let rgba: Vec<u8> = (0..32 * 32 * 4)
            .map(|i| ((i * 37) ^ (i >> 3)) as u8)
            .collect();
        let a = encode_level(&rgba, 32, 32, AstcBlock::B8X8, true);
        let b = encode_level(&rgba, 32, 32, AstcBlock::B8X8, true);
        assert_eq!(a, b);
    }
}
