//! Archetype tables: one column per component, one row per entity.

use std::collections::HashMap;

use crate::blob_vec::BlobVec;
use crate::component::ComponentId;
use crate::entity::Entity;

/// Identifies an archetype (a unique set of component types) within a world.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ArchetypeId(pub(crate) u32);

impl ArchetypeId {
    pub(crate) const EMPTY: ArchetypeId = ArchetypeId(0);

    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Storage for all entities that have exactly the same set of components.
pub struct Archetype {
    /// Sorted component ids; `columns[i]` stores `components[i]`.
    pub(crate) components: Box<[ComponentId]>,
    pub(crate) columns: Box<[BlobVec]>,
    pub(crate) entities: Vec<Entity>,
    pub(crate) add_edges: HashMap<ComponentId, ArchetypeId>,
    pub(crate) remove_edges: HashMap<ComponentId, ArchetypeId>,
}

impl std::fmt::Debug for Archetype {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Archetype")
            .field("components", &self.components)
            .field("entities", &self.entities.len())
            .finish()
    }
}

impl Archetype {
    pub(crate) fn new(components: Box<[ComponentId]>, columns: Box<[BlobVec]>) -> Self {
        debug_assert!(components.is_sorted());
        debug_assert_eq!(components.len(), columns.len());
        Self {
            components,
            columns,
            entities: Vec::new(),
            add_edges: HashMap::new(),
            remove_edges: HashMap::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entities.len()
    }

    pub(crate) fn column_index(&self, id: ComponentId) -> Option<usize> {
        self.components.binary_search(&id).ok()
    }

    pub(crate) fn column(&self, id: ComponentId) -> Option<&BlobVec> {
        self.column_index(id).map(|i| &self.columns[i])
    }

    pub(crate) fn has(&self, id: ComponentId) -> bool {
        self.column_index(id).is_some()
    }
}
