//! Debugging graph components in play-in-editor: breakpoints (kept in the project's user
//! file, not in the graph assets), which instances to debug, and applying them to the play
//! world's graph instances. The editor pauses play when a graph stops, steps it, and reads
//! pin values through [`Editor`](crate::Editor).
//!
//! The user file is `<project>/.ackee/user.ron`; it is per user and belongs in `.gitignore`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ackee_engine::ScriptHost;
use ackee_engine::ecs::{Entity, World};
use ackee_engine::graph::vm::{BreakHandler, Breakpoint, Condition, HitCount, StepMode, SyncStop};
use ackee_engine::graph::{NodeId, Section};
use serde::{Deserialize, Serialize};

/// A section of a graph asset, as the user file stores it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum GraphSection {
    EventGraph(String),
    Function(String),
    Macro(String),
}

impl GraphSection {
    pub fn to_section(&self) -> Section {
        match self {
            Self::EventGraph(name) => Section::EventGraph(name.clone()),
            Self::Function(name) => Section::Function(name.clone()),
            Self::Macro(name) => Section::Macro(name.clone()),
        }
    }

    pub fn from_section(section: &Section) -> Option<Self> {
        match section {
            Section::EventGraph(name) => Some(Self::EventGraph(name.clone())),
            Section::Function(name) => Some(Self::Function(name.clone())),
            Section::Macro(name) => Some(Self::Macro(name.clone())),
            _ => None,
        }
    }
}

/// A breakpoint on a node of a graph component type.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GraphBreakpoint {
    /// The graph component type, qualified (`demo_graph.PlayerController`).
    pub graph: String,
    pub section: GraphSection,
    pub node: u32,
}

/// Which hits of a breakpoint stop, as the user file keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphHitCount {
    /// Only the `n`th hit.
    Equals(u64),
    /// The `n`th and every one after.
    AtLeast(u64),
    /// Every `n`th.
    MultipleOf(u64),
}

impl From<GraphHitCount> for HitCount {
    fn from(count: GraphHitCount) -> Self {
        match count {
            GraphHitCount::Equals(n) => Self::Equals(n),
            GraphHitCount::AtLeast(n) => Self::AtLeast(n),
            GraphHitCount::MultipleOf(n) => Self::MultipleOf(n),
        }
    }
}

/// A breakpoint's condition and hit count (Phase 38d).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakpointOptions {
    /// An expression over pins and variables ([`Condition`]); the breakpoint stops only
    /// while it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_count: Option<GraphHitCount>,
}

impl BreakpointOptions {
    pub fn is_empty(&self) -> bool {
        self.condition.is_none() && self.hit_count.is_none()
    }

    /// The VM's breakpoint; a condition that doesn't parse is refused.
    pub fn to_breakpoint(&self) -> Result<Breakpoint, String> {
        Ok(Breakpoint {
            condition: self
                .condition
                .as_deref()
                .map(Condition::parse)
                .transpose()?,
            hit_count: self.hit_count.map(HitCount::from),
            hits: 0,
        })
    }
}

/// A data breakpoint: the graph writing a variable of a graph component type stops it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GraphDataBreakpoint {
    /// The graph component type, qualified.
    pub graph: String,
    pub variable: String,
}

/// A stop in a run its caller waited on (a graph function called from C++ or Rust): the
/// run went on, and this is what it was when it stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct HeldStop {
    pub entity: Entity,
    pub graph: String,
    pub stop: SyncStop,
}

/// How many held stops are kept.
pub const HELD_STOPS: usize = 32;

/// A place in a graph to go back to: a section and the view of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphBookmark {
    pub name: String,
    /// The graph file, relative to the project, with forward slashes.
    pub graph: String,
    pub section: GraphSection,
    /// The canvas point at the view's top-left corner, and the zoom.
    pub offset: [f32; 2],
    pub zoom: f32,
}

/// The editor's per-user project file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserFile {
    #[serde(default)]
    pub graph_breakpoints: Vec<GraphBreakpoint>,
    /// Conditions and hit counts of breakpoints that have them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_breakpoint_options: Vec<(GraphBreakpoint, BreakpointOptions)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_data_breakpoints: Vec<GraphDataBreakpoint>,
    /// The debugger's watch expressions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_watches: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graph_bookmarks: Vec<GraphBookmark>,
    /// Node keys starred in the graph editor's node search, listed first there.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub palette_favourites: BTreeSet<String>,
    /// The graph tabs open when the editor last closed, relative to the project, so they
    /// open again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_graphs: Vec<String>,
    /// What each scene hides and locks in the scene view, by the scene's path in the project.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub scenes: std::collections::BTreeMap<String, crate::level_tools::SceneViewState>,
}

