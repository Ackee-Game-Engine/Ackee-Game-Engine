//! Fuzz targets: every decoder that bytes from another machine reach, and a small mutation
//! engine to feed them.
//!
//! [`run`] decodes arbitrary bytes as one kind of message against a [`Fixture`] (a
//! replication registry, an input schema and an RPC schema with every kind of value, and a
//! world with networked entities). It must never panic, loop without end or allocate without
//! bound, whatever the bytes. [`seeds`] gives a valid message of each kind to start from, and
//! [`mutate`] derives new inputs from them.
//!
//! Two drivers use this: `crates/ackee_net/fuzz` (libFuzzer targets for `cargo fuzz`, with
//! seed corpora from the `net_fuzz_seeds` example) and `tests/fuzz.rs`, which runs every target
//! on mutated seeds as part of the test suite, or for as long as `ACKEE_FUZZ_SECONDS` says.
//! `scripts/fuzz.sh` runs whichever is available.

use ackee_core::math::Vec3;
use ackee_ecs::{Component, Entity, World};
use ackee_reflect::{
    FieldDesc, FieldFlags, FieldMeta, FunctionDesc, FunctionFlags, ParamDesc, PropertyValue,
    Quantization, TypeDesc,
};

use crate::input::{InputAck, InputCommand, InputSchema, decode_input, encode_input};
use crate::prediction::Ownership;
use crate::registry::{ReplicationRegistry, ReplicationSource};
use crate::rpc::{RpcCall, RpcSchema};
use crate::snapshot::{
    Despawn, ReplicatedEntity, SnapshotClient, Snapshotter, Spawn, decode_ack, encode_ack,
};
use crate::{NetEntityMap, NetId, Owner, PeerId, Replicated};

/// A kind of message a peer can send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// Hello, welcome and refusal.
    Handshake,
    /// A delta snapshot, decoded against a baseline the client holds.
    Snapshot,
    Ack,
    Input,
    InputAck,
    Spawn,
    Despawn,
    Ownership,
    Rpc,
    /// A connect token, decoded and checked against a server's gate (Phase 69c).
    Token,
}

impl Target {
    pub const ALL: [Self; 10] = [
        Self::Handshake,
        Self::Snapshot,
        Self::Ack,
        Self::Input,
        Self::InputAck,
        Self::Spawn,
        Self::Despawn,
        Self::Ownership,
        Self::Rpc,
        Self::Token,
    ];

    /// The target's name: its libFuzzer binary in `crates/ackee_net/fuzz` and its corpus
    /// directory.
    pub fn name(self) -> &'static str {
        match self {
            Self::Handshake => "handshake",
            Self::Snapshot => "snapshot",
            Self::Ack => "ack",
            Self::Input => "input",
            Self::InputAck => "input_ack",
            Self::Spawn => "spawn",
            Self::Despawn => "despawn",
            Self::Ownership => "ownership",
            Self::Rpc => "rpc",
            Self::Token => "token",
        }
    }
}

/// Values of the fixture's replicated component, in field order.
#[derive(Debug, Clone)]
struct FuzzValues(Vec<PropertyValue>);

impl Component for FuzzValues {}

#[derive(Debug)]
struct FuzzSource;

impl ReplicationSource for FuzzSource {
    fn has(&self, world: &World, entity: Entity) -> bool {
        world.has::<FuzzValues>(entity)
    }

    fn read(&self, world: &World, entity: Entity) -> Option<Vec<PropertyValue>> {
        world.get::<FuzzValues>(entity).map(|v| v.0.clone())
    }

    fn write(
        &self,
        world: &mut World,
        entity: Entity,
        field: usize,
        value: &PropertyValue,
    ) -> Result<(), String> {
        let values = world.get_mut::<FuzzValues>(entity).ok_or("no values")?;
        let slot = values.0.get_mut(field).ok_or("no field")?;
        *slot = value.clone();
        Ok(())
    }
}

/// What the targets decode against.
pub struct Fixture {
    pub registry: ReplicationRegistry,
    pub input_schema: InputSchema,
    pub rpc_schema: RpcSchema,
    pub world: World,
    /// The snapshot a client holds before the fuzzed delta arrives.
    baseline: Vec<u8>,
    /// A delta against that baseline.
    delta: Vec<u8>,
    /// A full snapshot of a later tick.
    full: Vec<u8>,
    /// The entity whose values the messages carry.
    entity: Entity,
}

impl std::fmt::Debug for Fixture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fixture").finish_non_exhaustive()
    }
}

