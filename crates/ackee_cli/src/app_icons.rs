//! App icons in every size from one source image (Phase 100A26): `[package] app_icon`, a square
//! PNG of 1024 pixels or more.
//!
//! - macOS: an `.icns` with each size Finder and the Dock draw, 16 to 1024 pixels, at 1x and
//!   2x ([`icns`]).
//! - iOS and iPadOS: Xcode's `AppIcon.appiconset`, the PNGs and their `Contents.json`, with
//!   every size the iPhone and the iPad ask for and the App Store's 1024 ([`IOS_ICONS`]).
//!
//! Android's adaptive icons come from the same image in Phase 100B13. Everything is pure Rust,
//! so a package made on Windows has the same icons as one made on a Mac.

// The iOS and iPadOS icon set is written into the Xcode project `ackee package --target ios`
// makes (Phase 100A5); until that lands only the tests write it.
#![cfg_attr(
    not(test),
    allow(dead_code, reason = "the iOS icon set is for 100A5's Xcode project")
)]

use std::io::Cursor;
use std::path::Path;

use image::{DynamicImage, ImageFormat, imageops::FilterType};

/// The smallest source that gives a sharp 1024-pixel icon.
pub const SOURCE_SIZE: u32 = 1024;

/// Reads and checks the source image.
pub fn load_source(path: &Path) -> Result<DynamicImage, String> {
    let image = image::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (width, height) = (image.width(), image.height());
    if width != height {
        return Err(format!(
            "{} is {width}×{height}; an app icon must be square",
            path.display()
        ));
    }
    if width < SOURCE_SIZE {
        return Err(format!(
            "{} is {width} pixels across; an app icon needs {SOURCE_SIZE} or more",
            path.display()
        ));
    }
    Ok(image)
}

/// The image at `size` pixels as a PNG.
pub fn png(source: &DynamicImage, size: u32) -> Vec<u8> {
    let resized = if source.width() == size {
        source.clone()
    } else {
        source.resize_exact(size, size, FilterType::Lanczos3)
    };
    let mut out = Cursor::new(Vec::new());
    resized
        .to_rgba8()
        .write_to(&mut out, ImageFormat::Png)
        .expect("encoding a PNG in memory cannot fail");
    out.into_inner()
}

/// The `.icns` element types macOS reads PNGs from, and their sizes in pixels.
pub const ICNS_TYPES: [(&[u8; 4], u32); 10] = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024), // 512@2x
    (b"ic11", 32),   // 16@2x
    (b"ic12", 64),   // 32@2x
    (b"ic13", 256),  // 128@2x
];

/// An `.icns` file of PNG elements.
pub fn write_icns(entries: &[([u8; 4], Vec<u8>)]) -> Result<Vec<u8>, String> {
    let length = 8 + entries.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
    let too_large = |_| "the icon is too large for an .icns".to_owned();
    let mut out = Vec::with_capacity(length);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&u32::try_from(length).map_err(too_large)?.to_be_bytes());
    for (kind, data) in entries {
        out.extend_from_slice(kind);
        out.extend_from_slice(
            &u32::try_from(8 + data.len())
                .map_err(too_large)?
                .to_be_bytes(),
        );
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// The macOS icon: every size of [`ICNS_TYPES`], plus 512@2x (`ic14`).
pub fn icns(source: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut entries: Vec<([u8; 4], Vec<u8>)> = ICNS_TYPES
        .iter()
        .map(|(kind, size)| (**kind, png(source, *size)))
        .collect();
    entries.push((*b"ic14", png(source, 1024)));
    write_icns(&entries)
}

/// One icon of an `.appiconset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IosIcon {
    pub idiom: &'static str,
    /// In points, as `Contents.json` writes it ("83.5x83.5").
    pub points: f32,
    pub scale: u32,
}

impl IosIcon {
    pub fn pixels(&self) -> u32 {
        (self.points * self.scale as f32).round() as u32
    }

    fn points_text(&self) -> String {
        let points = if self.points.fract() == 0.0 {
            format!("{}", self.points as u32)
        } else {
            format!("{}", self.points)
        };
        format!("{points}x{points}")
    }

    pub fn file_name(&self) -> String {
        format!(
            "icon-{}-{}@{}x.png",
            self.idiom,
            self.points_text(),
            self.scale
        )
    }
}

const fn icon(idiom: &'static str, points: f32, scale: u32) -> IosIcon {
    IosIcon {
        idiom,
        points,
        scale,
    }
}

