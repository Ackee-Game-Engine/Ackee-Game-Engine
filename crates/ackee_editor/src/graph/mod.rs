//! The graph editor: graph assets open in their own tabs, each with a canvas (nodes, wires,
//! comment boxes, pan and zoom, node search, and the debugger's breakpoints, paused node and
//! execution path) and a side panel (sections, variables, the selected node's pins and
//! settings, compile problems and references). Editing goes through
//! [`ackee_editor_core::graph_editor::GraphDocument`], so every change undoes.

mod canvas;
mod material;
mod panel;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use ackee_editor_core::Editor;
use ackee_editor_core::graph_editor::{GraphDocument, SearchHit};
use ackee_engine::graph::{Diagnostic, NodeId, NodeRegistry, PinDir, PinKind, PinRef, Section};

use crate::app::UiState;

/// How often the node registry is rebuilt while a graph tab is open (modules reload and
/// graph modules change underneath it).
const REGISTRY_REFRESH: Duration = Duration::from_secs(3);

/// The canvas camera: the canvas point at the view's top-left corner, and the zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub offset: egui::Vec2,
    pub zoom: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            offset: egui::vec2(-80.0, -80.0),
            zoom: 1.0,
        }
    }
}

/// What a drag on the canvas does.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Drag {
    /// Moving the selected nodes and comments.
    Items,
    /// A wire from a pin, to connect or to create a node.
    Wire {
        from: PinRef,
        dir: PinDir,
        kind: PinKind,
    },
    /// A selection rectangle from a canvas point.
    Select { start: egui::Pos2 },
    /// Resizing a comment box by its corner.
    ResizeComment(NodeId),
}

/// The node search popup.
#[derive(Debug, Clone)]
pub(crate) struct Search {
    pub query: String,
    /// Where a chosen node goes, on the canvas.
    pub canvas: egui::Pos2,
    /// Where the popup opens, on screen.
    pub screen: egui::Pos2,
    /// A wire the new node connects to.
    pub from: Option<(PinRef, PinDir, PinKind)>,
    /// The query the hits are for.
    pub hits_for: Option<String>,
    pub hits: Vec<SearchHit>,
    pub focus: bool,
    /// The starred node keys, read from the user file when the popup opens.
    pub favourites: Option<BTreeSet<String>>,
}

