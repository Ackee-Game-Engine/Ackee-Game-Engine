//! Heightmaps in and out (Phase 51f).
//!
//! **In:** 8- and 16-bit PNG; TIFF of 8, 16 or 32-bit integer or 32 or 64-bit float samples,
//! greyscale or colour (the first channel), read by the `tiff` crate itself so the 32-bit float
//! greyscale Gaea and World Machine write is read too; EXR (32-bit float) and RAW (`.r16` /
//! `.raw` little-endian `u16`, `.r32` little-endian `f32`, square unless a size is given).
//! Float images are taken as 0 to 1 unless `range` says otherwise. The image is resampled
//! (bilinear) onto any region of the terrain's grid, so it need not be the terrain's size.
//!
//! **Out:** the height as a 16-bit PNG, 16-bit RAW, 32-bit float RAW, EXR or TIFF (32-bit float
//! greyscale; [`Heightmap::write_tiff`] writes 16-bit too); each splat map as an RGBA PNG; any
//! field (a graph's masks) the same way: the formats Gaea, World Machine and World Creator
//! trade in.

use std::path::Path;

use ackee_terrain::{CELL_RESOLUTION, TerrainAsset};

use crate::field::Field;

/// A heightmap read from a file: samples from 0 to 1, rows along +Z.
#[derive(Debug, Clone, PartialEq)]
pub struct Heightmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

/// Where on the terrain's grid an import goes, in height samples of the whole grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub x: u32,
    pub z: u32,
    /// Samples along X and Z the image is stretched over (inclusive of both edges).
    pub width: u32,
    pub depth: u32,
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

