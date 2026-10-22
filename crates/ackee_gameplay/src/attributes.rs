//! Attributes (Phase 54b): typed numbers an entity has — health, stamina, speed — each a base
//! value and the modifiers effects lay over it.
//!
//! **The order is fixed.** An attribute's value is its base, plus every `Add`, times every
//! `Multiply`, unless an `Override` applies, in which case the override with the highest
//! priority (the latest of equals) is the value. Sums and products are taken in the order the
//! modifiers were applied, so the float result is the same bit for bit in every language that
//! reads it — and every language reads it from here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How a modifier changes an attribute.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModOp {
    #[default]
    Add,
    Multiply,
    Override,
}

/// One change to one attribute.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Modifier {
    pub attribute: String,
    #[serde(default)]
    pub op: ModOp,
    pub value: f32,
    /// Which override wins where two apply; ignored by adds and multiplies.
    #[serde(default)]
    pub priority: i32,
    /// An attribute of the target whose value `value` is multiplied by when the effect lands
    /// (an attribute-based magnitude). How a game passes an amount it worked out -- a hit's
    /// damage after falloff and armour -- through an effect asset: it sets a meta attribute
    /// (`incoming_damage`) and applies an effect whose modifier reads it. Read once, when the
    /// effect is applied; a missing attribute counts as zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnitude: Option<String>,
}

impl Modifier {
    /// The modifier with its magnitude read from `attributes`: `value` times the magnitude
    /// attribute's value, and no magnitude left to read. One without a magnitude is as it is.
    pub fn resolved(&self, attributes: &Attributes) -> Self {
        match &self.magnitude {
            None => self.clone(),
            Some(name) => Self {
                value: self.value * attributes.value(name).unwrap_or(0.0),
                magnitude: None,
                ..self.clone()
            },
        }
    }
}

/// A modifier in force, from the effect that put it there.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveModifier {
    pub modifier: Modifier,
    /// The effect instance it belongs to (0 for one set directly).
    pub source: u64,
    /// When it was applied, counting up: the order sums, products and override ties follow.
    pub order: u64,
}

/// An attribute's declaration: its starting base and its bounds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AttributeDesc {
    pub base: f32,
    pub min: f32,
    pub max: f32,
}

impl Default for AttributeDesc {
    fn default() -> Self {
        Self {
            base: 0.0,
            min: f32::MIN,
            max: f32::MAX,
        }
    }
}

/// An entity's attributes and the modifiers on them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attributes {
    descs: BTreeMap<String, AttributeDesc>,
    base: BTreeMap<String, f32>,
    modifiers: Vec<ActiveModifier>,
    next_order: u64,
}

impl Attributes {
    /// Attributes at their declared bases.
    pub fn new(descs: BTreeMap<String, AttributeDesc>) -> Self {
        let base = descs.iter().map(|(n, d)| (n.clone(), d.base)).collect();
        Self {
            descs,
            base,
            modifiers: Vec::new(),
            next_order: 1,
        }
    }

