//! Component types and their runtime descriptors.

use std::alloc::Layout;
use std::any::TypeId;
use std::collections::HashMap;

use crate::blob_vec::DropFn;
use crate::error::EcsError;

/// Marker trait for Rust component types.
///
/// Implement it explicitly (`impl Component for Health {}`); the Rust SDK's
/// `#[derive(Component)]` will generate this in Phase 2.
pub trait Component: Send + Sync + 'static {}

/// Identifies a registered component type within one [`World`](crate::World).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ComponentId(u32);

impl ComponentId {
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Runtime description of a component type: everything the ECS needs to store it.
#[derive(Clone, Debug)]
pub struct ComponentDescriptor {
    name: String,
    layout: Layout,
    drop: Option<DropFn>,
    type_id: Option<TypeId>,
}

impl ComponentDescriptor {
    /// Descriptor for a Rust component type.
    pub fn of<T: Component>() -> Self {
        Self {
            name: std::any::type_name::<T>().to_owned(),
            layout: Layout::new::<T>(),
            drop: std::mem::needs_drop::<T>().then_some(drop_as::<T> as DropFn),
            type_id: Some(TypeId::of::<T>()),
        }
    }

    /// Descriptor for a component whose type is defined outside Rust (e.g. a C++ module).
    ///
    /// # Safety
    /// - Values stored under this descriptor must be exactly `layout.size()` bytes,
    ///   require `layout.align()` alignment, and be movable by copying their bytes.
    /// - `drop`, if present, must correctly destroy one value and must not unwind.
    /// - Values must be safe to send to and share between threads.
    pub unsafe fn new_foreign(
        name: impl Into<String>,
        layout: Layout,
        drop: Option<DropFn>,
    ) -> Self {
        Self {
            name: name.into(),
            layout,
            drop,
            type_id: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn drop_fn(&self) -> Option<DropFn> {
        self.drop
    }

    /// `Some` for Rust component types, `None` for foreign ones.
    pub fn type_id(&self) -> Option<TypeId> {
        self.type_id
    }
}

unsafe extern "C" fn drop_as<T>(ptr: *mut u8) {
    // SAFETY: the ECS only calls this with a pointer to a valid, aligned `T`
    // that is dropped exactly once.
    unsafe { ptr.cast::<T>().drop_in_place() }
}

/// Registry of all component types known to a world.
#[derive(Debug, Default)]
pub struct Components {
    descriptors: Vec<ComponentDescriptor>,
    by_type: HashMap<TypeId, ComponentId>,
    by_name: HashMap<String, ComponentId>,
}

impl Components {
    pub(crate) fn register(
        &mut self,
        descriptor: ComponentDescriptor,
    ) -> Result<ComponentId, EcsError> {
        if let Some(type_id) = descriptor.type_id
            && let Some(&id) = self.by_type.get(&type_id)
        {
            return Ok(id);
        }
        // Rows are addressed at `row * size`, so a size that is not a multiple of the
        // alignment would misalign every row after the first. A Rust type's always is; a
        // layout a module describes may not be.
        let layout = descriptor.layout;
        if !layout.size().is_multiple_of(layout.align()) {
            return Err(EcsError::ComponentLayoutUnpadded(descriptor.name));
        }
        if let Some(&id) = self.by_name.get(&descriptor.name) {
            let existing = &mut self.descriptors[id.0 as usize];
            // Re-registering a foreign component with an identical layout (e.g. after a
            // module reload) keeps its id and picks up the new destructor.
            if existing.type_id.is_none() && descriptor.type_id.is_none() {
                if existing.layout != descriptor.layout {
                    return Err(EcsError::ComponentLayoutMismatch(descriptor.name));
                }
                existing.drop = descriptor.drop;
                return Ok(id);
            }
            return Err(EcsError::ComponentNameTaken(descriptor.name));
        }

        let id =
            ComponentId(u32::try_from(self.descriptors.len()).expect("too many component types"));
        if let Some(type_id) = descriptor.type_id {
            self.by_type.insert(type_id, id);
        }
        self.by_name.insert(descriptor.name.clone(), id);
        self.descriptors.push(descriptor);
        Ok(id)
    }

    pub(crate) fn get(&self, id: ComponentId) -> Option<&ComponentDescriptor> {
        self.descriptors.get(id.0 as usize)
    }

    pub(crate) fn id_of<T: 'static>(&self) -> Option<ComponentId> {
        self.by_type.get(&TypeId::of::<T>()).copied()
    }

    pub(crate) fn id_by_name(&self, name: &str) -> Option<ComponentId> {
        self.by_name.get(name).copied()
    }

    pub(crate) fn len(&self) -> usize {
        self.descriptors.len()
    }

    /// Gives a foreign type a new layout and destructor (Phase 26's re-layout), keeping its id
    /// and name.
    pub(crate) fn set_layout(
        &mut self,
        id: ComponentId,
        layout: Layout,
        drop: Option<DropFn>,
    ) -> Result<(), EcsError> {
        let descriptor = self
            .descriptors
            .get_mut(id.0 as usize)
            .ok_or(EcsError::UnknownComponent(id))?;
        if descriptor.type_id.is_some() {
            // A Rust type's layout is its type's; it cannot change while the program runs.
            return Err(EcsError::ComponentLayoutMismatch(descriptor.name.clone()));
        }
        if !layout.size().is_multiple_of(layout.align()) {
            return Err(EcsError::ComponentLayoutUnpadded(descriptor.name.clone()));
        }
        descriptor.layout = layout;
        descriptor.drop = drop;
        Ok(())
    }
}
