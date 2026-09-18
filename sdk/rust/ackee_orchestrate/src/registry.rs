//! Which entity owns this module's Orchestrate program, in each world.
//!
//! A module library is loaded once per process, but its components live in worlds: a game, the
//! editor's play-in-editor session with a client world beside it, several worlds in one test.
//! One Orchestrate program — one Tokio runtime, its workers, events, tasks and landlines —
//! belongs to a *world*, not to an entity and not to the process. So the owner is recorded per
//! world, keyed on [`Context::world_id`](ackee::Context::world_id), which the engine promises
//! is unique in the process and never reused.
//!
//! This map is the module library's own: two different Orchestrate modules in one world each
//! get their own program, which is what "one program per module per world" means.
//!
//! An entry lives exactly as long as the session that claimed it. Every path that stops a
//! program — end of play, a failed start or tick, `stop_orch()`, dropping the component during
//! hot reload — releases it, so a world whose Orchestrator goes away can have a new one.

use std::collections::BTreeMap;
use std::sync::Mutex;

use ackee::Entity;

/// The world a program belongs to, as the engine numbers them.
pub(crate) type WorldId = u64;

/// Owners by world. A `BTreeMap` keeps the (very few) entries in a predictable order for logs
/// and tests.
static OWNERS: Mutex<BTreeMap<WorldId, u64>> = Mutex::new(BTreeMap::new());

fn owners() -> std::sync::MutexGuard<'static, BTreeMap<WorldId, u64>> {
    // A panic while holding this lock would only have left the map as it was found.
    OWNERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// What [`claim`] decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Claim {
    /// This entity now owns the world's program and may start it.
    Granted,
    /// Another entity owns it; this component must not start a second one.
    Taken { owner: Entity },
}

/// Claims the world's program for `entity`, or reports who already has it.
///
/// Claiming again from the entity that already owns it is granted, so a session that begins,
/// stops and begins again in the same world keeps working.
pub(crate) fn claim(world: WorldId, entity: Entity) -> Claim {
    let mut owners = owners();
    match owners.get(&world) {
        Some(&owner) if owner != entity.to_bits() => Claim::Taken {
            owner: Entity::from_bits(owner),
        },
        _ => {
            owners.insert(world, entity.to_bits());
            Claim::Granted
        }
    }
}

/// Releases the world's program if `entity` is the one holding it. Releasing a claim this
/// entity does not hold does nothing, so a duplicate component cannot evict the real owner.
pub(crate) fn release(world: WorldId, entity: Entity) {
    let mut owners = owners();
    if owners.get(&world) == Some(&entity.to_bits()) {
        owners.remove(&world);
    }
}

/// The entity that owns the world's program, for tests and diagnostics.
#[cfg(test)]
pub(crate) fn owner(world: WorldId) -> Option<Entity> {
    owners().get(&world).copied().map(Entity::from_bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Worlds are numbered per process; tests take their own range so they never collide.
    fn world(n: u64) -> WorldId {
        1_000_000 + n
    }

    fn entity(bits: u64) -> Entity {
        Entity::from_bits(bits)
    }

    #[test]
    fn the_first_claim_in_a_world_wins_and_the_second_is_told_who_has_it() {
        let (w, first, second) = (world(1), entity(11), entity(22));
        assert_eq!(claim(w, first), Claim::Granted);
        assert_eq!(claim(w, second), Claim::Taken { owner: first });
        // The owner may claim again -- stopping and starting in place is allowed.
        assert_eq!(claim(w, first), Claim::Granted);
        assert_eq!(owner(w), Some(first));
        release(w, first);
        assert_eq!(owner(w), None);
    }

    #[test]
    fn each_world_owns_its_own_program() {
        let (a, b, entity_a, entity_b) = (world(2), world(3), entity(1), entity(2));
        assert_eq!(claim(a, entity_a), Claim::Granted);
        // A different world is not blocked by the first world's owner.
        assert_eq!(claim(b, entity_b), Claim::Granted);
        assert_eq!(owner(a), Some(entity_a));
        assert_eq!(owner(b), Some(entity_b));
        // Releasing one leaves the other alone.
        release(a, entity_a);
        assert_eq!(owner(a), None);
        assert_eq!(owner(b), Some(entity_b));
        release(b, entity_b);
    }

    #[test]
    fn a_duplicate_cannot_release_the_owners_claim() {
        let (w, owner_entity, duplicate) = (world(4), entity(7), entity(8));
        assert_eq!(claim(w, owner_entity), Claim::Granted);
        assert_eq!(
            claim(w, duplicate),
            Claim::Taken {
                owner: owner_entity
            }
        );
        release(w, duplicate);
        assert_eq!(owner(w), Some(owner_entity), "the owner still has it");
        release(w, owner_entity);
        assert_eq!(owner(w), None);
        // With the world free, what was the duplicate can now own it.
        assert_eq!(claim(w, duplicate), Claim::Granted);
        release(w, duplicate);
    }
}
