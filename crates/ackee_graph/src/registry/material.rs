//! The nodes of material graphs (Phase 74), as one table.
//!
//! A material graph (`*.matgraph.ron`, [`GraphKind::Material`](crate::GraphKind)) is dataflow,
//! as a synth graph is: a wire carries a value from an output to an input, and an input with
//! no wire holds the value set on the node. Values are one to four floats; an input takes any
//! width and the material compiler (`ackee_material`) widens a scalar or keeps the leading
//! components of a vector, the way a shading language does. The graph is never compiled to
//! bytecode: `ackee_material` compiles it to the WGSL function that fills the renderer's
//! `SurfaceInputs`, and evaluates it on the CPU for tests. This table is what the editor, the
//! compiler and the evaluator agree on.
//!
//! One output node says what the graph is: [`Surface`](material_nodes) for a mesh's material,
//! `Decal`, `LightFunction`, `FogDensity`, `PostProcess` and `Ui` for the other domains, and
//! `FunctionOutput` for a material function -- a graph that other graphs place as a node,
//! which is also what a layer is.

use std::collections::BTreeMap;

use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::format::PropertyLiteral;

use super::{NodeDef, NodeKind, NodeOp, PinDef, PinDir, PinKind, ResolveError, invalid};

/// How wide a material pin is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MaterialPin {
    /// One float.
    Scalar,
    Vec2,
    Vec3,
    Vec4,
    /// As wide as what reaches it: the arithmetic nodes, whose result is as wide as their
    /// widest input.
    Any,
}

impl MaterialPin {
    /// The number of components, with `Any` as one (its unwired value is a scalar).
    pub const fn width(self) -> usize {
        match self {
            Self::Scalar | Self::Any => 1,
            Self::Vec2 => 2,
            Self::Vec3 => 3,
            Self::Vec4 => 4,
        }
    }

    fn type_desc(self) -> TypeDesc {
        match self {
            Self::Scalar | Self::Any => TypeDesc::F32,
            Self::Vec2 => TypeDesc::Vec2,
            Self::Vec3 => TypeDesc::Vec3,
            Self::Vec4 => TypeDesc::Vec4,
        }
    }

    fn default_value(self, value: [f32; 4]) -> PropertyValue {
        match self {
            Self::Scalar | Self::Any => PropertyValue::F32(value[0]),
            Self::Vec2 => PropertyValue::Vec2([value[0], value[1]]),
            Self::Vec3 => PropertyValue::Vec3([value[0], value[1], value[2]]),
            Self::Vec4 => PropertyValue::Vec4(value),
        }
    }
}

/// What a setting of a material node holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialSettingKind {
    /// One of a fixed set of names.
    Choice(&'static [&'static str]),
    /// A parameter's or an input's name.
    Name,
    /// A number.
    Number,
    /// Up to four numbers.
    Vector,
    /// True or false.
    Flag,
    /// A texture file, relative to the asset root.
    Texture,
    /// A material graph file (`*.matgraph.ron`), relative to the asset root.
    Graph,
    /// A list of material graph files.
    Graphs,
    /// A list of names (a function's pins; a custom node's `name:type` inputs).
    Names,
    /// WGSL source.
    Code,
}

/// A setting of a material node.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialSetting {
    pub name: &'static str,
    pub what: MaterialSettingKind,
}

/// Which domains a node may sit in, as a mask of [`MaterialDomain`] bits.
pub type DomainMask = u8;

/// What a material graph draws: the domain its output node names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MaterialDomain {
    /// A mesh's surface: what `shade_lit` lights, in forward and in the G-buffer.
    Surface,
    /// A decal projected onto the surfaces in its box.
    Decal,
    /// What a light's colour is multiplied by where it lands.
    LightFunction,
    /// A fog volume's density (and colour) at a point inside it.
    FogDensity,
    /// A full-screen effect over the frame (63c's interface).
    PostProcess,
    /// A UI draw's colour (59a's quads).
    Ui,
    /// A material function or layer: a graph placed as a node in other graphs.
    Function,
}

impl MaterialDomain {
    pub const ALL: [Self; 7] = [
        Self::Surface,
        Self::Decal,
        Self::LightFunction,
        Self::FogDensity,
        Self::PostProcess,
        Self::Ui,
        Self::Function,
    ];

    pub const fn bit(self) -> DomainMask {
        1 << self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Surface => "surface",
            Self::Decal => "decal",
            Self::LightFunction => "light function",
            Self::FogDensity => "fog density",
            Self::PostProcess => "post-process",
            Self::Ui => "UI",
            Self::Function => "material function",
        }
    }

    /// The output node a graph of this domain ends in.
    pub const fn output_key(self) -> &'static str {
        match self {
            Self::Surface => "material.Surface",
            Self::Decal => "material.Decal",
            Self::LightFunction => "material.LightFunction",
            Self::FogDensity => "material.FogDensity",
            Self::PostProcess => "material.PostProcess",
            Self::Ui => "material.Ui",
            Self::Function => "material.FunctionOutput",
        }
    }

    /// The domain an output node's key names.
    pub fn of_output(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.output_key() == key)
    }
}

