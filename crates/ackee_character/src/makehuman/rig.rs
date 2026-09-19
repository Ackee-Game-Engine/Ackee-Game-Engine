//! MakeHuman's rig description and its skin weights, both JSON.
//!
//! # Where a joint is
//!
//! A bone's head and its tail each name a *strategy* for finding the point on the mesh, and
//! that is the whole reason the rig is worth reading rather than approximating: the positions
//! are measured off the figure, so a rig fitted to a short, heavy character is a short, heavy
//! character's rig.
//!
//! - `CUBE` names one of the base's `joint-*` groups — eight vertices around the joint — and
//!   the point is their mean.
//! - `VERTEX` names one vertex.
//! - `MEAN` names several and takes their mean.
//!
//! Each also carries a `default_position`, which is where the point sits on MakeHuman's own
//! default human. This module ignores it and measures: a `default_position` is right for one
//! figure and every slider moves away from it.
//!
//! # What is dropped
//!
//! A bone's `roll` is its rotation about its own length, which matters to a rig whose bones
//! have a local axis and does not to this engine's, whose rest pose is a translation from the
//! parent with no rotation of its own. The inverse bind matrices are recomputed from the rest
//! globals either way, so the skinning is the same; what is lost is that a clip authored
//! against MakeHuman's own bone axes will not play without retargeting, which is what the
//! retarget profile is for.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_asset::animation::{Joint, JointPose, Skeleton};
use glam::{Mat4, Vec3};
use serde::Deserialize;

use super::MakeHumanError;

/// One end of a bone.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Endpoint {
    pub strategy: String,
    #[serde(default)]
    pub cube_name: Option<String>,
    #[serde(default)]
    pub vertex_index: Option<u32>,
    #[serde(default)]
    pub vertex_indices: Option<Vec<u32>>,
}

/// One bone of `rig.*.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Bone {
    pub head: Endpoint,
    pub tail: Endpoint,
    #[serde(default)]
    pub parent: String,
}

/// A whole rig file: bone name to bone.
pub type RigFile = BTreeMap<String, Bone>;

/// A whole weights file.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct WeightsFile {
    #[serde(default)]
    pub weights: BTreeMap<String, Vec<(u32, f32)>>,
}

/// Where the vertices of each named group are, which is what a `CUBE` strategy is resolved
/// against.
pub type VertexGroups = BTreeMap<String, Vec<u32>>;

/// The vertex groups as `basemesh_vertex_groups.json` writes them: runs of `[first, last]`,
/// both ends included.
pub fn parse_groups(text: &str, path: &Path) -> Result<VertexGroups, MakeHumanError> {
    let runs: BTreeMap<String, Vec<(u32, u32)>> =
        serde_json::from_str(text).map_err(|error| MakeHumanError::Json {
            path: path.to_owned(),
            message: error.to_string(),
        })?;
    Ok(runs
        .into_iter()
        .map(|(name, runs)| {
            let mut vertices: Vec<u32> = runs
                .into_iter()
                .flat_map(|(first, last)| first..=last.max(first))
                .collect();
            vertices.sort_unstable();
            vertices.dedup();
            (name, vertices)
        })
        .collect())
}

pub fn parse_rig(text: &str, path: &Path) -> Result<RigFile, MakeHumanError> {
    serde_json::from_str(text).map_err(|error| MakeHumanError::Json {
        path: path.to_owned(),
        message: error.to_string(),
    })
}

pub fn parse_weights(text: &str, path: &Path) -> Result<WeightsFile, MakeHumanError> {
    serde_json::from_str(text).map_err(|error| MakeHumanError::Json {
        path: path.to_owned(),
        message: error.to_string(),
    })
}

