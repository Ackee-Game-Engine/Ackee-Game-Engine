//! The template materials expressed as graphs (74a).
//!
//! A template material is a fixed recipe: maps multiplied by factors, a normal map unpacked
//! and scaled, parallax and a detail normal where the material asks. [`template_graph`] writes
//! that recipe as a material graph, node for node in the order `material_surface`
//! (`common/forward_shading.wgsl`) computes it, so the graph compiles to the same arithmetic and
//! a template drawn through its graph renders as the template does. What the template's
//! lighting reads from the material's uniform -- the occlusion strength, the emissive factor
//! and strength, the index of refraction, the porosity, the alpha cutoff -- stays in the
//! uniform, as it does for every graph material.
//!
//! Faces (skin, eyes, teeth) are shading models rather than recipes, and per-material lighting
//! models are not in Phase 74; nor are the glTF layers (clearcoat, sheen, transmission and the
//! rest), whose maps sit in slots a graph's textures use. Those stay templates
//! ([`TemplateMaterial::convertible`] says why).

use std::collections::BTreeMap;

use ackee_graph::{
    EventGraph, GRAPH_VERSION, GraphAsset, GraphKind, Link, Node, NodeId, PinRef, PropertyLiteral,
};

/// Builds a material graph in code: for the template conversions, the samples and the tests.
#[derive(Debug, Clone, Default)]
pub struct GraphBuilder {
    nodes: Vec<Node>,
    links: Vec<Link>,
}

impl GraphBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `material.<name>` with pin values and settings, and answers its id.
    pub fn node(
        &mut self,
        name: &str,
        pins: &[(&str, PropertyLiteral)],
        settings: &[(&str, PropertyLiteral)],
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32 + 1);
        let at = self.nodes.len() as f32;
        let mut node = Node::new(id, format!("material.{name}"), [at * 220.0, 0.0]);
        for (pin, value) in pins {
            node.pins.insert((*pin).to_owned(), value.clone());
        }
        for (setting, value) in settings {
            node.settings.insert((*setting).to_owned(), value.clone());
        }
        self.nodes.push(node);
        id
    }

    pub fn wire(&mut self, from: NodeId, output: &str, to: NodeId, input: &str) {
        self.links
            .push(Link::new(PinRef::new(from, output), PinRef::new(to, input)));
    }

    pub fn asset(&self) -> GraphAsset {
        GraphAsset {
            version: GRAPH_VERSION,
            kind: GraphKind::Material,
            event_graphs: vec![EventGraph {
                name: "Material".into(),
                nodes: self.nodes.clone(),
                links: self.links.clone(),
                comments: Vec::new(),
            }],
            ..Default::default()
        }
    }
}

/// A number setting or pin value.
pub fn number(x: f32) -> PropertyLiteral {
    PropertyLiteral::Number(f64::from(x))
}

/// A vector setting or pin value.
pub fn vector(v: &[f32]) -> PropertyLiteral {
    PropertyLiteral::Vector(v.iter().map(|x| f64::from(*x)).collect())
}

pub fn text(s: &str) -> PropertyLiteral {
    PropertyLiteral::Text(s.to_owned())
}

pub fn flag(b: bool) -> PropertyLiteral {
    PropertyLiteral::Bool(b)
}

/// How a template blends and shades.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TemplateKind {
    #[default]
    Lit,
    Unlit,
    Masked,
    Transparent,
    /// Skin, an eye, teeth, the tearline or the eye's occlusion shell.
    Face,
}

/// What a template material is, as far as its recipe goes: which maps it has (by texture
/// slot, [`crate::TEXTURE_SLOTS`]) and its factors.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateMaterial {
    pub kind: TemplateKind,
    pub maps: [bool; 10],
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub normal_scale: f32,
    pub height_scale: f32,
    pub detail_scale: f32,
    pub detail_strength: f32,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    /// Global parameters the base colour and roughness are multiplied by.
    pub base_color_parameter: Option<String>,
    pub roughness_parameter: Option<String>,
    /// Whether the material has any glTF layer (clearcoat, sheen, transmission, ...), a
    /// texture transform, or a diffusion profile.
    pub layered: bool,
}

impl Default for TemplateMaterial {
    fn default() -> Self {
        Self {
            kind: TemplateKind::Lit,
            maps: [false; 10],
            base_color: [1.0; 4],
            metallic: 0.0,
            roughness: 0.6,
            normal_scale: 1.0,
            height_scale: 0.05,
            detail_scale: 8.0,
            detail_strength: 0.0,
            alpha_cutoff: 0.5,
            double_sided: false,
            base_color_parameter: None,
            roughness_parameter: None,
            layered: false,
        }
    }
}