/// Every domain.
pub const ANY_DOMAIN: DomainMask = 0x7f;
/// Everything that shades a point on geometry: a mesh, a decal, and a function placed in
/// either.
pub const GEOMETRY: DomainMask =
    MaterialDomain::Surface.bit() | MaterialDomain::Decal.bit() | MaterialDomain::Function.bit();
/// Everything with a position in the world (all but the post-process and UI domains).
pub const WORLD: DomainMask =
    GEOMETRY | MaterialDomain::LightFunction.bit() | MaterialDomain::FogDensity.bit();
/// What reads the frame behind the surface.
pub const SCREEN: DomainMask = MaterialDomain::Surface.bit()
    | MaterialDomain::PostProcess.bit()
    | MaterialDomain::Function.bit();

/// A material node: its pins, settings, and where it may be used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaterialNode {
    /// The registry key, `material.<Name>`.
    pub key: &'static str,
    pub title: &'static str,
    pub category: &'static str,
    /// Inputs, with their width and the value each holds unwired.
    pub inputs: &'static [(&'static str, MaterialPin, [f32; 4])],
    pub outputs: &'static [(&'static str, MaterialPin)],
    pub settings: &'static [MaterialSetting],
    pub tooltip: &'static str,
    /// The domains it may sit in.
    pub domains: DomainMask,
    /// Why the Downlevel tier cannot build it, for a node that needs what only the Full tier
    /// has (a compute pass's output, or a binding the Downlevel budget has no room for).
    /// `None` for every node both tiers compile.
    pub full_only: Option<&'static str>,
}

/// A blend mode's names, as the `Surface` node's `blend` setting has them.
pub const BLEND_MODES: &[&str] = &["Opaque", "Masked", "Translucent"];
/// The shading models a surface graph chooses between. Lighting stays the engine's: these
/// are the two the forward and deferred paths already have.
pub const SHADING_MODELS: &[&str] = &["Lit", "Unlit"];
/// A custom node's result types.
pub const CUSTOM_TYPES: &[&str] = &["f32", "vec2", "vec3", "vec4"];
/// The two places a post-process graph can run (63c).
pub const POST_STAGES: &[&str] = &["BeforeTonemap", "AfterTonemap"];

const fn setting(name: &'static str, what: MaterialSettingKind) -> MaterialSetting {
    MaterialSetting { name, what }
}

const ZERO: [f32; 4] = [0.0; 4];
const ONE: [f32; 4] = [1.0; 4];
const fn s(v: f32) -> [f32; 4] {
    [v, 0.0, 0.0, 0.0]
}

