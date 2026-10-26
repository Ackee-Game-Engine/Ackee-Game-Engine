//! Sprites drawn from cooked atlases (Phase 58d): a packaged game's pack holds
//! [`ackee_2d::atlas::INDEX_NAME`], which says where the cook put every packed image, and a
//! sprite, a tilemap's sheet or a 2D skeleton's slot that names one draws its region of a page
//! instead. A game run from loose files has no index and draws the images themselves, the same
//! texels at the same places.

use std::path::{Path, PathBuf};

use ackee_2d::atlas::{AtlasIndex, INDEX_NAME};
use ackee_ecs::World;

/// The whole of an image, as a region: what a loose image is drawn with.
pub const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// The atlas index of an asset directory, read once.
#[derive(Debug, Clone, Default)]
pub struct SpriteAtlases {
    root: PathBuf,
    index: AtlasIndex,
}

impl SpriteAtlases {
    /// Reads `root`'s index, or none when the directory has none (loose files).
    pub fn load(root: &Path) -> Self {
        let index = ackee_vfs::read_to_string(root.join(INDEX_NAME))
            .ok()
            .and_then(|text| match AtlasIndex::parse(&text) {
                Ok(index) => Some(index),
                Err(error) => {
                    ackee_core::log::error!(%error, "the sprite atlas index does not read");
                    None
                }
            })
            .unwrap_or_default();
        Self {
            root: root.to_owned(),
            index,
        }
    }

    pub fn index(&self) -> &AtlasIndex {
        &self.index
    }
}

/// Where an image a sprite names is drawn from.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteSource {
    /// The file to load: the image itself, or the atlas page it was packed onto.
    pub path: PathBuf,
    /// Its region of that file ([`WHOLE`] for the image itself).
    pub region: [f32; 4],
    /// Its size in texels, when the atlas says (a loose image's is read from the file).
    pub size: Option<[u32; 2]>,
}

/// An image's name as the pack names it: relative, with forward slashes.
fn pack_name(file: &str) -> String {
    let name = file.replace('\\', "/");
    name.trim_start_matches("./").to_owned()
}

/// Where `file` (relative to `asset_root`) is drawn from: its atlas page and region when the
/// cook packed it, or the file itself.
pub fn sprite_source(world: &mut World, asset_root: &Path, file: &str) -> SpriteSource {
    let fresh = world
        .resource::<SpriteAtlases>()
        .is_none_or(|atlases| atlases.root != asset_root);
    if fresh {
        world.insert_resource(SpriteAtlases::load(asset_root));
    }
    let atlases = world
        .resource::<SpriteAtlases>()
        .expect("inserted just now");
    match atlases.index.sprites.get(&pack_name(file)) {
        Some(packed) => SpriteSource {
            path: asset_root.join(&packed.page),
            region: packed.uv_rect,
            size: Some(packed.size),
        },
        None => SpriteSource {
            path: asset_root.join(file),
            region: WHOLE,
            size: None,
        },
    }
}

impl SpriteSource {
    /// The image's size in texels: the atlas's word for it, or the file's.
    pub fn texels(&self) -> Option<[u32; 2]> {
        self.size.or_else(|| {
            ackee_asset::load_image(&self.path)
                .ok()
                .map(|image| [image.width, image.height])
        })
    }
}
