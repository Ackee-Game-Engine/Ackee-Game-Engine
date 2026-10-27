//! A `*.pcg.ron` point graph: nodes that make points, filter them, move them, combine them and
//! spawn prefabs or meshes at them.
//!
//! A node names the nodes it reads (`inputs`, in order); the graph is evaluated cell by cell
//! ([`crate::eval`]). The node set:
//!
//! - **Sources** take points from the world: [`Op::Surface`] (Poisson-disk over the ground),
//!   [`Op::Grid`] (a jittered grid over the ground), [`Op::Spline`] (along a spline),
//!   [`Op::Volume`] (a jittered lattice filling a box), [`Op::Mesh`] (over a mesh's surface),
//!   [`Op::Literal`] (fixed points, a pattern for [`Op::Copy`]) and [`Op::Input`] (what a
//!   subgraph is given).
//! - **Attributes:** [`Op::Sample`] reads the ground's attributes (biome, splat) onto points,
//!   [`Op::Noise`] writes fractal noise into one, [`Op::SetAttribute`] a constant, and
//!   [`Op::Density`] scales the density by one.
//! - **Filters:** [`Op::Filter`] by an attribute's range, [`Op::Bounds`] by a box, [`Op::Thin`]
//!   by density (each point kept with that chance), [`Op::Prune`] (no two closer than a radius,
//!   the denser kept), [`Op::Difference`] (none near another set's points).
//! - **Transforms:** [`Op::Transform`] (random yaw, scale and tilt, an offset and a jitter),
//!   [`Op::Project`] (onto the ground).
//! - **Combine:** [`Op::Merge`] and [`Op::Copy`] (a pattern copied onto every target point).
//! - **Graphs:** [`Op::Subgraph`] runs another graph on its input; [`Op::Loop`] runs one again
//!   and again on its own output.
//! - **Spawn:** [`Op::Spawn`] places prefabs or meshes at its input's points.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// What a spawn node places.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Place {
    /// A prefab, by its path under the asset root.
    Prefab(String),
    /// A model (glTF), by its path under the asset root.
    Mesh(String),
}

impl Place {
    pub fn path(&self) -> &str {
        match self {
            Self::Prefab(path) | Self::Mesh(path) => path,
        }
    }
}

fn one() -> f32 {
    1.0
}

fn unit_range() -> (f32, f32) {
    (1.0, 1.0)
}

fn octaves() -> u32 {
    3
}

