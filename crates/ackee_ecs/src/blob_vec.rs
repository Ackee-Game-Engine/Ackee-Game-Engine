//! A type-erased, growable array of equally sized values.

use std::alloc::{self, Layout};
use std::cell::UnsafeCell;
use std::ptr::{self, NonNull};

use crate::change::ComponentTicks;

/// Destructor for a component value, called with a pointer to the value.
///
/// `extern "C"` so C++ gameplay modules can supply destructors directly. It must
/// not unwind; a panic inside a Rust drop reached through this function aborts.
pub type DropFn = unsafe extern "C" fn(*mut u8);

pub(crate) struct BlobVec {
    item_layout: Layout,
    drop: Option<DropFn>,
    data: NonNull<u8>,
    len: usize,
    capacity: usize,
    /// When each value was added and last changed, parallel to the values. The cells
    /// let a query mark a row as changed through a shared borrow of the archetype.
    ticks: Vec<UnsafeCell<ComponentTicks>>,
}

// SAFETY: a BlobVec only stores component values, which must be Send + Sync:
// Rust components through the `Component` trait bound, foreign components by
// the contract of `ComponentDescriptor::new_foreign`. Tick cells are only written
// by queries that hold the world exclusively.
unsafe impl Send for BlobVec {}
// SAFETY: see the `Send` impl above.
unsafe impl Sync for BlobVec {}

