//! Material instances and parameter blocks (74c).
//!
//! An instance is a `*.material.ron` whose `parent` names a material graph, or another
//! material file, and whose `parameters` override the graph's: through any depth of parents,
//! the nearest file that sets a parameter wins. Static switches are parameters too, and pick a
//! branch when the material is compiled, so two instances that set a switch differently are
//! two programs; everything else is a value in the material's parameter block, so any number
//! of instances of one graph share its pipelines.
//!
//! On top of the instance, gameplay can set parameters per entity ([`EntityParameters`]): the
//! engine gives such an entity a block of its own over its instance's, the way an Unreal
//! dynamic material instance works. Those values live in a component, so they replicate and
//! replay with everything else.

use std::collections::BTreeMap;

use ackee_scene::format::{GraphParameter, MaterialDesc};
use serde::{Deserialize, Serialize};

use crate::program::{MAX_PARAMETERS, Program};

/// A material instance resolved to its graph and parameters.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterialInstance {
    /// The material graph at the top of the chain, relative to the asset root.
    pub graph: String,
    /// The material files between the instance and the graph, nearest first.
    pub chain: Vec<String>,
    /// Every parameter set anywhere along the chain, the nearest setting winning.
    pub parameters: BTreeMap<String, GraphParameter>,
}

/// The suffix of material graph files.
const GRAPH_SUFFIX: &str = ackee_graph::MATERIAL_GRAPH_EXTENSION;

/// Resolves a material to the graph it is an instance of, or `None` for a template material
/// (one with no `parent`). `load` reads a material file by its path relative to the asset
/// root.
pub fn resolve_instance(
    material: &MaterialDesc,
    load: &dyn Fn(&str) -> Result<MaterialDesc, String>,
) -> Result<Option<MaterialInstance>, String> {
    let Some(mut parent) = material.parent.clone() else {
        return Ok(None);
    };
    let mut instance = MaterialInstance {
        parameters: material.parameters.clone(),
        ..Default::default()
    };
    loop {
        if parent.ends_with(GRAPH_SUFFIX) {
            instance.graph = parent;
            return Ok(Some(instance));
        }
        if instance.chain.contains(&parent) {
            return Err(format!(
                "`{parent}` is its own parent, through {:?}",
                instance.chain
            ));
        }
        let next = load(&parent).map_err(|e| format!("cannot load `{parent}`: {e}"))?;
        for (name, value) in next.parameters {
            instance.parameters.entry(name).or_insert(value);
        }
        instance.chain.push(parent.clone());
        parent = next.parent.ok_or_else(|| {
            format!(
                "`{parent}` is a template material, not a graph or an instance of one: a \
                 material's parent ends in a material graph"
            )
        })?;
    }
}

impl MaterialInstance {
    /// The static switches the instance sets.
    pub fn switches(&self) -> BTreeMap<String, bool> {
        self.parameters
            .iter()
            .filter_map(|(name, value)| match value {
                GraphParameter::Switch(on) => Some((name.clone(), *on)),
                _ => None,
            })
            .collect()
    }
}

/// What a material's uniform carries for its graph: a value per parameter, the global
/// parameters' names, and the texture each slot holds.
#[derive(Debug, Clone, PartialEq)]
pub struct ParameterBlock {
    /// By parameter index; the rest of the block is zero.
    pub values: [[f32; 4]; MAX_PARAMETERS],
    /// Per texture slot: the file and whether it is sRGB. `None` for a slot the graph does
    /// not use, or a texture parameter with no file (it reads white).
    pub textures: [Option<(String, bool)>; 10],
    /// The global parameters the graph reads, by index.
    pub globals: Vec<String>,
    /// Parameters the instance sets that the graph does not have, or sets to the wrong kind
    /// of value: kept so the editor can say so, and otherwise ignored.
    pub warnings: Vec<String>,
}

impl ParameterBlock {
    /// The block for a program with an instance's values over the graph's defaults.
    pub fn new(program: &Program, parameters: &BTreeMap<String, GraphParameter>) -> Self {
        let mut values = [[0.0; 4]; MAX_PARAMETERS];
        for (slot, parameter) in values.iter_mut().zip(&program.parameters) {
            *slot = parameter.default;
        }
        let mut textures: [Option<(String, bool)>; 10] = Default::default();
        for texture in &program.textures {
            if let Some(file) = &texture.default {
                textures[texture.slot as usize] = Some((file.clone(), texture.srgb));
            }
        }
        let mut warnings = Vec::new();
        for (name, value) in parameters {
            match value {
                GraphParameter::Switch(_) => {}
                GraphParameter::Texture(file) => match program.texture(name) {
                    Some(texture) => {
                        textures[texture.slot as usize] = Some((file.clone(), texture.srgb));
                    }
                    None => warnings.push(format!("the graph has no texture parameter `{name}`")),
                },
                GraphParameter::Scalar(x) => match program.parameter(name) {
                    Some(i) if !program.parameters[i].vector => values[i] = [*x, 0.0, 0.0, 0.0],
                    Some(_) => warnings.push(format!("`{name}` is a vector parameter")),
                    None => warnings.push(format!("the graph has no parameter `{name}`")),
                },
                GraphParameter::Vector(v) => match program.parameter(name) {
                    Some(i) if program.parameters[i].vector => values[i] = *v,
                    Some(_) => warnings.push(format!("`{name}` is a scalar parameter")),
                    None => warnings.push(format!("the graph has no parameter `{name}`")),
                },
            }
        }
        Self {
            values,
            textures,
            globals: program.globals.clone(),
            warnings,
        }
    }

    /// Sets one parameter's value; false where the program has no such parameter.
    pub fn set(&mut self, program: &Program, name: &str, value: [f32; 4]) -> bool {
        match program.parameter(name) {
            Some(i) => {
                self.values[i] = if program.parameters[i].vector {
                    value
                } else {
                    [value[0], 0.0, 0.0, 0.0]
                };
                true
            }
            None => false,
        }
    }
}

/// Parameters gameplay sets on one entity, over its material instance's: the per-entity
/// parameter block (74c). A component, so it replicates, saves and replays as components do.
///
/// Values are four floats whatever the parameter; a scalar parameter reads the first. Names
/// the entity's graph does not have are ignored.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EntityParameters {
    pub values: BTreeMap<String, [f32; 4]>,
}

impl ackee_ecs::Component for EntityParameters {}

impl EntityParameters {
    pub fn set(&mut self, name: &str, value: [f32; 4]) {
        self.values.insert(name.to_owned(), value);
    }

    /// The block for an entity: its instance's, with these values over it.
    pub fn apply(&self, program: &Program, base: &ParameterBlock) -> ParameterBlock {
        let mut block = base.clone();
        for (name, value) in &self.values {
            block.set(program, name, *value);
        }
        block
    }

    /// The values as bytes, in name order: what replication sends and a replay records.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(self.values.len() as u32).to_le_bytes());
        for (name, value) in &self.values {
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            for x in value {
                out.extend_from_slice(&x.to_le_bytes());
            }
        }
        out
    }

    /// The inverse of [`EntityParameters::to_bytes`].
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut at = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let slice = bytes.get(at..at + n)?;
            at += n;
            Some(slice)
        };
        let count = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        let mut values = BTreeMap::new();
        for _ in 0..count {
            let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
            let name = String::from_utf8(take(len)?.to_vec()).ok()?;
            let mut value = [0.0f32; 4];
            for x in &mut value {
                *x = f32::from_le_bytes(take(4)?.try_into().ok()?);
            }
            values.insert(name, value);
        }
        Some(Self { values })
    }
}
