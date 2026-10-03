//! Reading and writing reflected values in memory.

use std::fmt;

use crate::raw::{self, RawArray, RawString};
use crate::{FieldDesc, FieldFlags, PropertyValue, TypeDesc};

/// Why [`fn@write`] refused a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteError {
    /// The value doesn't fit the property's type (including unknown enum values, struct
    /// fields that don't exist, and fixed arrays of the wrong length).
    TypeMismatch { expected: String, got: String },
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TypeMismatch { expected, got } => {
                write!(f, "expected a value of type {expected}, got {got}")
            }
        }
    }
}

impl std::error::Error for WriteError {}

fn mismatch(ty: &TypeDesc, value: &PropertyValue) -> WriteError {
    WriteError::TypeMismatch {
        expected: ty.display_name(),
        got: value.kind().name().to_owned(),
    }
}

/// Reads a value of type `ty` at `ptr`.
///
/// # Safety
/// `ptr` must be valid for reads of `ty.size()` bytes holding a value of that type, with
/// string and array headers pointing at valid buffers.
pub unsafe fn read(ty: &TypeDesc, ptr: *const u8) -> PropertyValue {
    // SAFETY: the caller guarantees `ptr` holds a value of type `ty`; unaligned reads make
    // no assumption about the offset's alignment.
    unsafe {
        let floats = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|i| ptr.add(i * 4).cast::<f32>().read_unaligned())
                .collect()
        };
        match ty {
            TypeDesc::Bool => PropertyValue::Bool(ptr.read() != 0),
            TypeDesc::I32 => PropertyValue::I32(ptr.cast::<i32>().read_unaligned()),
            TypeDesc::I64 => PropertyValue::I64(ptr.cast::<i64>().read_unaligned()),
            TypeDesc::U32 => PropertyValue::U32(ptr.cast::<u32>().read_unaligned()),
            TypeDesc::U64 => PropertyValue::U64(ptr.cast::<u64>().read_unaligned()),
            TypeDesc::F32 => PropertyValue::F32(ptr.cast::<f32>().read_unaligned()),
            TypeDesc::F64 => PropertyValue::F64(ptr.cast::<f64>().read_unaligned()),
            TypeDesc::Vec2 => PropertyValue::Vec2(ptr.cast::<[f32; 2]>().read_unaligned()),
            TypeDesc::Vec3 => PropertyValue::Vec3(ptr.cast::<[f32; 3]>().read_unaligned()),
            TypeDesc::Vec4 => PropertyValue::Vec4(ptr.cast::<[f32; 4]>().read_unaligned()),
            TypeDesc::Quat => PropertyValue::Quat(ptr.cast::<[f32; 4]>().read_unaligned()),
            TypeDesc::Color => PropertyValue::Color(ptr.cast::<[f32; 4]>().read_unaligned()),
            TypeDesc::Mat4 => PropertyValue::Mat4(floats(16).try_into().expect("sixteen floats")),
            TypeDesc::String | TypeDesc::Asset => {
                let header = ptr.cast::<RawString>().read_unaligned();
                let text = String::from_utf8_lossy(header.bytes()).into_owned();
                if matches!(ty, TypeDesc::Asset) {
                    PropertyValue::Asset(text)
                } else {
                    PropertyValue::String(text)
                }
            }
            TypeDesc::Entity => {
                let index = ptr.cast::<u32>().read_unaligned();
                let generation = ptr.add(4).cast::<u32>().read_unaligned();
                PropertyValue::Entity((u64::from(generation) << 32) | u64::from(index))
            }
            TypeDesc::Enum(_) => PropertyValue::Enum(ptr.cast::<i32>().read_unaligned()),
            TypeDesc::Struct(desc) => PropertyValue::Struct(
                desc.fields
                    .iter()
                    .map(|f| (f.name.clone(), read(&f.ty, ptr.add(f.offset))))
                    .collect(),
            ),
            TypeDesc::Array(element) => {
                let header = ptr.cast::<RawArray>().read_unaligned();
                let size = element.size();
                PropertyValue::Array(
                    (0..header.length as usize)
                        .map(|i| read(element, header.data.add(i * size)))
                        .collect(),
                )
            }
            TypeDesc::FixedArray(element, count) => {
                let size = element.size();
                PropertyValue::Array(
                    (0..*count)
                        .map(|i| read(element, ptr.add(i * size)))
                        .collect(),
                )
            }
        }
    }
}

