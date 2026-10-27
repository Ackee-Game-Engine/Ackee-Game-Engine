//! The [`Replicated`] component: an entity the server sends to clients.

use ackee_ecs::Component;
use ackee_scene::format::{PredictDesc, RelevancyDesc, ReplicatedDesc};

use crate::transport::PeerId;

/// Who controls a replicated entity: the server, or the client that owns it (its player).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Owner {
    #[default]
    Server,
    Client(PeerId),
}

/// The owner a networked spawn asked for (`net_spawn`), given to the entity's
/// [`Replicated`] once its prefab is instantiated, then removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnOwner(pub Owner);

impl ackee_ecs::Component for SpawnOwner {}

/// Which clients an entity is sent to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Relevancy {
    /// Everyone.
    Always,
    /// Clients whose player is within this many metres.
    Distance(f32),
    /// Only its owner.
    OwnerOnly,
}

/// Whether a client simulates an entity ahead of the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Predict {
    /// Shown as the server says.
    #[default]
    None,
    /// The owning client predicts it from its own input and reconciles with the server.
    Owner,
}

/// Marks an entity the server replicates to clients, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Replicated {
    pub owner: Owner,
    pub relevancy: Relevancy,
    /// Its weight when the snapshot byte budget is shared out; 1 is normal.
    pub priority: f32,
    /// Show remote copies interpolated between snapshots.
    pub interpolate: bool,
    pub predict: Predict,
}

impl Component for Replicated {}

impl Default for Replicated {
    fn default() -> Self {
        Self {
            owner: Owner::Server,
            relevancy: Relevancy::Always,
            priority: 1.0,
            interpolate: true,
            predict: Predict::None,
        }
    }
}

impl Replicated {
    /// The component a scene entity asks for. Scenes cannot name an owner: it is the server
    /// until gameplay hands the entity to a client.
    pub fn from_desc(desc: &ReplicatedDesc) -> Self {
        let mut replicated = Self::default();
        replicated.apply_desc(desc);
        replicated
    }

    /// Sets everything but the owner from `desc`.
    pub fn apply_desc(&mut self, desc: &ReplicatedDesc) {
        self.relevancy = match desc.relevancy {
            RelevancyDesc::Always => Relevancy::Always,
            RelevancyDesc::Distance => Relevancy::Distance(desc.distance.max(0.0)),
            RelevancyDesc::OwnerOnly => Relevancy::OwnerOnly,
        };
        self.priority = desc.priority.max(0.0);
        self.interpolate = desc.interpolate;
        self.predict = match desc.predict {
            PredictDesc::None => Predict::None,
            PredictDesc::Owner => Predict::Owner,
        };
    }

    /// The scene description of these settings (the owner is not part of it).
    pub fn to_desc(&self) -> ReplicatedDesc {
        let defaults = ReplicatedDesc::default();
        let (relevancy, distance) = match self.relevancy {
            Relevancy::Always => (RelevancyDesc::Always, defaults.distance),
            Relevancy::Distance(distance) => (RelevancyDesc::Distance, distance),
            Relevancy::OwnerOnly => (RelevancyDesc::OwnerOnly, defaults.distance),
        };
        ReplicatedDesc {
            relevancy,
            distance,
            priority: self.priority,
            interpolate: self.interpolate,
            predict: match self.predict {
                Predict::None => PredictDesc::None,
                Predict::Owner => PredictDesc::Owner,
            },
        }
    }

    /// Whether `peer` owns the entity.
    pub fn is_owned_by(&self, peer: PeerId) -> bool {
        self.owner == Owner::Client(peer)
    }
}

/// The replication groups an entity is in (Phase 88c), as a mask of up to 64 groups the game
/// names. A grouped entity goes only to clients that see one of its groups
/// ([`Snapshotter::set_groups`](crate::Snapshotter::set_groups)) and to its owner: a team's
/// markers to the team, a room's contents to whoever is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NetGroups(pub u64);

impl Component for NetGroups {}

impl NetGroups {
    /// The mask with group `index` (0 to 63) set.
    pub const fn group(index: u32) -> u64 {
        1u64 << (index & 63)
    }
}

/// A replicated entity that has gone to sleep (Phase 88c): the server stops reading its
/// values, and clients keep what they were last sent until it wakes (the component is removed)
/// or is flushed ([`Dormant::flush`]), which sends its values as they are then and sleeps
/// again. For the many things in a level that rarely change: doors, pickups, props at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Dormant {
    /// Counts flushes; each one is a new set of frozen values.
    pub epoch: u32,
}

impl Component for Dormant {}

impl Dormant {
    /// Sends the entity's values as they are now, then sleeps again.
    pub fn flush(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_round_trip() {
        let desc = ReplicatedDesc {
            relevancy: RelevancyDesc::Distance,
            distance: 30.0,
            priority: 2.5,
            interpolate: false,
            predict: PredictDesc::Owner,
        };
        let replicated = Replicated::from_desc(&desc);
        assert_eq!(replicated.owner, Owner::Server);
        assert_eq!(replicated.relevancy, Relevancy::Distance(30.0));
        assert_eq!(replicated.priority, 2.5);
        assert!(!replicated.interpolate);
        assert_eq!(replicated.predict, Predict::Owner);
        assert_eq!(replicated.to_desc(), desc);

        let plain = Replicated::from_desc(&ReplicatedDesc::default());
        assert_eq!(plain, Replicated::default());
        assert_eq!(plain.to_desc(), ReplicatedDesc::default());
    }

    #[test]
    fn owners_and_negative_values() {
        let mut replicated = Replicated::default();
        assert!(!replicated.is_owned_by(PeerId(3)));
        replicated.owner = Owner::Client(PeerId(3));
        assert!(replicated.is_owned_by(PeerId(3)));
        assert!(!replicated.is_owned_by(PeerId(4)));
        replicated.apply_desc(&ReplicatedDesc {
            relevancy: RelevancyDesc::Distance,
            distance: -5.0,
            priority: -1.0,
            ..ReplicatedDesc::default()
        });
        assert_eq!(
            replicated.owner,
            Owner::Client(PeerId(3)),
            "the owner stays"
        );
        assert_eq!(replicated.relevancy, Relevancy::Distance(0.0));
        assert_eq!(replicated.priority, 0.0);
    }
}
