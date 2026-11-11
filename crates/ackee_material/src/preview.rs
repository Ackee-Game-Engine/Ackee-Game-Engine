//! The live preview (74e): a material on a sphere, a cube or a plane, drawn on the CPU by the
//! reference evaluator, and the value of any node as colour.
//!
//! The editor shows it beside the canvas and `material.preview` hands it back over MCP. It is
//! the evaluator's answer under a fixed light -- a key from the upper left and a little ambient,
//! the surface's base colour, normal, roughness and emissive -- which is what a technical artist
//! checks while wiring: whether the mask cuts where it should, the normal tilts the right way,
//! the panner moves. The engine's own lighting of the same graph is the scene view's.

use crate::eval::{Bindings, SampleContext, Value, evaluate};
use crate::program::{Program, Ref};

/// What the preview is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewMesh {
    #[default]
    Sphere,
    Cube,
    Plane,
}

impl PreviewMesh {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "sphere" => Some(Self::Sphere),
            "cube" => Some(Self::Cube),
            "plane" => Some(Self::Plane),
            _ => None,
        }
    }
}

/// An RGBA8 image, row by row from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewImage {
    pub width: u32,
    pub height: u32,
    pub rgba8: Vec<u8>,
    /// How many pixels the mesh covers (the rest is the background).
    pub covered: usize,
    /// How many of those the opacity mask cut out.
    pub cut: usize,
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-8);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A point on the preview mesh: position, normal, tangent, UV.
type Hit = ([f32; 3], [f32; 3], [f32; 3], [f32; 2]);

/// Where a view ray through `(x, y)` in -1..1 meets the mesh.
fn hit(mesh: PreviewMesh, x: f32, y: f32) -> Option<Hit> {
    // An orthographic view down -Z of a unit-sized object, tilted for the cube and the plane.
    match mesh {
        PreviewMesh::Sphere => {
            let r2 = x * x + y * y;
            if r2 > 0.81 {
                return None;
            }
            let z = (0.81 - r2).sqrt();
            let n = normalize([x, y, z]);
            let u = 0.5 + n[0].atan2(n[2]) / std::f32::consts::TAU;
            let v = 0.5 - n[1].asin() / std::f32::consts::PI;
            let t = normalize([n[2], 0.0, -n[0]]);
            Some(([x, y, z], n, t, [u, v]))
        }
        PreviewMesh::Plane => {
            // A plane seen from above at a slant: y in the image is depth along the plane.
            if x.abs() > 0.9 || y.abs() > 0.9 {
                return None;
            }
            Some((
                [x, 0.0, -y],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
                [x * 0.5 / 0.9 + 0.5, y * 0.5 / 0.9 + 0.5],
            ))
        }
        PreviewMesh::Cube => {
            // A box turned to show three faces: the view ray taken into the box's frame (a
            // turn about Y, then a tilt about X) and met with the slabs.
            let (sy, cy) = 0.6f32.sin_cos();
            let (sx, cx) = 0.45f32.sin_cos();
            let to_box = |v: [f32; 3]| {
                let a = [cy * v[0] - sy * v[2], v[1], sy * v[0] + cy * v[2]];
                [a[0], cx * a[1] + sx * a[2], -sx * a[1] + cx * a[2]]
            };
            let from_box = |v: [f32; 3]| {
                let a = [v[0], cx * v[1] - sx * v[2], sx * v[1] + cx * v[2]];
                [cy * a[0] + sy * a[2], a[1], -sy * a[0] + cy * a[2]]
            };
            let origin = to_box([x, y, 2.0]);
            let direction = to_box([0.0, 0.0, -1.0]);
            let half = 0.42;
            let (mut near, mut far) = (f32::NEG_INFINITY, f32::INFINITY);
            let mut axis = 0;
            for i in 0..3 {
                if direction[i].abs() < 1e-6 {
                    if origin[i].abs() > half {
                        return None;
                    }
                    continue;
                }
                let a = (-half - origin[i]) / direction[i];
                let b = (half - origin[i]) / direction[i];
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                if lo > near {
                    near = lo;
                    axis = i;
                }
                far = far.min(hi);
            }
            if near > far || far < 0.0 {
                return None;
            }
            let p = [
                origin[0] + direction[0] * near,
                origin[1] + direction[1] * near,
                origin[2] + direction[2] * near,
            ];
            let mut n = [0.0; 3];
            n[axis] = p[axis].signum();
            let (u_axis, v_axis) = match axis {
                0 => (2, 1),
                1 => (0, 2),
                _ => (0, 1),
            };
            let mut t = [0.0; 3];
            t[u_axis] = 1.0;
            let uv = [
                p[u_axis] / (2.0 * half) + 0.5,
                0.5 - p[v_axis] / (2.0 * half),
            ];
            Some((from_box(p), from_box(n), from_box(t), uv))
        }
    }
}

