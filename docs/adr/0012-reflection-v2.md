# ADR 0012: Reflection v2: engine-allocated values, metadata tables and one function registry

- **Status:** Accepted
- **Date:** 2026-09-13

## Context
Up to ABI 1.3 a reflected property was a name, a scalar or vector type, and an offset. That was
enough to keep values across hot reloads and to show numbers in the inspector. It is not enough
for what the next phases need:
- **Networking (Phase 9):** replication and RPC flags, quantization, notify functions, and
  calling functions by name.
- **Visual scripting (Phase 10):** strings, enums, structs, arrays, and the same function
  signatures for C++ and Rust code.
- **The editor and scenes:** tooltips, ranges, categories, and scene values beyond numbers.

Two problems stand out.
- **Ownership.** The engine writes property values into module objects (hot reload, scenes,
  saves, later replication), and module code frees them. For a string or array that means one
  allocator both sides use, whatever compiler or standard library the module was built with.
- **Layout growth.** ADR 0011 froze the module-owned structs and added sized extension tables.
  The new data has to go through them without breaking 1.3 (or 1.1) modules.

## Decision
- **Kinds.** `ACKEE_PROPERTY_*` gains `STRING`, `ENTITY`, `ENUM` (`int32_t`), `VEC2`, `VEC4`,
  `COLOR`, `MAT4`, `ASSET` (a string path), `ARRAY`, `STRUCT` (in place) and `FIXED_ARRAY`. On the
  host, `ackee_reflect::TypeDesc` describes a full type (enum values, struct fields, element
  types), and `PropertyValue` holds any value.
- **Engine-allocated strings and arrays.** A string property is an `AckeeString` header
  (pointer, length, capacity), and an array an `AckeeArray` header of the same shape.
  - Their buffers only ever come from `AckeeApi::string_assign` and `array_resize`, and go back
    through `string_release` and `array_release`.
  - These four functions take a null host, so constructors and destructors can call them.
  - The engine implements them in `ackee_reflect::raw` and uses the same code when it writes
    values.
  - Array buffers are aligned to at least 16, so both sides free a buffer with the layout it was
    allocated with, even when they disagree about an element's alignment (glam's SIMD `Vec4`).
  - New elements are zero bytes, which every property type accepts. The derive for Rust enums
    only allows them in arrays when 0 is a variant. The engine only writes enum values that the
    enum declares.
  - Reads need no call.
- **SDK types.** Rust has `AString`, `AArray<T>` and `AssetPath`; C++ has `ackee::String`,
  `ackee::Array<T>` and `ackee::AssetPath`. They behave like the standard types, but allocate
  through the engine.
- **Metadata in the extension tables.**
  - `AckeeComponentExt` grows a field-extension table parallel to `fields[]`. Each
    `AckeeFieldExt` entry holds flags, element type, enum or struct name, fixed-array length,
    range, step, quantization, tooltip, category and notify function.
  - It also grows function and event tables.
  - `AckeeModuleExt` grows enum and struct tables.
  - Every table records its entry size, and the host copies each entry up to what both sides
    know (`read_prefix`). A 1.3 module's shorter entries read as "no metadata".
- **Functions and events.**
  - `AckeeFunctionInfo` describes a function: name, flags (`PURE`, `GRAPH_CALLABLE`, the RPC
    kinds, `RELIABLE`), typed parameters, result type, and an `invoke` entry point.
  - Arguments and results are `AckeeValue`, a tagged union. Text arguments are borrowed for the
    call, and results can't be text.
  - `call_function` calls any component's function by name in either language, and
    `component_get_field` and `component_set_field` read and write reflected fields.
  - `event_emit` checks the arguments against the declaration and queues the event. The host
    delivers events after the update to subscribers and to a per-frame list.
  - A component can't be called, or have its fields accessed, through the engine while one of
    its own callbacks runs. That would alias a live `&mut self` in Rust.
- **One registry.** The engine's own callable functions (`find_entity`, `set_global`,
  `spawn_prefab`, `raycast`, ...) are described with the same `FunctionDesc` in
  `ackee_script_host/src/natives.rs`, so tools, graphs and RPCs see one list.
- **Declaring things in the SDKs.**
  - Rust:
    - `#[property(replicated, notify = f, range(a, b), tooltip = "...", ...)]`
    - `#[event(name(param: Type))]` on the component
    - `#[derive(ackee::Enum)]` and `#[derive(ackee::Struct)]`
    - `#[ackee::functions]` with `#[function(...)]` on methods (the `ctx` parameter is optional)
  - C++:
    - `ACKEE_PROPERTY(T, name, ackee::replicated, ackee::range(a, b), ...)`, with the options
      as a compile-time `FieldMeta` template argument
    - `ACKEE_ENUM` and `ACKEE_STRUCT`
    - `ACKEE_FUNCTIONS(ACKEE_FUNCTION(name, options, ackee::params("a", "b")))`, with thunks
      generated from the member function pointer's type
    - `ACKEE_EVENTS(ACKEE_EVENT(name, ackee::param<T>("p")))`
  - C++ can't see parameter names, so `ackee::params` supplies them.
- **Scenes.** `PropertyLiteral` adds text, lists and maps. Enums are stored by value name, and
  struct fields that no longer exist are skipped. Entity references are stored by scene id
  since ADR 0013.
- **Hot reload.** Values restore by name when their type still fits. Structs whose fields
  changed keep the fields that still fit, and `transient` properties aren't kept.

## Consequences
- **Good:** the probe components `Inventory` (Rust) and `CppInventory` (C++) produce the same
  transcript line for line: descriptions, defaults, writes, scene round trips, calls, events and
  field access. They also call each other.
- **Good:** a module frozen at ABI 1.1 still loads and runs (`crates/ackee_script_host/test_modules/probe_abi_1_1`).
- **Good:** networking and graphs can build on the same descriptions and entry points instead of
  inventing their own.
- **Cost:**
  - Strings and arrays cost an engine call to change.
  - C++ array elements must tolerate being relocated by byte copies, which holds for property
    types but not for arbitrary classes.
  - C++ types with commas need an alias inside `ACKEE_PROPERTY`.
- **Cost:** the parallel tables must stay in step. Both SDKs build them from the same
  registration, and the host checks table sizes and argument types before calling module code.
- **Not yet:** text results, and struct and array arguments. (Entity references in scenes came
  with ADR 0013.)