/// The bones in an order a skeleton can hold: every parent before its children, and siblings
/// in the order their names sort, so that two reads of one file build the same skeleton.
pub fn order(rig: &RigFile) -> Vec<String> {
    let mut depth: BTreeMap<&str, usize> = BTreeMap::new();
    // At most one level is settled per pass, so `len` passes settle every chain.
    for _ in 0..=rig.len() {
        for (name, bone) in rig {
            let settled = if bone.parent.is_empty() || !rig.contains_key(&bone.parent) {
                Some(0)
            } else {
                depth.get(bone.parent.as_str()).map(|d| d + 1)
            };
            if let Some(settled) = settled {
                depth.insert(name.as_str(), settled);
            }
        }
    }
    let mut names: Vec<&str> = rig.keys().map(String::as_str).collect();
    names.sort_by_key(|name| (depth.get(name).copied().unwrap_or(usize::MAX), *name));
    names.into_iter().map(str::to_owned).collect()
}

/// Where an endpoint sits on a figure, or `None` when the file names something the mesh has
/// not got.
pub fn point(endpoint: &Endpoint, positions: &[[f32; 3]], groups: &VertexGroups) -> Option<Vec3> {
    let mean = |vertices: &[u32]| -> Option<Vec3> {
        let mut total = Vec3::ZERO;
        let mut count = 0.0f32;
        for vertex in vertices {
            let position = positions.get(*vertex as usize)?;
            total += Vec3::from(*position);
            count += 1.0;
        }
        (count > 0.0).then(|| total / count)
    };
    match endpoint.strategy.as_str() {
        "CUBE" => mean(groups.get(endpoint.cube_name.as_deref()?)?),
        "VERTEX" => positions
            .get(endpoint.vertex_index? as usize)
            .map(|p| Vec3::from(*p)),
        _ => mean(endpoint.vertex_indices.as_deref()?),
    }
}

/// A skeleton measured off a figure.
///
/// Every joint sits at its bone's head. A bone whose head cannot be measured — a strategy
/// naming a group this mesh has not got — is dropped along with everything under it, which is
/// how a rig for a mesh with no toes still builds.
pub fn skeleton(
    rig: &RigFile,
    positions: &[[f32; 3]],
    groups: &VertexGroups,
) -> Result<(Skeleton, BTreeMap<String, usize>), MakeHumanError> {
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut joints: Vec<Joint> = Vec::new();
    let mut heads: Vec<Vec3> = Vec::new();
    for name in order(rig) {
        let bone = &rig[&name];
        let Some(head) = point(&bone.head, positions, groups) else {
            continue;
        };
        let parent = index.get(&bone.parent).copied();
        if !bone.parent.is_empty() && rig.contains_key(&bone.parent) && parent.is_none() {
            continue;
        }
        let origin = parent.map_or(Vec3::ZERO, |p| heads[p]);
        index.insert(name.clone(), joints.len());
        heads.push(head);
        joints.push(Joint {
            name,
            parent,
            rest: JointPose {
                translation: head - origin,
                ..Default::default()
            },
        });
    }
    if joints.is_empty() {
        return Err(MakeHumanError::Rig {
            message: "not one of the rig's bones could be measured on the mesh".into(),
        });
    }
    let mut skeleton = Skeleton {
        joints,
        inverse_bind: Vec::new(),
        root: Mat4::IDENTITY,
    };
    skeleton.inverse_bind = skeleton
        .global_poses(&skeleton.rest_pose())
        .iter()
        .map(Mat4::inverse)
        .collect();
    Ok((skeleton, index))
}

