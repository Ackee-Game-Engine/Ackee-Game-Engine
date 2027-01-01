//! Reflection of Rust types that the engine owns (scene descriptions, runtime components),
//! through the same [`TypeDesc`] and [`PropertyValue`] as gameplay components.
//!
//! Derive [`Reflect`](macro@crate::Reflect) for structs with named fields and for enums of
//! unit variants. Field attributes (`#[reflect(...)]`):
//! - `skip`: not reflected.
//! - `color`: `[f32; 4]` and `[f64; 4]` as colors, `[f32; 3]` as a vector shown as a color.
//! - `asset`: `String` or `Option<String>` as an asset path (empty for `None`).
//! - `label = "..."`, `range(min, max)`, `step = x`, `read_only`, `hidden`: inspector
//!   metadata. Doc comments become tooltips.

use std::sync::Arc;

use crate::{EnumDesc, FieldDesc, FieldFlags, FieldMeta, PropertyValue, TypeDesc, WriteError};

/// A type the engine can describe, read and write as reflected values.
pub trait Reflect {
    fn type_desc() -> TypeDesc
    where
        Self: Sized;

    /// An inspector hint for fields of this type (`"optional"` for `Option`).
    fn hint() -> Option<&'static str>
    where
        Self: Sized,
    {
        None
    }

    fn to_value(&self) -> PropertyValue;

    /// Writes `value` into `self`. Fails, changing nothing, unless the value matches the
    /// type. Struct values may leave fields out.
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError>;
}

fn mismatch(ty: &TypeDesc, value: &PropertyValue) -> WriteError {
    WriteError::TypeMismatch {
        expected: ty.display_name(),
        got: value.kind().name().to_owned(),
    }
}

macro_rules! reflect_scalar {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(
            impl Reflect for $ty {
                fn type_desc() -> TypeDesc {
                    TypeDesc::$variant
                }
                fn to_value(&self) -> PropertyValue {
                    PropertyValue::$variant(*self)
                }
                fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
                    match value {
                        PropertyValue::$variant(v) => {
                            *self = *v;
                            Ok(())
                        }
                        _ => Err(mismatch(&Self::type_desc(), value)),
                    }
                }
            }
        )*
    };
}

reflect_scalar! {
    bool => Bool, i32 => I32, i64 => I64, u32 => U32, u64 => U64, f32 => F32, f64 => F64,
}

macro_rules! reflect_floats {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(
            impl Reflect for $ty {
                fn type_desc() -> TypeDesc {
                    TypeDesc::$variant
                }
                fn to_value(&self) -> PropertyValue {
                    PropertyValue::$variant(*self)
                }
                fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
                    match value {
                        PropertyValue::$variant(v) => {
                            *self = *v;
                            Ok(())
                        }
                        _ => Err(mismatch(&Self::type_desc(), value)),
                    }
                }
            }
        )*
    };
}

reflect_floats! { [f32; 2] => Vec2, [f32; 3] => Vec3, [f32; 4] => Vec4 }

impl Reflect for [f64; 4] {
    fn type_desc() -> TypeDesc {
        TypeDesc::Vec4
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::Vec4(self.map(|v| v as f32))
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::Vec4(v) => {
                *self = v.map(f64::from);
                Ok(())
            }
            _ => Err(mismatch(&Self::type_desc(), value)),
        }
    }
}

impl Reflect for [u32; 2] {
    fn type_desc() -> TypeDesc {
        TypeDesc::FixedArray(Box::new(TypeDesc::U32), 2)
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::Array(self.iter().map(|v| PropertyValue::U32(*v)).collect())
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::Array(items) if value.matches(&Self::type_desc()) => {
                for (slot, item) in self.iter_mut().zip(items) {
                    slot.apply(item)?;
                }
                Ok(())
            }
            _ => Err(mismatch(&Self::type_desc(), value)),
        }
    }
}

