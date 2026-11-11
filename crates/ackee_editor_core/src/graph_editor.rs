//! Editing graph assets without a user interface: a [`GraphDocument`] is one open
//! `*.graph.ron` with its own undo history (of [`Edit::Graph`]s), and every change the graph
//! editor makes goes through it: nodes, wires, pin values and settings, reroutes, comment
//! boxes, copy and paste as RON, collapsing a selection into a function, variables,
//! functions and event graphs, the events a component declares and the structs and enums a
//! `Types` asset declares, references, compiling, and searching the node registry.
//!
//! An animation graph (`*.animgraph.ron`) is the same document with pose pins, which join
//! pose pins only, and state machines, whose states and transitions are edited through the
//! same undo history as everything else.
//!
//! Operations that need to know what a node is take the [`NodeRegistry`] of the loaded game
//! (`ScriptHost::graph_registry`); the graph's own variables, functions and macros come from
//! the document itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ackee_engine::graph::compile::implicit_conversion;
use ackee_engine::graph::{
    CatalogEntry, Comment, Diagnostic, EnumDecl, EventDecl, EventGraph, FieldDecl, Function,
    GraphAsset, GraphBody, GraphContext, GraphKind, Link, Local, Macro, Node, NodeDef, NodeId,
    NodeKind, NodeRegistry, Param, PinDir, PinKind, PinRef, PinType, PropertyLiteral, Section,
    State, StateMachine, StructDecl, Transition, TypeExpr, Variable, is_identifier,
};
use serde::{Deserialize, Serialize};

use crate::history::{Edit, History};

/// An open graph asset.
#[derive(Debug)]
pub struct GraphDocument {
    path: PathBuf,
    asset: GraphAsset,
    history: History,
    saved_state: u64,
}

/// What a reference search looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    Variable(String),
    /// A function or custom event of the graph.
    Function(String),
    Macro(String),
    /// Nodes whose key is exactly this (`native.log`, `call.Keypad.check_code`).
    Key(String),
}

/// A node from the registry's catalog that matched a search.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    pub entry: CatalogEntry,
    /// Higher is better.
    pub score: i32,
}

/// Nodes, links and comments copied as text.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Clipboard {
    nodes: Vec<Node>,
    links: Vec<Link>,
    comments: Vec<Comment>,
}

pub(crate) fn body<'a>(
    asset: &'a GraphAsset,
    section: &Section,
) -> Result<&'a dyn GraphBody, String> {
    let found: Option<&dyn GraphBody> = match section {
        Section::EventGraph(name) => asset.event_graph(name).map(|b| b as &dyn GraphBody),
        Section::Function(name) => asset.function(name).map(|b| b as &dyn GraphBody),
        Section::Macro(name) => asset.macro_def(name).map(|b| b as &dyn GraphBody),
        _ => None,
    };
    found.ok_or_else(|| format!("the graph has no {}", section_name(section)))
}

pub(crate) fn body_mut<'a>(
    asset: &'a mut GraphAsset,
    section: &Section,
) -> Result<&'a mut dyn GraphBody, String> {
    let found: Option<&mut dyn GraphBody> = match section {
        Section::EventGraph(name) => asset
            .event_graphs
            .iter_mut()
            .find(|b| &b.name == name)
            .map(|b| b as &mut dyn GraphBody),
        Section::Function(name) => asset
            .functions
            .iter_mut()
            .find(|b| &b.name == name)
            .map(|b| b as &mut dyn GraphBody),
        Section::Macro(name) => asset
            .macros
            .iter_mut()
            .find(|b| &b.name == name)
            .map(|b| b as &mut dyn GraphBody),
        _ => None,
    };
    found.ok_or_else(|| format!("the graph has no {}", section_name(section)))
}

/// How a section reads in messages: "event graph `EventGraph`".
pub fn section_name(section: &Section) -> String {
    match section {
        Section::EventGraph(name) => format!("event graph `{name}`"),
        Section::Function(name) => format!("function `{name}`"),
        Section::Macro(name) => format!("macro `{name}`"),
        Section::Variable(name) => format!("variable `{name}`"),
        Section::StateMachine(name) => format!("state machine `{name}`"),
        Section::Asset => "asset".into(),
    }
}

/// Whether a value of pin kind `from` (an output) can feed pin kind `to` (an input).
pub fn pins_connect(from: &PinKind, to: &PinKind) -> bool {
    match (from, to) {
        (PinKind::Exec, PinKind::Exec) => true,
        (PinKind::Exec, _) | (_, PinKind::Exec) => false,
        // A pose is a handle into the animator's arena, so it converts to nothing and a
        // wildcard can't take one either.
        (PinKind::Pose, PinKind::Pose) => true,
        (PinKind::Pose, _) | (_, PinKind::Pose) => false,
        (PinKind::Wildcard(_), _) | (_, PinKind::Wildcard(_)) => true,
        (PinKind::Value(a), PinKind::Value(b)) => a == b || implicit_conversion(a, b),
    }
}

/// A fuzzy match of `query` in `text`: every query character in order, scoring runs of
/// adjacent characters and word starts. `None` when some character is missing.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query.is_empty() {
        return Some(0);
    }
    let chars: Vec<char> = text.chars().collect();
    let mut score = 0;
    let mut at = 0;
    let mut previous: Option<usize> = None;
    for wanted in query {
        let found =
            (at..chars.len()).find(|&i| chars[i].to_lowercase().eq(std::iter::once(wanted)))?;
        score += 1;
        if previous.is_some_and(|p| p + 1 == found) {
            score += 5;
        }
        let word_start = found == 0
            || !chars[found - 1].is_alphanumeric()
            || (chars[found].is_uppercase() && chars[found - 1].is_lowercase());
        if word_start {
            score += 3;
        }
        previous = Some(found);
        at = found + 1;
    }
    Some(score * 10 - i32::try_from(chars.len()).unwrap_or(i32::MAX).min(200))
}

fn unique_name(taken: &BTreeSet<String>, base: &str) -> String {
    if !taken.contains(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|name| !taken.contains(name))
        .expect("some suffix is free")
}

impl GraphDocument {
    /// Opens a graph file.
    pub fn open(path: &Path) -> Result<Self, String> {
        let asset = GraphAsset::load(path).map_err(|e| e.to_string())?;
        Ok(Self::with_asset(path, asset))
    }