/// Every material node this build knows, in catalog order.
pub fn material_nodes() -> &'static [MaterialNode] {
    use MaterialPin::*;
    use MaterialSettingKind::*;
    const OUTPUT: &str = "Material|Output";
    const INPUTS: &str = "Material|Inputs";
    const PARAMETERS: &str = "Material|Parameters";
    const TEXTURES: &str = "Material|Textures";
    const MATHS: &str = "Material|Maths";
    const VECTORS: &str = "Material|Vectors";
    const EFFECTS: &str = "Material|Effects";
    const FUNCTIONS: &str = "Material|Functions";
    const SCENE_COLOUR: &str = "it reads the copy of the frame that transmission reads, which \
                                only the Full tier makes";
    const SCENE_DEPTH: &str = "it reads the pre-pass depth as a texture, which the Downlevel \
                               tier's forward pass has no texture slot left to bind";
    const COMPUTE_GI: &str = "it reads the dynamic GI's probes, which compute passes trace and \
                              update, and the Downlevel tier has no compute shaders";
    #[allow(clippy::too_many_arguments)]
    const fn n(
        key: &'static str,
        title: &'static str,
        category: &'static str,
        inputs: &'static [(&'static str, MaterialPin, [f32; 4])],
        outputs: &'static [(&'static str, MaterialPin)],
        settings: &'static [MaterialSetting],
        tooltip: &'static str,
        domains: DomainMask,
    ) -> MaterialNode {
        MaterialNode {
            key,
            title,
            category,
            inputs,
            outputs,
            settings,
            tooltip,
            domains,
            full_only: None,
        }
    }
    const fn full(mut node: MaterialNode, why: &'static str) -> MaterialNode {
        node.full_only = Some(why);
        node
    }
    const AB: &[(&str, MaterialPin, [f32; 4])] = &[("A", Any, ZERO), ("B", Any, ONE)];
    const X: &[(&str, MaterialPin, [f32; 4])] = &[("X", Any, ZERO)];
    const OUT: &[(&str, MaterialPin)] = &[("Out", Any)];
    const OUT_SCALAR: &[(&str, MaterialPin)] = &[("Out", Scalar)];
    const SAMPLE_OUT: &[(&str, MaterialPin)] = &[
        ("RGBA", Vec4),
        ("RGB", Vec3),
        ("R", Scalar),
        ("G", Scalar),
        ("B", Scalar),
        ("A", Scalar),
    ];
    const TEXTURE_SETTINGS: &[MaterialSetting] = &[
        setting("texture", Name),
        setting("default", Texture),
        setting("srgb", Flag),
    ];
    const LAYER_OUT: &[(&str, MaterialPin)] = &[
        ("BaseColor", Vec3),
        ("Normal", Vec3),
        ("Roughness", Scalar),
        ("Metallic", Scalar),
        ("Occlusion", Scalar),
        ("Emissive", Vec3),
    ];
    static NODES: &[MaterialNode] = &[
        // ----- outputs ---------------------------------------------------------------------
        n(
            "material.Surface",
            "Surface",
            OUTPUT,
            &[
                ("BaseColor", Vec3, [0.8, 0.8, 0.8, 0.0]),
                ("Metallic", Scalar, ZERO),
                ("Roughness", Scalar, s(0.5)),
                ("Normal", Vec3, [0.0, 0.0, 1.0, 0.0]),
                ("Occlusion", Scalar, ONE),
                ("Emissive", Vec3, ZERO),
                ("Opacity", Scalar, ONE),
                ("OpacityMask", Scalar, ONE),
                ("SubsurfaceColor", Vec3, ZERO),
                ("ClearCoat", Scalar, ZERO),
                ("ClearCoatRoughness", Scalar, s(0.03)),
                ("Anisotropy", Scalar, ZERO),
                ("WorldPositionOffset", Vec3, ZERO),
            ],
            &[],
            &[
                setting("blend", Choice(BLEND_MODES)),
                setting("shading", Choice(SHADING_MODELS)),
                setting("two_sided", Flag),
                setting("alpha_cutoff", Number),
            ],
            "What a mesh's surface is at a point: the renderer's `SurfaceInputs`, which the \
             engine lights. The normal is in tangent space; the world-position offset moves \
             the vertex and is bounded",
            MaterialDomain::Surface.bit(),
        ),
        n(
            "material.Decal",
            "Decal",
            OUTPUT,
            &[
                ("BaseColor", Vec3, [0.5, 0.5, 0.5, 0.0]),
                ("Opacity", Scalar, ONE),
                ("Normal", Vec3, [0.0, 0.0, 1.0, 0.0]),
                ("Roughness", Scalar, s(0.5)),
                ("Metallic", Scalar, ZERO),
                ("Emissive", Vec3, ZERO),
            ],
            &[],
            &[],
            "What a decal paints onto the surfaces in its box, before they are lit",
            MaterialDomain::Decal.bit(),
        ),
        n(
            "material.LightFunction",
            "Light Function",
            OUTPUT,
            &[("Color", Vec3, ONE)],
            &[],
            &[],
            "What a light's colour is multiplied by where it lands: a window's pattern, a \
             flickering bulb, the shade of leaves",
            MaterialDomain::LightFunction.bit(),
        ),
        n(
            "material.FogDensity",
            "Fog Density",
            OUTPUT,
            &[("Density", Scalar, ONE), ("Albedo", Vec3, ONE)],
            &[],
            &[],
            "A fog volume's density at a point inside it, as a multiple of the volume's own, \
             and what it scatters",
            MaterialDomain::FogDensity.bit(),
        ),
        n(
            "material.PostProcess",
            "Post Process",
            OUTPUT,
            &[("Color", Vec3, ZERO), ("Opacity", Scalar, ONE)],
            &[],
            &[setting("stage", Choice(POST_STAGES))],
            "The frame's colour after this effect, blended over the frame by Opacity. An \
             unwired Color keeps the scene's",
            MaterialDomain::PostProcess.bit(),
        ),
        n(
            "material.Ui",
            "UI",
            OUTPUT,
            &[("Color", Vec3, ONE), ("Opacity", Scalar, ONE)],
            &[],
            &[],
            "A UI draw's colour and opacity at a point of its quad",
            MaterialDomain::Ui.bit(),
        ),
        n(
            "material.FunctionInput",
            "Function Input",
            FUNCTIONS,
            &[("Preview", Any, ZERO)],
            &[("Out", Any)],
            &[setting("name", Name)],
            "An input of a material function: what the node that places the function is \
             wired with, else Preview",
            MaterialDomain::Function.bit(),
        ),
        n(
            "material.FunctionOutput",
            "Function Output",
            FUNCTIONS,
            &[("In", Any, ZERO)],
            &[],
            &[setting("name", Name)],
            "An output of a material function",
            MaterialDomain::Function.bit(),
        ),
        // ----- what the point is -----------------------------------------------------------
        n(
            "material.TexCoord",
            "Texture Coordinate",
            INPUTS,
            &[],
            &[("UV", Vec2)],
            &[setting("channel", Number)],
            "The mesh's UV set 0 or 1 (a decal's own UV in its box; the screen's in a \
             post-process or UI graph)",
            ANY_DOMAIN,
        ),
        n(
            "material.WorldPosition",
            "World Position",
            INPUTS,
            &[],
            &[("Out", Vec3)],
            &[],
            "Where the point is in the world, in metres",
            WORLD,
        ),
        n(
            "material.VertexNormal",
            "Vertex Normal",
            INPUTS,
            &[],
            &[("Out", Vec3)],
            &[],
            "The geometry's normal in world space, facing the eye on a back face",
            GEOMETRY,
        ),
        n(
            "material.ViewDirection",
            "View Direction",
            INPUTS,
            &[],
            &[("Out", Vec3)],
            &[],
            "The unit direction from the point to the camera",
            WORLD,
        ),
        n(
            "material.CameraPosition",
            "Camera Position",
            INPUTS,
            &[],
            &[("Out", Vec3)],
            &[],
            "Where the camera is, in metres",
            ANY_DOMAIN,
        ),
        n(
            "material.VertexColor",
            "Vertex Color",
            INPUTS,
            &[],
            &[("RGBA", Vec4), ("RGB", Vec3), ("A", Scalar)],
            &[],
            "The mesh's painted vertex colour (white where it has none)",
            GEOMETRY,
        ),
        n(
            "material.PaintWeights",
            "Paint Weights",
            INPUTS,
            &[],
            &[
                ("Weights", Vec4),
                ("R", Scalar),
                ("G", Scalar),
                ("B", Scalar),
                ("A", Scalar),
            ],
            &[],
            "The blend weights mesh paint left on the vertices (Phase 78's vertex_paint \
             layers): four masks for a Layer Blend, zero where nothing was painted",
            GEOMETRY,
        ),
        n(
            "material.Time",
            "Time",
            INPUTS,
            &[],
            &[("Seconds", Scalar)],
            &[],
            "The game's time in seconds: the fixed-step clock, so a replay repeats it",
            ANY_DOMAIN,
        ),
        n(
            "material.ScreenPosition",
            "Screen Position",
            INPUTS,
            &[],
            &[("UV", Vec2)],
            &[],
            "Where the point is on the screen, 0 to 1 from the top left",
            ANY_DOMAIN,
        ),
        n(
            "material.PixelDepth",
            "Pixel Depth",
            INPUTS,
            &[],
            &[("Out", Scalar)],
            &[],
            "How far in front of the camera the point is, in metres",
            WORLD,
        ),
        full(
            n(
                "material.SceneColor",
                "Scene Color",
                INPUTS,
                &[("Offset", Vec2, ZERO)],
                &[("RGB", Vec3)],
                &[],
                "The frame behind the point (the copy transmission reads), offset in screen \
                 UV; in a post-process graph, the frame being processed",
                SCREEN,
            ),
            SCENE_COLOUR,
        ),
        full(
            n(
                "material.DepthFade",
                "Depth Fade",
                INPUTS,
                &[("FadeDistance", Scalar, ONE)],
                &[("Out", Scalar)],
                &[],
                "0 where the point touches what is behind it, rising to 1 over FadeDistance \
                 metres: soft edges where water or smoke meets the ground",
                MaterialDomain::Surface.bit() | MaterialDomain::Function.bit(),
            ),
            SCENE_DEPTH,
        ),
        n(
            "material.Wetness",
            "Wetness",
            INPUTS,
            &[],
            &[("Out", Scalar)],
            &[],
            "How wet the weather has made the ground here, 0 to 1 (the surface-state grid)",
            WORLD,
        ),
        full(
            n(
                "material.DynamicIrradiance",
                "Dynamic Irradiance",
                INPUTS,
                &[],
                &[("RGB", Vec3)],
                &[],
                "The light the dynamic GI's probes (DDGI) carry to the point, per unit albedo: \
                 for a surface that glows with what is around it",
                GEOMETRY,
            ),
            COMPUTE_GI,
        ),
        // ----- parameters ------------------------------------------------------------------
        n(
            "material.ScalarParameter",
            "Scalar Parameter",
            PARAMETERS,
            &[],
            &[("Out", Scalar)],
            &[setting("name", Name), setting("default", Number)],
            "A number a material instance overrides and gameplay sets per entity",
            ANY_DOMAIN,
        ),
        n(
            "material.VectorParameter",
            "Vector Parameter",
            PARAMETERS,
            &[],
            &[("RGBA", Vec4), ("RGB", Vec3), ("A", Scalar)],
            &[setting("name", Name), setting("default", Vector)],
            "A colour or vector a material instance overrides and gameplay sets per entity",
            ANY_DOMAIN,
        ),
        n(
            "material.GlobalParameter",
            "Global Parameter",
            PARAMETERS,
            &[],
            &[("RGBA", Vec4), ("RGB", Vec3), ("X", Scalar)],
            &[setting("name", Name)],
            "A global material parameter (Phase 19: `environment.parameters`, or set from \
             gameplay by name); one where nothing set it",
            ANY_DOMAIN,
        ),
        n(
            "material.StaticSwitch",
            "Static Switch",
            PARAMETERS,
            &[("True", Any, ONE), ("False", Any, ZERO)],
            OUT,
            &[setting("name", Name), setting("default", Flag)],
            "Picks one input when the material is cooked, from the instance's switch of this \
             name: the branch not taken costs nothing",
            ANY_DOMAIN,
        ),
        // ----- textures --------------------------------------------------------------------
        n(
            "material.TextureSample",
            "Texture Sample",
            TEXTURES,
            &[("UV", Vec2, ZERO)],
            SAMPLE_OUT,
            TEXTURE_SETTINGS,
            "A texture parameter at a UV (the mesh's UV set 0 unwired)",
            ANY_DOMAIN,
        ),
        n(
            "material.TriplanarSample",
            "Triplanar Sample",
            TEXTURES,
            &[("Scale", Scalar, ONE), ("Sharpness", Scalar, s(4.0))],
            &[("RGBA", Vec4), ("RGB", Vec3)],
            TEXTURE_SETTINGS,
            "A texture projected along the three world axes and blended by the normal: rock \
             and moss with no UVs to stretch",
            GEOMETRY,
        ),
        n(
            "material.WorldAlignedSample",
            "World Aligned Sample",
            TEXTURES,
            &[("Scale", Scalar, ONE)],
            &[("RGBA", Vec4), ("RGB", Vec3)],
            TEXTURE_SETTINGS,
            "A texture projected straight down onto the world's XZ plane, Scale metres a tile",
            WORLD,
        ),
        n(
            "material.NormalMap",
            "Normal Map",
            TEXTURES,
            &[
                ("Sample", Vec4, [0.5, 0.5, 1.0, 1.0]),
                ("Strength", Scalar, ONE),
            ],
            &[("Normal", Vec3)],
            &[],
            "A normal map's texel unpacked into a tangent-space normal, X and Y scaled by \
             Strength",
            ANY_DOMAIN,
        ),
        n(
            "material.ParallaxUV",
            "Parallax UV",
            TEXTURES,
            &[("UV", Vec2, ZERO), ("Scale", Scalar, s(0.05))],
            &[("UV", Vec2)],
            TEXTURE_SETTINGS,
            "Where the eye really lands on a height map's relief (parallax occlusion). The \
             Full tier's; Downlevel passes the UV through",
            GEOMETRY,
        ),
        n(
            "material.DetailNormal",
            "Detail Normal",
            TEXTURES,
            &[
                ("Normal", Vec3, [0.0, 0.0, 1.0, 0.0]),
                ("UV", Vec2, ZERO),
                ("Scale", Scalar, s(8.0)),
                ("Strength", Scalar, ZERO),
            ],
            &[("Normal", Vec3)],
            TEXTURE_SETTINGS,
            "A tiling normal map's grain over a normal (whiteout blend). The Full tier's; \
             Downlevel passes the normal through",
            GEOMETRY,
        ),
        // ----- maths -----------------------------------------------------------------------
        n(
            "material.Scalar",
            "Scalar",
            MATHS,
            &[],
            OUT_SCALAR,
            &[setting("value", Number)],
            "A constant",
            ANY_DOMAIN,
        ),
        n(
            "material.Vector",
            "Vector",
            MATHS,
            &[],
            &[("RGBA", Vec4), ("RGB", Vec3), ("RG", Vec2)],
            &[setting("value", Vector)],
            "A constant colour or vector",
            ANY_DOMAIN,
        ),
        n(
            "material.Add",
            "Add",
            MATHS,
            &[("A", Any, ZERO), ("B", Any, ZERO)],
            OUT,
            &[],
            "A + B",
            ANY_DOMAIN,
        ),
        n(
            "material.Subtract",
            "Subtract",
            MATHS,
            &[("A", Any, ZERO), ("B", Any, ZERO)],
            OUT,
            &[],
            "A - B",
            ANY_DOMAIN,
        ),
        n(
            "material.Multiply",
            "Multiply",
            MATHS,
            AB,
            OUT,
            &[],
            "A × B",
            ANY_DOMAIN,
        ),
        n(
            "material.Divide",
            "Divide",
            MATHS,
            AB,
            OUT,
            &[],
            "A ÷ B",
            ANY_DOMAIN,
        ),
        n(
            "material.Min",
            "Min",
            MATHS,
            AB,
            OUT,
            &[],
            "The smaller of A and B",
            ANY_DOMAIN,
        ),
        n(
            "material.Max",
            "Max",
            MATHS,
            AB,
            OUT,
            &[],
            "The larger of A and B",
            ANY_DOMAIN,
        ),
        n(
            "material.Power",
            "Power",
            MATHS,
            &[("Base", Any, ONE), ("Exponent", Any, ONE)],
            OUT,
            &[],
            "Base to the power of Exponent (Base below zero is taken as zero)",
            ANY_DOMAIN,
        ),
        n(
            "material.Lerp",
            "Lerp",
            MATHS,
            &[("A", Any, ZERO), ("B", Any, ONE), ("Alpha", Any, s(0.5))],
            OUT,
            &[],
            "A + (B - A) × Alpha",
            ANY_DOMAIN,
        ),
        n(
            "material.Clamp",
            "Clamp",
            MATHS,
            &[("X", Any, ZERO), ("Min", Any, ZERO), ("Max", Any, ONE)],
            OUT,
            &[],
            "X held between Min and Max",
            ANY_DOMAIN,
        ),
        n(
            "material.Saturate",
            "Saturate",
            MATHS,
            X,
            OUT,
            &[],
            "X held between 0 and 1",
            ANY_DOMAIN,
        ),
        n(
            "material.OneMinus",
            "One Minus",
            MATHS,
            X,
            OUT,
            &[],
            "1 - X",
            ANY_DOMAIN,
        ),
        n("material.Abs", "Abs", MATHS, X, OUT, &[], "|X|", ANY_DOMAIN),
        n(
            "material.Floor",
            "Floor",
            MATHS,
            X,
            OUT,
            &[],
            "X rounded down",
            ANY_DOMAIN,
        ),
        n(
            "material.Frac",
            "Frac",
            MATHS,
            X,
            OUT,
            &[],
            "X minus X rounded down",
            ANY_DOMAIN,
        ),
        n(
            "material.Sqrt",
            "Sqrt",
            MATHS,
            X,
            OUT,
            &[],
            "√X (X below zero is taken as zero)",
            ANY_DOMAIN,
        ),
        n(
            "material.Sin",
            "Sin",
            MATHS,
            X,
            OUT,
            &[],
            "sin X, in radians",
            ANY_DOMAIN,
        ),
        n(
            "material.Cos",
            "Cos",
            MATHS,
            X,
            OUT,
            &[],
            "cos X, in radians",
            ANY_DOMAIN,
        ),
        n(
            "material.Step",
            "Step",
            MATHS,
            &[("Edge", Any, s(0.5)), ("X", Any, ZERO)],
            OUT,
            &[],
            "1 where X ≥ Edge, else 0",
            ANY_DOMAIN,
        ),
        n(
            "material.SmoothStep",
            "Smooth Step",
            MATHS,
            &[("Min", Any, ZERO), ("Max", Any, ONE), ("X", Any, ZERO)],
            OUT,
            &[],
            "0 below Min, 1 above Max, and a smooth curve between",
            ANY_DOMAIN,
        ),
        n(
            "material.If",
            "If",
            MATHS,
            &[
                ("A", Scalar, ZERO),
                ("B", Scalar, ZERO),
                ("AGreater", Any, ONE),
                ("Otherwise", Any, ZERO),
            ],
            OUT,
            &[],
            "AGreater where A > B, else Otherwise",
            ANY_DOMAIN,
        ),
        // ----- vectors ---------------------------------------------------------------------
        n(
            "material.Dot",
            "Dot",
            VECTORS,
            &[("A", Any, ZERO), ("B", Any, ZERO)],
            OUT_SCALAR,
            &[],
            "A · B",
            ANY_DOMAIN,
        ),
        n(
            "material.Cross",
            "Cross",
            VECTORS,
            &[
                ("A", Vec3, [1.0, 0.0, 0.0, 0.0]),
                ("B", Vec3, [0.0, 1.0, 0.0, 0.0]),
            ],
            &[("Out", Vec3)],
            &[],
            "A × B",
            ANY_DOMAIN,
        ),
        n(
            "material.Normalize",
            "Normalize",
            VECTORS,
            X,
            OUT,
            &[],
            "X at unit length",
            ANY_DOMAIN,
        ),
        n(
            "material.Length",
            "Length",
            VECTORS,
            X,
            OUT_SCALAR,
            &[],
            "|X|",
            ANY_DOMAIN,
        ),
        n(
            "material.Distance",
            "Distance",
            VECTORS,
            &[("A", Any, ZERO), ("B", Any, ZERO)],
            OUT_SCALAR,
            &[],
            "|A - B|",
            ANY_DOMAIN,
        ),
        n(
            "material.Combine",
            "Combine",
            VECTORS,
            &[
                ("R", Scalar, ZERO),
                ("G", Scalar, ZERO),
                ("B", Scalar, ZERO),
                ("A", Scalar, ZERO),
            ],
            &[("RGBA", Vec4), ("RGB", Vec3), ("RG", Vec2)],
            &[],
            "Four numbers made into a vector",
            ANY_DOMAIN,
        ),
        n(
            "material.Split",
            "Split",
            VECTORS,
            &[("In", Vec4, ZERO)],
            &[("R", Scalar), ("G", Scalar), ("B", Scalar), ("A", Scalar)],
            &[],
            "A vector's components",
            ANY_DOMAIN,
        ),
        // ----- effects ---------------------------------------------------------------------
        n(
            "material.Noise",
            "Noise",
            EFFECTS,
            &[("Position", Vec3, ZERO), ("Scale", Scalar, ONE)],
            OUT_SCALAR,
            &[setting("octaves", Number)],
            "Smooth value noise in 0 to 1 at Position × Scale (world position unwired), the \
             same on every GPU and on the CPU",
            ANY_DOMAIN,
        ),
        n(
            "material.Panner",
            "Panner",
            EFFECTS,
            &[
                ("UV", Vec2, ZERO),
                ("Time", Scalar, ZERO),
                ("Speed", Vec2, [0.1, 0.0, 0.0, 0.0]),
            ],
            &[("UV", Vec2)],
            &[],
            "UV moved by Speed per second (the mesh's UV and the game's time unwired)",
            ANY_DOMAIN,
        ),
        n(
            "material.Fresnel",
            "Fresnel",
            EFFECTS,
            &[
                ("Exponent", Scalar, s(5.0)),
                ("BaseReflect", Scalar, s(0.04)),
                ("Normal", Vec3, [0.0, 0.0, 1.0, 0.0]),
            ],
            OUT_SCALAR,
            &[],
            "How much more a surface reflects towards its edges: 1 at grazing, BaseReflect \
             head on (the vertex normal unwired)",
            GEOMETRY,
        ),
        // ----- functions -------------------------------------------------------------------
        n(
            "material.Function",
            "Material Function",
            FUNCTIONS,
            &[],
            &[],
            &[
                setting("graph", Graph),
                setting("inputs", Names),
                setting("outputs", Names),
            ],
            "Another material graph used as a node: its Function Inputs are this node's \
             inputs and its Function Outputs its outputs",
            ANY_DOMAIN,
        ),
        n(
            "material.LayerBlend",
            "Layer Blend",
            FUNCTIONS,
            &[
                ("Mask1", Scalar, ZERO),
                ("Mask2", Scalar, ZERO),
                ("Mask3", Scalar, ZERO),
            ],
            LAYER_OUT,
            &[setting("layers", Graphs)],
            "Up to four material layers (functions with BaseColor, Normal, Roughness, \
             Metallic, Occlusion and Emissive outputs), the first under the rest, each later \
             one blended over by its mask: rust, dirt and moss on a modular prop",
            GEOMETRY,
        ),
        n(
            "material.Custom",
            "Custom WGSL",
            FUNCTIONS,
            &[],
            &[("Out", Any)],
            &[
                setting("code", Code),
                setting("inputs", Names),
                setting("output", Choice(CUSTOM_TYPES)),
            ],
            "A WGSL function body over its own inputs (`name:type`), validated by naga. It \
             sees its inputs and nothing else: no bindings, no engine state",
            ANY_DOMAIN,
        ),
        n(
            "material.Preview",
            "Preview Value",
            FUNCTIONS,
            &[("In", Any, ZERO)],
            &[("Out", Any)],
            &[],
            "Passes its input through; the editor's preview shows this value when the node is \
             selected",
            ANY_DOMAIN,
        ),
    ];
    NODES
}