/// A node's operation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Op {
    // ---- Sources ----------------------------------------------------------------------------
    /// The points a subgraph is given (none at the top level).
    Input,
    /// Poisson-disk points over the ground (Bridson 2007), no two closer than `radius`, kept
    /// half a radius inside each cell so neighbouring cells never crowd each other.
    Surface { radius: f32 },
    /// A grid over the ground, about `spacing` metres apart (a whole number of rows to a
    /// cell), each point moved up to `jitter` of a spacing from its place. Runs on the GPU.
    Grid {
        spacing: f32,
        #[serde(default)]
        jitter: f32,
    },
    /// Points along a spline, `spacing` metres apart along each piece of it, on the curve or
    /// `offset` metres either side of it, each moved up to `jitter` metres. Writes `along`
    /// (metres along its piece) and `piece`.
    Spline {
        spline: String,
        spacing: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default)]
        jitter: f32,
    },
    /// A lattice `spacing` metres apart filling a box (world metres), each point moved up to
    /// `jitter` of a spacing.
    Volume {
        min: [f32; 3],
        max: [f32; 3],
        spacing: f32,
        #[serde(default)]
        jitter: f32,
    },
    /// Points over a mesh's triangles, about one for every `spacing`² square metres of
    /// surface, the mesh placed at `at`. Writes `slope` from each triangle's normal.
    Mesh {
        mesh: String,
        spacing: f32,
        #[serde(default)]
        at: [f32; 3],
    },
    /// Fixed points, relative to nothing: a pattern for [`Op::Copy`].
    Literal { points: Vec<[f32; 3]> },

    // ---- Attributes -------------------------------------------------------------------------
    /// Reads attributes of the ground under each point (`biome`, `splat0`..., whatever the
    /// ground offers) into attributes of the same names.
    Sample { attributes: Vec<String> },
    /// Fractal noise from 0 to 1 into `attribute`: `scale` metres to a feature. Runs on the
    /// GPU.
    Noise {
        attribute: String,
        scale: f32,
        #[serde(default = "octaves")]
        octaves: u32,
    },
    /// A constant into `attribute`.
    SetAttribute { attribute: String, value: f32 },
    /// Multiplies each point's density by `attribute` (when given) and `multiply`.
    Density {
        #[serde(default)]
        attribute: Option<String>,
        #[serde(default = "one")]
        multiply: f32,
    },

    // ---- Filters ----------------------------------------------------------------------------
    /// Keeps the points whose `attribute` is in `min..=max` (or outside it, `invert`).
    Filter {
        attribute: String,
        min: f32,
        max: f32,
        #[serde(default)]
        invert: bool,
    },
    /// Keeps the points inside a box (or outside it, `invert`).
    Bounds {
        min: [f32; 3],
        max: [f32; 3],
        #[serde(default)]
        invert: bool,
    },
    /// Keeps each point with its density as the chance. Runs on the GPU.
    Thin,
    /// No two points closer than `radius`: the denser kept (then the lower key).
    Prune { radius: f32 },
    /// The first input's points not within `radius` of any of the second's.
    Difference { radius: f32 },

    // ---- Transforms -------------------------------------------------------------------------
    /// Per point: yaw added from `yaw` (degrees), scale multiplied from `scale`, tilt up to
    /// `tilt` degrees in a random direction, then moved by `offset` and up to `jitter` along
    /// each axis. Runs on the GPU.
    Transform {
        #[serde(default)]
        yaw: (f32, f32),
        #[serde(default = "unit_range")]
        scale: (f32, f32),
        #[serde(default)]
        tilt: f32,
        #[serde(default)]
        offset: [f32; 3],
        #[serde(default)]
        jitter: [f32; 3],
    },
    /// Onto the ground: height and slope from under each point; points off the ground dropped.
    Project,

    // ---- Combine ----------------------------------------------------------------------------
    /// Every input's points, in input order.
    Merge,
    /// The first input (a pattern, relative to nothing) copied onto each point of the second,
    /// turned by its yaw and grown by its scale.
    Copy,

    // ---- Graphs -----------------------------------------------------------------------------
    /// Another graph (a path beside this one) run on the first input; its `output` node's
    /// points come out, and its spawns are added to this graph's.
    Subgraph { graph: String },
    /// Another graph run `times` times, each run on the last's output (the first on this
    /// node's input), with the iteration in the `iteration` attribute.
    Loop { graph: String, times: u32 },

    // ---- Spawn ------------------------------------------------------------------------------
    /// Places one of `place` (picked by each point's draw) at every input point.
    Spawn { place: Vec<Place> },
}

impl Op {
    /// The op as a `*.pcg.ron` writes it: `Surface(radius: 4.0)`.
    pub fn to_ron(&self) -> String {
        ron::to_string(self).expect("an op serializes")
    }