fn quantized(min: f64, max: f64, bits: u32) -> Option<Quantization> {
    Some(Quantization { min, max, bits })
}

fn values(a: i32, text: &str, entity: Entity) -> Vec<PropertyValue> {
    vec![
        PropertyValue::I32(a),
        PropertyValue::F32(2.5),
        PropertyValue::String(text.into()),
        PropertyValue::Array(vec![PropertyValue::Quat([0.0, 0.0, 0.0, 1.0]); 3]),
        PropertyValue::Entity(entity.to_bits()),
        PropertyValue::Vec3([1.0, -2.0, 3.0]),
    ]
}

impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}

impl Fixture {
    pub fn new() -> Self {
        let field = |name: &str, ty, quantization| FieldDesc {
            name: name.into(),
            ty,
            offset: 0,
            meta: FieldMeta {
                flags: FieldFlags::REPLICATED,
                quantization,
                ..FieldMeta::default()
            },
        };
        let mut registry = ReplicationRegistry::new();
        registry.register(
            "Fuzz",
            vec![
                field("a", TypeDesc::I32, None),
                field("b", TypeDesc::F32, quantized(0.0, 10.0, 8)),
                field("c", TypeDesc::String, None),
                field(
                    "d",
                    TypeDesc::Array(Box::new(TypeDesc::Quat)),
                    quantized(-1.0, 1.0, 10),
                ),
                field("e", TypeDesc::Entity, None),
                field("f", TypeDesc::Vec3, quantized(-100.0, 100.0, 16)),
            ],
            FuzzSource,
        );

        let mut world = World::new();
        let entity = world.spawn();
        let other = world.spawn();
        world.insert(entity, NetId(1)).expect("alive");
        world.insert(other, NetId(2)).expect("alive");
        world
            .insert(entity, FuzzValues(values(7, "first", other)))
            .expect("alive");
        let mut map = NetEntityMap::default();
        map.insert(NetId(1), entity);
        map.insert(NetId(2), other);
        world.insert_resource(map);

        let names = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let input_schema = InputSchema::new(&names(&["Fire", "Jump"]), &names(&["MoveX", "MoveY"]));

        let param = |name: &str, ty| ParamDesc {
            name: name.into(),
            ty,
        };
        let rpc_schema = RpcSchema::new([
            (
                "game.Player".to_string(),
                FunctionDesc {
                    name: "fire".into(),
                    flags: FunctionFlags::RPC_SERVER | FunctionFlags::RELIABLE,
                    params: vec![
                        param("target", TypeDesc::Entity),
                        param("direction", TypeDesc::Vec3),
                        param("name", TypeDesc::String),
                    ],
                    returns: None,
                },
            ),
            (
                "game.Player".to_string(),
                FunctionDesc {
                    name: "cheer".into(),
                    flags: FunctionFlags::RPC_MULTICAST,
                    params: vec![param("loudness", TypeDesc::F32)],
                    returns: None,
                },
            ),
        ]);

        let mut fixture = Self {
            registry,
            input_schema,
            rpc_schema,
            world,
            baseline: Vec::new(),
            delta: Vec::new(),
            full: Vec::new(),
            entity,
        };
        let peer = PeerId(1);
        let mut snapshots = Snapshotter::new();
        snapshots.add_client(peer);
        let entities = |a: i32, text: &str| {
            vec![ReplicatedEntity {
                id: NetId(1),
                position: Vec3::ZERO,
                replicated: Replicated::default(),
                values: vec![(0, values(a, text, other))],
            }]
        };
        let first = entities(7, "first");
        snapshots.begin(&first);
        fixture.baseline = snapshots
            .build(peer, 1, None, &first, &fixture.registry, &fixture.world)
            .bytes;
        snapshots.ack(peer, 1);
        let second = entities(9, "second");
        snapshots.begin(&second);
        fixture.delta = snapshots
            .build(peer, 2, None, &second, &fixture.registry, &fixture.world)
            .bytes;
        let fresh = PeerId(2);
        snapshots.add_client(fresh);
        fixture.full = snapshots
            .build(fresh, 2, None, &second, &fixture.registry, &fixture.world)
            .bytes;
        fixture
    }
}

