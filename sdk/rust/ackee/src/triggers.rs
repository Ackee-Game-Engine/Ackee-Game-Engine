//! Triggers and events with data (ABI 1.58, ADR 0158): a system that runs when something
//! happens, not every time its stage does.
//!
//! ```ignore
//! #[system(stage = update, on_event = "physics.CollisionBegin")]
//! fn hit(events: Events, mut health: Query<(Entity, &mut Health)>) { .. }
//!
//! #[system(stage = update, on_changed = Health)]
//! fn bars(changed: Query<(&Health, &mut Bar), Changed<Health>>) { .. }
//! ```
//!
//! - `on_event = "name"` runs it when the event was raised; `on_added = T`, `on_changed = T` and
//!   `on_removed = T` when the component was added to, changed on or left some entity. For added
//!   and removed, a behaviour's name as a string works too.
//! - A trigger looks back to the system's last run, and so do its queries' `Added` and `Changed`.
//!   A system sees each event once; one that missed a few frames sees them all in one run.
//! - An [`Events`] parameter says what fired it.
//! - [`Context::send_event`] and [`Commands::send_event`] raise an event with a plain-data
//!   payload. An event sent without an entity is the whole world's.
//!
//! The engine raises `physics.CollisionBegin`, `physics.CollisionEnd`, `physics.TriggerEnter`,
//! `physics.TriggerExit` and `physics.JointBroken` with a [`PhysicsEvent`],
//! `physics.ContactForce` with a [`ContactForceEvent`], `net.ClientConnected`,
//! `net.ClientDisconnected`, `net.ClientAway` and `net.ClientRejoined` with a [`NetEvent`],
//! `water.Enter` and `water.Exit` with a [`WaterEvent`], `gate.Pass` with a [`GatePass`],
//! `vehicle.Damaged` with a [`VehicleDamaged`], `deform.Dent` with a [`DeformDent`],
//! `deform.PartOff` with a [`DeformPartOff`], `parts.Failed` with a [`PartFailed`], and `replicated.<component>.<field>` for a replicated field with a `notify`.

use std::marker::PhantomData;

use ackee_script_api::*;

use crate::data::{Commands, Data, SystemCtx};
use crate::{Context, Entity, Vec3};

/// What an event can carry: a `#[derive(Data)]` type, one of the engine's own payloads, or `()`.
///
/// # Safety
/// The type must be plain `#[repr(C)]` data, valid for the bytes of any value of it.
pub unsafe trait EventData: Copy + 'static {}

// SAFETY: a data component is plain `#[repr(C)]` data.
unsafe impl<T: Data> EventData for T {}
// SAFETY: no bytes.
unsafe impl EventData for () {}

macro_rules! payload {
    ($(#[$meta:meta])* $name:ident as $c:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Debug, Clone, Copy, PartialEq, Default)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty),*
        }
        // SAFETY: laid out as its C struct (asserted below), which is plain data.
        unsafe impl EventData for $name {}
        const _: () = {
            assert!(size_of::<$name>() == size_of::<$c>());
            $(assert!(std::mem::offset_of!($name, $field) == std::mem::offset_of!($c, $field));)*
        };
    };
}

payload! {
    /// What a `physics.` event carries: the other entity of the two it was raised on.
    PhysicsEvent as AckeePhysicsEventData {
        /// For a broken joint to the world, the zeroed entity.
        other: Entity,
    }
}

payload! {
    /// What `physics.ContactForce` carries.
    ContactForceEvent as AckeeContactForceEventData {
        other: Entity,
        /// The sum of the contact forces' magnitudes, in newtons.
        magnitude: f32,
        /// The force that pushes this entity.
        force: Vec3,
    }
}

payload! {
    /// What a `net.` event carries.
    NetEvent as AckeeNetEventData {
        /// The client; for `net.ClientRejoined`, the id it has now.
        client: u32,
        /// For `net.ClientRejoined`, the id it had before.
        previous: u32,
    }
}

payload! {
    /// What `water.Enter` and `water.Exit` carry (ABI 1.61).
    WaterEvent as AckeeWaterEventData {
        /// The body of water.
        body: Entity,
    }
}

payload! {
    /// What `gate.Pass` carries, raised on the gate (ABI 1.64).
    GatePass as AckeeGatePass {
        /// What passed it.
        entity: Entity,
        /// When, in seconds of fixed steps since the game began, to a part of a step.
        seconds: f64,
        group: u32,
        order: u32,
        /// `ACKEE_GATE_*`; see the methods.
        flags: u32,
        /// The rounds it has made, this one included.
        rounds: u32,
    }
}

payload! {
    /// What `vehicle.Damaged` carries, raised on the vehicle (ABI 1.66).
    VehicleDamaged as AckeeVehicleDamaged {
        /// Where it was hit, in the world.
        point: Vec3,
        /// How much that changed its speed by, metres a second, and how bad it was, 0 to 1.
        change: f32,
        harm: f32,
    }
}

payload! {
    /// What `deform.Dent` carries, raised on what was dented (ABI 1.66).
    DeformDent as AckeeDeformDent {
        /// Where, in the world.
        point: Vec3,
        /// How much it changed the speed by, metres a second, and how deep the dent is, metres.
        change: f32,
        depth: f32,
        /// What it hit.
        other: Entity,
    }
}

