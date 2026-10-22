//! Types as graph files write them: `f32`, `array<string>`, `Pickup.Mode`, `Stats[3]`.
//!
//! A [`TypeExpr`] names a reflection v2 type ([`TypeDesc`]) without describing it: enums and
//! structs are referred to by name and resolved against the loaded modules when the graph
//! is compiled, so a graph file never repeats a type's fields or values.

use std::fmt;

use ackee_reflect::{PropertyType, TypeDesc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The kinds that need no description, by the name graph files use (also
/// [`PropertyType::name`]).
const SIMPLE: [PropertyType; 16] = [
    PropertyType::Bool,
    PropertyType::I32,
    PropertyType::I64,
    PropertyType::U32,
    PropertyType::U64,
    PropertyType::F32,
    PropertyType::F64,
    PropertyType::Vec2,
    PropertyType::Vec3,
    PropertyType::Vec4,
    PropertyType::Quat,
    PropertyType::Color,
    PropertyType::Mat4,
    PropertyType::String,
    PropertyType::Entity,
    PropertyType::Asset,
];

/// A reference to a reflection v2 type.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeExpr {
    /// A kind that needs no description (`bool` to `asset`).
    Simple(PropertyType),
    /// An enum or struct, by its name as the module declares it (`Mode`) or qualified with
    /// the module (`pickups.Mode`).
    Named(String),
    /// `array<T>`.
    Array(Box<TypeExpr>),
    /// `T[N]`.
    FixedArray(Box<TypeExpr>, usize),
    /// `map<K, V>` (Phase 37g): a graph-only type, held as an array of `Key`/`Value` entries
    /// sorted by key. Keys are integers, strings, entities or enums.
    Map(Box<TypeExpr>, Box<TypeExpr>),
    /// `set<T>`: a graph-only type, held as an array of `Key` entries sorted by key.
    Set(Box<TypeExpr>),
}

/// Why a type expression can't be read or resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeError {
    /// The text is not a type expression.
    Syntax(String),
    /// No enum or struct has this name.
    Unknown(String),
    /// The name resolved to something other than an enum or struct.
    NotNamed(String),
    /// `pose` was written where a reflected type belongs.
    Pose,
    /// A map or set key that isn't an integer, string, entity or enum.
    Key(String),
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(text) => write!(f, "`{text}` is not a type"),
            Self::Unknown(name) => write!(f, "no enum or struct is named `{name}`"),
            Self::NotNamed(name) => write!(f, "`{name}` is not an enum or struct"),
            Self::Pose => f.write_str(
                "a pose is not a reflected value: `pose` is only a pin type, so it can't be a \
                 variable, an array element or an argument sent over the network",
            ),
            Self::Key(ty) => write!(
                f,
                "a map or set key is an integer, a string, an entity or an enum, not `{ty}`"
            ),
        }
    }
}

impl std::error::Error for TypeError {}

impl TypeExpr {
    pub fn parse(text: &str) -> Result<Self, TypeError> {
        let syntax = || TypeError::Syntax(text.to_owned());
        // An element that is a pose keeps its own message: the array is not the problem.
        let element_error = move |e: TypeError| match e {
            TypeError::Pose => e,
            _ => syntax(),
        };
        let text = text.trim();
        if let Some(body) = text.strip_suffix(']') {
            let open = body.rfind('[').ok_or_else(syntax)?;
            let count = body[open + 1..].trim().parse().map_err(|_| syntax())?;
            let element = Self::parse(&body[..open]).map_err(element_error)?;
            return Ok(Self::FixedArray(Box::new(element), count));
        }
        if let Some(element) = text
            .strip_prefix("array<")
            .and_then(|rest| rest.strip_suffix('>'))
        {
            return Ok(Self::Array(Box::new(
                Self::parse(element).map_err(element_error)?,
            )));
        }
        if let Some(inner) = text
            .strip_prefix("map<")
            .and_then(|rest| rest.strip_suffix('>'))
        {
            let (key, value) = split_top_level(inner).ok_or_else(syntax)?;
            return Ok(Self::Map(
                Box::new(Self::parse(key).map_err(element_error)?),
                Box::new(Self::parse(value).map_err(element_error)?),
            ));
        }
        if let Some(element) = text
            .strip_prefix("set<")
            .and_then(|rest| rest.strip_suffix('>'))
        {
            return Ok(Self::Set(Box::new(
                Self::parse(element).map_err(element_error)?,
            )));
        }
        if let Some(kind) = SIMPLE.iter().find(|kind| kind.name() == text) {
            return Ok(Self::Simple(*kind));
        }
        // `pose` is a name like any other, so it would otherwise be read as an enum nobody
        // declares; saying why here keeps the message about poses rather than about modules.
        if text == POSE {
            return Err(TypeError::Pose);
        }
        if is_path(text) {
            Ok(Self::Named(text.to_owned()))
        } else {
            Err(syntax())
        }
    }

