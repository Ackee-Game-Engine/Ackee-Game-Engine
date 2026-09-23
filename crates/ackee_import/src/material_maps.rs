//! Texture maps for materials read from FBX and MTL: finding the files, decoding them once
//! each, and packing separate metallic and roughness maps into the one map glTF has.
//!
//! Every image goes into the model as it was decoded and is written as PNG by the exporter,
//! so a model's maps travel inside its `.glb` whatever format the source used.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ackee_asset::{ImageData, TextureRef};

/// The images a model's materials use, decoded once each.
pub(crate) struct Images {
    /// Where the source is: relative texture paths start here.
    dir: PathBuf,
    pub(crate) images: Vec<ImageData>,
    /// By resolved path or embedded name; `None` for one that could not be read, so it is
    /// warned about once.
    by_key: HashMap<String, Option<usize>>,
    /// Packed metallic-roughness maps, by the images they were packed from.
    packed: HashMap<(Option<usize>, Option<usize>, bool), usize>,
    pub(crate) warnings: Vec<String>,
}

impl Images {
    pub(crate) fn new(source: &Path) -> Self {
        Self {
            dir: source.parent().unwrap_or(Path::new(".")).to_owned(),
            images: Vec::new(),
            by_key: HashMap::new(),
            packed: HashMap::new(),
            warnings: Vec::new(),
        }
    }

    /// An image held in the source itself (an FBX embeds its textures' bytes).
    pub(crate) fn embedded(&mut self, name: &str, bytes: &[u8]) -> Option<TextureRef> {
        let key = format!("embedded:{name}");
        if let Some(&known) = self.by_key.get(&key) {
            return known.map(TextureRef::new);
        }
        let index = match ackee_asset::decode_image(Path::new(name), bytes) {
            Ok(image) => Some(self.push(image)),
            Err(error) => {
                self.warnings.push(format!(
                    "the embedded texture `{name}` could not be decoded ({error}); the \
                     material goes without it"
                ));
                None
            }
        };
        self.by_key.insert(key, index);
        index.map(TextureRef::new)
    }

    /// An image in a file, found by the first of `candidates` that exists: absolute, or
    /// relative to the source's folder. The last resort is the bare file name beside the
    /// source, which is where a texture ends up when a model is handed over as a folder.
    pub(crate) fn file(&mut self, candidates: &[&str]) -> Option<TextureRef> {
        let named = candidates.iter().find(|c| !c.trim().is_empty())?.trim();
        let mut paths: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            let candidate = candidate.trim();
            if candidate.is_empty() {
                continue;
            }
            let path = Path::new(candidate);
            paths.push(if path.is_absolute() {
                path.to_owned()
            } else {
                self.dir.join(path)
            });
            if let Some(name) = Path::new(&candidate.replace('\\', "/")).file_name() {
                paths.push(self.dir.join(name));
            }
        }
        let found = paths.into_iter().find(|path| path.is_file());
        let key = match &found {
            Some(path) => path
                .canonicalize()
                .unwrap_or_else(|_| path.clone())
                .to_string_lossy()
                .into_owned(),
            None => format!("missing:{named}"),
        };
        if let Some(&known) = self.by_key.get(&key) {
            return known.map(TextureRef::new);
        }
        let index = match &found {
            None => {
                self.warnings.push(format!(
                    "the texture `{named}` is not where the source says, nor beside it; the \
                     material goes without it"
                ));
                None
            }
            Some(path) => match std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    ackee_asset::decode_image(path, &bytes).map_err(|e| e.to_string())
                }) {
                Ok(image) => Some(self.push(image)),
                Err(error) => {
                    self.warnings.push(format!(
                        "the texture `{}` could not be read ({error}); the material goes \
                         without it",
                        path.display()
                    ));
                    None
                }
            },
        };
        self.by_key.insert(key, index);
        index.map(TextureRef::new)
    }

    fn push(&mut self, image: ImageData) -> usize {
        self.images.push(image);
        self.images.len() - 1
    }

    /// One map with roughness in G and metallic in B, glTF's layout, from a separate
    /// metallic map and roughness map (either may be missing). Each source is read from its
    /// red channel, which is where a greyscale map keeps its value. `glossiness` inverts the
    /// roughness map, for a specular-glossiness material.
    ///
    /// Maps of different sizes are packed at the larger size, the smaller sampled nearest.
    pub(crate) fn metal_rough(
        &mut self,
        metal: Option<TextureRef>,
        rough: Option<TextureRef>,
        glossiness: bool,
    ) -> Option<TextureRef> {
        let key = (metal.map(|t| t.image), rough.map(|t| t.image), glossiness);
        if key.0.is_none() && key.1.is_none() {
            return None;
        }
        if let Some(&index) = self.packed.get(&key) {
            return Some(TextureRef::new(index));
        }
        let sources: Vec<&ImageData> = [key.0, key.1]
            .iter()
            .flatten()
            .map(|&i| &self.images[i])
            .collect();
        let width = sources.iter().map(|i| i.width).max().unwrap_or(1).max(1);
        let height = sources.iter().map(|i| i.height).max().unwrap_or(1).max(1);
        let sample = |image: Option<&ImageData>, x: u32, y: u32| -> Option<u8> {
            let image = image?;
            if image.width == 0 || image.height == 0 {
                return None;
            }
            let sx = (u64::from(x) * u64::from(image.width) / u64::from(width)) as u32;
            let sy = (u64::from(y) * u64::from(image.height) / u64::from(height)) as u32;
            Some(image.pixel(sx, sy)[0])
        };
        let metal_image = key.0.map(|i| &self.images[i]);
        let rough_image = key.1.map(|i| &self.images[i]);
        let mut rgba8 = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let rough = sample(rough_image, x, y)
                    .map(|r| if glossiness { 255 - r } else { r })
                    .unwrap_or(255);
                let metal = sample(metal_image, x, y).unwrap_or(255);
                rgba8.extend_from_slice(&[255, rough, metal, 255]);
            }
        }
        let index = self.push(ImageData {
            width,
            height,
            rgba8,
        });
        self.packed.insert(key, index);
        Some(TextureRef::new(index))
    }
}

