//! Reading MakeHuman's CC0 asset library: the hm08 base mesh, its target library, its rig and
//! the proxy-fitted parts that dress it.
//!
//! # What this is, and what it is not
//!
//! MakeHuman's **assets** — the hm08 mesh, the 1,477 morph targets, the standard rigs, the
//! eyes, teeth, brows, lashes, hair and clothes of the system pack, and the community skin and
//! face-unit packs — were released as CC0 in September 2020, and that is what this repository
//! now ships a processed subset of. MakeHuman's **application code** is AGPL-3.0 and MPFB's is
//! GPL: none of either was read and none was ported, here or anywhere else in this crate.
//!
//! Every format below was implemented from the data files and from the published description of
//! the format, and the modules say which sentence of it they are implementing. The whole of it
//! is six plain-text formats and two JSON ones:
//!
//! - [`obj`] — Wavefront OBJ, with its groups kept.
//! - [`target`] — `<vertex> <dx> <dy> <dz>` a line, gzipped or not.
//! - [`proxy`] — `.mhclo`, which ties a part's vertices to the base's.
//! - [`material`] — `.mhmat`.
//! - [`rig`] — `rig.*.json` and `weights.*.json`, and the vertex-group table they are measured
//!   against.
//! - [`build`] — what all of that adds up to: a [`crate::base::HumanBase`] and the pack around
//!   it.
//!
//! # Where the files are
//!
//! Nowhere, in a checkout. [`Library::at`] points at a directory somebody has unpacked the five
//! CC0 packs and MPFB's data directory into — `scripts/fetch-makehuman.ps1` and
//! `scripts/fetch-makehuman.sh` do exactly that, into `target/makehuman-src/`, and download
//! nothing else. What this repository commits is the *processed* subset in `content/humans`,
//! and that is what the engine, the samples and the tests load. Nothing here runs unless the
//! library is on the disk, and every test in this module works on text written in the test.

pub mod build;
pub mod material;
pub mod obj;
pub mod proxy;
pub mod rig;
pub mod target;

use std::path::{Path, PathBuf};

pub use build::Library;

/// What can go wrong reading MakeHuman's files.
#[derive(Debug, Clone, PartialEq)]
pub enum MakeHumanError {
    Io {
        path: PathBuf,
        message: String,
    },
    Json {
        path: PathBuf,
        message: String,
    },
    Obj {
        line: usize,
        message: String,
    },
    Target {
        path: String,
        line: usize,
        message: String,
    },
    Mhclo {
        path: String,
        line: usize,
        message: String,
    },
    Rig {
        message: String,
    },
    /// The library is not where it was said to be.
    Missing {
        path: PathBuf,
    },
    /// A mesh with no faces at all.
    Empty,
}

impl std::fmt::Display for MakeHumanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, message } => write!(f, "cannot read `{}`: {message}", path.display()),
            Self::Json { path, message } => write!(f, "`{}`: {message}", path.display()),
            Self::Obj { line, message } => write!(f, "the OBJ's line {line}: {message}"),
            Self::Target {
                path,
                line,
                message,
            }
            | Self::Mhclo {
                path,
                line,
                message,
            } => write!(f, "`{path}` line {line}: {message}"),
            Self::Rig { message } => write!(f, "the rig: {message}"),
            Self::Missing { path } => write!(
                f,
                "`{}` is not there: run `scripts/fetch-makehuman.ps1` (or the `.sh`) to fetch \
                 MakeHuman's CC0 library, which this repository does not commit",
                path.display()
            ),
            Self::Empty => write!(f, "the mesh has no faces"),
        }
    }
}

impl std::error::Error for MakeHumanError {}

/// Reads a file, naming it in the error.
pub(crate) fn read_to_string(path: &Path) -> Result<String, MakeHumanError> {
    std::fs::read_to_string(path).map_err(|error| MakeHumanError::Io {
        path: path.to_owned(),
        message: error.to_string(),
    })
}
