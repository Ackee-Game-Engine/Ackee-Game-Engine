//! Systems that join a schedule at run time (Phase 26): what a gameplay module's systems are to
//! the engine's schedule.
//!
//! The schedule is built when the app is, from Rust closures; a module is loaded later, and
//! reloaded while the game runs. The module's host puts its systems in the world's
//! [`ExternalSystems`] resource, each with its stage, its ordering and its access already
//! resolved to ids, and bumps its version; the schedule reads the resource at the start of each
//! stage and, when the version moved, takes its old external systems out and puts the new ones
//! in, in the order given, to be sorted and layered with its own.

use std::fmt;
use std::sync::Arc;

use crate::query::Access;
use crate::system::SystemWorld;
use crate::world::World;

/// The code of an external system.
#[derive(Clone)]
pub enum ExternalBody {
    /// Takes the whole world and runs alone.
    Exclusive(Arc<dyn Fn(&mut World) + Send + Sync>),
    /// Runs with a view limited to its access, beside systems it cannot see.
    Parallel(Arc<dyn Fn(&mut SystemWorld<'_>) + Send + Sync>),
}

impl fmt::Debug for ExternalBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exclusive(_) => "Exclusive",
            Self::Parallel(_) => "Parallel",
        })
    }
}

/// One system from outside the schedule.
#[derive(Clone, Debug)]
pub struct ExternalSystem {
    /// Its label, unique in its stage (`module.system`).
    pub label: String,
    /// The stage, by index: 0 pre-update, 1 fixed update, 2 update, 3 post-update.
    pub stage: usize,
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// Labels it runs after when the stage has them and nothing else orders it: where a
    /// module's systems go by default (after the stage's behaviours), which the host cannot
    /// check when the module loads before the schedule has its systems.
    pub default_after: Vec<String>,
    /// The schedule's own system it runs in place of (ADR 0156): that rule is switched off while
    /// this one is loaded, and this one takes its place in the order.
    pub replaces: Option<String>,
    /// What it touches, resolved against the world it runs in. Ignored for an exclusive body.
    pub access: Access,
    /// The names of what it touches, for the schedule's description.
    pub names: Vec<String>,
    pub body: ExternalBody,
}

/// The systems a schedule takes from outside itself. A world resource.
#[derive(Debug, Default)]
pub struct ExternalSystems {
    version: u64,
    systems: Vec<ExternalSystem>,
    /// The labels the schedule has of its own, by stage index, for refusing an ordering that
    /// names nothing.
    labels: [Vec<String>; 4],
}

impl ExternalSystems {
    /// Replaces every external system, which the schedule picks up at its next stage.
    pub fn set(&mut self, systems: Vec<ExternalSystem>) {
        self.systems = systems;
        self.version += 1;
    }

    /// Bumped by every [`set`](Self::set).
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn systems(&self) -> &[ExternalSystem] {
        &self.systems
    }

    /// Records the schedule's own labels in each stage (the schedule does this when it first
    /// sorts).
    pub fn set_labels(&mut self, stage: usize, labels: Vec<String>) {
        if let Some(slot) = self.labels.get_mut(stage) {
            *slot = labels;
        }
    }

    /// The schedule's own labels in `stage`. Empty until the schedule has recorded them.
    pub fn labels(&self, stage: usize) -> &[String] {
        self.labels.get(stage).map_or(&[], Vec::as_slice)
    }

    /// Whether the schedule has recorded its labels at all.
    pub fn knows_labels(&self) -> bool {
        self.labels.iter().any(|l| !l.is_empty())
    }
}