impl UserFile {
    pub const PATH: &str = ".ackee/user.ron";

    pub fn path(project: &Path) -> PathBuf {
        project.join(Self::PATH)
    }

    /// The project's user file, or an empty one if it is missing or unreadable.
    pub fn load(project: &Path) -> Self {
        std::fs::read_to_string(Self::path(project))
            .ok()
            .and_then(|text| ron::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Changes the project's user file on disk, keeping what else it holds.
    pub fn update(project: &Path, change: impl FnOnce(&mut Self)) -> Result<(), String> {
        let mut file = Self::load(project);
        let before = file.clone();
        change(&mut file);
        if file == before {
            return Ok(());
        }
        file.save(project)
    }

    pub fn save(&self, project: &Path) -> Result<(), String> {
        let path = Self::path(project);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
        }
        let text = ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        std::fs::write(&path, text + "\n")
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
    }
}

/// What the editor debugs.
#[derive(Debug, Clone, Default)]
pub struct GraphDebug {
    pub breakpoints: BTreeSet<GraphBreakpoint>,
    pub options: BTreeMap<GraphBreakpoint, BreakpointOptions>,
    pub data: BTreeSet<GraphDataBreakpoint>,
    /// Adding up each node's time (the Profiler tab).
    pub profiling: bool,
    /// Debug only this entity's graph components (all of them when `None`).
    pub instance: Option<Entity>,
    /// Stops in runs whose caller waited, newest last.
    pub held: Arc<Mutex<Vec<HeldStop>>>,
}

impl GraphDebug {
    /// Whether anything asks for graph instances to be debugged.
    pub fn is_active(&self) -> bool {
        !self.breakpoints.is_empty()
            || !self.data.is_empty()
            || self.profiling
            || self.instance.is_some()
    }

    /// Turns the debugger on for every graph instance the filter includes, with the
    /// breakpoints of its type (a breakpoint that hasn't changed keeps its hit count), data
    /// breakpoints, profiling and a handler for stops its callers wait through; and off for
    /// the others (unless one is paused).
    pub fn apply(&self, world: &mut World) {
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for (entity, type_name) in host.graph_components(world) {
                let included = self.instance.is_none_or(|only| only == entity);
                let breakpoints: Vec<(Section, NodeId, Breakpoint)> = self
                    .breakpoints
                    .iter()
                    .filter(|b| b.graph == type_name)
                    .map(|b| {
                        let breakpoint = self
                            .options
                            .get(b)
                            .and_then(|o| o.to_breakpoint().ok())
                            .unwrap_or_default();
                        (b.section.to_section(), NodeId(b.node), breakpoint)
                    })
                    .collect();
                let data: Vec<&str> = self
                    .data
                    .iter()
                    .filter(|d| d.graph == type_name)
                    .map(|d| d.variable.as_str())
                    .collect();
                host.with_graph_instance(world, entity, &type_name, |program, instance| {
                    if !included {
                        if instance.debugger().is_some_and(|d| !d.is_paused()) {
                            instance.stop_debugging();
                        }
                        return;
                    }
                    let debugger = instance.debugger_mut();
                    let wanted: BTreeSet<(Section, NodeId)> = breakpoints
                        .iter()
                        .map(|(s, n, _)| (s.clone(), *n))
                        .collect();
                    let stale: Vec<(Section, NodeId)> = debugger
                        .breakpoints()
                        .filter(|key| !wanted.contains(key))
                        .cloned()
                        .collect();
                    for (section, node) in stale {
                        debugger.set_breakpoint(section, node, false);
                    }
                    for (section, node, breakpoint) in breakpoints {
                        debugger.set_breakpoint_with(section, node, breakpoint);
                    }
                    let slots: BTreeSet<usize> = data
                        .iter()
                        .filter_map(|name| ackee_engine::graph::vm::variable_slot(program, name))
                        .collect();
                    let old: Vec<usize> = debugger.data_breakpoints().collect();
                    for slot in old {
                        debugger.set_data_breakpoint(slot, slots.contains(&slot));
                    }
                    for slot in slots {
                        debugger.set_data_breakpoint(slot, true);
                    }
                    debugger.set_profiling(self.profiling);
                    if debugger.break_handler().is_none() {
                        let held = Arc::clone(&self.held);
                        let graph = type_name.clone();
                        debugger.set_break_handler(Some(BreakHandler(Arc::new(move |stop| {
                            if let Ok(mut held) = held.lock() {
                                if held.len() == HELD_STOPS {
                                    held.remove(0);
                                }
                                held.push(HeldStop {
                                    entity,
                                    graph: graph.clone(),
                                    stop: stop.clone(),
                                });
                            }
                            StepMode::Continue
                        }))));
                    }
                });
            }
        });
    }
}