/// Every icon an iPhone and iPad app lists: notifications, settings, Spotlight, the home
/// screen, and the App Store's.
pub const IOS_ICONS: [IosIcon; 18] = [
    icon("iphone", 20.0, 2),
    icon("iphone", 20.0, 3),
    icon("iphone", 29.0, 2),
    icon("iphone", 29.0, 3),
    icon("iphone", 40.0, 2),
    icon("iphone", 40.0, 3),
    icon("iphone", 60.0, 2),
    icon("iphone", 60.0, 3),
    icon("ipad", 20.0, 1),
    icon("ipad", 20.0, 2),
    icon("ipad", 29.0, 1),
    icon("ipad", 29.0, 2),
    icon("ipad", 40.0, 1),
    icon("ipad", 40.0, 2),
    icon("ipad", 76.0, 1),
    icon("ipad", 76.0, 2),
    icon("ipad", 83.5, 2),
    icon("ios-marketing", 1024.0, 1),
];

/// `AppIcon.appiconset/Contents.json`.
pub fn appiconset_contents() -> String {
    let images: Vec<String> = IOS_ICONS
        .iter()
        .map(|icon| {
            format!(
                "    {{\n      \"filename\" : \"{}\",\n      \"idiom\" : \"{}\",\n      \
                 \"scale\" : \"{}x\",\n      \"size\" : \"{}\"\n    }}",
                icon.file_name(),
                icon.idiom,
                icon.scale,
                icon.points_text()
            )
        })
        .collect();
    format!(
        "{{\n  \"images\" : [\n{}\n  ],\n  \"info\" : {{\n    \"author\" : \"ackee\",\n    \
         \"version\" : 1\n  }}\n}}\n",
        images.join(",\n")
    )
}

/// Writes `AppIcon.appiconset` into `dir` (made if needed).
pub fn write_appiconset(source: &DynamicImage, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    for icon in &IOS_ICONS {
        let path = dir.join(icon.file_name());
        std::fs::write(&path, png(source, icon.pixels()))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    std::fs::write(dir.join("Contents.json"), appiconset_contents())
        .map_err(|e| format!("cannot write Contents.json: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(size: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_fn(size, size, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
        }))
    }

    #[test]
    fn the_icns_has_every_macos_size() {
        let icns = icns(&source(1024)).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert_eq!(
            u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize,
            icns.len()
        );
        // Walk the elements and decode each one at its size.
        let mut at = 8;
        let mut found = Vec::new();
        while at < icns.len() {
            let kind: [u8; 4] = icns[at..at + 4].try_into().unwrap();
            let length = u32::from_be_bytes(icns[at + 4..at + 8].try_into().unwrap()) as usize;
            let image = image::load_from_memory(&icns[at + 8..at + length]).unwrap();
            found.push((kind, image.width()));
            at += length;
        }
        let mut expected: Vec<([u8; 4], u32)> = ICNS_TYPES.iter().map(|(k, s)| (**k, *s)).collect();
        expected.push((*b"ic14", 1024));
        assert_eq!(found, expected);
    }

    #[test]
    fn the_appiconset_has_every_ios_and_ipados_size() {
        let dir = std::env::temp_dir().join(format!("ackee-appicons-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_appiconset(&source(1024), &dir).unwrap();
        let mut pixels = Vec::new();
        for icon in &IOS_ICONS {
            let image = image::open(dir.join(icon.file_name())).unwrap();
            assert_eq!(image.width(), icon.pixels(), "{}", icon.file_name());
            pixels.push(icon.pixels());
        }
        // The sizes Apple lists for an iPhone and iPad app, the App Store's included.
        for required in [40, 60, 58, 87, 80, 120, 180, 20, 29, 76, 152, 167, 1024] {
            assert!(pixels.contains(&required), "no {required} px icon");
        }
        let contents = std::fs::read_to_string(dir.join("Contents.json")).unwrap();
        assert!(contents.contains("\"size\" : \"83.5x83.5\""));
        assert!(contents.contains("\"idiom\" : \"ios-marketing\""));
        assert_eq!(contents.matches("\"filename\"").count(), IOS_ICONS.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_source_must_be_square_and_large_enough() {
        let dir = std::env::temp_dir().join(format!("ackee-appicon-src-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.png");
        source(512).save(&small).unwrap();
        assert!(load_source(&small).unwrap_err().contains("needs 1024"));
        let wide = dir.join("wide.png");
        DynamicImage::new_rgba8(2048, 1024).save(&wide).unwrap();
        assert!(load_source(&wide).unwrap_err().contains("square"));
        let good = dir.join("good.png");
        source(1024).save(&good).unwrap();
        assert!(load_source(&good).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
