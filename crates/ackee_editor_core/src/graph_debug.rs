//! Debugging graph components in play-in-editor: breakpoints (kept in the project's user
//! file, not in the graph assets), which instances to debug, and applying them to the play
//! world's graph instances. The editor pauses play when a graph stops, steps it, and reads
//! pin values through [`Editor`](crate::Editor).
//!
//! The user file is `<project>/.ackee/user.ron`; it is per user and belongs in `.gitignore`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_engine::ScriptHost;
use ackee_engine::ecs::{Entity, World};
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

/// The editor's per-user project file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserFile {
    #[serde(default)]
    pub graph_breakpoints: Vec<GraphBreakpoint>,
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
    /// Debug only this entity's graph components (all of them when `None`).
    pub instance: Option<Entity>,
}

impl GraphDebug {
    /// Turns the debugger on for every graph instance the filter includes, with the
    /// breakpoints of its type, and off for the others (unless one is paused).
    pub fn apply(&self, world: &mut World) {
        world.resource_scope::<ScriptHost, _>(|world, host| {
            for (entity, type_name) in host.graph_components(world) {
                let included = self.instance.is_none_or(|only| only == entity);
                let breakpoints: Vec<(Section, NodeId)> = self
                    .breakpoints
                    .iter()
                    .filter(|b| b.graph == type_name)
                    .map(|b| (b.section.to_section(), NodeId(b.node)))
                    .collect();
                host.with_graph_instance(world, entity, &type_name, |_, instance| {
                    if included {
                        let debugger = instance.debugger_mut();
                        debugger.clear_breakpoints();
                        for (section, node) in breakpoints {
                            debugger.set_breakpoint(section, node, true);
                        }
                    } else if instance.debugger().is_some_and(|d| !d.is_paused()) {
                        instance.stop_debugging();
                    }
                });
            }
        });
    }
}
