//! Runtime type descriptions shared by Rust and C++ gameplay code.
//!
//! A component type describes its reflected properties as a list of [`FieldDesc`]s
//! (name, [`TypeDesc`], byte offset, [`FieldMeta`]). The engine reads and writes property
//! values through them ([`read`], [`fn@write`]): to keep values across hot reloads, for the
//! inspector, scenes and saves, and later for replication. Functions and events that
//! modules and the engine expose are described by [`FunctionDesc`] and [`EventDesc`].
//!
//! Strings and dynamic arrays live in buffers from [`raw`], so the engine can write them
//! into objects that module code owns.
#![expect(
    unsafe_code,
    reason = "fields read and written through reflected offsets"
)]

use std::fmt;
use std::sync::Arc;

// The derive macro names this crate `::ackee_reflect`, also from inside it.
extern crate self as ackee_reflect;

pub mod binary;
pub mod raw;
pub mod reflect;

mod access;
mod function;

pub use access::{
    PropertySnapshot, RestoreReport, WriteError, capture, read, release, restore, validate_fields,
    write,
};
pub use ackee_reflect_derive::Reflect;
pub use function::{EventDesc, FunctionDesc, FunctionFlags, ParamDesc};
pub use reflect::Reflect;

/// Kinds of reflected values. The numeric values are part of the C ABI
/// (`ACKEE_PROPERTY_*`).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertyType {
    /// One byte, 0 or 1.
    Bool = 1,
    I32 = 2,
    I64 = 3,
    U32 = 4,
    U64 = 5,
    F32 = 6,
    F64 = 7,
    /// Three `f32`s: x, y, z.
    Vec3 = 8,
    /// Four `f32`s: x, y, z, w.
    Quat = 9,
    /// A [`raw::RawString`] with UTF-8 text.
    String = 10,
    /// An entity id: `u32` index, then `u32` generation.
    Entity = 11,
    /// An `i32` holding one of an [`EnumDesc`]'s values.
    Enum = 12,
    Vec2 = 13,
    Vec4 = 14,
    /// Linear RGBA, four `f32`s.
    Color = 15,
    /// Sixteen `f32`s, column-major.
    Mat4 = 16,
    /// A [`raw::RawString`] with a path relative to the asset directory.
    Asset = 17,
    /// A [`raw::RawArray`] of elements of one type.
    Array = 18,
    /// A nested struct stored in place, described by a [`StructDesc`].
    Struct = 19,
    /// A fixed number of elements stored in place.
    FixedArray = 20,
}

impl PropertyType {
    pub const fn from_raw(raw: u32) -> Option<Self> {
        Some(match raw {
            1 => Self::Bool,
            2 => Self::I32,
            3 => Self::I64,
            4 => Self::U32,
            5 => Self::U64,
            6 => Self::F32,
            7 => Self::F64,
            8 => Self::Vec3,
            9 => Self::Quat,
            10 => Self::String,
            11 => Self::Entity,
            12 => Self::Enum,
            13 => Self::Vec2,
            14 => Self::Vec4,
            15 => Self::Color,
            16 => Self::Mat4,
            17 => Self::Asset,
            18 => Self::Array,
            19 => Self::Struct,
            20 => Self::FixedArray,
            _ => return None,
        })
    }

    /// Size of a value of this kind, for kinds whose size doesn't depend on a
    /// description (everything but structs and fixed arrays).
    pub const fn fixed_size(self) -> Option<usize> {
        Some(match self {
            Self::Bool => 1,
            Self::I32 | Self::U32 | Self::F32 | Self::Enum => 4,
            Self::I64 | Self::U64 | Self::F64 | Self::Entity | Self::Vec2 => 8,
            Self::Vec3 => 12,
            Self::Quat | Self::Vec4 | Self::Color | Self::String | Self::Asset | Self::Array => 16,
            Self::Mat4 => 64,
            Self::Struct | Self::FixedArray => return None,
        })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Vec3 => "vec3",
            Self::Quat => "quat",
            Self::String => "string",
            Self::Entity => "entity",
            Self::Enum => "enum",
            Self::Vec2 => "vec2",
            Self::Vec4 => "vec4",
            Self::Color => "color",
            Self::Mat4 => "mat4",
            Self::Asset => "asset",
            Self::Array => "array",
            Self::Struct => "struct",
            Self::FixedArray => "fixed array",
        }
    }
}

impl fmt::Display for PropertyType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An enumeration: named `i32` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDesc {
    pub name: String,
    pub values: Vec<(String, i32)>,
}

impl EnumDesc {
    pub fn name_of(&self, value: i32) -> Option<&str> {
        self.values
            .iter()
            .find(|(_, v)| *v == value)
            .map(|(n, _)| n.as_str())
    }