    /// An op from the text a `*.pcg.ron` writes.
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    /// The op's name, as the catalog and the MCP tools say it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Surface { .. } => "Surface",
            Self::Grid { .. } => "Grid",
            Self::Spline { .. } => "Spline",
            Self::Volume { .. } => "Volume",
            Self::Mesh { .. } => "Mesh",
            Self::Literal { .. } => "Literal",
            Self::Sample { .. } => "Sample",
            Self::Noise { .. } => "Noise",
            Self::SetAttribute { .. } => "SetAttribute",
            Self::Density { .. } => "Density",
            Self::Filter { .. } => "Filter",
            Self::Bounds { .. } => "Bounds",
            Self::Thin => "Thin",
            Self::Prune { .. } => "Prune",
            Self::Difference { .. } => "Difference",
            Self::Transform { .. } => "Transform",
            Self::Project => "Project",
            Self::Merge => "Merge",
            Self::Copy => "Copy",
            Self::Subgraph { .. } => "Subgraph",
            Self::Loop { .. } => "Loop",
            Self::Spawn { .. } => "Spawn",
        }
    }

    /// How many inputs it reads: `(least, most)`.
    pub fn arity(&self) -> (usize, usize) {
        match self {
            Self::Input
            | Self::Surface { .. }
            | Self::Grid { .. }
            | Self::Spline { .. }
            | Self::Volume { .. }
            | Self::Mesh { .. }
            | Self::Literal { .. } => (0, 0),
            Self::Merge => (1, usize::MAX),
            Self::Difference { .. } | Self::Copy => (2, 2),
            Self::Subgraph { .. } | Self::Loop { .. } => (0, 1),
            _ => (1, 1),
        }
    }

    /// Whether the GPU runs it ([`crate::gpu`]).
    pub fn on_gpu(&self) -> bool {
        matches!(
            self,
            Self::Grid { .. } | Self::Noise { .. } | Self::Thin | Self::Transform { .. }
        )
    }
}

/// Every op with its default settings, for the catalog (the editor's *Add* menu, MCP's
/// `pcg.nodes`).
pub fn catalog() -> Vec<(Op, &'static str)> {
    vec![
        (Op::Input, "The points a subgraph is given."),
        (
            Op::Surface { radius: 4.0 },
            "Poisson-disk points over the ground.",
        ),
        (
            Op::Grid {
                spacing: 4.0,
                jitter: 0.5,
            },
            "A jittered grid over the ground (GPU).",
        ),
        (
            Op::Spline {
                spline: "path.spline.ron".into(),
                spacing: 4.0,
                offset: 0.0,
                jitter: 0.0,
            },
            "Points along a spline.",
        ),
        (
            Op::Volume {
                min: [0.0; 3],
                max: [16.0; 3],
                spacing: 4.0,
                jitter: 0.5,
            },
            "A lattice filling a box.",
        ),
        (
            Op::Mesh {
                mesh: "models/rock.glb".into(),
                spacing: 1.0,
                at: [0.0; 3],
            },
            "Points over a mesh's surface.",
        ),
        (
            Op::Literal {
                points: vec![[0.0; 3]],
            },
            "Fixed points: a pattern to copy.",
        ),
        (
            Op::Sample {
                attributes: vec!["biome".into()],
            },
            "The ground's attributes onto points.",
        ),
        (
            Op::Noise {
                attribute: "noise".into(),
                scale: 32.0,
                octaves: 3,
            },
            "Fractal noise into an attribute (GPU).",
        ),
        (
            Op::SetAttribute {
                attribute: "value".into(),
                value: 1.0,
            },
            "A constant into an attribute.",
        ),
        (
            Op::Density {
                attribute: Some("noise".into()),
                multiply: 1.0,
            },
            "Scales the density by an attribute.",
        ),
        (
            Op::Filter {
                attribute: "slope".into(),
                min: 0.0,
                max: 30.0,
                invert: false,
            },
            "Keeps points by an attribute's range.",
        ),
        (
            Op::Bounds {
                min: [0.0; 3],
                max: [16.0; 3],
                invert: false,
            },
            "Keeps points by a box.",
        ),
        (
            Op::Thin,
            "Keeps each point with its density as the chance (GPU).",
        ),
        (
            Op::Prune { radius: 2.0 },
            "No two points closer than a radius.",
        ),
        (
            Op::Difference { radius: 2.0 },
            "Drops points near another set's.",
        ),
        (
            Op::Transform {
                yaw: (0.0, 360.0),
                scale: (0.8, 1.2),
                tilt: 0.0,
                offset: [0.0; 3],
                jitter: [0.0; 3],
            },
            "Random yaw, scale and tilt, an offset (GPU).",
        ),
        (Op::Project, "Onto the ground."),
        (Op::Merge, "Every input's points."),
        (Op::Copy, "A pattern copied onto every target point."),
        (
            Op::Subgraph {
                graph: "cluster.pcg.ron".into(),
            },
            "Runs another graph on the input.",
        ),
        (
            Op::Loop {
                graph: "grow.pcg.ron".into(),
                times: 2,
            },
            "Runs another graph again and again.",
        ),
        (
            Op::Spawn {
                place: vec![Place::Prefab("prefabs/tree.prefab.ron".into())],
            },
            "Places prefabs or meshes at the points.",
        ),
    ]
}

