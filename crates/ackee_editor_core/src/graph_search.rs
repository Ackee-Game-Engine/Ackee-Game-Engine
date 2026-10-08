//! Searching every graph of a project (Phase 38c): node titles and keys, node notes,
//! comment boxes, variables, functions, macros, event graphs and declared types, in graph
//! files whether or not they are open. Matching ignores case; a whole-word or leading match
//! ranks above one inside a word.

use std::path::{Path, PathBuf};

use ackee_engine::graph::{
    ANIMATION_GRAPH_EXTENSION, GRAPH_EXTENSION, GraphAsset, GraphContext, NodeId, NodeRegistry,
    Section,
};

/// What a hit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HitKind {
    Node,
    Note,
    Comment,
    Variable,
    Function,
    Macro,
    EventGraph,
    Type,
}

/// Something in a graph file that matched.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphHit {
    pub path: PathBuf,
    /// Where it is; [`Section::Asset`] for a declared type.
    pub section: Section,
    /// The node or comment box, for hits inside a section.
    pub node: Option<NodeId>,
    pub kind: HitKind,
    /// The text that matched.
    pub text: String,
    /// Higher is better.
    pub score: i32,
}

/// How well `text` matches `query` (already lowercase): 3 for the whole text, 2 for its
/// start or a word's, 1 inside a word.
fn score(query: &str, text: &str) -> Option<i32> {
    let lower = text.to_lowercase();
    let at = lower.find(query)?;
    Some(if lower == query {
        3
    } else if at == 0
        || !lower[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
    {
        2
    } else {
        1
    })
}

/// The graph files under `root`, sorted. Hidden directories (`.ackee`, `.git`) and build
/// output (`target`) are skipped.
pub fn graph_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.starts_with('.') && name != "target" {
                    walk(&path, out);
                }
            } else if name.ends_with(GRAPH_EXTENSION) || name.ends_with(ANIMATION_GRAPH_EXTENSION) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out.sort();
    out
}

/// Searches one graph. With a registry, nodes match by title as well as key.
pub fn search_graph(
    path: &Path,
    asset: &GraphAsset,
    registry: Option<&NodeRegistry>,
    query: &str,
) -> Vec<GraphHit> {
    let query = query.trim().to_lowercase();
    let mut hits = Vec::new();
    if query.is_empty() {
        return hits;
    }
    let mut hit = |section: &Section, node: Option<NodeId>, kind: HitKind, text: &str| {
        if let Some(score) = score(&query, text) {
            hits.push(GraphHit {
                path: path.to_owned(),
                section: section.clone(),
                node,
                kind,
                text: text.to_owned(),
                score,
            });
        }
    };
    for variable in &asset.variables {
        hit(
            &Section::Variable(variable.name.clone()),
            None,
            HitKind::Variable,
            &variable.name,
        );
    }
    for function in &asset.functions {
        hit(
            &Section::Function(function.name.clone()),
            None,
            HitKind::Function,
            &function.name,
        );
    }
    for macro_def in &asset.macros {
        hit(
            &Section::Macro(macro_def.name.clone()),
            None,
            HitKind::Macro,
            &macro_def.name,
        );
    }
    for graph in &asset.event_graphs {
        hit(
            &Section::EventGraph(graph.name.clone()),
            None,
            HitKind::EventGraph,
            &graph.name,
        );
    }
    for name in asset
        .structs
        .iter()
        .map(|s| &s.name)
        .chain(asset.enums.iter().map(|e| &e.name))
        .chain(asset.events.iter().map(|e| &e.name))
    {
        hit(&Section::Asset, None, HitKind::Type, name);
    }
    for (section, body) in asset.bodies() {
        let ctx = GraphContext::new(asset, &section);
        for node in body.nodes() {
            let title = registry
                .and_then(|r| r.resolve(node, &ctx).ok())
                .map(|def| def.title);
            // One hit per node: the better of its title and key.
            let best = [title.as_deref(), Some(node.key.as_str())]
                .into_iter()
                .flatten()
                .filter_map(|text| score(&query, text).map(|s| (s, text.to_owned())))
                .max_by_key(|(s, _)| *s);
            if let Some((_, text)) = best {
                hit(&section, Some(node.id), HitKind::Node, &text);
            }
            if let Some(note) = &node.comment {
                hit(&section, Some(node.id), HitKind::Note, note);
            }
        }
        for comment in body.comments() {
            hit(&section, Some(comment.id), HitKind::Comment, &comment.text);
        }
    }
    hits
}

/// Searches every graph file under `root`, best matches first (then by file, section and
/// node, so the order is stable). Files that don't load are skipped.
pub fn search_project(root: &Path, registry: Option<&NodeRegistry>, query: &str) -> Vec<GraphHit> {
    let mut hits: Vec<GraphHit> = graph_files(root)
        .into_iter()
        .filter_map(|path| {
            let asset = GraphAsset::load(&path).ok()?;
            Some(search_graph(&path, &asset, registry, query))
        })
        .flatten()
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.node.cmp(&b.node))
            .then_with(|| a.text.cmp(&b.text))
    });
    hits
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn whole_and_leading_matches_rank_first() {
        assert_eq!(score("health", "Health"), Some(3));
        assert_eq!(score("health", "max health"), Some(2));
        assert_eq!(score("health", "self.get.health"), Some(2));
        assert_eq!(score("ealth", "health"), Some(1));
        assert_eq!(score("mana", "health"), None);
    }
}
