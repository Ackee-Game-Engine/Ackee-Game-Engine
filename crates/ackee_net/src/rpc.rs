//! Remote procedure calls: gameplay functions flagged `server`, `client` or `multicast`,
//! called on one machine and run on another.
//!
//! RPCs are ordinary reflected functions (the Phase 6 function registry); their flags say
//! where they run. Both sides list them in an [`RpcSchema`] (sorted by component and
//! function, hashed into the handshake), so a call travels as an [`RpcCall`]: the entity's
//! network id, the function's index in the schema, and its arguments encoded by their
//! parameter types, with entity references as network ids. Reliable RPCs go on the reliable
//! ordered channel, after the spawn of the entity they target; the others on the
//! unreliable one. A server limits how many calls each client may make with a
//! [`RateLimiter`].

use std::fmt;

use ackee_ecs::World;
use ackee_reflect::binary::{self, BitReader, BitWriter};
use ackee_reflect::{FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, PropertyValue};

use crate::ids::NetId;
use crate::registry::{entity_to_net, map_entities, net_to_entity};
use crate::transport::Channel;
use crate::wire;

/// The largest RPC message, in bytes; bigger calls are refused on both ends.
pub const MAX_RPC_BYTES: usize = 1024;
/// Calls per second a client may make to the server, on average.
pub const DEFAULT_RPC_RATE: f32 = 20.0;
/// Calls a client may make at once before the average applies.
pub const DEFAULT_RPC_BURST: f32 = 40.0;
/// Steps per tick of a call's view tick.
const VIEW_TICK_UNITS: f64 = 16.0;

/// Where an RPC runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RpcKind {
    /// Called by the client that owns the entity; runs on the server.
    Server,
    /// Called by the server; runs on the client that owns the entity.
    Client,
    /// Called by the server; runs there and on every client the entity is relevant to.
    Multicast,
}

impl RpcKind {
    /// The kind a function's flags declare, if it is an RPC. A function with several RPC
    /// flags counts as the first of server, client, multicast.
    pub fn of(flags: FunctionFlags) -> Option<Self> {
        if flags.contains(FunctionFlags::RPC_SERVER) {
            Some(Self::Server)
        } else if flags.contains(FunctionFlags::RPC_CLIENT) {
            Some(Self::Client)
        } else if flags.contains(FunctionFlags::RPC_MULTICAST) {
            Some(Self::Multicast)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Client => "client",
            Self::Multicast => "multicast",
        }
    }
}

impl fmt::Display for RpcKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One RPC in the schema.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcDesc {
    /// The component type's qualified name (`module.Type`).
    pub component: String,
    pub function: String,
    pub kind: RpcKind,
    pub reliable: bool,
    pub params: Vec<ParamDesc>,
}

impl RpcDesc {
    /// The channel its calls travel on.
    pub fn channel(&self) -> Channel {
        if self.reliable {
            Channel::ReliableOrdered
        } else {
            Channel::Unreliable
        }
    }
}

/// Every RPC of the loaded gameplay types, in an order both sides agree on.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcSchema {
    rpcs: Vec<RpcDesc>,
    hash: u64,
}

impl Default for RpcSchema {
    fn default() -> Self {
        Self::new(std::iter::empty())
    }
}

impl RpcSchema {
    /// The RPCs among `functions` (component name, function), sorted by component and
    /// function name.
    pub fn new(functions: impl IntoIterator<Item = (String, FunctionDesc)>) -> Self {
        let mut rpcs: Vec<RpcDesc> = functions
            .into_iter()
            .filter_map(|(component, function)| {
                let kind = RpcKind::of(function.flags)?;
                Some(RpcDesc {
                    component,
                    reliable: function.flags.contains(FunctionFlags::RELIABLE),
                    function: function.name,
                    kind,
                    params: function.params,
                })
            })
            .collect();
        rpcs.sort_by(|a, b| (&a.component, &a.function).cmp(&(&b.component, &b.function)));
        rpcs.dedup_by(|a, b| a.component == b.component && a.function == b.function);
        let hash = Self::compute_hash(&rpcs);
        Self { rpcs, hash }
    }

