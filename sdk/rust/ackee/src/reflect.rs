//! Property types beyond numbers and vectors: strings, arrays, asset paths, enums and
//! structs (ABI 1.4), and the values passed to functions and events.
//!
//! Strings and arrays keep their contents in engine-allocated buffers, so the engine can
//! write them (hot reload, scenes, saves) and your component frees them, or the other way
//! round. They work like `String` and `Vec` otherwise.

use std::ffi::CStr;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};

use ackee_script_api::*;
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};

use crate::context::api_table;
use crate::{Color, Entity};

/// Types that can be reflected properties.
///
/// Implemented for numbers, `bool`, vectors, [`Quat`], [`Mat4`], [`Color`], [`Entity`],
/// [`AString`], [`AssetPath`], [`AArray`], fixed-size arrays, and types that derive
/// [`Enum`](crate::Enum) or [`Struct`](crate::Struct).
///
/// # Safety
/// `TYPE` (and `ELEMENT_TYPE`, `TYPE_NAME`, `ARRAY_LENGTH`) must describe `Self`'s memory
/// layout exactly as the ABI defines the `ACKEE_PROPERTY_*` constant.
pub unsafe trait Property {
    const TYPE: u32;
    /// Element type of arrays, else 0.
    const ELEMENT_TYPE: u32 = 0;
    /// The enum or struct name of `ENUM`/`STRUCT` values or elements.
    const TYPE_NAME: Option<&'static CStr> = None;
    /// Element count of fixed-size arrays.
    const ARRAY_LENGTH: u32 = 0;
    /// Adds the enums and structs this type uses to the module description.
    fn register_types(_types: &mut crate::__private::TypeRegistry) {}
}

/// Property types whose all-zero bytes are a valid value, so the engine can create array
/// elements of them.
///
/// # Safety
/// A value of all zero bytes must be valid (and dropping it must be a no-op or harmless).
pub unsafe trait ArrayElement: Property {}

macro_rules! impl_property {
    ($($ty:ty => $id:ident),* $(,)?) => {
        $(
            // SAFETY: the constant names the matching layout.
            unsafe impl Property for $ty {
                const TYPE: u32 = $id;
            }
            // SAFETY: zero is a valid value of these types.
            unsafe impl ArrayElement for $ty {}
        )*
    };
}

impl_property! {
    bool => ACKEE_PROPERTY_BOOL,
    i32 => ACKEE_PROPERTY_I32,
    i64 => ACKEE_PROPERTY_I64,
    u32 => ACKEE_PROPERTY_U32,
    u64 => ACKEE_PROPERTY_U64,
    f32 => ACKEE_PROPERTY_F32,
    f64 => ACKEE_PROPERTY_F64,
    Vec2 => ACKEE_PROPERTY_VEC2,
    Vec3 => ACKEE_PROPERTY_VEC3,
    Vec4 => ACKEE_PROPERTY_VEC4,
    Quat => ACKEE_PROPERTY_QUAT,
    Mat4 => ACKEE_PROPERTY_MAT4,
    Color => ACKEE_PROPERTY_COLOR,
    Entity => ACKEE_PROPERTY_ENTITY,
    AString => ACKEE_PROPERTY_STRING,
    AssetPath => ACKEE_PROPERTY_ASSET,
}

// Layouts the property constants rely on.
const _: () = {
    assert!(size_of::<Vec2>() == 8);
    assert!(size_of::<Vec3>() == 12);
    assert!(size_of::<Vec4>() == 16);
    assert!(size_of::<Quat>() == 16);
    assert!(size_of::<Mat4>() == 64);
    assert!(size_of::<Color>() == 16);
    assert!(size_of::<Entity>() == 8);
    assert!(size_of::<bool>() == 1);
    // A pointer and two 32-bit counts: 16 bytes where pointers are 64-bit, 12 on wasm32.
    // Host and module share one binary on the web, so both agree on whichever it is.
    assert!(size_of::<AString>() == size_of::<usize>() + 8);
    assert!(size_of::<AArray<u32>>() == size_of::<usize>() + 8);
};

fn api() -> &'static AckeeApi {
    api_table()
        .expect("Ackee strings and arrays need the engine: use them once the module is loaded")
}

// ----- Strings -------------------------------------------------------------------------------

/// A string property: UTF-8 text in an engine-allocated buffer. Use it like a `String`
/// (it dereferences to `str`); change it with [`AString::set`].
#[repr(transparent)]
pub struct AString(AckeeString);