/// A place in a world too wide for `f32`.
impl Reflect for [f64; 3] {
    fn type_desc() -> TypeDesc {
        TypeDesc::FixedArray(Box::new(TypeDesc::F64), 3)
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::Array(self.iter().map(|v| PropertyValue::F64(*v)).collect())
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::Array(items) if value.matches(&Self::type_desc()) => {
                for (slot, item) in self.iter_mut().zip(items) {
                    slot.apply(item)?;
                }
                Ok(())
            }
            _ => Err(mismatch(&Self::type_desc(), value)),
        }
    }
}

impl Reflect for String {
    fn type_desc() -> TypeDesc {
        TypeDesc::String
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::String(self.clone())
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::String(s) => {
                self.clone_from(s);
                Ok(())
            }
            _ => Err(mismatch(&Self::type_desc(), value)),
        }
    }
}

impl<T: Reflect + Default + Clone> Reflect for Vec<T> {
    fn type_desc() -> TypeDesc {
        TypeDesc::Array(Box::new(T::type_desc()))
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::Array(self.iter().map(Reflect::to_value).collect())
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        let PropertyValue::Array(items) = value else {
            return Err(mismatch(&Self::type_desc(), value));
        };
        let mut next = self.clone();
        next.resize_with(items.len(), T::default);
        for (slot, item) in next.iter_mut().zip(items) {
            slot.apply(item)?;
        }
        *self = next;
        Ok(())
    }
}

/// `None` is an empty array and `Some(x)` an array of one element.
impl<T: Reflect + Default + Clone> Reflect for Option<T> {
    fn type_desc() -> TypeDesc {
        TypeDesc::Array(Box::new(T::type_desc()))
    }
    fn hint() -> Option<&'static str> {
        Some("optional")
    }
    fn to_value(&self) -> PropertyValue {
        PropertyValue::Array(self.iter().map(Reflect::to_value).collect())
    }
    fn apply(&mut self, value: &PropertyValue) -> Result<(), WriteError> {
        match value {
            PropertyValue::Array(items) if items.is_empty() => {
                *self = None;
                Ok(())
            }
            PropertyValue::Array(items) if items.len() == 1 => {
                let mut inner = self.clone().unwrap_or_default();
                inner.apply(&items[0])?;
                *self = Some(inner);
                Ok(())
            }
            _ => Err(mismatch(&Self::type_desc(), value)),
        }
    }
}

/// How a derived struct presents a field: as its own [`Reflect`] type, or adapted.
pub mod adapt {
    use super::*;

    pub trait FieldAdapter<T> {
        fn type_desc() -> TypeDesc;
        fn hint() -> Option<&'static str>;
        fn to_value(value: &T) -> PropertyValue;
        fn apply(target: &mut T, value: &PropertyValue) -> Result<(), WriteError>;
    }

    /// The field's own reflection.
    #[derive(Debug)]
    pub struct Plain;