    fn compute_hash(rpcs: &[RpcDesc]) -> u64 {
        // FNV-1a, like the replication registry's.
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(b"rpcs");
        feed(&(rpcs.len() as u64).to_le_bytes());
        for rpc in rpcs {
            for name in [&rpc.component, &rpc.function] {
                feed(&(name.len() as u64).to_le_bytes());
                feed(name.as_bytes());
            }
            feed(&[rpc.kind as u8, u8::from(rpc.reliable)]);
            let params: Vec<FieldDesc> = rpc
                .params
                .iter()
                .map(|p| FieldDesc::new(p.name.clone(), p.ty.clone(), 0))
                .collect();
            feed(&binary::schema_hash(&params).to_le_bytes());
        }
        hash
    }

    /// Folded into the handshake's schema hash: machines with other RPCs do not connect.
    pub fn hash(&self) -> u64 {
        self.hash
    }

    pub fn len(&self) -> usize {
        self.rpcs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rpcs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &RpcDesc> {
        self.rpcs.iter()
    }

    pub fn get(&self, index: u16) -> Option<&RpcDesc> {
        self.rpcs.get(usize::from(index))
    }

    /// The index of `component`'s (qualified name) `function`, if it is an RPC.
    pub fn index_of(&self, component: &str, function: &str) -> Option<u16> {
        let index = self
            .rpcs
            .binary_search_by(|r| {
                (r.component.as_str(), r.function.as_str()).cmp(&(component, function))
            })
            .ok()?;
        u16::try_from(index).ok()
    }
}

/// Why an RPC message could not be made or read.
#[derive(Debug, Clone, PartialEq)]
pub enum RpcError {
    /// No RPC with this index in the schema.
    Unknown(u16),
    /// Arguments that do not match the parameters.
    Arguments(String),
    /// A message over [`MAX_RPC_BYTES`].
    TooLarge(usize),
    /// Bytes that do not decode.
    Malformed(String),
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(index) => write!(f, "no RPC number {index}"),
            Self::Arguments(message) => write!(f, "bad RPC arguments: {message}"),
            Self::TooLarge(bytes) => {
                write!(
                    f,
                    "an RPC of {bytes} bytes is over the {MAX_RPC_BYTES}-byte limit"
                )
            }
            Self::Malformed(message) => write!(f, "malformed RPC: {message}"),
        }
    }
}

impl std::error::Error for RpcError {}

/// A call to an RPC on a replicated entity.
#[derive(Debug, Clone, PartialEq)]
pub struct RpcCall {
    pub id: NetId,
    /// The RPC's index in the [`RpcSchema`].
    pub index: u16,
    /// The arguments, with entity references as this machine's entities.
    pub args: Vec<PropertyValue>,
    /// For a client's call: the server tick it was showing remote entities at when it made
    /// the call (fractional), so the server can judge it against that world.
    pub view_tick: Option<f64>,
}

