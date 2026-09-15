# ADR 0021: Replication schema

- **Status:** Accepted
- **Date:** 2026-09-14

## Context
Snapshots, prediction and RPCs all need the same answer to one question: which fields of
which components exist on the wire, in what order, and how are their values written? Both
ends must agree exactly, without exchanging descriptions at run time, and gameplay code in
two languages must be able to declare what it replicates without writing encoders.

Reflection v2 (ADR 0012) already describes every gameplay property with a type, flags
(`replicated`, `notify`) and quantization metadata, and ADR 0013 gave the engine a binary
value encoding with a schema hash. The engine's own state (transforms, physics, animation,
ragdolls) is not reflected the same way, and needs hand-written encoders with tuned
quantization.

## Decision
- **One registry, built the same way everywhere.** `ackee_net::ReplicationRegistry` holds
  *components*, each a name, a list of `FieldDesc`s and a `ReplicationSource` (the object
  that reads and writes the fields on an entity). Components and fields are sorted by name,
  so an index means the same thing on every machine; nothing is negotiated at run time.
- **Two kinds of sources.** The engine registers encoders for `Transform`, `Velocity`,
  `CharacterController`, `Animator` and `Ragdoll` (`ackee_engine::replication`); every
  loaded gameplay component type with fields flagged `replicated` is registered under its
  qualified name with a source that goes through the script host. The game plugin builds
  the registry at startup (after modules load) and keeps it as a world resource.
- **The schema hash** is FNV-1a over the component count, each name, and
  `ackee_reflect::binary::schema_hash` of its fields (names, types, enum values, struct
  fields and quantization). It is what the join handshake (ADR 0020) compares: a client
  whose build replicates different fields is refused before it can misread a snapshot.
- **Encoding** uses `ackee_reflect::binary`: varints for integers, raw bits for unquantized
  floats, ranged quantization from the field's metadata otherwise, smallest-three
  quaternions whenever a quaternion field has quantization, length-prefixed strings.
  Entity references are written as `NetId`s (0 for none or an entity without an id) and
  read back through the `NetEntityMap`, at any depth in arrays and structs.
- **Engine quantization.** Positions are quantized to 23 bits per axis within ±4096 m
  (0.98 mm steps); rotations are smallest-three; scale to 12 bits in 0–64; linear velocity
  to 16 bits within ±256 m/s, angular to 14 bits within ±64 rad/s; animator time to 22 bits
  over an hour, cross-fade time to 10 bits over 4 s, speed to 12 bits within ±8. A transform
  is 18 bytes. The ranges are constants in `ackee_engine::replication`; a game that needs a
  bigger world changes `WORLD_EXTENT` there (a future `[net]` key if it comes up).
- **What is not encoded.** Cross-fade progress and a ragdoll's blend are read-only: a client
  that receives a new clip or mode starts its own short blend (`CLIENT_CROSS_FADE`). The
  owner of a `Replicated` entity is not a field; it travels with spawns.
- **RPCs** (kinds, ownership checks, rate limits) are decided in their own milestone; they
  will use the same function registry and value encoding.

## Consequences
- **Good:** gameplay declares replication with one flag per property, in either language,
  and the encoding follows the type and quantization already on the property.
- **Good:** a mismatch between builds is caught at the door, not as garbage state.
- **Cost:** the engine encoders read through `PropertyValue`s, an allocation per field per
  entity; the snapshot milestone will measure it and add direct paths if the profiler says
  so.
- **Cost:** a field added to a replicated component changes the hash, so every player
  needs the new build. That is the intended behaviour for a shipped game's protocol.
