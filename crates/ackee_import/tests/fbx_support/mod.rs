//! A small FBX 7.4 writer for the tests, ASCII and binary, and the fixtures built with it.
//!
//! No exporter is installed on the machines the tests run on, so the fixtures are made here:
//! one document tree, written either way. The binary form is FBX's node records — an end
//! offset, a property count, the property list's length, the name, the typed properties and
//! the nested records, closed by a thirteen-byte null record — with 32-bit offsets as 7.4 has
//! them. Arrays are written uncompressed.

#![allow(dead_code)]

use std::fmt::Write as _;

/// One second in FBX time units.
pub const SECOND: i64 = 46_186_158_000;

#[derive(Debug, Clone)]
pub enum P {
    I32(i32),
    I64(i64),
    F64(f64),
    Str(String),
    /// An object's name: `Class::Name` in ASCII, `Name\0\x01Class` in binary.
    Name(&'static str, String),
    F64s(Vec<f64>),
    F32s(Vec<f32>),
    I32s(Vec<i32>),
    I64s(Vec<i64>),
    /// Raw bytes (an embedded texture's `Content`): base64 in ASCII.
    Raw(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub props: Vec<P>,
    pub children: Vec<Node>,
}

pub fn node(name: &str, props: Vec<P>, children: Vec<Node>) -> Node {
    Node {
        name: name.into(),
        props,
        children,
    }
}

pub fn s(text: &str) -> P {
    P::Str(text.into())
}

/// A `Properties70` entry: `P: name, type, label, flags, values…`.
pub fn prop(name: &str, kind: &str, label: &str, values: Vec<P>) -> Node {
    let mut props = vec![s(name), s(kind), s(label), s("A")];
    props.extend(values);
    node("P", props, vec![])
}

pub fn props70(entries: Vec<Node>) -> Node {
    node("Properties70", vec![], entries)
}

/// A whole FBX document: its top-level nodes.
pub struct Document {
    pub nodes: Vec<Node>,
}

impl Document {
    pub fn ascii(&self) -> Vec<u8> {
        let mut out = String::from("; FBX 7.4.0 project file\n; Written by the Ackee tests\n\n");
        for node in &self.nodes {
            ascii_node(&mut out, node, 0);
        }
        out.into_bytes()
    }

    pub fn binary(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"Kaydara FBX Binary  \0");
        out.extend_from_slice(&[0x1a, 0x00]);
        out.extend_from_slice(&7400u32.to_le_bytes());
        for node in &self.nodes {
            binary_node(&mut out, node);
        }
        out.extend_from_slice(&[0u8; 13]);
        // The footer: a padding block and the version again, as the SDK writes it.
        out.extend_from_slice(&[0u8; 16]);
        out.extend_from_slice(&7400u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 120]);
        out
    }
}

fn ascii_value(out: &mut String, prop: &P) {
    match prop {
        P::I32(v) => write!(out, "{v}").unwrap(),
        P::I64(v) => write!(out, "{v}").unwrap(),
        P::F64(v) => write!(out, "{v:?}").unwrap(),
        P::Str(v) => write!(out, "\"{v}\"").unwrap(),
        P::Name(class, name) => write!(out, "\"{class}::{name}\"").unwrap(),
        // ASCII FBX writes embedded content after a stray comma, and ufbx expects it there.
        P::Raw(bytes) => write!(out, ", \"{}\"", base64(bytes)).unwrap(),
        P::F64s(_) | P::F32s(_) | P::I32s(_) | P::I64s(_) => unreachable!(),
    }
}

fn ascii_array(out: &mut String, prop: &P, depth: usize) -> bool {
    let values: Vec<String> = match prop {
        P::F64s(v) => v.iter().map(|x| format!("{x:?}")).collect(),
        P::F32s(v) => v.iter().map(|x| format!("{x:?}")).collect(),
        P::I32s(v) => v.iter().map(|x| x.to_string()).collect(),
        P::I64s(v) => v.iter().map(|x| x.to_string()).collect(),
        _ => return false,
    };
    let pad = "\t".repeat(depth);
    write!(
        out,
        "*{} {{\n{pad}\ta: {}\n{pad}}}",
        values.len(),
        values.join(",")
    )
    .unwrap();
    true
}

