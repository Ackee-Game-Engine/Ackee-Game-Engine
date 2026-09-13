//! Runtime type descriptions shared by Rust and C++ gameplay code.
//!
//! A component type describes its reflected properties as a list of
//! [`FieldDesc`]s (name, type, byte offset). The engine uses them to capture
//! property values before a module is hot-reloaded and restore them afterwards;
//! the editor inspector and serialization will use the same data.

use std::fmt;

/// Types a reflected property can have. The numeric values are part of the C ABI.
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
}

impl PropertyType {
    pub const fn size(self) -> usize {
        match self {
            Self::Bool => 1,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::I64 | Self::U64 | Self::F64 => 8,
            Self::Vec3 => 12,
            Self::Quat => 16,
        }
    }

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
            _ => return None,
        })
    }
}

/// One reflected property of a component type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDesc {
    pub name: String,
    pub ty: PropertyType,
    /// Byte offset from the start of the object.
    pub offset: usize,
}

/// A property value read from an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PropertyValue {
    Bool(bool),
    I32(i32),
    I64(i64),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    Vec3([f32; 3]),
    Quat([f32; 4]),
}

impl PropertyValue {
    pub const fn ty(&self) -> PropertyType {
        match self {
            Self::Bool(_) => PropertyType::Bool,
            Self::I32(_) => PropertyType::I32,
            Self::I64(_) => PropertyType::I64,
            Self::U32(_) => PropertyType::U32,
            Self::U64(_) => PropertyType::U64,
            Self::F32(_) => PropertyType::F32,
            Self::F64(_) => PropertyType::F64,
            Self::Vec3(_) => PropertyType::Vec3,
            Self::Quat(_) => PropertyType::Quat,
        }
    }

    /// Reads a value of type `ty` at `ptr`.
    ///
    /// # Safety
    /// `ptr` must be valid for reads of `ty.size()` bytes holding a value of that type.
    pub unsafe fn read(ty: PropertyType, ptr: *const u8) -> Self {
        // SAFETY: the caller guarantees `ptr` holds a value of type `ty`; unaligned
        // reads make no assumption about the offset's alignment.
        unsafe {
            match ty {
                PropertyType::Bool => Self::Bool(ptr.read() != 0),
                PropertyType::I32 => Self::I32(ptr.cast::<i32>().read_unaligned()),
                PropertyType::I64 => Self::I64(ptr.cast::<i64>().read_unaligned()),
                PropertyType::U32 => Self::U32(ptr.cast::<u32>().read_unaligned()),
                PropertyType::U64 => Self::U64(ptr.cast::<u64>().read_unaligned()),
                PropertyType::F32 => Self::F32(ptr.cast::<f32>().read_unaligned()),
                PropertyType::F64 => Self::F64(ptr.cast::<f64>().read_unaligned()),
                PropertyType::Vec3 => Self::Vec3(ptr.cast::<[f32; 3]>().read_unaligned()),
                PropertyType::Quat => Self::Quat(ptr.cast::<[f32; 4]>().read_unaligned()),
            }
        }
    }

    /// Writes the value at `ptr`.
    ///
    /// # Safety
    /// `ptr` must be valid for writes of `self.ty().size()` bytes of a property of that type.
    pub unsafe fn write(&self, ptr: *mut u8) {
        // SAFETY: the caller guarantees `ptr` is a writable property of this type.
        unsafe {
            match *self {
                Self::Bool(v) => ptr.write(u8::from(v)),
                Self::I32(v) => ptr.cast::<i32>().write_unaligned(v),
                Self::I64(v) => ptr.cast::<i64>().write_unaligned(v),
                Self::U32(v) => ptr.cast::<u32>().write_unaligned(v),
                Self::U64(v) => ptr.cast::<u64>().write_unaligned(v),
                Self::F32(v) => ptr.cast::<f32>().write_unaligned(v),
                Self::F64(v) => ptr.cast::<f64>().write_unaligned(v),
                Self::Vec3(v) => ptr.cast::<[f32; 3]>().write_unaligned(v),
                Self::Quat(v) => ptr.cast::<[f32; 4]>().write_unaligned(v),
            }
        }
    }
}

impl fmt::Display for PropertyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(v) => write!(f, "{v}"),
            Self::I32(v) => write!(f, "{v}"),
            Self::I64(v) => write!(f, "{v}"),
            Self::U32(v) => write!(f, "{v}"),
            Self::U64(v) => write!(f, "{v}"),
            Self::F32(v) => write!(f, "{v}"),
            Self::F64(v) => write!(f, "{v}"),
            Self::Vec3([x, y, z]) => write!(f, "({x}, {y}, {z})"),
            Self::Quat([x, y, z, w]) => write!(f, "({x}, {y}, {z}, {w})"),
        }
    }
}

/// Named property values captured from one object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PropertySnapshot {
    pub values: Vec<(String, PropertyValue)>,
}

/// Outcome of [`restore`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoreReport {
    /// Properties copied into the object.
    pub restored: usize,
    /// Captured properties that no longer exist, or changed type.
    pub dropped: usize,
}