    /// A document for an asset that isn't saved yet.
    pub fn with_asset(path: &Path, asset: GraphAsset) -> Self {
        let history = History::default();
        let saved_state = history.state_id();
        Self {
            path: path.to_owned(),
            asset,
            history,
            saved_state,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn asset(&self) -> &GraphAsset {
        &self.asset
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn is_dirty(&self) -> bool {
        self.history.state_id() != self.saved_state
    }

    /// Writes the asset in its canonical form.
    pub fn save(&mut self) -> Result<(), String> {
        self.asset.save(&self.path).map_err(|e| e.to_string())?;
        self.saved_state = self.history.state_id();
        Ok(())
    }

    /// Ends a drag: the next change starts a new undo step.
    pub fn end_interaction(&mut self) {
        self.history.seal();
    }

    pub fn undo(&mut self) -> bool {
        self.step(History::undo)
    }

    pub fn redo(&mut self) -> bool {
        self.step(History::redo)
    }

    fn step(&mut self, pick: fn(&mut History) -> Option<Edit>) -> bool {
        match pick(&mut self.history) {
            Some(Edit::Graph { after, .. }) => {
                self.asset = *after;
                true
            }
            _ => false,
        }
    }

    /// Changes a copy of the asset and records it as one undo step (merged with the last
    /// one while `merge_key` matches). Nothing is recorded if `change` fails or changes
    /// nothing.
    pub fn edit<T>(
        &mut self,
        label: &str,
        merge_key: Option<&str>,
        change: impl FnOnce(&mut GraphAsset) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut after = self.asset.clone();
        let result = change(&mut after)?;
        if after != self.asset {
            let before = std::mem::replace(&mut self.asset, after.clone());
            self.history.push(
                Edit::Graph {
                    path: self.path.clone(),
                    before: Box::new(before),
                    after: Box::new(after),
                },
                label,
                merge_key.map(str::to_owned),
            );
        }
        Ok(result)
    }

    // ----- Reading -----------------------------------------------------------------------

    /// What a node is, according to the registry and this graph.
    pub fn resolve(
        &self,
        registry: &NodeRegistry,
        section: &Section,
        node: NodeId,
    ) -> Option<NodeDef> {
        let node = body(&self.asset, section).ok()?.node(node)?;
        registry
            .resolve(node, &GraphContext::new(&self.asset, section))
            .ok()
    }

    /// Every problem the compiler finds, errors first.
    pub fn compile(&self, registry: &NodeRegistry) -> Vec<Diagnostic> {
        let mut diagnostics = self.asset.compile(registry).diagnostics;
        diagnostics.sort_by_key(|d| !d.is_error());
        diagnostics
    }

    /// Nodes that use a variable, function, macro or node key.
    pub fn find_references(&self, reference: &Reference) -> Vec<(Section, NodeId)> {
        let keys: Vec<String> = match reference {
            Reference::Variable(name) => {
                vec![format!("self.get.{name}"), format!("self.set.{name}")]
            }
            Reference::Function(name) => vec![format!("self.call.{name}")],
            Reference::Macro(name) => vec![format!("self.macro.{name}")],
            Reference::Key(key) => vec![key.clone()],
        };
        let mut found = Vec::new();
        for (section, body) in self.asset.bodies() {
            for node in body.nodes() {
                let by_setting = match reference {
                    Reference::Variable(name) => {
                        node.key == "event.RepNotify"
                            && node.settings.get("variable")
                                == Some(&PropertyLiteral::Text(name.clone()))
                    }
                    _ => false,
                };
                if by_setting || keys.contains(&node.key) {
                    found.push((section.clone(), node.id));
                }
            }
        }
        found
    }

    /// Nodes the registry offers for `section`, best matches of `query` first. With a pin
    /// to connect (the kind of a dragged wire's pin, and which way it points), only nodes
    /// with a pin that connects to it.
    pub fn search(
        &self,
        registry: &NodeRegistry,
        section: &Section,
        query: &str,
        connect_to: Option<(PinDir, &PinKind)>,
    ) -> Vec<SearchHit> {
        let ctx = GraphContext::new(&self.asset, section);
        let mut hits: Vec<SearchHit> = registry
            .catalog(&ctx)
            .into_iter()
            .filter_map(|entry| {
                let score = [
                    fuzzy_score(query, &entry.title).map(|s| s + 20),
                    fuzzy_score(query, &entry.key),
                    fuzzy_score(query, &format!("{} {}", entry.category, entry.title)),
                ]
                .into_iter()
                .flatten()
                .max()?;
                if let Some((dir, kind)) = connect_to {
                    let mut node = Node::new(NodeId(0), entry.key.clone(), [0.0, 0.0]);
                    node.settings.clone_from(&entry.settings);
                    let def = registry.resolve(&node, &ctx).ok()?;
                    compatible_pin(&def, dir, kind)?;
                }
                Some(SearchHit { entry, score })
            })
            .collect();
        hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.entry.key.cmp(&b.entry.key)));
        hits
    }

    // ----- Nodes and wires ---------------------------------------------------------------

    /// Adds a node and returns its id.
    pub fn add_node(
        &mut self,
        section: &Section,
        key: &str,
        pos: [f32; 2],
        settings: BTreeMap<String, PropertyLiteral>,
    ) -> Result<NodeId, String> {
        self.edit("Add Node", None, |asset| {
            let body = body_mut(asset, section)?;
            let id = body.next_id();
            let mut node = Node::new(id, key, pos);
            node.settings = settings;
            body.nodes_mut().push(node);
            Ok(id)
        })
    }

    /// Removes nodes and comments (and the wires of the nodes).
    pub fn remove(&mut self, section: &Section, ids: &[NodeId]) -> Result<(), String> {
        self.edit("Delete", None, |asset| {
            let body = body_mut(asset, section)?;
            for &id in ids {
                body.remove_node(id);
                body.comments_mut().retain(|c| c.id != id);
            }
            Ok(())
        })
    }

    /// Moves nodes and comments; consecutive moves of a drag are one undo step.
    pub fn move_items(
        &mut self,
        section: &Section,
        ids: &[NodeId],
        delta: [f32; 2],
    ) -> Result<(), String> {
        self.edit("Move", Some("move"), |asset| {
            let body = body_mut(asset, section)?;
            for node in body.nodes_mut().iter_mut().filter(|n| ids.contains(&n.id)) {
                node.pos = [node.pos[0] + delta[0], node.pos[1] + delta[1]];
            }
            for comment in body
                .comments_mut()
                .iter_mut()
                .filter(|c| ids.contains(&c.id))
            {
                comment.pos = [comment.pos[0] + delta[0], comment.pos[1] + delta[1]];
            }
            Ok(())
        })
    }

    /// Wires two pins (in either order). A value input and an execution output hold one
    /// wire, so connecting replaces theirs; a value input's literal is dropped.
    pub fn connect(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        a: PinRef,
        b: PinRef,
    ) -> Result<(), String> {
        let link = self.checked_link(registry, section, a, b)?;
        self.edit("Connect", None, |asset| {
            add_link(body_mut(asset, section)?, link, registry, section)
        })
    }

    fn checked_link(
        &self,
        registry: &NodeRegistry,
        section: &Section,
        a: PinRef,
        b: PinRef,
    ) -> Result<(Link, bool), String> {
        // Pins are named per direction (a Set node has an input and an output `Value`), so
        // look at both and take the pair that runs from an output to an input.
        let pins_of = |pin: &PinRef| {
            let def = self
                .resolve(registry, section, pin.node())
                .ok_or_else(|| format!("node {} is unknown", pin.node()))?;
            let mut pins: Vec<_> = def
                .pins
                .iter()
                .filter(|p| p.name == pin.pin())
                .cloned()
                .collect();
            // A field of a struct output (`Value.x`), wired whether or not the pin is split.
            if pins.is_empty()
                && let Some((_, _, ty)) = def.split_output(pin.pin())
            {
                pins.push(ackee_engine::graph::PinDef::output(pin.pin(), ty));
            }
            // A field of a split struct input (Phase 38c).
            if let Some((_, _, ty)) = def.split_input(pin.pin())
                && let Some((whole, _)) = pin.pin().split_once('.')
                && body(self.asset(), section)
                    .ok()
                    .and_then(|b| b.node(pin.node()))
                    .is_some_and(|n| n.split_inputs.contains(whole))
            {
                pins.push(ackee_engine::graph::PinDef::input(pin.pin(), ty));
            }
            if pins.is_empty() {
                return Err(format!("`{}` has no pin `{}`", def.title, pin.pin()));
            }
            Ok(pins)
        };
        let (pas, pbs) = (pins_of(&a)?, pins_of(&b)?);
        if a.node() == b.node() {
            return Err("a node can't be wired to itself".into());
        }
        let pick = |from: &[ackee_engine::graph::PinDef], to: &[ackee_engine::graph::PinDef]| {
            let out = from.iter().find(|p| p.dir == PinDir::Out)?;
            let input = to.iter().find(|p| p.dir == PinDir::In)?;
            Some((out.clone(), input.clone()))
        };
        let (from, to, from_pin, to_pin) = if let Some((fp, tp)) = pick(&pas, &pbs) {
            (a, b, fp, tp)
        } else if let Some((fp, tp)) = pick(&pbs, &pas) {
            (b, a, fp, tp)
        } else {
            return Err("wires go from an output to an input".into());
        };
        // A material graph's values are one to four floats, and any width wires to any: the
        // material compiler widens a scalar and keeps a vector's leading components.
        let material_values = self.asset().is_material()
            && [&from_pin.kind, &to_pin.kind].iter().all(|kind| {
                matches!(
                    kind,
                    PinKind::Value(
                        ackee_engine::reflect::TypeDesc::F32
                            | ackee_engine::reflect::TypeDesc::Vec2
                            | ackee_engine::reflect::TypeDesc::Vec3
                            | ackee_engine::reflect::TypeDesc::Vec4
                    )
                )
            });
        if !material_values && !pins_connect(&from_pin.kind, &to_pin.kind) {
            return Err(format!(
                "`{}` ({}) can't connect to `{}` ({})",
                from_pin.name, from_pin.kind, to_pin.name, to_pin.kind
            ));
        }
        if body(self.asset(), section)
            .ok()
            .and_then(|b| b.node(to.node()))
            .is_some_and(|n| n.split_inputs.contains(to.pin()))
        {
            return Err(format!(
                "`{}` is split: wire one of its fields instead",
                to.pin()
            ));
        }
        Ok((Link::new(from, to), from_pin.kind.is_exec()))
    }

    /// Removes every wire at a pin.
    pub fn disconnect(&mut self, section: &Section, pin: &PinRef) -> Result<(), String> {
        self.edit("Disconnect", None, |asset| {
            body_mut(asset, section)?
                .links_mut()
                .retain(|l| &l.from != pin && &l.to != pin);
            Ok(())
        })
    }

    /// Removes one wire.
    pub fn remove_link(&mut self, section: &Section, link: &Link) -> Result<(), String> {
        self.edit("Disconnect", None, |asset| {
            body_mut(asset, section)?.links_mut().retain(|l| l != link);
            Ok(())
        })
    }

    /// Adds a node and wires it to the pin `from` (an input or output, as `dir` says)
    /// through the new node's first pin that connects.
    #[allow(clippy::too_many_arguments)]
    pub fn add_connected_node(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        from: &PinRef,
        dir: PinDir,
        key: &str,
        settings: BTreeMap<String, PropertyLiteral>,
        pos: [f32; 2],
    ) -> Result<NodeId, String> {
        let def = self
            .resolve(registry, section, from.node())
            .ok_or("the wire's node is unknown")?;
        let pin = pin_def(&def, from.pin(), dir)
            .ok_or("the wire's pin is unknown")?
            .clone();
        self.edit("Add Node", None, |asset| {
            let ctx_asset = asset.clone();
            let body = body_mut(asset, section)?;
            let id = body.next_id();
            let mut node = Node::new(id, key, pos);
            node.settings = settings;
            let new_def = registry
                .resolve(&node, &GraphContext::new(&ctx_asset, section))
                .map_err(|e| format!("`{key}`: {e:?}"))?;
            let target = compatible_pin(&new_def, pin.dir, &pin.kind)
                .ok_or_else(|| format!("`{}` has no pin that connects", new_def.title))?;
            body.nodes_mut().push(node);
            let link = match pin.dir {
                PinDir::Out => Link::new(from.clone(), PinRef::new(id, target)),
                PinDir::In => Link::new(PinRef::new(id, target), from.clone()),
            };
            add_link(body, (link, pin.kind.is_exec()), registry, section)?;
            Ok(id)
        })
    }

    /// Sets (or clears, with `None`) the value of an unconnected input pin.
    pub fn set_pin_value(
        &mut self,
        section: &Section,
        node: NodeId,
        pin: &str,
        value: Option<PropertyLiteral>,
    ) -> Result<(), String> {
        let key = format!("pin {node} {pin}");
        self.edit("Set Pin Value", Some(&key), |asset| {
            let node = body_mut(asset, section)?
                .node_mut(node)
                .ok_or("no such node")?;
            match value {
                Some(value) => {
                    node.pins.insert(pin.to_owned(), value);
                }
                None => {
                    node.pins.remove(pin);
                }
            }
            Ok(())
        })
    }

    /// Names a custom event node and gives it parameters (its `name` and `params` settings, as
    /// the file writes them): what the graph panel's Name and Parameters fields do, so a
    /// designer never writes the settings' text.
    pub fn set_custom_event(
        &mut self,
        section: &Section,
        node: NodeId,
        name: &str,
        params: &[FieldDecl],
    ) -> Result<(), String> {
        if !is_identifier(name) {
            return Err(format!("`{name}` may only use letters, digits and `_`"));
        }
        check_fields(params, "parameter")?;
        let key = format!("custom event {node}");
        self.edit("Edit Custom Event", Some(&key), |asset| {
            let node = body_mut(asset, section)?
                .node_mut(node)
                .ok_or("no such node")?;
            if node.key != "event.Custom" {
                return Err("the node is not a custom event".into());
            }
            node.settings
                .insert("name".into(), PropertyLiteral::Text(name.to_owned()));
            if params.is_empty() {
                node.settings.remove("params");
            } else {
                node.settings.insert(
                    "params".into(),
                    PropertyLiteral::List(
                        params
                            .iter()
                            .map(|p| {
                                PropertyLiteral::Map(BTreeMap::from([
                                    ("name".to_owned(), PropertyLiteral::Text(p.name.clone())),
                                    ("type".to_owned(), PropertyLiteral::Text(p.ty.to_string())),
                                ]))
                            })
                            .collect(),
                    ),
                );
            }
            Ok(())
        })
    }

    /// A custom event node's name and parameters, read back from its settings.
    pub fn custom_event(
        &self,
        section: &Section,
        node: NodeId,
    ) -> Option<(String, Vec<FieldDecl>)> {
        let node = body(&self.asset, section).ok()?.node(node)?;
        if node.key != "event.Custom" {
            return None;
        }
        let name = match node.settings.get("name") {
            Some(PropertyLiteral::Text(name)) => name.clone(),
            _ => String::new(),
        };
        let params = match node.settings.get("params") {
            Some(PropertyLiteral::List(items)) => items
                .iter()
                .filter_map(|item| {
                    let PropertyLiteral::Map(entries) = item else {
                        return None;
                    };
                    let (Some(PropertyLiteral::Text(name)), Some(PropertyLiteral::Text(ty))) =
                        (entries.get("name"), entries.get("type"))
                    else {
                        return None;
                    };
                    Some(FieldDecl::new(name, TypeExpr::parse(ty).ok()?))
                })
                .collect(),
            _ => Vec::new(),
        };
        Some((name, params))
    }

    /// Sets (or clears) a node setting, such as a Sequence's `outputs`.
    pub fn set_setting(
        &mut self,
        section: &Section,
        node: NodeId,
        setting: &str,
        value: Option<PropertyLiteral>,
    ) -> Result<(), String> {
        let key = format!("setting {node} {setting}");
        self.edit("Set Node Setting", Some(&key), |asset| {
            let node = body_mut(asset, section)?
                .node_mut(node)
                .ok_or("no such node")?;
            match value {
                Some(value) => {
                    node.settings.insert(setting.to_owned(), value);
                }
                None => {
                    node.settings.remove(setting);
                }
            }
            Ok(())
        })
    }

    /// Sets a node's note.
    pub fn set_node_comment(
        &mut self,
        section: &Section,
        node: NodeId,
        comment: Option<String>,
    ) -> Result<(), String> {
        self.edit("Set Node Comment", Some("node comment"), |asset| {
            body_mut(asset, section)?
                .node_mut(node)
                .ok_or("no such node")?
                .comment = comment;
            Ok(())
        })
    }

    /// Splits a wire with a reroute node at `pos`.
    pub fn insert_reroute(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        link: &Link,
        pos: [f32; 2],
    ) -> Result<NodeId, String> {
        let exec = self
            .resolve(registry, section, link.from.node())
            .and_then(|def| pin_def(&def, link.from.pin(), PinDir::Out).map(|p| p.kind.is_exec()))
            .ok_or("the wire's source is unknown")?;
        self.edit("Add Reroute", None, |asset| {
            let body = body_mut(asset, section)?;
            let index = body
                .links()
                .iter()
                .position(|l| l == link)
                .ok_or("no such wire")?;
            let id = body.next_id();
            let mut node = Node::new(id, "flow.Reroute", pos);
            if exec {
                node.settings
                    .insert("exec".into(), PropertyLiteral::Bool(true));
            }
            body.nodes_mut().push(node);
            let links = body.links_mut();
            let old = links.remove(index);
            links.push(Link::new(old.from, PinRef::new(id, "In")));
            links.push(Link::new(PinRef::new(id, "Out"), old.to));
            Ok(id)
        })
    }

    // ----- Comment boxes -----------------------------------------------------------------

    pub fn add_comment_box(
        &mut self,
        section: &Section,
        pos: [f32; 2],
        size: [f32; 2],
        text: &str,
    ) -> Result<NodeId, String> {
        self.edit("Add Comment", None, |asset| {
            let body = body_mut(asset, section)?;
            let id = body.next_id();
            body.comments_mut().push(Comment {
                id,
                pos,
                size,
                text: text.to_owned(),
                color: None,
            });
            Ok(id)
        })
    }

    /// A comment box around nodes, with a margin.
    pub fn comment_selection(
        &mut self,
        section: &Section,
        ids: &[NodeId],
        text: &str,
    ) -> Result<NodeId, String> {
        let body = body(&self.asset, section)?;
        let positions: Vec<[f32; 2]> = body
            .nodes()
            .iter()
            .filter(|n| ids.contains(&n.id))
            .map(|n| n.pos)
            .collect();
        if positions.is_empty() {
            return Err("select nodes to comment".into());
        }
        let min = positions
            .iter()
            .fold([f32::MAX; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        let max = positions
            .iter()
            .fold([f32::MIN; 2], |m, p| [m[0].max(p[0]), m[1].max(p[1])]);
        const MARGIN: f32 = 60.0;
        const NODE: [f32; 2] = [220.0, 120.0];
        self.add_comment_box(
            section,
            [min[0] - MARGIN, min[1] - MARGIN],
            [
                max[0] - min[0] + NODE[0] + 2.0 * MARGIN,
                max[1] - min[1] + NODE[1] + 2.0 * MARGIN,
            ],
            text,
        )
    }

    pub fn update_comment_box(
        &mut self,
        section: &Section,
        id: NodeId,
        change: impl FnOnce(&mut Comment),
    ) -> Result<(), String> {
        let key = format!("comment {id}");
        self.edit("Edit Comment", Some(&key), |asset| {
            let comment = body_mut(asset, section)?
                .comments_mut()
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or("no such comment")?;
            change(comment);
            Ok(())
        })
    }

    // ----- Copy and paste ----------------------------------------------------------------

    /// The selected nodes and comments, with the wires between them, as RON text.
    pub fn copy(&self, section: &Section, ids: &[NodeId]) -> Result<String, String> {
        let body = body(&self.asset, section)?;
        let clipboard = Clipboard {
            nodes: body
                .nodes()
                .iter()
                .filter(|n| ids.contains(&n.id))
                .cloned()
                .collect(),
            links: body
                .links()
                .iter()
                .filter(|l| ids.contains(&l.from.node()) && ids.contains(&l.to.node()))
                .cloned()
                .collect(),
            comments: body
                .comments()
                .iter()
                .filter(|c| ids.contains(&c.id))
                .cloned()
                .collect(),
        };
        if clipboard.nodes.is_empty() && clipboard.comments.is_empty() {
            return Err("nothing selected".into());
        }
        ron::ser::to_string_pretty(&clipboard, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }

    /// Pastes copied text with its top-left corner at `at`, with fresh ids. Returns the new
    /// nodes' and comments' ids.
    pub fn paste(
        &mut self,
        section: &Section,
        text: &str,
        at: [f32; 2],
    ) -> Result<Vec<NodeId>, String> {
        self.paste_as("Paste", section, text, at)
    }

    /// [`Self::paste`], recorded under `label`.
    pub(crate) fn paste_as(
        &mut self,
        label: &str,
        section: &Section,
        text: &str,
        at: [f32; 2],
    ) -> Result<Vec<NodeId>, String> {
        let clipboard: Clipboard =
            ron::from_str(text).map_err(|e| format!("the clipboard holds no graph nodes: {e}"))?;
        self.edit(label, None, |asset| {
            let body = body_mut(asset, section)?;
            let origin = clipboard
                .nodes
                .iter()
                .map(|n| n.pos)
                .chain(clipboard.comments.iter().map(|c| c.pos))
                .fold([f32::MAX; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
            let offset = [at[0] - origin[0], at[1] - origin[1]];
            let mut ids = BTreeMap::new();
            let mut added = Vec::new();
            for mut node in clipboard.nodes {
                let id = body.next_id();
                ids.insert(node.id, id);
                node.id = id;
                node.pos = [node.pos[0] + offset[0], node.pos[1] + offset[1]];
                added.push(id);
                body.nodes_mut().push(node);
            }
            for mut comment in clipboard.comments {
                comment.id = body.next_id();
                comment.pos = [comment.pos[0] + offset[0], comment.pos[1] + offset[1]];
                added.push(comment.id);
                body.comments_mut().push(comment);
            }
            for link in clipboard.links {
                if let (Some(&from), Some(&to)) =
                    (ids.get(&link.from.node()), ids.get(&link.to.node()))
                {
                    body.links_mut().push(Link::new(
                        PinRef::new(from, link.from.pin()),
                        PinRef::new(to, link.to.pin()),
                    ));
                }
            }
            Ok(added)
        })
    }

    // ----- Collapsing into a function ----------------------------------------------------

    /// Moves the selected nodes into a new function `name` and puts a call to it in their
    /// place. Wires crossing the selection become the function's inputs and outputs: at most
    /// one execution wire in and one out, and a value input or output for each outside pin
    /// feeding the selection and each selected pin read outside. A selection without
    /// execution wires becomes a pure function.
    pub fn collapse_to_function(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        ids: &[NodeId],
        name: &str,
    ) -> Result<NodeId, String> {
        self.collapse(registry, section, ids, name, false)
    }

    /// Moves the selected nodes into a new macro `name` and puts the macro in their place
    /// (Phase 38a). As [`GraphDocument::collapse_to_function`], except that a macro may wait,
    /// and its execution wires become pins named `exec` and `then`.
    pub fn collapse_to_macro(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        ids: &[NodeId],
        name: &str,
    ) -> Result<NodeId, String> {
        self.collapse(registry, section, ids, name, true)
    }

    fn collapse(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        ids: &[NodeId],
        name: &str,
        into_macro: bool,
    ) -> Result<NodeId, String> {
        if !matches!(section, Section::EventGraph(_) | Section::Function(_)) {
            return Err("only event graphs and functions can be collapsed".into());
        }
        if !ackee_engine::graph::is_identifier(name)
            || self.asset.function(name).is_some()
            || self.asset.macro_def(name).is_some()
        {
            return Err(format!("`{name}` isn't a free function name"));
        }
        let source = body(&self.asset, section)?;
        let selected: BTreeSet<NodeId> = ids
            .iter()
            .copied()
            .filter(|id| source.node(*id).is_some())
            .collect();
        if selected.is_empty() {
            return Err("select nodes to collapse".into());
        }
        let mut defs = BTreeMap::new();
        for id in source.nodes().iter().map(|n| n.id) {
            if let Some(def) = self.resolve(registry, section, id) {
                defs.insert(id, def);
            }
        }
        for id in &selected {
            let def = defs
                .get(id)
                .ok_or_else(|| format!("node {id} is unknown"))?;
            match def.kind {
                NodeKind::Entry => {
                    return Err(format!("`{}` can't move into a function", def.title));
                }
                NodeKind::Latent if !into_macro => {
                    return Err(format!("`{}` waits, and functions can't", def.title));
                }
                _ => {}
            }
        }
        let pin_kind = |pin: &PinRef, dir: PinDir| {
            defs.get(&pin.node())
                .and_then(|d| pin_def(d, pin.pin(), dir))
                .map(|p| p.kind.clone())
        };
        let inside = |pin: &PinRef| selected.contains(&pin.node());
        let links = source.links().to_vec();
        let crossing_in: Vec<&Link> = links
            .iter()
            .filter(|l| !inside(&l.from) && inside(&l.to))
            .collect();
        let crossing_out: Vec<&Link> = links
            .iter()
            .filter(|l| inside(&l.from) && !inside(&l.to))
            .collect();
        let is_exec = |link: &Link| pin_kind(&link.from, PinDir::Out).is_some_and(|k| k.is_exec());

        let exec_in: BTreeSet<&PinRef> = crossing_in
            .iter()
            .filter(|l| is_exec(l))
            .map(|l| &l.to)
            .collect();
        let exec_out: BTreeSet<&PinRef> = crossing_out
            .iter()
            .filter(|l| is_exec(l))
            .map(|l| &l.from)
            .collect();
        if exec_in.len() > 1 {
            return Err("the selection has more than one execution wire in".into());
        }
        if exec_out.len() > 1 {
            return Err("the selection has more than one execution wire out".into());
        }
        let value_type = |a: &PinRef, b: &PinRef| -> Result<PinType, String> {
            for (pin, dir) in [(a, PinDir::Out), (b, PinDir::In)] {
                match pin_kind(pin, dir) {
                    Some(PinKind::Value(ty)) => {
                        return Ok(PinType::Value(TypeExpr::from_desc(&ty)));
                    }
                    // A pose crosses the boundary as a pose: the new function takes or
                    // returns one, which only an animation graph's functions may.
                    Some(PinKind::Pose) => return Ok(PinType::Pose),
                    _ => {}
                }
            }
            Err(format!(
                "the type of the wire into `{}` isn't known; connect a typed pin first",
                b.pin()
            ))
        };
        // One input per outside pin that feeds the selection (a macro's execution pins keep
        // their names free).
        let mut taken: BTreeSet<String> = if into_macro {
            BTreeSet::from(["exec".to_owned(), "then".to_owned()])
        } else {
            BTreeSet::new()
        };
        let mut inputs: Vec<(PinRef, Param)> = Vec::new();
        for link in crossing_in.iter().filter(|l| !is_exec(l)) {
            if inputs.iter().any(|(from, _)| from == &link.from) {
                continue;
            }
            let param = unique_name(&taken, link.to.pin());
            taken.insert(param.clone());
            inputs.push((
                link.from.clone(),
                Param::new(param, value_type(&link.from, &link.to)?),
            ));
        }
        // One output per selected pin read outside.
        let mut taken: BTreeSet<String> = if into_macro {
            BTreeSet::from(["exec".to_owned(), "then".to_owned()])
        } else {
            BTreeSet::new()
        };
        let mut outputs: Vec<(PinRef, Param)> = Vec::new();
        for link in crossing_out.iter().filter(|l| !is_exec(l)) {
            if outputs.iter().any(|(from, _)| from == &link.from) {
                continue;
            }
            let param = unique_name(&taken, link.from.pin());
            taken.insert(param.clone());
            outputs.push((
                link.from.clone(),
                Param::new(param, value_type(&link.from, &link.to)?),
            ));
        }
        let has_exec = selected
            .iter()
            .any(|id| defs[id].pins.iter().any(|p| p.kind.is_exec()));
        if has_exec && exec_out.is_empty() && !outputs.is_empty() {
            return Err("the selection's outputs need an execution wire out to be returned".into());
        }

        let nodes: Vec<Node> = source
            .nodes()
            .iter()
            .filter(|n| selected.contains(&n.id))
            .cloned()
            .collect();
        let min = nodes.iter().fold([f32::MAX; 2], |m, n| {
            [m[0].min(n.pos[0]), m[1].min(n.pos[1])]
        });
        let max = nodes.iter().fold([f32::MIN; 2], |m, n| {
            [m[0].max(n.pos[0]), m[1].max(n.pos[1])]
        });
        let highest = selected.iter().map(|id| id.0).max().unwrap_or(0);
        let entry = NodeId(highest + 1);
        let ret = NodeId(highest + 2);
        let inner_links: Vec<Link> = links
            .iter()
            .filter(|l| inside(&l.from) && inside(&l.to))
            .cloned()
            .collect();
        if into_macro {
            let mut def = Macro {
                name: name.to_owned(),
                ..Macro::default()
            };
            if !exec_in.is_empty() {
                def.inputs.push(Param::new("exec", PinType::Exec));
            }
            def.inputs.extend(inputs.iter().map(|(_, p)| p.clone()));
            if !exec_out.is_empty() {
                def.outputs.push(Param::new("then", PinType::Exec));
            }
            def.outputs.extend(outputs.iter().map(|(_, p)| p.clone()));
            def.nodes = nodes;
            def.nodes
                .push(Node::new(entry, "macro.Entry", [min[0] - 300.0, min[1]]));
            def.nodes
                .push(Node::new(ret, "macro.Exit", [max[0] + 300.0, min[1]]));
            def.links = inner_links;
            if let Some(target) = exec_in.first() {
                def.links
                    .push(Link::new(PinRef::new(entry, "exec"), (*target).clone()));
            }
            if let Some(source_pin) = exec_out.first() {
                def.links
                    .push(Link::new((*source_pin).clone(), PinRef::new(ret, "then")));
            }
            for (outside, param) in &inputs {
                for link in crossing_in.iter().filter(|l| &l.from == outside) {
                    def.links
                        .push(Link::new(PinRef::new(entry, &param.name), link.to.clone()));
                }
            }
            for (inner, param) in &outputs {
                def.links
                    .push(Link::new(inner.clone(), PinRef::new(ret, &param.name)));
            }
            let key = format!("self.macro.{name}");
            return self.edit("Collapse to Macro", None, |asset| {
                asset.macros.push(def);
                let body = body_mut(asset, section)?;
                let call = body.next_id();
                body.links_mut()
                    .retain(|l| !inside(&l.from) && !inside(&l.to));
                body.nodes_mut().retain(|n| !selected.contains(&n.id));
                body.nodes_mut().push(Node::new(
                    call,
                    key.as_str(),
                    [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
                ));
                let links = body.links_mut();
                for link in crossing_in.iter().filter(|l| is_exec(l)) {
                    links.push(Link::new(link.from.clone(), PinRef::new(call, "exec")));
                }
                for link in crossing_out.iter().filter(|l| is_exec(l)) {
                    links.push(Link::new(PinRef::new(call, "then"), link.to.clone()));
                }
                for (outside, param) in &inputs {
                    links.push(Link::new(outside.clone(), PinRef::new(call, &param.name)));
                }
                for (inner, param) in &outputs {
                    for link in crossing_out.iter().filter(|l| &l.from == inner) {
                        links.push(Link::new(PinRef::new(call, &param.name), link.to.clone()));
                    }
                }
                Ok(call)
            });
        }

        let mut function = Function {
            name: name.to_owned(),
            inputs: inputs.iter().map(|(_, p)| p.clone()).collect(),
            outputs: outputs.iter().map(|(_, p)| p.clone()).collect(),
            ..Function::default()
        };
        if !has_exec {
            function.flags.push(ackee_engine::graph::FunctionFlag::Pure);
        }
        function.nodes = nodes;
        function
            .nodes
            .push(Node::new(entry, "function.Entry", [min[0] - 300.0, min[1]]));
        let needs_return = !has_exec || !exec_out.is_empty() || !outputs.is_empty();
        if needs_return {
            function
                .nodes
                .push(Node::new(ret, "function.Return", [max[0] + 300.0, min[1]]));
        }
        function.links = inner_links;
        if let Some(target) = exec_in.first() {
            function
                .links
                .push(Link::new(PinRef::new(entry, "then"), (*target).clone()));
        } else if !has_exec {
            function.links.push(Link::new(
                PinRef::new(entry, "then"),
                PinRef::new(ret, "exec"),
            ));
        }
        if let Some(source_pin) = exec_out.first() {
            function
                .links
                .push(Link::new((*source_pin).clone(), PinRef::new(ret, "exec")));
        }
        for (outside, param) in &inputs {
            for link in crossing_in.iter().filter(|l| &l.from == outside) {
                function
                    .links
                    .push(Link::new(PinRef::new(entry, &param.name), link.to.clone()));
            }
        }
        for (inner, param) in &outputs {
            function
                .links
                .push(Link::new(inner.clone(), PinRef::new(ret, &param.name)));
        }

        let call_key = format!("self.call.{name}");
        self.edit("Collapse to Function", None, |asset| {
            asset.functions.push(function);
            let body = body_mut(asset, section)?;
            let call = body.next_id();
            body.links_mut()
                .retain(|l| !inside(&l.from) && !inside(&l.to));
            body.nodes_mut().retain(|n| !selected.contains(&n.id));
            body.nodes_mut().push(Node::new(
                call,
                call_key.as_str(),
                [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
            ));
            let links = body.links_mut();
            for link in crossing_in.iter().filter(|l| is_exec(l)) {
                links.push(Link::new(link.from.clone(), PinRef::new(call, "exec")));
            }
            for link in crossing_out.iter().filter(|l| is_exec(l)) {
                links.push(Link::new(PinRef::new(call, "then"), link.to.clone()));
            }
            for (outside, param) in &inputs {
                links.push(Link::new(outside.clone(), PinRef::new(call, &param.name)));
            }
            for (inner, param) in &outputs {
                for link in crossing_out.iter().filter(|l| &l.from == inner) {
                    links.push(Link::new(PinRef::new(call, &param.name), link.to.clone()));
                }
            }
            Ok(call)
        })
    }

    // ----- Variables, functions and event graphs -----------------------------------------

    pub fn add_variable(&mut self, name: &str, ty: TypeExpr) -> Result<(), String> {
        check_name(&self.asset, name)?;
        self.edit("Add Variable", None, |asset| {
            asset.variables.push(Variable::new(name, ty));
            Ok(())
        })
    }

    /// Replaces a variable's description (type, default, flags, metadata); its name stays.
    pub fn set_variable(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut Variable),
    ) -> Result<(), String> {
        let key = format!("variable {name}");
        self.edit("Edit Variable", Some(&key), |asset| {
            let variable = asset
                .variables
                .iter_mut()
                .find(|v| v.name == name)
                .ok_or_else(|| format!("no variable `{name}`"))?;
            change(variable);
            variable.name = name.to_owned();
            Ok(())
        })
    }

    /// Renames a variable and every node that uses it.
    pub fn rename_variable(&mut self, old: &str, new: &str) -> Result<(), String> {
        check_name(&self.asset, new)?;
        self.edit("Rename Variable", None, |asset| {
            asset
                .variables
                .iter_mut()
                .find(|v| v.name == old)
                .ok_or_else(|| format!("no variable `{old}`"))?
                .name = new.to_owned();
            rename_keys(
                asset,
                &[
                    (format!("self.get.{old}"), format!("self.get.{new}")),
                    (format!("self.set.{old}"), format!("self.set.{new}")),
                ],
            );
            for_each_node(asset, |node| {
                if node.key == "event.RepNotify"
                    && node.settings.get("variable") == Some(&PropertyLiteral::Text(old.to_owned()))
                {
                    node.settings
                        .insert("variable".into(), PropertyLiteral::Text(new.to_owned()));
                }
            });
            Ok(())
        })
    }

    /// Removes a variable nothing uses.
    pub fn remove_variable(&mut self, name: &str) -> Result<(), String> {
        let uses = self
            .find_references(&Reference::Variable(name.to_owned()))
            .len();
        if uses > 0 {
            return Err(format!("`{name}` is used by {uses} node(s)"));
        }
        self.edit("Delete Variable", None, |asset| {
            let before = asset.variables.len();
            asset.variables.retain(|v| v.name != name);
            if asset.variables.len() == before {
                return Err(format!("no variable `{name}`"));
            }
            Ok(())
        })
    }

    /// Adds a function with an entry node, and returns its section.
    pub fn add_function(&mut self, name: &str) -> Result<Section, String> {
        check_name(&self.asset, name)?;
        if self.asset.kind == GraphKind::MacroLibrary {
            return Err("a macro library holds only macros".into());
        }
        self.edit("Add Function", None, |asset| {
            asset.functions.push(Function {
                name: name.to_owned(),
                nodes: vec![Node::new(NodeId(1), "function.Entry", [0.0, 0.0])],
                ..Function::default()
            });
            Ok(Section::Function(name.to_owned()))
        })
    }

    /// Replaces a function's inputs, outputs and flags.
    pub fn set_function_signature(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut Function),
    ) -> Result<(), String> {
        let key = format!("function {name}");
        self.edit("Edit Function", Some(&key), |asset| {
            let function = asset
                .functions
                .iter_mut()
                .find(|f| f.name == name)
                .ok_or_else(|| format!("no function `{name}`"))?;
            let (nodes, links, comments) = (
                function.nodes.clone(),
                function.links.clone(),
                function.comments.clone(),
            );
            change(function);
            function.name = name.to_owned();
            (function.nodes, function.links, function.comments) = (nodes, links, comments);
            Ok(())
        })
    }

    /// Renames a function and every call to it (and variables notifying it).
    pub fn rename_function(&mut self, old: &str, new: &str) -> Result<(), String> {
        check_name(&self.asset, new)?;
        self.edit("Rename Function", None, |asset| {
            asset
                .functions
                .iter_mut()
                .find(|f| f.name == old)
                .ok_or_else(|| format!("no function `{old}`"))?
                .name = new.to_owned();
            rename_keys(
                asset,
                &[(format!("self.call.{old}"), format!("self.call.{new}"))],
            );
            for variable in &mut asset.variables {
                if variable.notify.as_deref() == Some(old) {
                    variable.notify = Some(new.to_owned());
                }
            }
            Ok(())
        })
    }

    /// Removes a function nothing calls.
    pub fn remove_function(&mut self, name: &str) -> Result<(), String> {
        let uses = self
            .find_references(&Reference::Function(name.to_owned()))
            .len();
        if uses > 0 {
            return Err(format!("`{name}` is called by {uses} node(s)"));
        }
        self.edit("Delete Function", None, |asset| {
            let before = asset.functions.len();
            asset.functions.retain(|f| f.name != name);
            if asset.functions.len() == before {
                return Err(format!("no function `{name}`"));
            }
            Ok(())
        })
    }

    // ----- Macros and locals (Phase 38a) -------------------------------------------------

    /// Adds a macro that passes execution straight through (`exec` in, `then` out), and
    /// returns its section.
    pub fn add_macro(&mut self, name: &str) -> Result<Section, String> {
        check_name(&self.asset, name)?;
        if matches!(self.asset.kind, GraphKind::Types) {
            return Err("a types asset holds only structs and enums".into());
        }
        self.edit("Add Macro", None, |asset| {
            asset.macros.push(Macro {
                name: name.to_owned(),
                inputs: vec![Param::new("exec", PinType::Exec)],
                outputs: vec![Param::new("then", PinType::Exec)],
                nodes: vec![
                    Node::new(NodeId(1), "macro.Entry", [0.0, 0.0]),
                    Node::new(NodeId(2), "macro.Exit", [400.0, 0.0]),
                ],
                links: vec![Link::new(
                    PinRef::new(NodeId(1), "exec"),
                    PinRef::new(NodeId(2), "then"),
                )],
                ..Macro::default()
            });
            Ok(Section::Macro(name.to_owned()))
        })
    }

    /// Replaces a macro's inputs and outputs (execution, wildcard and typed pins), tooltip
    /// and category, keeping its body. A pin's wires inside the macro go with it when it is
    /// removed or renamed.
    pub fn set_macro_signature(
        &mut self,
        name: &str,
        change: impl FnOnce(&mut Macro),
    ) -> Result<(), String> {
        let key = format!("macro {name}");
        self.edit("Edit Macro", Some(&key), |asset| {
            let def = asset
                .macros
                .iter_mut()
                .find(|m| m.name == name)
                .ok_or_else(|| format!("no macro `{name}`"))?;
            let (nodes, links, comments) =
                (def.nodes.clone(), def.links.clone(), def.comments.clone());
            change(def);
            def.name = name.to_owned();
            let names: BTreeSet<&str> = def
                .inputs
                .iter()
                .chain(&def.outputs)
                .map(|p| p.name.as_str())
                .collect();
            if def
                .inputs
                .iter()
                .chain(&def.outputs)
                .any(|p| !is_identifier(&p.name))
            {
                return Err("a pin name may only use letters, digits and `_`".into());
            }
            if names.len() != def.inputs.len() + def.outputs.len() {
                return Err("two of the macro's pins share a name".into());
            }
            (def.nodes, def.links, def.comments) = (nodes, links, comments);
            // Wires to entry or exit pins that are gone go too.
            let ends: BTreeMap<NodeId, &str> = def
                .nodes
                .iter()
                .filter(|n| n.key == "macro.Entry" || n.key == "macro.Exit")
                .map(|n| (n.id, n.key.as_str()))
                .collect();
            let inputs: BTreeSet<String> = def.inputs.iter().map(|p| p.name.clone()).collect();
            let outputs: BTreeSet<String> = def.outputs.iter().map(|p| p.name.clone()).collect();
            def.links.retain(|l| {
                let keep = |end: &PinRef| match ends.get(&end.node()) {
                    Some(&"macro.Entry") => inputs.contains(end.pin()),
                    Some(_) => outputs.contains(end.pin()),
                    None => true,
                };
                keep(&l.from) && keep(&l.to)
            });
            Ok(())
        })
    }

    /// Renames a macro and every use of it.
    pub fn rename_macro(&mut self, old: &str, new: &str) -> Result<(), String> {
        check_name(&self.asset, new)?;
        self.edit("Rename Macro", None, |asset| {
            asset
                .macros
                .iter_mut()
                .find(|m| m.name == old)
                .ok_or_else(|| format!("no macro `{old}`"))?
                .name = new.to_owned();
            rename_keys(
                asset,
                &[(format!("self.macro.{old}"), format!("self.macro.{new}"))],
            );
            Ok(())
        })
    }

    /// Removes a macro nothing uses.
    pub fn remove_macro(&mut self, name: &str) -> Result<(), String> {
        let uses = self
            .find_references(&Reference::Macro(name.to_owned()))
            .len();
        if uses > 0 {
            return Err(format!("`{name}` is used by {uses} node(s)"));
        }
        self.edit("Delete Macro", None, |asset| {
            let before = asset.macros.len();
            asset.macros.retain(|m| m.name != name);
            if asset.macros.len() == before {
                return Err(format!("no macro `{name}`"));
            }
            Ok(())
        })
    }

    /// Replaces a function's locals. Names must be free in the function (no parameter or
    /// other local has one) and defaults must be of their type.
    pub fn set_locals(&mut self, function: &str, locals: Vec<Local>) -> Result<(), String> {
        let def = self
            .asset
            .function(function)
            .ok_or_else(|| format!("no function `{function}`"))?;
        let mut names: BTreeSet<&str> = def
            .inputs
            .iter()
            .chain(&def.outputs)
            .map(|p| p.name.as_str())
            .collect();
        for local in &locals {
            if !is_identifier(&local.name) {
                return Err(format!(
                    "`{}` may only use letters, digits and `_`",
                    local.name
                ));
            }
            if !names.insert(local.name.as_str()) {
                return Err(format!(
                    "`{}` is already a name in `{function}`",
                    local.name
                ));
            }
            if local.ty.names().is_empty()
                && let Ok(ty) = local.ty.resolve(&|_| None)
                && let Some(default) = &local.default
                && default.to_value(&ty).is_none()
            {
                return Err(format!(
                    "the default of `{}` is not of type `{}`",
                    local.name, local.ty
                ));
            }
        }
        self.set_function_signature(function, |f| f.locals = locals)
    }

    pub fn add_event_graph(&mut self, name: &str) -> Result<Section, String> {
        if self.asset.kind == GraphKind::Animation {
            return Err("an animation graph has one event graph, Evaluate".into());
        }
        if self.asset.kind != GraphKind::Component {
            return Err("only components have event graphs".into());
        }
        if self.asset.event_graph(name).is_some() {
            return Err(format!("there is already an event graph `{name}`"));
        }
        self.edit("Add Event Graph", None, |asset| {
            asset.event_graphs.push(EventGraph {
                name: name.to_owned(),
                ..EventGraph::default()
            });
            Ok(Section::EventGraph(name.to_owned()))
        })
    }

    // ----- Declared events (Phase 37f) ----------------------------------------------------

    /// The `event.Emit.<name>` nodes of the graph raising an event.
    pub fn event_emitters(&self, name: &str) -> Vec<(Section, NodeId)> {
        self.find_references(&Reference::Key(format!("event.Emit.{name}")))
    }

    fn check_event_name(&self, name: &str) -> Result<(), String> {
        if self.asset.kind != GraphKind::Component {
            return Err("only a component graph declares events".into());
        }
        if !is_identifier(name) {
            return Err(format!("`{name}` may only use letters, digits and `_`"));
        }
        if self.asset.events.iter().any(|e| e.name == name) {
            return Err(format!("the graph already declares an event `{name}`"));
        }
        Ok(())
    }

    /// Declares an event the component emits, with no parameters yet. Other graphs, C++ and
    /// Rust hear it as they hear a module component's (`event.Bind.<Type>.<name>`).
    pub fn add_event(&mut self, name: &str) -> Result<(), String> {
        self.check_event_name(name)?;
        self.edit("Add Event", None, |asset| {
            asset.events.push(EventDecl {
                name: name.to_owned(),
                params: Vec::new(),
            });
            Ok(())
        })
    }

    /// Replaces a declared event's parameters, which its Emit nodes then take as inputs.
    pub fn set_event_params(&mut self, name: &str, params: Vec<FieldDecl>) -> Result<(), String> {
        check_fields(&params, "parameter")?;
        if let Some(param) = params.iter().find(|p| p.ty.has_collection()) {
            return Err(format!(
                "`{}` is a map or set, which other languages can't take",
                param.name
            ));
        }
        let key = format!("event {name}");
        self.edit("Edit Event", Some(&key), |asset| {
            asset
                .events
                .iter_mut()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("no event `{name}`"))?
                .params = params;
            Ok(())
        })
    }

    /// Renames a declared event and the graph's Emit nodes raising it. Graphs that bind to it
    /// name it too and report the old name when they are compiled.
    pub fn rename_event(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.check_event_name(new)?;
        self.edit("Rename Event", None, |asset| {
            asset
                .events
                .iter_mut()
                .find(|e| e.name == old)
                .ok_or_else(|| format!("no event `{old}`"))?
                .name = new.to_owned();
            rename_keys(
                asset,
                &[(format!("event.Emit.{old}"), format!("event.Emit.{new}"))],
            );
            Ok(())
        })
    }

    /// Removes a declared event no Emit node raises.
    pub fn remove_event(&mut self, name: &str) -> Result<(), String> {
        let uses = self.event_emitters(name).len();
        if uses > 0 {
            return Err(format!("`{name}` is raised by {uses} node(s)"));
        }
        self.edit("Delete Event", None, |asset| {
            let before = asset.events.len();
            asset.events.retain(|e| e.name != name);
            if asset.events.len() == before {
                return Err(format!("no event `{name}`"));
            }
            Ok(())
        })
    }

    // ----- Declared structs and enums (Phase 37g) ------------------------------------------

    fn check_type_name(&self, name: &str) -> Result<(), String> {
        if self.asset.kind != GraphKind::Types {
            return Err("only a types asset declares structs and enums".into());
        }
        if !is_identifier(name) {
            return Err(format!("`{name}` may only use letters, digits and `_`"));
        }
        if self.asset.structs.iter().any(|s| s.name == name)
            || self.asset.enums.iter().any(|e| e.name == name)
        {
            return Err(format!("the asset already declares a type `{name}`"));
        }
        Ok(())
    }

    /// The fields of this asset's structs whose type names `name`.
    fn type_uses(&self, name: &str) -> Vec<String> {
        self.asset
            .structs
            .iter()
            .flat_map(|s| {
                s.fields
                    .iter()
                    .filter(|f| f.ty.names().contains(&name))
                    .map(move |f| format!("{}.{}", s.name, f.name))
            })
            .collect()
    }

    /// Declares a struct with no fields yet (it needs one before the asset compiles).
    pub fn add_struct(&mut self, name: &str) -> Result<(), String> {
        self.check_type_name(name)?;
        self.edit("Add Struct", None, |asset| {
            asset.structs.push(StructDecl {
                name: name.to_owned(),
                fields: Vec::new(),
            });
            Ok(())
        })
    }

    /// Replaces a struct's fields, in the order they are laid out.
    pub fn set_struct_fields(&mut self, name: &str, fields: Vec<FieldDecl>) -> Result<(), String> {
        check_fields(&fields, "field")?;
        if let Some(field) = fields.iter().find(|f| f.ty.names().contains(&name)) {
            return Err(format!(
                "`{}` can't hold a `{name}` inside a `{name}`",
                field.name
            ));
        }
        let key = format!("struct {name}");
        self.edit("Edit Struct", Some(&key), |asset| {
            asset
                .structs
                .iter_mut()
                .find(|s| s.name == name)
                .ok_or_else(|| format!("no struct `{name}`"))?
                .fields = fields;
            Ok(())
        })
    }

    /// Declares an enum with no values yet (it needs one before the asset compiles).
    pub fn add_enum(&mut self, name: &str) -> Result<(), String> {
        self.check_type_name(name)?;
        self.edit("Add Enum", None, |asset| {
            asset.enums.push(EnumDecl {
                name: name.to_owned(),
                values: Vec::new(),
            });
            Ok(())
        })
    }

    /// Replaces an enum's values: names, each with the number it is saved and sent as.
    pub fn set_enum_values(
        &mut self,
        name: &str,
        values: Vec<(String, i32)>,
    ) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for (value, _) in &values {
            if !is_identifier(value) {
                return Err(format!("`{value}` may only use letters, digits and `_`"));
            }
            if !seen.insert(value.as_str()) {
                return Err(format!("the value `{value}` is there twice"));
            }
        }
        let key = format!("enum {name}");
        self.edit("Edit Enum", Some(&key), |asset| {
            asset
                .enums
                .iter_mut()
                .find(|e| e.name == name)
                .ok_or_else(|| format!("no enum `{name}`"))?
                .values = values;
            Ok(())
        })
    }

    /// Renames a struct or enum and the asset's fields of its type. Graphs elsewhere that use
    /// it name it too and report the old name when they are compiled.
    pub fn rename_type(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.check_type_name(new)?;
        self.edit("Rename Type", None, |asset| {
            if let Some(decl) = asset.structs.iter_mut().find(|s| s.name == old) {
                decl.name = new.to_owned();
            } else if let Some(decl) = asset.enums.iter_mut().find(|e| e.name == old) {
                decl.name = new.to_owned();
            } else {
                return Err(format!("no struct or enum `{old}`"));
            }
            for field in asset.structs.iter_mut().flat_map(|s| s.fields.iter_mut()) {
                rename_named(&mut field.ty, old, new);
            }
            Ok(())
        })
    }

    /// Removes a struct or enum no field of the asset uses.
    pub fn remove_type(&mut self, name: &str) -> Result<(), String> {
        let uses = self.type_uses(name);
        if !uses.is_empty() {
            return Err(format!("`{name}` is the type of {}", uses.join(", ")));
        }
        self.edit("Delete Type", None, |asset| {
            let before = asset.structs.len() + asset.enums.len();
            asset.structs.retain(|s| s.name != name);
            asset.enums.retain(|e| e.name != name);
            if asset.structs.len() + asset.enums.len() == before {
                return Err(format!("no struct or enum `{name}`"));
            }
            Ok(())
        })
    }

    // ----- State machines (animation graphs) ---------------------------------------------

    /// Whether this is an animation graph, which has state machines and pose pins and no
    /// component operations.
    pub fn is_animation(&self) -> bool {
        self.asset.kind == GraphKind::Animation
    }

    fn animation_only(&self) -> Result<(), String> {
        if self.is_animation() {
            Ok(())
        } else {
            Err("only an animation graph has state machines".into())
        }
    }

    /// Adds an empty state machine.
    pub fn add_state_machine(&mut self, name: &str) -> Result<(), String> {
        self.animation_only()?;
        if !ackee_engine::graph::is_identifier(name) {
            return Err(format!("`{name}` may only use letters, digits and `_`"));
        }
        if self.asset.state_machine(name).is_some() {
            return Err(format!("there is already a state machine `{name}`"));
        }
        self.edit("Add State Machine", None, |asset| {
            asset.state_machines.push(StateMachine {
                name: name.to_owned(),
                ..StateMachine::default()
            });
            Ok(())
        })
    }

    /// Renames a state machine and every State Machine node that names it.
    pub fn rename_state_machine(&mut self, old: &str, new: &str) -> Result<(), String> {
        self.animation_only()?;
        if !ackee_engine::graph::is_identifier(new) {
            return Err(format!("`{new}` may only use letters, digits and `_`"));
        }
        if self.asset.state_machine(new).is_some() {
            return Err(format!("there is already a state machine `{new}`"));
        }
        let old = old.to_owned();
        self.edit("Rename State Machine", None, move |asset| {
            asset
                .state_machines
                .iter_mut()
                .find(|m| m.name == old)
                .ok_or_else(|| format!("no state machine `{old}`"))?
                .name = new.to_owned();
            for_each_node(asset, |node| {
                if node.key == "anim.StateMachine"
                    && node.settings.get("machine") == Some(&PropertyLiteral::Text(old.clone()))
                {
                    node.settings
                        .insert("machine".into(), PropertyLiteral::Text(new.to_owned()));
                }
            });
            Ok(())
        })
    }

    /// Removes a state machine no node names.
    pub fn remove_state_machine(&mut self, name: &str) -> Result<(), String> {
        self.animation_only()?;
        let uses = self.state_machine_nodes(name).len();
        if uses > 0 {
            return Err(format!("`{name}` is used by {uses} node(s)"));
        }
        self.edit("Delete State Machine", None, |asset| {
            let before = asset.state_machines.len();
            asset.state_machines.retain(|m| m.name != name);
            if asset.state_machines.len() == before {
                return Err(format!("no state machine `{name}`"));
            }
            Ok(())
        })
    }

    /// The State Machine nodes that drive `name`.
    pub fn state_machine_nodes(&self, name: &str) -> Vec<(Section, NodeId)> {
        let wanted = PropertyLiteral::Text(name.to_owned());
        let mut found = Vec::new();
        for (section, body) in self.asset.bodies() {
            for node in body.nodes() {
                if node.key == "anim.StateMachine" && node.settings.get("machine") == Some(&wanted)
                {
                    found.push((section.clone(), node.id));
                }
            }
        }
        found
    }

    /// Adds a state playing the pose of function `pose`.
    pub fn add_state(&mut self, machine: &str, name: &str, pose: &str) -> Result<(), String> {
        self.animation_only()?;
        let (name, pose) = (name.to_owned(), pose.to_owned());
        self.edit("Add State", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            if machine.state(&name).is_some() {
                return Err(format!("there is already a state `{name}`"));
            }
            if machine.states.is_empty() {
                machine.entry.clone_from(&name);
            }
            machine.states.push(State::new(name, pose));
            Ok(())
        })
    }

    /// Renames a state, and the entry and transitions that name it.
    pub fn rename_state(&mut self, machine: &str, old: &str, new: &str) -> Result<(), String> {
        self.animation_only()?;
        let (old, new) = (old.to_owned(), new.to_owned());
        self.edit("Rename State", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            if machine.state(&new).is_some() {
                return Err(format!("there is already a state `{new}`"));
            }
            machine
                .states
                .iter_mut()
                .find(|s| s.name == old)
                .ok_or_else(|| format!("no state `{old}`"))?
                .name
                .clone_from(&new);
            if machine.entry == old {
                machine.entry.clone_from(&new);
            }
            for transition in &mut machine.transitions {
                for end in [&mut transition.from, &mut transition.to] {
                    if *end == old {
                        end.clone_from(&new);
                    }
                }
            }
            Ok(())
        })
    }

    /// Removes a state and every transition that touches it.
    pub fn remove_state(&mut self, machine: &str, name: &str) -> Result<(), String> {
        self.animation_only()?;
        let name = name.to_owned();
        self.edit("Delete State", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            let before = machine.states.len();
            machine.states.retain(|s| s.name != name);
            if machine.states.len() == before {
                return Err(format!("no state `{name}`"));
            }
            machine
                .transitions
                .retain(|t| t.from != name && t.to != name);
            if machine.entry == name {
                machine.entry = machine
                    .states
                    .first()
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
            }
            Ok(())
        })
    }

    /// Changes a state's pose function (its name stays: rename it with [`Self::rename_state`]).
    pub fn set_state(
        &mut self,
        machine: &str,
        name: &str,
        change: impl FnOnce(&mut State),
    ) -> Result<(), String> {
        self.animation_only()?;
        let key = format!("state {machine} {name}");
        let name = name.to_owned();
        self.edit("Edit State", Some(&key), move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            let state = machine
                .states
                .iter_mut()
                .find(|s| s.name == name)
                .ok_or_else(|| format!("no state `{name}`"))?;
            change(state);
            state.name = name;
            Ok(())
        })
    }

