//! The argument kinds: each turns a module's raw parameters into a Rust value once, here.
//!
//! The constructors are `unsafe fn`s whose contract is the ABI's own (a pointer the header
//! says is readable or writable is null or valid); the values they return are safe to use.
//! Beyond the hand-written shims' checks, a pointer that is not aligned for its type is treated
//! as null: the hand-written shims would have read through it, which is undefined behaviour.

use std::ffi::c_char;
use std::fmt;
use std::marker::PhantomData;
use std::mem::{MaybeUninit, size_of};
use std::ptr::NonNull;

use ackee_script_api::*;

/// A pointer the module passed, or `None` for null or misaligned.
fn non_null<T>(ptr: *mut T) -> Option<NonNull<T>> {
    NonNull::new(ptr).filter(|p| p.as_ptr().is_aligned())
}

// ----- Text and bytes in --------------------------------------------------------------------

/// A module's bytes: `ptr` for `length` bytes. Null is the empty slice when `length` is 0 and
/// refused otherwise, as is a length no allocation can have.
///
/// # Safety
/// `ptr` must be null or valid for reads of `length` bytes for `'a`.
pub unsafe fn bytes_in<'a>(ptr: *const c_char, length: usize) -> Option<&'a [u8]> {
    if ptr.is_null() {
        return (length == 0).then_some(&[]);
    }
    if length > isize::MAX as usize {
        return None;
    }
    // SAFETY: non-null, and the caller guarantees `length` readable bytes.
    Some(unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), length) })
}

/// A module's UTF-8 text (not NUL-terminated): [`bytes_in`] that are valid UTF-8.
///
/// # Safety
/// As [`bytes_in`].
pub unsafe fn str_in<'a>(ptr: *const c_char, length: usize) -> Option<&'a str> {
    // SAFETY: the caller's contract is `bytes_in`'s.
    unsafe { bytes_in(ptr, length) }.and_then(|bytes| std::str::from_utf8(bytes).ok())
}

/// A module's text decoded leniently, for messages: null (whatever the length) or a length no
/// allocation can have is empty, and bytes that are not UTF-8 become U+FFFD.
///
/// # Safety
/// As [`bytes_in`].
pub unsafe fn lossy_in<'a>(ptr: *const c_char, length: usize) -> std::borrow::Cow<'a, str> {
    if ptr.is_null() {
        return std::borrow::Cow::Borrowed("");
    }
    // SAFETY: the caller's contract is `bytes_in`'s.
    match unsafe { bytes_in(ptr, length) } {
        Some(bytes) => String::from_utf8_lossy(bytes),
        None => std::borrow::Cow::Borrowed(""),
    }
}

/// An [`AckeeStr`]'s text, as [`str_in`].
///
/// # Safety
/// `text.data` must be null or valid for reads of `text.length` bytes for `'a`.
pub unsafe fn abi_str_in<'a>(text: AckeeStr) -> Option<&'a str> {
    // SAFETY: the caller's contract.
    unsafe { str_in(text.data, text.length) }
}

// ----- Values in ----------------------------------------------------------------------------

/// A copy of the value a module's `const T *` points at; `None` for null.
///
/// # Safety
/// `ptr` must be null or valid for reads of a `T`.
pub unsafe fn read_in<T: Copy>(ptr: *const T) -> Option<T> {
    let ptr = non_null(ptr.cast_mut())?;
    // SAFETY: non-null and aligned, and the caller guarantees a readable `T`.
    Some(unsafe { ptr.as_ptr().read() })
}

/// A module's array: `ptr` for `count` values. Null or 0 is the empty slice.
///
/// # Safety
/// `ptr` must be null or valid for reads of `count` `T`s for `'a`.
pub unsafe fn slice_in<'a, T>(ptr: *const T, count: usize) -> &'a [T] {
    match non_null(ptr.cast_mut()) {
        Some(ptr) if count > 0 && count <= isize::MAX as usize / size_of::<T>().max(1) => {
            // SAFETY: non-null and aligned, and the caller guarantees `count` readable values.
            unsafe { std::slice::from_raw_parts(ptr.as_ptr(), count) }
        }
        _ => &[],
    }
}