/// Reads every field of `object`.
///
/// # Safety
/// `object` must point to a live object whose layout matches `fields`.
pub unsafe fn capture(fields: &[FieldDesc], object: *const u8) -> PropertySnapshot {
    let mut values = Vec::with_capacity(fields.len());
    for field in fields {
        // SAFETY: the caller guarantees every field lies within the object.
        let value = unsafe { PropertyValue::read(field.ty, object.add(field.offset)) };
        values.push((field.name.clone(), value));
    }
    PropertySnapshot { values }
}

/// Writes captured values into `object`, matching fields by name and type.
///
/// # Safety
/// `object` must point to a live object whose layout matches `fields`.
pub unsafe fn restore(
    fields: &[FieldDesc],
    object: *mut u8,
    snapshot: &PropertySnapshot,
) -> RestoreReport {
    let mut report = RestoreReport::default();
    for (name, value) in &snapshot.values {
        match fields
            .iter()
            .find(|f| &f.name == name && f.ty == value.ty())
        {
            Some(field) => {
                // SAFETY: the field lies within the object and has the value's type.
                unsafe { value.write(object.add(field.offset)) };
                report.restored += 1;
            }
            None => report.dropped += 1,
        }
    }
    report
}

/// Checks that fields lie inside an object of `size` bytes and don't overlap.
pub fn validate_fields(fields: &[FieldDesc], size: usize) -> Result<(), String> {
    let mut ranges: Vec<_> = fields
        .iter()
        .map(|f| (f.offset, f.offset + f.ty.size(), &f.name))
        .collect();
    ranges.sort_unstable_by_key(|r| r.0);
    for (start, end, name) in &ranges {
        if *end > size {
            return Err(format!(
                "property `{name}` (bytes {start}..{end}) exceeds object size {size}"
            ));
        }
    }
    for pair in ranges.windows(2) {
        if pair[1].0 < pair[0].1 {
            return Err(format!(
                "properties `{}` and `{}` overlap",
                pair[0].2, pair[1].2
            ));
        }
    }
    let mut names: Vec<_> = fields.iter().map(|f| &f.name).collect();
    names.sort_unstable();
    if let Some(dup) = names.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!("property `{}` is declared twice", dup[0]));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    #[derive(Debug, Default, PartialEq)]
    struct Old {
        speed: f32,
        enabled: bool,
        axis: [f32; 3],
        removed: i64,
    }

    #[repr(C)]
    #[derive(Debug, Default, PartialEq)]
    struct New {
        axis: [f32; 3],
        speed: f32,
        enabled: bool,
        added: u32,
        removed: f64, // type changed
    }

    fn field(name: &str, ty: PropertyType, offset: usize) -> FieldDesc {
        FieldDesc {
            name: name.into(),
            ty,
            offset,
        }
    }

    #[test]
    fn capture_and_restore_across_layout_change() {
        let old_fields = [
            field("speed", PropertyType::F32, std::mem::offset_of!(Old, speed)),
            field(
                "enabled",
                PropertyType::Bool,
                std::mem::offset_of!(Old, enabled),
            ),
            field("axis", PropertyType::Vec3, std::mem::offset_of!(Old, axis)),
            field(
                "removed",
                PropertyType::I64,
                std::mem::offset_of!(Old, removed),
            ),
        ];
        let new_fields = [
            field("axis", PropertyType::Vec3, std::mem::offset_of!(New, axis)),
            field("speed", PropertyType::F32, std::mem::offset_of!(New, speed)),
            field(
                "enabled",
                PropertyType::Bool,
                std::mem::offset_of!(New, enabled),
            ),
            field("added", PropertyType::U32, std::mem::offset_of!(New, added)),
            field(
                "removed",
                PropertyType::F64,
                std::mem::offset_of!(New, removed),
            ),
        ];
        assert_eq!(validate_fields(&old_fields, size_of::<Old>()), Ok(()));
        assert_eq!(validate_fields(&new_fields, size_of::<New>()), Ok(()));

        let old = Old {
            speed: 2.5,
            enabled: true,
            axis: [0.0, 1.0, 0.0],
            removed: 7,
        };
        // SAFETY: `old` matches `old_fields`.
        let snapshot = unsafe { capture(&old_fields, (&raw const old).cast()) };
        let mut new = New {
            added: 99,
            ..Default::default()
        };
        // SAFETY: `new` matches `new_fields`.
        let report = unsafe { restore(&new_fields, (&raw mut new).cast(), &snapshot) };

        assert_eq!(
            report,
            RestoreReport {
                restored: 3,
                dropped: 1
            }
        );
        assert_eq!(
            new,
            New {
                axis: [0.0, 1.0, 0.0],
                speed: 2.5,
                enabled: true,
                added: 99,
                removed: 0.0
            }
        );
    }

    #[test]
    fn validation_rejects_bad_fields() {
        assert!(validate_fields(&[field("x", PropertyType::F64, 4)], 8).is_err());
        assert!(
            validate_fields(
                &[
                    field("a", PropertyType::F32, 0),
                    field("b", PropertyType::F32, 2)
                ],
                8
            )
            .is_err()
        );
        assert!(
            validate_fields(
                &[
                    field("a", PropertyType::F32, 0),
                    field("a", PropertyType::F32, 4)
                ],
                8
            )
            .is_err()
        );
        assert_eq!(PropertyType::from_raw(8), Some(PropertyType::Vec3));
        assert_eq!(PropertyType::from_raw(0), None);
    }
}
