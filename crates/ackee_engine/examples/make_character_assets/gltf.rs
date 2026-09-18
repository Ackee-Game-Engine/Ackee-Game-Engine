//! Writes the figure as a binary glTF (`.glb`): one skinned primitive, the skeleton and the
//! animation clips. The material carries no textures of its own; the scene's material file
//! names the maps baked next to the model.

use std::fmt::Write as _;

use ackee_engine::core::math::{Quat, Vec3};

use crate::mesh::{Bone, Mesh};

/// One animated joint track.
#[derive(Debug)]
pub enum Channel {
    Rotation(usize, Vec<(f32, Quat)>),
    Translation(usize, Vec<(f32, Vec3)>),
}

#[derive(Debug)]
pub struct Clip {
    pub name: &'static str,
    pub channels: Vec<Channel>,
}

const FLOAT: u32 = 5126;
const UNSIGNED_SHORT: u32 = 5123;
const UNSIGNED_INT: u32 = 5125;
const ARRAY_BUFFER: u32 = 34962;
const ELEMENT_ARRAY_BUFFER: u32 = 34963;

/// Collects buffer views and accessors as data is appended to the one binary chunk.
#[derive(Default, Debug)]
struct Buffer {
    data: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl Buffer {
    /// Appends `bytes` as a buffer view with an accessor over it, and returns the accessor.
    fn accessor(
        &mut self,
        bytes: &[u8],
        target: Option<u32>,
        component: u32,
        count: usize,
        kind: &str,
        bounds: Option<(String, String)>,
    ) -> usize {
        while !self.data.len().is_multiple_of(4) {
            self.data.push(0);
        }
        let offset = self.data.len();
        self.data.extend_from_slice(bytes);
        let target = target.map_or_else(String::new, |t| format!(",\"target\":{t}"));
        self.views.push(format!(
            "{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{}{target}}}",
            bytes.len()
        ));
        let bounds = bounds.map_or_else(String::new, |(min, max)| {
            format!(",\"min\":{min},\"max\":{max}")
        });
        self.accessors.push(format!(
            "{{\"bufferView\":{},\"componentType\":{component},\"count\":{count},\"type\":\"{kind}\"{bounds}}}",
            self.views.len() - 1
        ));
        self.accessors.len() - 1
    }

    fn floats<const N: usize>(
        &mut self,
        values: &[[f32; N]],
        target: Option<u32>,
        kind: &str,
        bounds: Option<(String, String)>,
    ) -> usize {
        let mut bytes = Vec::with_capacity(values.len() * N * 4);
        for value in values {
            for x in value {
                bytes.extend_from_slice(&x.to_le_bytes());
            }
        }
        self.accessor(&bytes, target, FLOAT, values.len(), kind, bounds)
    }

    fn times(&mut self, values: &[f32]) -> usize {
        let bytes: Vec<u8> = values.iter().flat_map(|t| t.to_le_bytes()).collect();
        let bounds = Some((
            format!("[{}]", values.first().copied().unwrap_or(0.0)),
            format!("[{}]", values.last().copied().unwrap_or(0.0)),
        ));
        self.accessor(&bytes, None, FLOAT, values.len(), "SCALAR", bounds)
    }
}

fn vec3_json(v: Vec3) -> String {
    format!("[{},{},{}]", v.x, v.y, v.z)
}

/// The glTF node index of a joint: node 0 is the mesh, so the joints start at 1.
fn node_of(joint: usize) -> usize {
    joint + 1
}

/// Builds the `.glb` bytes for `mesh`, `skeleton` and `clips`.
pub fn glb(mesh: &Mesh, skeleton: &[Bone], clips: &[Clip]) -> Vec<u8> {
    let mut buffer = Buffer::default();

    let positions: Vec<[f32; 3]> = mesh.positions.iter().map(|p| p.to_array()).collect();
    let (min, max) = mesh.positions.iter().fold(
        (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
        |(lo, hi), p| (lo.min(*p), hi.max(*p)),
    );
    let position = buffer.floats(
        &positions,
        Some(ARRAY_BUFFER),
        "VEC3",
        Some((vec3_json(min), vec3_json(max))),
    );
    let normals: Vec<[f32; 3]> = mesh.normals.iter().map(|n| n.to_array()).collect();
    let normal = buffer.floats(&normals, Some(ARRAY_BUFFER), "VEC3", None);
    let uv = buffer.floats(&mesh.uvs, Some(ARRAY_BUFFER), "VEC2", None);
    let joint_bytes: Vec<u8> = mesh
        .joints
        .iter()
        .flat_map(|j| j.iter().flat_map(|x| x.to_le_bytes()))
        .collect();
    let joints = buffer.accessor(
        &joint_bytes,
        Some(ARRAY_BUFFER),
        UNSIGNED_SHORT,
        mesh.joints.len(),
        "VEC4",
        None,
    );
    let weights = buffer.floats(&mesh.weights, Some(ARRAY_BUFFER), "VEC4", None);
    let index_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let indices = buffer.accessor(
        &index_bytes,
        Some(ELEMENT_ARRAY_BUFFER),
        UNSIGNED_INT,
        mesh.indices.len(),
        "SCALAR",
        None,
    );
    // The bind pose has no rotations, so every inverse bind matrix is a translation.
    let inverse_bind: Vec<[f32; 16]> = skeleton
        .iter()
        .map(|bone| {
            let Vec3 { x, y, z } = bone.head;
            [
                1.0, 0.0, 0.0, 0.0, //
                0.0, 1.0, 0.0, 0.0, //
                0.0, 0.0, 1.0, 0.0, //
                -x, -y, -z, 1.0,
            ]
        })
        .collect();
    let inverse_bind = buffer.floats(&inverse_bind, None, "MAT4", None);

    let mut animations = Vec::new();
    for clip in clips {
        let mut samplers = Vec::new();
        let mut channels = Vec::new();
        for channel in &clip.channels {
            let (joint, input, output, path) = match channel {
                Channel::Rotation(joint, keys) => {
                    let times: Vec<f32> = keys.iter().map(|(t, _)| *t).collect();
                    let values: Vec<[f32; 4]> = keys.iter().map(|(_, q)| q.to_array()).collect();
                    let output = buffer.floats(&values, None, "VEC4", None);
                    (*joint, buffer.times(&times), output, "rotation")
                }
                Channel::Translation(joint, keys) => {
                    let times: Vec<f32> = keys.iter().map(|(t, _)| *t).collect();
                    let values: Vec<[f32; 3]> = keys.iter().map(|(_, v)| v.to_array()).collect();
                    let output = buffer.floats(&values, None, "VEC3", None);
                    (*joint, buffer.times(&times), output, "translation")
                }
            };
            let sampler = samplers.len();
            samplers.push(format!(
                "{{\"input\":{input},\"output\":{output},\"interpolation\":\"LINEAR\"}}"
            ));
            channels.push(format!(
                "{{\"sampler\":{sampler},\"target\":{{\"node\":{},\"path\":\"{path}\"}}}}",
                node_of(joint)
            ));
        }
        animations.push(format!(
            "{{\"name\":\"{}\",\"samplers\":[{}],\"channels\":[{}]}}",
            clip.name,
            samplers.join(","),
            channels.join(",")
        ));
    }

    let mut nodes = vec!["{\"name\":\"Character\",\"mesh\":0,\"skin\":0}".to_owned()];
    for (index, bone) in skeleton.iter().enumerate() {
        let children: Vec<String> = skeleton
            .iter()
            .enumerate()
            .filter(|(_, other)| other.parent == Some(index))
            .map(|(child, _)| node_of(child).to_string())
            .collect();
        let children = if children.is_empty() {
            String::new()
        } else {
            format!(",\"children\":[{}]", children.join(","))
        };
        let local = match bone.parent {
            Some(parent) => bone.head - skeleton[parent].head,
            None => bone.head,
        };
        let mut node = String::new();
        let _ = write!(
            node,
            "{{\"name\":\"{}\",\"translation\":{}{children}}}",
            bone.name,
            vec3_json(local)
        );
        nodes.push(node);
    }
    let joint_list: Vec<String> = (0..skeleton.len())
        .map(|i| node_of(i).to_string())
        .collect();

    let json = format!(
        concat!(
            r#"{{"asset":{{"version":"2.0","generator":"Ackee make_character_assets"}},"#,
            r#""scene":0,"scenes":[{{"nodes":[0,1]}}],"#,
            r#""nodes":[{nodes}],"#,
            r#""meshes":[{{"name":"Character","primitives":[{{"attributes":{{"POSITION":{position},"#,
            r#""NORMAL":{normal},"TEXCOORD_0":{uv},"JOINTS_0":{joints},"WEIGHTS_0":{weights}}},"#,
            r#""indices":{indices},"material":0}}]}}],"#,
            r#""skins":[{{"name":"Armature","joints":[{joint_list}],"inverseBindMatrices":{inverse_bind},"skeleton":1}}],"#,
            r#""animations":[{animations}],"#,
            r#""materials":[{{"name":"Character","alphaMode":"MASK","alphaCutoff":0.5,"#,
            r#""pbrMetallicRoughness":{{"baseColorFactor":[1,1,1,1],"metallicFactor":0,"roughnessFactor":1}}}}],"#,
            r#""accessors":[{accessors}],"bufferViews":[{views}],"buffers":[{{"byteLength":{length}}}]}}"#
        ),
        nodes = nodes.join(","),
        joint_list = joint_list.join(","),
        animations = animations.join(","),
        position = position,
        normal = normal,
        uv = uv,
        joints = joints,
        weights = weights,
        indices = indices,
        inverse_bind = inverse_bind,
        accessors = buffer.accessors.join(","),
        views = buffer.views.join(","),
        length = buffer.data.len(),
    );

    let mut json = json.into_bytes();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let mut binary = buffer.data;
    while !binary.len().is_multiple_of(4) {
        binary.push(0);
    }
    let total = 12 + 8 + json.len() + 8 + binary.len();
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"JSON");
    glb.extend_from_slice(&json);
    glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    glb.extend_from_slice(b"BIN\0");
    glb.extend_from_slice(&binary);
    glb
}