/// [`slice_in`] that refuses null (or misaligned) with a count: `None` then. A count of 0
/// is the empty slice whatever the pointer.
///
/// # Safety
/// As [`slice_in`].
pub unsafe fn strict_slice_in<'a, T>(ptr: *const T, count: usize) -> Option<&'a [T]> {
    if count == 0 {
        return Some(&[]);
    }
    // SAFETY: the caller's contract.
    let slice = unsafe { slice_in(ptr, count) };
    (!slice.is_empty()).then_some(slice)
}

// ----- Values out ---------------------------------------------------------------------------

/// Where a call writes one `T`: a module's non-null `T *`.
pub struct Out<'a, T> {
    ptr: NonNull<T>,
    _borrow: PhantomData<&'a mut T>,
}

impl<'a, T> Out<'a, T> {
    /// The out-pointer, or `None` for null.
    ///
    /// # Safety
    /// `ptr` must be null or valid for writes of a `T` for `'a`.
    pub unsafe fn new(ptr: *mut T) -> Option<Self> {
        Some(Self {
            ptr: non_null(ptr)?,
            _borrow: PhantomData,
        })
    }

    /// Somewhere in the host's own memory to write (ABI 1.51): a graph node or a test calls an
    /// engine function with it as a module's call would, without a raw pointer.
    pub fn to(value: &'a mut T) -> Self {
        Self {
            ptr: NonNull::from(value),
            _borrow: PhantomData,
        }
    }

    /// Writes the value. The old value (often uninitialised memory) is not read or dropped.
    pub fn write(&self, value: T) {
        // SAFETY: `new`'s contract: a writable, aligned `T` for `'a`.
        unsafe { self.ptr.as_ptr().write(value) }
    }
}

impl<T> fmt::Debug for Out<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Out").field(&self.ptr).finish()
    }
}

/// Where a call may write one `T`: a module's `T *` that may be null.
pub struct OptOut<'a, T>(Option<Out<'a, T>>);

impl<'a, T> OptOut<'a, T> {
    /// The out-pointer; null writes nothing.
    ///
    /// # Safety
    /// As [`Out::new`].
    pub unsafe fn new(ptr: *mut T) -> Self {
        // SAFETY: the caller's contract.
        Self(unsafe { Out::new(ptr) })
    }

    /// [`Out::to`] that may be nowhere, as a module's null pointer is.
    pub fn to(value: Option<&'a mut T>) -> Self {
        Self(value.map(Out::to))
    }

    /// Writes the value where there is somewhere to; says whether there was.
    pub fn set(&self, value: T) -> bool {
        match &self.0 {
            Some(out) => {
                out.write(value);
                true
            }
            None => false,
        }
    }

    /// Whether the module passed somewhere to write.
    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }

    /// The out-pointer, if the module passed one.
    pub fn get(&self) -> Option<&Out<'a, T>> {
        self.0.as_ref()
    }
}

impl<T> fmt::Debug for OptOut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OptOut").field(&self.0).finish()
    }
}

/// A value the module passes in and the call may change: a non-null `T *` read and written.
pub struct InOut<'a, T> {
    ptr: NonNull<T>,
    _borrow: PhantomData<&'a mut T>,
}

impl<'a, T: Copy> InOut<'a, T> {
    /// The pointer, or `None` for null.
    ///
    /// # Safety
    /// `ptr` must be null or valid for reads and writes of an initialised `T` for `'a`.
    pub unsafe fn new(ptr: *mut T) -> Option<Self> {
        Some(Self {
            ptr: non_null(ptr)?,
            _borrow: PhantomData,
        })
    }

    /// [`Out::to`] for a value read and written.
    pub fn to(value: &'a mut T) -> Self {
        Self {
            ptr: NonNull::from(value),
            _borrow: PhantomData,
        }
    }

    /// The value now.
    pub fn get(&self) -> T {
        // SAFETY: `new`'s contract: a readable, initialised, aligned `T`.
        unsafe { self.ptr.as_ptr().read() }
    }

