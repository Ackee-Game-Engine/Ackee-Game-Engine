# ADR 0123: The scripting ABI's host shims come from one table

- **Status:** Accepted
- **Date:** 2026-11-01
- **Phase:** 68f ("Stop the unsafe code growing with the API")
- **Builds on:** [ADR 0001](0001-c-abi-over-cxx.md), [ADR 0011](0011-abi-extension-tables.md)

## Context

Gameplay modules call the engine through `AckeeApi`, a C table of 430 function pointers at
ABI 1.50. Each was a hand-written `unsafe extern "C" fn` in `crates/ackee_script_host/src/api*.rs`:
about 40 files that between them held 461 `unsafe` blocks and 452 `unsafe fn`s, each shim
checking its own pointers, decoding its own UTF-8, copying its own out-buffers and choosing its
own order of checks. Across the branches the C ABI had taken the workspace from 1,080 `unsafe`
blocks to 1,957, and ABI 1.51 is about to add a hundred calls more
(`plans/abi-1.51-needs.md`). Phase 36a had already put the graph nodes in one declarative table
and Phase 14's MCP tools theirs; the shims were the last hand-copied layer.

## Decision

### One table, one row per call

`crates/ackee_script_host/src/abi_table.rs` is the ABI's host side. Each row is

```text
name(param: Kind, ...) -> Return = default; mode => engine_function;
```

for example

```text
entity_name(entity: AckeeEntity, out: TextOut) -> usize = 0; host => crate::api_gameplay::entity_name;
get_transform(entity: AckeeEntity, out: Out<AckeeTransform>) -> AckeeStatus = ACKEE_ERROR;
    own(entity) => crate::api::get_transform;
```

and `ackee_abi_core::abi_table!` turns the rows into the `extern "C"` shims, `HOST_API` (the
header's three version fields, then a field per row) and `ABI_CALLS` (the rows' names in order,
which the graph coverage and the generated node reference read instead of parsing `api.rs`). The
rows keep the hand-written table's order. The compiler holds every row to `AckeeApi`'s field
types, so a row whose kinds do not spell the C signature does not build.

- **Kinds** say which C parameters a logical parameter is and what the engine function gets:
  `Str` (`const char *, size_t` to `&str`), `OptStr`, `LossyStr`, `Bytes`, `OptBytes`, `AbiStr`,
  `NonNullAbiStr`, `OptAbiStr`, `In<T>`, `OptIn<T>`, `Out<T>`, `OptOut<T>`, `InOut<T>`,
  `TextOut` / `TextOut<N>` (the ABI's one truncation rule: copy what fits, no terminator, return
  the whole length), `ArrayIn<T, N>` / `ArrayOut<T, N>` / `OptArrayOut<T, N>` (`float v[4]`),
  `Slice<T, N>`, `StrictSlice<T, N>`, `SliceOut<T, N>`, `StrSlice<N>`, `StrPairs<N>`, `InValue`
  and `Values<N>` (tagged `AckeeValue`s read by their tag), `InText<T>` / `OptInText<T>`
  (structs whose fields carry text, through an `unsafe impl TextFields`), and `SizedIn<T>` /
  `SizedOut<T>` for ABI 1.51's versioned structs (read and written up to the smaller of the
  caller's `struct_size` and the host's, the rest zero; a size below the first version's
  refused). Any other type is a plain value, passed as it is.
- **The default** is what the call returns when an argument is refused, the host is missing,
  the call is refused in a parallel tick or the engine function panics.
- **Modes** are functions of the table's `modes` module: `host` (`with_host`, refused in a
  parallel tick), `parallel` (`with_host_parallel_safe`), `own(entity)`
  (`with_host_own_entity`), `free` (no host, under a panic guard) and `manual` (a hand-written
  shim at the path; nothing generated).
- **Engine functions** are safe Rust, `fn(&mut HostState, &mut World, decoded args...)`, in the
  `api_*.rs` files they always lived in. `HostState::script_host()` replaces the 30 raw derefs
  of the host's back-pointer.

### The core is a crate of its own