/// Hands the images to the model, keeping only those a material samples: a separate metallic
/// or roughness map is read once to be packed and then has no further use, and writing it
/// into the `.glb` as well would carry it for nothing.
pub(crate) fn finish(images: Images, model: &mut ackee_asset::ModelData) {
    fn maps(material: &mut ackee_asset::MaterialData) -> [&mut Option<TextureRef>; 8] {
        [
            &mut material.base_color_texture,
            &mut material.metallic_roughness_texture,
            &mut material.normal_texture,
            &mut material.occlusion_texture,
            &mut material.emissive_texture,
            &mut material.clearcoat_texture,
            &mut material.sheen_texture,
            &mut material.layer_texture,
        ]
    }
    let mut used = vec![false; images.images.len()];
    for material in &mut model.materials {
        for map in maps(material).into_iter().flatten() {
            if let Some(flag) = used.get_mut(map.image) {
                *flag = true;
            }
        }
    }
    let mut remap = vec![usize::MAX; used.len()];
    for (index, image) in images.images.into_iter().enumerate() {
        if used[index] {
            remap[index] = model.images.len();
            model.images.push(image.into());
        }
    }
    for material in &mut model.materials {
        for map in maps(material) {
            *map = (*map).and_then(|texture| {
                let image = remap.get(texture.image).copied()?;
                (image != usize::MAX).then_some(TextureRef { image, ..texture })
            });
        }
    }
}

/// An sRGB-encoded channel as linear light, which is what glTF's vertex colours are.
pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The roughness a Blinn-Phong specular exponent looks most like: the Beckmann slope that
/// gives the same highlight, `sqrt(2 / (n + 2))`, kept off the mirror end, where a rough
/// dielectric with a sharp highlight would sparkle.
pub(crate) fn roughness_from_exponent(exponent: f32) -> f32 {
    if !(exponent.is_finite() && exponent > 0.0) {
        return 1.0;
    }
    (2.0 / (exponent + 2.0)).sqrt().clamp(0.05, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponents_become_roughness() {
        assert_eq!(roughness_from_exponent(0.0), 1.0);
        assert!((roughness_from_exponent(2.0) - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
        assert!(roughness_from_exponent(10_000.0) >= 0.05);
    }

    #[test]
    fn metallic_and_roughness_pack_into_green_and_blue() {
        let mut images = Images::new(Path::new("model.fbx"));
        images.images.push(ImageData {
            width: 1,
            height: 1,
            rgba8: vec![200, 200, 200, 255],
        });
        images.images.push(ImageData {
            width: 2,
            height: 1,
            rgba8: vec![10, 10, 10, 255, 20, 20, 20, 255],
        });
        let packed = images
            .metal_rough(Some(TextureRef::new(0)), Some(TextureRef::new(1)), false)
            .unwrap();
        let image = &images.images[packed.image];
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.pixel(0, 0), [255, 10, 200, 255]);
        assert_eq!(image.pixel(1, 0), [255, 20, 200, 255]);
        // The same pair packs once.
        let again = images
            .metal_rough(Some(TextureRef::new(0)), Some(TextureRef::new(1)), false)
            .unwrap();
        assert_eq!(again, packed);
    }
}