    /// The expression that names `ty`.
    pub fn from_desc(ty: &TypeDesc) -> Self {
        if let TypeDesc::Array(element) = ty
            && let TypeDesc::Struct(desc) = &**element
            && is_collection_name(&desc.name)
            && let Ok(expr) = Self::parse(&desc.name)
        {
            return expr;
        }
        match ty {
            TypeDesc::Enum(desc) => Self::Named(desc.name.clone()),
            TypeDesc::Struct(desc) => Self::Named(desc.name.clone()),
            TypeDesc::Array(element) => Self::Array(Box::new(Self::from_desc(element))),
            TypeDesc::FixedArray(element, count) => {
                Self::FixedArray(Box::new(Self::from_desc(element)), *count)
            }
            simple => Self::Simple(simple.kind()),
        }
    }

    /// The full type, looking enums and structs up with `named`.
    pub fn resolve(&self, named: &dyn Fn(&str) -> Option<TypeDesc>) -> Result<TypeDesc, TypeError> {
        Ok(match self {
            Self::Simple(kind) => TypeDesc::simple(*kind).expect("simple kinds only"),
            Self::Named(name) => match named(name) {
                Some(ty @ (TypeDesc::Enum(_) | TypeDesc::Struct(_))) => ty,
                Some(_) => return Err(TypeError::NotNamed(name.clone())),
                None => return Err(TypeError::Unknown(name.clone())),
            },
            Self::Array(element) => TypeDesc::Array(Box::new(element.resolve(named)?)),
            Self::FixedArray(element, count) => {
                TypeDesc::FixedArray(Box::new(element.resolve(named)?), *count)
            }
            Self::Map(key, value) => {
                let key = Self::key(key, named)?;
                let value = value.resolve(named)?;
                let name = format!("map<{},{}>", Self::from_desc(&key), Self::from_desc(&value));
                collection(name, vec![("Key", key), ("Value", value)])
            }
            Self::Set(element) => {
                let key = Self::key(element, named)?;
                collection(
                    format!("set<{}>", Self::from_desc(&key)),
                    vec![("Key", key)],
                )
            }
        })
    }

    fn key(
        expr: &TypeExpr,
        named: &dyn Fn(&str) -> Option<TypeDesc>,
    ) -> Result<TypeDesc, TypeError> {
        let ty = expr.resolve(named)?;
        match ty {
            TypeDesc::I32
            | TypeDesc::I64
            | TypeDesc::U32
            | TypeDesc::U64
            | TypeDesc::String
            | TypeDesc::Entity
            | TypeDesc::Enum(_) => Ok(ty),
            other => Err(TypeError::Key(Self::from_desc(&other).to_string())),
        }
    }

    /// Whether this is a map or a set, or holds one.
    pub fn has_collection(&self) -> bool {
        match self {
            Self::Map(..) | Self::Set(_) => true,
            Self::Array(element) | Self::FixedArray(element, _) => element.has_collection(),
            Self::Simple(_) | Self::Named(_) => false,
        }
    }

    /// The enum and struct names the expression refers to.
    pub fn names(&self) -> Vec<&str> {
        match self {
            Self::Simple(_) => Vec::new(),
            Self::Named(name) => vec![name],
            Self::Array(element) | Self::FixedArray(element, _) => element.names(),
            Self::Map(key, value) => {
                let mut names = key.names();
                names.extend(value.names());
                names
            }
            Self::Set(element) => element.names(),
        }
    }
}

/// `K, V` split at the comma outside any `<...>`.
fn split_top_level(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for (at, c) in text.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            ',' if depth == 0 => return Some((&text[..at], &text[at + 1..])),
            _ => {}
        }
    }
    None
}

/// Whether a struct name is a map's or a set's entry (`map<i32,string>`, `set<Mode>`).
pub fn is_collection_name(name: &str) -> bool {
    name.starts_with("map<") || name.starts_with("set<")
}

/// A map's or set's representation: an array of entry structs laid out as C would lay them
/// out, so reflection reads and writes them like any array of structs.
fn collection(name: String, fields: Vec<(&str, TypeDesc)>) -> TypeDesc {
    let mut offset = 0usize;
    let mut align = 1usize;
    let fields = fields
        .into_iter()
        .map(|(field, ty)| {
            offset = offset.next_multiple_of(ty.align());
            align = align.max(ty.align());
            let desc = ackee_reflect::FieldDesc::new(field, ty.clone(), offset);
            offset += ty.size();
            desc
        })
        .collect();
    TypeDesc::Array(Box::new(TypeDesc::Struct(std::sync::Arc::new(
        ackee_reflect::StructDesc {
            name,
            size: offset.next_multiple_of(align),
            align,
            fields,
        },
    ))))
}

/// Identifiers separated by dots: `Mode`, `pickups.Mode`, `flow.Branch`.
pub fn is_path(text: &str) -> bool {
    !text.is_empty() && text.split('.').all(is_identifier)
}

/// Whether `text` is a name graph files accept for variables, functions, pins and types:
/// an ASCII letter or `_`, then letters, digits and `_`.
pub fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl fmt::Display for TypeExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Simple(kind) => f.write_str(kind.name()),
            Self::Named(name) => f.write_str(name),
            Self::Array(element) => write!(f, "array<{element}>"),
            Self::FixedArray(element, count) => write!(f, "{element}[{count}]"),
            Self::Map(key, value) => write!(f, "map<{key},{value}>"),
            Self::Set(element) => write!(f, "set<{element}>"),
        }
    }
}