/// Writes `value` into a property of type `ty` at `ptr`, replacing strings and arrays
/// (whose old buffers are freed). Fails without changing anything unless
/// [`PropertyValue::matches`] the type.
///
/// # Safety
/// `ptr` must be valid for reads and writes of `ty.size()` bytes holding a value of that
/// type, with string and array headers pointing at buffers from [`raw`].
pub unsafe fn write(ty: &TypeDesc, ptr: *mut u8, value: &PropertyValue) -> Result<(), WriteError> {
    if !value.matches(ty) {
        return Err(mismatch(ty, value));
    }
    // SAFETY: forwarded; the value matches the type.
    unsafe { write_unchecked(ty, ptr, value) };
    Ok(())
}

/// # Safety
/// As for [`write`], and `value` must match `ty`.
unsafe fn write_unchecked(ty: &TypeDesc, ptr: *mut u8, value: &PropertyValue) {
    // SAFETY: caller contract.
    unsafe {
        match (ty, value) {
            (TypeDesc::Bool, PropertyValue::Bool(v)) => ptr.write(u8::from(*v)),
            (TypeDesc::I32, PropertyValue::I32(v))
            | (TypeDesc::Enum(_), PropertyValue::Enum(v)) => ptr.cast::<i32>().write_unaligned(*v),
            (TypeDesc::I64, PropertyValue::I64(v)) => ptr.cast::<i64>().write_unaligned(*v),
            (TypeDesc::U32, PropertyValue::U32(v)) => ptr.cast::<u32>().write_unaligned(*v),
            (TypeDesc::U64, PropertyValue::U64(v)) => ptr.cast::<u64>().write_unaligned(*v),
            (TypeDesc::F32, PropertyValue::F32(v)) => ptr.cast::<f32>().write_unaligned(*v),
            (TypeDesc::F64, PropertyValue::F64(v)) => ptr.cast::<f64>().write_unaligned(*v),
            (TypeDesc::Vec2, PropertyValue::Vec2(v)) => ptr.cast::<[f32; 2]>().write_unaligned(*v),
            (TypeDesc::Vec3, PropertyValue::Vec3(v)) => ptr.cast::<[f32; 3]>().write_unaligned(*v),
            (TypeDesc::Vec4, PropertyValue::Vec4(v))
            | (TypeDesc::Quat, PropertyValue::Quat(v))
            | (TypeDesc::Color, PropertyValue::Color(v)) => {
                ptr.cast::<[f32; 4]>().write_unaligned(*v)
            }
            (TypeDesc::Mat4, PropertyValue::Mat4(v)) => {
                for (i, x) in v.iter().enumerate() {
                    ptr.add(i * 4).cast::<f32>().write_unaligned(*x);
                }
            }
            (TypeDesc::String, PropertyValue::String(s))
            | (TypeDesc::Asset, PropertyValue::Asset(s)) => {
                let mut header = ptr.cast::<RawString>().read_unaligned();
                raw::string_assign(&mut header, s.as_bytes());
                ptr.cast::<RawString>().write_unaligned(header);
            }
            (TypeDesc::Entity, PropertyValue::Entity(bits)) => {
                ptr.cast::<u32>().write_unaligned(*bits as u32);
                ptr.add(4)
                    .cast::<u32>()
                    .write_unaligned((*bits >> 32) as u32);
            }
            (TypeDesc::Struct(desc), PropertyValue::Struct(values)) => {
                for (name, v) in values {
                    let field = desc
                        .fields
                        .iter()
                        .find(|f| &f.name == name)
                        .expect("matched");
                    write_unchecked(&field.ty, ptr.add(field.offset), v);
                }
            }
            (TypeDesc::Array(element), PropertyValue::Array(items)) => {
                let mut header = ptr.cast::<RawArray>().read_unaligned();
                let (size, align) = (element.size(), element.align());
                // Existing elements are released and zeroed, so every element starts
                // from the same all-zero state as a freshly grown one.
                if element.owns_memory() {
                    for i in 0..header.length as usize {
                        release(element, header.data.add(i * size));
                    }
                }
                if size > 0 && header.length > 0 {
                    std::ptr::write_bytes(header.data, 0, header.length as usize * size);
                }
                let length = u32::try_from(items.len()).unwrap_or(u32::MAX);
                if raw::array_resize(&mut header, size, align, length) {
                    for (i, item) in items.iter().enumerate().take(length as usize) {
                        write_unchecked(element, header.data.add(i * size), item);
                    }
                }
                ptr.cast::<RawArray>().write_unaligned(header);
            }
            (TypeDesc::FixedArray(element, _), PropertyValue::Array(items)) => {
                let size = element.size();
                for (i, item) in items.iter().enumerate() {
                    write_unchecked(element, ptr.add(i * size), item);
                }
            }
            _ => unreachable!("the value matches the type"),
        }
    }
}

