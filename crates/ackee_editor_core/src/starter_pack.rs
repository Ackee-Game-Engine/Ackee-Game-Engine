//! The starter pack in the Library tab (Phase 91d): the engine's own CC0 props, materials,
//! effects and sounds (`samples/starter_assets`), listed from its catalogue (`pack.ron`) and
//! brought into a project's assets with everything they name.
//!
//! Nothing here touches the network: the pack is part of the engine. Bringing an item in copies
//! its file and, from every text file among them, each file it names that the pack has (a
//! prefab's models and materials, a material's textures, a prefab's effects), to the same place
//! under the project's asset directory, so the prefab works there as it does in the templates.
//! A file the project already has the same bytes of is left alone; one it has different bytes
//! of is not overwritten, and the result says which.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// What an item is, for the tab's filter and icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum PackKind {
    /// A prefab: placed in front of the camera once it is in.
    Prefab,
    /// A model: placed in front of the camera once it is in.
    Model,
    Material,
    /// A particle effect (a prefab with a `particles` section).
    Effect,
    Sound,
    Texture,
}

impl PackKind {
    pub const ALL: [Self; 6] = [
        Self::Prefab,
        Self::Model,
        Self::Material,
        Self::Effect,
        Self::Sound,
        Self::Texture,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Prefab => "Props",
            Self::Model => "Models",
            Self::Material => "Materials",
            Self::Effect => "Effects",
            Self::Sound => "Sounds",
            Self::Texture => "Textures",
        }
    }

    /// Whether the Library places it in the scene once it is in.
    pub fn placeable(self) -> bool {
        matches!(self, Self::Prefab | Self::Model | Self::Effect)
    }
}

/// One thing to bring into a project.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackItem {
    pub id: String,
    pub title: String,
    pub kind: PackKind,
    /// The file the Library places or opens, relative to the pack.
    pub path: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub description: String,
}

/// The pack's catalogue, `pack.ron`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StarterPack {
    pub name: String,
    pub licence: String,
    pub items: Vec<PackItem>,
    /// The pack's directory (not in the file).
    #[serde(skip)]
    pub dir: PathBuf,
}

/// Where the pack is in an engine checkout.
pub const PACK_DIR: &str = "samples/starter_assets";

impl StarterPack {
    /// Reads `pack.ron` in `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("pack.ron");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        let mut pack: Self =
            ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        pack.dir = dir.to_owned();
        Ok(pack)
    }

    /// The pack of the engine at `engine_root`.
    pub fn of_engine(engine_root: &Path) -> Result<Self, String> {
        Self::load(&engine_root.join(PACK_DIR))
    }

    pub fn item(&self, id: &str) -> Option<&PackItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// The items of a kind, in the catalogue's order, whose title, description or tags hold
    /// `text` (any case); every item of the kind for empty text.
    pub fn search(&self, kind: Option<PackKind>, text: &str) -> Vec<&PackItem> {
        let text = text.trim().to_lowercase();
        self.items
            .iter()
            .filter(|item| kind.is_none_or(|kind| item.kind == kind))
            .filter(|item| {
                text.is_empty()
                    || item.title.to_lowercase().contains(&text)
                    || item.description.to_lowercase().contains(&text)
                    || item.tags.iter().any(|tag| tag.contains(&text))
            })
            .collect()
    }

    /// Every file an item needs, relative to the pack, sorted: its own and, from every text
    /// file among them, the pack's files they name, followed as far as they go.
    pub fn files_of(&self, item: &PackItem) -> Vec<String> {
        let mut found = BTreeSet::new();
        let mut queue = vec![item.path.clone()];
        while let Some(path) = queue.pop() {
            if !self.dir.join(&path).is_file() || !found.insert(path.clone()) {
                continue;
            }
            if !path.ends_with(".ron") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(self.dir.join(&path)) else {
                continue;
            };
            for named in quoted(&text) {
                if self.dir.join(&named).is_file() && !found.contains(&named) {
                    queue.push(named);
                }
            }
        }
        found.into_iter().collect()
    }

    /// Copies an item's files into `asset_root`, at the same paths.
    pub fn bring_in(&self, item: &PackItem, asset_root: &Path) -> Result<BroughtIn, String> {
        let mut out = BroughtIn {
            path: asset_root.join(&item.path),
            ..Default::default()
        };
        for relative in self.files_of(item) {
            let from = self.dir.join(&relative);
            let to = asset_root.join(&relative);
            let bytes = std::fs::read(&from)
                .map_err(|e| format!("cannot read `{}`: {e}", from.display()))?;
            match std::fs::read(&to) {
                Ok(existing) if existing == bytes => out.already.push(relative),
                Ok(_) => out.kept.push(relative),
                Err(_) => {
                    if let Some(parent) = to.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    std::fs::write(&to, &bytes)
                        .map_err(|e| format!("cannot write `{}`: {e}", to.display()))?;
                    out.copied.push(relative);
                }
            }
        }
        Ok(out)
    }
}

