//! A small skinned robot with Idle, Walk, Wave, GetUpFront and GetUpBack animations, written
//! as a self-contained glTF 2.0 file (buffers and the palette texture embedded as data URIs).
//!
//! The robot stands 1.8 units tall centered on its origin (feet at y = -0.9), faces -Z,
//! and is built from boxes, each bound rigidly to one joint.

use std::fmt::Write as _;

struct JointDef {
    name: &'static str,
    parent: Option<usize>,
    /// Model-space position in the bind pose.
    position: [f32; 3],
}

const JOINTS: [JointDef; 11] = [
    JointDef {
        name: "hips",
        parent: None,
        position: [0.0, -0.02, 0.0],
    },
    JointDef {
        name: "spine",
        parent: Some(0),
        position: [0.0, 0.12, 0.0],
    },
    JointDef {
        name: "head",
        parent: Some(1),
        position: [0.0, 0.58, 0.0],
    },
    JointDef {
        name: "thigh.L",
        parent: Some(0),
        position: [0.13, -0.06, 0.0],
    },
    JointDef {
        name: "shin.L",
        parent: Some(3),
        position: [0.13, -0.48, 0.0],
    },
    JointDef {
        name: "thigh.R",
        parent: Some(0),
        position: [-0.13, -0.06, 0.0],
    },
    JointDef {
        name: "shin.R",
        parent: Some(5),
        position: [-0.13, -0.48, 0.0],
    },
    JointDef {
        name: "upperarm.L",
        parent: Some(1),
        position: [0.31, 0.50, 0.0],
    },
    JointDef {
        name: "forearm.L",
        parent: Some(7),
        position: [0.31, 0.20, 0.0],
    },
    JointDef {
        name: "upperarm.R",
        parent: Some(1),
        position: [-0.31, 0.50, 0.0],
    },
    JointDef {
        name: "forearm.R",
        parent: Some(9),
        position: [-0.31, 0.20, 0.0],
    },
];

// Palette texture columns.
const BODY: usize = 0;
const DARK: usize = 1;
const VISOR: usize = 2;
const ACCENT: usize = 3;
const PALETTE: [[u8; 3]; 4] = [
    [222, 226, 232],
    [64, 70, 82],
    [90, 210, 255],
    [255, 150, 40],
];

/// (min, max, joint, color)
fn boxes() -> Vec<([f32; 3], [f32; 3], usize, usize)> {
    let mut parts = vec![
        ([-0.20, -0.12, -0.13], [0.20, 0.08, 0.13], 0, DARK),
        ([-0.24, 0.05, -0.15], [0.24, 0.56, 0.15], 1, BODY),
        ([-0.15, 0.25, -0.17], [0.15, 0.45, -0.14], 1, ACCENT),
        ([-0.16, 0.60, -0.16], [0.16, 0.90, 0.16], 2, BODY),
        ([-0.12, 0.70, -0.18], [0.12, 0.80, -0.15], 2, VISOR),
        ([-0.05, 0.54, -0.05], [0.05, 0.61, 0.05], 2, DARK),
    ];
    for side in [1.0f32, -1.0] {
        let (thigh, shin, upper, fore) = if side > 0.0 {
            (3, 4, 7, 8)
        } else {
            (5, 6, 9, 10)
        };
        let x = |a: f32, b: f32| if side > 0.0 { (a, b) } else { (-b, -a) };
        let (a, b) = x(0.05, 0.21);
        parts.push(([a, -0.47, -0.08], [b, -0.04, 0.08], thigh, DARK));
        let (a, b) = x(0.06, 0.20);
        parts.push(([a, -0.82, -0.09], [b, -0.47, 0.09], shin, BODY));
        let (a, b) = x(0.05, 0.21);
        parts.push(([a, -0.90, -0.18], [b, -0.82, 0.09], shin, DARK));
        let (a, b) = x(0.25, 0.37);
        parts.push(([a, 0.20, -0.07], [b, 0.55, 0.07], upper, DARK));
        let (a, b) = x(0.255, 0.365);
        parts.push(([a, -0.10, -0.065], [b, 0.20, 0.065], fore, BODY));
        let (a, b) = x(0.25, 0.37);
        parts.push(([a, -0.20, -0.07], [b, -0.10, 0.07], fore, ACCENT));
    }
    parts
}

