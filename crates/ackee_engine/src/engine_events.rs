//! The engine's own events for triggered systems (ABI 1.58, ADR 0158). Behaviours hear of the same
//! things through callbacks and bindings; a system names the event in its trigger.
//!
//! | Event | On | Data |
//! |---|---|---|
//! | `physics.CollisionBegin`, `physics.CollisionEnd` | each entity | `AckeePhysicsEventData` |
//! | `physics.TriggerEnter`, `physics.TriggerExit` | each entity | `AckeePhysicsEventData` |
//! | `physics.ContactForce` | each entity | `AckeeContactForceEventData` |
//! | `physics.JointBroken` | the joint's entity | `AckeePhysicsEventData` |
//! | `net.ClientConnected`, `net.ClientDisconnected`, `net.ClientAway`, `net.ClientRejoined` | the world | `AckeeNetEventData` |
//! | `water.Enter`, `water.Exit` | the entity | `AckeeWaterEventData` (`water.rs`) |
//! | `replicated.<component>.<field>` | the entity | none |
//!
//! An event nobody watches costs a look in the world's list of watched names.

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_script_host::ScriptEvent;

pub const CLIENT_CONNECTED: &str = "net.ClientConnected";
pub const CLIENT_DISCONNECTED: &str = "net.ClientDisconnected";
pub const CLIENT_AWAY: &str = "net.ClientAway";
pub const CLIENT_REJOINED: &str = "net.ClientRejoined";

/// Appends a value as its C struct lays it out. Every field of the events' data is four bytes
/// wide and aligned, so there is no padding to write.
fn push_arg(out: &mut Vec<u8>, value: &PropertyValue) {
    match value {
        PropertyValue::Entity(bits) => {
            // An `AckeeEntity`, zeroed for none.
            let entity = Entity::from_bits(*bits);
            out.extend_from_slice(&entity.index().to_ne_bytes());
            out.extend_from_slice(&entity.generation().to_ne_bytes());
        }
        PropertyValue::F32(v) => out.extend_from_slice(&v.to_ne_bytes()),
        PropertyValue::Vec3(v) => v
            .iter()
            .for_each(|f| out.extend_from_slice(&f.to_ne_bytes())),
        _ => debug_assert!(
            false,
            "a physics event's argument is an entity, a float or a vector"
        ),
    }
}

/// Raises a step's physics events.
pub(crate) fn send_physics(world: &mut World, events: &[ScriptEvent]) {
    for event in events {
        let name = format!("{}.{}", event.component, event.name);
        let mut data = Vec::with_capacity(24);
        if world.logs_events(&name) {
            event.args.iter().for_each(|arg| push_arg(&mut data, arg));
        }
        world.send_event(Some(event.entity), &name, &data);
    }
}

/// Raises a connection's event.
pub(crate) fn send_net(world: &mut World, name: &str, client: u32, previous: u32) {
    let mut data = [0; 8];
    data[..4].copy_from_slice(&client.to_ne_bytes());
    data[4..].copy_from_slice(&previous.to_ne_bytes());
    world.send_event(None, name, &data);
}

/// Raises the events of the connections that dropped and came back this frame.
pub(crate) fn send_connections(world: &mut World, events: &crate::netplay::ConnectionEvents) {
    for &client in &events.away {
        send_net(world, CLIENT_AWAY, client, 0);
    }
    for &(old, new) in &events.rejoined {
        send_net(world, CLIENT_REJOINED, new, old);
    }
}

/// Raises the event of a replicated field marked to notify, whose value the server changed.
pub(crate) fn send_field_changed(world: &mut World, entity: Entity, component: &str, field: &str) {
    world.send_event(
        Some(entity),
        &format!("replicated.{component}.{field}"),
        &[],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_script_host::ffi;

    fn event(entity: Entity, name: &str, args: Vec<PropertyValue>) -> ScriptEvent {
        ScriptEvent {
            entity,
            component: crate::game::PHYSICS_EVENTS.to_owned(),
            name: name.to_owned(),
            args,
        }
    }

    /// The bytes are the C structs the SDKs read them as.
    #[test]
    fn the_data_is_laid_out_as_its_c_struct() {
        let mut world = World::new();
        let (a, b) = (world.spawn(), world.spawn());
        for name in ["physics.ContactForce", CLIENT_REJOINED] {
            world.log_events(name);
        }
        send_physics(
            &mut world,
            &[event(
                a,
                "ContactForce",
                vec![
                    PropertyValue::Entity(b.to_bits()),
                    PropertyValue::F32(2.5),
                    PropertyValue::Vec3([1.0, 2.0, 3.0]),
                ],
            )],
        );
        send_net(&mut world, CLIENT_REJOINED, 7, 3);
        let events: Vec<_> = world.events_since(0).cloned().collect();
        assert_eq!(events[0].entity, Some(a));
        assert_eq!(
            events[0].data.len(),
            size_of::<ffi::AckeeContactForceEventData>()
        );
        let word = |data: &[u8], offset: usize| -> [u8; 4] {
            data[offset..offset + 4].try_into().unwrap()
        };
        let force = &events[0].data;
        let at = std::mem::offset_of!(ffi::AckeeContactForceEventData, other);
        assert_eq!(u32::from_ne_bytes(word(force, at)), b.index());
        assert_eq!(u32::from_ne_bytes(word(force, at + 4)), b.generation());
        let at = std::mem::offset_of!(ffi::AckeeContactForceEventData, magnitude);
        assert_eq!(f32::from_ne_bytes(word(force, at)), 2.5);
        let at = std::mem::offset_of!(ffi::AckeeContactForceEventData, force);
        assert_eq!(f32::from_ne_bytes(word(force, at + 8)), 3.0);
        assert_eq!(events[1].entity, None);
        let at = std::mem::offset_of!(ffi::AckeeNetEventData, previous);
        assert_eq!(u32::from_ne_bytes(word(&events[1].data, at)), 3);
    }
}
