//! Turning a module's reflection tables (fields, field extensions, enums, structs,
//! functions, events) into `ackee_reflect` descriptions.

use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::sync::Arc;

use ackee_reflect::{
    EnumDesc, EventDesc, FieldDesc, FieldFlags, FieldMeta, FunctionDesc, FunctionFlags, ParamDesc,
    PropertyType, Quantization, StructDesc, TypeDesc,
};
use ackee_script_api::*;

/// Copies a struct a module built with a possibly different (older or newer) size:
/// fields beyond `available` bytes read as zero, and bytes beyond ours are ignored.
///
/// # Safety
/// `ptr` must be valid for reads of `available` bytes, and all-zero bytes must be a valid
/// `T`.
pub(crate) unsafe fn read_prefix<T: Copy>(ptr: *const u8, available: usize) -> T {
    let mut out = std::mem::MaybeUninit::<T>::zeroed();
    // SAFETY: caller contract; at most `size_of::<T>()` bytes are copied.
    unsafe {
        std::ptr::copy_nonoverlapping(
            ptr,
            out.as_mut_ptr().cast::<u8>(),
            available.min(size_of::<T>()),
        );
        out.assume_init()
    }
}

/// # Safety
/// `ptr` must be null or a valid NUL-terminated string.
pub(crate) unsafe fn c_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: caller contract.
    let s = unsafe { CStr::from_ptr(ptr) }.to_str().ok()?;
    (!s.is_empty()).then(|| s.to_owned())
}

/// # Safety
/// `ptr` must be null or valid for `count` entries of `entry_size` bytes.
pub(crate) unsafe fn table<T: Copy>(
    ptr: *const T,
    count: u32,
    entry_size: usize,
) -> Result<Vec<T>, String> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if ptr.is_null() {
        return Err(format!("a table of {count} entries is null"));
    }
    if entry_size == 0 {
        return Err("a table has a zero entry size".into());
    }
    Ok((0..count as usize)
        // SAFETY: caller contract; entries are read up to their recorded size.
        .map(|i| unsafe { read_prefix::<T>(ptr.cast::<u8>().add(i * entry_size), entry_size) })
        .collect())
}

/// Enums and structs declared by a module, resolved on demand.
pub(crate) struct ModuleTypes {
    enums: HashMap<String, Arc<EnumDesc>>,
    raw_structs: HashMap<String, AckeeStructInfo>,
    structs: HashMap<String, Arc<StructDesc>>,
    resolving: Vec<String>,
}

impl ModuleTypes {
    /// # Safety
    /// `ext` must be the module's extension struct, valid as documented, with its
    /// `struct_size` already accounted for (fields past it zeroed).
    pub(crate) unsafe fn read(ext: &AckeeModuleExt) -> Result<Self, String> {
        let mut types = Self {
            enums: HashMap::new(),
            raw_structs: HashMap::new(),
            structs: HashMap::new(),
            resolving: Vec::new(),
        };
        // SAFETY: forwarded.
        let enums = unsafe { table(ext.enums, ext.enum_count, ext.enum_info_size as usize) }?;
        for info in enums {
            // SAFETY: forwarded.
            let name = unsafe { c_string(info.name) }.ok_or("an enum has no name")?;
            let values = if info.value_count == 0 {
                Vec::new()
            } else if info.values.is_null() {
                return Err(format!("enum `{name}` has a null value list"));
            } else {
                // SAFETY: `value_count` entries (caller contract).
                unsafe { std::slice::from_raw_parts(info.values, info.value_count as usize) }
                    .iter()
                    .map(|v| {
                        // SAFETY: forwarded.
                        let label = unsafe { c_string(v.name) }
                            .ok_or_else(|| format!("enum `{name}` has an unnamed value"))?;
                        Ok((label, v.value))
                    })
                    .collect::<Result<Vec<_>, String>>()?
            };
            if values.is_empty() {
                return Err(format!("enum `{name}` has no values"));
            }
            let desc = Arc::new(EnumDesc {
                name: name.clone(),
                values,
            });
            if types.enums.insert(name.clone(), desc).is_some() {
                return Err(format!("enum `{name}` is declared twice"));
            }
        }
        // SAFETY: forwarded.
        let structs =
            unsafe { table(ext.structs, ext.struct_count, ext.struct_info_size as usize) }?;
        for info in structs {
            // SAFETY: forwarded.
            let name = unsafe { c_string(info.name) }.ok_or("a struct has no name")?;
            if types.raw_structs.insert(name.clone(), info).is_some() {
                return Err(format!("struct `{name}` is declared twice"));
            }
        }
        Ok(types)
    }

    pub(crate) fn empty() -> Self {
        Self {
            enums: HashMap::new(),
            raw_structs: HashMap::new(),
            structs: HashMap::new(),
            resolving: Vec::new(),
        }
    }

    fn enum_named(&self, name: Option<&str>) -> Result<Arc<EnumDesc>, String> {
        let name = name.ok_or("an enum value doesn't name its enum")?;
        self.enums
            .get(name)
            .cloned()
            .ok_or_else(|| format!("enum `{name}` is not declared"))
    }

