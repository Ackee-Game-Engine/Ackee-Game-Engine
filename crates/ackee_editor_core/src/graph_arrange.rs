//! Arranging graphs (Phase 38c): where a node's pins sit on the canvas, aligning and
//! straightening a selection, arranging a whole graph, duplicating, promoting a pin to a
//! variable, and splitting struct outputs and inputs into a pin per field. Every change is one undo
//! step of the [`GraphDocument`], and auto-arrange depends on nothing but the graph, so the
//! same graph always lands in the same place.

use std::collections::{BTreeMap, BTreeSet};

use ackee_engine::graph::{
    GraphBody, Link, Node, NodeDef, NodeId, NodeRegistry, PinDef, PinDir, PinKind, PinRef,
    PropertyLiteral, Section, TypeExpr, Variable,
};
use ackee_engine::reflect::TypeDesc;

use crate::graph_editor::{GraphDocument, body, body_mut, check_name};

/// A node's width on the canvas.
pub const NODE_WIDTH: f32 = 210.0;
/// The height of a node's title bar.
pub const HEADER: f32 = 24.0;
/// The height of a row of pins.
pub const ROW: f32 = 20.0;
/// A reroute's size.
pub const REROUTE: f32 = 16.0;
/// Space between auto-arranged columns and between nodes in a column.
const COLUMN_GAP: f32 = 90.0;
const ROW_GAP: f32 = 40.0;
/// Room a fitted comment box leaves around its nodes, and its title's height above them.
const COMMENT_MARGIN: f32 = 20.0;
const COMMENT_TITLE: f32 = 30.0;

/// Which edge or centre line [`GraphDocument::align`] lines the selection up on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    Left,
    Right,
    Top,
    Bottom,
    /// Centres on one vertical line.
    Centre,
    /// Centres on one horizontal line.
    Middle,
}

/// The input and output pins a node shows, in the order drawn. A split struct output or input
/// gives way to a pin per field, named `Pin.field` as wires from and to it are.
pub fn shown_pins(node: &Node, def: &NodeDef) -> (Vec<PinDef>, Vec<PinDef>) {
    let mut inputs = Vec::new();
    for pin in def.pins.iter().filter(|p| p.dir == PinDir::In) {
        match &pin.kind {
            PinKind::Value(TypeDesc::Struct(desc)) if node.split_inputs.contains(&pin.name) => {
                for field in &desc.fields {
                    inputs.push(PinDef::input(
                        &format!("{}.{}", pin.name, field.name),
                        field.ty.clone(),
                    ));
                }
            }
            _ => inputs.push(pin.clone()),
        }
    }
    let mut outputs = Vec::new();
    for pin in def.pins.iter().filter(|p| p.dir == PinDir::Out) {
        match &pin.kind {
            PinKind::Value(TypeDesc::Struct(desc)) if node.split.contains(&pin.name) => {
                for field in &desc.fields {
                    outputs.push(PinDef::output(
                        &format!("{}.{}", pin.name, field.name),
                        field.ty.clone(),
                    ));
                }
            }
            _ => outputs.push(pin.clone()),
        }
    }
    (inputs, outputs)
}

/// A node's size on the canvas.
pub fn node_size(node: &Node, def: Option<&NodeDef>) -> [f32; 2] {
    if node.key == "flow.Reroute" {
        return [REROUTE, REROUTE];
    }
    let rows = def.map_or(1, |def| {
        let (inputs, outputs) = shown_pins(node, def);
        inputs.len().max(outputs.len()).max(1)
    });
    [NODE_WIDTH, HEADER + rows as f32 * ROW + 6.0]
}