    /// Replaces the value.
    pub fn set(&self, value: T) {
        // SAFETY: `new`'s contract: a writable, aligned `T`.
        unsafe { self.ptr.as_ptr().write(value) }
    }
}

impl<T> fmt::Debug for InOut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("InOut").field(&self.ptr).finish()
    }
}

/// A module's text buffer: `char *out, size_t capacity`.
///
/// The ABI's one rule for text out: as many bytes as fit are copied, with no terminator, and
/// the call returns the text's whole length, so a module that sees a length above its capacity
/// asks again with a bigger buffer. A null buffer only asks for the length.
pub struct TextOut<'a> {
    ptr: Option<NonNull<u8>>,
    capacity: usize,
    _borrow: PhantomData<&'a mut [u8]>,
}

impl<'a> TextOut<'a> {
    /// The buffer.
    ///
    /// # Safety
    /// `ptr` must be null or valid for writes of `capacity` bytes for `'a`.
    pub unsafe fn new(ptr: *mut c_char, capacity: usize) -> Self {
        Self {
            ptr: NonNull::new(ptr.cast::<u8>()),
            capacity,
            _borrow: PhantomData,
        }
    }

    /// A buffer of the host's own (ABI 1.51), as [`Out::to`] is for one value.
    pub fn to(buffer: &'a mut [u8]) -> Self {
        Self {
            capacity: buffer.len(),
            ptr: Some(NonNull::from(buffer).cast::<u8>()),
            _borrow: PhantomData,
        }
    }

    /// No buffer: the call only says how long its text is.
    pub fn none() -> Self {
        Self {
            ptr: None,
            capacity: 0,
            _borrow: PhantomData,
        }
    }

    /// Copies as much of `text` as fits and returns its whole length.
    pub fn put(&self, text: &str) -> usize {
        self.put_bytes(text.as_bytes())
    }

    /// [`TextOut::put`] for bytes.
    pub fn put_bytes(&self, bytes: &[u8]) -> usize {
        if let Some(ptr) = self.ptr {
            let count = bytes.len().min(self.capacity);
            // SAFETY: `new`'s contract: `capacity` writable bytes, and `count <= capacity`.
            // A Rust slice never overlaps a module's buffer the host holds no reference to.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.as_ptr(), count) };
        }
        bytes.len()
    }

    /// The buffer's capacity in bytes (0 for a null buffer).
    pub fn capacity(&self) -> usize {
        if self.ptr.is_some() { self.capacity } else { 0 }
    }

    /// Whether the module passed a buffer.
    pub fn is_some(&self) -> bool {
        self.ptr.is_some()
    }
}

impl fmt::Debug for TextOut<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextOut")
            .field("ptr", &self.ptr)
            .field("capacity", &self.capacity)
            .finish()
    }
}

/// A module's out-array: `T *out, N capacity`. A null array holds nothing.
pub struct SliceOut<'a, T> {
    ptr: Option<NonNull<T>>,
    capacity: usize,
    _borrow: PhantomData<&'a mut [T]>,
}

impl<'a, T> SliceOut<'a, T> {
    /// The array.
    ///
    /// # Safety
    /// `ptr` must be null or valid for writes of `capacity` `T`s for `'a`.
    pub unsafe fn new(ptr: *mut T, capacity: usize) -> Self {
        Self {
            ptr: non_null(ptr),
            capacity,
            _borrow: PhantomData,
        }
    }

    /// An array of the host's own (ABI 1.51), as [`Out::to`] is for one value.
    pub fn to(values: &'a mut [T]) -> Self {
        Self {
            capacity: values.len(),
            ptr: Some(NonNull::from(values).cast::<T>()),
            _borrow: PhantomData,
        }
    }

    /// No array: the call only says how many values there are.
    pub fn none() -> Self {
        Self {
            ptr: None,
            capacity: 0,
            _borrow: PhantomData,
        }
    }

    /// How many values fit (0 for a null array).
    pub fn len(&self) -> usize {
        if self.ptr.is_some() { self.capacity } else { 0 }
    }