impl RpcCall {
    /// The message for this call. Entity arguments become network ids (0 for entities
    /// without one).
    pub fn encode(&self, schema: &RpcSchema, world: &World) -> Result<Vec<u8>, RpcError> {
        let desc = schema
            .get(self.index)
            .ok_or(RpcError::Unknown(self.index))?;
        if self.args.len() != desc.params.len() {
            return Err(RpcError::Arguments(format!(
                "`{}` takes {} arguments, got {}",
                desc.function,
                desc.params.len(),
                self.args.len()
            )));
        }
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::RPC), 8);
        writer.write_varint(u64::from(self.id.0));
        writer.write_bits(u64::from(self.index), 16);
        match self.view_tick {
            Some(view) => {
                writer.write_bool(true);
                writer.write_varint((view.max(0.0) * VIEW_TICK_UNITS).round() as u64);
            }
            None => writer.write_bool(false),
        }
        for (arg, param) in self.args.iter().zip(&desc.params) {
            let mapped = map_entities(arg, &|bits| entity_to_net(world, bits));
            binary::write_value(&mut writer, &param.ty, &mapped, None)
                .map_err(|e| RpcError::Arguments(format!("`{}`: {e}", param.name)))?;
        }
        let bytes = writer.finish();
        if bytes.len() > MAX_RPC_BYTES {
            return Err(RpcError::TooLarge(bytes.len()));
        }
        Ok(bytes)
    }

    /// Reads an RPC message: `None` if `bytes` is another kind of message. Entity
    /// arguments become this machine's entities (0 for ones it does not have).
    pub fn decode(
        bytes: &[u8],
        schema: &RpcSchema,
        world: &World,
    ) -> Option<Result<RpcCall, RpcError>> {
        if wire::kind(bytes) != Some(wire::RPC) {
            return None;
        }
        Some(Self::decode_body(bytes, schema, world))
    }

    fn decode_body(bytes: &[u8], schema: &RpcSchema, world: &World) -> Result<RpcCall, RpcError> {
        if bytes.len() > MAX_RPC_BYTES {
            return Err(RpcError::TooLarge(bytes.len()));
        }
        let malformed = |e: binary::DecodeError| RpcError::Malformed(e.to_string());
        let mut reader = BitReader::new(bytes);
        reader.read_bits(8).map_err(malformed)?;
        let id = u32::try_from(reader.read_varint().map_err(malformed)?)
            .map_err(|_| RpcError::Malformed("entity id out of range".into()))?;
        let index = reader.read_bits(16).map_err(malformed)? as u16;
        let view_tick = if reader.read_bool().map_err(malformed)? {
            Some(reader.read_varint().map_err(malformed)? as f64 / VIEW_TICK_UNITS)
        } else {
            None
        };
        let desc = schema.get(index).ok_or(RpcError::Unknown(index))?;
        let mut args = Vec::with_capacity(desc.params.len());
        for param in &desc.params {
            let value = binary::read_value(&mut reader, &param.ty, None).map_err(malformed)?;
            args.push(map_entities(&value, &|id| net_to_entity(world, id)));
        }
        // Whatever is left is padding to the byte.
        if reader.remaining_bits() >= 8 {
            return Err(RpcError::Malformed("bytes after the arguments".into()));
        }
        Ok(RpcCall {
            id: NetId(id),
            index,
            args,
            view_tick,
        })
    }
}

/// A token bucket: `rate` calls a second on average, up to `burst` at once.
#[derive(Debug, Clone, PartialEq)]
pub struct RateLimiter {
    rate: f32,
    burst: f32,
    tokens: f32,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_RPC_RATE, DEFAULT_RPC_BURST)
    }
}

impl RateLimiter {
    /// A full bucket.
    pub fn new(rate: f32, burst: f32) -> Self {
        let burst = burst.max(1.0);
        Self {
            rate: rate.max(0.0),
            burst,
            tokens: burst,
        }
    }

    /// Time passes and the bucket refills.
    pub fn advance(&mut self, seconds: f32) {
        self.tokens = (self.tokens + self.rate * seconds.max(0.0)).min(self.burst);
    }

    /// Takes a call's worth if there is one.
    pub fn try_take(&mut self) -> bool {
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub fn tokens(&self) -> f32 {
        self.tokens
    }
}

/// Counts of what happened to RPCs on one machine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RpcStats {
    /// Calls sent to other machines (one per recipient).
    pub sent: u64,
    /// RPC messages received.
    pub received: u64,
    /// Received calls that ran.
    pub invoked: u64,
    /// Calls refused where they were made: the wrong side, not the owner, not replicated.
    pub denied: u64,
    /// Received calls dropped by the rate limit.
    pub rate_limited: u64,
    /// Received calls refused: malformed, the wrong kind for this side, a caller that does
    /// not own the entity, an entity this machine does not have, or a failed invocation.
    pub rejected: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_ecs::Entity;
    use ackee_reflect::TypeDesc;

    use crate::ids::NetEntityMap;

