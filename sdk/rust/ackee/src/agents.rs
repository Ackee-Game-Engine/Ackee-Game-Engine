//! Blackboards, behaviour trees, perception and environment queries (ABI 1.31, Phase 45).
//!
//! An agent's blackboard holds typed keys that its behaviour tree, its perception and every
//! language read and write the same tick. A key has one type: reading it as another, or a key
//! the blackboard lacks, answers `None`, and such a write is refused (`false`).
//!
//! A tree's external tasks are gameplay's: [`Context::behaviour_task`] names the one the tree
//! waits on and [`Context::finish_behaviour_task`] ends it.
//!
//! On an engine older than 1.31 every call does nothing and answers `false` or `None`.

use ackee_script_api::*;

use crate::context::raw_vec3;
use crate::{Context, Entity, Vec3};

/// How an agent last sensed something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sense {
    Hearing,
    Sight,
    Damage,
    /// A teammate within its team sense's radius sensed it and passed it on: the weakest
    /// (ABI 1.51; an older host reports it as [`Sense::Sight`]).
    Team,
    /// It touched it, or gameplay reported a touch: between sight and damage (ABI 1.51; an
    /// older host reports it as [`Sense::Damage`]).
    Touch,
}

/// A point an environment query found, and its score.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueryItem {
    pub position: Vec3,
    pub score: f32,
}

fn some(entity: AckeeEntity) -> Option<Entity> {
    (entity.index != 0 || entity.generation != 0).then_some(Entity(entity))
}

fn raw(entity: Option<Entity>) -> AckeeEntity {
    entity.map_or(AckeeEntity::default(), |e| e.0)
}