/// One open graph.
#[derive(Debug)]
pub struct GraphTab {
    pub id: u32,
    pub doc: GraphDocument,
    /// The event graph, function or macro on the canvas.
    pub section: Section,
    /// The component type the graph defines in the loaded game, when it has one.
    pub type_name: Option<String>,
    pub view: View,
    pub selection: BTreeSet<NodeId>,
    pub diagnostics: Vec<Diagnostic>,
    pub references: Vec<(Section, NodeId)>,
    /// The last result worth telling the user about.
    pub message: Option<Result<String, String>>,
    pub(crate) drag: Option<Drag>,
    pub(crate) search: Option<Search>,
    /// Text being edited in the panel, by field.
    pub(crate) buffers: HashMap<String, String>,
    /// A name being typed for a new item or a collapse, by purpose.
    pub(crate) naming: Option<(Naming, String)>,
    /// Where on the canvas the context menu opened.
    pub(crate) menu_at: egui::Pos2,
    /// Where the canvas was drawn last frame.
    pub(crate) rect: egui::Rect,
    /// Center the view on this node next frame.
    pub(crate) focus_node: Option<NodeId>,
    /// Whether the view was fitted to the section's nodes since it opened.
    pub(crate) framed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Naming {
    Variable,
    Function,
    Macro,
    EventGraph,
    Collapse,
    CollapseMacro,
    /// A variable a pin becomes.
    Promote(PinRef, PinDir),
    Rename(RenameKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenameKind {
    Variable,
    Function,
    Macro,
}

impl GraphTab {
    pub fn title(&self) -> String {
        let name = self
            .doc
            .path()
            .file_name()
            .map(|n| {
                // An animation or behaviour graph's suffix goes too, so its tab reads
                // `Locomotion`.
                n.to_string_lossy()
                    .replace(ackee_engine::graph::ANIMATION_GRAPH_EXTENSION, "")
                    .replace(
                        ackee_engine::graph::behaviour::BEHAVIOUR_GRAPH_EXTENSION,
                        "",
                    )
                    .replace(ackee_engine::graph::GRAPH_EXTENSION, "")
            })
            .unwrap_or_default();
        if self.doc.is_dirty() {
            format!("{name}*")
        } else {
            name
        }
    }

    /// Whether the node search popup is open.
    pub fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    /// Where the canvas was drawn last frame, in screen points.
    pub fn canvas_rect(&self) -> egui::Rect {
        self.rect
    }

    /// A canvas point in screen points, for the current view.
    pub fn to_screen(&self, canvas: [f32; 2]) -> egui::Pos2 {
        self.rect.min + (egui::vec2(canvas[0], canvas[1]) - self.view.offset) * self.view.zoom
    }

    pub(crate) fn report<T>(&mut self, result: Result<T, String>, done: &str) -> Option<T> {
        match result {
            Ok(value) => {
                self.message = Some(Ok(done.to_owned()));
                Some(value)
            }
            Err(error) => {
                self.message = Some(Err(error));
                None
            }
        }
    }

    /// Shows a section, keeping the selection only if it stays.
    pub fn open_section(&mut self, section: Section) {
        if self.section != section {
            self.section = section;
            self.selection.clear();
            self.view = View::default();
            self.framed = false;
            self.drag = None;
            self.search = None;
        }
    }
}

/// Every open graph, and the registry their nodes resolve against.
#[derive(Debug, Default)]
pub struct GraphTabs {
    next_id: u32,
    pub tabs: Vec<GraphTab>,
    registry: Option<(Instant, NodeRegistry)>,
    /// Nodes copied without a system clipboard (headless, or when pasting fails).
    pub(crate) clipboard: Option<String>,
}

impl GraphTabs {
    /// Opens a graph file in a tab (or finds the tab it's in) and returns the tab's id.
    pub fn open(&mut self, editor: &Editor, path: &Path) -> Result<u32, String> {
        let same = |other: &Path| {
            ackee_project::normalize(other).ok() == ackee_project::normalize(path).ok()
        };
        if let Some(tab) = self.tabs.iter().find(|t| same(t.doc.path())) {
            return Ok(tab.id);
        }
        let doc = GraphDocument::open(path)?;
        let asset = doc.asset();
        let section = asset
            .event_graphs
            .first()
            .map(|g| Section::EventGraph(g.name.clone()))
            .or_else(|| {
                asset
                    .functions
                    .first()
                    .map(|f| Section::Function(f.name.clone()))
            })
            .or_else(|| asset.macros.first().map(|m| Section::Macro(m.name.clone())))
            .unwrap_or(Section::Asset);
        self.next_id += 1;
        let id = self.next_id;
        self.tabs.push(GraphTab {
            id,
            type_name: editor.graph_type_name(path),
            doc,
            section,
            view: View::default(),
            selection: BTreeSet::new(),
            diagnostics: Vec::new(),
            references: Vec::new(),
            message: None,
            drag: None,
            search: None,
            buffers: HashMap::new(),
            naming: None,
            menu_at: egui::Pos2::ZERO,
            rect: egui::Rect::NOTHING,
            focus_node: None,
            framed: false,
        });
        self.registry = None;
        Ok(id)
    }

    pub fn tab(&self, id: u32) -> Option<&GraphTab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u32) -> Option<&mut GraphTab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn close(&mut self, id: u32) {
        self.tabs.retain(|t| t.id != id);
    }

    pub fn any_dirty(&self) -> bool {
        self.tabs.iter().any(|t| t.doc.is_dirty())
    }

    /// Rebuilds the registry on the next use.
    pub fn refresh_registry(&mut self) {
        self.registry = None;
    }

    fn registry(&mut self, editor: &Editor) -> &NodeRegistry {
        let stale = self
            .registry
            .as_ref()
            .is_none_or(|(built, _)| built.elapsed() > REGISTRY_REFRESH);
        if stale {
            self.registry = Some((Instant::now(), editor.graph_registry()));
        }
        &self.registry.as_ref().expect("just built").1
    }

    /// The open tab of the graph that defines the component type `type_name`.
    pub fn tab_of_type(&self, type_name: &str) -> Option<&GraphTab> {
        self.tabs.iter().find(|tab| {
            tab.type_name
                .as_deref()
                .is_some_and(|name| name == type_name || name.rsplit('.').next() == Some(type_name))
        })
    }

    /// What an open graph calls one of its nodes, for panels that list nodes by id. `None`
    /// when the graph isn't open in a tab, or the node is gone.
    pub(crate) fn node_title(
        &mut self,
        editor: &Editor,
        type_name: &str,
        section: &Section,
        node: NodeId,
    ) -> Option<String> {
        self.tab_of_type(type_name)?;
        let registry = self.registry(editor).clone();
        let tab = self.tab_of_type(type_name)?;
        tab.doc
            .resolve(&registry, section, node)
            .map(|def| def.title.clone())
    }

    /// Saves a tab's graph, and compiles it so its problems are current; the running game
    /// reloads graph modules that change on disk.
    pub fn save(&mut self, editor: &Editor, id: u32) -> Result<(), String> {
        let tab = self.tab_mut(id).ok_or("the graph is closed")?;
        tab.doc.save()?;
        tab.message = Some(Ok("Saved".into()));
        self.registry = None;
        let registry = self.registry(editor).clone();
        if let Some(tab) = self.tab_mut(id) {
            tab.diagnostics = tab.doc.compile(&registry);
        }
        Ok(())
    }

    /// Compiles every open graph, for the problems panel.
    pub fn compile_all(&mut self, editor: &Editor) {
        let registry = self.registry(editor).clone();
        for tab in &mut self.tabs {
            tab.diagnostics = tab.doc.compile(&registry);
        }
    }
}

/// Draws a graph tab.
pub fn show(ui: &mut egui::Ui, editor: &mut Editor, state: &mut UiState, id: u32) {
    let graphs = &mut state.graphs;
    let registry = graphs.registry(editor).clone();
    let mut clipboard = graphs.clipboard.take();
    let Some(tab) = graphs.tab_mut(id) else {
        ui.label("This graph was closed.");
        return;
    };
    egui::Panel::left(egui::Id::new(("graph panel", id)))
        .resizable(true)
        .default_size(270.0)
        .show(ui, |ui| panel::show(ui, editor, tab, &registry));
    canvas::show(ui, editor, tab, &registry, &mut clipboard);
    state.graphs.clipboard = clipboard;
}