impl Heightmap {
    /// Reads a heightmap. `size` is a RAW file's width and height (square by default);
    /// `range` maps a float image's values to 0..1 (`(0.0, 1.0)` by default).
    pub fn read(
        path: &Path,
        size: Option<(u32, u32)>,
        range: Option<(f32, f32)>,
    ) -> Result<Self, String> {
        let bytes =
            ackee_vfs::read(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Self::from_bytes(path, bytes, size, range)
    }

    /// [`Heightmap::read`] of a file's bytes; `path` says by its extension what they are.
    pub fn from_bytes(
        path: &Path,
        bytes: Vec<u8>,
        size: Option<(u32, u32)>,
        range: Option<(f32, f32)>,
    ) -> Result<Self, String> {
        let err = |e: &dyn std::fmt::Display| format!("cannot read `{}`: {e}", path.display());
        let (lo, hi) = range.unwrap_or((0.0, 1.0));
        let normalize = |v: f32| ((v - lo) / (hi - lo).max(1e-12)).clamp(0.0, 1.0);
        match extension(path).as_str() {
            "raw" | "r16" | "r32" => {
                let wide = extension(path) == "r32";
                let per = if wide { 4 } else { 2 };
                let count = bytes.len() / per;
                let (width, height) = match size {
                    Some(size) => size,
                    None => {
                        let side = (count as f64).sqrt() as u32;
                        if (side as usize) * (side as usize) != count {
                            return Err(format!(
                                "`{}` is not square; give its size",
                                path.display()
                            ));
                        }
                        (side, side)
                    }
                };
                if (width as usize) * (height as usize) * per != bytes.len() {
                    return Err(format!(
                        "`{}` has {} bytes; {width} × {height} samples need {}",
                        path.display(),
                        bytes.len(),
                        width as usize * height as usize * per
                    ));
                }
                let data = if wide {
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| normalize(f32::from_le_bytes(*b)))
                        .collect()
                } else {
                    bytes
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| f32::from(u16::from_le_bytes(*b)) / 65535.0)
                        .collect()
                };
                Ok(Self {
                    width,
                    height,
                    data,
                })
            }
            "tif" | "tiff" => {
                let mut decoder = tiff::decoder::Decoder::new(std::io::Cursor::new(bytes))
                    .map_err(|e| err(&e))?;
                let (width, height) = decoder.dimensions().map_err(|e| err(&e))?;
                let channels = match decoder.colortype().map_err(|e| err(&e))? {
                    tiff::ColorType::Gray(_) => 1,
                    tiff::ColorType::GrayA(_) => 2,
                    tiff::ColorType::RGB(_) => 3,
                    tiff::ColorType::RGBA(_) => 4,
                    other => {
                        return Err(format!(
                            "`{}` is a {other:?} TIFF; a heightmap is greyscale or colour",
                            path.display()
                        ));
                    }
                };
                // The first channel of each pixel, as 0 to 1.
                fn first<T: Copy>(values: &[T], channels: usize, f: impl Fn(T) -> f32) -> Vec<f32> {
                    values.iter().step_by(channels).map(|&v| f(v)).collect()
                }
                use tiff::decoder::DecodingResult as D;
                let data = match decoder.read_image().map_err(|e| err(&e))? {
                    D::U8(v) => first(&v, channels, |s| f32::from(s) / 255.0),
                    D::U16(v) => first(&v, channels, |s| f32::from(s) / 65535.0),
                    D::U32(v) => first(&v, channels, |s| {
                        (f64::from(s) / f64::from(u32::MAX)) as f32
                    }),
                    D::F32(v) => first(&v, channels, normalize),
                    D::F64(v) => first(&v, channels, |s| normalize(s as f32)),
                    _ => {
                        return Err(format!(
                            "`{}` has a TIFF sample type heightmaps do not use",
                            path.display()
                        ));
                    }
                };
                if data.len() != (width * height) as usize {
                    return Err(format!("`{}` is cut short", path.display()));
                }
                Ok(Self {
                    width,
                    height,
                    data,
                })
            }
            _ => {
                let image = match image::ImageFormat::from_path(path) {
                    Ok(format) => image::load_from_memory_with_format(&bytes, format),
                    Err(_) => image::load_from_memory(&bytes),
                }
                .map_err(|e| err(&e))?;
                let float = matches!(
                    image.color(),
                    image::ColorType::Rgb32F | image::ColorType::Rgba32F
                );
                let (width, height) = (image.width(), image.height());
                let data = if float {
                    image
                        .into_rgb32f()
                        .pixels()
                        .map(|p| normalize(p.0[0]))
                        .collect()
                } else {
                    image
                        .into_luma16()
                        .pixels()
                        .map(|p| f32::from(p.0[0]) / 65535.0)
                        .collect()
                };
                Ok(Self {
                    width,
                    height,
                    data,
                })
            }
        }
    }

    /// Bilinear sample at a position in its own pixels.
    pub fn sample(&self, x: f32, z: f32) -> f32 {
        let field = Field {
            origin: (0, 0),
            width: self.width as usize,
            height: self.height as usize,
            data: self.data.clone(),
        };
        crate::graph::bilinear(&field, x, z)
    }

    /// A function that samples it across, 0 to 1 along each side.
    pub fn sampler(&self) -> impl Fn(f32, f32) -> f32 + use<> {
        let field = self.as_field();
        let (across, down) = ((self.width - 1) as f32, (self.height - 1) as f32);
        move |u, v| crate::graph::bilinear(&field, u * across, v * down)
    }

    fn as_field(&self) -> Field {
        Field {
            origin: (0, 0),
            width: self.width as usize,
            height: self.height as usize,
            data: self.data.clone(),
        }
    }

    /// Resampled to another size, corners to corners.
    pub fn resample(&self, width: u32, height: u32) -> Self {
        let field = self.as_field();
        let sx = (self.width - 1) as f32 / (width - 1).max(1) as f32;
        let sz = (self.height - 1) as f32 / (height - 1).max(1) as f32;
        let data = (0..height)
            .flat_map(|z| (0..width).map(move |x| (x, z)))
            .map(|(x, z)| crate::graph::bilinear(&field, x as f32 * sx, z as f32 * sz))
            .collect();
        Self {
            width,
            height,
            data,
        }
    }

    /// Writes it into a region of the terrain's heights (the whole grid for `None`),
    /// resampled to fit. Returns the tiles changed.
    pub fn import(&self, asset: &mut TerrainAsset, region: Option<Region>) -> Vec<(u32, u32)> {
        let (tiles_x, tiles_z) = asset.manifest.tiles;
        let region = region.unwrap_or(Region {
            x: 0,
            z: 0,
            width: tiles_x * CELL_RESOLUTION + 1,
            depth: tiles_z * CELL_RESOLUTION + 1,
        });
        let fitted = self.resample(region.width, region.depth);
        let mut changed = std::collections::BTreeSet::new();
        for (tx, tz) in asset.manifest.tile_coords().collect::<Vec<_>>() {
            let tile = asset.tile_mut(tx, tz);
            for row in 0..=CELL_RESOLUTION {
                for column in 0..=CELL_RESOLUTION {
                    let (gx, gz) = (tx * CELL_RESOLUTION + column, tz * CELL_RESOLUTION + row);
                    if gx < region.x
                        || gz < region.z
                        || gx >= region.x + region.width
                        || gz >= region.z + region.depth
                    {
                        continue;
                    }
                    let v = fitted.data[((gz - region.z) * region.width + gx - region.x) as usize];
                    let h = crate::quantize(v);
                    if tile.height(column, row) != h {
                        tile.set_height(column, row, h);
                        changed.insert((tx, tz));
                    }
                }
            }
        }
        asset.update_hashes();
        changed.into_iter().collect()
    }

    /// The terrain's heights over its whole grid.
    pub fn from_terrain(asset: &TerrainAsset) -> Self {
        let (tiles_x, tiles_z) = asset.manifest.tiles;
        let (width, height) = (tiles_x * CELL_RESOLUTION + 1, tiles_z * CELL_RESOLUTION + 1);
        let data = (0..height)
            .flat_map(|z| (0..width).map(move |x| (x, z)))
            .map(|(gx, gz)| {
                let tx = (gx / CELL_RESOLUTION).min(tiles_x - 1);
                let tz = (gz / CELL_RESOLUTION).min(tiles_z - 1);
                f32::from(
                    asset
                        .tile(tx, tz)
                        .height(gx - tx * CELL_RESOLUTION, gz - tz * CELL_RESOLUTION),
                ) / 65535.0
            })
            .collect();
        Self {
            width,
            height,
            data,
        }
    }

    /// Writes it as a greyscale TIFF: 32-bit float samples, or 16-bit with `wide` false.
    pub fn write_tiff(&self, path: &Path, float: bool) -> Result<(), String> {
        let err = |e: &dyn std::fmt::Display| format!("cannot write `{}`: {e}", path.display());
        let file = std::fs::File::create(path).map_err(|e| err(&e))?;
        let mut encoder =
            tiff::encoder::TiffEncoder::new(std::io::BufWriter::new(file)).map_err(|e| err(&e))?;
        if float {
            encoder.write_image::<tiff::encoder::colortype::Gray32Float>(
                self.width,
                self.height,
                &self.data,
            )
        } else {
            let wide: Vec<u16> = self.data.iter().map(|&v| crate::quantize(v)).collect();
            encoder.write_image::<tiff::encoder::colortype::Gray16>(self.width, self.height, &wide)
        }
        .map_err(|e| err(&e))
    }

    /// Writes it: `.png` (16-bit), `.raw` / `.r16` (16-bit), `.r32` (float), `.exr` (float) or
    /// `.tif` / `.tiff` (32-bit float greyscale).
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let err = |e: &dyn std::fmt::Display| format!("cannot write `{}`: {e}", path.display());
        let wide: Vec<u16> = self.data.iter().map(|&v| crate::quantize(v)).collect();
        match extension(path).as_str() {
            "png" => image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_raw(
                self.width,
                self.height,
                wide,
            )
            .expect("the sample count matches")
            .save(path)
            .map_err(|e| err(&e)),
            "raw" | "r16" => std::fs::write(
                path,
                wide.iter()
                    .flat_map(|h| h.to_le_bytes())
                    .collect::<Vec<u8>>(),
            )
            .map_err(|e| err(&e)),
            "r32" => std::fs::write(
                path,
                self.data
                    .iter()
                    .flat_map(|h| h.to_le_bytes())
                    .collect::<Vec<u8>>(),
            )
            .map_err(|e| err(&e)),
            "exr" => {
                let pixels: Vec<f32> = self.data.iter().flat_map(|&v| [v, v, v]).collect();
                image::Rgb32FImage::from_raw(self.width, self.height, pixels)
                    .expect("the sample count matches")
                    .save(path)
                    .map_err(|e| err(&e))
            }
            "tif" | "tiff" => self.write_tiff(path, true),
            other => Err(format!(
                "cannot write a `.{other}` heightmap; use .png, .raw, .r16, .r32, .exr or .tif"
            )),
        }
    }
}