    /// Whether nothing fits.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the module passed an array (it may still have capacity 0).
    pub fn is_some(&self) -> bool {
        self.ptr.is_some()
    }

    /// Writes `value` at `index` if it fits; says whether it did.
    pub fn set(&self, index: usize, value: T) -> bool {
        match self.ptr {
            Some(ptr) if index < self.capacity => {
                // SAFETY: `new`'s contract: `capacity` writable values, and `index` is below it.
                unsafe { ptr.as_ptr().add(index).write(value) };
                true
            }
            _ => false,
        }
    }

    /// Writes values from the start, as many as fit; returns how many it wrote.
    pub fn fill(&self, values: impl IntoIterator<Item = T>) -> usize {
        let mut written = 0;
        for value in values.into_iter().take(self.len()) {
            self.set(written, value);
            written += 1;
        }
        written
    }
}

impl<T> fmt::Debug for SliceOut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliceOut")
            .field("ptr", &self.ptr)
            .field("capacity", &self.capacity)
            .finish()
    }
}

// ----- Structs and arrays that carry text -----------------------------------------------------

/// A struct a module passes in whose fields include text (pointer and length pairs).
///
/// # Safety
/// [`TextFields::text_field`] must return only pointer and length pairs read from `self`'s own
/// fields that the ABI documents as text valid for the duration of the call (null with length
/// 0 for none), and `None` past the last of them.
pub unsafe trait TextFields: Copy {
    /// Text field `index`, in the order the type documents.
    fn text_field(&self, index: usize) -> Option<(*const c_char, usize)>;
}

// SAFETY: the three pairs are the table reference's own text fields (ABI 1.37).
unsafe impl TextFields for AckeeTableRef {
    fn text_field(&self, index: usize) -> Option<(*const c_char, usize)> {
        match index {
            0 => Some((self.path, self.path_length)),
            1 => Some((self.key, self.key_length)),
            2 => Some((self.column, self.column_length)),
            _ => None,
        }
    }
}

/// A module's struct with its text: a copy of the struct, and its text fields decoded on
/// demand ([`str_in`]'s rules).
#[derive(Clone, Copy)]
pub struct TextIn<'a, T> {
    value: T,
    _borrow: PhantomData<&'a [u8]>,
}

impl<'a, T: TextFields> TextIn<'a, T> {
    /// The struct, or `None` for null.
    ///
    /// # Safety
    /// `ptr` must be null or point at a readable `T` whose text fields are valid for `'a`.
    pub unsafe fn new(ptr: *const T) -> Option<Self> {
        // SAFETY: the caller's contract.
        let value = unsafe { read_in(ptr) }?;
        Some(Self {
            value,
            _borrow: PhantomData,
        })
    }

    /// The struct as the module passed it.
    pub fn value(&self) -> T {
        self.value
    }

    /// Text field `index` ([`TextFields`]); `None` for null with a length or bad UTF-8.
    pub fn text(&self, index: usize) -> Option<&'a str> {
        let (ptr, length) = self.value.text_field(index)?;
        // SAFETY: `TextFields` promises the pair is one of the struct's text fields, which
        // `new`'s contract makes valid for `'a`.
        unsafe { str_in(ptr, length) }
    }
}

impl<T> fmt::Debug for TextIn<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextIn").finish_non_exhaustive()
    }
}

/// A module's array of strings: `const AckeeStr *texts, N count`. Null or 0 is empty.
#[derive(Clone, Copy)]
pub struct Texts<'a> {
    texts: &'a [AckeeStr],
}

impl<'a> Texts<'a> {
    /// The array.
    ///
    /// # Safety
    /// `ptr` must be null or valid for reads of `count` strings, each of whose data is null or
    /// readable for its length, for `'a`.
    pub unsafe fn new(ptr: *const AckeeStr, count: usize) -> Self {
        Self {
            // SAFETY: the caller's contract.
            texts: unsafe { slice_in(ptr, count) },
        }
    }