/// Frees the strings and arrays inside a value in place, leaving them empty.
///
/// # Safety
/// As for [`fn@write`].
pub unsafe fn release(ty: &TypeDesc, ptr: *mut u8) {
    if !ty.owns_memory() {
        return;
    }
    // SAFETY: caller contract.
    unsafe {
        match ty {
            TypeDesc::String | TypeDesc::Asset => {
                let mut header = ptr.cast::<RawString>().read_unaligned();
                raw::string_release(&mut header);
                ptr.cast::<RawString>().write_unaligned(header);
            }
            TypeDesc::Array(element) => {
                let mut header = ptr.cast::<RawArray>().read_unaligned();
                let size = element.size();
                for i in 0..header.length as usize {
                    release(element, header.data.add(i * size));
                }
                raw::array_release(&mut header, size, element.align());
                ptr.cast::<RawArray>().write_unaligned(header);
            }
            TypeDesc::Struct(desc) => {
                for field in &desc.fields {
                    release(&field.ty, ptr.add(field.offset));
                }
            }
            TypeDesc::FixedArray(element, count) => {
                for i in 0..*count {
                    release(element, ptr.add(i * element.size()));
                }
            }
            _ => {}
        }
    }
}

/// Writes the parts of `value` that fit `ty`: struct fields by name (recursively), and
/// otherwise the whole value if it matches. Returns whether anything was written.
///
/// # Safety
/// As for [`write`].
unsafe fn write_compatible(ty: &TypeDesc, ptr: *mut u8, value: &PropertyValue) -> bool {
    if value.matches(ty) {
        // SAFETY: forwarded; the value matches.
        unsafe { write_unchecked(ty, ptr, value) };
        return true;
    }
    match (ty, value) {
        (TypeDesc::Struct(desc), PropertyValue::Struct(values)) => {
            let mut any = false;
            for (name, v) in values {
                if let Some(field) = desc.fields.iter().find(|f| &f.name == name) {
                    // SAFETY: the field lies within the struct.
                    any |= unsafe { write_compatible(&field.ty, ptr.add(field.offset), v) };
                }
            }
            any
        }
        _ => false,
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
    /// Properties copied into the object (a struct counts once, even if only some of its
    /// fields still fit).
    pub restored: usize,
    /// Captured properties that no longer exist, or changed type.
    pub dropped: usize,
}

/// Reads every field of `object` except transient ones.
///
/// # Safety
/// `object` must point to a live object whose layout matches `fields`.
pub unsafe fn capture(fields: &[FieldDesc], object: *const u8) -> PropertySnapshot {
    let values = fields
        .iter()
        .filter(|f| !f.meta.flags.contains(FieldFlags::TRANSIENT))
        // SAFETY: the caller guarantees every field lies within the object.
        .map(|f| (f.name.clone(), unsafe { read(&f.ty, object.add(f.offset)) }))
        .collect();
    PropertySnapshot { values }
}

/// Writes captured values into `object`, matching fields by name and type. Structs whose
/// fields changed keep the fields that still fit.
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
        let written = fields
            .iter()
            .find(|f| &f.name == name && !f.meta.flags.contains(FieldFlags::TRANSIENT))
            // SAFETY: the field lies within the object.
            .is_some_and(|field| unsafe {
                write_compatible(&field.ty, object.add(field.offset), value)
            });
        if written {
            report.restored += 1;
        } else {
            report.dropped += 1;
        }
    }
    report
}

