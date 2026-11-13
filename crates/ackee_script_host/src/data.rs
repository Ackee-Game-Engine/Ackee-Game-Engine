//! Data components and module resources (Phase 26): plain data a module declares, stored straight
//! in the ECS's archetype columns (or, for a resource, as one value the world holds by id), with
//! no constructor and no destructor.
//!
//! What keeps byte copies sound is the field rule, checked here when a module loads: a data
//! type's fields are numbers, booleans, vectors, quaternions, colours, matrices, enums,
//! entities, structs of those and fixed-size arrays of those. A string, a dynamic array or an
//! asset path owns a heap buffer, which a byte copy would share and two drops would free, so a
//! type that has one is refused, with the field named.

use std::alloc::Layout;

use ackee_ecs::{ComponentId, DynamicResourceId};
use ackee_reflect::{FieldDesc, PropertyValue, TypeDesc};
use ackee_script_api::*;

use crate::types::{ModuleTypes, c_string, table};

/// A data component or module resource as a module declared it.
#[derive(Debug, Clone)]
pub(crate) struct DataDef {
    pub(crate) name: String,
    pub(crate) layout: Layout,
    pub(crate) fields: Vec<FieldDesc>,
    /// `layout.size()` bytes a new value starts as.
    pub(crate) defaults: Vec<u8>,
    pub(crate) flags: u32,
}

/// A loaded data component type.
#[derive(Debug, Clone)]
pub(crate) struct DataType {
    pub(crate) qualified_name: String,
    pub(crate) component_id: ComponentId,
    /// Index of its module in `ScriptHost::modules`.
    pub(crate) module: usize,
    pub(crate) layout: Layout,
    pub(crate) fields: Vec<FieldDesc>,
    pub(crate) defaults: Vec<u8>,
    /// Byte offsets of every entity the value holds (in fields, structs and fixed arrays), for
    /// remapping a command queue's placeholder entities.
    pub(crate) entity_offsets: Vec<usize>,
    /// The ABI minor its module was built against.
    pub(crate) abi_minor: u32,
    /// False once its module was unloaded, or a reload dropped it. The component id stays
    /// registered (the ECS never retires one), ready for the type's return.
    pub(crate) live: bool,
}

/// A loaded module resource.
#[derive(Debug, Clone)]
pub(crate) struct ResourceType {
    pub(crate) qualified_name: String,
    pub(crate) resource_id: DynamicResourceId,
    pub(crate) module: usize,
    pub(crate) layout: Layout,
    pub(crate) fields: Vec<FieldDesc>,
    pub(crate) defaults: Vec<u8>,
    /// `ACKEE_DATA_*` flags: [`ACKEE_DATA_REPLICATED`].
    pub(crate) flags: u32,
    pub(crate) live: bool,
}

/// Why a field cannot be in plain data, or `None` if it can.
pub(crate) fn refusal(ty: &TypeDesc) -> Option<&'static str> {
    match ty {
        TypeDesc::String => Some("a string owns its text on the heap"),
        TypeDesc::Asset => Some("an asset path owns its text on the heap"),
        TypeDesc::Array(_) => Some("a dynamic array owns its elements on the heap"),
        TypeDesc::FixedArray(element, _) => refusal(element),
        TypeDesc::Struct(desc) => desc.fields.iter().find_map(|f| refusal(&f.ty)),
        _ => None,
    }
}