    /// The state the machine starts in.
    pub fn set_entry_state(&mut self, machine: &str, name: &str) -> Result<(), String> {
        self.animation_only()?;
        let name = name.to_owned();
        self.edit("Set Entry State", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            if machine.state(&name).is_none() {
                return Err(format!("no state `{name}`"));
            }
            machine.entry = name;
            Ok(())
        })
    }

    /// Adds a transition at the end, where it is tried last among equal priorities.
    pub fn add_transition(&mut self, machine: &str, transition: Transition) -> Result<(), String> {
        self.animation_only()?;
        self.edit("Add Transition", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            for name in [&transition.from, &transition.to] {
                if machine.state(name).is_none() {
                    return Err(format!("no state `{name}`"));
                }
            }
            machine.transitions.push(transition);
            Ok(())
        })
    }

    /// Changes one transition, by its place in the list (which decides who wins at equal
    /// priority).
    pub fn set_transition(
        &mut self,
        machine: &str,
        index: usize,
        change: impl FnOnce(&mut Transition),
    ) -> Result<(), String> {
        self.animation_only()?;
        let key = format!("transition {machine} {index}");
        self.edit("Edit Transition", Some(&key), move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            let transition = machine
                .transitions
                .get_mut(index)
                .ok_or_else(|| format!("no transition {index}"))?;
            change(transition);
            Ok(())
        })
    }

    pub fn remove_transition(&mut self, machine: &str, index: usize) -> Result<(), String> {
        self.animation_only()?;
        self.edit("Delete Transition", None, move |asset| {
            let machine = state_machine_mut(asset, machine)?;
            if index >= machine.transitions.len() {
                return Err(format!("no transition {index}"));
            }
            machine.transitions.remove(index);
            Ok(())
        })
    }
}

