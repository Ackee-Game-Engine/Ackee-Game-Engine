//! What `ackee import` says about a model: everything that decides whether a character can
//! ship, in one pass over the file.
//!
//! The report is a value rather than a stream of printed lines because two things read it.
//! `ackee import` prints it (as text, or as JSON for a script); the editor will show the same
//! numbers beside a model in the content browser, and neither should have to agree with the
//! other by hand about what a warning is.
//!
//! Warnings are the point of it. A skeleton of two hundred joints imports and then cannot be
//! skinned on the Downlevel tier; a 8192-pixel texture imports and then costs a quarter of a
//! gigabyte; a free model with no line in `LICENSES.md` imports and then ships uncredited,
//! which the roadmap's free-content rule does not allow. None of those is an error and all of
//! them are worth saying out loud before the model is in a scene.

use std::path::{Path, PathBuf};

use ackee_asset::animation::{JOINT_BUDGET, MAX_JOINTS, MAX_JOINTS_DOWNLEVEL};
use ackee_asset::face::ARKIT_SHAPES;
use ackee_asset::{ModelData, face};
use serde::Serialize;

/// The file that credits the assets of a directory tree.
pub const LICENCE_FILE: &str = "LICENSES.md";

/// Above this many pixels on a side, a texture is worth a second thought.
pub const LARGE_TEXTURE: u32 = 4096;

/// The most pixels on a side a Downlevel (WebGL2-class) GPU is promised a texture can have.
pub const DOWNLEVEL_MAX_TEXTURE: u32 = 2048;

