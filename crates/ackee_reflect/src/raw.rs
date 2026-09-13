//! Strings and arrays whose memory the engine allocates, shared with gameplay modules.
//!
//! A module's string or array property is a small header ([`RawString`], [`RawArray`])
//! inside the module's object; the bytes it points to always come from these functions
//! (modules reach them through the scripting API). Because one allocator owns every
//! buffer, the engine can write strings and arrays into module objects (hot reload,
//! scenes, saves, replication) and the module frees them later, or the other way round.

use std::alloc::{self, Layout};

/// Header of a UTF-8 string property. All zeros is the empty string.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawString {
    /// `capacity` bytes allocated by [`string_assign`], or null.
    pub data: *mut u8,
    pub length: u32,
    pub capacity: u32,
}

/// Header of a dynamic array property. All zeros is the empty array.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawArray {
    /// Storage for `capacity` elements allocated by [`array_resize`], or null.
    pub data: *mut u8,
    pub length: u32,
    pub capacity: u32,
}

impl RawString {
    pub const EMPTY: Self = Self {
        data: std::ptr::null_mut(),
        length: 0,
        capacity: 0,
    };

    /// The string's bytes.
    ///
    /// # Safety
    /// The header must be valid: null, or pointing at `length` initialized bytes.
    pub unsafe fn bytes(&self) -> &[u8] {
        if self.data.is_null() || self.length == 0 {
            return &[];
        }
        // SAFETY: caller contract.
        unsafe { std::slice::from_raw_parts(self.data, self.length as usize) }
    }
}

impl RawArray {
    pub const EMPTY: Self = Self {
        data: std::ptr::null_mut(),
        length: 0,
        capacity: 0,
    };
}

/// Array buffers are aligned to at least this, whatever alignment the caller reports. The
/// engine and modules may disagree on an element's alignment (glam's SIMD `Vec4` is aligned
/// to 16 while the ABI only promises 4); rounding up means both sides free a buffer with the
/// layout it was allocated with.
pub const MIN_ARRAY_ALIGN: usize = 16;

fn buffer_layout(count: usize, size: usize, align: usize) -> Option<Layout> {
    let bytes = count.checked_mul(size)?;
    Layout::from_size_align(bytes, align.max(MIN_ARRAY_ALIGN)).ok()
}

/// Replaces a string's contents with `bytes` (reusing its buffer when it fits).
///
/// # Safety
/// `string` must be a valid header whose buffer (if any) came from these functions.
pub unsafe fn string_assign(string: &mut RawString, bytes: &[u8]) {
    let Ok(length) = u32::try_from(bytes.len()) else {
        return;
    };
    if length > string.capacity {
        // SAFETY: forwarded; the old buffer is released before a new one is attached.
        unsafe { string_release(string) };
        let capacity = length.next_power_of_two().max(16);
        let layout = Layout::array::<u8>(capacity as usize).expect("small layout");
        // SAFETY: the layout has a non-zero size.
        let data = unsafe { alloc::alloc(layout) };
        if data.is_null() {
            alloc::handle_alloc_error(layout);
        }
        string.data = data;
        string.capacity = capacity;
    }
    if length > 0 {
        // SAFETY: the buffer holds at least `length` bytes and doesn't overlap `bytes`,
        // which the caller borrows separately.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), string.data, bytes.len()) };
    }
    string.length = length;
}

/// Frees a string's buffer and leaves it empty.
///
/// # Safety
/// `string` must be a valid header whose buffer (if any) came from these functions.
pub unsafe fn string_release(string: &mut RawString) {
    if !string.data.is_null() && string.capacity > 0 {
        let layout = Layout::array::<u8>(string.capacity as usize).expect("valid layout");
        // SAFETY: allocated by `string_assign` with this layout.
        unsafe { alloc::dealloc(string.data, layout) };
    }
    *string = RawString::EMPTY;
}

