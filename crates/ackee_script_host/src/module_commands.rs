//! What modules queue through `command_spawn` to `command_despawn` (ABI 1.52): structural changes
//! made with data components, applied later in a fixed order.
//!
//! A system's queue is applied in the stage's serial order, after the systems of its layer have
//! finished; a parallel system's pieces each have their own, applied in piece order; a
//! behaviour's at the end of the update, as its despawns are. So the ids spawned entities get
//! never depend on which thread finished first.
//!
//! A spawn returns a **placeholder**: an entity whose generation is 0 (which no live entity has)
//! and whose index has its top bit set (so the zeroed "no entity" is never one) plus its place
//! among the queue's spawns. Later commands of the same queue, and entity fields of the values
//! they carry, may name it; it becomes the real entity when the queue is applied. A placeholder
//! from another queue, or one from a spawn that failed, names nothing.

use ackee_ecs::{ComponentId, Entity, World};
use ackee_script_api::AckeeEntity;

use crate::data::Value;

/// The top bit of a placeholder's index.
pub(crate) const PLACEHOLDER_BIT: u32 = 1 << 31;

/// One value a command carries, with where its entities are.
pub(crate) struct QueuedValue {
    pub(crate) component: ComponentId,
    pub(crate) value: Value,
    /// Byte offsets of the entities in the value, for remapping placeholders.
    pub(crate) entities: Vec<usize>,
}

pub(crate) enum ModuleCommand {
    Spawn(Vec<QueuedValue>),
    Insert(AckeeEntity, QueuedValue),
    Remove(AckeeEntity, ComponentId),
    Despawn(AckeeEntity),
    /// An event with its data, on an entity or (the zeroed one) on the whole world.
    Event(AckeeEntity, String, Vec<u8>),
}

/// One queue: what one system run, one piece of one, or one batch of callbacks queued.
#[derive(Default)]
pub(crate) struct ModuleCommands {
    commands: Vec<ModuleCommand>,
    spawns: u32,
}

impl ModuleCommands {
    pub(crate) fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Queues a spawn and returns its placeholder.
    pub(crate) fn spawn(&mut self, values: Vec<QueuedValue>) -> AckeeEntity {
        let index = self.spawns;
        self.spawns += 1;
        self.commands.push(ModuleCommand::Spawn(values));
        AckeeEntity {
            index: PLACEHOLDER_BIT | index,
            generation: 0,
        }
    }

    pub(crate) fn push(&mut self, command: ModuleCommand) {
        self.commands.push(command);
    }

    /// Applies the queue in order. `despawn` despawns one entity the way the caller's world
    /// wants it (a script host ends its behaviours' play and takes its children).
    pub(crate) fn apply(self, world: &mut World, despawn: &mut dyn FnMut(&mut World, Entity)) {
        let mut spawned: Vec<Option<Entity>> = Vec::with_capacity(self.spawns as usize);
        for command in self.commands {
            match command {
                ModuleCommand::Spawn(mut values) => {
                    for value in &mut values {
                        remap_value(value, &spawned);
                    }
                    let pairs: Vec<_> = values
                        .iter()
                        .map(|v| {
                            (
                                v.component,
                                std::ptr::NonNull::new(v.value.as_ptr().cast_mut())
                                    .expect("a value's buffer is never null"),
                            )
                        })
                        .collect();
                    // SAFETY: each value is a valid value of its data component (copied from
                    // the module with the type's size); data components are moved by copying
                    // bytes, so the buffers keep nothing the world takes over.
                    match unsafe { world.spawn_by_ids(&pairs) } {
                        Ok(entity) => spawned.push(Some(entity)),
                        Err(error) => {
                            ackee_core::log::warn!(target: "script", %error, "a queued spawn was refused");
                            spawned.push(None);
                        }
                    }
                }
                ModuleCommand::Insert(entity, mut value) => {
                    let Some(entity) = resolve(entity, &spawned) else {
                        continue;
                    };
                    remap_value(&mut value, &spawned);
                    let ptr = std::ptr::NonNull::new(value.value.as_ptr().cast_mut())
                        .expect("a value's buffer is never null");
                    // SAFETY: as for a spawn.
                    let inserted =
                        unsafe { world.insert_by_ids(entity, &[(value.component, ptr)]) };
                    if let Err(error) = inserted
                        && world.is_alive(entity)
                    {
                        ackee_core::log::warn!(target: "script", %error, "a queued insert was refused");
                    }
                }
                ModuleCommand::Remove(entity, component) => {
                    if let Some(entity) = resolve(entity, &spawned) {
                        world.remove_by_id(entity, component);
                    }
                }
                ModuleCommand::Despawn(entity) => {
                    if let Some(entity) = resolve(entity, &spawned)
                        && world.is_alive(entity)
                    {
                        despawn(world, entity);
                    }
                }
                ModuleCommand::Event(entity, name, data) => {
                    if entity == AckeeEntity::default() {
                        world.send_event(None, &name, &data);
                    } else if let Some(entity) = resolve(entity, &spawned)
                        && world.is_alive(entity)
                    {
                        world.send_event(Some(entity), &name, &data);
                    }
                }
            }
        }
    }
}

