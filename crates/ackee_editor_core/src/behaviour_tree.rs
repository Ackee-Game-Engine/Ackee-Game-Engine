//! Editing a behaviour graph's tree (Phase 45a), and what of it is running in play.
//!
//! A tree is edited node by node, each change one undo step of the graph document: add a
//! child, remove a node with what is under it, move a node among its siblings, and change a
//! node's name, kind, decorators or completion. The debugger side reads the agents in play:
//! which ones run a tree file, and the running branch of each, which the tree panel highlights.
//!
//! Phase 87f lays the tree out on a canvas ([`tree_layout`]): each node a box, a parent centred
//! over its children, siblings left to right in priority order, so the panel draws the tree as
//! a tree and finds the node under the pointer ([`node_at`]). Phase 87a adds the same for state
//! graphs: the machine replaced as one undo step, and the entities in play running it, their
//! state and their last changes.

use std::path::{Path, PathBuf};

use ackee_engine::behaviour::{Behaviour, BranchChange};
use ackee_engine::ecs::Entity;
use ackee_engine::graph::NodeId;
use ackee_engine::graph::behaviour::{Task, TreeNode, TreeNodeKind};
use ackee_engine::graph::state_graph::{StateChange, StateGraph};

use crate::editor::Editor;
use crate::graph_editor::GraphDocument;

/// Finds a node of the tree to change.
fn node_mut(tree: &mut TreeNode, id: NodeId) -> Option<&mut TreeNode> {
    if tree.id == id {
        return Some(tree);
    }
    tree.children.iter_mut().find_map(|c| node_mut(c, id))
}

/// The parent of `id`, and `id`'s index among its children.
fn parent_mut(tree: &mut TreeNode, id: NodeId) -> Option<(&mut TreeNode, usize)> {
    if let Some(index) = tree.children.iter().position(|c| c.id == id) {
        return Some((tree, index));
    }
    tree.children.iter_mut().find_map(|c| parent_mut(c, id))
}

/// Where a node sits on the tree canvas: its box's left edge and top, in canvas units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeBox {
    pub id: NodeId,
    pub x: f32,
    pub y: f32,
    /// How deep it is: the root is 0.
    pub depth: usize,
    /// Its parent's id; `None` for the root.
    pub parent: Option<NodeId>,
}

/// A node box's width and height on the canvas, and the gaps between boxes.
pub const TREE_BOX: (f32, f32) = (160.0, 48.0);
pub const TREE_GAP: (f32, f32) = (24.0, 56.0);

/// Lays a tree out on the canvas, depth first in file order: leaves take the next slot left to
/// right, a parent is centred over its first and last children, and each level is a row. The
/// same tree always lays out the same.
pub fn tree_layout(tree: &TreeNode) -> Vec<TreeBox> {
    fn place(
        node: &TreeNode,
        depth: usize,
        parent: Option<NodeId>,
        next: &mut f32,
        out: &mut Vec<TreeBox>,
    ) -> f32 {
        let index = out.len();
        out.push(TreeBox {
            id: node.id,
            x: 0.0,
            y: depth as f32 * (TREE_BOX.1 + TREE_GAP.1),
            depth,
            parent,
        });
        let x = if node.children.is_empty() {
            let x = *next;
            *next += TREE_BOX.0 + TREE_GAP.0;
            x
        } else {
            let xs: Vec<f32> = node
                .children
                .iter()
                .map(|c| place(c, depth + 1, Some(node.id), next, out))
                .collect();
            (xs[0] + xs[xs.len() - 1]) * 0.5
        };
        out[index].x = x;
        x
    }
    let mut out = Vec::new();
    place(tree, 0, None, &mut 0.0, &mut out);
    out
}

/// The node whose box holds a canvas point.
pub fn node_at(layout: &[TreeBox], x: f32, y: f32) -> Option<NodeId> {
    layout
        .iter()
        .find(|b| x >= b.x && x <= b.x + TREE_BOX.0 && y >= b.y && y <= b.y + TREE_BOX.1)
        .map(|b| b.id)
}

impl GraphDocument {
    /// Whether this is a state graph (Phase 87a), which has a machine and no event graphs.
    pub fn is_state_machine(&self) -> bool {
        self.asset().is_state_machine()
    }

    /// The machine, when there is one.
    pub fn machine(&self) -> Option<&StateGraph> {
        self.asset().machine.as_ref()
    }

    /// Replaces the machine, one undo step; it must check (states, transitions, functions).
    pub fn set_machine(&mut self, machine: StateGraph) -> Result<(), String> {
        if !self.is_state_machine() {
            return Err("only a state graph has a machine".into());
        }
        let mut probe = self.asset().clone();
        probe.machine = Some(machine.clone());
        let problems = ackee_engine::graph::state_graph::check_machine(&probe);
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        self.edit("Change Machine", None, move |asset| {
            asset.machine = Some(machine);
            Ok(())
        })
    }

