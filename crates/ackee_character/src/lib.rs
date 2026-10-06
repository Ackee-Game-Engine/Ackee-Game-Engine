//! The character creator's headless core: a base human, the sliders that shape it, and the
//! bake that turns a recipe into a self-contained character.
//!
//! This is the half of the creator with no window in it. The editor's Character tab drives it:
//! it loads a [`pack::HumanPack`], shows the base's sliders, edits a
//! [`recipe::CharacterRecipe`] and calls [`bake::bake`], which writes a glTF and its side-cars.
//! Everything here is a library, so the editor, the command line, the pack's own generator and
//! the tests all go through the same code.
//!
//! # The shape of it
//!
//! - [`figure`] and [`surface`] build the base human's geometry; [`sliders`] and [`expression`]
//!   are the shapes that move it.
//! - [`base`] assembles those into a [`base::HumanBase`]: a skinned model whose morph targets
//!   are the sliders and the fifty-two expressions, and nothing else.
//! - [`recipe`] is what the creator saves; [`morph`] applies it; [`skin`], [`outfit`] and
//!   [`hair`] dress the result, and [`weave`] is the cloth the outfits are cut from.
//! - [`head`] cuts the head off the body and gives it a texture sheet of its own, because an
//!   atlas laid out for a whole body has a tenth of itself to spend on a face.
//! - [`arkit`] maps a base's own expressions onto the fifty-two ARKit names.
//! - [`makehuman`] builds a base and a pack out of MakeHuman's CC0 asset library.
//! - [`simplify`] makes the levels of detail, keeping skin weights and morph targets.
//! - [`pack`] is the content pack on disk and [`mod@bake`] is the button.
//!
//! # Free to ship
//!
//! Phase 20's rule is that a character can be shipped as well as made: no purchased packs and
//! nothing copyleft. Two things satisfy it here and both are CC0.
//!
//! [`figure`] and the modules around it **generate** a base out of arithmetic, which makes it
//! this repository's own. That base is what this crate's own tests use and what
//! `make_human_assets` falls back to, and it needs nothing on the disk.
//!
//! [`makehuman`] reads **MakeHuman's CC0 asset library** — the hm08 mesh, its target library,
//! its standard rig and skin weights, and the eyes, teeth, brows, lashes, painted skins and
//! clothes of its asset packs, every one of which was explicitly released as CC0 — and that is
//! what `content/humans` is built from. [`makehuman_import`] is the same idea for a base
//! somebody has as a plain OBJ and a directory of targets.
//!
//! MakeHuman's own application code is AGPL-3.0 and MPFB's is GPL. **None of either was read
//! and none was ported.** What [`makehuman`] implements is six file formats, from the data
//! files themselves and from the published description of each. Nothing here downloads
//! anything: `scripts/fetch-makehuman.ps1` and `scripts/fetch-makehuman.sh` do that, by hand
//! and into a directory the repository does not commit. Every bake writes a `LICENSES.md` that
//! says where each of its files came from.
//!
//! # Determinism
//!
//! "Bake character" must write the same bytes on every run and every machine, because that is
//! what makes a baked character something to commit. Nothing here reads the clock, draws from
//! a random source or starts a thread; every map is value noise from a fixed seed; every
//! iteration that reaches the output is over a slice or a [`std::collections::BTreeMap`],
//! never a hash map; and every sum of floats is in a fixed order. [`bake::bake`] is a pure
//! function of its arguments, and the tests hold it to that.

#![forbid(unsafe_code)]

pub mod ackhair;
pub mod arkit;
pub mod bake;
pub mod base;
pub mod expression;
pub mod figure;
pub mod hair;
pub mod head;
pub mod makehuman;
pub mod makehuman_import;
pub mod morph;
pub mod noise;
pub mod outfit;
pub mod pack;
pub mod proxy;
pub mod recipe;
pub mod simplify;
pub mod skin;
pub mod sliders;
pub mod surface;
pub mod weave;

pub use ackhair::Groom;
pub use arkit::{ArkitTable, ShapesSidecar};
pub use bake::{BakeOptions, BakedCharacter, bake};
pub use base::{BaseOptions, HumanBase, RegionWeights, SliderDesc};
pub use figure::Detail;
pub use outfit::{ClothRegion, ClothSidecar, Outfit, OutfitPiece};
pub use pack::{HumanPack, PackIndex, PackOptions};
pub use recipe::{CharacterRecipe, RecipeError};
pub use skin::{SkinPreset, SkinSettings};
pub use sliders::{Group, Region};