/// One node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Unique in its graph: also the node's salt, so its draws stay its own.
    pub id: String,
    pub op: Op,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// Where the editor's canvas draws it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 2]>,
}

fn cell() -> f32 {
    64.0
}

/// A `*.pcg.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointGraph {
    /// The seed a run uses unless it is given one (a volume's own seed).
    #[serde(default)]
    pub seed: u32,
    /// Metres along a side of a cell: each is generated on its own from its own seed.
    #[serde(default = "cell")]
    pub cell: f32,
    pub nodes: Vec<Node>,
    /// The node whose points a subgraph gives back (none for a top-level graph).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

impl Default for PointGraph {
    fn default() -> Self {
        Self {
            seed: 0,
            cell: cell(),
            nodes: Vec::new(),
            output: None,
        }
    }
}

impl PointGraph {
    pub fn parse(text: &str) -> Result<Self, String> {
        let graph: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        graph.validate()?;
        Ok(graph)
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a point graph serializes")
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// Checks the graph: unique ids, inputs that exist and are as many as each op reads, no
    /// cycles, sizes that are positive.
    pub fn validate(&self) -> Result<(), String> {
        if self.cell.is_nan() || self.cell <= 0.0 {
            return Err("a point graph needs a cell size above zero".into());
        }
        let mut ids = BTreeSet::new();
        for node in &self.nodes {
            if node.id.is_empty() {
                return Err("every node needs an id".into());
            }
            if !ids.insert(node.id.as_str()) {
                return Err(format!("two nodes are called `{}`", node.id));
            }
        }
        for node in &self.nodes {
            let (least, most) = node.op.arity();
            if node.inputs.len() < least || node.inputs.len() > most {
                let takes = if least == most {
                    format!("{least}")
                } else if most == usize::MAX {
                    format!("at least {least}")
                } else {
                    format!("{least} to {most}")
                };
                return Err(format!(
                    "`{}` ({}) reads {} inputs; it takes {takes}",
                    node.id,
                    node.op.kind(),
                    node.inputs.len(),
                ));
            }
            for input in &node.inputs {
                if !ids.contains(input.as_str()) {
                    return Err(format!(
                        "`{}` reads `{input}`, which is not a node",
                        node.id
                    ));
                }
            }
            let positive = |what: &str, v: f32| {
                if v.is_nan() || v <= 0.0 {
                    Err(format!("`{}` needs a {what} above zero", node.id))
                } else {
                    Ok(())
                }
            };
            match &node.op {
                Op::Surface { radius } | Op::Prune { radius } => positive("radius", *radius)?,
                Op::Difference { radius } => positive("radius", *radius)?,
                Op::Grid { spacing, .. }
                | Op::Spline { spacing, .. }
                | Op::Volume { spacing, .. }
                | Op::Mesh { spacing, .. } => positive("spacing", *spacing)?,
                Op::Noise { scale, .. } => positive("scale", *scale)?,
                Op::Spawn { place } if place.is_empty() => {
                    return Err(format!("`{}` spawns nothing", node.id));
                }
                Op::Loop { times, .. } if *times > 64 => {
                    return Err(format!("`{}` loops {times} times; 64 at most", node.id));
                }
                _ => {}
            }
        }
        if let Some(output) = &self.output
            && !ids.contains(output.as_str())
        {
            return Err(format!("the output `{output}` is not a node"));
        }
        self.order().map(|_| ())
    }

    /// The nodes in an order where each comes after the nodes it reads (ties in file order).
    pub fn order(&self) -> Result<Vec<usize>, String> {
        let index: BTreeMap<&str, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        // 0 unvisited, 1 on the path, 2 done.
        let mut state = vec![0u8; self.nodes.len()];
        let mut out = Vec::with_capacity(self.nodes.len());
        fn visit(
            graph: &PointGraph,
            index: &BTreeMap<&str, usize>,
            i: usize,
            state: &mut [u8],
            out: &mut Vec<usize>,
        ) -> Result<(), String> {
            match state[i] {
                2 => return Ok(()),
                1 => return Err(format!("`{}` reads its own output", graph.nodes[i].id)),
                _ => {}
            }
            state[i] = 1;
            for input in &graph.nodes[i].inputs {
                if let Some(&j) = index.get(input.as_str()) {
                    visit(graph, index, j, state, out)?;
                }
            }
            state[i] = 2;
            out.push(i);
            Ok(())
        }
        for i in 0..self.nodes.len() {
            visit(self, &index, i, &mut state, &mut out)?;
        }
        Ok(out)
    }

    /// The subgraph files its nodes name.
    pub fn subgraphs(&self) -> Vec<&str> {
        self.nodes
            .iter()
            .filter_map(|n| match &n.op {
                Op::Subgraph { graph } | Op::Loop { graph, .. } => Some(graph.as_str()),
                _ => None,
            })
            .collect()
    }

    /// A fresh node id from `stem`: `stem`, `stem_2`, `stem_3`...
    pub fn fresh_id(&self, stem: &str) -> String {
        let stem = if stem.is_empty() { "node" } else { stem };
        if self.node(stem).is_none() {
            return stem.to_owned();
        }
        (2..)
            .map(|n| format!("{stem}_{n}"))
            .find(|id| self.node(id).is_none())
            .expect("an unused id")
    }

    /// Removes a node and every wire to it.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.nodes.len();
        self.nodes.retain(|n| n.id != id);
        for node in &mut self.nodes {
            node.inputs.retain(|i| i != id);
        }
        if self.output.as_deref() == Some(id) {
            self.output = None;
        }
        self.nodes.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_graph_round_trips_and_is_checked() {
        let text = r#"(seed: 3, cell: 32.0, nodes: [
            (id: "ground", op: Surface(radius: 3.0)),
            (id: "noise", op: Noise(attribute: "n", scale: 20.0), inputs: ["ground"]),
            (id: "trees", op: Spawn(place: [Prefab("prefabs/tree.prefab.ron")]), inputs: ["noise"]),
        ])"#;
        let graph = PointGraph::parse(text).unwrap();
        assert_eq!(PointGraph::parse(&graph.to_ron()).unwrap(), graph);
        assert_eq!(graph.order().unwrap(), vec![0, 1, 2]);
        assert!(PointGraph::parse(&text.replace("[\"ground\"]", "[\"nowhere\"]")).is_err());
        assert!(PointGraph::parse(&text.replace("radius: 3.0", "radius: 0.0")).is_err());
        let cyclic = r#"(nodes: [
            (id: "a", op: Thin, inputs: ["b"]),
            (id: "b", op: Thin, inputs: ["a"]),
        ])"#;
        assert!(
            PointGraph::parse(cyclic)
                .unwrap_err()
                .contains("its own output")
        );
        let unfed = r#"(nodes: [(id: "a", op: Thin)])"#;
        assert!(PointGraph::parse(unfed).is_err());
        // Every op in the catalog is one the format reads back.
        for (op, _) in catalog() {
            let text = ron::to_string(&op).unwrap();
            assert_eq!(ron::from_str::<Op>(&text).unwrap(), op);
        }
    }
}