// SAFETY: an `AString` owns its buffer exclusively, like `String`.
unsafe impl Send for AString {}
// SAFETY: shared references only read the buffer.
unsafe impl Sync for AString {}

impl AString {
    pub const fn new() -> Self {
        Self(AckeeString {
            data: std::ptr::null_mut(),
            length: 0,
            capacity: 0,
        })
    }

    pub fn as_str(&self) -> &str {
        if self.0.data.is_null() || self.0.length == 0 {
            return "";
        }
        // SAFETY: the buffer holds `length` bytes written by the engine or `set`.
        let bytes =
            unsafe { std::slice::from_raw_parts(self.0.data.cast::<u8>(), self.0.length as usize) };
        std::str::from_utf8(bytes).unwrap_or("")
    }

    /// Replaces the text.
    pub fn set(&mut self, text: &str) {
        // SAFETY: the engine function copies `text` into this string's buffer.
        unsafe {
            (api().string_assign)(
                std::ptr::null_mut(),
                &mut self.0,
                text.as_ptr().cast(),
                text.len(),
            )
        };
    }

    pub fn clear(&mut self) {
        if !self.is_empty() {
            self.set("");
        }
    }
}

impl Default for AString {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AString {
    fn drop(&mut self) {
        if !self.0.data.is_null()
            && let Some(api) = api_table()
        {
            // SAFETY: the buffer came from the engine's allocator.
            unsafe { (api.string_release)(std::ptr::null_mut(), &mut self.0) };
        }
    }
}

impl Clone for AString {
    fn clone(&self) -> Self {
        Self::from(self.as_str())
    }
}

impl From<&str> for AString {
    fn from(text: &str) -> Self {
        let mut s = Self::new();
        if !text.is_empty() {
            s.set(text);
        }
        s
    }
}

impl From<String> for AString {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

impl Deref for AString {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Debug for AString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl fmt::Display for AString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl PartialEq for AString {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for AString {}

impl PartialEq<str> for AString {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for AString {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl Hash for AString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

/// A path to an asset, relative to the game's asset directory. The editor offers matching
/// files for it.
#[repr(transparent)]
#[derive(Default, Clone, PartialEq, Eq, Hash)]
pub struct AssetPath(pub AString);

impl AssetPath {
    pub fn new(path: &str) -> Self {
        Self(AString::from(path))
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for AssetPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

// ----- Arrays --------------------------------------------------------------------------------

/// A dynamic array property in an engine-allocated buffer. Use it like a `Vec` (it
/// dereferences to a slice).
#[repr(C)]
pub struct AArray<T: ArrayElement> {
    raw: AckeeArray,
    _elements: PhantomData<T>,
}

// SAFETY: an `AArray` owns its elements like `Vec`.
unsafe impl<T: ArrayElement + Send> Send for AArray<T> {}
// SAFETY: as above.
unsafe impl<T: ArrayElement + Sync> Sync for AArray<T> {}

impl<T: ArrayElement> AArray<T> {
    pub const fn new() -> Self {
        Self {
            raw: AckeeArray {
                data: std::ptr::null_mut(),
                length: 0,
                capacity: 0,
            },
            _elements: PhantomData,
        }
    }

    /// Sets the length through the engine; new elements are zero bytes, which
    /// `ArrayElement` guarantees are valid.
    fn set_length(&mut self, length: usize) {
        let length = u32::try_from(length).expect("array too long");
        // SAFETY: the buffer came from the engine with this element layout.
        let status = unsafe {
            (api().array_resize)(
                std::ptr::null_mut(),
                &mut self.raw,
                size_of::<T>() as u32,
                align_of::<T>() as u32,
                length,
            )
        };
        assert_eq!(status, ACKEE_OK, "the engine could not resize an array");
    }

    pub fn push(&mut self, value: T) {
        let index = self.len();
        self.set_length(index + 1);
        // SAFETY: the new slot holds a zeroed `T` that needs no drop.
        unsafe { self.raw.data.cast::<T>().add(index).write(value) };
    }

    pub fn pop(&mut self) -> Option<T> {
        let index = self.len().checked_sub(1)?;
        // SAFETY: the last element is initialized; shrinking the length below forgets it.
        let value = unsafe { self.raw.data.cast::<T>().add(index).read() };
        self.set_length(index);
        Some(value)
    }

    pub fn truncate(&mut self, length: usize) {
        let old = self.len();
        if length >= old {
            return;
        }
        // SAFETY: elements `length..old` are initialized and dropped exactly once.
        unsafe {
            std::ptr::drop_in_place(std::ptr::slice_from_raw_parts_mut(
                self.raw.data.cast::<T>().add(length),
                old - length,
            ))
        };
        self.set_length(length);
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    /// Removes and returns the element at `index`, shifting the rest down.
    pub fn remove(&mut self, index: usize) -> T {
        let length = self.len();
        assert!(
            index < length,
            "index {index} out of range for length {length}"
        );
        // SAFETY: `index` is in bounds; the tail is moved down over the removed slot.
        unsafe {
            let base = self.raw.data.cast::<T>();
            let value = base.add(index).read();
            std::ptr::copy(base.add(index + 1), base.add(index), length - index - 1);
            self.set_length(length - 1);
            value
        }
    }
}

impl<T: ArrayElement> Default for AArray<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ArrayElement> Drop for AArray<T> {
    fn drop(&mut self) {
        if self.raw.data.is_null() {
            return;
        }
        // SAFETY: the elements are initialized and dropped exactly once.
        unsafe {
            std::ptr::drop_in_place(std::ptr::slice_from_raw_parts_mut(
                self.raw.data.cast::<T>(),
                self.raw.length as usize,
            ))
        };
        if let Some(api) = api_table() {
            // SAFETY: the buffer came from the engine with this element layout.
            unsafe {
                (api.array_release)(
                    std::ptr::null_mut(),
                    &mut self.raw,
                    size_of::<T>() as u32,
                    align_of::<T>() as u32,
                )
            };
        }
    }
}

impl<T: ArrayElement> Deref for AArray<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        if self.raw.data.is_null() {
            return &[];
        }
        // SAFETY: `length` initialized elements.
        unsafe { std::slice::from_raw_parts(self.raw.data.cast::<T>(), self.raw.length as usize) }
    }
}

impl<T: ArrayElement> DerefMut for AArray<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        if self.raw.data.is_null() {
            return &mut [];
        }
        // SAFETY: `length` initialized elements, borrowed exclusively.
        unsafe {
            std::slice::from_raw_parts_mut(self.raw.data.cast::<T>(), self.raw.length as usize)
        }
    }
}

impl<T: ArrayElement + Clone> Clone for AArray<T> {
    fn clone(&self) -> Self {
        self.iter().cloned().collect()
    }
}

impl<T: ArrayElement + fmt::Debug> fmt::Debug for AArray<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<T: ArrayElement + PartialEq> PartialEq for AArray<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: ArrayElement> FromIterator<T> for AArray<T> {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        let mut array = Self::new();
        array.extend(iter);
        array
    }
}

impl<T: ArrayElement> Extend<T> for AArray<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) {
        for value in iter {
            self.push(value);
        }
    }
}

// SAFETY: `AArray` is `AckeeArray` of `T`s.
unsafe impl<T: ArrayElement> Property for AArray<T> {
    const TYPE: u32 = ACKEE_PROPERTY_ARRAY;
    const ELEMENT_TYPE: u32 = T::TYPE;
    const TYPE_NAME: Option<&'static CStr> = T::TYPE_NAME;
    fn register_types(types: &mut crate::__private::TypeRegistry) {
        T::register_types(types);
    }
}

// SAFETY: an empty array is all zeros.
unsafe impl<T: ArrayElement> ArrayElement for AArray<T> {}

// SAFETY: `N` elements of `T` in place.
unsafe impl<T: ArrayElement, const N: usize> Property for [T; N] {
    const TYPE: u32 = ACKEE_PROPERTY_FIXED_ARRAY;
    const ELEMENT_TYPE: u32 = T::TYPE;
    const TYPE_NAME: Option<&'static CStr> = T::TYPE_NAME;
    const ARRAY_LENGTH: u32 = N as u32;
    fn register_types(types: &mut crate::__private::TypeRegistry) {
        T::register_types(types);
    }
}

// SAFETY: zeroed elements are valid.
unsafe impl<T: ArrayElement, const N: usize> ArrayElement for [T; N] {}

// ----- Values ----------------------------------------------------------------------------------

/// An argument or result of a function call or event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    Bool(bool),
    I32(i32),
    I64(i64),
    U32(u32),
    U64(u64),
    F32(f32),
    F64(f64),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    Quat(Quat),
    Color(Color),
    Entity(Entity),
    String(&'a str),
    Asset(&'a str),
    /// A value of a reflected enum (see [`Enum`](crate::Enum)).
    Enum(i32),
}

impl<'a> Value<'a> {
    pub(crate) fn to_raw(self) -> AckeeValue {
        let (type_, data) = match self {
            Self::Bool(v) => (ACKEE_PROPERTY_BOOL, AckeeValueData { boolean: v }),
            Self::I32(v) => (ACKEE_PROPERTY_I32, AckeeValueData { i32_: v }),
            Self::I64(v) => (ACKEE_PROPERTY_I64, AckeeValueData { i64_: v }),
            Self::U32(v) => (ACKEE_PROPERTY_U32, AckeeValueData { u32_: v }),
            Self::U64(v) => (ACKEE_PROPERTY_U64, AckeeValueData { u64_: v }),
            Self::F32(v) => (ACKEE_PROPERTY_F32, AckeeValueData { f32_: v }),
            Self::F64(v) => (ACKEE_PROPERTY_F64, AckeeValueData { f64_: v }),
            Self::Vec2(v) => (
                ACKEE_PROPERTY_VEC2,
                AckeeValueData {
                    vec2: AckeeVec2 { x: v.x, y: v.y },
                },
            ),
            Self::Vec3(v) => (
                ACKEE_PROPERTY_VEC3,
                AckeeValueData {
                    vec3: AckeeVec3 {
                        x: v.x,
                        y: v.y,
                        z: v.z,
                    },
                },
            ),
            Self::Vec4(v) => (ACKEE_PROPERTY_VEC4, AckeeValueData { vec4: v.to_array() }),
            Self::Quat(v) => (ACKEE_PROPERTY_QUAT, AckeeValueData { vec4: v.to_array() }),
            Self::Color(c) => (
                ACKEE_PROPERTY_COLOR,
                AckeeValueData {
                    vec4: [c.r, c.g, c.b, c.a],
                },
            ),
            Self::Entity(e) => (ACKEE_PROPERTY_ENTITY, AckeeValueData { entity: e.0 }),
            Self::String(s) | Self::Asset(s) => (
                if matches!(self, Self::String(_)) {
                    ACKEE_PROPERTY_STRING
                } else {
                    ACKEE_PROPERTY_ASSET
                },
                AckeeValueData {
                    string: AckeeStr {
                        data: s.as_ptr().cast(),
                        length: s.len(),
                    },
                },
            ),
            Self::Enum(v) => (ACKEE_PROPERTY_ENUM, AckeeValueData { i32_: v }),
        };
        AckeeValue {
            type_,
            _reserved: 0,
            data,
        }
    }

    /// # Safety
    /// `raw` must be a valid value; a string's bytes must outlive `'a`.
    pub(crate) unsafe fn from_raw(raw: &AckeeValue) -> Option<Self> {
        // SAFETY: `type_` selects the initialized member (caller contract).
        unsafe {
            let d = &raw.data;
            Some(match raw.type_ {
                ACKEE_PROPERTY_BOOL => Self::Bool(d.boolean),
                ACKEE_PROPERTY_I32 => Self::I32(d.i32_),
                ACKEE_PROPERTY_I64 => Self::I64(d.i64_),
                ACKEE_PROPERTY_U32 => Self::U32(d.u32_),
                ACKEE_PROPERTY_U64 => Self::U64(d.u64_),
                ACKEE_PROPERTY_F32 => Self::F32(d.f32_),
                ACKEE_PROPERTY_F64 => Self::F64(d.f64_),
                ACKEE_PROPERTY_VEC2 => Self::Vec2(Vec2::new(d.vec2.x, d.vec2.y)),
                ACKEE_PROPERTY_VEC3 => Self::Vec3(Vec3::new(d.vec3.x, d.vec3.y, d.vec3.z)),
                ACKEE_PROPERTY_VEC4 => Self::Vec4(Vec4::from_array(d.vec4)),
                ACKEE_PROPERTY_QUAT => Self::Quat(Quat::from_array(d.vec4)),
                ACKEE_PROPERTY_COLOR => {
                    let [r, g, b, a] = d.vec4;
                    Self::Color(Color { r, g, b, a })
                }
                ACKEE_PROPERTY_ENTITY => Self::Entity(Entity(d.entity)),
                ACKEE_PROPERTY_ENUM => Self::Enum(d.i32_),
                ACKEE_PROPERTY_STRING | ACKEE_PROPERTY_ASSET => {
                    let text = if d.string.data.is_null() {
                        ""
                    } else {
                        std::str::from_utf8(std::slice::from_raw_parts(
                            d.string.data.cast::<u8>(),
                            d.string.length,
                        ))
                        .ok()?
                    };
                    if raw.type_ == ACKEE_PROPERTY_STRING {
                        Self::String(text)
                    } else {
                        Self::Asset(text)
                    }
                }
                _ => return None,
            })
        }
    }
}

macro_rules! value_from {
    ($($ty:ty => $variant:ident),* $(,)?) => {
        $(impl From<$ty> for Value<'_> {
            fn from(v: $ty) -> Self {
                Self::$variant(v)
            }
        })*
    };
}

value_from! {
    bool => Bool, i32 => I32, i64 => I64, u32 => U32, u64 => U64, f32 => F32, f64 => F64,
    Vec2 => Vec2, Vec3 => Vec3, Vec4 => Vec4, Quat => Quat, Color => Color, Entity => Entity,
}

impl<'a> From<&'a str> for Value<'a> {
    fn from(v: &'a str) -> Self {
        Self::String(v)
    }
}

/// Types a function can take as a parameter.
pub trait FunctionArg<'a>: Sized {
    const TYPE: u32;
    const TYPE_NAME: Option<&'static CStr> = None;
    fn from_value(value: Value<'a>) -> Option<Self>;
    fn register_types(_types: &mut crate::__private::TypeRegistry) {}
}

/// Values the `rpc_*` methods of [`functions`](macro@crate::functions) pass on: every
/// function return type, plus strings.
pub trait ArgValue {
    fn arg_value(&self) -> Option<Value<'_>>;
}

impl<T: FunctionReturn> ArgValue for T {
    fn arg_value(&self) -> Option<Value<'_>> {
        self.to_value()
    }
}