/// The byte offsets of every entity in a value of these fields.
pub(crate) fn entity_offsets(fields: &[FieldDesc]) -> Vec<usize> {
    fn walk(ty: &TypeDesc, at: usize, out: &mut Vec<usize>) {
        match ty {
            TypeDesc::Entity => out.push(at),
            TypeDesc::Struct(desc) => {
                for f in &desc.fields {
                    walk(&f.ty, at + f.offset, out);
                }
            }
            TypeDesc::FixedArray(element, count) => {
                let size = element.size();
                for i in 0..*count {
                    walk(element, at + i * size, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for field in fields {
        walk(&field.ty, field.offset, &mut out);
    }
    out
}

/// Reads a module's data or resource table (ABI 1.52).
///
/// # Safety
/// `infos` must be null or valid for `count` entries of `entry_size` bytes, as documented for
/// [`AckeeDataInfo`].
pub(crate) unsafe fn read_table(
    infos: *const AckeeDataInfo,
    count: u32,
    entry_size: u32,
    types: &mut ModuleTypes,
    what: &str,
) -> Result<Vec<DataDef>, String> {
    if count == 0 || infos.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: caller contract.
    let infos = unsafe { table(infos, count, entry_size as usize) }?;
    let mut out: Vec<DataDef> = Vec::with_capacity(infos.len());
    for info in infos {
        // SAFETY: caller contract.
        let def = unsafe { read_one(&info, types, what) }?;
        if out.iter().any(|d| d.name == def.name) {
            return Err(format!("{what} `{}` is declared twice", def.name));
        }
        out.push(def);
    }
    // As component types: by name, whatever order the module listed them in.
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// # Safety
/// As [`read_table`], for one entry.
unsafe fn read_one(
    info: &AckeeDataInfo,
    types: &mut ModuleTypes,
    what: &str,
) -> Result<DataDef, String> {
    // SAFETY: caller contract.
    let name = unsafe { c_string(info.name) }.ok_or_else(|| format!("a {what} has no name"))?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "{what} name `{name}` must use only letters, digits and `_`"
        ));
    }
    let size = usize::try_from(info.size).map_err(|_| format!("{what} `{name}` is too large"))?;
    let align = usize::try_from(info.align)
        .map_err(|_| format!("{what} `{name}` has an invalid alignment"))?;
    let layout = Layout::from_size_align(size, align).map_err(|_| {
        format!("{what} `{name}` has an invalid layout (size {size}, align {align})")
    })?;
    if !size.is_multiple_of(align) {
        return Err(format!(
            "{what} `{name}` is {size} bytes, which is not a multiple of its alignment {align}"
        ));
    }
    // SAFETY: caller contract.
    let fields = unsafe {
        types.fields(
            info.fields,
            info.field_count,
            info.field_ext,
            info.field_ext_size,
        )
    }
    .map_err(|e| format!("{what} `{name}`: {e}"))?;
    ackee_reflect::validate_fields(&fields, size).map_err(|e| format!("{what} `{name}`: {e}"))?;
    for field in &fields {
        if let Some(why) = refusal(&field.ty) {
            return Err(format!(
                "{what} `{name}`: field `{}` cannot be in plain data ({why}); keep text and \
                 lists in a behaviour",
                field.name
            ));
        }
    }
    let defaults = if info.defaults.is_null() || size == 0 {
        vec![0; size]
    } else {
        // SAFETY: the module's default value is `size` bytes (caller contract).
        unsafe { std::slice::from_raw_parts(info.defaults.cast::<u8>(), size) }.to_vec()
    };
    Ok(DataDef {
        name,
        layout,
        fields,
        defaults,
        flags: info.flags,
    })
}

/// An aligned, owned buffer for one value of a data type, so values can be built and read
/// without assuming a `Vec<u8>`'s alignment.
pub(crate) struct Value {
    words: Vec<u128>,
}

impl Value {
    /// A copy of `bytes`, at least 16-byte aligned (every data type's alignment fits, being
    /// that of plain numbers and vectors).
    pub(crate) fn from_bytes(bytes: &[u8]) -> Self {
        let mut words = vec![0u128; bytes.len().div_ceil(16).max(1)];
        // SAFETY: the words hold at least `bytes.len()` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                words.as_mut_ptr().cast::<u8>(),
                bytes.len(),
            );
        }
        Self { words }
    }

    /// A copy of `size` bytes at `ptr`, which may include padding the module never wrote: they
    /// are copied as they are, never read as numbers.
    ///
    /// # Safety
    /// `ptr` must be valid for reads of `size` bytes.
    pub(crate) unsafe fn copied_from(ptr: *const u8, size: usize) -> Self {
        let mut words = vec![0u128; size.div_ceil(16).max(1)];
        // SAFETY: caller contract; the words hold at least `size` bytes.
        unsafe { std::ptr::copy_nonoverlapping(ptr, words.as_mut_ptr().cast::<u8>(), size) };
        Self { words }
    }

    pub(crate) fn as_ptr(&self) -> *const u8 {
        self.words.as_ptr().cast()
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut u8 {
        self.words.as_mut_ptr().cast()
    }
}

/// Writes into `new` (laid out as `new_fields`, starting as `new_defaults`) every field of `old`
/// (laid out as `old_fields`) that still exists with a compatible type, by name. Returns the
/// names kept, added and dropped. What a hot reload that changed a data type does to each value.
///
/// # Safety
/// `old` must hold a live value of `old_fields`' layout and `new` room for `new_defaults.len()`
/// bytes, aligned for the new type.
pub(crate) unsafe fn migrate(
    old_fields: &[FieldDesc],
    old: *const u8,
    new_fields: &[FieldDesc],
    new_defaults: &[u8],
    new: *mut u8,
) -> Migration {
    // SAFETY: `new` has room for the defaults (caller contract).
    unsafe { std::ptr::copy_nonoverlapping(new_defaults.as_ptr(), new, new_defaults.len()) };
    let mut report = Migration::default();
    for field in new_fields {
        let Some(previous) = old_fields.iter().find(|f| f.name == field.name) else {
            report.added.push(field.name.clone());
            continue;
        };
        // SAFETY: the old field lies within the old value (validated when it loaded).
        let value: PropertyValue =
            unsafe { ackee_reflect::read(&previous.ty, old.add(previous.offset)) };
        if previous.ty == field.ty || value.matches(&field.ty) {
            // SAFETY: the new field lies within the new value; plain data allocates nothing.
            let written = unsafe { ackee_reflect::write(&field.ty, new.add(field.offset), &value) };
            if written.is_ok() {
                report.kept.push(field.name.clone());
                continue;
            }
        }
        report.retyped.push(field.name.clone());
    }
    for field in old_fields {
        if !new_fields.iter().any(|f| f.name == field.name) {
            report.dropped.push(field.name.clone());
        }
    }
    report
}

/// The fields a new layout adds and the ones it drops, by name.
pub(crate) fn field_changes(old: &[FieldDesc], new: &[FieldDesc]) -> (Vec<String>, Vec<String>) {
    let added = new
        .iter()
        .filter(|f| !old.iter().any(|o| o.name == f.name && o.ty == f.ty))
        .map(|f| f.name.clone())
        .collect();
    let dropped = old
        .iter()
        .filter(|o| !new.iter().any(|f| f.name == o.name))
        .map(|o| o.name.clone())
        .collect();
    (added, dropped)
}

/// What [`migrate`] did, by field name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Migration {
    pub(crate) kept: Vec<String>,
    /// New fields, which take their defaults.
    pub(crate) added: Vec<String>,
    /// Fields whose type changed into one the old value does not fit: they take their defaults.
    pub(crate) retyped: Vec<String>,
    pub(crate) dropped: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_reflect::{FieldMeta, StructDesc};
    use std::sync::Arc;

    fn field(name: &str, ty: TypeDesc, offset: usize) -> FieldDesc {
        FieldDesc {
            name: name.into(),
            ty,
            offset,
            meta: FieldMeta::default(),
        }
    }

    #[test]
    fn heap_owning_fields_are_refused_and_plain_ones_pass() {
        assert!(refusal(&TypeDesc::String).is_some());
        assert!(refusal(&TypeDesc::Asset).is_some());
        assert!(refusal(&TypeDesc::Array(Box::new(TypeDesc::F32))).is_some());
        assert!(refusal(&TypeDesc::FixedArray(Box::new(TypeDesc::String), 2)).is_some());
        let nested = TypeDesc::Struct(Arc::new(StructDesc {
            name: "Inner".into(),
            size: 16,
            align: 8,
            fields: vec![field("label", TypeDesc::String, 0)],
        }));
        assert!(
            refusal(&nested).is_some(),
            "a string inside a struct is still a string"
        );
        for ok in [
            TypeDesc::F32,
            TypeDesc::Vec3,
            TypeDesc::Quat,
            TypeDesc::Mat4,
            TypeDesc::Entity,
            TypeDesc::FixedArray(Box::new(TypeDesc::Vec2), 4),
        ] {
            assert!(refusal(&ok).is_none(), "{ok:?}");
        }
    }

    #[test]
    fn entity_offsets_reach_into_structs_and_arrays() {
        let pair = TypeDesc::Struct(Arc::new(StructDesc {
            name: "Pair".into(),
            size: 16,
            align: 4,
            fields: vec![
                field("a", TypeDesc::Entity, 0),
                field("b", TypeDesc::Entity, 8),
            ],
        }));
        let fields = vec![
            field("target", TypeDesc::Entity, 0),
            field("pairs", TypeDesc::FixedArray(Box::new(pair), 2), 8),
        ];
        assert_eq!(entity_offsets(&fields), vec![0, 8, 16, 24, 32]);
    }

    #[test]
    fn a_migration_keeps_fields_by_name_and_defaults_new_ones() {
        // Old: { speed: f32 @0, hp: i32 @4 }. New: { hp: i32 @0, armour: f32 @4, speed: f32 @8 }.
        let old_fields = vec![
            field("speed", TypeDesc::F32, 0),
            field("hp", TypeDesc::I32, 4),
        ];
        let new_fields = vec![
            field("hp", TypeDesc::I32, 0),
            field("armour", TypeDesc::F32, 4),
            field("speed", TypeDesc::F32, 8),
        ];
        let mut old = Value::from_bytes(&[0; 8]);
        // SAFETY: an 8-byte buffer laid out as the old fields.
        unsafe {
            old.as_mut_ptr().cast::<f32>().write(3.5);
            old.as_mut_ptr().add(4).cast::<i32>().write(42);
        }
        let mut defaults = vec![0u8; 12];
        defaults[4..8].copy_from_slice(&1.25f32.to_ne_bytes());
        let mut new = Value::from_bytes(&[0; 12]);
        // SAFETY: both buffers are laid out as their fields.
        let report = unsafe {
            migrate(
                &old_fields,
                old.as_ptr(),
                &new_fields,
                &defaults,
                new.as_mut_ptr(),
            )
        };
        // SAFETY: as above.
        unsafe {
            assert_eq!(new.as_ptr().cast::<i32>().read(), 42);
            assert_eq!(new.as_ptr().add(4).cast::<f32>().read(), 1.25);
            assert_eq!(new.as_ptr().add(8).cast::<f32>().read(), 3.5);
        }
        assert_eq!(report.kept, ["hp", "speed"]);
        assert_eq!(report.added, ["armour"]);
        assert!(report.dropped.is_empty());
    }
}