    /// Whether this is a behaviour graph, which has a tree and no event graphs.
    pub fn is_behaviour(&self) -> bool {
        self.asset().is_behaviour()
    }

    fn behaviour_only(&self) -> Result<(), String> {
        if self.is_behaviour() {
            Ok(())
        } else {
            Err("only a behaviour graph has a tree".into())
        }
    }

    /// The tree, when there is one.
    pub fn tree(&self) -> Option<&TreeNode> {
        self.asset().tree.as_ref()
    }

    /// An id no node of the tree has.
    fn fresh_tree_id(&self) -> NodeId {
        let highest = self
            .tree()
            .map(|t| t.walk().iter().map(|n| n.id.0).max().unwrap_or(0))
            .unwrap_or(0);
        NodeId(highest + 1)
    }

    /// Adds a node of `kind` as the last child of `parent` (a composite), or as the root of a
    /// tree that has none. Its id.
    pub fn add_tree_node(
        &mut self,
        parent: Option<NodeId>,
        kind: TreeNodeKind,
    ) -> Result<NodeId, String> {
        self.behaviour_only()?;
        let id = self.fresh_tree_id();
        self.edit("Add Tree Node", None, move |asset| {
            let node = TreeNode::new(id.0, kind);
            match (parent, asset.tree.as_mut()) {
                (None, None) => asset.tree = Some(node),
                (None, Some(_)) => return Err("the tree has a root already".into()),
                (Some(parent), Some(tree)) => {
                    let parent =
                        node_mut(tree, parent).ok_or_else(|| format!("no tree node {parent}"))?;
                    if matches!(parent.kind, TreeNodeKind::Task(_)) {
                        return Err("a task has no children".into());
                    }
                    parent.children.push(node);
                }
                (Some(parent), None) => return Err(format!("no tree node {parent}")),
            }
            Ok(id)
        })
    }

    /// Removes a node and everything under it.
    pub fn remove_tree_node(&mut self, id: NodeId) -> Result<(), String> {
        self.behaviour_only()?;
        self.edit("Remove Tree Node", None, move |asset| {
            let tree = asset.tree.as_mut().ok_or("the graph has no tree")?;
            if tree.id == id {
                asset.tree = None;
                return Ok(());
            }
            let (parent, index) =
                parent_mut(tree, id).ok_or_else(|| format!("no tree node {id}"))?;
            parent.children.remove(index);
            Ok(())
        })
    }

    /// Moves a node one place earlier (higher priority) or later among its siblings.
    pub fn move_tree_node(&mut self, id: NodeId, earlier: bool) -> Result<(), String> {
        self.behaviour_only()?;
        self.edit("Move Tree Node", None, move |asset| {
            let tree = asset.tree.as_mut().ok_or("the graph has no tree")?;
            let (parent, index) =
                parent_mut(tree, id).ok_or_else(|| format!("no tree node {id}"))?;
            let to = if earlier {
                index.checked_sub(1)
            } else {
                (index + 1 < parent.children.len()).then_some(index + 1)
            };
            if let Some(to) = to {
                parent.children.swap(index, to);
            }
            Ok(())
        })
    }

    /// Changes one node: its name, kind, decorators or completion. A task keeps no children.
    pub fn set_tree_node(
        &mut self,
        id: NodeId,
        change: impl FnOnce(&mut TreeNode),
    ) -> Result<(), String> {
        self.behaviour_only()?;
        self.edit("Change Tree Node", None, move |asset| {
            let tree = asset.tree.as_mut().ok_or("the graph has no tree")?;
            let node = node_mut(tree, id).ok_or_else(|| format!("no tree node {id}"))?;
            change(node);
            node.id = id;
            if matches!(node.kind, TreeNodeKind::Task(_)) && !node.children.is_empty() {
                return Err("a task has no children".into());
            }
            Ok(())
        })
    }
}

/// A short line for a tree node: its label, kind and decorators, as the panel lists it.
pub fn describe(node: &TreeNode) -> String {
    let kind = match &node.kind {
        TreeNodeKind::Selector => "selector".to_owned(),
        TreeNodeKind::Sequence => "sequence".to_owned(),
        TreeNodeKind::Parallel(policy) => format!("parallel ({policy:?})").to_lowercase(),
        TreeNodeKind::Task(Task::Function(_)) => "function".to_owned(),
        TreeNodeKind::Task(Task::Wait(_)) => "wait".to_owned(),
        TreeNodeKind::Task(Task::Latent { .. }) => "latent".to_owned(),
        TreeNodeKind::Task(Task::External(_)) => "external".to_owned(),
        TreeNodeKind::Task(Task::Ability(_)) => "ability".to_owned(),
    };
    let decorators: Vec<String> = node
        .decorators
        .iter()
        .map(|d| ron::to_string(d).unwrap_or_default())
        .collect();
    if decorators.is_empty() {
        format!("{}  [{kind}]", node.label())
    } else {
        format!("{}  [{kind}]  {}", node.label(), decorators.join(" "))
    }
}

