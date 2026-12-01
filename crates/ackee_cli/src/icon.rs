//! `[package] icon` in `ackee.toml`: the `.ico` `ackee package` writes into a Windows game's
//! executable, so Explorer and a desktop shortcut show the game's own icon. The running window
//! loads it from there for the taskbar (`ackee_platform::window_icon`).
//!
//! The player is built once for every game, so the icon goes in afterwards, into the copy the
//! package holds: each image of the `.ico` becomes an `RT_ICON` resource and the directory of
//! them an `RT_GROUP_ICON`, through Windows' own resource updater (`BeginUpdateResourceW`).
//! Windows reads the icon from the first group, so the game's is group 1. Elsewhere there is
//! nothing to write: a Linux desktop takes its icon from a `.desktop` file, and Steam from the
//! icons uploaded to Steamworks.

// Reading an `.ico` is the same everywhere and is tested everywhere, but only the Windows
// `embed` calls it: on other targets the readers are used by the tests alone.
#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only the Windows `embed` reads an .ico outside the tests"
    )
)]

use std::path::Path;

/// One image of an `.ico` file, with the directory entry that describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconImage {
    pub width: u8,
    pub height: u8,
    pub colours: u8,
    pub planes: u16,
    pub bit_count: u16,
    /// The image itself: a PNG, or a DIB without its file header.
    pub data: Vec<u8>,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Reads an `.ico` file's images.
pub fn parse_ico(bytes: &[u8]) -> Result<Vec<IconImage>, String> {
    let not_ico = || "not an .ico file".to_owned();
    if u16_at(bytes, 0) != Some(0) || u16_at(bytes, 2) != Some(1) {
        return Err(not_ico());
    }
    let count = usize::from(u16_at(bytes, 4).ok_or_else(not_ico)?);
    if count == 0 {
        return Err("the .ico file has no images".into());
    }
    (0..count)
        .map(|i| {
            let entry = 6 + 16 * i;
            let header = bytes.get(entry..entry + 16).ok_or_else(not_ico)?;
            let size = u32_at(header, 8).ok_or_else(not_ico)? as usize;
            let offset = u32_at(header, 12).ok_or_else(not_ico)? as usize;
            let data = bytes
                .get(offset..offset.checked_add(size).ok_or_else(not_ico)?)
                .ok_or_else(|| format!("image {} of the .ico file runs past its end", i + 1))?;
            Ok(IconImage {
                width: header[0],
                height: header[1],
                colours: header[2],
                planes: u16_at(header, 4).ok_or_else(not_ico)?,
                bit_count: u16_at(header, 6).ok_or_else(not_ico)?,
                data: data.to_vec(),
            })
        })
        .collect()
}

/// The `RT_GROUP_ICON` resource for `images`, whose `RT_ICON` resources are numbered from
/// `first_id`.
pub fn group_resource(images: &[IconImage], first_id: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + 14 * images.len());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    for (i, image) in images.iter().enumerate() {
        out.extend_from_slice(&[image.width, image.height, image.colours, 0]);
        out.extend_from_slice(&image.planes.to_le_bytes());
        out.extend_from_slice(&image.bit_count.to_le_bytes());
        out.extend_from_slice(&(image.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(first_id + i as u16).to_le_bytes());
    }
    out
}

