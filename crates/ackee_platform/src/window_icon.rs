//! The game window's icon: what the taskbar, the title bar and Alt+Tab show while the game runs.
//!
//! `ackee package` writes the project's `[package] icon` into the Windows executable, which is
//! what Explorer and a shortcut show. A running window shows its own icon instead, and a
//! window class registered without one shows Windows' generic one, so the window is given its
//! icon as it is created:
//!
//! - on Windows, the executable's own icon (its first `RT_GROUP_ICON`, the one `ackee
//!   package` writes), loaded at the sizes the window's scale wants, so every size is the
//!   drawn one and none is scaled;
//! - otherwise, or where the executable has none (`ackee run`'s player), the image in
//!   [`WindowConfig::icon`](crate::WindowConfig::icon), which `ackee run` reads from `[package]
//!   icon`. X11 shows it too; Wayland has no window icons, and takes a desktop file's.
//!
//! A Mac window has no icon of its own: the Dock shows the application's. A packaged game's is
//! the `.icns` in its app bundle; a loose run (`ackee run`'s player, outside a bundle) gets the
//! fallback image as its Dock icon instead (see `dock_icon`).

#[cfg(target_os = "macos")]
use std::path::Path;

#[cfg(not(target_os = "macos"))]
use winit::window::Icon;
use winit::window::Window;

/// An icon image: RGBA8, `width` by `height`, rows from the top.
#[derive(Clone, PartialEq, Eq)]
pub struct WindowIcon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for WindowIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowIcon")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// The resource `ackee package` writes the icon group under (`ackee_cli::icon`).
#[cfg(windows)]
const ICON_GROUP: u16 = 1;

/// Gives `window` its icon: the executable's on Windows where it has one, else `fallback`.
/// Nothing where there is neither, which leaves the platform's default.
pub fn apply(window: &Window, fallback: Option<&WindowIcon>) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{IconExtWindows, WindowExtWindows};
        // The title bar's small icon and the taskbar's big one, at the window's scale (16 and
        // 32 pixels at 100%), each the closest the executable has.
        let scale = window.scale_factor();
        let size = |points: f64| {
            let px = (points * scale).round() as u32;
            Some(winit::dpi::PhysicalSize::new(px, px))
        };
        let small = Icon::from_resource(ICON_GROUP, size(16.0));
        let big = Icon::from_resource(ICON_GROUP, size(32.0));
        if let (Ok(small), Ok(big)) = (small, big) {
            window.set_window_icon(Some(small));
            window.set_taskbar_icon(Some(big));
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        if let Some(icon) = fallback.filter(|_| !in_app_bundle()) {
            dock_icon(icon);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let Some(icon) = fallback.and_then(to_winit) else {
        return;
    };
    #[cfg(windows)]
    {
        use winit::platform::windows::WindowExtWindows;
        window.set_taskbar_icon(Some(icon.clone()));
    }
    #[cfg(not(target_os = "macos"))]
    window.set_window_icon(Some(icon));
}

/// Whether this program runs from an app bundle (`<Game>.app/Contents/MacOS/`), whose
/// `Info.plist` already names its icon.
#[cfg(target_os = "macos")]
fn in_app_bundle() -> bool {
    std::env::current_exe().is_ok_and(|exe| {
        exe.parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .is_some_and(|bundle| bundle.extension().is_some_and(|ext| ext == "app"))
    })
}

/// Makes `icon` the application's Dock icon. Nothing off the main thread, where AppKit may not
/// be asked, or for an image AppKit will not take.
#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "NSBitmapImageRep is made over a buffer it allocates and this fills"
)]
fn dock_icon(icon: &WindowIcon) {
    use objc2::AllocAnyThread;
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage};
    use objc2_foundation::NSSize;

    let Some(main_thread) = MainThreadMarker::new() else {
        return;
    };
    let (Ok(width), Ok(height)) = (isize::try_from(icon.width), isize::try_from(icon.height))
    else {
        return;
    };
    let row = width * 4;
    if icon.rgba.len() != (row * height) as usize {
        return;
    }
    // SAFETY: null planes ask the representation to allocate its own buffer, of `row * height`
    // bytes for 8-bit RGBA (four samples with alpha, meshed); the colour space is AppKit's own
    // constant.
    let Some(bitmap) = (unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width,
            height,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            row,
            32,
        )
    }) else {
        return;
    };
    // SAFETY: the buffer the representation allocated above is `row * height` bytes, which the
    // check above made the image's length, and nothing else holds it while it is filled.
    unsafe {
        let data = bitmap.bitmapData();
        if data.is_null() {
            return;
        }
        std::ptr::copy_nonoverlapping(icon.rgba.as_ptr(), data, icon.rgba.len());
    }
    let image = NSImage::initWithSize(
        NSImage::alloc(),
        NSSize::new(icon.width as f64, icon.height as f64),
    );
    image.addRepresentation(&bitmap);
    // SAFETY: setting the Dock icon takes the image, which AppKit retains.
    unsafe { NSApplication::sharedApplication(main_thread).setApplicationIconImage(Some(&image)) };
}

#[cfg(not(target_os = "macos"))]
fn to_winit(icon: &WindowIcon) -> Option<Icon> {
    Icon::from_rgba(icon.rgba.clone(), icon.width, icon.height)
        .inspect_err(|error| ackee_core::log::warn!(%error, "the window icon is not used"))
        .ok()
}

/// The image of an `.ico` file's `bytes` to give a window: its largest PNG one. `.ico` files
/// also hold uncompressed (DIB) images, which this leaves out; every size of an icon written
/// by today's tools at 256 pixels and up is a PNG.
pub fn largest_png_in_ico(bytes: &[u8]) -> Option<&[u8]> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    (0..usize::from(u16_at(4)?))
        .filter_map(|i| {
            let entry = 6 + 16 * i;
            // A width of 0 is 256.
            let width = match *bytes.get(entry)? {
                0 => 256,
                w => u32::from(w),
            };
            let size = u32_at(entry + 8)? as usize;
            let offset = u32_at(entry + 12)? as usize;
            let image = bytes.get(offset..offset.checked_add(size)?)?;
            image.starts_with(b"\x89PNG").then_some((width, image))
        })
        .max_by_key(|&(width, _)| width)
        .map(|(_, image)| image)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `.ico` of these entries: (width, image bytes).
    fn ico(entries: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * entries.len();
        let mut images = Vec::new();
        for (width, image) in entries {
            out.extend_from_slice(&[*width, *width, 0, 0, 1, 0, 32, 0]);
            out.extend_from_slice(&(image.len() as u32).to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += image.len();
            images.extend_from_slice(image);
        }
        out.extend(images);
        out
    }

    #[test]
    fn the_largest_png_of_an_ico_is_taken() {
        let small = b"\x89PNG small";
        let big = b"\x89PNG big, 256";
        let dib = b"(a DIB, 64 pixels)";
        // A width of 0 is 256, the largest; a DIB is passed over even where it is larger than
        // a PNG.
        let file = ico(&[(16, small), (0, big), (64, dib)]);
        assert_eq!(largest_png_in_ico(&file), Some(&big[..]));
        let file = ico(&[(16, small), (64, dib)]);
        assert_eq!(largest_png_in_ico(&file), Some(&small[..]));
        assert_eq!(largest_png_in_ico(&ico(&[(64, dib)])), None);
        assert_eq!(largest_png_in_ico(b"\x89PNG not an ico"), None);
        // A directory pointing past the end of the file is not read.
        let mut cut = ico(&[(16, small)]);
        cut.truncate(cut.len() - 3);
        assert_eq!(largest_png_in_ico(&cut), None);
    }
}