/// The entity a command names: a placeholder becomes what its spawn made.
fn resolve(entity: AckeeEntity, spawned: &[Option<Entity>]) -> Option<Entity> {
    if entity.generation == 0 && entity.index & PLACEHOLDER_BIT != 0 {
        return spawned
            .get((entity.index & !PLACEHOLDER_BIT) as usize)
            .copied()
            .flatten();
    }
    Some(crate::from_abi_entity(entity))
}

/// Rewrites the placeholders among a value's entity fields; one whose spawn has not been
/// applied (or failed) becomes no entity.
fn remap_value(value: &mut QueuedValue, spawned: &[Option<Entity>]) {
    let base = value.value.as_mut_ptr();
    for &offset in &value.entities {
        // SAFETY: the offsets were taken from the type's fields, inside the value.
        unsafe {
            let at = base.add(offset).cast::<AckeeEntity>();
            let entity = at.read_unaligned();
            if entity.generation == 0 && entity.index & PLACEHOLDER_BIT != 0 {
                let real = resolve(entity, spawned).map_or(
                    AckeeEntity {
                        index: 0,
                        generation: 0,
                    },
                    crate::to_abi_entity,
                );
                at.write_unaligned(real);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::alloc::Layout;

    fn register(world: &mut World) -> ComponentId {
        // SAFETY: plain data: an entity and a float.
        let descriptor = unsafe {
            ackee_ecs::ComponentDescriptor::new_foreign(
                "test.Link",
                Layout::new::<[u32; 4]>(),
                None,
            )
        };
        world.register_component_descriptor(descriptor).unwrap()
    }

    fn link(target: AckeeEntity, id: ComponentId) -> QueuedValue {
        let bytes: [u32; 4] = [target.index, target.generation, 7, 0];
        // SAFETY: four u32s viewed as bytes.
        let raw = unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), 16) };
        QueuedValue {
            component: id,
            value: Value::from_bytes(raw),
            entities: vec![0],
        }
    }

    #[test]
    fn placeholders_become_the_entities_their_spawns_made() {
        let mut world = World::new();
        let id = register(&mut world);
        let mut queue = ModuleCommands::default();
        let none = AckeeEntity {
            index: 0,
            generation: 0,
        };
        let first = queue.spawn(vec![link(none, id)]);
        // The second points at the first through its entity field.
        let second = queue.spawn(vec![link(first, id)]);
        assert_eq!(second.generation, 0);
        queue.push(ModuleCommand::Insert(second, link(first, id)));
        queue.apply(&mut world, &mut |w, e| {
            w.despawn(e);
        });
        let entities = world.entities_with(id);
        assert_eq!(entities.len(), 2);
        let read = |e: Entity| {
            // SAFETY: the column holds four u32s.
            unsafe { world.get_by_id(e, id).unwrap().cast::<[u32; 4]>().read() }
        };
        assert_eq!(read(entities[0])[..2], [0, 0], "no entity stays no entity");
        assert_eq!(
            read(entities[1])[..2],
            [entities[0].index(), entities[0].generation()],
            "the placeholder in the field became the first spawn"
        );
    }

    #[test]
    fn a_placeholder_from_another_queue_names_nothing() {
        let mut world = World::new();
        let id = register(&mut world);
        let mut other = ModuleCommands::default();
        let foreign = other.spawn(Vec::new());
        let mut queue = ModuleCommands::default();
        queue.push(ModuleCommand::Despawn(foreign));
        queue.push(ModuleCommand::Insert(foreign, link(foreign, id)));
        let mut despawned = 0;
        queue.apply(&mut world, &mut |_, _| despawned += 1);
        assert_eq!(despawned, 0);
        assert_eq!(world.entity_count(), 0);
    }
}