    /// The attributes it has, by name.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.base.keys().map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.base.contains_key(name)
    }

    /// The base, before modifiers. `None` for an attribute it does not have.
    pub fn base(&self, name: &str) -> Option<f32> {
        self.base.get(name).copied()
    }

    /// Sets the base, within its bounds. Whether it has the attribute.
    pub fn set_base(&mut self, name: &str, value: f32) -> bool {
        let Some(desc) = self.descs.get(name).copied() else {
            return false;
        };
        if !value.is_finite() {
            return false;
        }
        self.base
            .insert(name.to_owned(), value.clamp(desc.min, desc.max));
        true
    }

    /// Adds `delta` to the base (what an instant effect does: damage, healing).
    pub fn add_to_base(&mut self, name: &str, delta: f32) -> bool {
        match self.base(name) {
            Some(base) => self.set_base(name, base + delta),
            None => false,
        }
    }

    /// The value now: the base with every modifier on it, in the fixed order, within bounds.
    pub fn value(&self, name: &str) -> Option<f32> {
        let base = self.base(name)?;
        let desc = self.descs.get(name).copied().unwrap_or_default();
        let mut add = 0.0f32;
        let mut multiply = 1.0f32;
        let mut over: Option<(i32, u64, f32)> = None;
        for active in self
            .modifiers
            .iter()
            .filter(|m| m.modifier.attribute == name)
        {
            let m = &active.modifier;
            match m.op {
                ModOp::Add => add += m.value,
                ModOp::Multiply => multiply *= m.value,
                ModOp::Override => {
                    let key = (m.priority, active.order);
                    if over.is_none_or(|(p, o, _)| key > (p, o)) {
                        over = Some((m.priority, active.order, m.value));
                    }
                }
            }
        }
        let value = match over {
            Some((_, _, value)) => value,
            None => (base + add) * multiply,
        };
        Some(value.clamp(desc.min, desc.max))
    }

    /// Puts modifiers in force for `source`. Those naming attributes it does not have are
    /// ignored.
    pub fn apply(&mut self, source: u64, modifiers: &[Modifier]) {
        for modifier in modifiers {
            if !self.has(&modifier.attribute) || !modifier.value.is_finite() {
                continue;
            }
            self.modifiers.push(ActiveModifier {
                modifier: modifier.clone(),
                source,
                order: self.next_order,
            });
            self.next_order += 1;
        }
    }

    /// Takes away every modifier `source` put there. How many.
    pub fn remove_source(&mut self, source: u64) -> usize {
        let before = self.modifiers.len();
        self.modifiers.retain(|m| m.source != source);
        before - self.modifiers.len()
    }

    /// The modifiers in force, in the order they were applied.
    pub fn modifiers(&self) -> &[ActiveModifier] {
        &self.modifiers
    }

    /// The bases, by name, for a save.
    pub fn bases(&self) -> &BTreeMap<String, f32> {
        &self.base
    }

    /// A hash of every base and modifier, bit for bit, for reports.
    pub fn hash(&self) -> u64 {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for (name, base) in &self.base {
            eat(name.as_bytes());
            eat(&base.to_bits().to_le_bytes());
        }
        for m in &self.modifiers {
            eat(m.modifier.attribute.as_bytes());
            eat(&[m.modifier.op as u8]);
            eat(&m.modifier.value.to_bits().to_le_bytes());
            eat(&m.modifier.priority.to_le_bytes());
            eat(&m.source.to_le_bytes());
            eat(&m.order.to_le_bytes());
        }
        hash
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn health() -> Attributes {
        let mut descs = BTreeMap::new();
        descs.insert(
            "health".to_owned(),
            AttributeDesc {
                base: 100.0,
                min: 0.0,
                max: 500.0,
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

    fn m(attribute: &str, op: ModOp, value: f32, priority: i32) -> Modifier {
        Modifier {
            attribute: attribute.to_owned(),
            op,
            value,
            priority,
            magnitude: None,
        }
    }

    #[test]
    fn adds_then_multiplies_unless_overridden() {
        let mut a = health();
        a.apply(1, &[m("health", ModOp::Multiply, 1.5, 0)]);
        a.apply(2, &[m("health", ModOp::Add, 20.0, 0)]);
        // (100 + 20) × 1.5, whichever came first.
        assert_eq!(a.value("health"), Some(180.0));
        a.apply(3, &[m("health", ModOp::Override, 1.0, 0)]);
        a.apply(4, &[m("health", ModOp::Override, 7.0, 2)]);
        a.apply(5, &[m("health", ModOp::Override, 9.0, 2)]);
        assert_eq!(
            a.value("health"),
            Some(9.0),
            "the latest of the highest priority"
        );
        a.remove_source(5);
        assert_eq!(a.value("health"), Some(7.0));
        a.remove_source(4);
        a.remove_source(3);
        assert_eq!(a.value("health"), Some(180.0));
        // Bounds hold whatever the modifiers say.
        a.apply(6, &[m("health", ModOp::Multiply, 10.0, 0)]);
        assert_eq!(a.value("health"), Some(500.0));
        assert_eq!(a.value("mana"), None);
    }

    #[test]
    fn the_base_takes_instant_changes_within_its_bounds() {
        let mut a = health();
        assert!(a.add_to_base("health", -130.0));
        assert_eq!(a.base("health"), Some(0.0));
        assert!(!a.add_to_base("mana", 1.0));
        let before = a.hash();
        a.apply(1, &[m("speed", ModOp::Add, 1.0, 0)]);
        assert_ne!(a.hash(), before);
    }
}
