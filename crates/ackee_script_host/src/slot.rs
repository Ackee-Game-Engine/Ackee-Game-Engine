//! The ECS-side representation of a script component.

use std::alloc::{self, Layout};
use std::ptr::NonNull;

use ackee_ecs::ComponentId;
use ackee_reflect::{EventDesc, FieldDesc, FunctionDesc};
use ackee_script_api::{
    AckeeCallbackFn, AckeeClientFn, AckeeConstructFn, AckeeDestructFn, AckeeInvokeFn,
    AckeeRepNotifyFn, AckeeTickFn,
};

/// Function pointers into the currently loaded module code for a type.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScriptVTable {
    pub(crate) construct: AckeeConstructFn,
    pub(crate) destruct: AckeeDestructFn,
    pub(crate) on_begin_play: Option<AckeeCallbackFn>,
    pub(crate) on_tick: Option<AckeeTickFn>,
    pub(crate) on_end_play: Option<AckeeCallbackFn>,
    pub(crate) on_fixed_tick: Option<AckeeTickFn>,
    pub(crate) on_rep_notify: Option<AckeeRepNotifyFn>,
    pub(crate) on_client_connected: Option<AckeeClientFn>,
    pub(crate) on_client_disconnected: Option<AckeeClientFn>,
}

/// Host-owned record for one script component type. Never freed or moved.
#[derive(Debug)]
pub(crate) struct ScriptType {
    pub(crate) qualified_name: String,
    pub(crate) component_id: ComponentId,
    #[allow(dead_code)]
    pub(crate) module: usize,
    pub(crate) layout: Layout,
    pub(crate) fields: Vec<FieldDesc>,
    /// Functions with their module entry points (replaced on reload with the vtable).
    pub(crate) functions: Vec<(FunctionDesc, AckeeInvokeFn)>,
    pub(crate) events: Vec<EventDesc>,
    /// `None` once the type's module is unloaded or the type was removed by a reload.
    pub(crate) vtable: Option<ScriptVTable>,
    /// Set for graph components: the host builds, runs and destroys their objects.
    pub(crate) graph: Option<std::sync::Arc<crate::graph::GraphRuntime>>,
    /// ABI 1.9 `ACKEE_COMPONENT_PARALLEL`: the type's ticks run in row chunks on the engine's
    /// workers instead of one after another on the calling thread.
    pub(crate) parallel: bool,
    /// The ABI minor its module was built against (see `ComponentDef::abi_minor`).
    pub(crate) abi_minor: u32,
}

/// Stored in the ECS for each script component.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScriptSlot {
    /// Heap object constructed by module code, or null while a reload is in progress.
    pub(crate) object: *mut u8,
    pub(crate) ty: *const ScriptType,
    /// Whether `on_begin_play` has been called.
    pub(crate) begun: bool,
}

pub(crate) fn allocate(layout: Layout) -> NonNull<u8> {
    let layout = nonzero(layout);
    // SAFETY: the layout has a non-zero size.
    let ptr = unsafe { alloc::alloc(layout) };
    NonNull::new(ptr).unwrap_or_else(|| alloc::handle_alloc_error(layout))
}

/// # Safety
/// `ptr` must come from [`allocate`] with the same layout and hold no live object.
pub(crate) unsafe fn deallocate(ptr: NonNull<u8>, layout: Layout) {
    // SAFETY: caller contract.
    unsafe { alloc::dealloc(ptr.as_ptr(), nonzero(layout)) }
}

fn nonzero(layout: Layout) -> Layout {
    Layout::from_size_align(layout.size().max(1), layout.align()).expect("validated at load")
}

/// Destructs (if the module is still loaded) and frees an object.
///
/// # Safety
/// `object` must be a live object created for `ty`, and must not be used afterwards.
pub(crate) unsafe fn destroy_object(object: *mut u8, ty: *const ScriptType) {
    let Some(object) = NonNull::new(object) else {
        return;
    };
    // SAFETY: type records are never freed.
    let ty = unsafe { &*ty };
    if let Some(graph) = &ty.graph {
        // SAFETY: the object was built for this graph type and is not used again.
        unsafe { crate::graph::destruct(graph, object.as_ptr()) };
    } else if let Some(vtable) = ty.vtable {
        // SAFETY: the object is live and of this type.
        unsafe { (vtable.destruct)(object.as_ptr().cast()) };
    }
    // SAFETY: allocated by `allocate` with this type's layout.
    unsafe { deallocate(object, ty.layout) };
}

/// ECS drop function for [`ScriptSlot`] components.
pub(crate) unsafe extern "C" fn drop_slot(slot: *mut u8) {
    // SAFETY: the ECS calls this with a pointer to a live `ScriptSlot`, exactly once.
    unsafe {
        let slot = slot.cast::<ScriptSlot>().read();
        destroy_object(slot.object, slot.ty);
    }
}
