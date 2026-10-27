//! Typed pin values (Phase 38b): what the graph editor's checkbox, number, vector, rotation,
//! colour, enum and asset editors write. Each writes exactly the literal a hand-typed value
//! would (the file does not change shape), and a number outside a variable's `range`, or
//! outside what its type holds, is refused rather than clamped where nobody sees it.

use std::path::Path;

use ackee_engine::graph::{AssetType, PropertyLiteral};
use ackee_engine::reflect::TypeDesc;

use crate::assets::{AssetKind, classify};

/// The largest whole number a literal holds exactly: literals are `f64`, so a 64-bit integer
/// pin takes whole numbers up to 2^53 either side of zero.
pub const EXACT_INTEGER: f64 = 9_007_199_254_740_992.0;

/// Which editor a pin of a type gets.
#[derive(Debug, Clone, PartialEq)]
pub enum PinEditor {
    Checkbox,
    /// A number field. `integer` for the integer types, which take whole numbers only; `bounds`
    /// are the type's own (an unsigned type takes nothing below zero).
    Number {
        integer: bool,
        bounds: Option<(f64, f64)>,
    },
    /// `n` number fields (vectors).
    Vector(usize),
    /// Pitch, yaw and roll in degrees, written as the quaternion.
    Rotation,
    /// A colour picker (linear RGBA).
    Colour,
    /// One of these names.
    Enum(Vec<String>),
    /// A path under the asset directory, of the type the pin's node loads (any file when the
    /// node declares none, or for a variable).
    Asset(Option<AssetType>),
    /// Only "none": a graph is an asset, not part of a scene, so a literal can't name an
    /// entity of one; the scene's entities are offered to name pins instead.
    Entity,
    Text,
}

/// The editor for a pin of `ty`, loading `asset` if it is an asset pin (Phase 38b: the pin's
/// type, as its node declares it, not its name).
pub fn editor_for(ty: &TypeDesc, asset: Option<AssetType>) -> PinEditor {
    match ty {
        TypeDesc::Bool => PinEditor::Checkbox,
        TypeDesc::I32 | TypeDesc::I64 | TypeDesc::U32 | TypeDesc::U64 => PinEditor::Number {
            integer: true,
            bounds: integer_bounds(ty),
        },
        TypeDesc::F32 | TypeDesc::F64 => PinEditor::Number {
            integer: false,
            bounds: None,
        },
        TypeDesc::Vec2 => PinEditor::Vector(2),
        TypeDesc::Vec3 => PinEditor::Vector(3),
        TypeDesc::Vec4 => PinEditor::Vector(4),
        TypeDesc::Quat => PinEditor::Rotation,
        TypeDesc::Color => PinEditor::Colour,
        TypeDesc::Enum(desc) => {
            PinEditor::Enum(desc.values.iter().map(|(n, _)| n.clone()).collect())
        }
        TypeDesc::Asset => PinEditor::Asset(asset),
        TypeDesc::Entity => PinEditor::Entity,
        _ => PinEditor::Text,
    }
}

/// The values an integer type holds, as far as a literal holds them exactly.
pub fn integer_bounds(ty: &TypeDesc) -> Option<(f64, f64)> {
    match ty {
        TypeDesc::I32 => Some((f64::from(i32::MIN), f64::from(i32::MAX))),
        TypeDesc::U32 => Some((0.0, f64::from(u32::MAX))),
        TypeDesc::I64 => Some((-EXACT_INTEGER, EXACT_INTEGER)),
        TypeDesc::U64 => Some((0.0, EXACT_INTEGER)),
        _ => None,
    }
}

fn type_name(ty: &TypeDesc) -> &'static str {
    match ty {
        TypeDesc::I32 => "i32",
        TypeDesc::U32 => "u32",
        TypeDesc::I64 => "i64",
        TypeDesc::U64 => "u64",
        _ => "number",
    }
}

/// A number for a pin, refusing one outside `range` and, for an integer, one with a fraction.
pub fn number(
    value: f64,
    integer: bool,
    range: Option<(f64, f64)>,
) -> Result<PropertyLiteral, String> {
    if !value.is_finite() {
        return Err("the value is not a number".into());
    }
    if integer && value.fract() != 0.0 {
        return Err(format!("{value} is not a whole number"));
    }
    if let Some((min, max)) = range
        && !(min..=max).contains(&value)
    {
        return Err(format!("{value} is outside the range {min} to {max}"));
    }
    Ok(PropertyLiteral::Number(value))
}

