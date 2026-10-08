//! Editing a behaviour graph's tree (Phase 45a), and what of it is running in play.
//!
//! A tree is edited node by node, each change one undo step of the graph document: add a
//! child, remove a node with what is under it, move a node among its siblings, and change a
//! node's name, kind, decorators or completion. The debugger side reads the agents in play:
//! which ones run a tree file, and the running branch of each, which the tree panel highlights.

use std::path::{Path, PathBuf};

use ackee_engine::behaviour::{Behaviour, BranchChange};
use ackee_engine::ecs::Entity;
use ackee_engine::graph::NodeId;
use ackee_engine::graph::behaviour::{Task, TreeNode, TreeNodeKind};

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

impl GraphDocument {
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
}