/// How graph files spell the pose pin type.
pub const POSE: &str = "pose";

/// The type of a function or macro pin: a value, an execution wire, a pose (animation graphs
/// only), or (macros only) a wildcard that takes the type of whatever is connected.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PinType {
    /// `exec`.
    Exec,
    /// `wildcard`.
    Wildcard,
    /// `pose`: a handle into the animator's pose arena, not a reflected value. The pose
    /// itself never reaches the VM, which is why it has no [`TypeExpr`].
    Pose,
    Value(TypeExpr),
}

impl PinType {
    pub fn parse(text: &str) -> Result<Self, TypeError> {
        match text.trim() {
            "exec" => Ok(Self::Exec),
            "wildcard" => Ok(Self::Wildcard),
            POSE => Ok(Self::Pose),
            other => TypeExpr::parse(other).map(Self::Value),
        }
    }

    pub fn value(&self) -> Option<&TypeExpr> {
        match self {
            Self::Value(ty) => Some(ty),
            _ => None,
        }
    }

    pub const fn is_pose(&self) -> bool {
        matches!(self, Self::Pose)
    }
}

impl fmt::Display for PinType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exec => f.write_str("exec"),
            Self::Wildcard => f.write_str("wildcard"),
            Self::Pose => f.write_str(POSE),
            Self::Value(ty) => ty.fmt(f),
        }
    }
}

impl From<TypeExpr> for PinType {
    fn from(ty: TypeExpr) -> Self {
        Self::Value(ty)
    }
}

macro_rules! serde_as_text {
    ($ty:ty) => {
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                Self::parse(&text).map_err(serde::de::Error::custom)
            }
        }
    };
}

serde_as_text!(TypeExpr);
serde_as_text!(PinType);

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ackee_reflect::{EnumDesc, StructDesc};

    use super::*;

    #[test]
    fn expressions_parse_and_print() {
        for text in [
            "bool",
            "f32",
            "mat4",
            "asset",
            "Mode",
            "pickups.Mode",
            "array<string>",
            "Stats[3]",
            "array<vec3[2]>",
            "array<array<entity>>[4]",
        ] {
            let ty = TypeExpr::parse(text).unwrap();
            assert_eq!(ty.to_string(), text);
        }
        assert_eq!(
            TypeExpr::parse(" array< i32 > ").unwrap(),
            TypeExpr::Array(Box::new(TypeExpr::Simple(PropertyType::I32)))
        );
        for bad in [
            "",
            "array<>",
            "f32[]",
            "f32[-1]",
            "1abc",
            "a..b",
            "array<f32",
            "fixed array",
        ] {
            assert!(TypeExpr::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(PinType::parse("exec").unwrap(), PinType::Exec);
        assert_eq!(PinType::parse("wildcard").unwrap().to_string(), "wildcard");
        assert!(PinType::parse("vec3").unwrap().value().is_some());
        assert_eq!(PinType::parse("pose").unwrap().to_string(), "pose");
        assert!(PinType::parse("pose").unwrap().is_pose());
        assert_eq!(TypeExpr::parse("pose"), Err(TypeError::Pose));
        assert_eq!(TypeExpr::parse("array<pose>"), Err(TypeError::Pose));
        assert!(TypeError::Pose.to_string().contains("only a pin type"));
    }

    #[test]
    fn expressions_resolve_against_named_types() {
        let mode = TypeDesc::Enum(Arc::new(EnumDesc {
            name: "Mode".into(),
            values: vec![("Idle".into(), 0)],
        }));
        let stats = TypeDesc::Struct(Arc::new(StructDesc {
            name: "Stats".into(),
            size: 0,
            align: 1,
            fields: Vec::new(),
        }));
        let named = |name: &str| match name {
            "Mode" | "pickups.Mode" => Some(mode.clone()),
            "Stats" => Some(stats.clone()),
            "Alias" => Some(TypeDesc::F32),
            _ => None,
        };
        let ty = TypeExpr::parse("array<Stats[2]>").unwrap();
        let desc = ty.resolve(&named).unwrap();
        assert_eq!(desc.display_name(), "array<Stats[2]>");
        assert_eq!(TypeExpr::from_desc(&desc), ty);
        assert_eq!(
            TypeExpr::parse("pickups.Mode").unwrap().resolve(&named),
            Ok(mode.clone())
        );
        assert_eq!(
            TypeExpr::parse("vec3").unwrap().resolve(&named),
            Ok(TypeDesc::Vec3)
        );
        assert_eq!(
            TypeExpr::parse("array<Nope>").unwrap().resolve(&named),
            Err(TypeError::Unknown("Nope".into()))
        );
        assert_eq!(
            TypeExpr::parse("Alias").unwrap().resolve(&named),
            Err(TypeError::NotNamed("Alias".into()))
        );
        assert_eq!(TypeExpr::parse("array<Mode>[2]").unwrap().names(), ["Mode"]);
    }
}
