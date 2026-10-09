//! Gameplay frameworks (ABI 1.37, Phase 54): gameplay tags, attributes and the effects that
//! change them, data tables, smart objects and input contexts.
//!
//! The rules live in the engine, so every language reads the same numbers: an attribute's value
//! is its base, plus its adds, times its multiplies, unless an override applies, in the order
//! the modifiers landed. On an engine older than 1.37 every call answers `None`, nothing or
//! `false`.

use ackee_script_api::*;

use crate::{Context, Entity, Vec2, Vec3};

/// A data-table cell (see [`Context::table_cell`]).
#[derive(Debug, Clone, PartialEq)]
pub enum TableCell {
    Int(i64),
    Float(f64),
    Bool(bool),
    /// Text, or an asset path.
    Text(String),
}

impl TableCell {
    /// The cell as a number, where it is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            Self::Bool(v) => Some(f64::from(u8::from(*v))),
            Self::Text(_) => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }
}

/// A free smart-object slot (see [`Context::find_smart_slots`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmartSlot {
    pub object: Entity,
    pub slot: u32,
    /// Where its user stands, in the world.
    pub position: Vec3,
    /// Which way they face: degrees about +Y in the world.
    pub yaw: f32,
    /// From the point asked about.
    pub distance: f32,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.37 calls.
    pub fn has_gameplay_frameworks(&self) -> bool {
        self.api().abi_minor >= ACKEE_GAMEPLAY_MINOR
    }

    // ----- Tags --------------------------------------------------------------------------------

    /// Gives an entity a gameplay tag (`Status.Burning`). Whether it was new.
    pub fn add_tag(&mut self, entity: Entity, tag: &str) -> bool {
        // SAFETY: `tag` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().tag_add)(self.raw.host, entity.0, tag.as_ptr().cast(), tag.len())
            }
    }

    /// Takes a tag of the entity's own away. Whether it had it.
    pub fn remove_tag(&mut self, entity: Entity, tag: &str) -> bool {
        // SAFETY: `tag` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().tag_remove)(self.raw.host, entity.0, tag.as_ptr().cast(), tag.len())
            }
    }

    /// Whether the entity carries `tag` or one under it (`Status` matches `Status.Burning`),
    /// its own or one its effects grant.
    pub fn has_tag(&self, entity: Entity, tag: &str) -> bool {
        // SAFETY: `tag` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().tag_has)(self.raw.host, entity.0, tag.as_ptr().cast(), tag.len())
            }
    }

    // ----- Attributes and effects --------------------------------------------------------------

    /// An attribute's value now, with every modifier on it. `None` if the entity has no such
    /// attribute.
    pub fn attribute(&self, entity: Entity, name: &str) -> Option<f32> {
        if !self.has_gameplay_frameworks() {
            return None;
        }
        let mut out = 0.0;
        // SAFETY: `name` is valid for its length and `out` is writable.
        let found = unsafe {
            (self.api().attribute_get)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                &mut out,
            )
        };
        found.then_some(out)
    }

    /// An attribute's base, before modifiers.
    pub fn attribute_base(&self, entity: Entity, name: &str) -> Option<f32> {
        if !self.has_gameplay_frameworks() {
            return None;
        }
        let mut out = 0.0;
        // SAFETY: `name` is valid for its length and `out` is writable.
        let found = unsafe {
            (self.api().attribute_base)(
                self.raw.host,
                entity.0,
                name.as_ptr().cast(),
                name.len(),
                &mut out,
            )
        };
        found.then_some(out)
    }

    /// Sets an attribute's base, within its bounds. Whether the entity has the attribute.
    pub fn set_attribute_base(&mut self, entity: Entity, name: &str, value: f32) -> bool {
        // SAFETY: `name` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().attribute_set_base)(
                    self.raw.host,
                    entity.0,
                    name.as_ptr().cast(),
                    name.len(),
                    value,
                )
            }
    }

    /// Applies the `*.effect.ron` at `path` to an entity; its id. `predicted` marks a client's
    /// guess that [`Context::settle_effect`] keeps or rolls back.
    pub fn apply_effect(&mut self, entity: Entity, path: &str, predicted: bool) -> Option<u64> {
        if !self.has_gameplay_frameworks() {
            return None;
        }
        // SAFETY: `path` is valid for its length.
        let id = unsafe {
            (self.api().effect_apply)(
                self.raw.host,
                entity.0,
                path.as_ptr().cast(),
                path.len(),
                predicted,
            )
        };
        (id != 0).then_some(id)
    }

    /// Takes an effect away, and its modifiers.
    pub fn remove_effect(&mut self, entity: Entity, id: u64) -> bool {
        // SAFETY: plain values.
        self.has_gameplay_frameworks()
            && unsafe { (self.api().effect_remove)(self.raw.host, entity.0, id) }
    }

    /// The server's word on a predicted effect: kept, or rolled back with what it did undone.
    pub fn settle_effect(&mut self, entity: Entity, id: u64, accepted: bool) -> bool {
        // SAFETY: plain values.
        self.has_gameplay_frameworks()
            && unsafe { (self.api().effect_settle)(self.raw.host, entity.0, id, accepted) }
    }

    // ----- Tables ------------------------------------------------------------------------------

    fn table_ref(path: &str, key: &str, column: &str) -> AckeeTableRef {
        AckeeTableRef {
            path: path.as_ptr().cast(),
            path_length: path.len(),
            key: key.as_ptr().cast(),
            key_length: key.len(),
            column: column.as_ptr().cast(),
            column_length: column.len(),
        }
    }

    /// One cell of the `*.table.ron` at `path`, by row key and column.
    pub fn table_cell(&self, path: &str, key: &str, column: &str) -> Option<TableCell> {
        if !self.has_gameplay_frameworks() {
            return None;
        }
        let cell = Self::table_ref(path, key, column);
        let mut out = AckeeTableCell::default();
        // SAFETY: `cell` borrows live strings and `out` is writable.
        if !unsafe { (self.api().table_get)(self.raw.host, &cell, &mut out) } {
            return None;
        }
        Some(match out.kind {
            ACKEE_CELL_INT => TableCell::Int(out.int_value),
            ACKEE_CELL_FLOAT => TableCell::Float(out.float_value),
            ACKEE_CELL_BOOL => TableCell::Bool(out.int_value != 0),
            _ => TableCell::Text(crate::text::read_text(|buffer| {
                // SAFETY: `cell` borrows live strings; `buffer` is writable for its length.
                unsafe {
                    (self.api().table_text)(
                        self.raw.host,
                        &cell,
                        buffer.as_mut_ptr().cast(),
                        buffer.len() as u32,
                    ) as usize
                }
            })),
        })
    }

    /// The table's row keys, in order.
    pub fn table_rows(&self, path: &str) -> Vec<String> {
        if !self.has_gameplay_frameworks() {
            return Vec::new();
        }
        // SAFETY: `path` is valid for its length.
        let count =
            unsafe { (self.api().table_rows)(self.raw.host, path.as_ptr().cast(), path.len()) };
        (0..count)
            .map(|index| {
                crate::text::read_text(|buffer| {
                    // SAFETY: `path` is valid; `buffer` is writable for its length.
                    unsafe {
                        (self.api().table_row_key)(
                            self.raw.host,
                            path.as_ptr().cast(),
                            path.len(),
                            index,
                            buffer.as_mut_ptr().cast(),
                            buffer.len() as u32,
                        ) as usize
                    }
                })
            })
            .collect()
    }

    // ----- Smart objects -----------------------------------------------------------------------

    /// The free smart-object slots within `radius` of `near` whose tags match `query`, nearest
    /// first. The query is tags separated by commas: each one required, `?` before one that is
    /// one of several, `!` before one that must be absent.
    pub fn find_smart_slots(&self, query: &str, near: Vec3, radius: f32) -> Vec<SmartSlot> {
        if !self.has_gameplay_frameworks() {
            return Vec::new();
        }
        let at = AckeeVec3 {
            x: near.x,
            y: near.y,
            z: near.z,
        };
        let find = |out: *mut AckeeSmartSlot, capacity: u32| {
            // SAFETY: `query` is valid; `out` has room for `capacity` or is null.
            unsafe {
                (self.api().smart_object_find)(
                    self.raw.host,
                    query.as_ptr().cast(),
                    query.len(),
                    at,
                    radius,
                    out,
                    capacity,
                )
            }
        };
        let count = find(std::ptr::null_mut(), 0);
        let mut out = vec![AckeeSmartSlot::default(); count as usize];
        let written = find(out.as_mut_ptr(), count);
        out.truncate(written.min(count) as usize);
        out.into_iter()
            .map(|s| SmartSlot {
                object: Entity(s.object),
                slot: s.slot,
                position: Vec3::new(s.position.x, s.position.y, s.position.z),
                yaw: s.yaw,
                distance: s.distance,
            })
            .collect()
    }

    /// Claims a slot for `user`. False if someone else has it.
    pub fn claim_slot(&mut self, object: Entity, slot: u32, user: Entity) -> bool {
        // SAFETY: plain values.
        self.has_gameplay_frameworks()
            && unsafe { (self.api().smart_object_claim)(self.raw.host, object.0, slot, user.0) }
    }

    /// Lets a slot go, if `user` has it.
    pub fn release_slot(&mut self, object: Entity, slot: u32, user: Entity) -> bool {
        // SAFETY: plain values.
        self.has_gameplay_frameworks()
            && unsafe { (self.api().smart_object_release)(self.raw.host, object.0, slot, user.0) }
    }

    // ----- Input contexts ----------------------------------------------------------------------

    /// Makes an input context active (again, at the top of its priority). False if the input
    /// map has no such context.
    pub fn push_input_context(&mut self, name: &str) -> bool {
        // SAFETY: `name` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().input_context_push)(self.raw.host, name.as_ptr().cast(), name.len())
            }
    }

    /// Makes an input context inactive. False if it was not active.
    pub fn pop_input_context(&mut self, name: &str) -> bool {
        // SAFETY: `name` is valid for its length.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().input_context_pop)(self.raw.host, name.as_ptr().cast(), name.len())
            }
    }

    /// A context's two-axis input after its modifiers; zero when no active context has it.
    pub fn input_vector(&self, name: &str) -> Vec2 {
        if !self.has_gameplay_frameworks() {
            return Vec2::ZERO;
        }
        // SAFETY: `name` is valid for its length.
        let v =
            unsafe { (self.api().input_vector)(self.raw.host, name.as_ptr().cast(), name.len()) };
        Vec2::new(v.x, v.y)
    }

    /// Rebinds an action (`context` `""` for the input map's own) to whatever key, mouse
    /// button or pad button was pressed this frame: the player's binding from then on, saved
    /// for their next run. False if nothing was pressed.
    pub fn rebind_action(&mut self, context: &str, action: &str) -> bool {
        // SAFETY: both strings are valid for their lengths.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().input_rebind)(
                    self.raw.host,
                    context.as_ptr().cast(),
                    context.len(),
                    action.as_ptr().cast(),
                    action.len(),
                )
            }
    }

    /// Puts an action back to the input map's bindings. False if it had not been changed.
    pub fn reset_binding(&mut self, context: &str, action: &str) -> bool {
        // SAFETY: both strings are valid for their lengths.
        self.has_gameplay_frameworks()
            && unsafe {
                (self.api().input_rebind_reset)(
                    self.raw.host,
                    context.as_ptr().cast(),
                    context.len(),
                    action.as_ptr().cast(),
                    action.len(),
                )
            }
    }
}
