//! Layer texture sizes: which size a terrain's layer textures of one kind share.
//!
//! The renderer keeps each kind (albedo, normal, ORM) in one texture array, so every layer's
//! texture of that kind is drawn at the same size. A texture larger by a power of two joins
//! the array with its smaller mip levels; any other size can't, and that layer is drawn as if
//! it had no texture of that kind (cooking refuses it).

/// The size of a texture's mip level `level`.
pub fn mip_size((width, height): (u32, u32), level: usize) -> (u32, u32) {
    let shift = level.min(31) as u32;
    ((width >> shift).max(1), (height >> shift).max(1))
}

/// The mip level of a `size` texture that is exactly `target`, if halving reaches it.
pub fn mip_offset(size: (u32, u32), target: (u32, u32)) -> Option<usize> {
    (0..32).find(|&level| mip_size(size, level) == target)
}

/// The size an array of these textures is drawn at: the size the most of them reach by
/// halving (the largest such size when several tie). `None` for no textures.
pub fn array_size(sizes: &[(u32, u32)]) -> Option<(u32, u32)> {
    sizes
        .iter()
        .map(|&target| {
            let fits = sizes
                .iter()
                .filter(|&&size| mip_offset(size, target).is_some())
                .count();
            (fits, u64::from(target.0) * u64::from(target.1), target)
        })
        .max()
        .map(|(_, _, target)| target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_textures_join_with_their_mips() {
        assert_eq!(mip_size((1024, 512), 3), (128, 64));
        assert_eq!(mip_size((4, 4), 5), (1, 1));
        assert_eq!(mip_offset((2048, 2048), (512, 512)), Some(2));
        assert_eq!(mip_offset((512, 512), (512, 512)), Some(0));
        assert_eq!(mip_offset((512, 512), (1024, 1024)), None);
        assert_eq!(mip_offset((600, 600), (512, 512)), None);
        assert_eq!(mip_offset((1024, 512), (512, 512)), None);

        assert_eq!(array_size(&[]), None);
        assert_eq!(
            array_size(&[(2048, 2048), (512, 512), (1024, 1024)]),
            Some((512, 512))
        );
        // The odd one out doesn't pull the array down to its size.
        assert_eq!(
            array_size(&[(1024, 1024), (1024, 1024), (300, 300)]),
            Some((1024, 1024))
        );
        // A tie goes to the larger size.
        assert_eq!(array_size(&[(256, 256), (300, 300)]), Some((300, 300)));
    }
}