fn state_machine_mut<'a>(
    asset: &'a mut GraphAsset,
    name: &str,
) -> Result<&'a mut StateMachine, String> {
    asset
        .state_machines
        .iter_mut()
        .find(|m| m.name == name)
        .ok_or_else(|| format!("no state machine `{name}`"))
}

/// A free name for a variable or function of the graph.
pub(crate) fn check_name(asset: &GraphAsset, name: &str) -> Result<(), String> {
    if !ackee_engine::graph::is_identifier(name) {
        return Err(format!("`{name}` may only use letters, digits and `_`"));
    }
    if asset.variable(name).is_some()
        || asset.function(name).is_some()
        || asset.macro_def(name).is_some()
    {
        return Err(format!("the graph already has something named `{name}`"));
    }
    Ok(())
}

/// What a new graph of a kind starts as: a component or animation graph with its event graph,
/// a behaviour graph with a tree that waits (which an agent runs as it is), a state graph with
/// one idle state, and the rest empty.
pub fn starting_asset(kind: GraphKind) -> GraphAsset {
    let mut asset = GraphAsset::new(kind);
    if matches!(kind, GraphKind::Component | GraphKind::Animation) {
        asset.event_graphs.push(EventGraph {
            name: "EventGraph".into(),
            ..Default::default()
        });
    }
    if kind == GraphKind::Material {
        // A surface, as a new material starts: its output node, ready to be wired (Phase 74).
        asset.event_graphs.push(EventGraph {
            name: "Material".into(),
            nodes: vec![Node::new(NodeId(1), "material.Surface", [600.0, 0.0])],
            ..Default::default()
        });
    }
    if kind == GraphKind::StateMachine {
        use ackee_engine::graph::state_graph::{GraphState, StateGraph};
        asset.machine = Some(StateGraph {
            entry: "Idle".into(),
            states: vec![GraphState {
                name: "Idle".into(),
                ..GraphState::default()
            }],
            ..StateGraph::default()
        });
    }
    if kind == GraphKind::Behaviour {
        use ackee_engine::graph::behaviour::{Task, TreeNode, TreeNodeKind};
        asset.tree = Some(
            TreeNode::new(1, TreeNodeKind::Selector)
                .with_children(vec![TreeNode::new(2, TreeNodeKind::Task(Task::Wait(1.0)))]),
        );
    }
    asset
}