    pub fn value_of(&self, name: &str) -> Option<i32> {
        self.values.iter().find(|(n, _)| n == name).map(|(_, v)| *v)
    }
}

/// A struct type used as a property, array element or function argument.
#[derive(Debug, Clone, PartialEq)]
pub struct StructDesc {
    pub name: String,
    pub size: usize,
    pub align: usize,
    pub fields: Vec<FieldDesc>,
}

/// The full type of a reflected value.
#[derive(Debug, Clone, PartialEq)]
pub enum TypeDesc {
    Bool,
    I32,
    I64,
    U32,
    U64,
    F32,
    F64,
    Vec2,
    Vec3,
    Vec4,
    Quat,
    Color,
    Mat4,
    String,
    Entity,
    Asset,
    Enum(Arc<EnumDesc>),
    Struct(Arc<StructDesc>),
    Array(Box<TypeDesc>),
    FixedArray(Box<TypeDesc>, usize),
}

impl TypeDesc {
    /// Whether values of this type hold entity references (directly or in arrays and structs).
    pub fn contains_entities(&self) -> bool {
        match self {
            Self::Entity => true,
            Self::Array(element) | Self::FixedArray(element, _) => element.contains_entities(),
            Self::Struct(desc) => desc.fields.iter().any(|f| f.ty.contains_entities()),
            _ => false,
        }
    }

    pub const fn kind(&self) -> PropertyType {
        match self {
            Self::Bool => PropertyType::Bool,
            Self::I32 => PropertyType::I32,
            Self::I64 => PropertyType::I64,
            Self::U32 => PropertyType::U32,
            Self::U64 => PropertyType::U64,
            Self::F32 => PropertyType::F32,
            Self::F64 => PropertyType::F64,
            Self::Vec2 => PropertyType::Vec2,
            Self::Vec3 => PropertyType::Vec3,
            Self::Vec4 => PropertyType::Vec4,
            Self::Quat => PropertyType::Quat,
            Self::Color => PropertyType::Color,
            Self::Mat4 => PropertyType::Mat4,
            Self::String => PropertyType::String,
            Self::Entity => PropertyType::Entity,
            Self::Asset => PropertyType::Asset,
            Self::Enum(_) => PropertyType::Enum,
            Self::Struct(_) => PropertyType::Struct,
            Self::Array(_) => PropertyType::Array,
            Self::FixedArray(..) => PropertyType::FixedArray,
        }
    }

    /// The type of a kind that needs no further description, if `kind` is one.
    pub fn simple(kind: PropertyType) -> Option<Self> {
        Some(match kind {
            PropertyType::Bool => Self::Bool,
            PropertyType::I32 => Self::I32,
            PropertyType::I64 => Self::I64,
            PropertyType::U32 => Self::U32,
            PropertyType::U64 => Self::U64,
            PropertyType::F32 => Self::F32,
            PropertyType::F64 => Self::F64,
            PropertyType::Vec2 => Self::Vec2,
            PropertyType::Vec3 => Self::Vec3,
            PropertyType::Vec4 => Self::Vec4,
            PropertyType::Quat => Self::Quat,
            PropertyType::Color => Self::Color,
            PropertyType::Mat4 => Self::Mat4,
            PropertyType::String => Self::String,
            PropertyType::Entity => Self::Entity,
            PropertyType::Asset => Self::Asset,
            PropertyType::Enum
            | PropertyType::Struct
            | PropertyType::Array
            | PropertyType::FixedArray => return None,
        })
    }

    pub fn size(&self) -> usize {
        match self {
            Self::Struct(desc) => desc.size,
            Self::FixedArray(element, count) => element.size() * count,
            other => other.kind().fixed_size().expect("sized kind"),
        }
    }

    pub fn align(&self) -> usize {
        match self {
            Self::Bool => 1,
            Self::I32 | Self::U32 | Self::F32 | Self::Enum(_) | Self::Vec2 | Self::Vec3 => 4,
            Self::Vec4 | Self::Quat | Self::Color | Self::Mat4 | Self::Entity => 4,
            Self::I64 | Self::U64 | Self::F64 => 8,
            Self::String | Self::Asset | Self::Array(_) => align_of::<raw::RawString>(),
            Self::Struct(desc) => desc.align,
            Self::FixedArray(element, _) => element.align(),
        }
    }

    /// Whether values of this type own engine-allocated memory (strings or arrays).
    pub fn owns_memory(&self) -> bool {
        match self {
            Self::String | Self::Asset | Self::Array(_) => true,
            Self::Struct(desc) => desc.fields.iter().any(|f| f.ty.owns_memory()),
            Self::FixedArray(element, _) => element.owns_memory(),
            _ => false,
        }
    }

