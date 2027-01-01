//! What a game changed on a tile, written small (ADR 0162).
//!
//! A patch has only the samples that differ from the tile's file, as the values they have now:
//! put on a file that has since been edited, it still sets what the game set and leaves the
//! rest. Each plane (heights, the eight splat layers, holes, density) is the runs of samples
//! left alone and changed, then each changed value less the changed one before it, so levelled
//! ground and a painted layer come to a few bytes. Trees are which of the file's are left, or
//! the whole list where any was planted.
//!
//! ```text
//! u8 version (1); heights, 8 splat layers, holes, density, each:
//!     varint count of runs, varint runs (left alone, changed, left alone, …), packed values
//! trees: u8 0 as the file's | 1 varint count in the file, packed bits kept | 2 varint count, trees
//! packed: varint length, then tokens: varint n * 4 + (0 zeros | 1 one byte n times | 2 n bytes)
//! ```

use super::{MAX_TREES, TileData, TreeInstance};

const VERSION: u8 = 1;

fn put(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Bytes being read; every read fails past the end.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let (head, tail) = self
            .0
            .split_at_checked(n)
            .ok_or("the terrain patch is truncated")?;
        self.0 = tail;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn number(&mut self) -> Result<usize, String> {
        let mut value = 0u64;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Ok(value as usize);
            }
        }
        Err("the terrain patch has a number that is too long".into())
    }
}

/// Runs of zeros, of one byte, and of anything else.
fn pack(bytes: &[u8], out: &mut Vec<u8>) {
    put(out, bytes.len());
    let same = |at: usize| bytes[at..].iter().take_while(|&&b| b == bytes[at]).count();
    let mut at = 0;
    while at < bytes.len() {
        let run = same(at);
        if run >= 4 {
            put(out, run * 4 + usize::from(bytes[at] != 0));
            if bytes[at] != 0 {
                out.push(bytes[at]);
            }
            at += run;
            continue;
        }
        let start = at;
        while at < bytes.len() {
            let run = same(at);
            if run >= 4 {
                break;
            }
            at += run;
        }
        put(out, (at - start) * 4 + 2);
        out.extend_from_slice(&bytes[start..at]);
    }
}

/// Reads what [`pack`] wrote, which must be `expected` bytes long.
fn unpack(from: &mut Reader<'_>, expected: usize) -> Result<Vec<u8>, String> {
    if from.number()? != expected {
        return Err("the terrain patch's values do not match its runs".into());
    }
    let mut out = Vec::with_capacity(expected);
    while out.len() < expected {
        let token = from.number()?;
        let count = token / 4;
        if count == 0 || count > expected - out.len() {
            return Err("the terrain patch has a run of the wrong length".into());
        }
        match token % 4 {
            0 => out.resize(out.len() + count, 0),
            1 => {
                let byte = from.byte()?;
                out.resize(out.len() + count, byte);
            }
            2 => out.extend_from_slice(from.take(count)?),
            _ => return Err("the terrain patch has a run of an unknown kind".into()),
        }
    }
    Ok(out)
}

/// Writes the samples of a plane of `len` that differ. Values are 16 bits; `wide` planes keep
/// both bytes.
fn put_plane(
    out: &mut Vec<u8>,
    len: usize,
    wide: bool,
    old: impl Fn(usize) -> u16,
    new: impl Fn(usize) -> u16,
) {
    let mut runs = Vec::new();
    let mut steps = Vec::new();
    let (mut changed, mut run, mut last) = (false, 0, 0u16);
    for at in 0..len {
        let value = new(at);
        let differs = value != old(at);
        if differs != changed {
            runs.push(run);
            (changed, run) = (differs, 0);
        }
        run += 1;
        if differs {
            steps.push(value.wrapping_sub(last));
            last = value;
        }
    }
    if changed {
        runs.push(run);
    }
    put(out, runs.len());
    for run in runs {
        put(out, run);
    }
    // Small steps either way keep a zero high byte.
    let zigzag = |step: u16| (step << 1) ^ (((step as i16) >> 15) as u16);
    if wide {
        let folded: Vec<u16> = steps.into_iter().map(zigzag).collect();
        let bytes: Vec<u8> = (folded.iter().map(|v| *v as u8))
            .chain(folded.iter().map(|v| (v >> 8) as u8))
            .collect();
        pack(&bytes, out);
    } else {
        let bytes: Vec<u8> = steps.into_iter().map(|step| step as u8).collect();
        pack(&bytes, out);
    }
}