/// The eight influences of each base vertex, heaviest first and renormalised.
///
/// MakeHuman's own weights already come to one over at most eight bones, so this is a
/// transposition rather than a reduction — but it is written as a reduction anyway, because a
/// community rig is under no obligation to have been so tidy.
pub fn influences(
    weights: &WeightsFile,
    index: &BTreeMap<String, usize>,
    vertices: usize,
) -> Vec<Vec<(u16, f32)>> {
    let mut per_vertex: Vec<Vec<(u16, f32)>> = vec![Vec::new(); vertices];
    for (bone, list) in &weights.weights {
        let Some(joint) = index.get(bone) else {
            continue;
        };
        for (vertex, weight) in list {
            if let Some(into) = per_vertex.get_mut(*vertex as usize)
                && *weight > 0.0
            {
                into.push((*joint as u16, *weight));
            }
        }
    }
    for list in &mut per_vertex {
        // Heaviest first, ties broken on the joint so the order does not depend on the map.
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        list.truncate(crate::proxy::MAX_INFLUENCES);
        let total: f32 = list.iter().map(|(_, weight)| *weight).sum();
        if total > 0.0 {
            for (_, weight) in list.iter_mut() {
                *weight /= total;
            }
        }
    }
    per_vertex
}

/// Writes a vertex's influences into the two sets of four a mesh carries.
pub fn write_influences(
    list: &[(u16, f32)],
    joints: &mut [u16; 4],
    weights: &mut [f32; 4],
    joints1: &mut [u16; 4],
    weights1: &mut [f32; 4],
) {
    for (slot, (joint, weight)) in list.iter().enumerate().take(crate::proxy::MAX_INFLUENCES) {
        if slot < 4 {
            joints[slot] = *joint;
            weights[slot] = *weight;
        } else {
            joints1[slot - 4] = *joint;
            weights1[slot - 4] = *weight;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RIG: &str = r#"{
        "head": {"parent": "neck", "head": {"strategy": "CUBE", "cube_name": "joint-head"},
                 "tail": {"strategy": "VERTEX", "vertex_index": 3}},
        "neck": {"parent": "root", "head": {"strategy": "VERTEX", "vertex_index": 1},
                 "tail": {"strategy": "VERTEX", "vertex_index": 2}},
        "root": {"parent": "", "head": {"strategy": "VERTEX", "vertex_index": 0},
                 "tail": {"strategy": "VERTEX", "vertex_index": 1}},
        "ghost": {"parent": "root", "head": {"strategy": "CUBE", "cube_name": "joint-nowhere"},
                  "tail": {"strategy": "VERTEX", "vertex_index": 0}}
    }"#;

    fn positions() -> Vec<[f32; 3]> {
        vec![
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.0, 3.0, 0.0],
            [1.0, 2.0, 0.0],
            [-1.0, 2.0, 0.0],
        ]
    }

    fn groups() -> VertexGroups {
        BTreeMap::from([("joint-head".to_owned(), vec![4, 5])])
    }

    #[test]
    fn a_rig_is_measured_off_the_mesh_with_the_parents_first() {
        let rig = parse_rig(RIG, Path::new("rig.json")).unwrap();
        assert_eq!(order(&rig), ["root", "ghost", "neck", "head"]);
        let (skeleton, index) = skeleton(&rig, &positions(), &groups()).unwrap();
        // `ghost` names a group the mesh has not got and is dropped.
        assert_eq!(skeleton.joints.len(), 3);
        assert_eq!(index.get("ghost"), None);
        assert_eq!(skeleton.joints[0].name, "root");
        assert_eq!(skeleton.joints[2].name, "head");
        // The head's cube is the mean of (1,2,0) and (-1,2,0), one metre above the neck.
        assert_eq!(
            skeleton.joints[2].rest.translation,
            Vec3::new(0.0, 1.0, 0.0)
        );
    }

    #[test]
    fn weights_come_back_heaviest_first_truncated_and_renormalised() {
        let weights: WeightsFile = parse_weights(
            r#"{"weights": {"root": [[0, 0.25]], "neck": [[0, 0.75]], "gone": [[0, 9.0]]}}"#,
            Path::new("w.json"),
        )
        .unwrap();
        let index = BTreeMap::from([("root".to_owned(), 0), ("neck".to_owned(), 1)]);
        let per_vertex = influences(&weights, &index, 2);
        assert_eq!(per_vertex[0], [(1, 0.75), (0, 0.25)]);
        assert!(per_vertex[1].is_empty());
    }
}