    /// A readable name: `f32`, `array<string>`, `Mode`, `Stats[3]`.
    pub fn display_name(&self) -> String {
        match self {
            Self::Enum(desc) => desc.name.clone(),
            Self::Struct(desc) => desc.name.clone(),
            Self::Array(element) => format!("array<{}>", element.display_name()),
            Self::FixedArray(element, count) => format!("{}[{count}]", element.display_name()),
            other => other.kind().name().to_owned(),
        }
    }
}

impl fmt::Display for TypeDesc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_name())
    }
}

/// Property flags. The bit values are part of the C ABI (`ACKEE_FIELD_*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FieldFlags(pub u32);

impl FieldFlags {
    /// Sent from the server to clients (Phase 9).
    pub const REPLICATED: Self = Self(1 << 0);
    /// Clients call the property's `notify` function when a replicated value arrives.
    pub const REP_NOTIFY: Self = Self(1 << 1);
    /// Saved in save games even where the scene doesn't set it.
    pub const SAVE_GAME: Self = Self(1 << 2);
    /// Never saved, and not kept across hot reloads.
    pub const TRANSIENT: Self = Self(1 << 3);
    /// Shown but not editable in the inspector.
    pub const EDIT_READ_ONLY: Self = Self(1 << 4);
    /// Not shown in the inspector.
    pub const HIDDEN: Self = Self(1 << 5);
    /// A replicated field its owner receives only the first time (Phase 88c): the owner
    /// predicts it, so updates would only fight its own simulation. Not yet an `ACKEE_FIELD_*`
    /// constant (that waits for ABI 1.51); engine components and graphs set it.
    pub const REP_SKIP_OWNER: Self = Self(1 << 6);
    /// A replicated field only the entity's owner receives (Phase 88c); every other client
    /// holds the type's zero value.
    pub const REP_OWNER_ONLY: Self = Self(1 << 7);
    /// A replicated field sent when a client first learns of the entity and never again
    /// (Phase 88c).
    pub const REP_INITIAL_ONLY: Self = Self(1 << 8);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl std::ops::BitOr for FieldFlags {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

/// How a float or vector is packed for replication: `bits` per component over
/// `[min, max]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantization {
    pub min: f64,
    pub max: f64,
    pub bits: u32,
}

/// Everything about a property beyond its name, type and offset.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldMeta {
    pub flags: FieldFlags,
    /// Inclusive limits for the inspector (and clamping when set from a scene).
    pub range: Option<(f64, f64)>,
    /// Drag or slider increment in the inspector.
    pub step: Option<f64>,
    pub quantization: Option<Quantization>,
    pub tooltip: Option<String>,
    pub category: Option<String>,
    /// The component function called when the replicated value changes.
    pub notify: Option<String>,
    /// A display name for the inspector (engine types; gameplay properties show their name).
    pub label: Option<String>,
    /// How the inspector shows the value: `"color"` for an RGB vector, `"optional"` for a
    /// zero-or-one element array (engine types).
    pub hint: Option<String>,
}

/// One reflected property of a component or struct type.
#[derive(Debug, Clone, PartialEq)]
pub struct FieldDesc {
    pub name: String,
    pub ty: TypeDesc,
    /// Byte offset from the start of the object.
    pub offset: usize,
    pub meta: FieldMeta,
}

impl FieldDesc {
    /// A property without metadata.
    pub fn new(name: impl Into<String>, ty: TypeDesc, offset: usize) -> Self {
        Self {
            name: name.into(),
            ty,
            offset,
            meta: FieldMeta::default(),
        }
    }
}

/// A property value read from an object.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertyValue {
    Bool(bool),
    I32(i32),
    I64(i64),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Quat([f32; 4]),
    Color([f32; 4]),
    Mat4([f32; 16]),
    String(String),
    /// Entity bits: generation in the high 32 bits, index in the low 32.
    Entity(u64),
    Asset(String),
    Enum(i32),
    Array(Vec<PropertyValue>),
    /// Field values by name, in declaration order.
    Struct(Vec<(String, PropertyValue)>),
}

impl PropertyValue {
    pub const fn kind(&self) -> PropertyType {
        match self {
            Self::Bool(_) => PropertyType::Bool,
            Self::I32(_) => PropertyType::I32,
            Self::I64(_) => PropertyType::I64,
            Self::U32(_) => PropertyType::U32,
            Self::U64(_) => PropertyType::U64,
            Self::F32(_) => PropertyType::F32,
            Self::F64(_) => PropertyType::F64,
            Self::Vec2(_) => PropertyType::Vec2,
            Self::Vec3(_) => PropertyType::Vec3,
            Self::Vec4(_) => PropertyType::Vec4,
            Self::Quat(_) => PropertyType::Quat,
            Self::Color(_) => PropertyType::Color,
            Self::Mat4(_) => PropertyType::Mat4,
            Self::String(_) => PropertyType::String,
            Self::Entity(_) => PropertyType::Entity,
            Self::Asset(_) => PropertyType::Asset,
            Self::Enum(_) => PropertyType::Enum,
            Self::Array(_) => PropertyType::Array,
            Self::Struct(_) => PropertyType::Struct,
        }
    }