    /// How many strings there are.
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    /// String `index` ([`str_in`]'s rules); `None` past the end too.
    pub fn get(&self, index: usize) -> Option<&'a str> {
        let text = self.texts.get(index)?;
        // SAFETY: `new`'s contract covers every string in the array.
        unsafe { abi_str_in(*text) }
    }

    /// Every string in order, `None` where one cannot be read.
    pub fn iter(&self) -> impl Iterator<Item = Option<&'a str>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
}

impl fmt::Debug for Texts<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Texts").field("len", &self.len()).finish()
    }
}

// ----- Tagged values ------------------------------------------------------------------------

/// An [`AckeeValue`] read by its tag: the member the tag names, with text borrowed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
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
    Entity(AckeeEntity),
    Enum(i32),
    String(&'a str),
    Asset(&'a str),
}

/// Reads a module's value by its tag. `None` for a tag that cannot be passed as a value
/// (matrices, arrays, structs, anything unknown) or text that is not UTF-8. A string whose data
/// is null is empty, whatever its length, as the hand-written readers had it.
///
/// # Safety
/// The tag must name the member that is initialised, and a string member's data must be null
/// or readable for its length for `'a`.
pub unsafe fn value_of<'a>(value: &AckeeValue) -> Option<Value<'a>> {
    let d = &value.data;
    // SAFETY: the caller's contract: `type_` names the initialised member.
    unsafe {
        Some(match value.type_ {
            ACKEE_PROPERTY_BOOL => Value::Bool(d.boolean),
            ACKEE_PROPERTY_I32 => Value::I32(d.i32_),
            ACKEE_PROPERTY_I64 => Value::I64(d.i64_),
            ACKEE_PROPERTY_U32 => Value::U32(d.u32_),
            ACKEE_PROPERTY_U64 => Value::U64(d.u64_),
            ACKEE_PROPERTY_F32 => Value::F32(d.f32_),
            ACKEE_PROPERTY_F64 => Value::F64(d.f64_),
            ACKEE_PROPERTY_VEC2 => Value::Vec2([d.vec2.x, d.vec2.y]),
            ACKEE_PROPERTY_VEC3 => Value::Vec3([d.vec3.x, d.vec3.y, d.vec3.z]),
            ACKEE_PROPERTY_VEC4 => Value::Vec4(d.vec4),
            ACKEE_PROPERTY_QUAT => Value::Quat(d.vec4),
            ACKEE_PROPERTY_COLOR => Value::Color(d.vec4),
            ACKEE_PROPERTY_ENTITY => Value::Entity(d.entity),
            ACKEE_PROPERTY_ENUM => Value::Enum(d.i32_),
            ACKEE_PROPERTY_STRING | ACKEE_PROPERTY_ASSET => {
                let text = if d.string.data.is_null() {
                    ""
                } else {
                    str_in(d.string.data, d.string.length)?
                };
                if value.type_ == ACKEE_PROPERTY_STRING {
                    Value::String(text)
                } else {
                    Value::Asset(text)
                }
            }
            _ => return None,
        })
    }
}

/// A module's array of values: `const AckeeValue *values, N count`. Null or 0 is empty.
#[derive(Clone, Copy)]
pub struct Values<'a> {
    values: &'a [AckeeValue],
}

impl<'a> Values<'a> {
    /// The array.
    ///
    /// # Safety
    /// `ptr` must be null or valid for reads of `count` values for `'a`, each meeting
    /// [`value_of`]'s contract.
    pub unsafe fn new(ptr: *const AckeeValue, count: usize) -> Self {
        Self {
            // SAFETY: the caller's contract.
            values: unsafe { slice_in(ptr, count) },
        }
    }

    /// How many values there are.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The tag of value `index`.
    pub fn type_of(&self, index: usize) -> Option<u32> {
        self.values.get(index).map(|v| v.type_)
    }

    /// Value `index`, read by its tag ([`value_of`]); `None` past the end too.
    pub fn get(&self, index: usize) -> Option<Value<'a>> {
        let value = self.values.get(index)?;
        // SAFETY: `new`'s contract covers every value in the array.
        unsafe { value_of(value) }
    }

    /// Every value in order, `None` where one cannot be read.
    pub fn iter(&self) -> impl Iterator<Item = Option<Value<'a>>> + '_ {
        (0..self.len()).map(|i| self.get(i))
    }
}