    fn struct_named(&mut self, name: Option<&str>) -> Result<Arc<StructDesc>, String> {
        let name = name.ok_or("a struct value doesn't name its struct")?;
        if let Some(desc) = self.structs.get(name) {
            return Ok(desc.clone());
        }
        if self.resolving.iter().any(|n| n == name) {
            return Err(format!("struct `{name}` contains itself"));
        }
        let info = *self
            .raw_structs
            .get(name)
            .ok_or_else(|| format!("struct `{name}` is not declared"))?;
        self.resolving.push(name.to_owned());
        // SAFETY: the struct info came from the module's tables (see `read`).
        let fields = unsafe {
            self.fields(
                info.fields,
                info.field_count,
                info.field_ext,
                info.field_ext_size,
            )
        };
        self.resolving.pop();
        let fields = fields.map_err(|e| format!("struct `{name}`: {e}"))?;
        let size =
            usize::try_from(info.size).map_err(|_| format!("struct `{name}` is too large"))?;
        let align = usize::try_from(info.align).unwrap_or(0);
        if !align.is_power_of_two() || align > 16 {
            return Err(format!(
                "struct `{name}` has an unsupported alignment ({align}; at most 16)"
            ));
        }
        let desc = Arc::new(StructDesc {
            name: name.to_owned(),
            size,
            align,
            fields,
        });
        ackee_reflect::validate_fields(&desc.fields, size)
            .map_err(|e| format!("struct `{name}`: {e}"))?;
        self.structs.insert(name.to_owned(), desc.clone());
        Ok(desc)
    }

    /// The type of an element, parameter or simple property of kind `raw`.
    fn value_type(&mut self, raw: u32, type_name: Option<&str>) -> Result<TypeDesc, String> {
        let kind = PropertyType::from_raw(raw).ok_or_else(|| format!("unknown type id {raw}"))?;
        if let Some(simple) = TypeDesc::simple(kind) {
            return Ok(simple);
        }
        match kind {
            PropertyType::Enum => Ok(TypeDesc::Enum(self.enum_named(type_name)?)),
            PropertyType::Struct => Ok(TypeDesc::Struct(self.struct_named(type_name)?)),
            _ => Err(format!("{kind} can't be used here")),
        }
    }

    /// # Safety
    /// `fields` must be valid for `count` entries and `exts` null or valid for `count`
    /// entries of `ext_size` bytes.
    pub(crate) unsafe fn fields(
        &mut self,
        fields: *const AckeeFieldInfo,
        count: u32,
        exts: *const AckeeFieldExt,
        ext_size: u32,
    ) -> Result<Vec<FieldDesc>, String> {
        if count > 0 && fields.is_null() {
            return Err("the field list is null".into());
        }
        let raw_fields = if count == 0 {
            &[][..]
        } else {
            // SAFETY: caller contract.
            unsafe { std::slice::from_raw_parts(fields, count as usize) }
        };
        let exts: Vec<Option<AckeeFieldExt>> = if exts.is_null() {
            vec![None; raw_fields.len()]
        } else {
            // SAFETY: caller contract.
            unsafe { table(exts, count, ext_size as usize) }?
                .into_iter()
                .map(Some)
                .collect()
        };
        let mut out = Vec::with_capacity(raw_fields.len());
        for (field, ext) in raw_fields.iter().zip(exts) {
            // SAFETY: caller contract.
            let name = unsafe { c_string(field.name) }.ok_or("a property has no name")?;
            let described = self
                // SAFETY: the extension's strings are valid (caller contract).
                .field(field, ext.as_ref())
                .map_err(|e| format!("property `{name}`: {e}"))?;
            let (ty, meta) = described;
            out.push(FieldDesc {
                name,
                ty,
                offset: field.offset as usize,
                meta,
            });
        }
        Ok(out)
    }

    fn field(
        &mut self,
        field: &AckeeFieldInfo,
        ext: Option<&AckeeFieldExt>,
    ) -> Result<(TypeDesc, FieldMeta), String> {
        let kind = PropertyType::from_raw(field.type_)
            .ok_or_else(|| format!("unknown type id {}", field.type_))?;
        // SAFETY: extension strings are null or valid (module contract).
        let type_name = ext.and_then(|e| unsafe { c_string(e.type_name) });
        let ty = match kind {
            PropertyType::Array | PropertyType::FixedArray => {
                let ext = ext.ok_or("arrays need field extension data")?;
                let element_kind = PropertyType::from_raw(ext.element_type)
                    .ok_or_else(|| format!("unknown element type id {}", ext.element_type))?;
                if matches!(element_kind, PropertyType::Array | PropertyType::FixedArray) {
                    return Err("arrays of arrays are not supported".into());
                }
                let element = Box::new(self.value_type(ext.element_type, type_name.as_deref())?);
                if kind == PropertyType::Array {
                    TypeDesc::Array(element)
                } else if ext.array_length == 0 {
                    return Err("a fixed array needs a length".into());
                } else {
                    TypeDesc::FixedArray(element, ext.array_length as usize)
                }
            }
            _ => self.value_type(field.type_, type_name.as_deref())?,
        };
        let meta = ext.map(field_meta).unwrap_or_default();
        Ok((ty, meta))
    }

