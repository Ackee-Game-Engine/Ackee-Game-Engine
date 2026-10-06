# ADR 0023: Graph assets

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Phase 10 makes visual scripting graphs a third gameplay language. Before there is a node
registry, a compiler or an editor, the file format has to be settled, because everything
after it reads and writes it:
- **Merges.** Graphs live in the same repositories as code. Unreal's binary Blueprints can't
  be diffed or merged at all; a text format helps only if an edit changes few lines and the
  same graph always writes the same text.
- **Registry changes.** Nodes come from the engine, from C++ and Rust modules (ABI 1.4
  functions and events) and from other graphs. A graph opened by a build that lacks a module,
  or after a function was renamed, must not lose the nodes it can't resolve.
- **One type system.** Graph variables sit behind the same component model as C++ and Rust
  properties, so reflection, saves, the inspector, hot reload and replication treat them the
  same. Their types, flags and metadata must be reflection v2's (ADR 0012).
- **No module at load time.** Enum and struct types come from modules that may not be loaded
  when the asset is read (the editor opens a project before building it).

## Decision
- **RON, like scenes and prefabs.** `*.graph.ron` holds a `GraphAsset`: `version`, `kind`
  (`Component`, `FunctionLibrary` or `MacroLibrary`), `variables`, `event_graphs`, `functions`
  and `macros`. The crate is `ackee_graph`: no UI, no `unsafe`, builds for wasm.
- **Nodes are data, not types.** A node is a stable `id` (unique within its event graph,
  function or macro, shared with comment boxes), a string `key` (`flow.Branch`,
  `set.Transform.translation`, `call.Pickup.Collect`), a canvas position, the values of
  unconnected pins by pin name, node `settings` (a Sequence's output count, a custom event's
  parameters) and an optional comment. Nothing in the file depends on the registry, so
  `GraphAsset::unknown_keys` reports nodes no registry knows as warnings while the asset keeps
  them byte for byte.
- **Links name pins.** A link is `(from: (node, "pin"), to: (node, "pin"))`. Names survive a
  node gaining or reordering pins; indices would not.
- **Types are text.** Variables, parameters and locals write types as `f32`, `array<string>`,
  `Stats[3]` or `pickups.Mode` (`TypeExpr`). Enums and structs are resolved by name against
  the loaded modules when a graph is compiled. Function and macro pins may also be `exec`,
  and macro pins `wildcard`.
- **Values are scene literals.** Variable defaults and pin values use `PropertyLiteral`, the
  form scenes already use for property overrides, so a value reads the same in a scene and in
  a graph and converts to a `PropertyValue` the same way.
- **Variables are reflection v2 properties.** Flags are `replicated`, `save_game`,
  `transient`, `read_only` and `hidden`, plus `notify`, `range`, `step`, `quantization`,
  `tooltip` and `category`; `Variable::field` produces the `FieldDesc` the rest of the engine
  uses. Function flags are `pure` and the RPC kinds with `reliable`.
- **Canonical text.** Loading normalizes an asset: nodes and comments sorted by id, links by
  their ends without repeats, flags sorted. Variables, functions and macros keep their
  authored order, which is the inspector's and panels' order. `to_ron` writes the outline
  itself and each variable, parameter, local, node, link and comment on one line, with `\n`
  line ends on every platform: moving a node changes one line, and saving an unchanged asset
  changes nothing.
- **Versions are refused, not guessed.** The version is read first; a file of another version
  is refused with that version in the message rather than misread, and a field this version
  doesn't know is a parse error rather than dropped data. A format change bumps
  `GRAPH_VERSION` and adds an upgrade step.
- **Structural checks here, typed checks in the compiler.** `GraphAsset::validate` reports
  what is wrong whatever nodes exist: invalid or duplicate names, duplicate ids, links to
  missing nodes, contradictory flags (transient and saved, several RPC kinds, a reliable
  non-RPC), notify functions that don't exist or take inputs, defaults that don't fit simple
  types. Diagnostics carry a section, node id and pin name, the same location the compiler's
  errors and the editor's error list will use.

## Consequences
- **Good:** graph files diff and merge line by line, and three-way merges of different
  nodes in one graph rarely touch the same line.
- **Good:** a graph survives a missing module or a renamed function; the editor can show the
  lost nodes and let the user repair them.
- **Good:** the asset layer is independent of the registry, compiler, VM and editor, which
  can be built and tested against it one at a time.
- **Cost:** two nodes added concurrently on different branches can take the same id; the
  merge shows it as a duplicate-id error to fix by hand (the editor will offer to renumber).
- **Cost:** numbers in literals are written as floats (`1.0` for an `i32` default), as in
  scenes.
- **Cost:** the outline writer must be updated with each new field; a test compares its
  output with serde's for an asset that sets every field.

## Addendum: node keys and the registry (Phase 10b)
- **Keys name their source.** The first segment says where a node comes from, so a key never
  depends on which modules happen to be loaded: `flow`, `math`, `logic`, `string`, `entity`,
  `convert`, `latent`, `event` (built in); `function` and `macro` (the ends of a body);
  `self` and `local` (the asset's own variables, functions, custom events, macros and locals);
  `native` (engine functions); `get`, `set`, `call` and `on` followed by a component or
  library name and a member (`call.keypad_rust.Keypad.CheckCode`). The member is always the
  last segment, so qualified type names need no escaping. A short type name
  (`call.Keypad.CheckCode`) resolves while exactly one module declares it; the editor writes
  the qualified name.
- **Pins by name, settings for shape.** Nodes whose pins vary (Sequence outputs, switch cases,
  Select options, custom event parameters, input actions) take their shape from `settings`,
  and name their pins after what they stand for (`then_2`, the case `5`, the enum value
  `Sliding`), so reordering cases doesn't move links.
- **Generated math.** Math, comparison, logic, string and conversion nodes are generated per
  reflection v2 type (`math.Add.f32`, `math.Cross.vec3`, `convert.i32.f64`) rather than being
  wildcards resolved later, so each has fixed pin types, a fixed default and one VM operation.
  Enum equality is the one wildcard family.
- **Descriptions in, definitions out.** The registry is filled from `FunctionDesc`,
  `FieldDesc`, `EventDesc` and graph assets, not from the script host, so `ackee_graph` stays
  below the host in the dependency graph and the editor can list nodes for modules it has
  only described.
- **Checks split by knowledge.** `validate` needs nothing; `check_nodes` needs the registry
  (pins exist, directions and execution-versus-value agree, settings are valid, nodes sit
  where they may); type compatibility, conversions and wildcard resolution belong to the
  compiler.
- **Networking nodes follow the engine's ABI (1.7).** `net.HasAuthority` is an execution switch
  and `net.IsLocallyControlled` / `net.IsServer` pure queries, answered by the host. RPCs are
  not a separate node family: a custom event takes `rpc` and `reliable` settings, and calls to
  RPC-flagged events or functions (the graph's own or a module's) become RPC calls the host
  routes. `event.RepNotify` names a replicated variable in its settings, next to the variable's
  `notify` function.
