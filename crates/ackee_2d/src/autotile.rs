//! Autotiling: the tile a cell shows, from which of its neighbours are the same terrain.
//!
//! Two rule sets, both standard:
//!
//! - **Blob** (47 tiles): the eight neighbours, where a corner counts only when both edges
//!   beside it do. Of the 256 masks, 47 remain; the tiles are numbered in increasing order of
//!   the reduced mask ([`BLOB_MASKS`]), so a sheet laid out in that order needs no table.
//! - **Wang** (16 tiles): the four edge neighbours; the tile is the mask.
//!
//! The neighbour bits are clockwise from north: N 1, NE 2, E 4, SE 8, S 16, SW 32, W 64,
//! NW 128.

/// The neighbour bits, clockwise from north.
pub const N: u8 = 1;
pub const NE: u8 = 2;
pub const E: u8 = 4;
pub const SE: u8 = 8;
pub const S: u8 = 16;
pub const SW: u8 = 32;
pub const W: u8 = 64;
pub const NW: u8 = 128;

/// The offsets of the neighbours, in bit order (y grows down, as rows do).
pub const NEIGHBOURS: [(i32, i32, u8); 8] = [
    (0, -1, N),
    (1, -1, NE),
    (1, 0, E),
    (1, 1, SE),
    (0, 1, S),
    (-1, 1, SW),
    (-1, 0, W),
    (-1, -1, NW),
];

/// A mask with each corner dropped unless both edges beside it are set: the blob set's
/// reduction.
pub const fn reduce(mask: u8) -> u8 {
    let mut out = mask & (N | E | S | W);
    if mask & NE != 0 && mask & N != 0 && mask & E != 0 {
        out |= NE;
    }
    if mask & SE != 0 && mask & S != 0 && mask & E != 0 {
        out |= SE;
    }
    if mask & SW != 0 && mask & S != 0 && mask & W != 0 {
        out |= SW;
    }
    if mask & NW != 0 && mask & N != 0 && mask & W != 0 {
        out |= NW;
    }
    out
}

const fn blob_masks() -> [u8; 47] {
    let mut out = [0u8; 47];
    let mut count = 0;
    let mut mask = 0u32;
    while mask < 256 {
        if reduce(mask as u8) == mask as u8 {
            out[count] = mask as u8;
            count += 1;
        }
        mask += 1;
    }
    out
}

/// The 47 reduced masks in increasing order: tile `i` of a blob set is drawn for mask
/// `BLOB_MASKS[i]`.
pub const BLOB_MASKS: [u8; 47] = blob_masks();

const fn blob_table() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut mask = 0usize;
    while mask < 256 {
        let reduced = reduce(mask as u8);
        let mut i = 0;
        while BLOB_MASKS[i] != reduced {
            i += 1;
        }
        table[mask] = i as u8;
        mask += 1;
    }
    table
}

const BLOB_TABLE: [u8; 256] = blob_table();

/// The blob tile (0–46) for a neighbour mask.
pub fn blob(mask: u8) -> u8 {
    BLOB_TABLE[mask as usize]
}

/// The Wang tile (0–15) for a neighbour mask: its edges, N 1, E 2, S 4, W 8.
pub fn wang(mask: u8) -> u8 {
    u8::from(mask & N != 0)
        | u8::from(mask & E != 0) << 1
        | u8::from(mask & S != 0) << 2
        | u8::from(mask & W != 0) << 3
}

/// The neighbour mask of cell `(x, y)`, where `same(x, y)` says whether a cell is the same
/// terrain. Cells off the map are asked too: `same` decides what the edge of the map is.
pub fn mask(x: i32, y: i32, same: impl Fn(i32, i32) -> bool) -> u8 {
    NEIGHBOURS
        .iter()
        .filter(|(dx, dy, _)| same(x + dx, y + dy))
        .fold(0, |mask, (_, _, bit)| mask | bit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_blob_set_has_47_tiles() {
        let mut seen: Vec<u8> = (0..=255u8).map(reduce).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 47);
        assert_eq!(seen, BLOB_MASKS.to_vec());
    }

    #[test]
    fn the_blob_tiles_are_the_published_ones() {
        // The reference numbering: masks in increasing order.
        assert_eq!(blob(0), 0, "alone");
        assert_eq!(blob(255), 46, "surrounded");
        assert_eq!(
            blob(N | NE),
            blob(N),
            "a corner without both edges is dropped"
        );
        assert_eq!(BLOB_MASKS[blob(N | E | NE) as usize], N | E | NE);
        assert_eq!(
            &BLOB_MASKS[..12],
            &[0, 1, 4, 5, 7, 16, 17, 20, 21, 23, 28, 29]
        );
    }

    #[test]
    fn wang_tiles_are_their_edges() {
        assert_eq!(wang(0), 0);
        assert_eq!(wang(N | E | S | W), 15);
        assert_eq!(wang(N | NE | E), 3, "corners don't count");
    }
}