/// Where a pin sits, from the node's top-left corner. A wire from a field of a struct output
/// that isn't split starts at the struct pin.
pub fn pin_offset(node: &Node, def: &NodeDef, pin: &str, dir: PinDir) -> Option<[f32; 2]> {
    let x = match dir {
        PinDir::In => 0.0,
        PinDir::Out => {
            if node.key == "flow.Reroute" {
                REROUTE
            } else {
                NODE_WIDTH
            }
        }
    };
    if node.key == "flow.Reroute" {
        return Some([x, REROUTE / 2.0]);
    }
    let (inputs, outputs) = shown_pins(node, def);
    let pins = if dir == PinDir::In { inputs } else { outputs };
    let index = pins.iter().position(|p| p.name == pin).or_else(|| {
        let (whole, _) = pin.split_once('.')?;
        pins.iter().position(|p| p.name == whole)
    })?;
    Some([x, HEADER + (index as f32 + 0.5) * ROW])
}

/// What arranging needs of a node: its def (when it resolves), size and position.
struct Placed<'a> {
    node: &'a Node,
    def: Option<NodeDef>,
    size: [f32; 2],
}

impl GraphDocument {
    fn placed<'a>(
        &self,
        registry: &NodeRegistry,
        section: &Section,
        body: &'a dyn GraphBody,
    ) -> BTreeMap<NodeId, Placed<'a>> {
        body.nodes()
            .iter()
            .map(|node| {
                let def = self.resolve(registry, section, node.id);
                let size = node_size(node, def.as_ref());
                (node.id, Placed { node, def, size })
            })
            .collect()
    }

    /// Lines the selected nodes and comment boxes up on one edge or centre line of the box
    /// around them.
    pub fn align(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        ids: &[NodeId],
        alignment: Alignment,
    ) -> Result<(), String> {
        let graph = body(self.asset(), section)?;
        let placed = self.placed(registry, section, graph);
        let mut rects: Vec<(NodeId, [f32; 2], [f32; 2])> = ids
            .iter()
            .filter_map(|id| placed.get(id).map(|p| (*id, p.node.pos, p.size)))
            .collect();
        rects.extend(
            graph
                .comments()
                .iter()
                .filter(|c| ids.contains(&c.id))
                .map(|c| (c.id, c.pos, c.size)),
        );
        if rects.len() < 2 {
            return Err("select two or more nodes to align".into());
        }
        let min_x = rects.iter().map(|r| r.1[0]).fold(f32::MAX, f32::min);
        let min_y = rects.iter().map(|r| r.1[1]).fold(f32::MAX, f32::min);
        let max_x = rects
            .iter()
            .map(|r| r.1[0] + r.2[0])
            .fold(f32::MIN, f32::max);
        let max_y = rects
            .iter()
            .map(|r| r.1[1] + r.2[1])
            .fold(f32::MIN, f32::max);
        let moved: BTreeMap<NodeId, [f32; 2]> = rects
            .iter()
            .map(|&(id, [x, y], [w, h])| {
                let pos = match alignment {
                    Alignment::Left => [min_x, y],
                    Alignment::Right => [max_x - w, y],
                    Alignment::Top => [x, min_y],
                    Alignment::Bottom => [x, max_y - h],
                    Alignment::Centre => [(min_x + max_x - w) / 2.0, y],
                    Alignment::Middle => [x, (min_y + max_y - h) / 2.0],
                };
                (id, pos)
            })
            .collect();
        self.set_positions("Align", section, &moved)
    }

    /// Moves each selected node up or down so the first of its inputs wired from another node
    /// lines up with the pin it comes from: wires between them run straight. Nodes are taken
    /// left to right, so a chain straightens in one go.
    pub fn straighten(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        ids: &[NodeId],
    ) -> Result<(), String> {
        let graph = body(self.asset(), section)?;
        let placed = self.placed(registry, section, graph);
        let mut order: Vec<&Placed> = ids.iter().filter_map(|id| placed.get(id)).collect();
        order.sort_by(|a, b| {
            a.node.pos[0]
                .total_cmp(&b.node.pos[0])
                .then(a.node.id.cmp(&b.node.id))
        });
        let mut pos: BTreeMap<NodeId, [f32; 2]> =
            placed.iter().map(|(id, p)| (*id, p.node.pos)).collect();
        for target in order {
            let Some(def) = &target.def else { continue };
            let (inputs, _) = shown_pins(target.node, def);
            let source = inputs.iter().find_map(|pin| {
                let link = graph
                    .links()
                    .iter()
                    .find(|l| l.to.0 == target.node.id && l.to.1 == pin.name)?;
                (link.from.0 != target.node.id).then_some((pin, link))
            });
            let Some((pin, link)) = source else { continue };
            let Some(from) = placed.get(&link.from.0) else {
                continue;
            };
            let Some(from_def) = &from.def else { continue };
            let (Some(out), Some(inp)) = (
                pin_offset(from.node, from_def, &link.from.1, PinDir::Out),
                pin_offset(target.node, def, &pin.name, PinDir::In),
            ) else {
                continue;
            };
            let from_y = pos[&from.node.id][1];
            let entry = pos.get_mut(&target.node.id).expect("placed");
            entry[1] = from_y + out[1] - inp[1];
        }
        pos.retain(|id, _| ids.contains(id));
        self.set_positions("Straighten", section, &pos)
    }

    /// Lays the whole section out in columns, following the wires left to right: each node
    /// sits one column right of the furthest node wired into it, a node that only feeds
    /// others sits just left of the first that reads it, and each column is ordered by where
    /// what it is wired to sits. Comment boxes are refitted around the nodes they held. The
    /// layout depends only on the graph's nodes and wires, never on where they were, so
    /// arranging twice changes nothing.
    pub fn auto_arrange(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
    ) -> Result<(), String> {
        let graph = body(self.asset(), section)?;
        let placed = self.placed(registry, section, graph);
        if placed.is_empty() {
            return Ok(());
        }
        let ids: Vec<NodeId> = placed.keys().copied().collect();
        let index: BTreeMap<NodeId, usize> =
            ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let n = ids.len();

        // Wires as edges between nodes, once each, in a fixed order.
        let mut succ: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
        for link in graph.links() {
            if let (Some(&a), Some(&b)) = (index.get(&link.from.0), index.get(&link.to.0))
                && a != b
            {
                succ[a].insert(b);
            }
        }
        let succ = remove_back_edges(&succ);
        let mut pred: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
        for (a, targets) in succ.iter().enumerate() {
            for &b in targets {
                pred[b].insert(a);
            }
        }

        // Columns: longest path from the start, then pulled right to just before the first
        // reader (which keeps a pure node beside what it feeds).
        let order = topological(&succ, &pred);
        let mut rank = vec![0usize; n];
        for &a in &order {
            for &b in &succ[a] {
                rank[b] = rank[b].max(rank[a] + 1);
            }
        }
        for &a in order.iter().rev() {
            if let Some(first) = succ[a].iter().map(|&b| rank[b]).min() {
                rank[a] = rank[a].max(first - 1);
            }
        }
        let columns = rank.iter().copied().max().unwrap_or(0) + 1;
        let mut column: Vec<Vec<usize>> = vec![Vec::new(); columns];
        for a in 0..n {
            column[rank[a]].push(a);
        }

        // Order within columns: sweep right, left and right again, sorting each column by the
        // mean row of what it is wired to (what feeds it first, then what it feeds).
        let mut row = vec![0f64; n];
        let set_rows = |column: &Vec<usize>, row: &mut Vec<f64>| {
            for (i, &a) in column.iter().enumerate() {
                row[a] = i as f64;
            }
        };
        for c in &column {
            set_rows(c, &mut row);
        }
        let mean = |of: &BTreeSet<usize>, row: &Vec<f64>| {
            (!of.is_empty()).then(|| of.iter().map(|&b| row[b]).sum::<f64>() / of.len() as f64)
        };
        for sweep in 0..3 {
            let backwards = sweep == 1;
            let mut cols: Vec<usize> = (0..columns).collect();
            if backwards {
                cols.reverse();
            }
            for c in cols {
                let mut keyed: Vec<(f64, usize)> = column[c]
                    .iter()
                    .map(|&a| {
                        let (first, second) = if backwards {
                            (&succ[a], &pred[a])
                        } else {
                            (&pred[a], &succ[a])
                        };
                        let key = mean(first, &row)
                            .or_else(|| mean(second, &row))
                            .unwrap_or(f64::MAX);
                        (key, a)
                    })
                    .collect();
                keyed.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
                column[c] = keyed.into_iter().map(|(_, a)| a).collect();
                set_rows(&column[c], &mut row);
            }
        }

        // Positions: columns left to right from the graph's top-left; each node as high as
        // its column allows, or level with the pin wired into it.
        let origin = [
            placed
                .values()
                .map(|p| p.node.pos[0])
                .fold(f32::MAX, f32::min),
            placed
                .values()
                .map(|p| p.node.pos[1])
                .fold(f32::MAX, f32::min),
        ];
        let mut pos: BTreeMap<NodeId, [f32; 2]> = BTreeMap::new();
        let mut x = origin[0];
        for c in &column {
            let width = c
                .iter()
                .map(|&a| placed[&ids[a]].size[0])
                .fold(0.0, f32::max);
            let mut cursor = origin[1];
            for &a in c {
                let p = &placed[&ids[a]];
                let level = p.def.as_ref().and_then(|def| {
                    let (inputs, _) = shown_pins(p.node, def);
                    inputs.iter().find_map(|pin| {
                        let link = graph
                            .links()
                            .iter()
                            .find(|l| l.to.0 == p.node.id && l.to.1 == pin.name)?;
                        let from = placed.get(&link.from.0)?;
                        let from_pos = pos.get(&link.from.0)?;
                        let out =
                            pin_offset(from.node, from.def.as_ref()?, &link.from.1, PinDir::Out)?;
                        let inp = pin_offset(p.node, def, &pin.name, PinDir::In)?;
                        Some(from_pos[1] + out[1] - inp[1])
                    })
                });
                let y = level.map_or(cursor, |level| level.max(cursor));
                pos.insert(p.node.id, [x, y]);
                cursor = y + p.size[1] + ROW_GAP;
            }
            x += width.max(REROUTE) + COLUMN_GAP;
        }

        // Comment boxes keep the nodes they held.
        let inside = |c: &ackee_engine::graph::Comment, p: &Placed| {
            p.node.pos[0] >= c.pos[0]
                && p.node.pos[1] >= c.pos[1]
                && p.node.pos[0] + p.size[0] <= c.pos[0] + c.size[0]
                && p.node.pos[1] + p.size[1] <= c.pos[1] + c.size[1]
        };
        let comments: Vec<(NodeId, [f32; 2], [f32; 2])> = graph
            .comments()
            .iter()
            .filter_map(|c| {
                let members: Vec<&Placed> = placed.values().filter(|p| inside(c, p)).collect();
                if members.is_empty() {
                    return None;
                }
                let min = members.iter().fold([f32::MAX; 2], |m, p| {
                    let at = pos[&p.node.id];
                    [m[0].min(at[0]), m[1].min(at[1])]
                });
                let max = members.iter().fold([f32::MIN; 2], |m, p| {
                    let at = pos[&p.node.id];
                    [m[0].max(at[0] + p.size[0]), m[1].max(at[1] + p.size[1])]
                });
                let at = [
                    min[0] - COMMENT_MARGIN,
                    min[1] - COMMENT_MARGIN - COMMENT_TITLE,
                ];
                let size = [
                    max[0] - min[0] + 2.0 * COMMENT_MARGIN,
                    max[1] - min[1] + 2.0 * COMMENT_MARGIN + COMMENT_TITLE,
                ];
                Some((c.id, at, size))
            })
            .collect();

        self.edit("Auto Arrange", None, |asset| {
            let graph = body_mut(asset, section)?;
            for node in graph.nodes_mut() {
                if let Some(at) = pos.get(&node.id) {
                    node.pos = *at;
                }
            }
            for comment in graph.comments_mut() {
                if let Some((_, at, size)) = comments.iter().find(|(id, _, _)| *id == comment.id) {
                    comment.pos = *at;
                    comment.size = *size;
                }
            }
            Ok(())
        })
    }

    fn set_positions(
        &mut self,
        label: &str,
        section: &Section,
        moved: &BTreeMap<NodeId, [f32; 2]>,
    ) -> Result<(), String> {
        self.edit(label, None, |asset| {
            let graph = body_mut(asset, section)?;
            for node in graph.nodes_mut() {
                if let Some(at) = moved.get(&node.id) {
                    node.pos = *at;
                }
            }
            for comment in graph.comments_mut() {
                if let Some(at) = moved.get(&comment.id) {
                    comment.pos = *at;
                }
            }
            Ok(())
        })
    }

    /// Copies the selection (with the wires between its nodes) a little below and to the
    /// right, and answers the copies' ids.
    pub fn duplicate(&mut self, section: &Section, ids: &[NodeId]) -> Result<Vec<NodeId>, String> {
        let text = self.copy(section, ids)?;
        let graph = body(self.asset(), section)?;
        let origin = graph
            .nodes()
            .iter()
            .filter(|n| ids.contains(&n.id))
            .map(|n| n.pos)
            .chain(
                graph
                    .comments()
                    .iter()
                    .filter(|c| ids.contains(&c.id))
                    .map(|c| c.pos),
            )
            .fold([f32::MAX; 2], |m, p| [m[0].min(p[0]), m[1].min(p[1])]);
        if origin[0] == f32::MAX {
            return Err("select something to duplicate".into());
        }
        self.paste_as(
            "Duplicate",
            section,
            &text,
            [origin[0] + 30.0, origin[1] + 30.0],
        )
    }

    /// Makes a new variable `name` of a value pin's type and wires it in: an input reads it
    /// through a Get node (the pin's value becomes the variable's default), an output is
    /// stored by a Set node. Answers the new node.
    pub fn promote_to_variable(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        pin: &PinRef,
        dir: PinDir,
        name: &str,
    ) -> Result<NodeId, String> {
        check_name(self.asset(), name)?;
        let def = self
            .resolve(registry, section, pin.0)
            .ok_or("the node doesn't resolve")?;
        let ty = match def.pin_at(&pin.1, dir).map(|p| &p.kind) {
            Some(PinKind::Value(ty)) => ty.clone(),
            Some(PinKind::Wildcard(_)) => {
                return Err("the pin has no type until something is wired to it".into());
            }
            Some(_) => return Err("only a value pin can become a variable".into()),
            None => match def.split_output(&pin.1) {
                Some((_, _, ty)) if dir == PinDir::Out => ty,
                _ => return Err(format!("the node has no pin `{}`", pin.1)),
            },
        };
        let graph = body(self.asset(), section)?;
        let node = graph.node(pin.0).ok_or("the node is gone")?;
        let offset = pin_offset(node, &def, &pin.1, dir).unwrap_or([0.0, HEADER]);
        let row = HEADER + 0.5 * ROW;
        let (at, default) = match dir {
            PinDir::In => (
                [
                    node.pos[0] - NODE_WIDTH - 60.0,
                    node.pos[1] + offset[1] - row,
                ],
                node.pins.get(&pin.1).cloned(),
            ),
            // A Set's `Value` input is its second row, after `exec`.
            PinDir::Out => (
                [
                    node.pos[0] + NODE_WIDTH + 60.0,
                    node.pos[1] + offset[1] - row - ROW,
                ],
                None,
            ),
        };
        let pin = pin.clone();
        self.edit("Promote to Variable", None, |asset| {
            let mut variable = Variable::new(name, TypeExpr::from_desc(&ty));
            variable.default = default;
            asset.variables.push(variable);
            let graph = body_mut(asset, section)?;
            let id = graph.next_id();
            match dir {
                PinDir::In => {
                    graph
                        .nodes_mut()
                        .push(Node::new(id, format!("self.get.{name}"), at));
                    if let Some(node) = graph.node_mut(pin.0) {
                        node.pins.remove(&pin.1);
                    }
                    graph.links_mut().retain(|l| l.to != pin);
                    graph
                        .links_mut()
                        .push(Link::new(PinRef::new(id, "Value"), pin.clone()));
                }
                PinDir::Out => {
                    graph
                        .nodes_mut()
                        .push(Node::new(id, format!("self.set.{name}"), at));
                    graph
                        .links_mut()
                        .push(Link::new(pin.clone(), PinRef::new(id, "Value")));
                }
            }
            Ok(id)
        })
    }

    /// Shows a struct output as a pin per field. Its wires take the whole struct, so it must
    /// have none.
    pub fn split_pin(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        node: NodeId,
        pin: &str,
    ) -> Result<(), String> {
        let def = self
            .resolve(registry, section, node)
            .ok_or("the node doesn't resolve")?;
        match def.pin_at(pin, PinDir::Out).map(|p| &p.kind) {
            Some(PinKind::Value(TypeDesc::Struct(_))) => {}
            _ => return Err(format!("`{pin}` is not a struct output")),
        }
        let graph = body(self.asset(), section)?;
        if graph
            .links()
            .iter()
            .any(|l| l.from.0 == node && l.from.1 == pin)
        {
            return Err(format!(
                "disconnect `{pin}` first: its wires take the whole struct"
            ));
        }
        self.edit("Split Struct Pin", None, |asset| {
            let graph = body_mut(asset, section)?;
            let node = graph.node_mut(node).ok_or("the node is gone")?;
            node.split.insert(pin.to_owned());
            Ok(())
        })
    }

    /// Splits a struct input into a pin per field (Phase 38c), each taking a wire or a value
    /// of its own. The input's wire takes the whole struct, so it must have none; a value it
    /// had is spread over its fields' pins.
    pub fn split_input(
        &mut self,
        registry: &NodeRegistry,
        section: &Section,
        node: NodeId,
        pin: &str,
    ) -> Result<(), String> {
        let def = self
            .resolve(registry, section, node)
            .ok_or("the node doesn't resolve")?;
        let desc = match def.pin_at(pin, PinDir::In).map(|p| &p.kind) {
            Some(PinKind::Value(TypeDesc::Struct(desc))) => desc.clone(),
            _ => return Err(format!("`{pin}` is not a struct input")),
        };
        let graph = body(self.asset(), section)?;
        if graph
            .links()
            .iter()
            .any(|l| l.to.0 == node && l.to.1 == pin)
        {
            return Err(format!(
                "disconnect `{pin}` first: its wire takes the whole struct"
            ));
        }
        self.edit("Split Struct Pin", None, |asset| {
            let graph = body_mut(asset, section)?;
            let node = graph.node_mut(node).ok_or("the node is gone")?;
            if !node.split_inputs.insert(pin.to_owned()) {
                return Err(format!("`{pin}` is split already"));
            }
            if let Some(PropertyLiteral::Map(fields)) = node.pins.remove(pin) {
                for field in &desc.fields {
                    if let Some(value) = fields.get(&field.name) {
                        node.pins
                            .insert(format!("{pin}.{}", field.name), value.clone());
                    }
                }
            }
            Ok(())
        })
    }

    /// Shows a split struct input as one pin again. Its fields' wires would have nowhere to
    /// go, so it must have none; their values come back together as the struct's.
    pub fn recombine_input(
        &mut self,
        section: &Section,
        node: NodeId,
        pin: &str,
    ) -> Result<(), String> {
        let graph = body(self.asset(), section)?;
        let prefix = format!("{pin}.");
        if graph
            .links()
            .iter()
            .any(|l| l.to.0 == node && l.to.1.starts_with(&prefix))
        {
            return Err(format!("disconnect the fields of `{pin}` first"));
        }
        self.edit("Recombine Struct Pin", None, |asset| {
            let graph = body_mut(asset, section)?;
            let node = graph.node_mut(node).ok_or("the node is gone")?;
            if !node.split_inputs.remove(pin) {
                return Err(format!("`{pin}` is not split"));
            }
            let fields: BTreeMap<String, PropertyLiteral> = node
                .pins
                .iter()
                .filter_map(|(name, value)| {
                    Some((name.strip_prefix(&prefix)?.to_owned(), value.clone()))
                })
                .collect();
            node.pins.retain(|name, _| !name.starts_with(&prefix));
            if !fields.is_empty() {
                node.pins
                    .insert(pin.to_owned(), PropertyLiteral::Map(fields));
            }
            Ok(())
        })
    }

    /// Shows a split struct output as one pin again. Its fields' wires would have nowhere to
    /// go, so it must have none.
    pub fn recombine_pin(
        &mut self,
        section: &Section,
        node: NodeId,
        pin: &str,
    ) -> Result<(), String> {
        let graph = body(self.asset(), section)?;
        let prefix = format!("{pin}.");
        if graph
            .links()
            .iter()
            .any(|l| l.from.0 == node && l.from.1.starts_with(&prefix))
        {
            return Err(format!("disconnect the fields of `{pin}` first"));
        }
        self.edit("Recombine Struct Pin", None, |asset| {
            let graph = body_mut(asset, section)?;
            let node = graph.node_mut(node).ok_or("the node is gone")?;
            if node.split.remove(pin) {
                Ok(())
            } else {
                Err(format!("`{pin}` is not split"))
            }
        })
    }
}