/// The name a new graph of a kind is given in the content browser.
pub fn kind_label(kind: GraphKind) -> &'static str {
    match kind {
        GraphKind::Component => "Component Graph",
        GraphKind::FunctionLibrary => "Function Library",
        GraphKind::MacroLibrary => "Macro Library",
        GraphKind::Animation => "Animation Graph",
        GraphKind::Types => "Types",
        GraphKind::Behaviour => "Behaviour Graph",
        GraphKind::Synth => "Synth Graph",
        GraphKind::Material => "Material Graph",
        GraphKind::StateMachine => "State Graph",
    }
}

/// Writes a new graph of `kind` into `dir`, named for its kind (numbered when the name is
/// taken), and answers its path: what the content browser's New Graph menu does.
pub fn new_graph_file(dir: &Path, kind: GraphKind) -> Result<PathBuf, String> {
    let base = kind_label(kind).replace(' ', "");
    let path = (1..)
        .map(|n| match n {
            1 => dir.join(format!("{base}{}", kind.extension())),
            n => dir.join(format!("{base}{n}{}", kind.extension())),
        })
        .find(|p| !p.exists())
        .expect("some name is free");
    let mut document = GraphDocument::with_asset(&path, starting_asset(kind));
    document.save()?;
    Ok(path)
}

