//! The packs a packaged game mounts, in layers (Phase 44a).
//!
//! A game is not always one pack. `game.toml` names its packs in order -- the base, the chunks
//! `ackee package --chunk` split off, the patches `ackee package --patch` wrote since -- and
//! then, when they are present:
//!
//! - **DLC**: every `*.ackpak` in the game's `dlc/` directory, in name order, so a store that
//!   drops a DLC pack there has it in the game on the next start;
//! - **mods**: the packs the player's load order names, `<user data>/<game>/mods/load_order.txt`,
//!   one file name a line relative to that directory (`#` starts a comment), in that order.
//!
//! All of them are mounted at one content root through `ackee_vfs`'s priority mounts, each over
//! the ones before it: a patch's file replaces the base's and a patch's removal hides it, a mod
//! overrides exactly the files it contains. Mounts are process-wide; a pack mounted for one
//! world only stays rejected (ADR 0021), since every world of a process shares the asset cache.
//! A base or patch pack that is missing stops the game -- it would be another game -- while a
//! DLC or mod pack that cannot be read is left out with a warning.

use std::path::{Path, PathBuf};

use crate::game_file::GameFileGame;

/// The directory beside `game.toml` whose packs are DLC.
pub const DLC_DIR: &str = "dlc";
/// The directory in the player's data directory that holds mod packs and their load order.
pub const MODS_DIR: &str = "mods";
/// The player's mod load order, in [`MODS_DIR`].
pub const LOAD_ORDER_FILE: &str = "load_order.txt";

/// Where a layer came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    /// Named by `game.toml`: the base, a chunk or a patch.
    Game,
    Dlc,
    Mod,
}

/// One pack to mount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub path: PathBuf,
    pub kind: LayerKind,
}

/// The packs to mount, first to last (later ones override earlier ones), and what was left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Layers {
    pub layers: Vec<Layer>,
    /// DLC and mod packs named or found but not there, and why.
    pub warnings: Vec<String>,
}

impl Layers {
    /// The directory every layer is mounted at: the first pack's path without its extension.
    pub fn root(&self) -> Option<PathBuf> {
        self.layers
            .first()
            .map(|layer| layer.path.with_extension(""))
    }
}

/// The player's mod directory for the game called `name`: beside its saves.
pub fn user_mods_dir(name: &str) -> Option<PathBuf> {
    crate::user_dirs::user_save_dir(name)
        .and_then(|saves| saves.parent().map(|dir| dir.join(MODS_DIR)))
}

/// The pack names a load order lists, in order.
pub fn parse_load_order(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The layers of the game whose `game.toml` is in `base` and says `game`, with mods from
/// `mods_dir` (none when `None`). Fails when a pack `game.toml` names is missing.
pub fn content_layers(
    base: &Path,
    game: &GameFileGame,
    mods_dir: Option<&Path>,
) -> Result<Layers, String> {
    let mut out = Layers::default();
    for name in game.pack.iter().chain(&game.packs) {
        let path = base.join(name);
        if !path.is_file() {
            return Err(format!("the game's pack `{}` is missing", path.display()));
        }
        out.layers.push(Layer {
            path,
            kind: LayerKind::Game,
        });
    }
    if out.layers.is_empty() {
        return Ok(out);
    }
    let mut dlc: Vec<PathBuf> = std::fs::read_dir(base.join(DLC_DIR))
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_file() && path.extension().is_some_and(|e| e == "ackpak"))
                .collect()
        })
        .unwrap_or_default();
    dlc.sort();
    out.layers.extend(dlc.into_iter().map(|path| Layer {
        path,
        kind: LayerKind::Dlc,
    }));
    if let Some(mods) = mods_dir
        && let Ok(text) = std::fs::read_to_string(mods.join(LOAD_ORDER_FILE))
    {
        for name in parse_load_order(&text) {
            let path = mods.join(&name);
            let inside = Path::new(&name)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
            if !inside {
                out.warnings
                    .push(format!("mod `{name}` is not a file in {}", mods.display()));
            } else if !path.is_file() {
                out.warnings.push(format!(
                    "mod `{name}` is in the load order but not in {}",
                    mods.display()
                ));
            } else {
                out.layers.push(Layer {
                    path,
                    kind: LayerKind::Mod,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(pack: Option<&str>, packs: &[&str]) -> GameFileGame {
        let mut game: GameFileGame = toml::from_str("name = \"g\"\nscene = \"level.ron\"").unwrap();
        game.pack = pack.map(str::to_owned);
        game.packs = packs.iter().map(|p| (*p).to_owned()).collect();
        game
    }

    #[test]
    fn the_layers_are_the_game_its_dlc_and_the_players_mods_in_that_order() {
        let dir = std::env::temp_dir().join(format!("ackee_layers_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mods = dir.join("user/mods");
        std::fs::create_dir_all(dir.join("dlc")).unwrap();
        std::fs::create_dir_all(&mods).unwrap();
        for file in ["g.ackpak", "g_music.ackpak", "g_patch1.ackpak"] {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        for file in [
            "dlc/b_islands.ackpak",
            "dlc/a_skins.ackpak",
            "dlc/readme.txt",
        ] {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        std::fs::write(mods.join("hats.ackpak"), b"").unwrap();
        std::fs::write(mods.join("grass.ackpak"), b"").unwrap();
        std::fs::write(
            mods.join(LOAD_ORDER_FILE),
            "# mine\ngrass.ackpak\nhats.ackpak  # last wins\nmissing.ackpak\n../escape.ackpak\n",
        )
        .unwrap();
        let layers = content_layers(
            &dir,
            &game(Some("g.ackpak"), &["g_music.ackpak", "g_patch1.ackpak"]),
            Some(&mods),
        )
        .unwrap();
        let names: Vec<(String, LayerKind)> = layers
            .layers
            .iter()
            .map(|l| {
                (
                    l.path.file_name().unwrap().to_string_lossy().into_owned(),
                    l.kind,
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("g.ackpak".to_owned(), LayerKind::Game),
                ("g_music.ackpak".to_owned(), LayerKind::Game),
                ("g_patch1.ackpak".to_owned(), LayerKind::Game),
                ("a_skins.ackpak".to_owned(), LayerKind::Dlc),
                ("b_islands.ackpak".to_owned(), LayerKind::Dlc),
                ("grass.ackpak".to_owned(), LayerKind::Mod),
                ("hats.ackpak".to_owned(), LayerKind::Mod),
            ]
        );
        assert_eq!(layers.root(), Some(dir.join("g")));
        assert_eq!(layers.warnings.len(), 2, "{:?}", layers.warnings);
        // A missing pack the game names is an error, not a warning.
        assert!(content_layers(&dir, &game(Some("g.ackpak"), &["gone.ackpak"]), None).is_err());
        // Without a pack, nothing is layered: the files beside game.toml are the game.
        assert!(
            content_layers(&dir, &game(None, &[]), Some(&mods))
                .unwrap()
                .layers
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