`crates/ackee_abi_core` holds every raw-pointer operation the shims need: the kinds' decoders
and writers, the panic guard and the macro. It depends on nothing but `ackee_script_api`, so
Miri runs its tests (both borrow models, strict provenance) in CI's `miri` step in seconds:
unit tests for each kind's edge cases (null, zero lengths, bad UTF-8, short buffers, a
`struct_size` from an older and from a newer module, misaligned pointers, panics) and a table of
generated shims over a stand-in host, called through raw function pointers as a module calls
them.

### A new call adds a row and no `unsafe`

`scripts/count_unsafe.py` counts `unsafe` blocks per crate (comments and literals removed) and
holds each crate to `scripts/unsafe-baseline.json`; CI's `unsafe-count` job (and
`scripts/ci-local.sh unsafe`) fails when a crate rises above its baseline without an entry in
`scripts/unsafe-allow.toml` naming how many more and why. A call that needs a new way of
reading a module's memory is a new kind in `ackee_abi_core`, where the Miri tests cover it.

### What stays hand-written

Eight calls are `manual` rows: `string_assign`, `string_release`, `array_resize`,
`array_release` (they manage the module's own string and array allocations),
`component_get_field`, `component_set_field` (they read and write a module object's memory
through reflection offsets) and `call_function`, `net_call_rpc` (they enter the host, call back
into the module with nothing borrowed, and enter the host again). Their work is raw memory by
nature; a kind for it would only move the same `unsafe` into the core.

*Update 2026-12-08:* nineteen rows are `manual` now. ABI 1.52's eleven data and system calls
([ADR 0151](0151-data-and-systems.md)) are hand-written too, with an allow-list entry for their
`unsafe` blocks.

## Behaviour

The generated shims decode their arguments in order and then reach the host, as almost every
hand-written one did, and the ABI's layout, order, names, version and truncation rules are
unchanged; every probe module, the frozen ABI 1.1 and 1.21 ones included, runs unchanged. Four
things differ, all at the edges:

1. **A null host pointer always returns the row's default.** A handful of hand-written shims
   computed a fallback and wrote it out when the host was missing: `text_get` copied the key,
   `wind_get`, `ui_screen_size`, `world_origin_get`, `terrain_biome_at`, `nav_find_path` and
   `table_get` wrote zeros or a default struct, and `ui_measure_text` and `pad_stick` wrote
   zeros. Modules only ever hold a host pointer the engine gave them, so no module sees it.
2. **A call refused in a parallel tick is refused whatever its arguments.** Some shims checked
   an argument (an empty name, a non-finite number, an unknown bus or shape) before reaching
   the host, so a bad argument in a parallel tick returned the default without naming the type
   as having reached outside the parallel subset. The check now runs in the engine function,
   after the mode, so the type is named. The return value is the same.
3. **A misaligned pointer is treated as null.** The hand-written shims read and wrote through
   it, which is undefined behaviour; the core refuses it as it refuses null.
4. **`profile_begin` and `profile_end` go through the parallel-safe host path.** They used to
   check only that the host pointer was not null, so they ran even with no world attached; they
   now also need the callback's world, which every callback has. They are still allowed in a
   parallel tick.

`log`, `audio_bus_find` and the like that never touched the host are `free` rows and still
answer with a null host.

## Consequences

- `ackee_script_host`'s `unsafe` blocks fell from 1,096 to 695 and its `unsafe fn`s from 522 to
  85; the shim files themselves (`api*.rs`, `bindings.rs`, `values.rs`) from 461 blocks and 452
  `unsafe fn`s to 60 and 15. The core adds 56 blocks of library code (one per kind in the
  macro, the rest in the decoders) and 40 in its tests. The workspace went from 2,256 blocks to
  1,951.
- ABI 1.51's calls are rows. A needs-file entry such as
  `int32_t (*leaderboard_count)(void *host, const char *board, size_t length)` is
  `leaderboard_count(board: Str) -> i32 = -1; host => crate::api_storefront::leaderboard_count;`
  and a safe `fn leaderboard_count(_: &mut HostState, world: &mut World, board: &str) -> i32`.
- Graph natives still call through `HOST_API` in `unsafe` blocks (`natives_api.rs`,
  `natives_context.rs`); generating safe in-process callers from the same rows would remove
  those too and is left for later.