impl BlobVec {
    pub(crate) fn new(item_layout: Layout, drop: Option<DropFn>) -> Self {
        let data = NonNull::new(ptr::without_provenance_mut::<u8>(item_layout.align()))
            .expect("alignment is never zero");
        // Zero-sized values never need an allocation.
        let capacity = if item_layout.size() == 0 {
            usize::MAX
        } else {
            0
        };
        Self {
            item_layout,
            drop,
            data,
            len: 0,
            capacity,
            ticks: Vec::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The size of one value in bytes.
    pub(crate) fn item_size(&self) -> usize {
        self.item_layout.size()
    }

    /// Moves every value into a new vec of `layout` through `migrate`, keeping each row's ticks,
    /// and returns it. This vec is left empty and its values are **not** dropped: `migrate`
    /// takes each one over (Phase 26's re-layout).
    ///
    /// # Safety
    /// For each row, `migrate(old, new)` must leave a valid value of the new type at `new`
    /// (`layout.size()` bytes, aligned to `layout.align()`), and take ownership of the old value
    /// at `old`; `drop` must destroy one value of the new type.
    pub(crate) unsafe fn relayout(
        &mut self,
        layout: Layout,
        drop: Option<DropFn>,
        migrate: &mut dyn FnMut(*const u8, *mut u8),
    ) -> BlobVec {
        let mut out = BlobVec::new(layout, drop);
        // One aligned scratch value to migrate into before moving it into the column.
        let scratch_layout = Layout::from_size_align(layout.size().max(1), layout.align())
            .expect("a component layout is valid");
        // SAFETY: the scratch layout has a non-zero size.
        let scratch = unsafe { alloc::alloc_zeroed(scratch_layout) };
        if scratch.is_null() {
            alloc::handle_alloc_error(scratch_layout);
        }
        for row in 0..self.len {
            // SAFETY: row < len; the scratch value is valid for writes of the new layout, and
            // `push` takes the migrated value over (caller contract).
            unsafe {
                migrate(self.ptr_at(row), scratch);
                out.push(scratch, 0);
            }
            out.ticks[row] = UnsafeCell::new(self.ticks(row));
        }
        // SAFETY: allocated just above with this layout.
        unsafe { alloc::dealloc(scratch, scratch_layout) };
        // The old values were moved out by `migrate`; forget them.
        self.len = 0;
        self.ticks.clear();
        out
    }

    /// Pointer to the first element; valid for `len` elements.
    pub(crate) fn data_ptr(&self) -> NonNull<u8> {
        self.data
    }

    /// Pointer to the first tick cell; valid for `len` cells, which may be written
    /// through (they are `UnsafeCell`s).
    pub(crate) fn ticks_ptr(&self) -> NonNull<ComponentTicks> {
        NonNull::from(self.ticks.as_slice())
            .cast::<UnsafeCell<ComponentTicks>>()
            .cast()
    }

    /// The ticks of the element at `row`.
    pub(crate) fn ticks(&self, row: usize) -> ComponentTicks {
        // SAFETY: nothing else holds a reference into the cell; values are copied out.
        unsafe { *self.ticks[row].get() }
    }

    /// Records that the element at `row` changed at `tick`.
    pub(crate) fn mark_changed(&mut self, row: usize, tick: u64) {
        self.ticks[row].get_mut().changed = tick;
    }

    /// Pointer to the element at `row`.
    pub(crate) fn get_ptr(&self, row: usize) -> NonNull<u8> {
        assert!(
            row < self.len,
            "BlobVec index {row} out of bounds (len {})",
            self.len
        );
        // SAFETY: row < len <= capacity, so the offset is inside the allocation.
        unsafe { NonNull::new_unchecked(self.ptr_at(row)) }
    }

    /// Moves the value at `src` into a new element at the end, added at `tick`.
    ///
    /// # Safety
    /// `src` must point to a valid value of this vec's item type. Ownership of that
    /// value moves into the vec: the caller must not use or drop it afterwards.
    pub(crate) unsafe fn push(&mut self, src: *const u8, tick: u64) {
        self.reserve_one();
        // SAFETY: reserve_one guarantees room for one more element at `len`, and
        // the caller guarantees `src` is valid for `item_layout.size()` bytes.
        unsafe { ptr::copy_nonoverlapping(src, self.ptr_at(self.len), self.item_layout.size()) };
        self.len += 1;
        self.ticks.push(UnsafeCell::new(ComponentTicks::new(tick)));
    }

    /// Drops the value at `row` and replaces it with the value at `src`, changed at `tick`.
    ///
    /// # Safety
    /// `row < len`, and `src` must satisfy the requirements of [`BlobVec::push`].
    pub(crate) unsafe fn replace(&mut self, row: usize, src: *const u8, tick: u64) {
        debug_assert!(row < self.len);
        // SAFETY: row < len, so the slot holds a valid, initialized value.
        let slot = unsafe { self.ptr_at(row) };
        if let Some(drop) = self.drop {
            // SAFETY: the slot holds a valid value that is dropped exactly once here.
            unsafe { drop(slot) };
        }
        // SAFETY: the slot is now logically uninitialized; `src` is valid (caller contract).
        unsafe { ptr::copy_nonoverlapping(src, slot, self.item_layout.size()) };
        self.mark_changed(row, tick);
    }

    /// Moves the value at `row` into `dst` and fills the hole with the last element,
    /// returning the moved value's ticks.
    ///
    /// # Safety
    /// `row < len`, and `dst` must be valid for writes of `item_layout.size()` bytes.
    /// The caller takes ownership of the value written to `dst`.
    pub(crate) unsafe fn swap_remove_into_ptr(
        &mut self,
        row: usize,
        dst: *mut u8,
    ) -> ComponentTicks {
        debug_assert!(row < self.len);
        let last = self.len - 1;
        let size = self.item_layout.size();
        // SAFETY: row and last are < len; `dst` is valid (caller contract) and is not
        // inside this vec's initialized elements.
        unsafe {
            ptr::copy_nonoverlapping(self.ptr_at(row), dst, size);
            if row != last {
                ptr::copy_nonoverlapping(self.ptr_at(last), self.ptr_at(row), size);
            }
        }
        self.len = last;
        self.ticks.swap_remove(row).into_inner()
    }

    /// Moves the value at `row` (and its ticks) to the end of `other`, which must have
    /// the same layout.
    ///
    /// # Safety
    /// `row < len`, and `other` must store the same component type.
    pub(crate) unsafe fn swap_remove_into(&mut self, row: usize, other: &mut BlobVec) {
        debug_assert_eq!(self.item_layout, other.item_layout);
        other.reserve_one();
        // SAFETY: `other` has room at `other.len`; `self` and `other` are distinct
        // vecs, so the destination does not overlap our elements.
        let ticks = unsafe {
            let dst = other.ptr_at(other.len);
            self.swap_remove_into_ptr(row, dst)
        };
        other.len += 1;
        other.ticks.push(UnsafeCell::new(ticks));
    }

    /// Drops the value at `row` and fills the hole with the last element.
    ///
    /// # Safety
    /// `row < len`.
    pub(crate) unsafe fn swap_remove_and_drop(&mut self, row: usize) {
        debug_assert!(row < self.len);
        let last = self.len - 1;
        self.len = last;
        // SAFETY: row and last were < the old len, so both slots are initialized.
        unsafe {
            let slot = self.ptr_at(row);
            if let Some(drop) = self.drop {
                drop(slot);
            }
            if row != last {
                ptr::copy_nonoverlapping(self.ptr_at(last), slot, self.item_layout.size());
            }
        }
        self.ticks.swap_remove(row);
    }

    /// # Safety
    /// `row <= capacity`.
    unsafe fn ptr_at(&self, row: usize) -> *mut u8 {
        // SAFETY: row <= capacity, so the offset stays within (or one past) the allocation.
        unsafe { self.data.as_ptr().add(row * self.item_layout.size()) }
    }

    fn reserve_one(&mut self) {
        if self.len < self.capacity {
            return;
        }
        // Only sized items reach this point; zero-sized items have capacity usize::MAX.
        let new_capacity = (self.capacity * 2).max(4);
        let new_layout =
            array_layout(self.item_layout, new_capacity).expect("BlobVec capacity overflow");
        let new_data = if self.capacity == 0 {
            // SAFETY: new_layout has a non-zero size because the item size is non-zero.
            unsafe { alloc::alloc(new_layout) }
        } else {
            let old_layout =
                array_layout(self.item_layout, self.capacity).expect("existing layout is valid");
            // SAFETY: `data` was allocated with `old_layout`; the new size is non-zero and
            // was validated by `array_layout`.
            unsafe { alloc::realloc(self.data.as_ptr(), old_layout, new_layout.size()) }
        };
        self.data = NonNull::new(new_data).unwrap_or_else(|| alloc::handle_alloc_error(new_layout));
        self.capacity = new_capacity;
    }
}

impl Drop for BlobVec {
    fn drop(&mut self) {
        if let Some(drop) = self.drop {
            for row in 0..self.len {
                // SAFETY: every row < len holds a valid value, dropped exactly once.
                unsafe { drop(self.ptr_at(row)) };
            }
        }
        self.len = 0;
        if self.item_layout.size() != 0 && self.capacity != 0 {
            let layout =
                array_layout(self.item_layout, self.capacity).expect("existing layout is valid");
            // SAFETY: `data` was allocated with exactly this layout.
            unsafe { alloc::dealloc(self.data.as_ptr(), layout) };
        }
    }
}

fn array_layout(item: Layout, count: usize) -> Option<Layout> {
    let size = item.size().checked_mul(count)?;
    Layout::from_size_align(size, item.align()).ok()
}