    /// Whether the value can be written to a property of type `ty` as a whole: same kind,
    /// a known enum value, every element matching, a fixed array's exact length, and
    /// every struct field existing with a matching value.
    pub fn matches(&self, ty: &TypeDesc) -> bool {
        match (self, ty) {
            (Self::Enum(v), TypeDesc::Enum(desc)) => desc.name_of(*v).is_some(),
            (Self::Array(items), TypeDesc::Array(element)) => {
                items.iter().all(|item| item.matches(element))
            }
            (Self::Array(items), TypeDesc::FixedArray(element, count)) => {
                items.len() == *count && items.iter().all(|item| item.matches(element))
            }
            (Self::Struct(values), TypeDesc::Struct(desc)) => values.iter().all(|(name, value)| {
                desc.fields
                    .iter()
                    .any(|f| &f.name == name && value.matches(&f.ty))
            }),
            (value, ty) => {
                !matches!(
                    ty,
                    TypeDesc::Enum(_) | TypeDesc::Struct(_) | TypeDesc::Array(_)
                ) && !matches!(ty, TypeDesc::FixedArray(..))
                    && value.kind() == ty.kind()
            }
        }
    }

    /// A sensible value to start from for a type: zero, empty, the identity rotation or
    /// matrix, opaque black, an enum's first value (for example for new array elements).
    pub fn default_for(ty: &TypeDesc) -> Self {
        match ty {
            TypeDesc::Bool => Self::Bool(false),
            TypeDesc::I32 => Self::I32(0),
            TypeDesc::I64 => Self::I64(0),
            TypeDesc::U32 => Self::U32(0),
            TypeDesc::U64 => Self::U64(0),
            TypeDesc::F32 => Self::F32(0.0),
            TypeDesc::F64 => Self::F64(0.0),
            TypeDesc::Vec2 => Self::Vec2([0.0; 2]),
            TypeDesc::Vec3 => Self::Vec3([0.0; 3]),
            TypeDesc::Vec4 => Self::Vec4([0.0; 4]),
            TypeDesc::Quat => Self::Quat([0.0, 0.0, 0.0, 1.0]),
            TypeDesc::Color => Self::Color([0.0, 0.0, 0.0, 1.0]),
            TypeDesc::Mat4 => {
                let mut m = [0.0; 16];
                for i in 0..4 {
                    m[i * 5] = 1.0;
                }
                Self::Mat4(m)
            }
            TypeDesc::String => Self::String(String::new()),
            TypeDesc::Entity => Self::Entity(0),
            TypeDesc::Asset => Self::Asset(String::new()),
            TypeDesc::Enum(desc) => Self::Enum(desc.values.first().map_or(0, |(_, v)| *v)),
            TypeDesc::Struct(desc) => Self::Struct(
                desc.fields
                    .iter()
                    .map(|f| (f.name.clone(), Self::default_for(&f.ty)))
                    .collect(),
            ),
            TypeDesc::Array(_) => Self::Array(Vec::new()),
            TypeDesc::FixedArray(element, count) => {
                Self::Array((0..*count).map(|_| Self::default_for(element)).collect())
            }
        }
    }
}

impl fmt::Display for PropertyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn list(f: &mut fmt::Formatter<'_>, values: &[f32]) -> fmt::Result {
            f.write_str("(")?;
            for (i, v) in values.iter().enumerate() {
                if i > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{v}")?;
            }
            f.write_str(")")
        }
        match self {
            Self::Bool(v) => write!(f, "{v}"),
            Self::I32(v) => write!(f, "{v}"),
            Self::I64(v) => write!(f, "{v}"),
            Self::U32(v) => write!(f, "{v}"),
            Self::U64(v) => write!(f, "{v}"),
            Self::F32(v) => write!(f, "{v}"),
            Self::F64(v) => write!(f, "{v}"),
            Self::Vec2(v) => list(f, v),
            Self::Vec3(v) => list(f, v),
            Self::Vec4(v) | Self::Quat(v) | Self::Color(v) => list(f, v),
            Self::Mat4(v) => list(f, v),
            Self::String(s) | Self::Asset(s) => write!(f, "{s:?}"),
            Self::Entity(bits) => write!(f, "entity {}v{}", bits & 0xFFFF_FFFF, bits >> 32),
            Self::Enum(v) => write!(f, "{v}"),
            Self::Array(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Self::Struct(fields) => {
                f.write_str("{")?;
                for (i, (name, value)) in fields.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{name}: {value}")?;
                }
                f.write_str("}")
            }
        }
    }
}