impl Editor {
    /// The project's behaviour graphs, sorted by path. Like animation graphs they are assets
    /// an agent's `behaviour` section names, so they come out of the asset directory.
    pub fn behaviour_graph_files(&self) -> Vec<PathBuf> {
        fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path
                    .to_string_lossy()
                    .ends_with(ackee_engine::graph::behaviour::BEHAVIOUR_GRAPH_EXTENSION)
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        collect(self.asset_root(), &mut files);
        files.sort();
        files
    }

    /// The agents in play running the tree at `path` (an absolute path or one relative to the
    /// asset directory), in entity order.
    pub fn behaviour_agents(&self, path: &Path) -> Vec<Entity> {
        let root = self.asset_root();
        let mut agents: Vec<Entity> = self
            .world()
            .query_ref::<(Entity, &Behaviour)>()
            .filter(|(_, b)| root.join(&b.path) == path || Path::new(&b.path) == path)
            .map(|(e, _)| e)
            .collect();
        agents.sort_by_key(|e| e.index());
        agents
    }

    /// The running branch of an agent's tree in play, depth first: what the tree panel
    /// highlights.
    pub fn behaviour_branch(&self, agent: Entity) -> Vec<NodeId> {
        ackee_engine::behaviour::running_branch(self.world(), agent)
    }

    /// The ticks an agent's running branch changed on, oldest first.
    pub fn behaviour_trace(&self, agent: Entity) -> Vec<BranchChange> {
        ackee_engine::behaviour::branch_trace(self.world(), agent)
    }

    /// The entities in play running the state graph at `path` (absolute or relative to the
    /// asset directory), in entity order (Phase 87a).
    pub fn state_machine_agents(&self, path: &Path) -> Vec<Entity> {
        let root = self.asset_root();
        let mut agents: Vec<Entity> = self
            .world()
            .query_ref::<(Entity, &ackee_engine::state_machines::StateMachine)>()
            .filter(|(_, m)| root.join(&m.path) == path || Path::new(&m.path) == path)
            .map(|(e, _)| e)
            .collect();
        agents.sort_by_key(|e| e.index());
        agents
    }

    /// The state an entity's machine is in, in play: what the state panel lights.
    pub fn state_of(&self, agent: Entity) -> Option<String> {
        ackee_engine::state_machines::current_state(self.world(), agent)
    }

    /// An entity's machine's last changes, oldest first.
    pub fn state_changes(&self, agent: Entity) -> Vec<StateChange> {
        ackee_engine::state_machines::state_trace(self.world(), agent)
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    /// Phase 87f: the canvas puts a parent over its children, siblings in priority order, one
    /// row a level, and finds a node from a point in its box.
    #[test]
    fn a_tree_lays_out_parents_over_children_the_same_every_time() {
        let tree = TreeNode::new(1, TreeNodeKind::Selector).with_children(vec![
            TreeNode::new(2, TreeNodeKind::Sequence).with_children(vec![
                TreeNode::new(3, TreeNodeKind::Task(Task::Wait(1.0))),
                TreeNode::new(4, TreeNodeKind::Task(Task::External("bite".into()))),
            ]),
            TreeNode::new(5, TreeNodeKind::Task(Task::Wait(2.0))),
        ]);
        let layout = tree_layout(&tree);
        assert_eq!(layout, tree_layout(&tree));
        let at = |id: u32| *layout.iter().find(|b| b.id == NodeId(id)).unwrap();
        let step = TREE_BOX.0 + TREE_GAP.0;
        assert_eq!((at(3).x, at(4).x, at(5).x), (0.0, step, 2.0 * step));
        assert_eq!(at(2).x, step * 0.5, "over its children");
        assert_eq!(at(1).x, (at(2).x + at(5).x) * 0.5);
        assert_eq!(at(4).parent, Some(NodeId(2)));
        assert_eq!(at(4).depth, 2);
        assert!(at(4).y > at(2).y && at(2).y > at(1).y);
        assert_eq!(
            node_at(&layout, at(4).x + 5.0, at(4).y + 5.0),
            Some(NodeId(4))
        );
        assert_eq!(node_at(&layout, -50.0, 0.0), None);
    }
}