/// A material node by key.
pub fn material_node(key: &str) -> Option<&'static MaterialNode> {
    material_nodes().iter().find(|n| n.key == key)
}

/// The names a list setting holds (a function's pins, a custom node's inputs), in order.
pub fn setting_names(settings: &BTreeMap<String, PropertyLiteral>, name: &str) -> Vec<String> {
    match settings.get(name) {
        Some(PropertyLiteral::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                PropertyLiteral::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect(),
        Some(PropertyLiteral::Text(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

/// A custom node's input: its name and width, from a `name:type` entry.
pub fn custom_input(entry: &str) -> Option<(String, usize)> {
    let (name, ty) = entry.split_once(':')?;
    let width = match ty.trim() {
        "f32" => 1,
        "vec2" | "vec2<f32>" | "vec2f" => 2,
        "vec3" | "vec3<f32>" | "vec3f" => 3,
        "vec4" | "vec4<f32>" | "vec4f" => 4,
        _ => return None,
    };
    let name = name.trim();
    crate::types::is_identifier(name).then(|| (name.to_owned(), width))
}

/// A node's inputs: name, width and unwired value.
pub type MaterialInputs = Vec<(String, MaterialPin, [f32; 4])>;
/// A node's outputs: name and width.
pub type MaterialOutputs = Vec<(String, MaterialPin)>;

/// The pins a material node has where it sits: the table's, or for a function, layer blend
/// or custom node, what its settings say.
pub fn material_pins(
    entry: &MaterialNode,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> (MaterialInputs, MaterialOutputs) {
    let mut inputs: Vec<(String, MaterialPin, [f32; 4])> = entry
        .inputs
        .iter()
        .map(|(name, pin, default)| ((*name).to_owned(), *pin, *default))
        .collect();
    let mut outputs: Vec<(String, MaterialPin)> = entry
        .outputs
        .iter()
        .map(|(name, pin)| ((*name).to_owned(), *pin))
        .collect();
    match entry.key {
        "material.Function" => {
            inputs = setting_names(settings, "inputs")
                .into_iter()
                .map(|name| (name, MaterialPin::Any, ZERO))
                .collect();
            outputs = setting_names(settings, "outputs")
                .into_iter()
                .map(|name| (name, MaterialPin::Any))
                .collect();
        }
        "material.LayerBlend" => {
            let layers = setting_names(settings, "layers").len().clamp(1, 4);
            inputs.truncate(layers - 1);
        }
        "material.Custom" => {
            inputs = setting_names(settings, "inputs")
                .iter()
                .filter_map(|entry| custom_input(entry))
                .map(|(name, width)| {
                    let pin = match width {
                        1 => MaterialPin::Scalar,
                        2 => MaterialPin::Vec2,
                        3 => MaterialPin::Vec3,
                        _ => MaterialPin::Vec4,
                    };
                    (name, pin, ZERO)
                })
                .collect();
        }
        _ => {}
    }
    (inputs, outputs)
}

/// The definition of a material node.
pub(super) fn node(
    rest: &str,
    settings: &BTreeMap<String, PropertyLiteral>,
) -> Result<NodeDef, ResolveError> {
    let key = format!("material.{rest}");
    let entry = material_node(&key).ok_or(ResolveError::Unknown)?;
    for name in settings.keys() {
        let Some(setting) = entry.settings.iter().find(|s| s.name == name) else {
            return Err(invalid(format!(
                "`{}` has no setting `{name}`",
                entry.title
            )));
        };
        if let (MaterialSettingKind::Choice(choices), Some(PropertyLiteral::Text(value))) =
            (setting.what, settings.get(name))
            && !choices.contains(&value.as_str())
        {
            return Err(invalid(format!(
                "`{name}` is one of {}, not `{value}`",
                choices.join(", ")
            )));
        }
    }
    if entry.key == "material.Custom" {
        for input in setting_names(settings, "inputs") {
            if custom_input(&input).is_none() {
                return Err(invalid(format!(
                    "a custom node's input is `name:type` with a type of f32, vec2, vec3 or \
                     vec4, not `{input}`"
                )));
            }
        }
    }
    let (inputs, outputs) = material_pins(entry, settings);
    let mut pins: Vec<PinDef> = inputs
        .iter()
        .map(|(name, pin, default)| {
            PinDef::new(name, PinDir::In, PinKind::Value(pin.type_desc()))
                .with_default(pin.default_value(*default))
        })
        .collect();
    pins.extend(
        outputs
            .iter()
            .map(|(name, pin)| PinDef::new(name, PinDir::Out, PinKind::Value(pin.type_desc()))),
    );
    Ok(NodeDef {
        key,
        title: entry.title.to_owned(),
        category: entry.category.to_owned(),
        tooltip: Some(entry.tooltip.to_owned()),
        kind: NodeKind::Pure,
        pins,
        op: NodeOp::Material,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_node_resolves_and_settings_are_checked() {
        let mut keys = std::collections::BTreeSet::new();
        for entry in material_nodes() {
            assert!(keys.insert(entry.key), "{} twice", entry.key);
            let rest = entry
                .key
                .strip_prefix("material.")
                .expect("keys are `material.*`");
            let def = node(rest, &BTreeMap::new()).expect(entry.key);
            let (inputs, outputs) = material_pins(entry, &BTreeMap::new());
            assert_eq!(
                def.pins.len(),
                inputs.len() + outputs.len(),
                "{}",
                entry.key
            );
            assert!(entry.domains != 0, "{} sits nowhere", entry.key);
        }
        // Every domain has its output node in the table.
        for domain in MaterialDomain::ALL {
            assert!(material_node(domain.output_key()).is_some(), "{domain:?}");
            assert_eq!(MaterialDomain::of_output(domain.output_key()), Some(domain));
        }
        let mut settings = BTreeMap::new();
        settings.insert("blend".to_owned(), PropertyLiteral::Text("Masked".into()));
        assert!(node("Surface", &settings).is_ok());
        settings.insert("blend".to_owned(), PropertyLiteral::Text("Additive".into()));
        assert!(node("Surface", &settings).is_err());
        assert!(node("Teapot", &BTreeMap::new()).is_err());
    }

    #[test]
    fn function_and_custom_pins_come_from_their_settings() {
        let mut settings = BTreeMap::new();
        settings.insert(
            "inputs".to_owned(),
            PropertyLiteral::List(vec![
                PropertyLiteral::Text("Tint".into()),
                PropertyLiteral::Text("Amount".into()),
            ]),
        );
        settings.insert("outputs".to_owned(), PropertyLiteral::Text("Out".into()));
        let def = node("Function", &settings).unwrap();
        assert_eq!(def.pins.len(), 3);
        let mut custom = BTreeMap::new();
        custom.insert(
            "inputs".to_owned(),
            PropertyLiteral::Text("uv:vec2, t:f32".into()),
        );
        let def = node("Custom", &custom).unwrap();
        assert_eq!(def.pins.len(), 3);
        custom.insert("inputs".to_owned(), PropertyLiteral::Text("uv:mat4".into()));
        assert!(node("Custom", &custom).is_err());
    }
}
