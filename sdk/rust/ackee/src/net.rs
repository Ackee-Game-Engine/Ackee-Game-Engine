//! ABI 1.7: networking.

use ackee_script_api::*;
use glam::Vec3;

use crate::{Context, Entity, Value};

/// What this machine is in a networked session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetMode {
    /// No networking.
    Standalone,
    /// A server without a local player.
    DedicatedServer,
    /// A server with a local player.
    ListenServer,
    /// Connected to a server.
    Client,
}

/// Who owns a replicated entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NetOwner {
    /// The server (no client).
    Server,
    /// The client with this id.
    Client(u32),
}

impl NetOwner {
    fn raw(self) -> u32 {
        match self {
            Self::Server => ACKEE_NET_SERVER,
            Self::Client(id) => id,
        }
    }
}

fn raw_str(s: &str) -> AckeeStr {
    AckeeStr {
        data: s.as_ptr().cast(),
        length: s.len(),
    }
}

impl Context<'_> {
    /// This machine's role.
    pub fn net_mode(&self) -> NetMode {
        // SAFETY: plain call.
        match unsafe { (self.api().net_mode)(self.raw.host) } {
            ACKEE_NET_DEDICATED_SERVER => NetMode::DedicatedServer,
            ACKEE_NET_LISTEN_SERVER => NetMode::ListenServer,
            ACKEE_NET_CLIENT => NetMode::Client,
            _ => NetMode::Standalone,
        }
    }

    /// Whether this machine is a dedicated or listen server.
    pub fn net_is_server(&self) -> bool {
        // SAFETY: plain call.
        unsafe { (self.api().net_is_server)(self.raw.host) }
    }

    /// This client's id, once it has joined a server.
    pub fn net_local_client(&self) -> Option<u32> {
        // SAFETY: plain call.
        let id = unsafe { (self.api().net_local_client)(self.raw.host) };
        (id != ACKEE_NET_SERVER).then_some(id)
    }

    /// Whether this machine decides the entity's state: servers and standalone play do;
    /// clients do not, even for the entities they own and predict.
    pub fn net_has_authority(&self, entity: Entity) -> bool {
        // SAFETY: plain call.
        unsafe { (self.api().net_has_authority)(self.raw.host, entity.0) }
    }

    /// Whether this machine's player controls the entity: on a client, the entities it
    /// owns; on a listen server or in standalone play, the ones no client owns; on a
    /// dedicated server, none.
    pub fn net_is_locally_controlled(&self, entity: Entity) -> bool {
        // SAFETY: plain call.
        unsafe { (self.api().net_is_locally_controlled)(self.raw.host, entity.0) }
    }

    /// Who owns a replicated entity; `None` for one that is not replicated.
    pub fn net_owner(&self, entity: Entity) -> Option<NetOwner> {
        // SAFETY: plain call.
        match unsafe { (self.api().net_owner)(self.raw.host, entity.0) } {
            ACKEE_NET_NO_OWNER => None,
            ACKEE_NET_SERVER => Some(NetOwner::Server),
            id => Some(NetOwner::Client(id)),
        }
    }

    /// Hands a replicated entity to a client, or back to the server. Only a machine with
    /// authority may.
    pub fn net_set_owner(&mut self, entity: Entity, owner: NetOwner) -> bool {
        // SAFETY: plain call.
        unsafe { (self.api().net_set_owner)(self.raw.host, entity.0, owner.raw()) == ACKEE_OK }
    }

    /// Spawns a prefab at `position` owned by `owner`, sent to clients if it is replicated.
    /// The prefab is instantiated at the end of the frame. Only a machine with authority may.
    pub fn net_spawn(&mut self, prefab: &str, position: Vec3, owner: NetOwner) -> Option<Entity> {
        let position = AckeeVec3 {
            x: position.x,
            y: position.y,
            z: position.z,
        };
        let mut out = AckeeEntity::default();
        // SAFETY: the string and vector are valid for the call and `out` is writable.
        let status = unsafe {
            (self.api().net_spawn)(
                self.raw.host,
                prefab.as_ptr().cast(),
                prefab.len(),
                &position,
                owner.raw(),
                &mut out,
            )
        };
        (status == ACKEE_OK).then_some(Entity(out))
    }

    /// Calls an RPC-flagged function of a component on an entity where its flags say it
    /// runs. `None` if the call failed or was refused; `Some(true)` when it runs here on
    /// the object whose callback is calling, which the engine cannot call into: the caller
    /// runs the function itself. The `rpc_*` methods `#[ackee::functions]` generates do
    /// that for you.
    pub fn net_call_rpc(
        &mut self,
        entity: Entity,
        component: &str,
        function: &str,
        args: &[Value<'_>],
    ) -> Option<bool> {
        let raw_args: Vec<AckeeValue> = args.iter().map(|a| a.to_raw()).collect();
        let mut run_here = false;
        // SAFETY: the strings and arguments are valid for the call and `run_here` writable.
        let status = unsafe {
            (self.api().net_call_rpc)(
                self.raw.host,
                entity.0,
                raw_str(component),
                raw_str(function),
                raw_args.as_ptr(),
                raw_args.len() as u32,
                &mut run_here,
            )
        };
        (status == ACKEE_OK).then_some(run_here)
    }
}