/// Fields or parameters as one line of text: `name: type, name: type`.
pub fn fields_text(fields: &[FieldDecl]) -> String {
    fields
        .iter()
        .map(|f| format!("{}: {}", f.name, f.ty))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Fields or parameters from `name: type, ...`, as the graph panel edits them.
pub fn text_fields(text: &str) -> Result<Vec<FieldDecl>, String> {
    top_level_parts(text)
        .into_iter()
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, ty) = part
                .split_once(':')
                .ok_or_else(|| format!("`{part}` needs a type: `name: type`"))?;
            let ty = TypeExpr::parse(ty.trim()).map_err(|e| format!("`{part}`: {e}"))?;
            Ok(FieldDecl::new(name.trim(), ty))
        })
        .collect()
}

/// `text` split at its commas outside `<...>`, so `names: map<string, i32>` stays one part.
fn top_level_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    for (at, c) in text.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            ',' if depth <= 0 => {
                parts.push(&text[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// An enum's values as one line of text: `Common = 0, Rare = 5`.
pub fn enum_values_text(values: &[(String, i32)]) -> String {
    values
        .iter()
        .map(|(name, number)| format!("{name} = {number}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Enum values from `Name = number, ...`; a value written without a number takes the one after
/// the value before it (the first, 0), as in C.
pub fn text_enum_values(text: &str) -> Result<Vec<(String, i32)>, String> {
    let mut next = 0i32;
    text.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, number) = match part.split_once('=') {
                Some((name, number)) => {
                    let number: i32 = number
                        .trim()
                        .parse()
                        .map_err(|_| format!("`{part}`: the number is not a whole number"))?;
                    (name.trim(), number)
                }
                None => (part, next),
            };
            next = number.wrapping_add(1);
            Ok((name.to_owned(), number))
        })
        .collect()
}

/// Fields or parameters with names that are identifiers, each once.
fn check_fields(fields: &[FieldDecl], what: &str) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for field in fields {
        if !is_identifier(&field.name) {
            return Err(format!(
                "the {what} `{}` may only use letters, digits and `_`",
                field.name
            ));
        }
        if !seen.insert(field.name.as_str()) {
            return Err(format!("the {what} `{}` is there twice", field.name));
        }
    }
    Ok(())
}

/// Renames an enum or struct wherever a type expression names it.
fn rename_named(ty: &mut TypeExpr, old: &str, new: &str) {
    match ty {
        TypeExpr::Named(name) if name == old => *name = new.to_owned(),
        TypeExpr::Simple(_) | TypeExpr::Named(_) => {}
        TypeExpr::Array(inner) | TypeExpr::FixedArray(inner, _) | TypeExpr::Set(inner) => {
            rename_named(inner, old, new);
        }
        TypeExpr::Map(key, value) => {
            rename_named(key, old, new);
            rename_named(value, old, new);
        }
    }
}

fn for_each_node(asset: &mut GraphAsset, mut f: impl FnMut(&mut Node)) {
    let bodies = asset
        .event_graphs
        .iter_mut()
        .map(|b| &mut b.nodes)
        .chain(asset.functions.iter_mut().map(|b| &mut b.nodes))
        .chain(asset.macros.iter_mut().map(|b| &mut b.nodes));
    for nodes in bodies {
        nodes.iter_mut().for_each(&mut f);
    }
}

fn rename_keys(asset: &mut GraphAsset, renames: &[(String, String)]) {
    for_each_node(asset, |node| {
        if let Some((_, new)) = renames.iter().find(|(old, _)| *old == node.key) {
            node.key.clone_from(new);
        }
    });
}

/// Adds a checked link, replacing the wire of a value input or an execution output.
fn add_link(
    body: &mut dyn GraphBody,
    (link, exec): (Link, bool),
    _registry: &NodeRegistry,
    _section: &Section,
) -> Result<(), String> {
    let links = body.links_mut();
    if exec {
        links.retain(|l| l.from != link.from);
    } else {
        links.retain(|l| l.to != link.to);
    }
    links.push(link.clone());
    if !exec && let Some(node) = body.node_mut(link.to.node()) {
        node.pins.remove(link.to.pin());
    }
    Ok(())
}

/// A pin of `def` by name and direction (inputs and outputs may share a name).
pub fn pin_def<'a>(
    def: &'a NodeDef,
    name: &str,
    dir: PinDir,
) -> Option<&'a ackee_engine::graph::PinDef> {
    def.pins.iter().find(|p| p.name == name && p.dir == dir)
}

/// The first pin of `def` that a wire from a pin of `kind` pointing `dir` connects to.
pub fn compatible_pin(def: &NodeDef, dir: PinDir, kind: &PinKind) -> Option<String> {
    def.pins
        .iter()
        .find(|p| match dir {
            PinDir::Out => p.dir == PinDir::In && pins_connect(kind, &p.kind),
            PinDir::In => p.dir == PinDir::Out && pins_connect(&p.kind, kind),
        })
        .map(|p| p.name.clone())
}