/// Checks that fields lie inside an object of `size` bytes, don't overlap, have unique
/// names, and (for structs, recursively) that nested types are consistent too.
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
    for field in fields {
        validate_type(&field.ty).map_err(|e| format!("property `{}`: {e}", field.name))?;
    }
    Ok(())
}

fn validate_type(ty: &TypeDesc) -> Result<(), String> {
    match ty {
        TypeDesc::Struct(desc) => validate_fields(&desc.fields, desc.size)
            .map_err(|e| format!("struct `{}`: {e}", desc.name)),
        TypeDesc::Array(element) | TypeDesc::FixedArray(element, _) => {
            if matches!(**element, TypeDesc::Array(_) | TypeDesc::FixedArray(..)) {
                return Err("arrays of arrays are not supported".into());
            }
            validate_type(element)
        }
        TypeDesc::Enum(desc) if desc.values.is_empty() => {
            Err(format!("enum `{}` has no values", desc.name))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{EnumDesc, FieldMeta, StructDesc};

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

    fn field(name: &str, ty: TypeDesc, offset: usize) -> FieldDesc {
        FieldDesc::new(name, ty, offset)
    }

    #[test]
    fn capture_and_restore_across_layout_change() {
        use std::mem::offset_of;
        let old_fields = [
            field("speed", TypeDesc::F32, offset_of!(Old, speed)),
            field("enabled", TypeDesc::Bool, offset_of!(Old, enabled)),
            field("axis", TypeDesc::Vec3, offset_of!(Old, axis)),
            field("removed", TypeDesc::I64, offset_of!(Old, removed)),
        ];
        let new_fields = [
            field("axis", TypeDesc::Vec3, offset_of!(New, axis)),
            field("speed", TypeDesc::F32, offset_of!(New, speed)),
            field("enabled", TypeDesc::Bool, offset_of!(New, enabled)),
            field("added", TypeDesc::U32, offset_of!(New, added)),
            field("removed", TypeDesc::F64, offset_of!(New, removed)),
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

    /// An object laid out like a module component using every kind of value.
    #[repr(C)]
    struct Rich {
        name: RawString,
        tags: RawArray,
        mode: i32,
        target: [u32; 2],
        stats: Stats,
        points: RawArray,
        corners: [f32; 4],
        color: [f32; 4],
        transient: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Stats {
        label: RawString,
        health: f32,
        level: i32,
    }

    fn rich_fields() -> Vec<FieldDesc> {
        use std::mem::offset_of;
        let mode = Arc::new(EnumDesc {
            name: "Mode".into(),
            values: vec![("Idle".into(), 0), ("Run".into(), 5)],
        });
        let stats = Arc::new(StructDesc {
            name: "Stats".into(),
            size: size_of::<Stats>(),
            align: align_of::<Stats>(),
            fields: vec![
                field("label", TypeDesc::String, offset_of!(Stats, label)),
                field("health", TypeDesc::F32, offset_of!(Stats, health)),
                field("level", TypeDesc::I32, offset_of!(Stats, level)),
            ],
        });
        vec![
            field("name", TypeDesc::String, offset_of!(Rich, name)),
            field(
                "tags",
                TypeDesc::Array(Box::new(TypeDesc::String)),
                offset_of!(Rich, tags),
            ),
            field("mode", TypeDesc::Enum(mode), offset_of!(Rich, mode)),
            field("target", TypeDesc::Entity, offset_of!(Rich, target)),
            field(
                "stats",
                TypeDesc::Struct(stats.clone()),
                offset_of!(Rich, stats),
            ),
            field(
                "points",
                TypeDesc::Array(Box::new(TypeDesc::Struct(stats))),
                offset_of!(Rich, points),
            ),
            field(
                "corners",
                TypeDesc::FixedArray(Box::new(TypeDesc::F32), 4),
                offset_of!(Rich, corners),
            ),
            field("color", TypeDesc::Color, offset_of!(Rich, color)),
            FieldDesc {
                meta: FieldMeta {
                    flags: FieldFlags::TRANSIENT,
                    ..Default::default()
                },
                ..field("transient", TypeDesc::U32, offset_of!(Rich, transient))
            },
        ]
    }

    fn zeroed_rich() -> Box<Rich> {
        // SAFETY: all-zero bytes are a valid `Rich` (empty strings and arrays).
        Box::new(unsafe { std::mem::zeroed() })
    }

    fn value(fields: &[FieldDesc], object: &Rich, name: &str) -> PropertyValue {
        let f = fields.iter().find(|f| f.name == name).unwrap();
        // SAFETY: `object` matches `fields`.
        unsafe { read(&f.ty, (&raw const *object).cast::<u8>().add(f.offset)) }
    }

    fn set(
        fields: &[FieldDesc],
        object: &mut Rich,
        name: &str,
        v: PropertyValue,
    ) -> Result<(), WriteError> {
        let f = fields.iter().find(|f| f.name == name).unwrap();
        // SAFETY: `object` matches `fields` and owns only buffers from `raw`.
        unsafe { write(&f.ty, (&raw mut *object).cast::<u8>().add(f.offset), &v) }
    }

    fn free(fields: &[FieldDesc], object: &mut Rich) {
        for f in fields {
            // SAFETY: as above.
            unsafe { release(&f.ty, (&raw mut *object).cast::<u8>().add(f.offset)) };
        }
    }

    #[test]
    fn strings_arrays_enums_and_structs_round_trip() {
        let fields = rich_fields();
        assert_eq!(validate_fields(&fields, size_of::<Rich>()), Ok(()));
        let mut object = zeroed_rich();
        let s = |t: &str| PropertyValue::String(t.into());
        let stats = |label: &str, health: f32| {
            PropertyValue::Struct(vec![
                ("label".into(), s(label)),
                ("health".into(), PropertyValue::F32(health)),
                ("level".into(), PropertyValue::I32(3)),
            ])
        };

        set(&fields, &mut object, "name", s("Ackee")).unwrap();
        set(
            &fields,
            &mut object,
            "tags",
            PropertyValue::Array(vec![s("a"), s("bb"), s("")]),
        )
        .unwrap();
        set(&fields, &mut object, "mode", PropertyValue::Enum(5)).unwrap();
        set(
            &fields,
            &mut object,
            "target",
            PropertyValue::Entity((7 << 32) | 42),
        )
        .unwrap();
        set(&fields, &mut object, "stats", stats("hero", 80.0)).unwrap();
        set(
            &fields,
            &mut object,
            "points",
            PropertyValue::Array(vec![stats("p1", 1.0), stats("p2", 2.0)]),
        )
        .unwrap();
        set(
            &fields,
            &mut object,
            "corners",
            PropertyValue::Array(vec![PropertyValue::F32(1.0); 4]),
        )
        .unwrap();

        assert_eq!(value(&fields, &object, "name"), s("Ackee"));
        assert_eq!(object.target, [42, 7]);
        assert_eq!(
            value(&fields, &object, "tags"),
            PropertyValue::Array(vec![s("a"), s("bb"), s("")])
        );
        assert_eq!(value(&fields, &object, "stats"), stats("hero", 80.0));
        assert_eq!(
            value(&fields, &object, "points"),
            PropertyValue::Array(vec![stats("p1", 1.0), stats("p2", 2.0)])
        );

        // Shrinking an array of structs frees the strings of the dropped elements.
        set(
            &fields,
            &mut object,
            "points",
            PropertyValue::Array(vec![stats("only", 9.0)]),
        )
        .unwrap();
        assert_eq!(object.points.length, 1);

        // Mismatches change nothing.
        assert!(
            set(&fields, &mut object, "mode", PropertyValue::Enum(3)).is_err(),
            "not a Mode value"
        );
        assert!(
            set(
                &fields,
                &mut object,
                "corners",
                PropertyValue::Array(vec![PropertyValue::F32(1.0); 3])
            )
            .is_err()
        );
        assert!(
            set(
                &fields,
                &mut object,
                "tags",
                PropertyValue::Array(vec![PropertyValue::I32(1)])
            )
            .is_err()
        );
        assert!(
            set(
                &fields,
                &mut object,
                "stats",
                PropertyValue::Struct(vec![("nope".into(), PropertyValue::Bool(true))])
            )
            .is_err()
        );
        assert_eq!(value(&fields, &object, "mode"), PropertyValue::Enum(5));
        assert_eq!(
            value(&fields, &object, "tags"),
            PropertyValue::Array(vec![s("a"), s("bb"), s("")])
        );

        // Capture skips transient fields; restoring into a fresh object copies everything.
        object.transient = 5;
        // SAFETY: `object` matches `fields`.
        let snapshot = unsafe { capture(&fields, (&raw const *object).cast()) };
        assert!(snapshot.values.iter().all(|(n, _)| n != "transient"));
        let mut copy = zeroed_rich();
        // SAFETY: `copy` matches `fields`.
        let report = unsafe { restore(&fields, (&raw mut *copy).cast(), &snapshot) };
        assert_eq!(report.restored, fields.len() - 1);
        assert_eq!(copy.transient, 0);
        for f in fields.iter().filter(|f| f.name != "transient") {
            assert_eq!(
                value(&fields, &copy, &f.name),
                value(&fields, &object, &f.name),
                "{}",
                f.name
            );
        }

        // A struct whose layout changed keeps the fields that still fit.
        let mut changed = rich_fields();
        if let TypeDesc::Struct(desc) = &mut changed[4].ty {
            let desc = Arc::make_mut(desc);
            desc.fields.retain(|f| f.name != "level");
            desc.fields.push(field(
                "level",
                TypeDesc::F32,
                std::mem::offset_of!(Stats, level),
            ));
        }
        let mut third = zeroed_rich();
        // SAFETY: `third` matches `changed` (same layout, `level` read as f32).
        let report = unsafe { restore(&changed, (&raw mut *third).cast(), &snapshot) };
        assert_eq!(report.dropped, 0);
        assert_eq!(
            value(&changed, &third, "stats"),
            PropertyValue::Struct(vec![
                ("label".into(), s("hero")),
                ("health".into(), PropertyValue::F32(80.0)),
                ("level".into(), PropertyValue::F32(0.0)),
            ])
        );

        free(&fields, &mut object);
        free(&fields, &mut copy);
        free(&changed, &mut third);
        assert_eq!(object.name, RawString::EMPTY);
        assert_eq!(object.points, RawArray::EMPTY);
    }

    #[test]
    fn validation_rejects_bad_fields() {
        assert!(validate_fields(&[field("x", TypeDesc::F64, 4)], 8).is_err());
        assert!(
            validate_fields(
                &[field("a", TypeDesc::F32, 0), field("b", TypeDesc::F32, 2)],
                8
            )
            .is_err()
        );
        assert!(
            validate_fields(
                &[field("a", TypeDesc::F32, 0), field("a", TypeDesc::F32, 4)],
                8
            )
            .is_err()
        );
        let nested = TypeDesc::Array(Box::new(TypeDesc::Array(Box::new(TypeDesc::I32))));
        assert!(validate_fields(&[field("n", nested, 0)], 16).is_err());
        let bad_struct = TypeDesc::Struct(Arc::new(StructDesc {
            name: "S".into(),
            size: 4,
            align: 4,
            fields: vec![field("wide", TypeDesc::F64, 0)],
        }));
        assert!(validate_fields(&[field("s", bad_struct, 0)], 16).is_err());
        assert_eq!(
            crate::PropertyType::from_raw(8),
            Some(crate::PropertyType::Vec3)
        );
        assert_eq!(
            crate::PropertyType::from_raw(20),
            Some(crate::PropertyType::FixedArray)
        );
        assert_eq!(crate::PropertyType::from_raw(0), None);
    }
}