/// Writes splat map `map` (0: layers 0 to 3, 1: layers 4 to 7) of the whole grid as an RGBA
/// PNG.
pub fn export_splat(asset: &TerrainAsset, map: usize, path: &Path) -> Result<(), String> {
    let (tiles_x, tiles_z) = asset.manifest.tiles;
    let (width, height) = (tiles_x * CELL_RESOLUTION + 1, tiles_z * CELL_RESOLUTION + 1);
    let mut image = image::RgbaImage::new(width, height);
    for gz in 0..height {
        for gx in 0..width {
            let tx = (gx / CELL_RESOLUTION).min(tiles_x - 1);
            let tz = (gz / CELL_RESOLUTION).min(tiles_z - 1);
            let w = asset
                .tile(tx, tz)
                .splat(gx - tx * CELL_RESOLUTION, gz - tz * CELL_RESOLUTION);
            image.put_pixel(
                gx,
                gz,
                image::Rgba([w[map * 4], w[map * 4 + 1], w[map * 4 + 2], w[map * 4 + 3]]),
            );
        }
    }
    image
        .save(path)
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

/// Writes a mask or any field, clamped to 0..1, as a 16-bit PNG.
pub fn export_field(field: &Field, path: &Path) -> Result<(), String> {
    Heightmap {
        width: field.width as u32,
        height: field.height as u32,
        data: field.data.clone(),
    }
    .write(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_terrain::TerrainLayer;

    #[test]
    fn a_heightmap_resampled_up_and_back_down_is_within_one_step() {
        let dir = std::env::temp_dir().join(format!("ackee_heightmap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A smooth 129 × 129 source, written as 16-bit PNG and read back.
        let source = Heightmap {
            width: 129,
            height: 129,
            data: (0..129 * 129)
                .map(|i| {
                    let (x, z) = ((i % 129) as f32 / 128.0, (i / 129) as f32 / 128.0);
                    0.5 + 0.3 * (x * 3.0).sin() * (z * 2.0).cos()
                })
                .collect(),
        };
        let png = dir.join("source.png");
        source.write(&png).unwrap();
        let read = Heightmap::read(&png, None, None).unwrap();
        // Up onto a 2 × 2 terrain (513 samples), then back down to 129.
        let mut asset = TerrainAsset::new((2, 2), vec![TerrainLayer::new("ground")]);
        read.import(&mut asset, None);
        let down = Heightmap::from_terrain(&asset).resample(129, 129);
        let worst = read
            .data
            .iter()
            .zip(&down.data)
            .map(|(a, b)| (crate::quantize(*a) as i32 - crate::quantize(*b) as i32).abs())
            .max()
            .unwrap();
        assert!(worst <= 1, "{worst} steps apart");
        asset.check_seams().unwrap();

        // Every format round-trips.
        for name in ["h.r16", "h.r32", "h.exr", "h.png", "h.tif"] {
            let path = dir.join(name);
            read.write(&path).unwrap();
            let back = Heightmap::read(&path, None, None).unwrap();
            assert_eq!((back.width, back.height), (129, 129));
            let worst = read
                .data
                .iter()
                .zip(&back.data)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(worst <= 1.0 / 65535.0 + 1e-6, "{name}: {worst}");
        }
    }

    /// TIFF heightmaps in every sample type the tools write: 16-bit and 32-bit float
    /// greyscale (Gaea and World Machine's), a float range, and an 8-bit colour one.
    #[test]
    fn tiff_heightmaps_import_in_every_sample_type() {
        let dir = std::env::temp_dir().join(format!("ackee_tiff_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = Heightmap {
            width: 65,
            height: 33,
            data: (0..65 * 33)
                .map(|i| ((i % 65) as f32 / 64.0) * 0.6 + ((i / 65) as f32 / 32.0) * 0.3)
                .collect(),
        };
        let wide = dir.join("wide.tif");
        source.write_tiff(&wide, false).unwrap();
        let back = Heightmap::read(&wide, None, None).unwrap();
        assert_eq!((back.width, back.height), (65, 33));
        let worst = |a: &Heightmap| {
            source
                .data
                .iter()
                .zip(&a.data)
                .map(|(x, y)| (x - y).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(worst(&back) <= 0.5 / 65535.0 + 1e-7, "{}", worst(&back));
        let float = dir.join("float.tiff");
        source.write_tiff(&float, true).unwrap();
        let back = Heightmap::read(&float, None, None).unwrap();
        assert_eq!(back.data, source.data, "32-bit float is exact");
        // Metres, as a tool writes them, mapped by a range.
        let metres = Heightmap {
            data: source.data.iter().map(|v| v * 900.0 - 100.0).collect(),
            ..source.clone()
        };
        let path = dir.join("metres.tif");
        metres.write_tiff(&path, true).unwrap();
        let back = Heightmap::read(&path, None, Some((-100.0, 800.0))).unwrap();
        assert!(worst(&back) < 1e-5, "{}", worst(&back));
        // Colour: the first channel.
        let rgb = dir.join("rgb.tif");
        let mut image = image::RgbImage::new(4, 2);
        image.put_pixel(1, 0, image::Rgb([255, 0, 0]));
        image.save(&rgb).unwrap();
        let back = Heightmap::read(&rgb, None, None).unwrap();
        assert_eq!(back.data[1], 1.0);
        assert_eq!(back.data[0], 0.0);
        // And onto a terrain, resampled.
        let mut asset = TerrainAsset::new((1, 1), vec![TerrainLayer::new("ground")]);
        Heightmap::read(&wide, None, None)
            .unwrap()
            .import(&mut asset, None);
        assert_eq!(asset.tile(0, 0).height(256, 256), crate::quantize(0.9));
        assert_eq!(asset.tile(0, 0).height(0, 0), 0);
    }

    #[test]
    fn an_import_can_go_into_a_region() {
        let mut asset = TerrainAsset::new((2, 1), vec![TerrainLayer::new("ground")]);
        let bump = Heightmap {
            width: 2,
            height: 2,
            data: vec![1.0; 4],
        };
        let changed = bump.import(
            &mut asset,
            Some(Region {
                x: 300,
                z: 10,
                width: 50,
                depth: 50,
            }),
        );
        assert_eq!(changed, [(1, 0)]);
        assert_eq!(asset.tile(1, 0).height(300 - 256 + 10, 30), 65535);
        assert_eq!(asset.tile(0, 0).height(10, 10), 0);
    }
}