/// A number for a pin of `ty`: [`number`]'s checks, and the type's own bounds, so an unsigned
/// pin refuses a negative value and a 32-bit one a value it can't hold.
pub fn typed_number(
    value: f64,
    ty: &TypeDesc,
    range: Option<(f64, f64)>,
) -> Result<PropertyLiteral, String> {
    let bounds = integer_bounds(ty);
    let literal = number(value, bounds.is_some(), range)?;
    if let Some((min, max)) = bounds {
        let name = type_name(ty);
        if value < min {
            return Err(if min == 0.0 {
                format!("{value} is negative, which a {name} can't be")
            } else {
                format!("{value} is below the smallest {name} a pin holds ({min})")
            });
        }
        if value > max {
            return Err(format!(
                "{value} is above the largest {name} a pin holds ({max})"
            ));
        }
    }
    Ok(literal)
}

/// Vector components, each checked against `range` when there is one.
pub fn vector(values: &[f64], range: Option<(f64, f64)>) -> Result<PropertyLiteral, String> {
    for value in values {
        number(*value, false, range)?;
    }
    Ok(PropertyLiteral::Vector(values.to_vec()))
}

/// A rotation from pitch, yaw and roll in degrees (roll about Z, then pitch about X, then yaw
/// about Y, as the engine's `mathf::quat_from_euler`), written as the quaternion `[x, y, z,
/// w]` with each component as an `f32` holds it, so it reads back to the same bits.
pub fn rotation(euler_degrees: [f64; 3]) -> PropertyLiteral {
    let [pitch, yaw, roll] = euler_degrees.map(|d| d.to_radians() as f32);
    let q = ackee_engine::core::mathf::quat_from_euler([pitch, yaw, roll]);
    PropertyLiteral::Vector(q.iter().map(|c| f64::from(*c)).collect())
}

/// The pitch, yaw and roll in degrees a quaternion literal shows as.
pub fn euler_degrees(literal: &PropertyLiteral) -> [f64; 3] {
    match literal {
        PropertyLiteral::Vector(v) if v.len() == 4 => {
            let q = [v[0] as f32, v[1] as f32, v[2] as f32, v[3] as f32];
            ackee_engine::core::mathf::quat_to_euler(q).map(|r| f64::from(r).to_degrees())
        }
        _ => [0.0; 3],
    }
}

/// A colour, linear RGBA.
pub fn colour(rgba: [f32; 4]) -> PropertyLiteral {
    PropertyLiteral::Vector(rgba.iter().map(|c| f64::from(*c)).collect())
}

/// An enum value by name, refusing a name the enum hasn't got.
pub fn enum_value(names: &[String], name: &str) -> Result<PropertyLiteral, String> {
    if names.iter().any(|n| n == name) {
        Ok(PropertyLiteral::Text(name.to_owned()))
    } else {
        Err(format!("`{name}` is not one of {}", names.join(", ")))
    }
}

/// Whether the file at `path` is of an asset type: by its name, as the engine's loaders tell
/// them apart, and for the plain `.ron` prefabs and scenes by what the file holds.
pub fn is_asset_of(path: &Path, ty: AssetType) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let ends = |suffixes: &[&str]| suffixes.iter().any(|s| name.ends_with(s));
    match ty {
        AssetType::Sound => classify(path) == AssetKind::Sound,
        AssetType::Texture => classify(path) == AssetKind::Texture,
        AssetType::Prefab => classify(path) == AssetKind::Prefab,
        AssetType::Scene => classify(path) == AssetKind::Scene,
        AssetType::SoundContainer => ends(&[".sound.ron"]),
        AssetType::Font => ends(&[".ttf", ".otf"]),
        AssetType::Sequence => ends(&[ackee_engine::scene::format::SEQUENCE_SUFFIX]),
        AssetType::PropertyClip => ends(&[ackee_engine::scene::format::PROPERTY_CLIP_SUFFIX]),
        AssetType::AnimationGraph => ends(&[ackee_engine::graph::ANIMATION_GRAPH_EXTENSION]),
        AssetType::SynthGraph => ends(&[ackee_engine::graph::SYNTH_GRAPH_EXTENSION]),
        AssetType::MaterialGraph => ends(&[ackee_engine::graph::MATERIAL_GRAPH_EXTENSION]),
        AssetType::FacePerformance => ends(&[ackee_engine::anim::face::FACECAP_SUFFIX]),
        AssetType::BehaviourTree => {
            ends(&[ackee_engine::graph::behaviour::BEHAVIOUR_GRAPH_EXTENSION])
        }
        AssetType::EnvironmentQuery => ends(&[ackee_engine::env_query::QUERY_EXTENSION]),
        AssetType::Sky => ends(&[".sky.ron", ".hdr", ".exr"]),
        AssetType::Forecast => ends(&[ackee_engine::scene::weather_map::FORECAST_SUFFIX]),
        AssetType::Effect => ends(&[".effect.ron"]),
        AssetType::Table => ends(&[".table.ron"]),
    }
}

