//! Smart objects (Phase 54e): things in the world — a chair, a door, a cover point — that
//! advertise what can be done with them, in slots an agent or the player claims, uses and lets
//! go. A behaviour graph finds one by its tags, claims a slot, walks to the slot's spot, plays
//! its animation or runs its task, and releases it; the claim is what keeps two agents off one
//! chair.

use serde::{Deserialize, Serialize};

use crate::tags::{TagQuery, TagSet};

/// One way to use an object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SlotDesc {
    pub name: String,
    /// Where the user stands, in the object's space.
    pub offset: [f32; 3],
    /// Which way the user faces, degrees about +Y in the object's space.
    pub yaw: f32,
    /// What kind of use it is (`Interaction.Sit`, `Cover.Low`): what finding filters on.
    pub tags: Vec<String>,
    /// The animation clip a user plays there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation: Option<String>,
    /// A behaviour task a user runs there, by name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

impl Default for SlotDesc {
    fn default() -> Self {
        Self {
            name: "use".to_owned(),
            offset: [0.0; 3],
            yaw: 0.0,
            tags: Vec::new(),
            animation: None,
            task: None,
        }
    }
}

/// A `smart_object` entity section.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SmartObjectDesc {
    /// Tags of the object itself (`Furniture.Chair`).
    pub tags: Vec<String>,
    pub slots: Vec<SlotDesc>,
}

/// An object's slots and who has them. Users are entity bits; 0 is free.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SmartObject {
    pub desc: SmartObjectDesc,
    claims: Vec<u64>,
}

impl SmartObject {
    pub fn new(desc: SmartObjectDesc) -> Self {
        let claims = vec![0; desc.slots.len()];
        Self { desc, claims }
    }

    /// The object's own tags.
    pub fn tags(&self) -> TagSet {
        TagSet::of(self.desc.tags.iter().cloned())
    }

    /// A slot's tags.
    pub fn slot_tags(&self, slot: usize) -> TagSet {
        TagSet::of(
            self.desc
                .slots
                .get(slot)
                .into_iter()
                .flat_map(|s| s.tags.iter().cloned()),
        )
    }

    /// Who has a slot; `None` when it is free or there is no such slot.
    pub fn user(&self, slot: usize) -> Option<u64> {
        self.claims.get(slot).copied().filter(|u| *u != 0)
    }

    /// The free slots whose tags (with the object's) match `query`.
    pub fn free_slots<'a>(&'a self, query: &'a TagQuery) -> impl Iterator<Item = usize> + 'a {
        (0..self.desc.slots.len()).filter(move |&i| {
            if self.claims[i] != 0 {
                return false;
            }
            let mut tags = self.tags();
            for tag in self.slot_tags(i).iter() {
                tags.add(tag);
            }
            query.matches(&tags)
        })
    }

    /// Claims a slot for `user`. Whether it was free (a slot already the user's is kept).
    pub fn claim(&mut self, slot: usize, user: u64) -> bool {
        match self.claims.get_mut(slot) {
            Some(claim) if *claim == 0 || *claim == user => {
                *claim = user;
                user != 0
            }
            _ => false,
        }
    }

    /// Lets a slot go, if `user` has it. Whether it did.
    pub fn release(&mut self, slot: usize, user: u64) -> bool {
        match self.claims.get_mut(slot) {
            Some(claim) if *claim == user && user != 0 => {
                *claim = 0;
                true
            }
            _ => false,
        }
    }

    /// Frees every slot whose user `alive` says is gone. How many.
    pub fn free_departed(&mut self, alive: impl Fn(u64) -> bool) -> usize {
        let mut freed = 0;
        for claim in &mut self.claims {
            if *claim != 0 && !alive(*claim) {
                *claim = 0;
                freed += 1;
            }
        }
        freed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bench() -> SmartObject {
        SmartObject::new(SmartObjectDesc {
            tags: vec!["Furniture.Bench".into()],
            slots: vec![
                SlotDesc {
                    name: "left".into(),
                    tags: vec!["Interaction.Sit".into()],
                    ..Default::default()
                },
                SlotDesc {
                    name: "right".into(),
                    tags: vec!["Interaction.Sit".into()],
                    ..Default::default()
                },
            ],
        })
    }

    #[test]
    fn two_agents_never_claim_one_slot() {
        let mut bench = bench();
        assert!(bench.claim(0, 11));
        assert!(!bench.claim(0, 12), "taken");
        assert!(bench.claim(0, 11), "already yours");
        assert!(bench.claim(1, 12));
        let sit = TagQuery {
            all: vec!["Interaction.Sit".into(), "Furniture".into()],
            ..Default::default()
        };
        assert_eq!(bench.free_slots(&sit).count(), 0);
        assert!(!bench.release(0, 12), "not yours");
        assert!(bench.release(0, 11));
        assert_eq!(bench.free_slots(&sit).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn a_claimed_slot_is_freed_when_its_user_despawns() {
        let mut bench = bench();
        bench.claim(0, 11);
        bench.claim(1, 12);
        assert_eq!(bench.free_departed(|user| user == 12), 1);
        assert_eq!(bench.user(0), None);
        assert_eq!(bench.user(1), Some(12));
    }
}