/// A valid message of `target`'s kind (a few, for some).
pub fn seeds(fixture: &Fixture, target: Target) -> Vec<Vec<u8>> {
    let other = fixture
        .world
        .resource::<NetEntityMap>()
        .and_then(|map| map.entity(&fixture.world, NetId(2)))
        .expect("the fixture's second entity");
    match target {
        Target::Handshake => crate::session::handshake_seeds(),
        Target::Token => crate::auth::token_seeds(),
        Target::Snapshot => vec![fixture.delta.clone(), fixture.full.clone()],
        Target::Ack => vec![encode_ack(12345)],
        Target::Input => {
            let mut first = InputCommand::empty(40, &fixture.input_schema);
            first.set_action(1, true, true);
            first.axes[0] = -0.5;
            first.view_tick = Some(35.25);
            let second = first.repeated(41);
            vec![encode_input(&[first, second], &fixture.input_schema)]
        }
        Target::InputAck => vec![
            InputAck {
                server_tick: 99,
                buffered: Some(-2),
            }
            .encode(),
        ],
        Target::Spawn => vec![
            Spawn {
                tick: 3,
                id: NetId(1 << 31),
                owner: Owner::Client(PeerId(4)),
                prefab: "prefabs/pawn.ron".into(),
                values: vec![(0, values(1, "spawned", other))],
            }
            .encode(&fixture.registry, &fixture.world),
        ],
        Target::Despawn => vec![
            Despawn {
                tick: 8,
                id: NetId(1),
            }
            .encode(),
        ],
        Target::Ownership => vec![
            Ownership {
                tick: 4,
                id: NetId(1),
                owner: Owner::Client(PeerId(2)),
            }
            .encode(),
        ],
        Target::Rpc => vec![
            RpcCall {
                id: NetId(1),
                index: fixture
                    .rpc_schema
                    .index_of("game.Player", "fire")
                    .expect("in the schema"),
                args: vec![
                    PropertyValue::Entity(fixture.entity.to_bits()),
                    PropertyValue::Vec3([0.0, 1.0, 0.0]),
                    PropertyValue::String("bang".into()),
                ],
                view_tick: Some(120.5),
            }
            .encode(&fixture.rpc_schema, &fixture.world)
            .expect("a valid call"),
        ],
    }
}

/// What a decoder made of an input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A valid message.
    Accepted,
    /// A message of the target's kind the decoder refused.
    Rejected,
    /// Not the target's kind of message.
    OtherKind,
}

/// Decodes `bytes` as `target`'s kind of message. Any outcome but a panic is fine.
pub fn run(target: Target, fixture: &Fixture, bytes: &[u8]) -> Outcome {
    let (registry, world) = (&fixture.registry, &fixture.world);
    let kind = |kind: u8| crate::wire::kind(bytes) == Some(kind);
    let outcome = |accepted: bool, of_kind: bool| match (accepted, of_kind) {
        (true, _) => Outcome::Accepted,
        (false, true) => Outcome::Rejected,
        (false, false) => Outcome::OtherKind,
    };
    match target {
        Target::Handshake => {
            let of_kind = kind(crate::wire::HELLO)
                || kind(crate::wire::WELCOME)
                || kind(crate::wire::REFUSED)
                || kind(crate::wire::ISSUED);
            outcome(crate::session::fuzz_handshake(bytes), of_kind)
        }
        // A token's first byte is its format version.
        Target::Token => outcome(
            crate::auth::fuzz_token(bytes),
            kind(crate::auth::TOKEN_VERSION),
        ),
        Target::Snapshot => {
            let mut client = SnapshotClient::new();
            client
                .decode(&fixture.baseline, registry, world)
                .expect("the fixture's baseline decodes");
            let accepted = client.decode(bytes, registry, world).is_ok();
            outcome(accepted, kind(crate::wire::SNAPSHOT))
        }
        Target::Ack => outcome(decode_ack(bytes).is_some(), kind(crate::wire::ACK)),
        Target::Input => outcome(
            matches!(decode_input(bytes, &fixture.input_schema), Some(Ok(_))),
            kind(crate::wire::INPUT),
        ),
        Target::InputAck => outcome(
            InputAck::decode(bytes).is_some(),
            kind(crate::wire::INPUT_ACK),
        ),
        Target::Spawn => outcome(
            matches!(Spawn::decode(bytes, registry, world), Some(Ok(_))),
            kind(crate::wire::SPAWN),
        ),
        Target::Despawn => outcome(
            matches!(Despawn::decode(bytes), Some(Ok(_))),
            kind(crate::wire::DESPAWN),
        ),
        Target::Ownership => outcome(
            matches!(Ownership::decode(bytes), Some(Ok(_))),
            kind(crate::wire::OWNER),
        ),
        Target::Rpc => {
            let decoded = RpcCall::decode(bytes, &fixture.rpc_schema, world);
            // A call that decodes re-encodes to a message that decodes to the same call.
            if let Some(Ok(call)) = &decoded
                && let Ok(again) = call.encode(&fixture.rpc_schema, world)
            {
                let back = RpcCall::decode(&again, &fixture.rpc_schema, world);
                assert!(
                    matches!(&back, Some(Ok(decoded)) if decoded.index == call.index && decoded.id == call.id),
                    "a decoded call re-encodes: {call:?} -> {back:?}"
                );
            }
            outcome(matches!(decoded, Some(Ok(_))), kind(crate::wire::RPC))
        }
    }
}

