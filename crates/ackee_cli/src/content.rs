//! `ackee pack`: makes a folder into a package of players' content, or checks one, by the rules a
//! game checks it by (ADR 0165).

use std::path::{Path, PathBuf};

use ackee_content::{Rules, check, hash, manifest, pack_folder};
use ackee_vfs::Pack;

use crate::parse;

/// `ackee pack <folder | file.ackpak> [--out file] [--rules file] [--assets dir]`.
pub(crate) fn cmd_pack(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &["--out", "--rules", "--assets"])?;
    let value = |flag: &str| {
        (parsed.options.iter().rev())
            .find(|(name, _)| name == flag)
            .and_then(|(_, value)| value.as_ref())
            .map(PathBuf::from)
    };
    let [from] = parsed.positional.as_slice() else {
        return Err("`ackee pack` takes a folder with a content.ron, or a package to check".into());
    };
    let rules = match value("--rules") {
        Some(path) => Rules::read(&path).map_err(|e| format!("`{}`: {e}", path.display()))?,
        None => Rules::default(),
    };
    let from = Path::new(from);
    // A folder's package is put in place once it is found sound, so a good one is never replaced by
    // one no game would use.
    let (file, out) = if from.is_dir() {
        let out = match value("--out") {
            Some(out) => out,
            // Beside the folder, by its name.
            None => {
                let whole =
                    (from.canonicalize()).map_err(|e| format!("`{}`: {e}", from.display()))?;
                let mut name = whole.file_name().unwrap_or_default().to_owned();
                name.push(".ackpak");
                whole.with_file_name(name)
            }
        };
        let mut made = std::ffi::OsString::from(".");
        made.push(out.file_name().ok_or("--out names no file")?);
        let made = out.with_file_name(made);
        pack_folder(from, &made).map_err(|e| e.to_string())?;
        (made, Some(out))
    } else {
        (from.to_owned(), None)
    };
    let pack = Pack::open(&file).map_err(|e| format!("`{}`: {e}", file.display()))?;
    let assets = value("--assets");
    // Without the game's files at hand, those it names are taken to be there.
    let has = |name: &str| (assets.as_ref()).is_none_or(|dir| dir.join(name).is_file());
    let problems = check(&pack, &rules, &has);
    if !problems.is_empty() {
        if out.is_some() {
            let _ = std::fs::remove_file(&file);
        }
        return Err(format!(
            "`{}` may not be used:\n  {}",
            from.display(),
            problems.join("\n  ")
        ));
    }
    let of = manifest(&pack).map_err(|e| e.to_string())?;
    let said = format!("{} ({:016x})", of.title, hash(&pack));
    drop(pack);
    let file = match out {
        Some(out) => {
            std::fs::rename(&file, &out).map_err(|e| format!("`{}`: {e}", out.display()))?;
            out
        }
        None => file,
    };
    println!("{}: {said}", file.display());
    Ok(())
}