    impl<T: Reflect> FieldAdapter<T> for Plain {
        fn type_desc() -> TypeDesc {
            T::type_desc()
        }
        fn hint() -> Option<&'static str> {
            T::hint()
        }
        fn to_value(value: &T) -> PropertyValue {
            value.to_value()
        }
        fn apply(target: &mut T, value: &PropertyValue) -> Result<(), WriteError> {
            target.apply(value)
        }
    }

    /// `#[reflect(color)]`.
    #[derive(Debug)]
    pub struct AsColor;

    impl FieldAdapter<[f32; 4]> for AsColor {
        fn type_desc() -> TypeDesc {
            TypeDesc::Color
        }
        fn hint() -> Option<&'static str> {
            None
        }
        fn to_value(value: &[f32; 4]) -> PropertyValue {
            PropertyValue::Color(*value)
        }
        fn apply(target: &mut [f32; 4], value: &PropertyValue) -> Result<(), WriteError> {
            match value {
                PropertyValue::Color(v) => {
                    *target = *v;
                    Ok(())
                }
                _ => Err(mismatch(&TypeDesc::Color, value)),
            }
        }
    }

    impl FieldAdapter<[f64; 4]> for AsColor {
        fn type_desc() -> TypeDesc {
            TypeDesc::Color
        }
        fn hint() -> Option<&'static str> {
            None
        }
        fn to_value(value: &[f64; 4]) -> PropertyValue {
            PropertyValue::Color(value.map(|v| v as f32))
        }
        fn apply(target: &mut [f64; 4], value: &PropertyValue) -> Result<(), WriteError> {
            match value {
                PropertyValue::Color(v) => {
                    *target = v.map(f64::from);
                    Ok(())
                }
                _ => Err(mismatch(&TypeDesc::Color, value)),
            }
        }
    }

    /// An RGB color is a vector the inspector shows with a color picker.
    impl FieldAdapter<[f32; 3]> for AsColor {
        fn type_desc() -> TypeDesc {
            TypeDesc::Vec3
        }
        fn hint() -> Option<&'static str> {
            Some("color")
        }
        fn to_value(value: &[f32; 3]) -> PropertyValue {
            PropertyValue::Vec3(*value)
        }
        fn apply(target: &mut [f32; 3], value: &PropertyValue) -> Result<(), WriteError> {
            target.apply(value)
        }
    }

    /// `#[reflect(asset)]`.
    #[derive(Debug)]
    pub struct AsAsset;

    impl FieldAdapter<String> for AsAsset {
        fn type_desc() -> TypeDesc {
            TypeDesc::Asset
        }
        fn hint() -> Option<&'static str> {
            None
        }
        fn to_value(value: &String) -> PropertyValue {
            PropertyValue::Asset(value.clone())
        }
        fn apply(target: &mut String, value: &PropertyValue) -> Result<(), WriteError> {
            match value {
                PropertyValue::Asset(s) => {
                    target.clone_from(s);
                    Ok(())
                }
                _ => Err(mismatch(&TypeDesc::Asset, value)),
            }
        }
    }

    /// An empty path means `None`.
    impl FieldAdapter<Option<String>> for AsAsset {
        fn type_desc() -> TypeDesc {
            TypeDesc::Asset
        }
        fn hint() -> Option<&'static str> {
            None
        }
        fn to_value(value: &Option<String>) -> PropertyValue {
            PropertyValue::Asset(value.clone().unwrap_or_default())
        }
        fn apply(target: &mut Option<String>, value: &PropertyValue) -> Result<(), WriteError> {
            match value {
                PropertyValue::Asset(s) => {
                    *target = (!s.is_empty()).then(|| s.clone());
                    Ok(())
                }
                _ => Err(mismatch(&TypeDesc::Asset, value)),
            }
        }
    }
}

/// Helpers for the derive macro.
#[doc(hidden)]
pub mod derive_support {
    use super::*;

    pub fn field(
        name: &str,
        ty: TypeDesc,
        hint: Option<&'static str>,
        meta: FieldMeta,
    ) -> FieldDesc {
        FieldDesc {
            name: name.to_owned(),
            ty,
            offset: 0,
            meta: FieldMeta {
                hint: meta.hint.or(hint.map(str::to_owned)),
                ..meta
            },
        }
    }

    pub fn meta(
        label: Option<&str>,
        tooltip: Option<&str>,
        range: Option<(f64, f64)>,
        step: Option<f64>,
        flags: u32,
    ) -> FieldMeta {
        FieldMeta {
            flags: FieldFlags(flags),
            range,
            step,
            tooltip: tooltip.map(str::to_owned),
            label: label.map(str::to_owned),
            ..FieldMeta::default()
        }
    }

    pub fn struct_desc(name: &str, size: usize, align: usize, fields: Vec<FieldDesc>) -> TypeDesc {
        TypeDesc::Struct(Arc::new(crate::StructDesc {
            name: name.to_owned(),
            size,
            align,
            fields,
        }))
    }

