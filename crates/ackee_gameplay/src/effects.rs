//! Effects (Phase 54b): `*.effect.ron` assets that change attributes and grant tags — instantly
//! (damage), for a time (a burn) or until taken away (an aura) — and stack by rule.
//!
//! **Prediction.** A client may apply an effect it expects the server to apply (its own shot's
//! damage) as *predicted*. When the server's word arrives the client confirms it, keeping it as
//! it is, or rejects it, which takes it away *and undoes what it did to bases*, so the attribute
//! is where it would have been had the effect never landed — the same correction movement gets.
//! A prediction made at a known fixed tick ([`Effects::apply_predicted_at`]) is settled by the
//! engine as movement is: confirmed when the server's state for that tick agrees, rejected and
//! re-simulated when it does not ([`Effects::confirm_through`], [`Effects::reject_predictions`]),
//! or superseded by the server's state for an entity the client does not predict
//! ([`Effects::supersede_through`], [`Effects::replay_after`]). These are building blocks:
//! abilities, costs and cooldowns stay in game code.

use serde::{Deserialize, Serialize};

use crate::attributes::{Attributes, ModOp, Modifier};
use crate::tags::TagSet;

/// The suffix of an effect file.
pub const EFFECT_SUFFIX: &str = ".effect.ron";

/// How long an effect lasts.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum EffectDuration {
    /// Its modifiers change the bases at once (an `Add` of −10 health is 10 damage) and it is
    /// gone. Multiplies and overrides scale or set the base.
    Instant,
    /// Its modifiers hold for this many seconds.
    Timed(f32),
    /// Its modifiers hold until it is taken away.
    Permanent,
}

/// What applying an effect that is already there does.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Stacking {
    /// Each application is its own instance.
    Independent,
    /// One instance; another application restarts its time.
    Refresh,
    /// One instance whose modifiers count `stacks` times, up to `max`; another application
    /// adds a stack and restarts its time.
    Stack { max: u32 },
}

/// `*.effect.ron`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectDesc {
    pub duration: EffectDuration,
    #[serde(default)]
    pub modifiers: Vec<Modifier>,
    /// Tags the target carries while the effect lasts.
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "independent")]
    pub stacking: Stacking,
    /// For a timed or permanent effect: also apply its modifiers to the bases every this many
    /// seconds (a burn's damage over time), instead of holding them as modifiers.
    #[serde(default)]
    pub period: Option<f32>,
}

fn independent() -> Stacking {
    Stacking::Independent
}

impl EffectDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
}

/// An effect in force on an entity.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveEffect {
    pub id: u64,
    /// The asset it came from, by path: what stacking is keyed by.
    pub asset: String,
    pub desc: EffectDesc,
    /// Seconds left, for a timed effect.
    pub remaining: f32,
    pub stacks: u32,
    /// Seconds to its next period.
    pub until_period: f32,
    /// A client's guess the server has not confirmed yet.
    pub predicted: bool,
    /// What it did to bases, so a rejected prediction can be undone: (attribute, before).
    pub base_changes: Vec<(String, f32)>,
}

/// A predicted instant effect: it leaves no instance behind, so what it did is kept here until
/// the server's word comes.
#[derive(Debug, Clone, PartialEq)]
struct PendingInstant {
    id: u64,
    /// What each base was before it, in order: its undo.
    changes: Vec<(String, f32)>,
    /// Its modifiers as they landed (magnitudes read), to do it again over a server's state.
    modifiers: Vec<Modifier>,
}

/// The effects on an entity, and the tags they grant.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effects {
    active: Vec<ActiveEffect>,
    next_id: u64,
    pending_instants: Vec<PendingInstant>,
    /// The fixed tick each prediction the engine can settle was made at: (id, tick), oldest
    /// first.
    predicted_at: Vec<(u64, u64)>,
}

impl Effects {
    /// The effects in force, oldest first.
    pub fn active(&self) -> &[ActiveEffect] {
        &self.active
    }

    /// The tags the effects grant.
    pub fn granted_tags(&self) -> TagSet {
        TagSet::of(self.active.iter().flat_map(|e| e.desc.tags.iter().cloned()))
    }