const BASE: usize = 0;
const NORMAL: usize = 1;
const METALLIC_ROUGHNESS: usize = 2;
const OCCLUSION: usize = 3;
const EMISSIVE: usize = 4;
const HEIGHT: usize = 8;
const DETAIL: usize = 9;

impl TemplateMaterial {
    /// Why this template stays a template, or `None` when it converts.
    pub fn convertible(&self) -> Option<&'static str> {
        if self.kind == TemplateKind::Face {
            return Some(
                "skin, eyes and teeth are shading models, and per-material lighting models are \
                 not in Phase 74",
            );
        }
        if self.layered {
            return Some(
                "the glTF layers' maps (clearcoat, sheen, the packed layer map) sit in slots a \
                 graph's textures use, so a layered material stays a template",
            );
        }
        if (5..8).any(|slot| self.maps[slot]) {
            return Some("its clearcoat, sheen or layer slot holds a map");
        }
        None
    }
}

/// The graph a template's recipe is, or why it stays a template.
pub fn template_graph(m: &TemplateMaterial) -> Result<GraphAsset, &'static str> {
    if let Some(why) = m.convertible() {
        return Err(why);
    }
    let mut g = GraphBuilder::new();
    let texture = |g: &mut GraphBuilder, slot: usize, srgb: bool| {
        g.node(
            "TextureSample",
            &[],
            &[
                ("texture", text(crate::TEXTURE_SLOTS[slot])),
                ("srgb", flag(srgb)),
            ],
        )
    };
    let scalar = |g: &mut GraphBuilder, name: &str, value: f32| {
        g.node(
            "ScalarParameter",
            &[],
            &[("name", text(name)), ("default", number(value))],
        )
    };
    let output = g.node(
        "Surface",
        &[],
        &[
            (
                "blend",
                text(match m.kind {
                    TemplateKind::Masked => "Masked",
                    TemplateKind::Transparent => "Translucent",
                    _ => "Opaque",
                }),
            ),
            (
                "shading",
                text(if m.kind == TemplateKind::Unlit {
                    "Unlit"
                } else {
                    "Lit"
                }),
            ),
            ("two_sided", flag(m.double_sided)),
            ("alpha_cutoff", number(m.alpha_cutoff)),
        ],
    );
    let lit = m.kind != TemplateKind::Unlit;
    // The parallax walk first, because it decides where every map is sampled. Unlit samples
    // its maps at the mesh's UV.
    let uv = (lit && m.maps[HEIGHT]).then(|| {
        let parallax = g.node(
            "ParallaxUV",
            &[],
            &[("texture", text(crate::TEXTURE_SLOTS[HEIGHT]))],
        );
        let depth = scalar(&mut g, "height_scale", m.height_scale);
        g.wire(depth, "Out", parallax, "Scale");
        parallax
    });
    let sample = |g: &mut GraphBuilder, slot: usize, srgb: bool| {
        let node = texture(g, slot, srgb);
        if let Some(uv) = uv {
            g.wire(uv, "UV", node, "UV");
        }
        node
    };
    // Base colour: map × factor × the global parameter it names (`material_albedo`).
    let factor = g.node(
        "VectorParameter",
        &[],
        &[
            ("name", text("base_color")),
            ("default", vector(&m.base_color)),
        ],
    );
    let mut albedo = (factor, "RGBA");
    if m.maps[BASE] {
        let map = sample(&mut g, BASE, true);
        let multiplied = g.node("Multiply", &[], &[]);
        g.wire(map, "RGBA", multiplied, "A");
        g.wire(factor, "RGBA", multiplied, "B");
        albedo = (multiplied, "Out");
    }
    if let Some(name) = &m.base_color_parameter {
        let global = g.node("GlobalParameter", &[], &[("name", text(name))]);
        let multiplied = g.node("Multiply", &[], &[]);
        g.wire(albedo.0, albedo.1, multiplied, "A");
        g.wire(global, "RGBA", multiplied, "B");
        albedo = (multiplied, "Out");
    }
    // The output keeps the leading three components for the colour, and the fourth is the
    // alpha, as `albedo.rgb` and `albedo.a` are.
    let split = g.node("Split", &[], &[]);
    g.wire(albedo.0, albedo.1, split, "In");
    g.wire(albedo.0, albedo.1, output, "BaseColor");
    let alpha_pin = if m.kind == TemplateKind::Masked {
        "OpacityMask"
    } else {
        "Opacity"
    };
    g.wire(split, "A", output, alpha_pin);
    // Emissive: the map, which the uniform's factor multiplies as it does for a template.
    if m.maps[EMISSIVE] {
        let map = sample(&mut g, EMISSIVE, true);
        g.wire(map, "RGB", output, "Emissive");
    } else {
        let white = g.node("Vector", &[], &[("value", vector(&[1.0, 1.0, 1.0, 1.0]))]);
        g.wire(white, "RGB", output, "Emissive");
    }
    if !lit {
        return Ok(g.asset());
    }
    // Metallic and roughness: factor × map (`material_surface`).
    let metallic = scalar(&mut g, "metallic", m.metallic);
    let mut roughness = (scalar(&mut g, "roughness", m.roughness), "Out");
    if let Some(name) = &m.roughness_parameter {
        let global = g.node("GlobalParameter", &[], &[("name", text(name))]);
        let multiplied = g.node("Multiply", &[], &[]);
        g.wire(roughness.0, roughness.1, multiplied, "A");
        g.wire(global, "X", multiplied, "B");
        roughness = (multiplied, "Out");
    }
    if m.maps[METALLIC_ROUGHNESS] {
        let map = sample(&mut g, METALLIC_ROUGHNESS, false);
        let metal = g.node("Multiply", &[], &[]);
        g.wire(metallic, "Out", metal, "A");
        g.wire(map, "B", metal, "B");
        g.wire(metal, "Out", output, "Metallic");
        let rough = g.node("Multiply", &[], &[]);
        g.wire(roughness.0, roughness.1, rough, "A");
        g.wire(map, "G", rough, "B");
        g.wire(rough, "Out", output, "Roughness");
    } else {
        g.wire(metallic, "Out", output, "Metallic");
        g.wire(roughness.0, roughness.1, output, "Roughness");
    }
    // Occlusion: the map's red; the uniform's strength applies it.
    if m.maps[OCCLUSION] {
        let map = sample(&mut g, OCCLUSION, false);
        g.wire(map, "R", output, "Occlusion");
    }
    // The normal: the map unpacked and scaled, then the detail normal over it.
    let mut normal: Option<(NodeId, &str)> = None;
    if m.maps[NORMAL] {
        let map = sample(&mut g, NORMAL, false);
        let unpack = g.node("NormalMap", &[], &[]);
        let scale = scalar(&mut g, "normal_scale", m.normal_scale);
        g.wire(map, "RGBA", unpack, "Sample");
        g.wire(scale, "Out", unpack, "Strength");
        normal = Some((unpack, "Normal"));
    }
    if m.maps[DETAIL] && m.detail_strength > 0.0 {
        let detail = g.node(
            "DetailNormal",
            &[("Normal", vector(&[0.0, 0.0, 1.0]))],
            &[("texture", text(crate::TEXTURE_SLOTS[DETAIL]))],
        );
        if let Some((from, pin)) = normal {
            g.wire(from, pin, detail, "Normal");
        }
        if let Some(uv) = uv {
            g.wire(uv, "UV", detail, "UV");
        }
        let scale = scalar(&mut g, "detail_scale", m.detail_scale);
        let strength = scalar(&mut g, "detail_strength", m.detail_strength);
        g.wire(scale, "Out", detail, "Scale");
        g.wire(strength, "Out", detail, "Strength");
        normal = Some((detail, "Normal"));
    }
    if let Some((from, pin)) = normal {
        g.wire(from, pin, output, "Normal");
    }
    Ok(g.asset())
}

/// The parameter values a template's graph is drawn with: its factors, which are the graph's
/// parameter defaults already. Kept for a caller that builds the block from a template whose
/// factors change.
pub fn template_parameters(m: &TemplateMaterial) -> BTreeMap<String, [f32; 4]> {
    let s = |x: f32| [x, 0.0, 0.0, 0.0];
    BTreeMap::from([
        ("base_color".to_owned(), m.base_color),
        ("metallic".to_owned(), s(m.metallic)),
        ("roughness".to_owned(), s(m.roughness)),
        ("normal_scale".to_owned(), s(m.normal_scale)),
        ("height_scale".to_owned(), s(m.height_scale)),
        ("detail_scale".to_owned(), s(m.detail_scale)),
        ("detail_strength".to_owned(), s(m.detail_strength)),
    ])
}