    /// # Safety
    /// The tables must be valid as documented for [`AckeeComponentExt`].
    pub(crate) unsafe fn functions(
        &mut self,
        functions: *const AckeeFunctionInfo,
        count: u32,
        entry_size: u32,
    ) -> Result<Vec<(FunctionDesc, AckeeInvokeFn)>, String> {
        // SAFETY: forwarded.
        let infos = unsafe { table(functions, count, entry_size as usize) }?;
        let mut out: Vec<(FunctionDesc, AckeeInvokeFn)> = Vec::with_capacity(infos.len());
        for info in infos {
            // SAFETY: forwarded.
            let name = unsafe { c_string(info.name) }.ok_or("a function has no name")?;
            let invoke = info
                .invoke
                .ok_or_else(|| format!("function `{name}` has no invoke pointer"))?;
            // SAFETY: forwarded.
            let params = unsafe { self.params(info.params, info.param_count) }
                .map_err(|e| format!("function `{name}`: {e}"))?;
            let returns = if info.return_type == 0 {
                None
            } else {
                // SAFETY: forwarded.
                let type_name = unsafe { c_string(info.return_type_name) };
                let ty = self
                    .value_type(info.return_type, type_name.as_deref())
                    .map_err(|e| format!("function `{name}` result: {e}"))?;
                if !passable(&ty) || matches!(ty, TypeDesc::String | TypeDesc::Asset) {
                    return Err(format!("function `{name}` can't return {ty}"));
                }
                Some(ty)
            };
            if out.iter().any(|(f, _)| f.name == name) {
                return Err(format!("function `{name}` is declared twice"));
            }
            out.push((
                FunctionDesc {
                    name,
                    flags: FunctionFlags(info.flags),
                    params,
                    returns,
                },
                invoke,
            ));
        }
        Ok(out)
    }

    /// # Safety
    /// As for [`ModuleTypes::functions`].
    pub(crate) unsafe fn events(
        &mut self,
        events: *const AckeeEventInfo,
        count: u32,
        entry_size: u32,
    ) -> Result<Vec<EventDesc>, String> {
        // SAFETY: forwarded.
        let infos = unsafe { table(events, count, entry_size as usize) }?;
        let mut out: Vec<EventDesc> = Vec::with_capacity(infos.len());
        for info in infos {
            // SAFETY: forwarded.
            let name = unsafe { c_string(info.name) }.ok_or("an event has no name")?;
            // SAFETY: forwarded.
            let params = unsafe { self.params(info.params, info.param_count) }
                .map_err(|e| format!("event `{name}`: {e}"))?;
            if out.iter().any(|e| e.name == name) {
                return Err(format!("event `{name}` is declared twice"));
            }
            out.push(EventDesc { name, params });
        }
        Ok(out)
    }

    /// # Safety
    /// `params` must be null or valid for `count` entries.
    unsafe fn params(
        &mut self,
        params: *const AckeeParamInfo,
        count: u32,
    ) -> Result<Vec<ParamDesc>, String> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if params.is_null() {
            return Err("the parameter list is null".into());
        }
        // SAFETY: caller contract.
        let raw = unsafe { std::slice::from_raw_parts(params, count as usize) };
        raw.iter()
            .map(|p| {
                // SAFETY: caller contract.
                let name = unsafe { c_string(p.name) }.ok_or("a parameter has no name")?;
                // SAFETY: as above.
                let type_name = unsafe { c_string(p.type_name) };
                let ty = self.value_type(p.type_, type_name.as_deref())?;
                if !passable(&ty) {
                    return Err(format!("parameter `{name}` can't be {ty}"));
                }
                Ok(ParamDesc { name, ty })
            })
            .collect()
    }
}

/// Whether values of the type fit in an [`AckeeValue`].
pub(crate) fn passable(ty: &TypeDesc) -> bool {
    !matches!(
        ty,
        TypeDesc::Mat4 | TypeDesc::Struct(_) | TypeDesc::Array(_) | TypeDesc::FixedArray(..)
    )
}

fn field_meta(ext: &AckeeFieldExt) -> FieldMeta {
    // SAFETY: extension strings are null or valid (module contract).
    let text = |ptr| unsafe { c_string(ptr) };
    FieldMeta {
        flags: FieldFlags(ext.flags & 0xFFFF),
        range: (ext.flags & ACKEE_FIELD_HAS_RANGE != 0).then_some((ext.range_min, ext.range_max)),
        step: (ext.flags & ACKEE_FIELD_HAS_STEP != 0).then_some(ext.step),
        quantization: (ext.quantize_bits > 0).then_some(Quantization {
            min: ext.quantize_min,
            max: ext.quantize_max,
            bits: ext.quantize_bits,
        }),
        tooltip: text(ext.tooltip),
        category: text(ext.category),
        notify: text(ext.notify),
        label: None,
        hint: None,
    }
}
