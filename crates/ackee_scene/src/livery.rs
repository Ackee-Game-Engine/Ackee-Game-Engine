//! Paint and decals on a mesh (ABI 1.67, ADR 0168): a `livery` entity section and a
//! `*.livery.ron`.

use std::path::Path;

use ackee_reflect::Reflect;
use serde::{Deserialize, Serialize};

use crate::assembly::AssemblyFile;
use crate::format::SceneError;

pub const LIVERY_SUFFIX: &str = ".livery.ron";

/// The most layers of one, and the sides its picture may have, in texels.
pub const MAX_LAYERS: usize = 256;
pub const SIZES: [u32; 5] = [256, 512, 1024, 2048, 4096];

/// What everything is painted with, before the layers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct PaintDesc {
    /// Linear, as a material's `base_color`.
    pub color: [f32; 3],
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub metallic: f32,
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub roughness: f32,
    /// A layer of lacquer over it, 0 to 1.
    #[reflect(range(0.0, 1.0), step = 0.01)]
    pub clearcoat: f32,
}

impl Default for PaintDesc {
    fn default() -> Self {
        Self {
            color: [0.6, 0.6, 0.6],
            metallic: 0.0,
            roughness: 0.4,
            clearcoat: 0.0,
        }
    }
}

/// How a layer is put on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum LayerWay {
    /// From a box in the mesh's space: onto what is in it and faces its +Z.
    #[default]
    Projected,
    /// The same, and on the far side too, where it is turned to be read from there.
    Through,
    /// Straight onto the picture, by the mesh's texture coordinates.
    Flat,
}

/// What a layer without a picture is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, Reflect)]
pub enum LayerShape {
    #[default]
    Box,
    Disc,
}

/// One decal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct LayerDesc {
    /// A picture, relative to the asset directory; `shape` without one.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub image: String,
    pub shape: LayerShape,
    pub way: LayerWay,
    /// Linear, over the picture's own, and how much it covers.
    pub color: [f32; 4],
    /// The middle of it: metres in the mesh's space, or texture coordinates for a flat one.
    pub at: [f32; 3],
    /// Euler degrees; a flat one turns by the last.
    pub rotation: [f32; 3],
    /// Its width, its height and how deep the box goes.
    pub size: [f32; 3],
}

impl Default for LayerDesc {
    fn default() -> Self {
        Self {
            image: String::new(),
            shape: LayerShape::Box,
            way: LayerWay::Projected,
            color: [1.0; 4],
            at: [0.0; 3],
            rotation: [0.0; 3],
            size: [0.5, 0.5, 1.0],
        }
    }
}

/// A `livery` entity section, and a `*.livery.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default, deny_unknown_fields)]
pub struct LiveryDesc {
    /// In a scene: the `*.livery.ron` that says the rest.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// The sides of the picture it is painted in, in texels: 256, 512, 1024, 2048 or 4096.
    pub size: u32,
    pub paint: PaintDesc,
    /// One over the other.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LayerDesc>,
    /// Which of the mesh's materials are painted, from 0; all of them where it is empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<u32>,
}

impl Default for LiveryDesc {
    fn default() -> Self {
        Self {
            file: String::new(),
            size: 1024,
            paint: PaintDesc::default(),
            layers: Vec::new(),
            slots: Vec::new(),
        }
    }
}

impl LiveryDesc {
    /// The game's files it names.
    pub fn references(&self) -> Vec<&str> {
        (self
            .layers
            .iter()
            .map(|layer| &layer.image)
            .chain([&self.file]))
        .filter(|file| !file.is_empty())
        .map(String::as_str)
        .collect()
    }
}

impl PaintDesc {
    pub fn is_sound(&self) -> bool {
        let rest = [self.metallic, self.roughness, self.clearcoat];
        (self.color.iter().chain(&rest)).all(|v| v.is_finite() && *v >= 0.0)
    }
}

impl LayerDesc {
    pub fn is_sound(&self) -> bool {
        let all = (self.color.iter().chain(&self.at))
            .chain(&self.rotation)
            .chain(&self.size);
        all.into_iter().all(|v| v.is_finite()) && self.size.iter().all(|v| *v > 0.0)
    }
}

impl AssemblyFile for LiveryDesc {
    fn problem(&self) -> Option<String> {
        if !SIZES.contains(&self.size) {
            return Some("its `size` must be 256, 512, 1024, 2048 or 4096".into());
        }
        if self.layers.len() > MAX_LAYERS {
            return Some(format!("it has more than {MAX_LAYERS} layers"));
        }
        if !self.paint.is_sound() {
            return Some("its `paint` must be numbers from 0 up".into());
        }
        (self.layers.iter().position(|l| !l.is_sound()))
            .map(|i| format!("layer {i} must be numbers, with a size over 0"))
    }
}

impl LiveryDesc {
    pub fn load(path: &Path) -> Result<Self, SceneError> {
        Self::load_file(path)
    }
}