/// A xorshift generator: fuzzing needs repeatable, not good, randomness.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// A number below `bound` (which must be positive).
    pub fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }
}

/// The largest input [`mutate`] makes.
pub const MAX_INPUT: usize = 4096;

/// A new input from `input` (and sometimes a piece of `other`): bits flipped, bytes changed,
/// inserted or removed, truncated, duplicated, spliced, or made into extreme varints.
pub fn mutate(rng: &mut Rng, input: &[u8], other: &[u8]) -> Vec<u8> {
    let mut out = input.to_vec();
    for _ in 0..1 + rng.below(4) {
        match rng.below(9) {
            0 if !out.is_empty() => {
                let i = rng.below(out.len());
                out[i] ^= 1 << rng.below(8);
            }
            1 if !out.is_empty() => {
                let i = rng.below(out.len());
                out[i] = rng.next_u64() as u8;
            }
            2 => {
                let i = rng.below(out.len() + 1);
                out.insert(i, rng.next_u64() as u8);
            }
            3 if !out.is_empty() => {
                let start = rng.below(out.len());
                let end = (start + 1 + rng.below(8)).min(out.len());
                out.drain(start..end);
            }
            4 => {
                let len = rng.below(out.len() + 1);
                out.truncate(len);
            }
            5 if !out.is_empty() => {
                let start = rng.below(out.len());
                let end = (start + 1 + rng.below(16)).min(out.len());
                let piece: Vec<u8> = out[start..end].to_vec();
                let at = rng.below(out.len() + 1);
                out.splice(at..at, piece);
            }
            6 if !other.is_empty() => {
                let start = rng.below(other.len());
                let end = (start + 1 + rng.below(32)).min(other.len());
                let at = rng.below(out.len() + 1);
                out.splice(at..at, other[start..end].iter().copied());
            }
            7 => {
                // A run of continuation bytes: the longest varint, or a huge length.
                let at = rng.below(out.len() + 1);
                let run = 1 + rng.below(10);
                out.splice(at..at, std::iter::repeat_n(0xFF, run));
            }
            _ if !out.is_empty() => {
                // Keep the kind byte sometimes wrong, sometimes right.
                if rng.below(4) == 0 {
                    out[0] = rng.next_u64() as u8;
                }
            }
            _ => out.push(rng.next_u64() as u8),
        }
    }
    out.truncate(MAX_INPUT);
    out
}

/// How a fuzzing run's inputs fared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub accepted: u64,
    pub rejected: u64,
    pub other_kind: u64,
}

impl Tally {
    pub fn total(&self) -> u64 {
        self.accepted + self.rejected + self.other_kind
    }

    fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Accepted => self.accepted += 1,
            Outcome::Rejected => self.rejected += 1,
            Outcome::OtherKind => self.other_kind += 1,
        }
    }

    pub fn merge(&mut self, other: Tally) {
        self.accepted += other.accepted;
        self.rejected += other.rejected;
        self.other_kind += other.other_kind;
    }
}

/// Runs `target` on its seeds and on `iterations` inputs mutated from them, from `seed`.
pub fn fuzz(fixture: &Fixture, target: Target, iterations: u64, seed: u64) -> Tally {
    let corpus = seeds(fixture, target);
    let mut tally = Tally::default();
    for input in &corpus {
        let outcome = run(target, fixture, input);
        assert_eq!(outcome, Outcome::Accepted, "{target:?}'s seeds are valid");
        tally.add(outcome);
    }
    let mut rng = Rng::new(seed ^ (target as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut current = corpus[0].clone();
    for i in 0..iterations {
        let base = if rng.below(8) == 0 {
            &corpus[rng.below(corpus.len())]
        } else {
            &current
        };
        let other = &corpus[rng.below(corpus.len())];
        let input = mutate(&mut rng, base, other);
        let outcome = run(target, fixture, &input);
        tally.add(outcome);
        // Wander from accepted inputs; go back to a seed after a rejection now and then.
        current = match outcome {
            Outcome::Accepted => input,
            _ if i % 16 == 0 => corpus[rng.below(corpus.len())].clone(),
            _ => current,
        };
    }
    tally
}