/// An asset path under `root`, refusing a file of the wrong type (or, for a type told apart by
/// what the file holds, one that isn't there to look at).
pub fn asset(root: &Path, path: &str, ty: Option<AssetType>) -> Result<PropertyLiteral, String> {
    if let Some(ty) = ty
        && !path.is_empty()
        && !is_asset_of(&root.join(path), ty)
    {
        return Err(format!("`{path}` is not a {}", ty.label()));
    }
    Ok(PropertyLiteral::Text(path.to_owned()))
}

/// The files under `root` an asset picker for this type offers (every file for `None`), as
/// paths relative to it with forward slashes, sorted.
pub fn assets_of(root: &Path, ty: Option<AssetType>) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, ty: Option<AssetType>, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, ty, out);
            } else if let Ok(relative) = path.strip_prefix(root)
                && ty.is_none_or(|ty| is_asset_of(&path, ty))
            {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, ty, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> PropertyLiteral {
        ron::from_str(text).unwrap()
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir()
            .join("ackee_pin_values")
            .join(name)
            .join(std::process::id().to_string());
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sounds")).unwrap();
        dir
    }

    #[test]
    fn each_editor_writes_what_typing_would() {
        assert_eq!(number(2.5, false, None), Ok(typed("2.5")));
        assert_eq!(number(3.0, true, Some((0.0, 10.0))), Ok(typed("3.0")));
        assert_eq!(
            typed_number(7.0, &TypeDesc::U32, None),
            Ok(typed("7.0")),
            "an unsigned editor writes what typing would"
        );
        assert_eq!(
            vector(&[1.0, 0.5, -2.0], None),
            Ok(typed("[1.0, 0.5, -2.0]"))
        );
        assert_eq!(
            colour([1.0, 0.5, 0.25, 1.0]),
            typed("[1.0, 0.5, 0.25, 1.0]")
        );
        let names = vec!["Swinging".to_owned(), "Sliding".to_owned()];
        assert_eq!(enum_value(&names, "Sliding"), Ok(typed("\"Sliding\"")));
        let root = scratch("typing");
        std::fs::write(root.join("sounds/door.wav"), b"RIFF").unwrap();
        assert_eq!(
            asset(&root, "sounds/door.wav", Some(AssetType::Sound)),
            Ok(typed("\"sounds/door.wav\""))
        );
        assert_eq!(rotation([0.0; 3]), typed("[0.0, 0.0, 0.0, 1.0]"));
        // A rotation reads back to the angles it was written from.
        let written = rotation([30.0, -45.0, 10.0]);
        for (a, b) in euler_degrees(&written).iter().zip([30.0, -45.0, 10.0]) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
    }

    #[test]
    fn out_of_range_and_wrong_kinds_are_refused() {
        assert!(
            number(11.0, false, Some((0.0, 10.0)))
                .unwrap_err()
                .contains("outside the range")
        );
        assert!(
            number(1.5, true, None).is_err(),
            "an integer pin takes whole numbers"
        );
        assert!(number(f64::NAN, false, None).is_err());
        assert!(vector(&[0.0, 20.0], Some((0.0, 10.0))).is_err());
        assert!(enum_value(&["A".to_owned()], "B").is_err());
        let root = scratch("refused");
        std::fs::write(root.join("door.png"), b"").unwrap();
        assert!(asset(&root, "door.png", Some(AssetType::Sound)).is_err());
        assert!(asset(&root, "anything.bin", None).is_ok());
    }

    #[test]
    fn unsigned_and_wide_integers_keep_to_their_types() {
        let negative = typed_number(-1.0, &TypeDesc::U32, None).unwrap_err();
        assert!(negative.contains("negative"), "{negative}");
        assert!(typed_number(-1.0, &TypeDesc::U64, None).is_err());
        assert!(typed_number(0.0, &TypeDesc::U64, None).is_ok());
        assert!(typed_number(f64::from(u32::MAX), &TypeDesc::U32, None).is_ok());
        let over = typed_number(f64::from(u32::MAX) + 1.0, &TypeDesc::U32, None).unwrap_err();
        assert!(over.contains("largest u32"), "{over}");
        assert!(typed_number(f64::from(i32::MIN), &TypeDesc::I32, None).is_ok());
        assert!(typed_number(f64::from(i32::MIN) - 1.0, &TypeDesc::I32, None).is_err());
        assert!(typed_number(-5.0, &TypeDesc::I64, None).is_ok());
        assert!(typed_number(EXACT_INTEGER * 2.0, &TypeDesc::I64, None).is_err());
        assert!(typed_number(1.5, &TypeDesc::U32, None).is_err());
        // A float takes anything finite, and a variable's range still applies.
        assert!(typed_number(-1.5, &TypeDesc::F32, None).is_ok());
        assert!(typed_number(3.0, &TypeDesc::U32, Some((5.0, 9.0))).is_err());
    }

    #[test]
    fn editors_follow_the_pins_type() {
        assert_eq!(editor_for(&TypeDesc::Bool, None), PinEditor::Checkbox);
        assert_eq!(
            editor_for(&TypeDesc::U32, None),
            PinEditor::Number {
                integer: true,
                bounds: Some((0.0, f64::from(u32::MAX)))
            }
        );
        assert_ne!(
            editor_for(&TypeDesc::U32, None),
            editor_for(&TypeDesc::I32, None),
            "unsigned pins have editors of their own"
        );
        assert_eq!(editor_for(&TypeDesc::Quat, None), PinEditor::Rotation);
        assert_eq!(
            editor_for(&TypeDesc::Asset, Some(AssetType::Sound)),
            PinEditor::Asset(Some(AssetType::Sound))
        );
    }

    #[test]
    fn the_asset_picker_offers_the_pins_type() {
        let root = scratch("picker");
        for file in [
            "sounds/door.wav",
            "sounds/theme.mp3",
            "sounds/rain.ogg",
            "sounds/steps.sound.ron",
            "door.png",
            "intro.sequence.ron",
            "guard.behaviour.ron",
            "cover.query.ron",
        ] {
            std::fs::write(root.join(file), b"").unwrap();
        }
        std::fs::write(
            root.join("crate.ron"),
            "(name: Some(\"Crate\"), mesh: Some(Cube))",
        )
        .unwrap();
        std::fs::write(root.join("level.ron"), "(entities: [])").unwrap();
        // Sound files by type, MP3 among them, whatever the pin is called.
        assert_eq!(
            assets_of(&root, Some(AssetType::Sound)),
            ["sounds/door.wav", "sounds/rain.ogg", "sounds/theme.mp3"]
        );
        assert_eq!(
            assets_of(&root, Some(AssetType::SoundContainer)),
            ["sounds/steps.sound.ron"]
        );
        // Prefabs and scenes are both `.ron`; what the file holds tells them apart.
        assert_eq!(assets_of(&root, Some(AssetType::Prefab)), ["crate.ron"]);
        assert_eq!(assets_of(&root, Some(AssetType::Scene)), ["level.ron"]);
        assert_eq!(
            assets_of(&root, Some(AssetType::BehaviourTree)),
            ["guard.behaviour.ron"]
        );
        assert_eq!(
            assets_of(&root, Some(AssetType::EnvironmentQuery)),
            ["cover.query.ron"]
        );
        assert_eq!(assets_of(&root, None).len(), 10);
        assert!(asset(&root, "level.ron", Some(AssetType::Prefab)).is_err());
        assert!(asset(&root, "crate.ron", Some(AssetType::Prefab)).is_ok());
        assert!(asset(&root, "sounds/theme.mp3", Some(AssetType::Sound)).is_ok());
    }
}
