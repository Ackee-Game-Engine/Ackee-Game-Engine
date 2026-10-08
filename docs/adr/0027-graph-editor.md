# ADR 0027: The graph editor

- **Status:** Accepted
- **Date:** 2026-09-15

## Context
Graphs are files (ADR 0023) that compile against the loaded game's node registry (ADR 0024,
0025) and can be debugged in play-in-editor (ADR 0026). Writing them by hand, or generating
them with scripts as `samples/demo_graph` does, doesn't scale: the editor needs a node editor
with the usual tools (pan and zoom, a node search that knows what a dragged wire can connect
to, reroutes, comments, copy and paste, collapsing nodes into a function, variables and
functions, compile errors, references) and the debugger's overlays.

The editor's UI is egui 0.36. The node-graph crates for egui either don't support 0.36 or
don't expose what the debugger overlays need (breakpoint markers, the paused node, the
recent execution path, pin values on hover).

## Decision
- **Document logic in `ackee_editor_core`, no UI.** `graph_editor::GraphDocument` is one
  open graph file with its own `History` of `Edit::Graph` (the whole asset before and after;
  graphs are small). Every operation is a method that changes a copy of the asset and records
  one undo step, merging drags and repeated edits of the same field by key: adding and
  removing nodes and comment boxes, moving, wiring (checked against the registry: outputs to
  inputs, execution to execution, values of equal types or implicit widening, wildcards
  anything; a value input or an execution output holds one wire, so wiring replaces it),
  pin values and node settings, reroutes on a wire, copy and paste as RON (fresh ids, wires
  between copied nodes kept), collapsing a selection into a function (at most one execution
  wire in and out; one input per outside pin feeding the selection and one output per selected
  pin read outside; pure when the selection has no execution pins), variables, functions and
  event graphs (renames update every node using them), references, compiling, and searching
  the registry's catalog with a fuzzy score, optionally only for nodes with a pin that connects
  to a dragged wire. It is tested headless.
- **A custom egui canvas in `ackee_editor`.** Graph files open in closeable dock tabs (from
  the content browser, **File > Open Graph** listing the project's graph modules, or
  `--graph` for screenshots). The canvas draws nodes laid out from their registry definitions,
  wires as Bézier curves colored by type, comment boxes and a grid; the side panel lists
  sections and variables, edits the selected node's pin values and settings as RON literals,
  and shows compile problems and references, which jump to the node.
- **The keyboard follows the focused tab.** When a graph tab is focused, Ctrl+S and undo act
  on the graph and the scene shortcuts stand aside; the canvas handles its own keys (delete,
  copy, cut, paste, search, comment, breakpoints, framing, and stepping while paused).
  Closing a graph with unsaved changes asks first, and so does quitting.
- **Debugging in the canvas.** A graph file maps to its component type through the
  project's graph modules, so the canvas shows that type's breakpoints (F9 toggles them),
  outlines the node the debugger stopped at and its callers, highlights the nodes and wires
  the debugged instance ran in the last frames, and shows an output pin's value on hover while
  paused.
- **Saving is the reload.** A saved graph file changes its graph module's directory, which the
  running editor's hot reload already watches (ADR 0025).
- **One Rust minimum.** The milestone also moved the whole engine to the editor's Rust 1.96
  (ADR 0005 addendum).

## Consequences
- **Good:** every editing operation is covered by headless tests, and the UI is tested
  through egui with synthetic input without a GPU (`crates/ackee_editor/tests/graph_editor.rs`).
- **Good:** the canvas owns its drawing, so the debugger overlays and later features (live
  pin values, a minimap) need no upstream changes.
- **Cost:** a custom widget to maintain, and a registry rebuilt every few seconds while a graph
  is open (modules reload underneath it).
- **Limit:** pin values and settings are edited as RON text rather than typed widgets; node
  layout is manual (no auto-arrange yet); graph tabs don't reopen with the editor.

## Addendum: Phase 38a–c

The limits above are gone. Macros, function signatures and locals are edited in the panel and
through MCP; pin values have typed editors (`ackee_editor_core::pin_values`) that write the
same RON a hand-typed value would; and `graph_arrange` adds align, straighten, a deterministic
auto-arrange (columns by longest path over the wires with back edges dropped, ordered by three
barycentre sweeps), duplicate, promote to variable and split struct outputs. The canvas's
layout constants and pin positions moved into `graph_arrange` so the core can arrange what the
canvas draws. A node's split outputs are a `split` set in the file (left out when empty), since
splitting is how a node is drawn; wires from `Value.x` worked before and still do whether or not
the pin is split. Project search (`graph_search`) reads every graph file under the project, so
it finds nodes in graphs that aren't open. Bookmarks, palette favourites and open graph tabs
live in `.ackee/user.ron` with the breakpoints. An entity pin's editor offers only `none`: a
graph is an asset, not part of a scene, so a literal can't name one of a scene's entities.