    fn function(name: &str, flags: FunctionFlags, params: &[(&str, TypeDesc)]) -> FunctionDesc {
        FunctionDesc {
            name: name.into(),
            flags,
            params: params
                .iter()
                .map(|(n, ty)| ParamDesc {
                    name: (*n).into(),
                    ty: ty.clone(),
                })
                .collect(),
            returns: None,
        }
    }

    fn schema() -> RpcSchema {
        RpcSchema::new([
            (
                "game.Player".to_string(),
                function(
                    "fire",
                    FunctionFlags::RPC_SERVER | FunctionFlags::RELIABLE,
                    &[("target", TypeDesc::Entity), ("power", TypeDesc::F32)],
                ),
            ),
            (
                "game.Player".to_string(),
                function("total", FunctionFlags::PURE, &[]),
            ),
            (
                "game.Door".to_string(),
                function(
                    "slam",
                    FunctionFlags::RPC_MULTICAST,
                    &[("name", TypeDesc::String)],
                ),
            ),
            (
                "game.Player".to_string(),
                function(
                    "hurt",
                    FunctionFlags::RPC_CLIENT,
                    &[("amount", TypeDesc::I32)],
                ),
            ),
        ])
    }

    #[test]
    fn the_schema_lists_rpcs_in_order_and_hashes_them() {
        let schema = schema();
        let names: Vec<(&str, &str, RpcKind, bool)> = schema
            .iter()
            .map(|r| {
                (
                    r.component.as_str(),
                    r.function.as_str(),
                    r.kind,
                    r.reliable,
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("game.Door", "slam", RpcKind::Multicast, false),
                ("game.Player", "fire", RpcKind::Server, true),
                ("game.Player", "hurt", RpcKind::Client, false),
            ],
            "sorted, without the plain function"
        );
        assert_eq!(schema.index_of("game.Player", "hurt"), Some(2));
        assert_eq!(schema.index_of("game.Player", "total"), None);
        assert_eq!(schema.get(1).unwrap().channel(), Channel::ReliableOrdered);
        assert_eq!(schema.get(0).unwrap().channel(), Channel::Unreliable);

        let listed: Vec<&RpcDesc> = schema.iter().collect();
        let reordered = RpcSchema::new(listed.into_iter().rev().map(|r| {
            let flags = match r.kind {
                RpcKind::Server => FunctionFlags::RPC_SERVER,
                RpcKind::Client => FunctionFlags::RPC_CLIENT,
                RpcKind::Multicast => FunctionFlags::RPC_MULTICAST,
            };
            let flags = if r.reliable {
                flags | FunctionFlags::RELIABLE
            } else {
                flags
            };
            (
                r.component.clone(),
                FunctionDesc {
                    name: r.function.clone(),
                    flags,
                    params: r.params.clone(),
                    returns: None,
                },
            )
        }));
        assert_eq!(
            reordered.hash(),
            schema.hash(),
            "the order they are found in does not matter"
        );
        let unreliable_fire = RpcSchema::new([(
            "game.Player".to_string(),
            function(
                "fire",
                FunctionFlags::RPC_SERVER,
                &[("target", TypeDesc::Entity), ("power", TypeDesc::F32)],
            ),
        )]);
        let reliable_fire = RpcSchema::new([(
            "game.Player".to_string(),
            function(
                "fire",
                FunctionFlags::RPC_SERVER | FunctionFlags::RELIABLE,
                &[("target", TypeDesc::Entity), ("power", TypeDesc::F32)],
            ),
        )]);
        assert_ne!(unreliable_fire.hash(), reliable_fire.hash());
        assert_ne!(RpcSchema::default().hash(), reliable_fire.hash());
        assert_eq!(RpcKind::of(FunctionFlags::PURE), None);
    }

    #[test]
    fn calls_round_trip_with_entity_references_as_network_ids() {
        let schema = schema();
        let mut server = World::new();
        let target = server.spawn();
        server.insert(target, NetId(42)).unwrap();
        let call = RpcCall {
            id: NetId(7),
            index: 1,
            args: vec![
                PropertyValue::Entity(target.to_bits()),
                PropertyValue::F32(2.5),
            ],
            view_tick: Some(1234.5625),
        };
        let bytes = call.encode(&schema, &server).unwrap();
        assert_eq!(wire::kind(&bytes), Some(wire::RPC));

        // The client has the target under another local entity.
        let mut client = World::new();
        let _ = client.spawn();
        let local = client.spawn();
        client.insert(local, NetId(42)).unwrap();
        let mut map = NetEntityMap::default();
        map.insert(NetId(42), local);
        client.insert_resource(map);
        let decoded = RpcCall::decode(&bytes, &schema, &client).unwrap().unwrap();
        assert_eq!(decoded.id, NetId(7));
        assert_eq!(
            decoded.view_tick,
            Some(1234.5625),
            "to a sixteenth of a tick"
        );
        assert_eq!(decoded.index, 1);
        assert_eq!(
            decoded.args,
            [
                PropertyValue::Entity(local.to_bits()),
                PropertyValue::F32(2.5)
            ]
        );
        // A world without it gets no entity.
        let empty = World::new();
        let decoded = RpcCall::decode(&bytes, &schema, &empty).unwrap().unwrap();
        assert_eq!(
            decoded.args[0],
            PropertyValue::Entity(Entity::from_bits(0).to_bits())
        );

        assert!(RpcCall::decode(&[wire::ACK, 1], &schema, &client).is_none());
    }

    #[test]
    fn bad_calls_are_refused() {
        let schema = schema();
        let world = World::new();
        let call = |index, args| RpcCall {
            id: NetId(1),
            index,
            args,
            view_tick: None,
        };
        assert_eq!(
            call(9, vec![]).encode(&schema, &world),
            Err(RpcError::Unknown(9))
        );
        assert!(matches!(
            call(2, vec![]).encode(&schema, &world),
            Err(RpcError::Arguments(_))
        ));
        assert!(matches!(
            call(2, vec![PropertyValue::F32(1.0)]).encode(&schema, &world),
            Err(RpcError::Arguments(_))
        ));
        assert!(matches!(
            call(0, vec![PropertyValue::String("x".repeat(2000))]).encode(&schema, &world),
            Err(RpcError::TooLarge(_))
        ));

        let good = call(2, vec![PropertyValue::I32(5)])
            .encode(&schema, &world)
            .unwrap();
        for cut in 1..good.len() {
            assert!(
                matches!(RpcCall::decode(&good[..cut], &schema, &world), Some(Err(_))),
                "cut at {cut}"
            );
        }
        let mut longer = good.clone();
        longer.extend([0, 0]);
        assert!(matches!(
            RpcCall::decode(&longer, &schema, &world),
            Some(Err(RpcError::Malformed(_)))
        ));
        let mut unknown = good.clone();
        unknown[2] = 0xff;
        assert!(matches!(
            RpcCall::decode(&unknown, &schema, &world),
            Some(Err(_))
        ));
        let mut huge = vec![wire::RPC];
        huge.resize(MAX_RPC_BYTES + 1, 0);
        assert_eq!(
            RpcCall::decode(&huge, &schema, &world),
            Some(Err(RpcError::TooLarge(MAX_RPC_BYTES + 1)))
        );
    }

    #[test]
    fn the_rate_limiter_allows_a_burst_then_the_rate() {
        let mut limiter = RateLimiter::new(10.0, 3.0);
        assert!((0..3).all(|_| limiter.try_take()));
        assert!(!limiter.try_take(), "the burst is spent");
        limiter.advance(0.05);
        assert!(!limiter.try_take(), "half a call's worth");
        limiter.advance(0.05);
        assert!(limiter.try_take());
        limiter.advance(100.0);
        assert!(
            (limiter.tokens() - 3.0).abs() < 1e-6,
            "never more than the burst"
        );
        let mut allowed = 0;
        for _ in 0..100 {
            limiter.advance(0.01);
            if limiter.try_take() {
                allowed += 1;
            }
        }
        assert!(
            (12..=14).contains(&allowed),
            "a second: the burst plus ten, got {allowed}"
        );
    }
}