fn ascii_node(out: &mut String, node: &Node, depth: usize) {
    let pad = "\t".repeat(depth);
    write!(out, "{pad}{}: ", node.name).unwrap();
    let mut array = false;
    for (i, prop) in node.props.iter().enumerate() {
        if ascii_array(out, prop, depth) {
            array = true;
            continue;
        }
        if i > 0 {
            out.push_str(", ");
        }
        ascii_value(out, prop);
    }
    if !node.children.is_empty() {
        out.push_str(" {\n");
        for child in &node.children {
            ascii_node(out, child, depth + 1);
        }
        writeln!(out, "{pad}}}").unwrap();
    } else if array {
        out.push('\n');
    } else if node.props.is_empty() {
        out.push_str(" {\n");
        writeln!(out, "{pad}}}").unwrap();
    } else {
        out.push('\n');
    }
}

fn binary_prop(out: &mut Vec<u8>, prop: &P) {
    fn array<T: Copy>(out: &mut Vec<u8>, code: u8, values: &[T], bytes: impl Fn(T) -> Vec<u8>) {
        out.push(code);
        let data: Vec<u8> = values.iter().flat_map(|&v| bytes(v)).collect();
        out.extend_from_slice(&(values.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
    }
    match prop {
        P::I32(v) => {
            out.push(b'I');
            out.extend_from_slice(&v.to_le_bytes());
        }
        P::I64(v) => {
            out.push(b'L');
            out.extend_from_slice(&v.to_le_bytes());
        }
        P::F64(v) => {
            out.push(b'D');
            out.extend_from_slice(&v.to_le_bytes());
        }
        P::Str(v) => {
            out.push(b'S');
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
            out.extend_from_slice(v.as_bytes());
        }
        P::Name(class, name) => {
            let text = format!("{name}\0\x01{class}");
            out.push(b'S');
            out.extend_from_slice(&(text.len() as u32).to_le_bytes());
            out.extend_from_slice(text.as_bytes());
        }
        P::Raw(bytes) => {
            out.push(b'R');
            out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(bytes);
        }
        P::F64s(v) => array(out, b'd', v, |x| x.to_le_bytes().to_vec()),
        P::F32s(v) => array(out, b'f', v, |x| x.to_le_bytes().to_vec()),
        P::I32s(v) => array(out, b'i', v, |x| x.to_le_bytes().to_vec()),
        P::I64s(v) => array(out, b'l', v, |x| x.to_le_bytes().to_vec()),
    }
}

fn binary_node(out: &mut Vec<u8>, node: &Node) {
    let start = out.len();
    out.extend_from_slice(&[0u8; 12]);
    out.push(node.name.len() as u8);
    out.extend_from_slice(node.name.as_bytes());
    let props_start = out.len();
    for prop in &node.props {
        binary_prop(out, prop);
    }
    let props_len = out.len() - props_start;
    if !node.children.is_empty() || node.props.is_empty() {
        for child in &node.children {
            binary_node(out, child);
        }
        out.extend_from_slice(&[0u8; 13]);
    }
    let end = out.len() as u32;
    out[start..start + 4].copy_from_slice(&end.to_le_bytes());
    out[start + 4..start + 8].copy_from_slice(&(node.props.len() as u32).to_le_bytes());
    out[start + 8..start + 12].copy_from_slice(&(props_len as u32).to_le_bytes());
}

/// Which way a file is up and how big its units are.
#[derive(Debug, Clone, Copy)]
pub struct Axes {
    pub up: i32,
    pub up_sign: i32,
    pub front: i32,
    pub front_sign: i32,
    pub coord: i32,
    pub coord_sign: i32,
    /// Centimetres per unit.
    pub unit_scale: f64,
}

/// Metres, Y up, facing +Z: Maya's axes at Unreal's export scale.
pub const METRES_Y_UP: Axes = Axes {
    up: 1,
    up_sign: 1,
    front: 2,
    front_sign: 1,
    coord: 0,
    coord_sign: 1,
    unit_scale: 100.0,
};

/// Centimetres, Z up, facing -Y: 3ds Max's and Blender's axes.
pub const CENTIMETRES_Z_UP: Axes = Axes {
    up: 2,
    up_sign: 1,
    front: 1,
    front_sign: -1,
    coord: 0,
    coord_sign: 1,
    unit_scale: 1.0,
};

/// One bone's share of a skin: the bone's model, its bind matrix (column major), and the
/// vertices it moves with their weights.
pub type Cluster = (i64, [f64; 16], Vec<i32>, Vec<f64>);

/// Builds the objects and connections of a scene.
pub struct Builder {
    pub axes: Axes,
    pub objects: Vec<Node>,
    pub connections: Vec<Node>,
    next_id: i64,
}

impl Builder {
    pub fn new(axes: Axes) -> Self {
        Self {
            axes,
            objects: Vec::new(),
            connections: Vec::new(),
            next_id: 1_000,
        }
    }

    pub fn id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn connect(&mut self, child: i64, parent: i64) {
        self.connections.push(node(
            "C",
            vec![s("OO"), P::I64(child), P::I64(parent)],
            vec![],
        ));
    }

    pub fn connect_prop(&mut self, child: i64, parent: i64, property: &str) {
        self.connections.push(node(
            "C",
            vec![s("OP"), P::I64(child), P::I64(parent), s(property)],
            vec![],
        ));
    }

    /// A node (`Model`), connected under `parent` (0 for the scene's root).
    pub fn model(
        &mut self,
        name: &str,
        kind: &str,
        parent: i64,
        translation: [f64; 3],
        rotation: [f64; 3],
    ) -> i64 {
        let id = self.id();
        self.objects.push(node(
            "Model",
            vec![P::I64(id), P::Name("Model", name.into()), s(kind)],
            vec![
                node("Version", vec![P::I32(232)], vec![]),
                props70(vec![
                    prop(
                        "Lcl Translation",
                        "Lcl Translation",
                        "",
                        translation.iter().map(|&v| P::F64(v)).collect(),
                    ),
                    prop(
                        "Lcl Rotation",
                        "Lcl Rotation",
                        "",
                        rotation.iter().map(|&v| P::F64(v)).collect(),
                    ),
                ]),
            ],
        ));
        self.connect(id, parent);
        if kind != "Mesh" {
            let attribute = self.id();
            let flags = if kind == "LimbNode" {
                "Skeleton"
            } else {
                "Null"
            };
            self.objects.push(node(
                "NodeAttribute",
                vec![
                    P::I64(attribute),
                    P::Name("NodeAttribute", String::new()),
                    s(kind),
                ],
                vec![node("TypeFlags", vec![s(flags)], vec![])],
            ));
            self.connect(attribute, id);
        }
        id
    }

    /// A mesh's geometry, connected to `model`: polygons over `positions`, with a normal per
    /// polygon corner, a UV per corner and a material slot per polygon.
    pub fn geometry(
        &mut self,
        model: i64,
        name: &str,
        positions: &[[f64; 3]],
        polygons: &[Vec<i32>],
        uvs: &[[f64; 2]],
        materials: &[i32],
    ) -> i64 {
        let id = self.id();
        let mut index = Vec::new();
        let mut normals = Vec::new();
        let mut uv_values = Vec::new();
        for polygon in polygons {
            let [a, b, c] = [0, 1, 2].map(|i| positions[polygon[i] as usize]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = [
                u[1] * v[2] - u[2] * v[1],
                u[2] * v[0] - u[0] * v[2],
                u[0] * v[1] - u[1] * v[0],
            ];
            let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            for (i, &corner) in polygon.iter().enumerate() {
                index.push(if i + 1 == polygon.len() {
                    -corner - 1
                } else {
                    corner
                });
                normals.extend(n.map(|x| x / length));
                let uv = uvs[(uv_values.len() / 2) % uvs.len()];
                uv_values.extend(uv);
            }
        }
        let layer_element = |kind: &str| {
            node(
                "LayerElement",
                vec![],
                vec![
                    node("Type", vec![s(kind)], vec![]),
                    node("TypedIndex", vec![P::I32(0)], vec![]),
                ],
            )
        };
        let corners = uv_values.len() / 2;
        self.objects.push(node(
            "Geometry",
            vec![P::I64(id), P::Name("Geometry", name.into()), s("Mesh")],
            vec![
                node(
                    "Vertices",
                    vec![P::F64s(positions.iter().flatten().copied().collect())],
                    vec![],
                ),
                node("PolygonVertexIndex", vec![P::I32s(index)], vec![]),
                node("GeometryVersion", vec![P::I32(124)], vec![]),
                node(
                    "LayerElementNormal",
                    vec![P::I32(0)],
                    vec![
                        node("Version", vec![P::I32(101)], vec![]),
                        node("Name", vec![s("")], vec![]),
                        node("MappingInformationType", vec![s("ByPolygonVertex")], vec![]),
                        node("ReferenceInformationType", vec![s("Direct")], vec![]),
                        node("Normals", vec![P::F64s(normals)], vec![]),
                    ],
                ),
                node(
                    "LayerElementUV",
                    vec![P::I32(0)],
                    vec![
                        node("Version", vec![P::I32(101)], vec![]),
                        node("Name", vec![s("UVMap")], vec![]),
                        node("MappingInformationType", vec![s("ByPolygonVertex")], vec![]),
                        node("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                        node("UV", vec![P::F64s(uv_values)], vec![]),
                        node(
                            "UVIndex",
                            vec![P::I32s((0..corners as i32).collect())],
                            vec![],
                        ),
                    ],
                ),
                node(
                    "LayerElementMaterial",
                    vec![P::I32(0)],
                    vec![
                        node("Version", vec![P::I32(101)], vec![]),
                        node("Name", vec![s("")], vec![]),
                        node("MappingInformationType", vec![s("ByPolygon")], vec![]),
                        node("ReferenceInformationType", vec![s("IndexToDirect")], vec![]),
                        node("Materials", vec![P::I32s(materials.to_vec())], vec![]),
                    ],
                ),
                node(
                    "Layer",
                    vec![P::I32(0)],
                    vec![
                        node("Version", vec![P::I32(100)], vec![]),
                        layer_element("LayerElementNormal"),
                        layer_element("LayerElementUV"),
                        layer_element("LayerElementMaterial"),
                    ],
                ),
            ],
        ));
        self.connect(id, model);
        id
    }

    /// A Phong or Lambert material, connected to `model`.
    pub fn material(&mut self, model: i64, name: &str, shading: &str, diffuse: [f64; 3]) -> i64 {
        let id = self.id();
        self.objects.push(node(
            "Material",
            vec![P::I64(id), P::Name("Material", name.into()), s("")],
            vec![
                node("Version", vec![P::I32(102)], vec![]),
                node("ShadingModel", vec![s(shading)], vec![]),
                node("MultiLayer", vec![P::I32(0)], vec![]),
                props70(vec![
                    prop(
                        "DiffuseColor",
                        "Color",
                        "",
                        diffuse.iter().map(|&v| P::F64(v)).collect(),
                    ),
                    prop("DiffuseFactor", "Number", "", vec![P::F64(1.0)]),
                    prop("ShininessExponent", "Number", "", vec![P::F64(20.0)]),
                ]),
            ],
        ));
        self.connect(id, model);
        id
    }

    /// A skin on `geometry` with one cluster per bone.
    pub fn skin(&mut self, geometry: i64, clusters: &[Cluster]) {
        let skin = self.id();
        self.objects.push(node(
            "Deformer",
            vec![P::I64(skin), P::Name("Deformer", "Skin".into()), s("Skin")],
            vec![
                node("Version", vec![P::I32(101)], vec![]),
                node("Link_DeformAcuracy", vec![P::F64(50.0)], vec![]),
            ],
        ));
        self.connect(skin, geometry);
        for (bone, bind, indices, weights) in clusters {
            let cluster = self.id();
            // `Transform` is the mesh in the bone's space at bind time; the mesh sits at the
            // origin, so it is the inverse of the bone's bind.
            let transform = invert_rigid(bind);
            self.objects.push(node(
                "Deformer",
                vec![
                    P::I64(cluster),
                    P::Name("SubDeformer", String::new()),
                    s("Cluster"),
                ],
                vec![
                    node("Version", vec![P::I32(100)], vec![]),
                    node("UserData", vec![s(""), s("")], vec![]),
                    node("Indexes", vec![P::I32s(indices.clone())], vec![]),
                    node("Weights", vec![P::F64s(weights.clone())], vec![]),
                    node("Transform", vec![P::F64s(transform.to_vec())], vec![]),
                    node("TransformLink", vec![P::F64s(bind.to_vec())], vec![]),
                ],
            ));
            self.connect(cluster, skin);
            self.connect(*bone, cluster);
        }
    }

    /// A blend shape channel on `geometry` moving `indices` by `offsets`; returns the
    /// channel's id, for animating its weight.
    pub fn blend_shape(
        &mut self,
        geometry: i64,
        name: &str,
        indices: &[i32],
        offsets: &[[f64; 3]],
    ) -> i64 {
        let deformer = self.id();
        self.objects.push(node(
            "Deformer",
            vec![
                P::I64(deformer),
                P::Name("Deformer", "Morpher".into()),
                s("BlendShape"),
            ],
            vec![node("Version", vec![P::I32(100)], vec![])],
        ));
        self.connect(deformer, geometry);
        let channel = self.id();
        self.objects.push(node(
            "Deformer",
            vec![
                P::I64(channel),
                P::Name("SubDeformer", name.into()),
                s("BlendShapeChannel"),
            ],
            vec![
                node("Version", vec![P::I32(100)], vec![]),
                node("DeformPercent", vec![P::F64(0.0)], vec![]),
                node("FullWeights", vec![P::F64s(vec![100.0])], vec![]),
            ],
        ));
        self.connect(channel, deformer);
        let shape = self.id();
        self.objects.push(node(
            "Geometry",
            vec![P::I64(shape), P::Name("Geometry", name.into()), s("Shape")],
            vec![
                node("Version", vec![P::I32(100)], vec![]),
                node("Indexes", vec![P::I32s(indices.to_vec())], vec![]),
                node(
                    "Vertices",
                    vec![P::F64s(offsets.iter().flatten().copied().collect())],
                    vec![],
                ),
            ],
        ));
        self.connect(shape, channel);
        channel
    }

    /// An animation stack of one layer, `seconds` long; returns the layer.
    pub fn stack(&mut self, name: &str, seconds: f64) -> i64 {
        let stack = self.id();
        let stop = (seconds * SECOND as f64) as i64;
        self.objects.push(node(
            "AnimationStack",
            vec![P::I64(stack), P::Name("AnimStack", name.into()), s("")],
            vec![props70(vec![
                prop("LocalStart", "KTime", "Time", vec![P::I64(0)]),
                prop("LocalStop", "KTime", "Time", vec![P::I64(stop)]),
                prop("ReferenceStart", "KTime", "Time", vec![P::I64(0)]),
                prop("ReferenceStop", "KTime", "Time", vec![P::I64(stop)]),
            ])],
        ));
        let layer = self.id();
        self.objects.push(node(
            "AnimationLayer",
            vec![
                P::I64(layer),
                P::Name("AnimLayer", "BaseLayer".into()),
                s(""),
            ],
            vec![],
        ));
        self.connect(layer, stack);
        layer
    }

    /// Animates `property` of `target` in `layer`, one linear curve per component:
    /// `keys` are `(seconds, value per component)`.
    pub fn curves(
        &mut self,
        layer: i64,
        target: i64,
        property: &str,
        components: &[&str],
        keys: &[(f64, Vec<f64>)],
    ) {
        let curve_node = self.id();
        self.objects.push(node(
            "AnimationCurveNode",
            vec![
                P::I64(curve_node),
                P::Name("AnimCurveNode", String::new()),
                s(""),
            ],
            vec![props70(
                components
                    .iter()
                    .enumerate()
                    .map(|(i, c)| prop(&format!("d|{c}"), "Number", "", vec![P::F64(keys[0].1[i])]))
                    .collect(),
            )],
        ));
        self.connect(curve_node, layer);
        self.connect_prop(curve_node, target, property);
        for (i, component) in components.iter().enumerate() {
            let curve = self.id();
            let times: Vec<i64> = keys
                .iter()
                .map(|(t, _)| (t * SECOND as f64).round() as i64)
                .collect();
            let values: Vec<f32> = keys.iter().map(|(_, v)| v[i] as f32).collect();
            self.objects.push(node(
                "AnimationCurve",
                vec![P::I64(curve), P::Name("AnimCurve", String::new()), s("")],
                vec![
                    node("Default", vec![P::F64(0.0)], vec![]),
                    node("KeyVer", vec![P::I32(4008)], vec![]),
                    node("KeyTime", vec![P::I64s(times)], vec![]),
                    node("KeyValueFloat", vec![P::F32s(values)], vec![]),
                    // Linear interpolation for every key.
                    node("KeyAttrFlags", vec![P::I32s(vec![0x0000_0004])], vec![]),
                    node("KeyAttrDataFloat", vec![P::F32s(vec![0.0; 4])], vec![]),
                    node(
                        "KeyAttrRefCount",
                        vec![P::I32s(vec![keys.len() as i32])],
                        vec![],
                    ),
                ],
            ));
            self.connect_prop(curve, curve_node, &format!("d|{component}"));
        }
    }

    /// A file texture for `material`'s `property`, its bytes embedded when given.
    pub fn texture(&mut self, material: i64, property: &str, file: &str, content: Option<Vec<u8>>) {
        let texture = self.id();
        self.objects.push(node(
            "Texture",
            vec![P::I64(texture), P::Name("Texture", file.into()), s("")],
            vec![
                node("Type", vec![s("TextureVideoClip")], vec![]),
                node("Version", vec![P::I32(202)], vec![]),
                node("FileName", vec![s(file)], vec![]),
                node("RelativeFilename", vec![s(file)], vec![]),
            ],
        ));
        self.connect_prop(texture, material, property);
        if let Some(content) = content {
            let video = self.id();
            self.objects.push(node(
                "Video",
                vec![P::I64(video), P::Name("Video", file.into()), s("Clip")],
                vec![
                    node("Type", vec![s("Clip")], vec![]),
                    node("FileName", vec![s(file)], vec![]),
                    node("RelativeFilename", vec![s(file)], vec![]),
                    node("Content", vec![P::Raw(content)], vec![]),
                ],
            ));
            self.connect(video, texture);
        }
    }

    /// A material as 3ds Max's PBR (metal/rough) writes it.
    pub fn max_pbr_material(
        &mut self,
        model: i64,
        name: &str,
        base: [f64; 3],
        metalness: f64,
        roughness: f64,
    ) -> i64 {
        let id = self.id();
        let colour = |v: [f64; 3]| v.iter().map(|&c| P::F64(c)).collect::<Vec<_>>();
        self.objects.push(node(
            "Material",
            vec![P::I64(id), P::Name("Material", name.into()), s("")],
            vec![
                node("Version", vec![P::I32(102)], vec![]),
                node("ShadingModel", vec![s("unknown")], vec![]),
                node("MultiLayer", vec![P::I32(0)], vec![]),
                props70(vec![
                    prop(
                        "3dsMax|ClassIDa",
                        "int",
                        "Integer",
                        vec![P::I32(0xd00f1e00u32 as i32)],
                    ),
                    prop(
                        "3dsMax|ClassIDb",
                        "int",
                        "Integer",
                        vec![P::I32(0xbe77e500u32 as i32)],
                    ),
                    prop("3dsMax|main|base_color", "ColorAndAlpha", "", {
                        let mut c = colour(base);
                        c.push(P::F64(1.0));
                        c
                    }),
                    prop(
                        "3dsMax|main|metalness",
                        "Float",
                        "",
                        vec![P::F64(metalness)],
                    ),
                    prop(
                        "3dsMax|main|roughness",
                        "Float",
                        "",
                        vec![P::F64(roughness)],
                    ),
                ]),
            ],
        ));
        self.connect(id, model);
        id
    }

    pub fn document(self, frame_rate_mode: i32) -> Document {
        let a = self.axes;
        let settings = node(
            "GlobalSettings",
            vec![],
            vec![
                node("Version", vec![P::I32(1000)], vec![]),
                props70(vec![
                    prop("UpAxis", "int", "Integer", vec![P::I32(a.up)]),
                    prop("UpAxisSign", "int", "Integer", vec![P::I32(a.up_sign)]),
                    prop("FrontAxis", "int", "Integer", vec![P::I32(a.front)]),
                    prop(
                        "FrontAxisSign",
                        "int",
                        "Integer",
                        vec![P::I32(a.front_sign)],
                    ),
                    prop("CoordAxis", "int", "Integer", vec![P::I32(a.coord)]),
                    prop(
                        "CoordAxisSign",
                        "int",
                        "Integer",
                        vec![P::I32(a.coord_sign)],
                    ),
                    prop("OriginalUpAxis", "int", "Integer", vec![P::I32(a.up)]),
                    prop(
                        "OriginalUpAxisSign",
                        "int",
                        "Integer",
                        vec![P::I32(a.up_sign)],
                    ),
                    prop(
                        "UnitScaleFactor",
                        "double",
                        "Number",
                        vec![P::F64(a.unit_scale)],
                    ),
                    prop(
                        "OriginalUnitScaleFactor",
                        "double",
                        "Number",
                        vec![P::F64(a.unit_scale)],
                    ),
                    prop("TimeMode", "enum", "", vec![P::I32(frame_rate_mode)]),
                ]),
            ],
        );
        let header = node(
            "FBXHeaderExtension",
            vec![],
            vec![
                node("FBXHeaderVersion", vec![P::I32(1003)], vec![]),
                node("FBXVersion", vec![P::I32(7400)], vec![]),
                node("Creator", vec![s("Ackee tests")], vec![]),
            ],
        );
        Document {
            nodes: vec![
                header,
                settings,
                node("Objects", vec![], self.objects),
                node("Connections", vec![], self.connections),
            ],
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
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

/// The inverse of a rigid column-major matrix (rotation and translation only).
pub fn invert_rigid(m: &[f64; 16]) -> [f64; 16] {
    let r = |row: usize, col: usize| m[col * 4 + row];
    let mut out = [0.0; 16];
    for row in 0..3 {
        for col in 0..3 {
            out[col * 4 + row] = r(col, row);
        }
    }
    for row in 0..3 {
        out[12 + row] = -(0..3).map(|k| r(k, row) * m[12 + k]).sum::<f64>();
    }
    out[15] = 1.0;
    out
}

pub fn translation(t: [f64; 3]) -> [f64; 16] {
    let mut m = [0.0; 16];
    m[0] = 1.0;
    m[5] = 1.0;
    m[10] = 1.0;
    m[15] = 1.0;
    m[12] = t[0];
    m[13] = t[1];
    m[14] = t[2];
    m
}

/// The corners and quads of a box from `min` to `max`, outward-facing counter-clockwise.
pub fn box_mesh(min: [f64; 3], max: [f64; 3]) -> (Vec<[f64; 3]>, Vec<Vec<i32>>) {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let positions = vec![
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y1, z0],
        [x0, y1, z0],
        [x0, y0, z1],
        [x1, y0, z1],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    let quads = vec![
        vec![0, 3, 2, 1], // -Z
        vec![4, 5, 6, 7], // +Z
        vec![0, 1, 5, 4], // -Y
        vec![3, 7, 6, 2], // +Y
        vec![0, 4, 7, 3], // -X
        vec![1, 2, 6, 5], // +X
    ];
    (positions, quads)
}

/// A unit-ish UV square to cycle through the corners of each quad.
pub const QUAD_UVS: [[f64; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// Both encodings of a document, labelled.
pub fn encodings(document: &Document) -> [(&'static str, Vec<u8>); 2] {
    [("ascii", document.ascii()), ("binary", document.binary())]
}