/// Reads what [`put_plane`] wrote, handing over each changed sample.
fn take_plane(
    from: &mut Reader<'_>,
    len: usize,
    wide: bool,
    mut set: impl FnMut(usize, u16),
) -> Result<(), String> {
    let count = from.number()?;
    if count > len + 1 {
        return Err("the terrain patch has too many runs".into());
    }
    let (mut spans, mut at, mut total) = (Vec::new(), 0usize, 0usize);
    for index in 0..count {
        let run = from.number()?;
        if run > len - at {
            return Err("the terrain patch runs past its tile".into());
        }
        if index % 2 == 1 {
            spans.push(at..at + run);
            total += run;
        }
        at += run;
    }
    let bytes = unpack(from, if wide { total * 2 } else { total })?;
    let mut last = 0u16;
    for (index, sample) in spans.into_iter().flatten().enumerate() {
        last = if wide {
            let folded = u16::from_le_bytes([bytes[index], bytes[total + index]]);
            last.wrapping_add((folded >> 1) ^ (folded & 1).wrapping_neg())
        } else {
            u16::from((last as u8).wrapping_add(bytes[index]))
        };
        set(sample, last);
    }
    Ok(())
}

/// Which of `old` are left in `new`, where `new` is `old` with some taken out.
fn kept(old: &[TreeInstance], new: &[TreeInstance]) -> Option<Vec<u8>> {
    let mut bits = vec![0u8; old.len().div_ceil(8)];
    let mut left = new.iter().peekable();
    for (index, tree) in old.iter().enumerate() {
        if left.next_if_eq(&tree).is_some() {
            bits[index / 8] |= 1 << (index % 8);
        }
    }
    left.peek().is_none().then_some(bits)
}

impl TileData {
    /// What differs between this tile and `file`, the one it started as; `None` where nothing
    /// does.
    pub fn patch_from(&self, file: &Self) -> Option<Vec<u8>> {
        if self == file {
            return None;
        }
        let mut out = vec![VERSION];
        put_plane(
            &mut out,
            self.heights.len(),
            true,
            |i| file.heights[i],
            |i| self.heights[i],
        );
        for layer in 0..super::MAX_LAYERS {
            let (map, channel) = (layer / 4, layer % 4);
            put_plane(
                &mut out,
                self.heights.len(),
                false,
                |i| file.splat[map][i * 4 + channel].into(),
                |i| self.splat[map][i * 4 + channel].into(),
            );
        }
        for (old, new) in [(&file.holes, &self.holes), (&file.density, &self.density)] {
            put_plane(
                &mut out,
                new.len(),
                false,
                |i| old[i].into(),
                |i| new[i].into(),
            );
        }
        if self.trees == file.trees {
            out.push(0);
        } else if let Some(bits) = kept(&file.trees, &self.trees) {
            out.push(1);
            put(&mut out, file.trees.len());
            pack(&bits, &mut out);
        } else {
            out.push(2);
            put(&mut out, self.trees.len());
            for tree in &self.trees {
                for value in [tree.column, tree.row, tree.yaw, tree.scale] {
                    out.extend_from_slice(&value.to_le_bytes());
                }
                out.push(tree.layer);
            }
        }
        Some(out)
    }