impl fmt::Debug for Values<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Values").field("len", &self.len()).finish()
    }
}

/// A module's single value: `const AckeeValue *`, read by its tag. `None` for null or an
/// unreadable value.
///
/// # Safety
/// `ptr` must be null or point at a value meeting [`value_of`]'s contract for `'a`.
pub unsafe fn value_in<'a>(ptr: *const AckeeValue) -> Option<Value<'a>> {
    let ptr = non_null(ptr.cast_mut())?;
    // SAFETY: non-null and aligned; the caller's contract.
    unsafe { value_of(ptr.as_ref()) }
}

// ----- Versioned structs ----------------------------------------------------------------------

/// A struct that starts with `uint32_t struct_size` and grows at its end from one ABI version to
/// the next (ABI 1.51 on).
///
/// The host reads and writes such a struct only up to the smaller of the caller's
/// `struct_size` and its own `size_of`: what an older module's struct lacks reads as zero (each
/// new field's zero must mean "as before"), and what a newer module's struct adds is left alone.
/// A `struct_size` below [`Versioned::FIRST_SIZE`] is refused.
///
/// # Safety
/// The type must be `#[repr(C)]`, begin with a `u32` field (the size) at offset 0, be valid
/// when every byte is zero, and have `4 <= FIRST_SIZE <= size_of::<Self>()`.
pub unsafe trait Versioned: Copy {
    /// The size of the struct's first version: the least `struct_size` a module may pass.
    const FIRST_SIZE: u32;
}

/// The size a module says its struct has, if it may pass it.
///
/// # Safety
/// `ptr` must be non-null, aligned and readable for at least 4 bytes.
unsafe fn caller_size<T: Versioned>(ptr: NonNull<T>) -> Option<usize> {
    // SAFETY: the caller's contract; `Versioned` puts a `u32` at offset 0.
    let size = unsafe { ptr.as_ptr().cast::<u32>().read() };
    (size >= T::FIRST_SIZE).then_some(size as usize)
}

/// A copy of a module's versioned struct: its first `min(struct_size, size_of::<T>())` bytes,
/// the rest zero. `None` for null or a `struct_size` below the first version's.
///
/// # Safety
/// `ptr` must be null or readable for its own `struct_size` bytes (at least 4).
pub unsafe fn sized_in<T: Versioned>(ptr: *const T) -> Option<T> {
    let ptr = non_null(ptr.cast_mut())?;
    // SAFETY: the caller's contract.
    let size = unsafe { caller_size(ptr) }?;
    let count = size.min(size_of::<T>());
    let mut value = MaybeUninit::<T>::zeroed();
    // SAFETY: the module's struct is readable for `size >= count` bytes, ours is `size_of::<T>()
    // >= count` bytes, and a module's memory is not ours.
    unsafe {
        std::ptr::copy_nonoverlapping(
            ptr.as_ptr().cast::<u8>(),
            value.as_mut_ptr().cast::<u8>(),
            count,
        );
    }
    // SAFETY: `Versioned` promises all-zero bytes are a valid `T`, and the module's prefix is
    // a valid prefix of its own (a valid `T` up to `count`).
    Some(unsafe { value.assume_init() })
}

/// Where a call writes a versioned struct: a module's non-null `T *` whose `struct_size` the
/// module set.
pub struct SizedOut<'a, T> {
    ptr: NonNull<T>,
    size: usize,
    _borrow: PhantomData<&'a mut T>,
}

impl<'a, T: Versioned> SizedOut<'a, T> {
    /// The out-pointer, or `None` for null or a `struct_size` below the first version's.
    ///
    /// # Safety
    /// `ptr` must be null or valid for reads of 4 bytes and writes of its own `struct_size`
    /// bytes for `'a`.
    pub unsafe fn new(ptr: *mut T) -> Option<Self> {
        let ptr = non_null(ptr)?;
        // SAFETY: the caller's contract.
        let size = unsafe { caller_size(ptr) }?;
        Some(Self {
            ptr,
            size,
            _borrow: PhantomData,
        })
    }