/// The edges left once those that close a cycle are dropped: a depth-first walk from each
/// node in order, dropping edges back to a node still on the walk.
fn remove_back_edges(succ: &[BTreeSet<usize>]) -> Vec<BTreeSet<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    let n = succ.len();
    let mut kept: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    let mut mark = vec![Mark::New; n];
    let has_pred = {
        let mut has = vec![false; n];
        for targets in succ {
            for &b in targets {
                has[b] = true;
            }
        }
        has
    };
    // Walk from the roots first, so a loop back to the start is the edge dropped.
    let starts = (0..n).filter(|&a| !has_pred[a]).chain(0..n);
    for start in starts {
        if mark[start] != Mark::New {
            continue;
        }
        let mut stack: Vec<(usize, Vec<usize>)> =
            vec![(start, succ[start].iter().copied().collect())];
        mark[start] = Mark::Open;
        while let Some((a, next)) = stack.last_mut() {
            let a = *a;
            if next.is_empty() {
                mark[a] = Mark::Done;
                stack.pop();
                continue;
            }
            let b = next.remove(0);
            match mark[b] {
                Mark::Open => {}
                Mark::Done => {
                    kept[a].insert(b);
                }
                Mark::New => {
                    kept[a].insert(b);
                    mark[b] = Mark::Open;
                    stack.push((b, succ[b].iter().copied().collect()));
                }
            }
        }
    }
    kept
}

/// The nodes in an order where every edge points forwards (the graph has no cycles), the
/// lowest-numbered ready node first.
fn topological(succ: &[BTreeSet<usize>], pred: &[BTreeSet<usize>]) -> Vec<usize> {
    let mut waiting: Vec<usize> = pred.iter().map(BTreeSet::len).collect();
    let mut ready: BTreeSet<usize> = (0..succ.len()).filter(|&a| waiting[a] == 0).collect();
    let mut order = Vec::with_capacity(succ.len());
    while let Some(a) = ready.pop_first() {
        order.push(a);
        for &b in &succ[a] {
            waiting[b] -= 1;
            if waiting[b] == 0 {
                ready.insert(b);
            }
        }
    }
    order
}