/// The point the preview shades at pixel `(px, py)` of a `size`-square image, if the mesh
/// covers it.
pub fn preview_point(
    mesh: PreviewMesh,
    size: u32,
    px: u32,
    py: u32,
    time: f32,
) -> Option<SampleContext> {
    let x = (px as f32 + 0.5) / size as f32 * 2.0 - 1.0;
    let y = 1.0 - (py as f32 + 0.5) / size as f32 * 2.0;
    let (position, normal, tangent, uv) = hit(mesh, x, y)?;
    let to_eye = [0.0, 0.0, 1.0];
    let bitangent = [
        normal[1] * tangent[2] - normal[2] * tangent[1],
        normal[2] * tangent[0] - normal[0] * tangent[2],
        normal[0] * tangent[1] - normal[1] * tangent[0],
    ];
    Some(SampleContext {
        uv,
        uv1: uv,
        world_position: position,
        geometry_normal: normal,
        to_eye,
        view_tangent: [
            dot(to_eye, tangent),
            dot(to_eye, bitangent),
            dot(to_eye, normal).max(0.05),
        ],
        camera_position: [0.0, 0.0, 3.0],
        screen_uv: [(x + 1.0) * 0.5, (1.0 - y) * 0.5],
        view_depth: 3.0 - position[2],
        time,
        vertex_color: [1.0; 4],
        paint: [0.0; 4],
    })
}

fn to_byte(linear: f32) -> u8 {
    // sRGB-encoded, as the screen shows it.
    let c = linear.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5) as u8
}

/// The surface graph `program` drawn on `mesh`: lit simply, cut where its opacity mask is below
/// the cutoff (masked graphs), over a checker background where it is translucent.
pub fn preview_surface(
    program: &Program,
    bindings: &Bindings,
    mesh: PreviewMesh,
    size: u32,
    time: f32,
) -> PreviewImage {
    let get = |values: &[Value], name: &str| -> Option<Value> {
        program.output(name).map(|r| values[r as usize])
    };
    let light = normalize([-0.5, 0.7, 0.6]);
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    let (mut covered, mut cut) = (0, 0);
    for py in 0..size {
        for px in 0..size {
            let checker = if ((px / 8) + (py / 8)) % 2 == 0 {
                0.18
            } else {
                0.1
            };
            let background = [checker, checker, checker * 1.1];
            let Some(point) = preview_point(mesh, size, px, py, time) else {
                rgba8.extend(background.map(to_byte));
                rgba8.push(255);
                continue;
            };
            covered += 1;
            let values = evaluate(program, &point, bindings);
            let base = get(&values, "BaseColor").map_or([0.8; 3], |v| v.xyz());
            let emissive = get(&values, "Emissive").map_or([0.0; 3], |v| v.xyz());
            let roughness = get(&values, "Roughness").map_or(0.5, |v| v.v[0]);
            let metallic = get(&values, "Metallic").map_or(0.0, |v| v.v[0]);
            let mask = get(&values, "OpacityMask").map_or(1.0, |v| v.v[0]);
            let opacity = get(&values, "Opacity").map_or(1.0, |v| v.v[0]);
            let blend = program.settings.blend;
            if blend == crate::program::Blend::Masked && mask < program.settings.alpha_cutoff {
                cut += 1;
                rgba8.extend(background.map(to_byte));
                rgba8.push(255);
                continue;
            }
            // The normal out of tangent space, as the renderer's adapter does it.
            let n = point.geometry_normal;
            let normal = match program.is_wired("Normal") {
                true => {
                    let t = normalize([n[2], 0.0, -n[0]]);
                    let t = if dot(t, t) < 0.5 { [1.0, 0.0, 0.0] } else { t };
                    let b = [
                        n[1] * t[2] - n[2] * t[1],
                        n[2] * t[0] - n[0] * t[2],
                        n[0] * t[1] - n[1] * t[0],
                    ];
                    let s = get(&values, "Normal").map_or([0.0, 0.0, 1.0], |v| v.xyz());
                    normalize([
                        t[0] * s[0] + b[0] * s[1] + n[0] * s[2],
                        t[1] * s[0] + b[1] * s[1] + n[1] * s[2],
                        t[2] * s[0] + b[2] * s[1] + n[2] * s[2],
                    ])
                }
                false => n,
            };
            let diffuse = dot(normal, light).max(0.0);
            let half = normalize([light[0], light[1], light[2] + 1.0]);
            let gloss = 2.0 / (roughness.max(0.04) * roughness.max(0.04)) - 2.0;
            let specular = dot(normal, half).max(0.0).powf(gloss.max(1.0)) * (0.04 + metallic);
            let unlit = program.settings.unlit;
            let mut colour = [0.0f32; 3];
            for i in 0..3 {
                let lit = if unlit {
                    base[i]
                } else {
                    base[i] * (1.0 - metallic) * (0.15 + 0.85 * diffuse) + specular
                };
                colour[i] = lit + emissive[i];
                if blend == crate::program::Blend::Translucent {
                    colour[i] =
                        background[i] + (colour[i] - background[i]) * opacity.clamp(0.0, 1.0);
                }
            }
            rgba8.extend(colour.map(to_byte));
            rgba8.push(255);
        }
    }
    PreviewImage {
        width: size,
        height: size,
        rgba8,
        covered,
        cut,
    }
}