impl ArgValue for &str {
    fn arg_value(&self) -> Option<Value<'_>> {
        Some(Value::String(self))
    }
}

impl ArgValue for String {
    fn arg_value(&self) -> Option<Value<'_>> {
        Some(Value::String(self))
    }
}

/// Types a function can return.
pub trait FunctionReturn {
    /// 0 for no result.
    const TYPE: u32;
    const TYPE_NAME: Option<&'static CStr> = None;
    fn to_value(&self) -> Option<Value<'static>>;
    fn register_types(_types: &mut crate::__private::TypeRegistry) {}
}

macro_rules! function_value {
    ($($ty:ty => $variant:ident, $id:ident),* $(,)?) => {
        $(
            impl FunctionArg<'_> for $ty {
                const TYPE: u32 = $id;
                fn from_value(value: Value<'_>) -> Option<Self> {
                    match value {
                        Value::$variant(v) => Some(v),
                        _ => None,
                    }
                }
            }
            impl FunctionReturn for $ty {
                const TYPE: u32 = $id;
                fn to_value(&self) -> Option<Value<'static>> {
                    Some(Value::$variant(*self))
                }
            }
        )*
    };
}

function_value! {
    bool => Bool, ACKEE_PROPERTY_BOOL,
    i32 => I32, ACKEE_PROPERTY_I32,
    i64 => I64, ACKEE_PROPERTY_I64,
    u32 => U32, ACKEE_PROPERTY_U32,
    u64 => U64, ACKEE_PROPERTY_U64,
    f32 => F32, ACKEE_PROPERTY_F32,
    f64 => F64, ACKEE_PROPERTY_F64,
    Vec2 => Vec2, ACKEE_PROPERTY_VEC2,
    Vec3 => Vec3, ACKEE_PROPERTY_VEC3,
    Vec4 => Vec4, ACKEE_PROPERTY_VEC4,
    Quat => Quat, ACKEE_PROPERTY_QUAT,
    Color => Color, ACKEE_PROPERTY_COLOR,
    Entity => Entity, ACKEE_PROPERTY_ENTITY,
}

impl<'a> FunctionArg<'a> for &'a str {
    const TYPE: u32 = ACKEE_PROPERTY_STRING;
    fn from_value(value: Value<'a>) -> Option<Self> {
        match value {
            Value::String(s) => Some(s),
            _ => None,
        }
    }
}

impl FunctionArg<'_> for String {
    const TYPE: u32 = ACKEE_PROPERTY_STRING;
    fn from_value(value: Value<'_>) -> Option<Self> {
        match value {
            Value::String(s) => Some(s.to_owned()),
            _ => None,
        }
    }
}

impl FunctionReturn for () {
    const TYPE: u32 = 0;
    fn to_value(&self) -> Option<Value<'static>> {
        None
    }
}