/// Sets an array's length. New elements are zero bytes; elements past the new length
/// are dropped without destructors (release what they own first).
///
/// # Safety
/// `array` must be a valid header whose buffer (if any) came from these functions with
/// the same element `size` and `align`.
pub unsafe fn array_resize(array: &mut RawArray, size: usize, align: usize, length: u32) -> bool {
    if length > array.capacity {
        let capacity = length.next_power_of_two().max(4);
        let (Some(new_layout), Some(old_layout)) = (
            buffer_layout(capacity as usize, size, align),
            buffer_layout(array.capacity as usize, size, align),
        ) else {
            return false;
        };
        let data = if new_layout.size() == 0 {
            std::ptr::without_provenance_mut(align.max(MIN_ARRAY_ALIGN))
        } else {
            // SAFETY: non-zero size.
            let data = unsafe { alloc::alloc_zeroed(new_layout) };
            if data.is_null() {
                alloc::handle_alloc_error(new_layout);
            }
            if !array.data.is_null() && old_layout.size() > 0 {
                // SAFETY: both buffers hold at least `length * size` bytes of the old
                // elements, and the old one came from here with `old_layout`.
                unsafe {
                    std::ptr::copy_nonoverlapping(array.data, data, array.length as usize * size);
                    alloc::dealloc(array.data, old_layout);
                }
            }
            data
        };
        array.data = data;
        array.capacity = capacity;
    } else if length > array.length && size > 0 {
        // SAFETY: the grown range lies within the capacity.
        unsafe {
            std::ptr::write_bytes(
                array.data.add(array.length as usize * size),
                0,
                (length - array.length) as usize * size,
            )
        };
    }
    array.length = length;
    true
}

/// Frees an array's buffer (without destructors for its elements) and leaves it empty.
///
/// # Safety
/// As for [`array_resize`].
pub unsafe fn array_release(array: &mut RawArray, size: usize, align: usize) {
    if !array.data.is_null()
        && let Some(layout) = buffer_layout(array.capacity as usize, size, align)
        && layout.size() > 0
    {
        // SAFETY: allocated by `array_resize` with this layout.
        unsafe { alloc::dealloc(array.data, layout) };
    }
    *array = RawArray::EMPTY;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_grow_shrink_and_free() {
        let mut s = RawString::EMPTY;
        // SAFETY: `s` only ever holds buffers from these functions.
        unsafe {
            assert_eq!(s.bytes(), b"");
            string_assign(&mut s, b"hello");
            assert_eq!(s.bytes(), b"hello");
            let first = s.data;
            string_assign(&mut s, b"bye");
            assert_eq!(
                (s.bytes(), s.data),
                (&b"bye"[..], first),
                "reuses the buffer"
            );
            string_assign(&mut s, &[b'x'; 100]);
            assert_eq!(s.bytes().len(), 100);
            string_release(&mut s);
            assert_eq!(s, RawString::EMPTY);
            string_release(&mut s);
        }
    }

    #[test]
    fn arrays_keep_elements_and_zero_new_ones() {
        let mut a = RawArray::EMPTY;
        // SAFETY: `a` holds u64 elements from these functions.
        unsafe {
            assert!(array_resize(&mut a, 8, 8, 3));
            for i in 0..3 {
                a.data.cast::<u64>().add(i).write(i as u64 + 10);
            }
            assert!(array_resize(&mut a, 8, 8, 40));
            let values: Vec<u64> = (0..40)
                .map(|i| a.data.cast::<u64>().add(i).read())
                .collect();
            assert_eq!(&values[..4], &[10, 11, 12, 0]);
            assert!(values[3..].iter().all(|&v| v == 0));
            a.data.cast::<u64>().add(39).write(7);
            assert!(array_resize(&mut a, 8, 8, 2));
            assert!(array_resize(&mut a, 8, 8, 40));
            assert_eq!(
                a.data.cast::<u64>().add(39).read(),
                0,
                "regrown elements are zero"
            );
            array_release(&mut a, 8, 8);
            assert_eq!(a, RawArray::EMPTY);
        }
    }
}