#[derive(Default)]
struct Mesh {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    joints: Vec<[u16; 4]>,
    weights: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

fn build_mesh() -> Mesh {
    let mut mesh = Mesh::default();
    for (min, max, joint, color) in boxes() {
        let uv = [(color as f32 + 0.5) / PALETTE.len() as f32, 0.5];
        // (normal, the two axes spanning the face)
        let faces: [([f32; 3], usize, usize); 6] = [
            ([1.0, 0.0, 0.0], 1, 2),
            ([-1.0, 0.0, 0.0], 1, 2),
            ([0.0, 1.0, 0.0], 0, 2),
            ([0.0, -1.0, 0.0], 0, 2),
            ([0.0, 0.0, 1.0], 0, 1),
            ([0.0, 0.0, -1.0], 0, 1),
        ];
        for (normal, u_axis, v_axis) in faces {
            let axis = normal.iter().position(|&n| n != 0.0).expect("axis normal");
            let fixed = if normal[axis] > 0.0 {
                max[axis]
            } else {
                min[axis]
            };
            let base = mesh.positions.len() as u32;
            for (su, sv) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                let mut p = [0.0; 3];
                p[axis] = fixed;
                p[u_axis] = if su == 0 { min[u_axis] } else { max[u_axis] };
                p[v_axis] = if sv == 0 { min[v_axis] } else { max[v_axis] };
                mesh.positions.push(p);
                mesh.normals.push(normal);
                mesh.uvs.push(uv);
                mesh.joints.push([joint as u16, 0, 0, 0]);
                mesh.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
            // Wind counter-clockwise around the outward normal.
            let e1 = sub(
                mesh.positions[base as usize + 1],
                mesh.positions[base as usize],
            );
            let e2 = sub(
                mesh.positions[base as usize + 2],
                mesh.positions[base as usize],
            );
            let facing = dot(cross(e1, e2), normal) > 0.0;
            if facing {
                mesh.indices.extend_from_slice(&[
                    base,
                    base + 1,
                    base + 2,
                    base,
                    base + 2,
                    base + 3,
                ]);
            } else {
                mesh.indices.extend_from_slice(&[
                    base,
                    base + 2,
                    base + 1,
                    base,
                    base + 3,
                    base + 2,
                ]);
            }
        }
    }
    mesh
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn quat(axis: [f32; 3], degrees: f32) -> [f32; 4] {
    let half = degrees.to_radians() * 0.5;
    let s = half.sin();
    [axis[0] * s, axis[1] * s, axis[2] * s, half.cos()]
}

const X: [f32; 3] = [1.0, 0.0, 0.0];
const Y: [f32; 3] = [0.0, 1.0, 0.0];
const Z: [f32; 3] = [0.0, 0.0, 1.0];

enum Track {
    /// joint, axis, (time, degrees) keys
    Rotate(usize, [f32; 3], Vec<(f32, f32)>),
    /// joint, (time, y offset from rest) keys
    Bob(usize, Vec<(f32, f32)>),
}

fn clips() -> Vec<(&'static str, Vec<Track>)> {
    use Track::*;
    let idle = vec![
        Rotate(1, X, vec![(0.0, 0.0), (1.0, 3.0), (2.0, 0.0)]),
        Rotate(2, Y, vec![(0.0, -8.0), (1.0, 8.0), (2.0, -8.0)]),
        Rotate(7, Z, vec![(0.0, 4.0), (1.0, 7.0), (2.0, 4.0)]),
        Rotate(9, Z, vec![(0.0, -4.0), (1.0, -7.0), (2.0, -4.0)]),
        Bob(0, vec![(0.0, 0.0), (1.0, -0.012), (2.0, 0.0)]),
    ];
    let swing = |sign: f32| vec![(0.0, 30.0 * sign), (0.4, -30.0 * sign), (0.8, 30.0 * sign)];
    // Knees bend most while the leg swings back.
    let left_knee = vec![
        (0.0, -5.0),
        (0.2, -10.0),
        (0.4, -40.0),
        (0.6, -20.0),
        (0.8, -5.0),
    ];
    let right_knee = vec![
        (0.0, -40.0),
        (0.2, -20.0),
        (0.4, -5.0),
        (0.6, -10.0),
        (0.8, -40.0),
    ];
    let walk = vec![
        Rotate(3, X, swing(1.0)),
        Rotate(5, X, swing(-1.0)),
        Rotate(4, X, left_knee),
        Rotate(6, X, right_knee),
        Rotate(7, X, swing(-0.8)),
        Rotate(9, X, swing(0.8)),
        Rotate(8, X, vec![(0.0, 20.0), (0.4, 20.0), (0.8, 20.0)]),
        Rotate(10, X, vec![(0.0, 20.0), (0.4, 20.0), (0.8, 20.0)]),
        Rotate(1, Y, vec![(0.0, 5.0), (0.4, -5.0), (0.8, 5.0)]),
        Bob(
            0,
            vec![
                (0.0, 0.0),
                (0.2, 0.035),
                (0.4, 0.0),
                (0.6, 0.035),
                (0.8, 0.0),
            ],
        ),
    ];
    let wave = vec![
        Rotate(
            9,
            Z,
            vec![(0.0, -10.0), (0.3, -150.0), (1.5, -150.0), (1.8, -10.0)],
        ),
        Rotate(
            10,
            Z,
            vec![
                (0.0, 0.0),
                (0.3, 0.0),
                (0.6, -30.0),
                (0.9, 25.0),
                (1.2, -30.0),
                (1.5, 0.0),
                (1.8, 0.0),
            ],
        ),
        Rotate(2, Z, vec![(0.0, 0.0), (0.6, 8.0), (1.2, 8.0), (1.8, 0.0)]),
        Rotate(7, Z, vec![(0.0, 4.0), (1.8, 4.0)]),
    ];
    // Getting up, for ragdolls: the hips start turned flat (face down: front to the ground;
    // face up: on the back) and low, and come upright over 1.2 s while the arms push.
    let get_up = |sign: f32| {
        vec![
            Rotate(
                0,
                X,
                vec![(0.0, -90.0 * sign), (0.6, -60.0 * sign), (1.2, 0.0)],
            ),
            Bob(0, vec![(0.0, -0.72), (0.6, -0.4), (1.2, 0.0)]),
            Rotate(7, Z, vec![(0.0, 70.0), (0.6, 40.0), (1.2, 4.0)]),
            Rotate(9, Z, vec![(0.0, -70.0), (0.6, -40.0), (1.2, -4.0)]),
            Rotate(3, X, vec![(0.0, 40.0), (0.6, 60.0), (1.2, 0.0)]),
            Rotate(5, X, vec![(0.0, 40.0), (0.6, 60.0), (1.2, 0.0)]),
            Rotate(4, X, vec![(0.0, -40.0), (0.6, -80.0), (1.2, 0.0)]),
            Rotate(6, X, vec![(0.0, -40.0), (0.6, -80.0), (1.2, 0.0)]),
        ]
    };
    vec![
        ("Idle", idle),
        ("Walk", walk),
        ("Wave", wave),
        ("GetUpFront", get_up(1.0)),
        ("GetUpBack", get_up(-1.0)),
    ]
}

/// Appends little-endian data to the buffer, padded to 4 bytes, and returns (offset, length).
fn push<T: Copy>(
    buffer: &mut Vec<u8>,
    data: &[T],
    to_bytes: impl Fn(T, &mut Vec<u8>),
) -> (usize, usize) {
    while !buffer.len().is_multiple_of(4) {
        buffer.push(0);
    }
    let offset = buffer.len();
    for &item in data {
        to_bytes(item, buffer);
    }
    (offset, buffer.len() - offset)
}

fn f32s<const N: usize>(v: [f32; N], out: &mut Vec<u8>) {
    v.iter()
        .for_each(|x| out.extend_from_slice(&x.to_le_bytes()));
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn gltf() -> String {
    let mesh = build_mesh();
    let mut buffer = Vec::new();
    let mut views = Vec::new(); // (offset, length, target)
    let mut accessors = String::new();
    let mut accessor = |views: &mut Vec<(usize, usize, Option<u32>)>,
                        (offset, length): (usize, usize),
                        target: Option<u32>,
                        component: u32,
                        count: usize,
                        kind: &str,
                        bounds: Option<(String, String)>| {
        let view = views.len();
        views.push((offset, length, target));
        let index = accessors.matches("\"bufferView\"").count();
        if index > 0 {
            accessors.push(',');
        }
        let bounds = bounds.map_or_else(String::new, |(min, max)| {
            format!(",\"min\":{min},\"max\":{max}")
        });
        let _ = write!(
            accessors,
            "{{\"bufferView\":{view},\"componentType\":{component},\"count\":{count},\"type\":\"{kind}\"{bounds}}}"
        );
        index
    };
    const FLOAT: u32 = 5126;
    const ARRAY_BUFFER: Option<u32> = Some(34962);

    let (min, max) = mesh
        .positions
        .iter()
        .fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
            (
                std::array::from_fn(|i| lo[i].min(p[i])),
                std::array::from_fn(|i| hi[i].max(p[i])),
            )
        });
    let vec3 = |v: [f32; 3]| format!("[{},{},{}]", v[0], v[1], v[2]);
    let count = mesh.positions.len();
    let position = accessor(
        &mut views,
        push(&mut buffer, &mesh.positions, f32s),
        ARRAY_BUFFER,
        FLOAT,
        count,
        "VEC3",
        Some((vec3(min), vec3(max))),
    );
    let normal = accessor(
        &mut views,
        push(&mut buffer, &mesh.normals, f32s),
        ARRAY_BUFFER,
        FLOAT,
        count,
        "VEC3",
        None,
    );
    let uv = accessor(
        &mut views,
        push(&mut buffer, &mesh.uvs, f32s),
        ARRAY_BUFFER,
        FLOAT,
        count,
        "VEC2",
        None,
    );
    let joints = accessor(
        &mut views,
        push(&mut buffer, &mesh.joints, |j: [u16; 4], out| {
            j.iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes()))
        }),
        ARRAY_BUFFER,
        5123,
        count,
        "VEC4",
        None,
    );
    let weights = accessor(
        &mut views,
        push(&mut buffer, &mesh.weights, f32s),
        ARRAY_BUFFER,
        FLOAT,
        count,
        "VEC4",
        None,
    );
    let indices = accessor(
        &mut views,
        push(&mut buffer, &mesh.indices, |i: u32, out| {
            out.extend_from_slice(&i.to_le_bytes())
        }),
        Some(34963),
        5125,
        mesh.indices.len(),
        "SCALAR",
        None,
    );
    // Bind pose: joints are unrotated, so each inverse bind matrix is a translation.
    let inverse_bind: Vec<[f32; 16]> = JOINTS
        .iter()
        .map(|j| {
            let [x, y, z] = j.position;
            [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -x, -y, -z, 1.0,
            ]
        })
        .collect();
    let inverse_bind = accessor(
        &mut views,
        push(&mut buffer, &inverse_bind, f32s),
        None,
        FLOAT,
        JOINTS.len(),
        "MAT4",
        None,
    );

    let mut samplers = String::new();
    let mut channels = String::new();
    let mut animations = Vec::new();
    for (name, tracks) in clips() {
        samplers.clear();
        channels.clear();
        for (i, track) in tracks.iter().enumerate() {
            let (joint, times, output, path) = match track {
                Track::Rotate(joint, axis, keys) => {
                    let values: Vec<[f32; 4]> =
                        keys.iter().map(|&(_, deg)| quat(*axis, deg)).collect();
                    let times: Vec<f32> = keys.iter().map(|&(t, _)| t).collect();
                    let output = accessor(
                        &mut views,
                        push(&mut buffer, &values, f32s),
                        None,
                        FLOAT,
                        values.len(),
                        "VEC4",
                        None,
                    );
                    (*joint, times, output, "rotation")
                }
                Track::Bob(joint, keys) => {
                    let rest = local_translation(*joint);
                    let values: Vec<[f32; 3]> = keys
                        .iter()
                        .map(|&(_, dy)| [rest[0], rest[1] + dy, rest[2]])
                        .collect();
                    let times: Vec<f32> = keys.iter().map(|&(t, _)| t).collect();
                    let output = accessor(
                        &mut views,
                        push(&mut buffer, &values, f32s),
                        None,
                        FLOAT,
                        values.len(),
                        "VEC3",
                        None,
                    );
                    (*joint, times, output, "translation")
                }
            };
            let t_min = times.first().copied().unwrap_or(0.0);
            let t_max = times.last().copied().unwrap_or(0.0);
            let input = accessor(
                &mut views,
                push(&mut buffer, &times, |t: f32, out| {
                    out.extend_from_slice(&t.to_le_bytes())
                }),
                None,
                FLOAT,
                times.len(),
                "SCALAR",
                Some((format!("[{t_min}]"), format!("[{t_max}]"))),
            );
            if i > 0 {
                samplers.push(',');
                channels.push(',');
            }
            let _ = write!(
                samplers,
                "{{\"input\":{input},\"output\":{output},\"interpolation\":\"LINEAR\"}}"
            );
            // Joint nodes start at node 1 (node 0 is the mesh).
            let _ = write!(
                channels,
                "{{\"sampler\":{i},\"target\":{{\"node\":{},\"path\":\"{path}\"}}}}",
                joint + 1
            );
        }
        animations.push(format!(
            "{{\"name\":\"{name}\",\"samplers\":[{samplers}],\"channels\":[{channels}]}}"
        ));
    }

    let mut png = Vec::new();
    let texture = image::RgbaImage::from_fn(PALETTE.len() as u32, 1, |x, _| {
        let [r, g, b] = PALETTE[x as usize];
        image::Rgba([r, g, b, 255])
    });
    image::DynamicImage::ImageRgba8(texture)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode palette");

    let buffer_views: Vec<String> = views
        .iter()
        .map(|(offset, length, target)| {
            let target = target.map_or_else(String::new, |t| format!(",\"target\":{t}"));
            format!("{{\"buffer\":0,\"byteOffset\":{offset},\"byteLength\":{length}{target}}}")
        })
        .collect();
    let nodes: Vec<String> =
        std::iter::once("{\"name\":\"Robot\",\"mesh\":0,\"skin\":0}".to_owned())
            .chain(JOINTS.iter().enumerate().map(|(index, joint)| {
                let children: Vec<String> = JOINTS
                    .iter()
                    .enumerate()
                    .filter(|(_, j)| j.parent == Some(index))
                    .map(|(i, _)| (i + 1).to_string())
                    .collect();
                let children = if children.is_empty() {
                    String::new()
                } else {
                    format!(",\"children\":[{}]", children.join(","))
                };
                let t = local_translation(index);
                format!(
                    "{{\"name\":\"{}\",\"translation\":[{},{},{}]{children}}}",
                    joint.name, t[0], t[1], t[2]
                )
            }))
            .collect();
    let joint_list: Vec<String> = (1..=JOINTS.len()).map(|i| i.to_string()).collect();

    format!(
        r#"{{
  "asset": {{ "version": "2.0", "generator": "Ackee make_demo_assets" }},
  "scene": 0,
  "scenes": [{{ "nodes": [0, 1] }}],
  "nodes": [{nodes}],
  "meshes": [{{ "name": "Robot", "primitives": [{{ "attributes": {{ "POSITION": {position}, "NORMAL": {normal}, "TEXCOORD_0": {uv}, "JOINTS_0": {joints}, "WEIGHTS_0": {weights} }}, "indices": {indices}, "material": 0 }}] }}],
  "skins": [{{ "name": "Armature", "joints": [{joint_list}], "inverseBindMatrices": {inverse_bind}, "skeleton": 1 }}],
  "animations": [{animations}],
  "materials": [{{ "name": "Robot", "pbrMetallicRoughness": {{ "baseColorTexture": {{ "index": 0 }}, "metallicFactor": 0.3, "roughnessFactor": 0.5 }} }}],
  "textures": [{{ "source": 0, "sampler": 0 }}],
  "samplers": [{{ "magFilter": 9728, "minFilter": 9728 }}],
  "images": [{{ "uri": "data:image/png;base64,{png}" }}],
  "accessors": [{accessors}],
  "bufferViews": [{views}],
  "buffers": [{{ "byteLength": {length}, "uri": "data:application/octet-stream;base64,{data}" }}]
}}
"#,
        nodes = nodes.join(","),
        joint_list = joint_list.join(","),
        animations = animations.join(","),
        png = base64(&png),
        views = buffer_views.join(","),
        length = buffer.len(),
        data = base64(&buffer),
    )
}

fn local_translation(joint: usize) -> [f32; 3] {
    let p = JOINTS[joint].position;
    match JOINTS[joint].parent {
        Some(parent) => sub(p, JOINTS[parent].position),
        None => p,
    }
}