    /// A struct of the host's own (ABI 1.51), written whole: the host is never older or newer
    /// than itself.
    pub fn to(value: &'a mut T) -> Self {
        Self {
            ptr: NonNull::from(value),
            size: size_of::<T>(),
            _borrow: PhantomData,
        }
    }

    /// The `struct_size` the module passed.
    pub fn caller_size(&self) -> usize {
        self.size
    }

    /// Writes `value` up to the smaller of the two sizes, leaving the module's `struct_size`
    /// (and anything past the host's struct) as it was.
    pub fn write(&self, value: T) {
        let count = self.size.min(size_of::<T>());
        let value = MaybeUninit::new(value);
        // SAFETY: bytes 4..count lie within both structs (`count >= FIRST_SIZE >= 4`); the
        // module's is writable for `size >= count` bytes (`new`'s contract).
        unsafe {
            std::ptr::copy_nonoverlapping(
                value.as_ptr().cast::<u8>().add(4),
                self.ptr.as_ptr().cast::<u8>().add(4),
                count - 4,
            );
        }
    }
}

impl<T> fmt::Debug for SizedOut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SizedOut")
            .field("ptr", &self.ptr)
            .field("size", &self.size)
            .finish()
    }
}

// ----- ABI 1.51's versioned structs ------------------------------------------------------------
//
// Each struct of `ackee_script_api` that begins with `struct_size` (ABI 1.51 on) is `Versioned`
// here, where the trait is, with its first version's size: the size it had in ABI 1.51.

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size.
unsafe impl Versioned for ackee_script_api::AckeeChannelEvent {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size.
unsafe impl Versioned for ackee_script_api::AckeeTextStyle {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: the pairs are the query's own filters' key and text fields, for the filters it counts
// (at most `ACKEE_LOBBY_FILTERS_MAX`) and no further; a number filter's text is none, so its
// text field is never read (ABI 1.51).
unsafe impl TextFields for AckeeLobbyQuery {
    fn text_field(&self, index: usize) -> Option<(*const c_char, usize)> {
        let count = (self.filter_count as usize).min(ACKEE_LOBBY_FILTERS_MAX);
        let filter = self.filters.get(index / 2).filter(|_| index / 2 < count)?;
        Some(match index % 2 {
            0 => (filter.key.data, filter.key.length),
            _ if filter.is_number => (std::ptr::null(), 0),
            _ => (filter.text.data, filter.text.length),
        })
    }
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeeCvarDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeeShake {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeeCameraModifier {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number or a bool (valid as zero
// bytes), and its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeePlayerState {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeeLatencyReport {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.51).
unsafe impl Versioned for ackee_script_api::AckeeSoundShape {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.54).
unsafe impl Versioned for ackee_script_api::AckeeMaterialDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.55).
unsafe impl Versioned for ackee_script_api::AckeeTerrainSculpt {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.62).
unsafe impl Versioned for ackee_script_api::AckeeRoadDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.62).
unsafe impl Versioned for ackee_script_api::AckeeHeightmapDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.62).
unsafe impl Versioned for ackee_script_api::AckeeGroundArea {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.62).
unsafe impl Versioned for ackee_script_api::AckeeOverlayDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.63).
unsafe impl Versioned for ackee_script_api::AckeeLaneDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.63).
unsafe impl Versioned for ackee_script_api::AckeeRoadLanes {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.63).
unsafe impl Versioned for ackee_script_api::AckeeTrafficDriverDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.64).
unsafe impl Versioned for ackee_script_api::AckeePlaceRules {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}

// SAFETY: `#[repr(C)]`, `struct_size` first, every field a number (valid as zero bytes), and
// its first size is its size (ABI 1.64).
unsafe impl Versioned for ackee_script_api::AckeeGateDesc {
    const FIRST_SIZE: u32 = size_of::<Self>() as u32;
}