/// Writes the icon at `ico` into the Windows executable `exe` as its icon.
#[cfg(windows)]
#[expect(unsafe_code, reason = "Windows' resource updater is a C API")]
pub fn embed(exe: &Path, ico: &Path) -> Result<(), String> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn BeginUpdateResourceW(file: *const u16, delete_existing: i32) -> *mut c_void;
        fn UpdateResourceW(
            update: *mut c_void,
            kind: *const u16,
            name: *const u16,
            language: u16,
            data: *const c_void,
            size: u32,
        ) -> i32;
        fn EndUpdateResourceW(update: *mut c_void, discard: i32) -> i32;
    }
    /// `MAKEINTRESOURCEW`.
    fn id(n: u16) -> *const u16 {
        usize::from(n) as *const u16
    }
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    /// `MAKELANGID(LANG_NEUTRAL, SUBLANG_NEUTRAL)`.
    const NEUTRAL: u16 = 0;

    let bytes =
        std::fs::read(ico).map_err(|e| format!("cannot read the icon `{}`: {e}", ico.display()))?;
    let images = parse_ico(&bytes).map_err(|e| format!("`{}`: {e}", ico.display()))?;
    let group = group_resource(&images, 1);
    let path: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let failed = |what: &str| {
        format!(
            "cannot write the icon into `{}` ({what}): {}",
            exe.display(),
            std::io::Error::last_os_error()
        )
    };
    // SAFETY: `path` is NUL-terminated; the handle is used only below and ended once.
    let update = unsafe { BeginUpdateResourceW(path.as_ptr(), 0) };
    if update.is_null() {
        return Err(failed("BeginUpdateResource"));
    }
    let mut ok = true;
    for (i, image) in images.iter().enumerate() {
        // SAFETY: the data is readable for its length for the call, which copies it.
        ok &= unsafe {
            UpdateResourceW(
                update,
                id(RT_ICON),
                id(1 + i as u16),
                NEUTRAL,
                image.data.as_ptr().cast(),
                image.data.len() as u32,
            )
        } != 0;
    }
    // SAFETY: as above.
    ok &= unsafe {
        UpdateResourceW(
            update,
            id(RT_GROUP_ICON),
            id(1),
            NEUTRAL,
            group.as_ptr().cast(),
            group.len() as u32,
        )
    } != 0;
    let error = (!ok).then(|| failed("UpdateResource"));
    // SAFETY: the handle from BeginUpdateResourceW; discarded when an update failed.
    if unsafe { EndUpdateResourceW(update, i32::from(!ok)) } == 0 {
        return Err(error.unwrap_or_else(|| failed("EndUpdateResource")));
    }
    error.map_or(Ok(()), Err)
}

/// Windows executables only: elsewhere there is nothing to write (see the module).
#[cfg(not(windows))]
pub fn embed(_exe: &Path, _ico: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An `.ico` of two images, as `make_store_art.py` and every icon editor write one.
    fn two_images() -> Vec<u8> {
        let images: [&[u8]; 2] = [b"\x89PNG sixteen", b"\x89PNG thirty-two, longer"];
        let mut out = vec![0, 0, 1, 0, 2, 0];
        let mut offset = 6 + 16 * images.len();
        for (size, data) in [16u8, 32].iter().zip(images) {
            out.extend_from_slice(&[*size, *size, 0, 0, 1, 0, 32, 0]);
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(offset as u32).to_le_bytes());
            offset += data.len();
        }
        for data in images {
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn an_ico_becomes_icon_resources_and_their_group() {
        let images = parse_ico(&two_images()).unwrap();
        assert_eq!(images.len(), 2);
        assert_eq!((images[1].width, images[1].bit_count), (32, 32));
        assert_eq!(images[1].data, b"\x89PNG thirty-two, longer");
        let group = group_resource(&images, 1);
        assert_eq!(group.len(), 6 + 14 * 2);
        assert_eq!(&group[..6], &[0, 0, 1, 0, 2, 0]);
        // The second entry: 32 by 32, its size, and resource id 2.
        assert_eq!(&group[20..24], &[32, 32, 0, 0]);
        assert_eq!(u32_at(&group, 28), Some(images[1].data.len() as u32));
        assert_eq!(u16_at(&group, 32), Some(2));
    }

    /// Into a copy of this test's own executable: the images end up in it, and it still runs.
    #[cfg(windows)]
    #[test]
    fn the_icon_goes_into_a_windows_executable() {
        let dir = std::env::temp_dir().join(format!("ackee_icon_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("game.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let ico = dir.join("game.ico");
        std::fs::write(&ico, two_images()).unwrap();
        embed(&exe, &ico).unwrap();
        let written = std::fs::read(&exe).unwrap();
        let find = |needle: &[u8]| written.windows(needle.len()).any(|w| w == needle);
        assert!(find(b"\x89PNG sixteen") && find(b"\x89PNG thirty-two, longer"));
        let listed = std::process::Command::new(&exe)
            .arg("--list")
            .output()
            .unwrap();
        assert!(listed.status.success(), "the executable still runs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_not_an_ico_is_refused() {
        assert!(parse_ico(b"\x89PNG not an icon").is_err());
        let mut short = two_images();
        short.truncate(40);
        assert!(parse_ico(&short).unwrap_err().contains("past its end"));
    }
}