    pub fn enum_desc(name: &str, variants: &[&str]) -> TypeDesc {
        TypeDesc::Enum(Arc::new(EnumDesc {
            name: name.to_owned(),
            values: variants
                .iter()
                .enumerate()
                .map(|(i, v)| ((*v).to_owned(), i as i32))
                .collect(),
        }))
    }

    pub fn mismatch(ty: &TypeDesc, value: &PropertyValue) -> WriteError {
        super::mismatch(ty, value)
    }

    /// The value of field `name` in a struct value, if present.
    pub fn struct_field<'a>(
        fields: &'a [(String, PropertyValue)],
        name: &str,
    ) -> Option<&'a PropertyValue> {
        fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

#[cfg(test)]
mod tests {
    use crate::{PropertyValue, Reflect, TypeDesc};

    /// A kind of thing.
    #[derive(Reflect, Debug, Clone, Copy, PartialEq, Default)]
    enum Kind {
        #[default]
        Small,
        Large,
    }

    #[derive(Reflect, Debug, Clone, PartialEq, Default)]
    struct Item {
        /// How many there are.
        #[reflect(range(0.0, 10.0), label = "Amount")]
        count: u32,
        kind: Kind,
        #[reflect(color)]
        tint: [f32; 4],
        #[reflect(color)]
        glow: [f32; 3],
        #[reflect(asset)]
        texture: Option<String>,
        weight: Option<f32>,
        tags: Vec<String>,
        #[reflect(skip)]
        cache: Vec<u8>,
    }

    #[test]
    fn derived_structs_and_enums_reflect() {
        let TypeDesc::Struct(desc) = Item::type_desc() else {
            panic!("a struct");
        };
        let names: Vec<&str> = desc.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            ["count", "kind", "tint", "glow", "texture", "weight", "tags"]
        );
        let count = &desc.fields[0];
        assert_eq!(count.meta.range, Some((0.0, 10.0)));
        assert_eq!(count.meta.label.as_deref(), Some("Amount"));
        assert_eq!(count.meta.tooltip.as_deref(), Some("How many there are."));
        assert_eq!(desc.fields[1].ty.display_name(), "Kind");
        assert_eq!(desc.fields[2].ty, TypeDesc::Color);
        assert_eq!(desc.fields[3].meta.hint.as_deref(), Some("color"));
        assert_eq!(desc.fields[4].ty, TypeDesc::Asset);
        assert_eq!(desc.fields[5].meta.hint.as_deref(), Some("optional"));

        let mut item = Item {
            count: 3,
            kind: Kind::Large,
            tint: [1.0, 0.5, 0.0, 1.0],
            glow: [0.1, 0.2, 0.3],
            texture: Some("a.png".into()),
            weight: None,
            tags: vec!["x".into()],
            cache: vec![1, 2],
        };
        let value = item.to_value();
        let mut copy = Item::default();
        copy.apply(&value).unwrap();
        assert_eq!(
            Item {
                cache: vec![1, 2],
                ..copy.clone()
            },
            item
        );

        // Partial struct values change only the fields they name.
        item.apply(&PropertyValue::Struct(vec![
            (
                "weight".into(),
                PropertyValue::Array(vec![PropertyValue::F32(2.5)]),
            ),
            ("texture".into(), PropertyValue::Asset(String::new())),
            ("kind".into(), PropertyValue::Enum(0)),
        ]))
        .unwrap();
        assert_eq!(
            (item.weight, item.texture.clone(), item.kind, item.count),
            (Some(2.5), None, Kind::Small, 3)
        );

        // Mismatches change nothing.
        let before = item.clone();
        assert!(
            item.apply(&PropertyValue::Struct(vec![
                ("count".into(), PropertyValue::U32(9)),
                ("kind".into(), PropertyValue::Enum(7)),
            ]))
            .is_err()
        );
        assert!(
            item.apply(&PropertyValue::Struct(vec![(
                "nope".into(),
                PropertyValue::Bool(true)
            )]))
            .is_err()
        );
        assert_eq!(item, before);
    }
}