/// What [`StarterPack::bring_in`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BroughtIn {
    /// The item's own file in the project.
    pub path: PathBuf,
    /// Files written.
    pub copied: Vec<String>,
    /// Files the project already had, byte for byte.
    pub already: Vec<String>,
    /// Files the project has different bytes of, left as they are.
    pub kept: Vec<String>,
}

impl BroughtIn {
    /// One line for the status bar.
    pub fn summary(&self, title: &str) -> String {
        let mut line = format!(
            "{title}: {} file{} copied",
            self.copied.len(),
            if self.copied.len() == 1 { "" } else { "s" }
        );
        if !self.already.is_empty() {
            line.push_str(&format!(", {} already there", self.already.len()));
        }
        if !self.kept.is_empty() {
            line.push_str(&format!(
                ", {} of yours kept ({})",
                self.kept.len(),
                self.kept.join(", ")
            ));
        }
        line
    }
}

/// The double-quoted strings in a RON text, unescaped enough for paths.
fn quoted(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else {
            break;
        };
        let value = &after[..end];
        if value.contains('/') || value.contains('.') {
            out.push(value.replace('\\', "/"));
        }
        rest = &after[end + 1..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> StarterPack {
        StarterPack::of_engine(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
    }

    #[test]
    fn the_engines_pack_reads_and_every_item_is_there() {
        let pack = pack();
        assert_eq!(pack.licence, "CC0-1.0");
        assert!(pack.items.len() >= 30, "{}", pack.items.len());
        let mut ids = BTreeSet::new();
        for item in &pack.items {
            assert!(ids.insert(&item.id), "{} twice", item.id);
            assert!(
                pack.dir.join(&item.path).is_file(),
                "{}: no {}",
                item.id,
                item.path
            );
        }
        for kind in [
            PackKind::Prefab,
            PackKind::Material,
            PackKind::Effect,
            PackKind::Sound,
        ] {
            assert!(!pack.search(Some(kind), "").is_empty(), "no {kind:?}");
        }
        assert_eq!(
            pack.search(None, "LICHEN").len(),
            2,
            "the boulder and granite"
        );
    }

    #[test]
    fn a_prefab_brings_its_models_materials_textures_and_effects() {
        let pack = pack();
        let files = pack.files_of(pack.item("campfire").unwrap());
        for needed in [
            "prefabs/campfire.ron",
            "models/campfire_logs.glb",
            "materials/bark.material.ron",
            "textures/bark_albedo.png",
            "textures/bark_normal.png",
            "effects/fire.ron",
        ] {
            assert!(files.iter().any(|f| f == needed), "{needed}: {files:?}");
        }
        assert!(!files.iter().any(|f| f.contains("crate")), "{files:?}");
    }

    /// The UI lesson's layout (`fps/hud.ui.ron`) reads and the designer would save it.
    #[test]
    fn the_shooters_hud_layout_has_no_problems() {
        let layout =
            ackee_scene::ui_layout::UiLayout::load(&pack().dir.join("fps/hud.ui.ron")).unwrap();
        assert_eq!(layout.problems(), Vec::<String>::new());
    }

    #[test]
    fn bringing_in_copies_once_and_keeps_what_the_project_changed() {
        let pack = pack();
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/ackee-test-scratch/starter_pack");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let crate_ = pack.item("crate").unwrap();
        let first = pack.bring_in(crate_, &root).unwrap();
        assert!(first.path.is_file());
        assert!(
            first.copied.contains(&"models/crate.glb".to_owned()),
            "{first:?}"
        );
        assert!(first.already.is_empty() && first.kept.is_empty());
        // The project changes the material; bringing the crate in again leaves it alone.
        std::fs::write(
            root.join("materials/wood.material.ron"),
            "(base_color: (1.0, 0.0, 0.0, 1.0))",
        )
        .unwrap();
        let again = pack.bring_in(crate_, &root).unwrap();
        assert!(again.copied.is_empty(), "{again:?}");
        assert_eq!(again.kept, ["materials/wood.material.ron"]);
        assert!(again.summary("Wooden crate").contains("1 of yours kept"));
    }
}