payload! {
    /// What `deform.PartOff` carries, raised on the entity the part was on (ABI 1.66).
    DeformPartOff as AckeeDeformPartOff {
        part: Entity,
        /// 1 where it broke, 0 where it came off.
        broken: u32,
    }
}

payload! {
    /// What `parts.Failed` carries, raised on the assembly (ABI 1.67).
    PartFailed as AckeePartFailed {
        /// Which of its places the part is at, as
        /// [`Context::assembly_place_name`](crate::Context::assembly_place_name) counts them.
        place: u32,
    }
}

impl GatePass {
    /// It was passed against its forward.
    pub fn backwards(&self) -> bool {
        self.flags & ACKEE_GATE_BACKWARDS != 0
    }

    /// It was the gate that came next.
    pub fn in_order(&self) -> bool {
        self.flags & ACKEE_GATE_IN_ORDER != 0
    }

    /// It ended a round.
    pub fn round(&self) -> bool {
        self.flags & ACKEE_GATE_ROUND != 0
    }
}

/// One thing that fired a system.
#[derive(Debug, Clone, Copy)]
pub struct SystemEvent<'a> {
    raw: AckeeSystemEvent,
    /// The event's data lives as long as the system's run.
    _run: PhantomData<&'a SystemCtx>,
}

impl SystemEvent<'_> {
    /// The entity it happened to; `None` for an event of the whole world. It may be gone by now,
    /// and always is for a despawn.
    pub fn entity(&self) -> Option<Entity> {
        (self.raw.entity != AckeeEntity::default()).then_some(Entity(self.raw.entity))
    }

    /// What it was sent with, as `T`: the type the sender used. `None` if it carries nothing, or
    /// a value of another size.
    pub fn data<T: EventData>(&self) -> Option<T> {
        let sized = self.raw.data_size as usize == size_of::<T>();
        // SAFETY: the host's bytes, valid until the system's run returns, are a value of a type
        // this size, which the sender and this system agree is `T`; they are copied out,
        // whatever their alignment.
        (sized && !self.raw.data.is_null())
            .then(|| unsafe { self.raw.data.cast::<T>().read_unaligned() })
    }
}

/// What fired the running system, oldest first: a parameter of a system with a trigger. A rule
/// function has [`Context::events`].
pub struct Events<'a> {
    raw: &'a AckeeContext,
}

impl std::fmt::Debug for Events<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Events").field("len", &self.len()).finish()
    }
}

impl<'a> Events<'a> {
    #[doc(hidden)]
    pub fn new(ctx: &'a SystemCtx) -> Self {
        Self {
            raw: ctx.raw_engine(),
        }
    }

    pub fn len(&self) -> usize {
        let engine = Context { raw: self.raw };
        if !engine.has_triggers() {
            return 0;
        }
        host_call!(engine, system_event_count) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = SystemEvent<'a>> + use<'a> {
        let engine_raw = self.raw;
        (0..self.len() as u32).filter_map(move |index| {
            let mut raw = AckeeSystemEvent {
                entity: AckeeEntity::default(),
                data: std::ptr::null(),
                data_size: 0,
                _reserved: 0,
            };
            let engine = Context { raw: engine_raw };
            host_call!(engine, system_event, index, &mut raw).then_some(SystemEvent {
                raw,
                _run: PhantomData,
            })
        })
    }
}

impl<'a> Context<'a> {
    /// What fired the rule this function was called for (ABI 1.59): its one event, or nothing for
    /// a rule without a trigger and for any other caller.
    pub fn events(&self) -> Events<'a> {
        Events { raw: self.raw }
    }

    /// The time step of the running system, or of the rule this function was called for, in
    /// seconds (ABI 1.59): the fixed step in the fixed update, and otherwise the frame's time.
    /// 0 on an older host.
    pub fn delta_seconds(&self) -> f32 {
        if self.api().abi_minor < ACKEE_RULE_FUNCTIONS_MINOR {
            return 0.0;
        }
        host_call!(self, system_delta)
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.58 triggers and events with data.
    pub fn has_triggers(&self) -> bool {
        self.api().abi_minor >= ACKEE_TRIGGERS_MINOR
    }

    /// Raises the event `name` with `data`, on an entity or (`None`) on the whole world: systems
    /// with `on_event = name` run when their stage next does, and observers of it on the entity
    /// at the end of the stage. `&()` sends no data. From a behaviour's parallel tick it is
    /// queued. False for an empty name, a dead entity, more than `ACKEE_EVENT_MAX_DATA` bytes, a
    /// system that is not main-thread (it uses [`Commands::send_event`]), and on an older host.
    pub fn send_event<T: EventData>(
        &mut self,
        entity: impl Into<Option<Entity>>,
        name: &str,
        data: &T,
    ) -> bool {
        if !self.has_triggers() {
            return false;
        }
        let entity = entity.into().unwrap_or_default();
        host_call!(
            self,
            event_send,
            entity.0,
            name.as_ptr().cast(),
            name.len(),
            std::ptr::from_ref(data).cast(),
            size_of::<T>() as u32
        )
    }
}

impl Commands {
    /// Queues raising the event `name` with `data`, as [`Context::send_event`] does. The entity
    /// may be one this queue spawned.
    pub fn send_event<T: EventData>(
        &mut self,
        entity: impl Into<Option<Entity>>,
        name: &str,
        data: &T,
    ) -> bool {
        self.with_context(|ctx| ctx.send_event(entity, name, data))
            .unwrap_or(false)
    }
}
