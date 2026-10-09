//! Destruction and soft bodies (ABI 1.43, Phase 62).
//!
//! A destructible entity stands as one body until blows break the connections between the
//! pieces its fracture asset made; the pieces still joined then fall away as bodies of their
//! own, thrown from the blow, while an anchored wall keeps its bottom. Name a destructible by
//! any of its entities: the original, a piece, or a body broken off it. On a networked client
//! a blow breaks nothing: the server decides, and its breaks reach every client.
//!
//! A soft body is its mesh on a cage of tetrahedra that squash and spring back, pushed by the
//! colliders around it and by [`Context::soft_body_impulse`].
//!
//! On an engine older than 1.43 nothing breaks and no entity is a soft body.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

/// How broken a destructible is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DestructibleState {
    pub pieces: u32,
    /// Pieces no longer on the original body.
    pub pieces_off: u32,
    pub connections: u32,
    pub broken: u32,
}

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl Context<'_> {
    /// Whether the engine has destruction and soft bodies (ABI 1.43).
    pub fn has_destruction(&self) -> bool {
        self.api().abi_minor >= ACKEE_DESTRUCTION_MINOR
    }

    /// Damages every destructible within `radius` metres of `point` by up to `amount`, less with
    /// distance: an explosion. Returns how many connections broke.
    pub fn destruction_damage_at(&mut self, point: Vec3, radius: f32, amount: f32) -> u32 {
        if !self.has_destruction() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().destruction_damage_at)(self.raw.host, raw(point), radius, amount) }
    }

    /// The same, for one destructible.
    pub fn destructible_damage(
        &mut self,
        entity: Entity,
        point: Vec3,
        radius: f32,
        amount: f32,
    ) -> u32 {
        if !self.has_destruction() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe {
            (self.api().destructible_damage)(self.raw.host, entity.0, raw(point), radius, amount)
        }
    }

    /// Breaks every connection still holding.
    pub fn destructible_shatter(&mut self, entity: Entity) -> u32 {
        if !self.has_destruction() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().destructible_shatter)(self.raw.host, entity.0) }
    }

    /// How broken a destructible is; `None` for an entity that is not one.
    pub fn destructible_state(&self, entity: Entity) -> Option<DestructibleState> {
        if !self.has_destruction() {
            return None;
        }
        let mut out = AckeeDestructibleState::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().destructible_state)(self.raw.host, entity.0, &mut out) };
        found.then_some(DestructibleState {
            pieces: out.pieces,
            pieces_off: out.pieces_off,
            connections: out.connections,
            broken: out.broken,
        })
    }

    /// The hash of a destructible's pieces and connections, to the bit; 0 for an entity that is
    /// not one.
    pub fn destructible_hash(&self, entity: Entity) -> u64 {
        if !self.has_destruction() {
            return 0;
        }
        // SAFETY: a plain call.
        unsafe { (self.api().destructible_hash)(self.raw.host, entity.0) }
    }

    /// Pushes a soft body: the particles within `radius` of `point` share `impulse`.
    pub fn soft_body_impulse(
        &mut self,
        entity: Entity,
        point: Vec3,
        radius: f32,
        impulse: Vec3,
    ) -> bool {
        // SAFETY: a plain call.
        self.has_destruction()
            && unsafe {
                (self.api().soft_body_impulse)(
                    self.raw.host,
                    entity.0,
                    raw(point),
                    radius,
                    raw(impulse),
                )
            }
    }

    /// A soft body's volume now over its volume at rest; `None` for an entity that is not one.
    pub fn soft_body_volume(&self, entity: Entity) -> Option<f32> {
        if !self.has_destruction() {
            return None;
        }
        // SAFETY: a plain call.
        let ratio = unsafe { (self.api().soft_body_volume)(self.raw.host, entity.0) };
        (ratio >= 0.0).then_some(ratio)
    }

    /// How much a soft body's edges and volume give (0 is rigid).
    pub fn soft_body_set_compliance(&mut self, entity: Entity, edge: f32, volume: f32) -> bool {
        // SAFETY: a plain call.
        self.has_destruction()
            && unsafe {
                (self.api().soft_body_set_compliance)(self.raw.host, entity.0, edge, volume)
            }
    }
}
