//! Typed pin values (Phase 38b): what the graph editor's checkbox, number, vector, rotation,
//! colour, enum and asset editors write. Each writes exactly the literal a hand-typed value
//! would (the file does not change shape), and a number outside a variable's `range` is
//! refused rather than clamped where nobody sees it.

use ackee_engine::graph::PropertyLiteral;
use ackee_engine::reflect::TypeDesc;

/// Which editor a pin of a type gets.
#[derive(Debug, Clone, PartialEq)]
pub enum PinEditor {
    Checkbox,
    /// A number field; `integer` for the integer types, which take whole numbers only.
    Number {
        integer: bool,
    },
    /// `n` number fields (vectors).
    Vector(usize),
    /// Pitch, yaw and roll in degrees, written as the quaternion.
    Rotation,
    /// A colour picker (linear RGBA).
    Colour,
    /// One of these names.
    Enum(Vec<String>),
    /// A path under the asset directory, ending in one of these extensions (any when empty).
    Asset(Vec<&'static str>),
    /// Only "none": a graph is an asset, not part of a scene, so a literal can't name an
    /// entity of one; the scene's entities are offered to name pins instead.
    Entity,
    Text,
}

/// The editor for a pin of `ty` named `pin`.
pub fn editor_for(ty: &TypeDesc, pin: &str) -> PinEditor {
    match ty {
        TypeDesc::Bool => PinEditor::Checkbox,
        TypeDesc::I32 | TypeDesc::I64 | TypeDesc::U32 | TypeDesc::U64 => {
            PinEditor::Number { integer: true }
        }
        TypeDesc::F32 | TypeDesc::F64 => PinEditor::Number { integer: false },
        TypeDesc::Vec2 => PinEditor::Vector(2),
        TypeDesc::Vec3 => PinEditor::Vector(3),
        TypeDesc::Vec4 => PinEditor::Vector(4),
        TypeDesc::Quat => PinEditor::Rotation,
        TypeDesc::Color => PinEditor::Colour,
        TypeDesc::Enum(desc) => {
            PinEditor::Enum(desc.values.iter().map(|(n, _)| n.clone()).collect())
        }
        TypeDesc::Asset => PinEditor::Asset(asset_extensions(pin)),
        TypeDesc::Entity => PinEditor::Entity,
        _ => PinEditor::Text,
    }
}

/// The file types an asset pin takes, from its name: what the engine loads for it.
pub fn asset_extensions(pin: &str) -> Vec<&'static str> {
    let pin = pin.to_ascii_lowercase();
    if pin.contains("sound") || pin.contains("music") || pin.contains("audio") {
        vec!["wav", "ogg", "flac"]
    } else if pin.contains("prefab") {
        vec!["ron"]
    } else if pin.contains("model") || pin.contains("mesh") {
        vec!["gltf", "glb"]
    } else if pin.contains("texture") || pin.contains("image") || pin.contains("icon") {
        vec!["png", "jpg", "ktx2"]
    } else if pin.contains("font") {
        vec!["ttf", "otf"]
    } else if pin.contains("graph") {
        vec!["ron"]
    } else {
        Vec::new()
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

/// An asset path, refusing one of the wrong type.
pub fn asset(path: &str, extensions: &[&str]) -> Result<PropertyLiteral, String> {
    let lower = path.to_ascii_lowercase();
    if !extensions.is_empty() && !extensions.iter().any(|e| lower.ends_with(&format!(".{e}"))) {
        return Err(format!(
            "`{path}` is not a {} file",
            extensions.join(" or ")
        ));
    }
    Ok(PropertyLiteral::Text(path.to_owned()))
}

/// The files under `root` an asset picker for these extensions offers, as paths relative to
/// it with forward slashes, sorted.
pub fn assets_under(root: &std::path::Path, extensions: &[&str]) -> Vec<String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, ext: &[&str], out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, ext, out);
            } else if let Ok(relative) = path.strip_prefix(root) {
                let text = relative.to_string_lossy().replace('\\', "/");
                let lower = text.to_ascii_lowercase();
                if ext.is_empty() || ext.iter().any(|e| lower.ends_with(&format!(".{e}"))) {
                    out.push(text);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, extensions, &mut out);
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> PropertyLiteral {
        ron::from_str(text).unwrap()
    }

    #[test]
    fn each_editor_writes_what_typing_would() {
        assert_eq!(number(2.5, false, None), Ok(typed("2.5")));
        assert_eq!(number(3.0, true, Some((0.0, 10.0))), Ok(typed("3.0")));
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
        assert_eq!(
            asset("sounds/door.wav", &asset_extensions("sound")),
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
        assert!(asset("textures/door.png", &["wav"]).is_err());
        assert!(asset("anything.bin", &[]).is_ok());
    }

    #[test]
    fn editors_follow_the_pins_type() {
        assert_eq!(editor_for(&TypeDesc::Bool, "x"), PinEditor::Checkbox);
        assert_eq!(
            editor_for(&TypeDesc::U32, "x"),
            PinEditor::Number { integer: true }
        );
        assert_eq!(editor_for(&TypeDesc::Quat, "x"), PinEditor::Rotation);
        assert_eq!(
            editor_for(&TypeDesc::Asset, "sound"),
            PinEditor::Asset(vec!["wav", "ogg", "flac"])
        );
    }
}
