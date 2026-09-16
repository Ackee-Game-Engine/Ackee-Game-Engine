# ADR 0011: Growing the module description through sized extension tables

- **Status:** Accepted (ABI 1.4 added enum, struct, field-metadata, function and event tables through this mechanism; see [ADR 0012](0012-reflection-v2.md))
- **Date:** 2026-09-13

## Context
ADR 0001 made the C ABI append-only: new engine functions go at the end of `AckeeApi`, which carries `struct_size`, and a module may be older than the host but not newer.

That rule works for the table the host hands out. It doesn't work for the data a module hands back:
- `AckeeModuleDesc`, `AckeeComponentInfo` and `AckeeFieldInfo` are owned by the module.
- They have no size fields, and components and fields are arrays.
- Appending a field to `AckeeComponentInfo` changes the stride of the array. A host reading a 1.2 module with 1.3 layouts would read garbage.

Phase 6 needs new module data now, starting with `on_fixed_tick` (ADR 0008). Reflection v2, function and event registries, and RPC flags will need much more.

## Decision
- **Freeze the V1 structs.** `AckeeComponentInfo` and `AckeeFieldInfo` keep their 1.2 layout forever.
- **One trailing field.**
  - `AckeeModuleDesc` gains a single field, `ext: *const AckeeModuleExt`, which exists only in descriptions whose `abi_minor` is at least 3 (`ACKEE_MODULE_EXT_MINOR`).
  - The host reads the version first, then copies either the full description or only the 48-byte 1.2 prefix. It never holds a reference past the end of an older module's struct.
- **Extension structs say how big they are.**
  - `AckeeModuleExt { struct_size, component_ext_size, component_ext }`.
  - `component_ext` is an array parallel to `components`, whose entries are `component_ext_size` bytes each.
  - The host reads a field only if it lies within the size the module reported, and uses defaults otherwise.
  - New module data is appended to these structs (or new tables are added to `AckeeModuleExt`) without another version gate.
- **First entry.** `AckeeComponentExt::on_fixed_tick`. Both SDKs build the tables automatically:
  - Rust in `ackee::module!`;
  - C++ in `build_module_desc`, keeping the table parallel to the components that registered successfully.
- **ABI 1.3** also appends fixed-step and hierarchy functions to `AckeeApi` (ADR 0009).

## Consequences
- **Good:** modules built against 1.0–1.2 load unchanged (the host tests read an old-layout description), and future minors can add module data freely.
- **Good:** one mechanism serves every upcoming extension (reflection v2, functions, events, RPCs).
- **Cost:** two indirections and parallel arrays. The SDK macros must keep them in step, which they do by building both from the same registration.
- **Cost:** a module compiled with a newer SDK still can't run on an older host, as before.