impl Context<'_> {
    /// Whether the host has the ABI 1.31 calls.
    pub fn has_agents(&self) -> bool {
        self.api().abi_minor >= ACKEE_AGENTS_MINOR
    }

    /// A bool key of `entity`'s blackboard.
    pub fn blackboard_bool(&self, entity: Entity, key: &str) -> Option<bool> {
        let mut value = false;
        // SAFETY: `key` is valid for its length and `value` writable.
        (self.has_agents()
            && unsafe {
                (self.api().blackboard_get_bool)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &mut value,
                )
            })
        .then_some(value)
    }

    /// An int key.
    pub fn blackboard_int(&self, entity: Entity, key: &str) -> Option<i32> {
        let mut value = 0;
        // SAFETY: as above.
        (self.has_agents()
            && unsafe {
                (self.api().blackboard_get_int)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &mut value,
                )
            })
        .then_some(value)
    }

    /// A float key.
    pub fn blackboard_float(&self, entity: Entity, key: &str) -> Option<f32> {
        let mut value = 0.0;
        // SAFETY: as above.
        (self.has_agents()
            && unsafe {
                (self.api().blackboard_get_float)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &mut value,
                )
            })
        .then_some(value)
    }

    /// A vector key.
    pub fn blackboard_vector(&self, entity: Entity, key: &str) -> Option<Vec3> {
        let mut value = AckeeVec3::default();
        // SAFETY: as above.
        (self.has_agents()
            && unsafe {
                (self.api().blackboard_get_vector)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &mut value,
                )
            })
        .then(|| Vec3::new(value.x, value.y, value.z))
    }

    /// An entity key; `None` also when it holds no entity.
    pub fn blackboard_entity(&self, entity: Entity, key: &str) -> Option<Entity> {
        let mut value = AckeeEntity::default();
        // SAFETY: as above.
        let found = self.has_agents()
            && unsafe {
                (self.api().blackboard_get_entity)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &mut value,
                )
            };
        if found { some(value) } else { None }
    }

    /// A name key.
    pub fn blackboard_name(&self, entity: Entity, key: &str) -> Option<String> {
        if !self.has_agents() {
            return None;
        }
        let mut length = 0;
        // SAFETY: as above; a null buffer only asks the length.
        let found = unsafe {
            (self.api().blackboard_get_name)(
                self.raw.host,
                entity.0,
                key.as_ptr().cast(),
                key.len(),
                std::ptr::null_mut(),
                0,
                &mut length,
            )
        };
        if !found {
            return None;
        }
        let mut buffer = vec![0u8; length];
        // SAFETY: `buffer` is writable for `length` bytes.
        unsafe {
            (self.api().blackboard_get_name)(
                self.raw.host,
                entity.0,
                key.as_ptr().cast(),
                key.len(),
                buffer.as_mut_ptr().cast(),
                length,
                &mut length,
            )
        };
        buffer.truncate(length);
        String::from_utf8(buffer).ok()
    }

    /// Writes a bool key.
    pub fn set_blackboard_bool(&mut self, entity: Entity, key: &str, value: bool) -> bool {
        // SAFETY: `key` is valid for its length.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_bool)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    value,
                )
            }
    }

    /// Writes an int key.
    pub fn set_blackboard_int(&mut self, entity: Entity, key: &str, value: i32) -> bool {
        // SAFETY: as above.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_int)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    value,
                )
            }
    }

    /// Writes a float key.
    pub fn set_blackboard_float(&mut self, entity: Entity, key: &str, value: f32) -> bool {
        // SAFETY: as above.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_float)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    value,
                )
            }
    }

    /// Writes a vector key.
    pub fn set_blackboard_vector(&mut self, entity: Entity, key: &str, value: Vec3) -> bool {
        let value = raw_vec3(value);
        // SAFETY: as above, and a readable vector.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_vector)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    &value,
                )
            }
    }

    /// Writes an entity key; `None` clears it.
    pub fn set_blackboard_entity(
        &mut self,
        entity: Entity,
        key: &str,
        value: Option<Entity>,
    ) -> bool {
        // SAFETY: as above.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_entity)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    raw(value),
                )
            }
    }

    /// Writes a name key.
    pub fn set_blackboard_name(&mut self, entity: Entity, key: &str, value: &str) -> bool {
        // SAFETY: both strings are valid for their lengths.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_set_name)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                    value.as_ptr().cast(),
                    value.len(),
                )
            }
    }

    /// Puts a key back to its type's zero. Whether the blackboard has it.
    pub fn clear_blackboard_key(&mut self, entity: Entity, key: &str) -> bool {
        // SAFETY: `key` is valid for its length.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_clear)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                )
            }
    }

    /// Whether a key holds something other than its type's zero.
    pub fn blackboard_is_set(&self, entity: Entity, key: &str) -> bool {
        // SAFETY: as above.
        self.has_agents()
            && unsafe {
                (self.api().blackboard_is_set)(
                    self.raw.host,
                    entity.0,
                    key.as_ptr().cast(),
                    key.len(),
                )
            }
    }

    /// Gives `entity` a `*.behaviour.ron` tree to run from the next fixed step.
    pub fn start_behaviour(&mut self, entity: Entity, path: &str) -> bool {
        // SAFETY: `path` is valid for its length.
        self.has_agents()
            && unsafe {
                (self.api().behaviour_start)(
                    self.raw.host,
                    entity.0,
                    path.as_ptr().cast(),
                    path.len(),
                )
            }
    }

    /// Starts or stops `entity`'s tree. Whether it has one.
    pub fn set_behaviour_running(&mut self, entity: Entity, running: bool) -> bool {
        // SAFETY: plain values.
        self.has_agents()
            && unsafe { (self.api().behaviour_set_running)(self.raw.host, entity.0, running) }
    }

    /// Whether `entity`'s tree is running.
    pub fn behaviour_running(&self, entity: Entity) -> bool {
        // SAFETY: plain values.
        self.has_agents() && unsafe { (self.api().behaviour_running)(self.raw.host, entity.0) }
    }

    /// The external task `entity`'s tree waits on.
    pub fn behaviour_task(&self, entity: Entity) -> Option<String> {
        if !self.has_agents() {
            return None;
        }
        // SAFETY: a null buffer only asks the length.
        let length = unsafe {
            (self.api().behaviour_task)(self.raw.host, entity.0, std::ptr::null_mut(), 0)
        };
        if length == 0 {
            return None;
        }
        let mut buffer = vec![0u8; length];
        // SAFETY: `buffer` is writable for `length` bytes.
        let written = unsafe {
            (self.api().behaviour_task)(self.raw.host, entity.0, buffer.as_mut_ptr().cast(), length)
        };
        buffer.truncate(written.min(length));
        String::from_utf8(buffer).ok()
    }

    /// Finishes the external task `name` of `entity`'s tree. Whether it was running.
    pub fn finish_behaviour_task(&mut self, entity: Entity, name: &str, succeeded: bool) -> bool {
        // SAFETY: `name` is valid for its length.
        self.has_agents()
            && unsafe {
                (self.api().behaviour_finish_task)(
                    self.raw.host,
                    entity.0,
                    name.as_ptr().cast(),
                    name.len(),
                    succeeded,
                )
            }
    }

    /// Makes a noise agents hear within `loudness` metres, from `instigator` if anyone.
    pub fn report_noise(&mut self, position: Vec3, loudness: f32, instigator: Option<Entity>) {
        if self.has_agents() {
            let position = raw_vec3(position);
            // SAFETY: a readable vector.
            unsafe {
                (self.api().perception_noise)(self.raw.host, &position, loudness, raw(instigator))
            };
        }
    }

    /// Tells `victim`'s perception it was hurt, by `instigator` if anyone.
    pub fn report_damage(&mut self, victim: Entity, instigator: Option<Entity>, amount: f32) {
        if self.has_agents() {
            // SAFETY: plain values.
            unsafe {
                (self.api().perception_damage)(self.raw.host, victim.0, raw(instigator), amount)
            };
        }
    }

    /// The entity `agent` is most aware of.
    pub fn perception_target(&self, agent: Entity) -> Option<Entity> {
        if !self.has_agents() {
            return None;
        }
        // SAFETY: plain values.
        some(unsafe { (self.api().perception_target)(self.raw.host, agent.0) })
    }

    /// How `agent` last sensed `source`.
    pub fn perception_sense(&self, agent: Entity, source: Entity) -> Option<Sense> {
        if !self.has_agents() {
            return None;
        }
        // SAFETY: plain values.
        match unsafe { (self.api().perception_sense)(self.raw.host, agent.0, source.0) } {
            ACKEE_SENSE_HEARING => Some(Sense::Hearing),
            ACKEE_SENSE_SIGHT => Some(Sense::Sight),
            ACKEE_SENSE_DAMAGE => Some(Sense::Damage),
            ACKEE_SENSE_TEAM => Some(Sense::Team),
            ACKEE_SENSE_TOUCH => Some(Sense::Touch),
            _ => None,
        }
    }

    /// Forgets everything `agent` remembers. Whether it perceives.
    pub fn forget_perception(&mut self, agent: Entity) -> bool {
        // SAFETY: plain values.
        self.has_agents() && unsafe { (self.api().perception_forget)(self.raw.host, agent.0) }
    }

    /// Runs the `*.query.ron` at `path` for `entity`: the points that survived its filters,
    /// best first. `None` when it does not load.
    pub fn env_query(&self, entity: Entity, path: &str) -> Option<Vec<QueryItem>> {
        if !self.has_agents() {
            return None;
        }
        let mut count = 0;
        // SAFETY: `path` is valid; no room only counts.
        let loaded = unsafe {
            (self.api().env_query)(
                self.raw.host,
                entity.0,
                path.as_ptr().cast(),
                path.len(),
                std::ptr::null_mut(),
                0,
                &mut count,
            )
        };
        if !loaded {
            return None;
        }
        let mut items = vec![AckeeQueryItem::default(); count as usize];
        // SAFETY: `items` has room for `count`.
        unsafe {
            (self.api().env_query)(
                self.raw.host,
                entity.0,
                path.as_ptr().cast(),
                path.len(),
                items.as_mut_ptr(),
                count,
                &mut count,
            )
        };
        items.truncate(count as usize);
        Some(
            items
                .into_iter()
                .map(|i| QueryItem {
                    position: Vec3::new(i.position.x, i.position.y, i.position.z),
                    score: i.score,
                })
                .collect(),
        )
    }
}
