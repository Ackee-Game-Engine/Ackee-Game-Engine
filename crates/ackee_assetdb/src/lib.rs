//! The asset database (Phase 73, ADR 0105).
//!
//! - [`id`]: asset ids, 128 bits, derived from the path until they are written down.
//! - [`meta`]: where an id, tags and a licence are kept -- a RON asset's `//@` header, or a
//!   `<file>.meta.ron` side-car -- and the header the cook strips before it packs a file.
//! - [`refs`]: the paths a text asset names, and rewriting them when assets move.
//! - [`registry`]: the index of every asset's type, tags, licence, dependencies and sizes,
//!   refreshed from the disk incrementally, with redirects and the size map.
//! - [`ops`]: renames and moves (with redirects), `fix-redirects` and `assign-ids` as plans.
//! - [`ddc`]: the cook's derived-data cache, local and shared.
//! - [`validate`]: reference checks and the `[assets]` rules.

pub mod ddc;
pub mod facts;
pub mod id;
pub mod meta;
pub mod ops;
pub mod refs;
pub mod registry;
pub mod validate;

pub use ddc::{CacheCounts, CacheKey, DerivedDataCache, KeyBuilder};
pub use id::{AssetId, content_hash};
pub use meta::{AssetMeta, keep_header, strip_header};
pub use ops::{FileChange, FixPlan, MovePlan};
pub use registry::{AssetRecord, Query, Redirect, Registry, Resolution, SizeNode};
pub use validate::{Problem, Rule};

/// Where a project keeps its registry index: `<project>/.ackee/assets/registry.ron`, which is
/// derived data and never committed.
pub fn index_path(project_dir: &std::path::Path) -> std::path::PathBuf {
    project_dir
        .join(".ackee")
        .join("assets")
        .join("registry.ron")
}