    /// This tile, as its file has it, with a patch put on. Trees taken out of a file that has
    /// since been given others stay as the file has them.
    pub fn with_patch(mut self, patch: &[u8]) -> Result<Self, String> {
        let mut from = Reader(patch);
        let version = from.byte()?;
        if version != VERSION {
            return Err(format!("terrain patch version {version} is not supported"));
        }
        take_plane(&mut from, self.heights.len(), true, |i, v| {
            self.heights[i] = v;
        })?;
        for layer in 0..super::MAX_LAYERS {
            let (map, channel) = (layer / 4, layer % 4);
            take_plane(&mut from, self.heights.len(), false, |i, v| {
                self.splat[map][i * 4 + channel] = v as u8;
            })?;
        }
        take_plane(&mut from, self.holes.len(), false, |i, v| {
            self.holes[i] = v as u8;
        })?;
        take_plane(&mut from, self.density.len(), false, |i, v| {
            self.density[i] = v as u8;
        })?;
        match from.byte()? {
            0 => {}
            1 => {
                let count = from.number()?;
                if count > MAX_TREES {
                    return Err("the terrain patch has too many trees".into());
                }
                let bits = unpack(&mut from, count.div_ceil(8))?;
                if count == self.trees.len() {
                    let mut index = 0;
                    self.trees.retain(|_| {
                        let stays = bits[index / 8] & (1 << (index % 8)) != 0;
                        index += 1;
                        stays
                    });
                }
            }
            2 => {
                let count = from.number()?;
                if count > MAX_TREES {
                    return Err("the terrain patch has too many trees".into());
                }
                let mut trees = Vec::with_capacity(count);
                for _ in 0..count {
                    let record = from.take(17)?;
                    let float = |i: usize| {
                        f32::from_le_bytes([record[i], record[i + 1], record[i + 2], record[i + 3]])
                    };
                    let tree = TreeInstance {
                        column: float(0),
                        row: float(4),
                        yaw: float(8),
                        scale: float(12),
                        layer: record[16],
                    };
                    let sound = [tree.column, tree.row, tree.yaw, tree.scale]
                        .iter()
                        .all(|v| v.is_finite());
                    if !sound || tree.scale <= 0.0 {
                        return Err("the terrain patch has a broken tree".into());
                    }
                    trees.push(tree);
                }
                self.set_trees(trees);
            }
            _ => return Err("the terrain patch has trees of an unknown kind".into()),
        }
        if from.0.is_empty() {
            Ok(self)
        } else {
            Err("the terrain patch has trailing bytes".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(column: f32, row: f32) -> TreeInstance {
        TreeInstance {
            column,
            row,
            yaw: 1.0,
            scale: 1.5,
            layer: 2,
        }
    }

    /// Rough ground with trees.
    fn file() -> TileData {
        let mut tile = TileData::flat(0);
        for (i, height) in tile.heights_mut().iter_mut().enumerate() {
            *height = 20_000 + (i as u32).wrapping_mul(2_654_435_761).rotate_left(9) as u16 % 700;
        }
        tile.set_trees((0..40).map(|i| tree(i as f32 * 6.0, 30.0)).collect());
        tile
    }

    fn there_and_back(new: &TileData, old: &TileData) -> usize {
        let patch = new.patch_from(old).expect("they differ");
        assert!(old.clone().with_patch(&patch).expect("it reads") == *new);
        patch.len()
    }

    #[test]
    fn an_untouched_tile_has_no_patch() {
        assert!(file().patch_from(&file()).is_none());
    }

    #[test]
    fn every_kind_of_change_comes_back_and_levelled_ground_is_small() {
        let old = file();
        let mut new = old.clone();
        for row in 100..140 {
            for column in 20..200 {
                new.set_height(column, row, 21_000);
                new.set_splat(column, row, [0, 0, 255, 0, 0, 0, 0, 0]);
                new.set_density(column, row, 0);
            }
        }
        let levelled = there_and_back(&new, &old);
        assert!(
            levelled < 2_000,
            "{levelled} bytes for 7200 levelled samples"
        );

        new.set_height(0, 0, 0);
        new.set_height(256, 256, u16::MAX);
        new.set_hole(255, 255, true);
        new.set_splat(3, 3, [1, 2, 3, 4, 5, 6, 7, 8]);
        new.set_density(9, 9, 77);
        there_and_back(&new, &old);

        let mut trees = old.trees().to_vec();
        trees.retain(|t| t.column > 60.0);
        new.set_trees(trees.clone());
        there_and_back(&new, &old);
        trees.push(tree(12.5, 200.25));
        new.set_trees(trees);
        there_and_back(&new, &old);
    }

    #[test]
    fn a_patch_sets_what_the_game_set_on_a_file_edited_since() {
        let old = file();
        let mut new = old.clone();
        new.set_height(50, 50, 9);
        let patch = new.patch_from(&old).unwrap();
        let mut edited = old.clone();
        edited.set_height(49, 50, 1234);
        let got = edited.with_patch(&patch).unwrap();
        assert_eq!((got.height(49, 50), got.height(50, 50)), (1234, 9));
    }

    #[test]
    fn a_damaged_patch_is_refused_and_never_panics() {
        let old = file();
        let mut new = old.clone();
        new.set_height(10, 10, 5);
        new.set_trees(vec![tree(1.0, 1.0)]);
        let patch = new.patch_from(&old).unwrap();
        for end in 0..patch.len() {
            assert!(
                old.clone().with_patch(&patch[..end]).is_err(),
                "cut at {end}"
            );
        }
        for at in 0..patch.len() {
            let mut broken = patch.clone();
            broken[at] ^= 0xff;
            let _ = old.clone().with_patch(&broken);
        }
    }
}