    fn next_id(&mut self) -> u64 {
        self.next_id = self.next_id.max(1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Applies `desc` (from `asset`) to an entity's `attributes`; its id. `predicted` marks a
    /// client's guess (see the module docs).
    pub fn apply(
        &mut self,
        attributes: &mut Attributes,
        asset: &str,
        desc: &EffectDesc,
        predicted: bool,
    ) -> u64 {
        // Magnitudes are read once, as the effect lands.
        let resolved;
        let desc = if desc.modifiers.iter().any(|m| m.magnitude.is_some()) {
            resolved = EffectDesc {
                modifiers: desc
                    .modifiers
                    .iter()
                    .map(|m| m.resolved(attributes))
                    .collect(),
                ..desc.clone()
            };
            &resolved
        } else {
            desc
        };
        if let EffectDuration::Instant = desc.duration {
            let id = self.next_id();
            let changes = apply_to_bases(attributes, &desc.modifiers, 1);
            if predicted {
                self.pending_instants.push(PendingInstant {
                    id,
                    changes,
                    modifiers: desc.modifiers.clone(),
                });
            }
            return id;
        }
        let remaining = match desc.duration {
            EffectDuration::Timed(seconds) => seconds.max(0.0),
            _ => f32::INFINITY,
        };
        // An effect already there that stacks or refreshes takes the application.
        if !matches!(desc.stacking, Stacking::Independent)
            && let Some(index) = self.active.iter().position(|e| e.asset == asset)
        {
            let existing = &mut self.active[index];
            existing.remaining = remaining;
            existing.predicted &= predicted;
            if let Stacking::Stack { max } = desc.stacking
                && existing.stacks < max.max(1)
            {
                existing.stacks += 1;
                let id = existing.id;
                if existing.desc.period.is_none() {
                    attributes.apply(id, &desc.modifiers);
                }
            }
            return self.active[index].id;
        }
        let id = self.next_id();
        if desc.period.is_none() {
            attributes.apply(id, &desc.modifiers);
        }
        self.active.push(ActiveEffect {
            id,
            asset: asset.to_owned(),
            desc: desc.clone(),
            remaining,
            stacks: 1,
            until_period: desc.period.unwrap_or(0.0).max(0.0),
            predicted,
            base_changes: Vec::new(),
        });
        id
    }

    /// [`Effects::apply`] as a prediction made at fixed tick `tick`, which the engine settles
    /// when the server's state for that tick arrives (see the module).
    pub fn apply_predicted_at(
        &mut self,
        attributes: &mut Attributes,
        asset: &str,
        desc: &EffectDesc,
        tick: u64,
    ) -> u64 {
        let id = self.apply(attributes, asset, desc, true);
        if !self.predicted_at.iter().any(|(i, _)| *i == id) {
            self.predicted_at.push((id, tick));
        }
        id
    }

    /// The predictions waiting for the server's word, with the tick each was made at, oldest
    /// first. Only those made at a known tick.
    pub fn predictions(&self) -> &[(u64, u64)] {
        &self.predicted_at
    }

    /// Whether `id` is a prediction still waiting for the server's word.
    pub fn is_pending(&self, id: u64) -> bool {
        self.pending_instants.iter().any(|p| p.id == id)
            || self.active.iter().any(|e| e.id == id && e.predicted)
    }

    /// The server's state for `tick` agreed with the prediction: every prediction made at or
    /// before it is kept as it is. How many.
    pub fn confirm_through(&mut self, tick: u64) -> usize {
        let ids: Vec<u64> = self
            .predicted_at
            .iter()
            .filter(|(_, at)| *at <= tick)
            .map(|(id, _)| *id)
            .collect();
        for &id in &ids {
            self.confirm(id);
        }
        ids.len()
    }

    /// The server's state disagreed: every prediction made at a known tick is taken away and
    /// what it did undone, latest first, so the server's state can be laid over the state as
    /// it was without them and the ticks since played again. How many.
    pub fn reject_predictions(&mut self, attributes: &mut Attributes) -> usize {
        let ids: Vec<u64> = self.predicted_at.iter().rev().map(|(id, _)| *id).collect();
        for &id in &ids {
            self.reject(attributes, id);
        }
        self.predicted_at.clear();
        ids.len()
    }

    /// The server's state for `tick` has been written over the bases of an entity the client
    /// does not predict: predictions made at or before it are answered by that state, whether
    /// the server applied them or not, so their instances go (the server's values show what is
    /// in force) without undoing anything. How many.
    pub fn supersede_through(&mut self, attributes: &mut Attributes, tick: u64) -> usize {
        let ids: Vec<u64> = self
            .predicted_at
            .iter()
            .filter(|(_, at)| *at <= tick)
            .map(|(id, _)| *id)
            .collect();
        for &id in &ids {
            self.pending_instants.retain(|p| p.id != id);
            if self.active.iter().any(|e| e.id == id && e.predicted) {
                self.remove(attributes, id);
            }
        }
        self.predicted_at.retain(|(_, at)| *at > tick);
        ids.len()
    }

    /// After a server's state for `tick` was written over the bases: the instant predictions
    /// made since, which the server has not answered yet, are done again over it, so a hit the
    /// client predicted stays shown until the server's word on it arrives.
    pub fn replay_after(&mut self, attributes: &mut Attributes, tick: u64) {
        for &(id, at) in &self.predicted_at {
            if at <= tick {
                continue;
            }
            if let Some(pending) = self.pending_instants.iter_mut().find(|p| p.id == id) {
                pending.changes = apply_to_bases(attributes, &pending.modifiers, 1);
            }
        }
    }

    /// Takes an effect away, and its modifiers. Whether it was there.
    pub fn remove(&mut self, attributes: &mut Attributes, id: u64) -> bool {
        let Some(index) = self.active.iter().position(|e| e.id == id) else {
            return false;
        };
        self.active.remove(index);
        attributes.remove_source(id);
        true
    }

    /// The server agrees: a predicted effect is kept as it is.
    pub fn confirm(&mut self, id: u64) {
        if let Some(effect) = self.active.iter_mut().find(|e| e.id == id) {
            effect.predicted = false;
        }
        self.pending_instants.retain(|p| p.id != id);
        self.predicted_at.retain(|(i, _)| *i != id);
    }

    /// The server disagrees: a predicted effect is taken away and what it did to bases undone,
    /// latest change first. Whether there was such a prediction.
    pub fn reject(&mut self, attributes: &mut Attributes, id: u64) -> bool {
        self.predicted_at.retain(|(i, _)| *i != id);
        if let Some(index) = self.pending_instants.iter().position(|p| p.id == id) {
            let pending = self.pending_instants.remove(index);
            undo(attributes, &pending.changes);
            return true;
        }
        let Some(index) = self.active.iter().position(|e| e.id == id && e.predicted) else {
            return false;
        };
        let effect = self.active.remove(index);
        attributes.remove_source(id);
        undo(attributes, &effect.base_changes);
        true
    }

    /// Moves time on: timed effects run down and expire, periodic ones apply their period.
    pub fn advance(&mut self, attributes: &mut Attributes, seconds: f32) {
        let mut expired = Vec::new();
        for effect in &mut self.active {
            if let Some(period) = effect.desc.period.filter(|p| *p > 0.0) {
                effect.until_period -= seconds;
                while effect.until_period <= 0.0 {
                    effect.until_period += period;
                    let changes = apply_to_bases(attributes, &effect.desc.modifiers, effect.stacks);
                    if effect.predicted {
                        effect.base_changes.extend(changes);
                    }
                }
            }
            if effect.remaining.is_finite() {
                effect.remaining -= seconds;
                if effect.remaining <= 0.0 {
                    expired.push(effect.id);
                }
            }
        }
        for id in expired {
            self.remove(attributes, id);
        }
    }
}

/// Applies modifiers to bases `times` over; what each base was before, in order.
fn apply_to_bases(
    attributes: &mut Attributes,
    modifiers: &[Modifier],
    times: u32,
) -> Vec<(String, f32)> {
    let mut changes = Vec::new();
    for _ in 0..times.max(1) {
        for m in modifiers {
            let Some(before) = attributes.base(&m.attribute) else {
                continue;
            };
            let after = match m.op {
                ModOp::Add => before + m.value,
                ModOp::Multiply => before * m.value,
                ModOp::Override => m.value,
            };
            if attributes.set_base(&m.attribute, after) {
                changes.push((m.attribute.clone(), before));
            }
        }
    }
    changes
}

fn undo(attributes: &mut Attributes, changes: &[(String, f32)]) {
    for (attribute, before) in changes.iter().rev() {
        attributes.set_base(attribute, *before);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::attributes::AttributeDesc;

    fn target() -> Attributes {
        let mut descs = BTreeMap::new();
        descs.insert(
            "health".to_owned(),
            AttributeDesc {
                base: 100.0,
                min: 0.0,
                max: 100.0,
            },
        );
        descs.insert(
            "speed".to_owned(),
            AttributeDesc {
                base: 5.0,
                ..Default::default()
            },
        );
        Attributes::new(descs)
    }

    fn effect(text: &str) -> EffectDesc {
        EffectDesc::parse(text).unwrap()
    }

    #[test]
    fn instant_timed_periodic_and_stacking() {
        let mut a = target();
        let mut e = Effects::default();
        let hit = effect("(duration: Instant, modifiers: [(attribute: \"health\", value: -30.0)])");
        e.apply(&mut a, "hit.effect.ron", &hit, false);
        assert_eq!(a.value("health"), Some(70.0));
        let slow = effect(
            "(duration: Timed(2.0), modifiers: [(attribute: \"speed\", op: Multiply, value: 0.5)], tags: [\"Status.Slowed\"], stacking: Stack(max: 2))",
        );
        e.apply(&mut a, "slow.effect.ron", &slow, false);
        e.apply(&mut a, "slow.effect.ron", &slow, false);
        e.apply(&mut a, "slow.effect.ron", &slow, false);
        assert_eq!(
            a.value("speed"),
            Some(1.25),
            "two stacks of a half, not three"
        );
        assert!(e.granted_tags().has("Status"));
        let burn = effect(
            "(duration: Timed(3.0), period: Some(1.0), modifiers: [(attribute: \"health\", value: -5.0)])",
        );
        e.apply(&mut a, "burn.effect.ron", &burn, false);
        // Steps that add up exactly, so the third second is the third second.
        for _ in 0..12 {
            e.advance(&mut a, 0.25);
        }
        assert_eq!(a.value("speed"), Some(5.0), "the slow ran out");
        assert!(!e.granted_tags().has("Status"));
        // Three ticks of burn over three seconds.
        assert_eq!(a.base("health"), Some(55.0));
        assert!(e.active().is_empty());
    }

    #[test]
    fn a_predicted_effect_the_server_rejects_is_rolled_back() {
        let mut a = target();
        let mut e = Effects::default();
        let hit = effect("(duration: Instant, modifiers: [(attribute: \"health\", value: -40.0)])");
        let shot = e.apply(&mut a, "hit.effect.ron", &hit, true);
        assert_eq!(a.value("health"), Some(60.0));
        assert!(e.reject(&mut a, shot));
        assert_eq!(a.value("health"), Some(100.0), "as though it never landed");
        let burn = effect(
            "(duration: Timed(5.0), period: Some(1.0), modifiers: [(attribute: \"health\", value: -5.0)])",
        );
        let id = e.apply(&mut a, "burn.effect.ron", &burn, true);
        for _ in 0..10 {
            e.advance(&mut a, 0.25);
        }
        assert_eq!(a.base("health"), Some(90.0));
        assert!(e.reject(&mut a, id));
        assert_eq!(a.base("health"), Some(100.0));
        // A confirmed prediction stays.
        let kept = e.apply(&mut a, "hit.effect.ron", &hit, true);
        e.confirm(kept);
        assert!(!e.reject(&mut a, kept));
        assert_eq!(a.value("health"), Some(60.0));
    }

    /// Phase 54b: a modifier with a magnitude reads it from an attribute as the effect lands,
    /// so one asset carries whatever amount the game worked out.
    #[test]
    fn a_magnitude_is_read_from_an_attribute_as_the_effect_lands() {
        let mut descs = BTreeMap::new();
        descs.insert(
            "health".to_owned(),
            AttributeDesc {
                base: 100.0,
                min: 0.0,
                max: 100.0,
            },
        );
        descs.insert("incoming".to_owned(), AttributeDesc::default());
        let mut a = Attributes::new(descs);
        let mut e = Effects::default();
        let hit = effect(
            "(duration: Instant, modifiers: [(attribute: \"health\", value: -1.0, magnitude: Some(\"incoming\"))])",
        );
        a.set_base("incoming", 37.5);
        e.apply(&mut a, "hit.effect.ron", &hit, false);
        assert_eq!(a.value("health"), Some(62.5));
        a.set_base("incoming", 12.25);
        e.apply(&mut a, "hit.effect.ron", &hit, false);
        assert_eq!(a.value("health"), Some(50.25));
        // A held modifier keeps the magnitude it landed with.
        let slow = effect(
            "(duration: Permanent, modifiers: [(attribute: \"health\", op: Multiply, value: 0.5, magnitude: Some(\"incoming\"))])",
        );
        a.set_base("incoming", 2.0);
        e.apply(&mut a, "slow.effect.ron", &slow, false);
        a.set_base("incoming", 0.0);
        assert_eq!(a.value("health"), Some(50.25));
    }

    /// Phase 54b: predictions made at known ticks are settled as movement is: confirmed up to
    /// a tick the server agreed on, rejected and undone when it did not, or answered by the
    /// server's state for an entity the client does not predict, the later ones done again
    /// over it.
    #[test]
    fn predictions_at_known_ticks_are_settled_by_the_servers_state() {
        let hit = effect("(duration: Instant, modifiers: [(attribute: \"health\", value: -10.0)])");
        let slow = effect(
            "(duration: Timed(9.0), modifiers: [(attribute: \"speed\", op: Multiply, value: 0.5)])",
        );

        // Confirmed through tick 5: the one at 5 is kept, the one at 7 still waits.
        let mut a = target();
        let mut e = Effects::default();
        let first = e.apply_predicted_at(&mut a, "hit.effect.ron", &hit, 5);
        let second = e.apply_predicted_at(&mut a, "hit.effect.ron", &hit, 7);
        assert_eq!(e.confirm_through(5), 1);
        assert!(!e.is_pending(first) && e.is_pending(second));
        assert_eq!(e.predictions(), &[(second, 7)]);
        assert_eq!(a.value("health"), Some(80.0));

        // Rejected: everything predicted is undone, latest first.
        let held = e.apply_predicted_at(&mut a, "slow.effect.ron", &slow, 8);
        assert_eq!(a.value("speed"), Some(2.5));
        assert_eq!(e.reject_predictions(&mut a), 2);
        assert_eq!(
            a.value("health"),
            Some(90.0),
            "only the confirmed hit stands"
        );
        assert_eq!(a.value("speed"), Some(5.0));
        assert!(!e.is_pending(held) && e.predictions().is_empty());

        // Superseded: the server's state for tick 10 is written over the bases. The hit at 9
        // and the slow at 10 are answered by it; the hit at 12 is done again over it.
        let mut a = target();
        let mut e = Effects::default();
        e.apply_predicted_at(&mut a, "hit.effect.ron", &hit, 9);
        e.apply_predicted_at(&mut a, "slow.effect.ron", &slow, 10);
        let late = e.apply_predicted_at(&mut a, "hit.effect.ron", &hit, 12);
        assert_eq!(a.value("health"), Some(80.0));
        // The server's word: it applied the first hit and not the slow.
        a.set_base("health", 90.0);
        assert_eq!(e.supersede_through(&mut a, 10), 2);
        e.replay_after(&mut a, 10);
        assert_eq!(
            a.value("health"),
            Some(80.0),
            "the server's 90 less the hit at 12"
        );
        assert_eq!(
            a.value("speed"),
            Some(5.0),
            "the slow the server never applied is gone"
        );
        assert_eq!(e.predictions(), &[(late, 12)]);
        // And it can still be rejected, back to the server's state.
        assert!(e.reject(&mut a, late));
        assert_eq!(a.value("health"), Some(90.0));
    }
}