/// Where a warning about limit `id` sends its reader: its row of the book's Limits page, which
/// is generated from the same table ([`crate::limits`]).
fn see(id: &str) -> String {
    format!("see Limits: {}", crate::limits::link(id))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportReport {
    /// The model, as it was named on the command line.
    pub file: String,
    /// The character file this model was reached through, where it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub character: Option<String>,
    pub joints: usize,
    pub primitives: Vec<PrimitiveReport>,
    /// The model's materials, in order, unnamed ones as `material <n>`.
    pub materials: Vec<String>,
    /// `KHR_materials_variants` names: the outfits.
    pub variants: Vec<String>,
    pub morphs: MorphReport,
    pub animations: Vec<AnimationReport>,
    pub textures: Vec<TextureReport>,
    /// What the model comes to as a cooked model, as it is and after
    /// [`ackee_asset::cooked::quantize_character_meshes`].
    pub cooked_bytes: u64,
    pub quantized_bytes: u64,
    pub licence: LicenceReport,
    /// Everything worth saying that is not an error, in the order it was found.
    pub warnings: Vec<String>,
    /// The rows of the Limits page ([`crate::limits`]) the model runs into, by id, so that the
    /// editor can name each one and link to it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PrimitiveReport {
    /// The glTF mesh's name, where it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub vertices: usize,
    pub triangles: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    /// The most joints any one of its vertices is bound to (0 for a static primitive).
    pub max_influences: usize,
    pub morph_targets: usize,
    /// The draws the Downlevel tier splits it into, where its joints do not fit one uniform
    /// palette (0 where they do, which is every primitive before Phase 25).
    #[serde(skip_serializing_if = "is_zero")]
    pub skin_sections: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MorphReport {
    /// The model's morph targets: the union over its meshes.
    pub targets: usize,
    /// How many of the fifty-two ARKit shapes it has.
    pub arkit: usize,
    /// Which of them it has not, where it has any at all (a model with none is not a face and
    /// is not missing anything).
    pub missing_arkit: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnimationReport {
    pub name: String,
    pub duration: f32,
    /// Whether the clip keys morph weights: a face performance rather than a body one.
    pub morph_channels: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TextureReport {
    pub width: u32,
    pub height: u32,
}

/// Who may ship the model, and whether this repository says so.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LicenceReport {
    /// The file's own `asset.copyright`, which is where a CC-BY author is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copyright: Option<String>,
    /// The `LICENSES.md` that was found above the model, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub licence_file: Option<String>,
    /// Whether that file mentions this model by name.
    pub credited: bool,
}

impl ImportReport {
    /// Imports `path` and reports on it. The error is the importer's own, unchanged: a
    /// skeleton over the joint limit says how many joints it has, and that is the message
    /// somebody has to act on.
    ///
    /// `root` bounds the search for a `LICENSES.md`, so a model inside a project is looked up
    /// against that project and not against whatever happens to be above it on the disk.
    pub fn of(path: &Path, root: Option<&Path>) -> Result<Self, String> {
        let model = ackee_asset::load_gltf(path).map_err(|e| e.to_string())?;
        Ok(Self::of_model(path, root, &model))
    }

    /// The report for a model already in memory.
    pub fn of_model(path: &Path, root: Option<&Path>, model: &ModelData) -> Self {
        let mut warnings = Vec::new();
        let mut limits: Vec<String> = Vec::new();
        let joints = model.skeleton.as_ref().map_or(0, |s| s.joints.len());
        if joints > JOINT_BUDGET {
            warnings.push(format!(
                "{joints} joints: over the budget of {JOINT_BUDGET}. Its palette is {} KiB a \
                 frame for each one drawn, twice that with last frame's for motion vectors, \
                 which a crowd multiplies ({})",
                joints * 64 / 1024,
                see("joint-budget"),
            ));
            limits.push("joint-budget".to_owned());
        }
        let material_name = |index: Option<usize>| {
            let index = index?;
            Some(
                match model.materials.get(index).and_then(|m| m.name.clone()) {
                    Some(name) => name,
                    None => format!("material {index}"),
                },
            )
        };
        let primitives: Vec<PrimitiveReport> = model
            .primitives
            .iter()
            .map(|primitive| {
                let mesh = &primitive.mesh;
                let triangles = match mesh.indices.is_empty() {
                    true => mesh.vertex_count() / 3,
                    false => mesh.indices.len() / 3,
                };
                let skin_sections = match mesh.skin_sections.len() {
                    0 => ackee_asset::skin_sections::split(mesh, MAX_JOINTS_DOWNLEVEL).len(),
                    sections => sections,
                };
                PrimitiveReport {
                    name: primitive.name.clone(),
                    vertices: mesh.vertex_count(),
                    triangles,
                    material: material_name(primitive.material),
                    max_influences: mesh.max_influences(),
                    morph_targets: mesh.morph_targets.len(),
                    skin_sections,
                }
            })
            .collect();
        for (index, (primitive, report)) in model.primitives.iter().zip(&primitives).enumerate() {
            let name = primitive
                .name
                .clone()
                .unwrap_or_else(|| format!("primitive {index}"));
            if report.skin_sections > 0 {
                warnings.push(format!(
                    "`{name}` is weighted to joints past the {MAX_JOINTS_DOWNLEVEL} a Downlevel \
                     palette holds, so that tier draws it in {} skin sections, a draw each ({})",
                    report.skin_sections,
                    see("joints-per-draw"),
                ));
                if !limits.iter().any(|id| id == "joints-per-draw") {
                    limits.push("joints-per-draw".to_owned());
                }
            }
            let mesh = &primitive.mesh;
            let over_eight = (0..mesh.vertex_count())
                .filter(|&vertex| {
                    mesh.weights2
                        .get(vertex)
                        .is_some_and(|w| w.iter().any(|&w| w > 0.0))
                })
                .count();
            if over_eight > 0 {
                warnings.push(format!(
                    "{over_eight} vertices of `{name}` are bound to more than eight joints: the \
                     Full tier skins all twelve, and the Downlevel tier their eight strongest, \
                     renormalised ({})",
                    see("influences"),
                ));
                if !limits.iter().any(|id| id == "influences") {
                    limits.push("influences".to_owned());
                }
            }
        }
        let materials: Vec<String> = (0..model.materials.len())
            .filter_map(|index| material_name(Some(index)))
            .collect();

        let arkit: Vec<usize> = model
            .morph_names
            .iter()
            .filter_map(|name| face::arkit_index(name))
            .collect();
        let missing_arkit: Vec<String> = match arkit.is_empty() {
            true => Vec::new(),
            false => ARKIT_SHAPES
                .iter()
                .enumerate()
                .filter(|(index, _)| !arkit.contains(index))
                .map(|(_, name)| (*name).to_owned())
                .collect(),
        };
        if !missing_arkit.is_empty() {
            warnings.push(format!(
                "{} of the 52 ARKit shapes are missing, so a face performance will not drive \
                 all of this face; a face map can name what it calls them instead",
                missing_arkit.len(),
            ));
        }
        let morphs = MorphReport {
            targets: model.morph_names.len(),
            arkit: arkit.len(),
            missing_arkit,
        };

        let animations: Vec<AnimationReport> = model
            .animations
            .iter()
            .map(|clip| AnimationReport {
                name: clip.name.clone(),
                duration: clip.duration,
                morph_channels: clip.morph_channels.len(),
            })
            .collect();
        let textures: Vec<TextureReport> = model
            .images
            .iter()
            .map(|image| TextureReport {
                width: image.width(),
                height: image.height(),
            })
            .collect();
        for texture in &textures {
            if texture.width > LARGE_TEXTURE || texture.height > LARGE_TEXTURE {
                warnings.push(format!(
                    "a {} x {} texture: over {LARGE_TEXTURE} on a side costs more memory than \
                     most machines have to spare on one character",
                    texture.width, texture.height,
                ));
            }
        }

        let cooked_bytes = ackee_asset::cooked::encode_model(model).len() as u64;
        let mut quantized = model.clone();
        ackee_asset::cooked::quantize_character_meshes(&mut quantized);
        let quantized_bytes = ackee_asset::cooked::encode_model(&quantized).len() as u64;

        let licence = licence_of(path, root, model);
        if licence.copyright.is_none() {
            warnings.push(
                "no `asset.copyright` in the file: nothing in the model says who made it".into(),
            );
        }
        if !licence.credited {
            warnings.push(format!(
                "no `{LICENCE_FILE}` above the model mentions it by name; every asset the \
                 engine ships has to be listed with its licence",
            ));
        }

        Self {
            file: path.display().to_string().replace('\\', "/"),
            character: None,
            joints,
            primitives,
            materials,
            variants: model.variants.clone(),
            morphs,
            animations,
            textures,
            cooked_bytes,
            quantized_bytes,
            licence,
            warnings,
            limits,
        }
    }

    /// The most joints any one vertex of the model is bound to.
    pub fn max_influences(&self) -> usize {
        self.primitives
            .iter()
            .map(|p| p.max_influences)
            .max()
            .unwrap_or(0)
    }

    /// The report as lines for a terminal.
    pub fn to_text(&self) -> String {
        let mut lines = vec![self.file.clone()];
        if let Some(character) = &self.character {
            lines.push(format!("  from {character}"));
        }
        lines.push(format!(
            "  joints:     {} of {MAX_JOINTS}",
            self.joints_text()
        ));
        lines.push(format!("  primitives: {}", self.primitives.len()));
        for (index, primitive) in self.primitives.iter().enumerate() {
            lines.push(format!(
                "    {index}. {:<16} {} vertices, {} triangles, material {}, {} influences{}",
                primitive.name.as_deref().unwrap_or("-"),
                primitive.vertices,
                primitive.triangles,
                primitive.material.as_deref().unwrap_or("(default)"),
                primitive.max_influences,
                match primitive.morph_targets {
                    0 => String::new(),
                    n => format!(", {n} morph targets"),
                },
            ));
        }
        lines.push(format!(
            "  materials:  {}",
            join_or(&self.materials, "(none)")
        ));
        lines.push(format!(
            "  variants:   {}",
            join_or(&self.variants, "(none)")
        ));
        lines.push(format!("  morphs:     {}", self.morph_text()));
        lines.push(format!("  animations: {}", self.animations.len()));
        for clip in &self.animations {
            lines.push(format!(
                "    {:<16} {:.2} s{}",
                clip.name,
                clip.duration,
                match clip.morph_channels {
                    0 => String::new(),
                    n => format!(", {n} morph weight channels"),
                },
            ));
        }
        lines.push(format!("  textures:   {}", self.texture_text()));
        lines.push(format!(
            "  cooked:     {} bytes, {} quantized",
            self.cooked_bytes, self.quantized_bytes
        ));
        lines.push(format!(
            "  copyright:  {}",
            self.licence.copyright.as_deref().unwrap_or("(none)")
        ));
        lines.push(format!("  credited:   {}", self.credit_text()));
        for warning in &self.warnings {
            lines.push(format!("  warning: {warning}"));
        }
        lines.join("\n")
    }

    fn joints_text(&self) -> String {
        match self.joints {
            0 => "0 (not skinned)".to_owned(),
            joints => joints.to_string(),
        }
    }

    fn morph_text(&self) -> String {
        match (self.morphs.targets, self.morphs.arkit) {
            (0, _) => "(none)".to_owned(),
            (targets, 0) => format!("{targets} targets, none of them ARKit shapes"),
            (targets, arkit) => format!("{targets} targets, {arkit}/52 ARKit shapes"),
        }
    }

    fn texture_text(&self) -> String {
        match self.textures.len() {
            0 => "(none)".to_owned(),
            _ => self
                .textures
                .iter()
                .map(|t| format!("{} x {}", t.width, t.height))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn credit_text(&self) -> String {
        match (&self.licence.licence_file, self.licence.credited) {
            (Some(file), true) => format!("yes, in {file}"),
            (Some(file), false) => format!("no ({file} does not mention it)"),
            (None, _) => format!("no ({LICENCE_FILE} not found above the model)"),
        }
    }
}

fn join_or(names: &[String], empty: &str) -> String {
    match names.is_empty() {
        true => empty.to_owned(),
        false => names.join(", "),
    }
}

/// Who owns the model: what the file says, and whether a `LICENSES.md` above it says the same.
///
/// The search climbs from the model's own directory to `root` (or to the top of the disk
/// without one) and takes the first `LICENSES.md` it meets, which is the one whoever added the
/// model was meant to write a line in.
fn licence_of(path: &Path, root: Option<&Path>, model: &ModelData) -> LicenceReport {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    let mut directory = path.parent().map(Path::to_owned);
    while let Some(dir) = directory {
        let file = dir.join(LICENCE_FILE);
        if let Ok(text) = std::fs::read_to_string(&file) {
            return LicenceReport {
                copyright: model.copyright.clone(),
                credited: name.as_deref().is_some_and(|name| text.contains(name)),
                licence_file: Some(file.display().to_string().replace('\\', "/")),
            };
        }
        if root.is_some_and(|root| same_directory(&dir, root)) {
            break;
        }
        directory = dir.parent().map(Path::to_owned);
    }
    LicenceReport {
        copyright: model.copyright.clone(),
        licence_file: None,
        credited: false,
    }
}

/// Whether two paths name the same directory, as far as the file system will say.
fn same_directory(a: &Path, b: &Path) -> bool {
    let canonical =
        |path: &Path| -> PathBuf { path.canonicalize().unwrap_or_else(|_| path.into()) };
    a == b || canonical(a) == canonical(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::test_human::{TestHumanOptions, test_human};

    #[test]
    fn the_report_counts_what_a_character_is_made_of() {
        let model = test_human(TestHumanOptions::default());
        let report = ImportReport::of_model(Path::new("models/human.glb"), None, &model);
        assert_eq!(report.joints, 150);
        assert_eq!(report.primitives.len(), 6);
        assert_eq!(report.materials.len(), 5);
        assert_eq!(report.max_influences(), 8);
        assert_eq!(report.morphs.arkit, 52);
        assert!(report.morphs.missing_arkit.is_empty());
        assert_eq!(report.variants, ["Casual", "Formal"]);
        assert_eq!(report.animations.len(), 2);
        assert_eq!(
            report
                .animations
                .iter()
                .filter(|clip| clip.morph_channels > 0)
                .count(),
            1,
            "only Talk keys morph weights"
        );
        // 150 joints is under the Downlevel limit, and the figure names its own licence.
        assert!(report.licence.copyright.is_some());
        assert!(
            !report
                .warnings
                .iter()
                .any(|w| w.contains("Downlevel") || w.contains("copyright")),
            "{:?}",
            report.warnings
        );
        // Nothing credits a model that is not on disk, and that is a warning.
        assert!(!report.licence.credited);
        assert!(report.warnings.iter().any(|w| w.contains(LICENCE_FILE)));
        assert!(
            report.quantized_bytes < report.cooked_bytes,
            "quantizing is what makes a character small: {} -> {}",
            report.cooked_bytes,
            report.quantized_bytes
        );
        let text = report.to_text();
        assert!(text.contains("52/52 ARKit shapes"), "{text}");
    }

    /// A skeleton the Downlevel tier draws in sections, one past the joint budget, and
    /// vertices bound to twelve joints are warnings that say what each costs, not errors.
    #[test]
    fn a_big_skeleton_warns_about_what_it_costs() {
        let model = test_human(TestHumanOptions {
            joints: 1500,
            segments: 3,
            helper_harness: true,
            influences: 12,
        });
        let report = ImportReport::of_model(Path::new("big.glb"), None, &model);
        assert_eq!(report.joints, 1500);
        let said = |needle: &str| report.warnings.iter().any(|w| w.contains(needle));
        assert!(said("skin sections"), "{:?}", report.warnings);
        assert!(said("budget of 1024"), "{:?}", report.warnings);
        assert!(said("more than eight joints"), "{:?}", report.warnings);
        assert!(said("see Limits: limits.md#"), "{:?}", report.warnings);
        let harness = report.primitives.last().unwrap();
        assert!(harness.skin_sections > 1);
        assert_eq!(report.max_influences(), 12);

        // Under every limit: none of it.
        let model = test_human(TestHumanOptions {
            joints: 200,
            segments: 3,
            ..Default::default()
        });
        let report = ImportReport::of_model(Path::new("small.glb"), None, &model);
        assert!(report.limits.is_empty(), "{:?}", report.limits);
        assert!(report.primitives.iter().all(|p| p.skin_sections == 0));
    }
}