/// One instruction's value drawn on `mesh`: a scalar as grey, a vector as its colour. What the
/// Preview Value node and a selected node show.
pub fn preview_value(
    program: &Program,
    value: Ref,
    bindings: &Bindings,
    mesh: PreviewMesh,
    size: u32,
    time: f32,
) -> PreviewImage {
    let mut rgba8 = Vec::with_capacity((size * size * 4) as usize);
    let mut covered = 0;
    for py in 0..size {
        for px in 0..size {
            let Some(point) = preview_point(mesh, size, px, py, time) else {
                rgba8.extend_from_slice(&[24, 24, 28, 255]);
                continue;
            };
            covered += 1;
            let v = evaluate(program, &point, bindings)[value as usize];
            let colour = match v.width {
                1 => [v.v[0]; 3],
                2 => [v.v[0], v.v[1], 0.0],
                _ => [v.v[0], v.v[1], v.v[2]],
            };
            rgba8.extend(colour.map(to_byte));
            rgba8.push(255);
        }
    }
    PreviewImage {
        width: size,
        height: size,
        rgba8,
        covered,
        cut: 0,
    }
}

/// A graph compiled to show one node's output: the graph with its output node set aside and a
/// function output on `pin` of `node` in its place, so what the program answers is that value.
pub fn program_for_node(
    asset: &ackee_graph::GraphAsset,
    node: ackee_graph::NodeId,
    pin: &str,
    options: crate::program::CompileOptions<'_>,
) -> Result<(Program, Ref), crate::program::CompileError> {
    let mut asset = asset.clone();
    let Some(graph) = asset.event_graphs.first_mut() else {
        return Err(crate::program::CompileError {
            at: None,
            message: "a material graph has one graph of values".into(),
        });
    };
    graph
        .nodes
        .retain(|n| ackee_graph::MaterialDomain::of_output(&n.key).is_none());
    graph
        .links
        .retain(|l| graph.nodes.iter().any(|n| n.id == l.to.0));
    let id = ackee_graph::NodeId(graph.nodes.iter().map(|n| n.id.0).max().unwrap_or(0) + 1);
    let mut output = ackee_graph::Node::new(id, "material.FunctionOutput", [0.0, 0.0]);
    output.settings.insert(
        "name".to_owned(),
        ackee_graph::PropertyLiteral::Text("Preview".into()),
    );
    graph.nodes.push(output);
    graph.links.push(ackee_graph::Link::new(
        ackee_graph::PinRef::new(node, pin),
        ackee_graph::PinRef::new(id, "In"),
    ));
    let program = crate::program::compile(&asset, options)?;
    let value = program.output("Preview").expect("the preview's output");
    Ok((program, value))
}
