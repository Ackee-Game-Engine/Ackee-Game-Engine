//! `graph.*`: writing gameplay as a graph.
//!
//! Every change goes through `GraphDocument`, the same editing model the graph editor's
//! canvas drives, so wiring is checked against the node registry, undo works per document
//! and what is saved is the canonical file the editor would have written.
//!
//! A section is named `event:<name>`, `function:<name>` or `macro:<name>`. Leaving it out
//! means the graph's first event graph, which is where most editing happens.

use std::collections::BTreeMap;

use ackee_editor_core::graph_editor::GraphDocument;
use ackee_engine::graph::asset::{GraphKind, NodeId, PinRef};
use ackee_engine::graph::diagnostic::Section;
use ackee_engine::graph::registry::PinDir;
use ackee_engine::graph::{NodeRegistry, types::TypeExpr};
use ackee_engine::scene::format::PropertyLiteral;
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::Shared;
use crate::tools::{compact, failed, maybe, page};
use crate::toolset::{ToolError, ToolOutput, ToolSet};
use crate::value;

const KINDS: &[&str] = &[
    "component",
    "function_library",
    "macro_library",
    "types",
    "animation",
    "behaviour",
    "state_machine",
    "material",
];
const POS: ParamType = ParamType::Array(&ParamType::Number);
const IDS: ParamType = ParamType::Array(&ParamType::COUNT);

/// A pin: the node's id and the pin's name.
const PIN: &[Param] = &[
    Param::required("node", ParamType::COUNT, "The node's id"),
    Param::required("pin", ParamType::Text, "The pin's name"),
];

const GRAPH: Param = Param::optional(
    "graph",
    ParamType::Path,
    "The graph to work on; the open one when left out",
);

const SECTION: Param = Param::optional(
    "section",
    ParamType::Text,
    "`event:<name>`, `function:<name>` or `macro:<name>`; the first event graph when left out",
);

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "graph.list",
        title: "Graphs",
        summary: "Lists the project's graph files and which one is open.",
        details: "Three kinds of file live in a project. A component graph (`*.graph.ron`) \
                  is in a graph module and defines a component type; an animation graph \
                  (`*.animgraph.ron`) is one of a character's assets and a behaviour graph \
                  (`*.behaviour.ron`) one of an agent's, and both live under the asset root, \
                  so they have no module. All are listed by default.",
        permission: Permission::Read,
        params: &[Param::optional(
            "kind",
            ParamType::Enum(&["component", "animation", "behaviour"]),
            "List only graphs of this kind; all of them otherwise",
        )],
        result: "one entry per graph with its path, its kind, its graph module (component \
                 graphs only) and whether it is open and unsaved.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.open",
        title: "Open a graph",
        summary: "Opens a graph file and makes it the one the other tools work on.",
        details: "",
        permission: Permission::Read,
        params: &[Param::required(
            "path",
            ParamType::Path,
            "The `*.graph.ron` or `*.animgraph.ron` file, relative to the project",
        )],
        result: "the graph as `graph.describe` reports it.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.create",
        title: "Create a graph",
        summary: "Writes a new graph asset and opens it.",
        details: "A component graph is a gameplay component: its variables are its \
                  properties. A function or macro library holds pieces other graphs use. An \
                  animation graph reads parameters and produces one pose, and is written as \
                  `*.animgraph.ron`.",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "Where to write it"),
            Param::optional(
                "kind",
                ParamType::Enum(KINDS),
                "What it holds; a component by default",
            ),
        ],
        result: "the graph as `graph.describe` reports it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.describe",
        title: "Describe a graph",
        summary: "The open graph: its kind, variables, sections, nodes and wires.",
        details: "",
        permission: Permission::Read,
        params: &[GRAPH, SECTION],
        result: "the graph's kind and variables, the names of its event graphs, functions \
                 and macros, and the named section's nodes, wires and comments.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.catalog",
        title: "What can be placed",
        summary: "Every node the registry offers in a section.",
        details: "The catalog follows what is loaded: the built-in nodes, the engine's \
                  functions, every component's fields, functions and events, and this \
                  graph's own variables and functions.",
        permission: Permission::Read,
        params: &[
            GRAPH,
            SECTION,
            Param::optional("category", ParamType::Text, "Only this category"),
            Param::optional("offset", ParamType::COUNT, "Skip this many"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "one entry per node with its key, title and category.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.coverage",
        title: "How graphs reach the engine",
        summary: "Every call of the scripting API with the engine nodes that make it, or why \
                  graphs make it another way or not at all.",
        details: "Generated from the same table that gives graphs their `native.*` nodes, so a \
                  call missing a node is never silent: it is listed here with its reason \
                  (fields through `get.*` and `set.*`, functions through `call.*`, the ABI's \
                  own memory, consent).",
        permission: Permission::Read,
        params: &[
            Param::optional("call", ParamType::Text, "Only calls containing this text"),
            Param::optional("offset", ParamType::COUNT, "Skip this many"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "one entry per ABI call, in the ABI's order, with its `nodes` (catalog keys) \
                 or the `excluded` reason, and how many calls have nodes.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.search",
        title: "Find a node",
        summary: "The catalog, fuzzy-matched, best first.",
        details: "With `connect_to` only nodes with a pin that would connect to that one are \
                  returned, which is what the editor does when a wire is dragged into empty \
                  space.",
        permission: Permission::Read,
        params: &[
            GRAPH,
            SECTION,
            Param::required("query", ParamType::Text, "What to look for"),
            Param::optional(
                "connect_to",
                ParamType::Object(PIN),
                "Only nodes that would wire to this pin",
            ),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "the matching nodes, best first, each with its key, title and category.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_node",
        title: "Add a node",
        summary: "Places a node from the catalog.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required(
                "key",
                ParamType::Text,
                "The catalog key, such as `flow.Branch`",
            ),
            Param::optional("pos", POS, "Where on the canvas, as [x, y]"),
            Param::optional(
                "settings",
                ParamType::Any,
                "Settings the node starts with, such as a Sequence's `outputs`",
            ),
        ],
        result: "the new node's id.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_connected_node",
        title: "Add a node on a wire",
        summary: "Places a node and wires it straight to a pin.",
        details: "This is dragging a wire into empty space and picking a node: the pin that \
                  fits is chosen for you.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("from", ParamType::Object(PIN), "The pin to wire from"),
            Param::required(
                "direction",
                ParamType::Enum(&["in", "out"]),
                "Which way `from` points",
            ),
            Param::required("key", ParamType::Text, "The catalog key of the new node"),
            Param::optional("pos", POS, "Where on the canvas, as [x, y]"),
            Param::optional("settings", ParamType::Any, "Settings the node starts with"),
        ],
        result: "the new node's id.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.connect",
        title: "Wire two pins",
        summary: "Wires two pins, in either order.",
        details: "The registry checks the types. A value input and an execution output hold \
                  one wire each, so wiring replaces theirs.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("a", ParamType::Object(PIN), "One pin"),
            Param::required("b", ParamType::Object(PIN), "The other"),
        ],
        result: "the wire that was made.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.disconnect",
        title: "Unwire a pin",
        summary: "Removes every wire on a pin.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("pin", ParamType::Object(PIN), "The pin to clear"),
        ],
        result: "the pin that was cleared.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.remove",
        title: "Delete nodes",
        summary: "Removes nodes and comment boxes, and the wires that touched them.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("nodes", IDS, "The ids to remove"),
        ],
        result: "what was removed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.move",
        title: "Move nodes",
        summary: "Moves nodes and comment boxes across the canvas.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("nodes", IDS, "The ids to move"),
            Param::required("delta", POS, "How far, as [x, y]"),
        ],
        result: "what was moved.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_pin_value",
        title: "Set a pin's value",
        summary: "Gives an unconnected input pin a literal value.",
        details: "A number, a string, a boolean, `[x, y, z]` for a vector, or nothing to \
                  clear it and fall back to the pin's default.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("pin", ParamType::Object(PIN), "The pin"),
            Param::optional("value", ParamType::Any, "The value; cleared when left out"),
        ],
        result: "the pin and its value.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_setting",
        title: "Set a node setting",
        summary: "Changes a setting that shapes a node, such as a Sequence's outputs.",
        details: "`graph.catalog` shows the settings a node starts with.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("node", ParamType::COUNT, "The node's id"),
            Param::required("setting", ParamType::Text, "The setting's name"),
            Param::optional("value", ParamType::Any, "The value; cleared when left out"),
        ],
        result: "the node and its settings.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.comment",
        title: "Comment",
        summary: "Notes a node, or boxes a group of them with a title.",
        details: "With `nodes` a comment box is drawn around them; with `node` the note goes \
                  on that one node.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::optional("node", ParamType::COUNT, "A node to note"),
            Param::optional("nodes", IDS, "Nodes to box together"),
            Param::optional(
                "text",
                ParamType::Text,
                "What it says; clears a note when left out",
            ),
        ],
        result: "what was commented.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_variable",
        title: "Add a variable",
        summary: "Adds a variable, which for a component graph is a property.",
        details: "The type is written the way a graph file writes one: `f32`, \
                  `array<string>`, `Stats`, `pickups.Mode`.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The variable's name"),
            Param::required("type", ParamType::Text, "Its type"),
            Param::optional("default", ParamType::Any, "What instances start at"),
        ],
        result: "the variable as the graph now holds it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_variable",
        title: "Change a variable",
        summary: "Changes a variable's type, default, flags or metadata.",
        details: "`flags` are `replicated`, `save_game`, `transient`, `read_only` and \
                  `hidden`. Anything left out is kept.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The variable to change"),
            Param::optional("type", ParamType::Text, "A new type"),
            Param::optional("default", ParamType::Any, "A new default"),
            Param::optional(
                "flags",
                ParamType::Array(&ParamType::Text),
                "The whole flag list, replacing what is there",
            ),
            Param::optional("tooltip", ParamType::Text, "What the inspector shows"),
            Param::optional("category", ParamType::Text, "Where the inspector groups it"),
        ],
        result: "the variable as the graph now holds it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.rename_variable",
        title: "Rename a variable",
        summary: "Renames a variable and every node that reads or writes it.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The variable now"),
            Param::required("to", ParamType::Text, "What to call it"),
        ],
        result: "the variable's new name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.remove_variable",
        title: "Remove a variable",
        summary: "Removes a variable nothing uses.",
        details: "A variable a node still reads or writes is kept, and the count of those \
                  nodes comes back instead.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The variable to remove"),
        ],
        result: "the variable that was removed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_function",
        title: "Add a function",
        summary: "Adds a function with its entry node.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The function's name"),
        ],
        result: "the new function's section name, for the other tools.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_function_signature",
        title: "Change a function's signature",
        summary: "Replaces a function's inputs, outputs and flags; its body stays.",
        details: "`flags` are `pure` and the RPC kinds (`server`, `client`, `multicast`) \
                  with `reliable`.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The function"),
            Param::optional("inputs", PARAMS, "What it takes"),
            Param::optional("outputs", PARAMS, "What it gives back"),
            Param::optional(
                "flags",
                ParamType::Array(&ParamType::Text),
                "The whole flag list, replacing what is there",
            ),
        ],
        result: "the function's signature as it now stands.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_event_graph",
        title: "Add an event graph",
        summary: "Adds another event graph to the asset.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The event graph's name"),
        ],
        result: "the new event graph's section name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.copy",
        title: "Copy nodes",
        summary: "Copies nodes, their wires and their comments as text.",
        details: "The text is the editor's own clipboard format, so `graph.paste` takes it \
                  in any graph.",
        permission: Permission::Read,
        params: &[
            GRAPH,
            SECTION,
            Param::required("nodes", IDS, "The ids to copy"),
        ],
        result: "the clipboard text.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.paste",
        title: "Paste nodes",
        summary: "Pastes clipboard text with fresh ids.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("text", ParamType::Text, "What `graph.copy` returned"),
            Param::optional("pos", POS, "Where the top-left corner goes, as [x, y]"),
        ],
        result: "the ids of the nodes and comments that were pasted.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.collapse_to_function",
        title: "Collapse into a function",
        summary: "Moves nodes into a new function and calls it in their place.",
        details: "Wires crossing the selection become the function's inputs and outputs; a \
                  selection with no execution wires becomes a pure function.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("nodes", IDS, "The ids to move into the function"),
            Param::required("name", ParamType::Text, "The new function's name"),
        ],
        result: "the call node's id and the new function's section name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.collapse_to_macro",
        title: "Collapse into a macro",
        summary: "Moves nodes into a new macro and uses it in their place.",
        details: "As `graph.collapse_to_function`, except that the nodes may wait and the \
                  execution wires become the macro's `exec` and `then` pins.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("nodes", IDS, "The ids to move into the macro"),
            Param::required("name", ParamType::Text, "The new macro's name"),
        ],
        result: "the macro node's id and the new macro's section name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.arrange",
        title: "Arrange nodes",
        summary: "Lays a section out along its wires, or aligns or straightens some nodes.",
        details: "`auto` arranges the whole section in columns (the same graph always lands in \
                  the same place); `left`, `right`, `top`, `bottom`, `centre` and `middle` \
                  line `nodes` up; `straighten` moves each of `nodes` level with the pin \
                  wired into it. One undo step.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required(
                "how",
                ParamType::Text,
                "`auto`, `left`, `right`, `top`, `bottom`, `centre`, `middle` or `straighten`",
            ),
            Param::optional("nodes", IDS, "The nodes to align or straighten"),
        ],
        result: "every node's position afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.find",
        title: "Find in graphs",
        summary: "Searches every graph of the project, open or not.",
        details: "Matches node titles and keys, notes, comment boxes, variables, functions, \
                  macros, event graphs and declared types, ignoring case; whole and leading \
                  matches first.",
        permission: Permission::Read,
        params: &[
            Param::required("query", ParamType::Text, "What to look for"),
            Param::optional("limit", ParamType::COUNT, "At most this many hits (50)"),
        ],
        result: "hits with the graph's path, the section, the node and what matched.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.add_macro",
        title: "Add a macro",
        summary: "Adds a macro that passes execution through, `exec` in and `then` out.",
        details: "Its pins can then be changed with `graph.set_macro_signature`.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The macro's name"),
        ],
        result: "the new macro's section name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_macro_signature",
        title: "Change a macro's pins",
        summary: "Replaces a macro's inputs and outputs; its body stays.",
        details: "A pin's `type` is `exec`, `wildcard` or a value type. Wires inside the macro \
                  to a pin that is gone go too.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The macro"),
            Param::optional("inputs", PARAMS, "Its input pins"),
            Param::optional("outputs", PARAMS, "Its output pins"),
        ],
        result: "the macro's pins as they now stand.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.set_locals",
        title: "Set a function's locals",
        summary: "Replaces a function's local variables.",
        details: "Each local has a `name`, a `type` and an optional `default` written as a \
                  scene property is.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The function"),
            Param::required("locals", LOCALS, "The whole list of locals"),
        ],
        result: "the function's locals as they now stand.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.declare_event",
        title: "Declare an event",
        summary: "Declares an event a component graph raises, or replaces its parameters.",
        details: "An `event.Emit.<name>` node raises it; other graphs bind to it with \
                  `event.Bind.<Type>.<name>`, and C++ and Rust hear it as they hear a module \
                  component's (Phase 37f). A parameter's type is a value type; maps and sets \
                  are refused, since other languages can't take them.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The event's name"),
            Param::optional(
                "params",
                PARAMS,
                "Its parameters, in order (none if left out)",
            ),
        ],
        result: "the graph's events with their parameters.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.rename_event",
        title: "Rename an event",
        summary: "Renames a declared event and the graph's Emit nodes raising it.",
        details: "Graphs that bind to it elsewhere name it too, and say so when compiled.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The event"),
            Param::required("to", ParamType::Text, "Its new name"),
        ],
        result: "the graph's events with their parameters.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.remove_event",
        title: "Remove an event",
        summary: "Removes a declared event that no Emit node raises.",
        details: "",
        permission: Permission::Edit,
        params: &[GRAPH, Param::required("name", ParamType::Text, "The event")],
        result: "the graph's events with their parameters.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.declare_struct",
        title: "Declare a struct",
        summary: "Declares a struct in a `types` graph, or replaces its fields.",
        details: "Fields are laid out in order, as C lays them out; a field's type is a value \
                  type, or another struct or enum (Phase 37g).",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The struct's name"),
            Param::required("fields", PARAMS, "Its fields, in order"),
        ],
        result: "the asset's structs and enums.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.declare_enum",
        title: "Declare an enum",
        summary: "Declares an enum in a `types` graph, or replaces its values.",
        details: "Each value has a `name` and the `number` saves and the network keep; a value \
                  without one takes the number after the value before it.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The enum's name"),
            Param::required("values", ENUM_VALUES, "Its values, in order"),
        ],
        result: "the asset's structs and enums.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.rename_type",
        title: "Rename a struct or enum",
        summary: "Renames a struct or enum of a `types` graph and its fields that use it.",
        details: "Graphs that use it elsewhere name it too, and say so when compiled.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The struct or enum"),
            Param::required("to", ParamType::Text, "Its new name"),
        ],
        result: "the asset's structs and enums.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.remove_type",
        title: "Remove a struct or enum",
        summary: "Removes a struct or enum no field of the asset uses.",
        details: "",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("name", ParamType::Text, "The struct or enum"),
        ],
        result: "the asset's structs and enums.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.split_pin",
        title: "Split or recombine a struct pin",
        summary: "Shows a struct pin as a pin per field (`Pin.field`), or as one pin again.",
        details: "A split output is only drawn so: a wire from `Pin.field` takes the field \
                  either way. A split input takes a wire or a value for each field, and the \
                  struct is made from them (Phase 38c). A pin with a wire of its own can't \
                  split, and one with wires to its fields can't recombine.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("node", ParamType::COUNT, "The node"),
            Param::required("pin", ParamType::Text, "The struct pin"),
            Param::required(
                "direction",
                ParamType::Text,
                "`in` for an input, `out` for an output",
            ),
            Param::optional(
                "split",
                ParamType::Bool,
                "Split (the default), or `false` to recombine",
            ),
        ],
        result: "the node as it now stands.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.compile",
        title: "Compile the graph",
        summary: "Checks the graph and returns its diagnostics.",
        details: "Each diagnostic names the section, the node and the pin it is about, so it \
                  can be fixed without reading the file.",
        permission: Permission::Read,
        params: &[GRAPH],
        result: "whether it compiles, and one entry per diagnostic with its severity, \
                 section, node, pin and message.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "graph.undo",
        title: "Undo",
        summary: "Undoes the last change to the graph.",
        details: "",
        permission: Permission::Edit,
        params: &[GRAPH],
        result: "whether anything was undone.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.redo",
        title: "Redo",
        summary: "Redoes the last undone change to the graph.",
        details: "",
        permission: Permission::Edit,
        params: &[GRAPH],
        result: "whether anything was redone.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "graph.save",
        title: "Save the graph",
        summary: "Writes the graph back to its file, in the editor's canonical layout.",
        details: "A running game reloads a saved graph, as it does a rebuilt module.",
        permission: Permission::Edit,
        params: &[GRAPH],
        result: "the path written.",
        read_only: false,
        long_running: false,
    },
    // ----- Material graphs (Phase 74) ------------------------------------------------------
    ToolDesc {
        name: "material.add_node",
        title: "Add a material node",
        summary: "Places a node in a material graph (`*.matgraph.ron`).",
        details: "The key is a material node's, with or without its `material.` prefix: \
                  `TextureSample`, `Noise`, `Panner`, `Fresnel`, `ScalarParameter`... \
                  `graph.catalog` on a material graph lists them all.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            Param::required("key", ParamType::Text, "The node, such as `Noise`"),
            Param::optional("pos", POS, "Where on the canvas, as [x, y]"),
            Param::optional(
                "settings",
                ParamType::Any,
                "Settings the node starts with, such as a parameter's `name` and `default`",
            ),
        ],
        result: "the new node's id.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "material.connect",
        title: "Wire two material pins",
        summary: "Wires an output of one material node to an input of another, in either order.",
        details: "Any width wires to any: a scalar is widened and a vector keeps its leading \
                  components. An input holds one wire, so wiring replaces its.",
        permission: Permission::Edit,
        params: &[
            GRAPH,
            SECTION,
            Param::required("a", ParamType::Object(PIN), "One pin"),
            Param::required("b", ParamType::Object(PIN), "The other"),
        ],
        result: "the wire that was made.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "material.compile",
        title: "Compile a material graph",
        summary: "Compiles a material graph to WGSL for both tiers, as the cook does.",
        details: "Static switches take their defaults unless `switches` sets them. The answer \
                  says, per tier, whether it compiled (and why not: the Downlevel tier's \
                  texture budget, a node only the Full tier has), its domain, its parameters \
                  and textures, and the naga instruction estimate.",
        permission: Permission::Read,
        params: &[
            GRAPH,
            Param::optional(
                "switches",
                ParamType::Any,
                "Static switches by name, as {\"name\": true}",
            ),
            Param::optional(
                "wgsl",
                ParamType::Bool,
                "Include the generated WGSL (the Full tier's)",
            ),
        ],
        result: "per tier, `ok`, the error or the domain, parameters, textures and instructions.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "material.preview",
        title: "Preview a material graph",
        summary: "Draws the material, or one node's value, on a sphere, cube or plane, and \
                  saves the picture.",
        details: "Drawn by the CPU reference evaluator under a fixed light, as the editor's \
                  preview is: a node's value shows as grey (a scalar) or colour (a vector). \
                  The picture is written to `out` (a PNG under the project) when given.",
        permission: Permission::Read,
        params: &[
            GRAPH,
            Param::optional(
                "mesh",
                ParamType::Enum(&["sphere", "cube", "plane"]),
                "What to draw it on; a sphere when left out",
            ),
            Param::optional("node", ParamType::COUNT, "Show this node's value instead"),
            Param::optional(
                "pin",
                ParamType::Text,
                "Its output; the first when left out",
            ),
            Param::optional("time", ParamType::Number, "The game's time, in seconds"),
            Param::optional(
                "size",
                ParamType::COUNT,
                "The picture's side, in pixels (64)",
            ),
            Param::optional("out", ParamType::Path, "A PNG to write the picture to"),
        ],
        result: "the picture's size, how much of it the mesh covers and the mask cut, its \
                 mean colour, and the file written.",
        read_only: true,
        long_running: false,
    },
];

/// A function's parameter, for a signature.
const PARAM: &[Param] = &[
    Param::required("name", ParamType::Text, "The parameter's name"),
    Param::required(
        "type",
        ParamType::Text,
        "Its type, as a graph file writes one",
    ),
];

const PARAMS: ParamType = ParamType::Array(&ParamType::Object(PARAM));

/// A function's local variable: a parameter with a starting value.
const LOCAL: &[Param] = &[
    Param::required("name", ParamType::Text, "The local's name"),
    Param::required(
        "type",
        ParamType::Text,
        "Its type, as a graph file writes one",
    ),
    Param::optional(
        "default",
        ParamType::Any,
        "Its starting value, written as a scene property is",
    ),
];

const LOCALS: ParamType = ParamType::Array(&ParamType::Object(LOCAL));

/// An enum's value, for a declaration.
const ENUM_VALUE: &[Param] = &[
    Param::required("name", ParamType::Text, "The value's name"),
    Param::optional(
        "number",
        ParamType::INT,
        "What it is saved and sent as (one more than the value before, if left out)",
    ),
];

const ENUM_VALUES: ParamType = ParamType::Array(&ParamType::Object(ENUM_VALUE));

/// The `graph.*` tools. The open documents live here, not in the session: nothing else
/// works on them.
#[derive(Debug)]
pub struct GraphTools {
    session: Shared,
    open: BTreeMap<String, GraphDocument>,
    current: Option<String>,
}

impl GraphTools {
    pub fn new(session: Shared) -> Self {
        Self {
            session,
            open: BTreeMap::new(),
            current: None,
        }
    }

    /// The registry of everything loaded, which every check goes through.
    fn registry(&self) -> NodeRegistry {
        self.session.borrow().editor().graph_registry()
    }

    /// Opens a graph, or returns the one already open.
    fn open_graph(&mut self, relative: &str) -> Result<String, ToolError> {
        let path = self.session.borrow().project_path(relative)?;
        let name = {
            let session = self.session.borrow();
            crate::paths::relative(session.root(), &path)
        };
        if !self.open.contains_key(&name) {
            let document = failed(GraphDocument::open(&path))?;
            self.open.insert(name.clone(), document);
        }
        self.current = Some(name.clone());
        Ok(name)
    }

    /// The document a call works on: the one it names, or the one that is open.
    fn document(&mut self, args: &Args) -> Result<&mut GraphDocument, ToolError> {
        let name = match args.opt_text("graph")? {
            Some(relative) => self.open_graph(relative)?,
            None => self
                .current
                .clone()
                .ok_or_else(|| ToolError::new("no graph is open: call `graph.open` first"))?,
        };
        self.open
            .get_mut(&name)
            .ok_or_else(|| ToolError::new(format!("`{name}` is not open")))
    }
}

/// The section a call names, checked against the graph.
fn section_of(document: &GraphDocument, text: Option<&str>) -> Result<Section, ToolError> {
    let asset = document.asset();
    let Some(text) = text else {
        return asset
            .event_graphs
            .first()
            .map(|graph| Section::EventGraph(graph.name.clone()))
            .ok_or_else(|| ToolError::new("the graph has no event graph; name a section"));
    };
    let (kind, name) = text.split_once(':').ok_or_else(|| {
        ToolError::new(format!(
            "`{text}` is not a section: write `event:<name>`, `function:<name>` or \
             `macro:<name>`"
        ))
    })?;
    let section = match kind {
        "event" => Section::EventGraph(name.to_string()),
        "function" => Section::Function(name.to_string()),
        "macro" => Section::Macro(name.to_string()),
        other => {
            return Err(ToolError::new(format!(
                "`{other}` is not a kind of section; they are event, function and macro"
            )));
        }
    };
    let exists = match &section {
        Section::EventGraph(name) => asset.event_graphs.iter().any(|graph| graph.name == *name),
        Section::Function(name) => asset.function(name).is_some(),
        Section::Macro(name) => asset.macro_def(name).is_some(),
        _ => false,
    };
    if !exists {
        return Err(ToolError::new(format!("the graph has no `{text}`")));
    }
    Ok(section)
}

/// A list, or nothing when it is empty, so a graph reports only what it has.
fn maybe_list(items: Vec<Value>) -> Value {
    if items.is_empty() {
        Value::Null
    } else {
        Value::Array(items)
    }
}

fn section_name(section: &Section) -> String {
    match section {
        Section::EventGraph(name) => format!("event:{name}"),
        Section::Function(name) => format!("function:{name}"),
        Section::Macro(name) => format!("macro:{name}"),
        Section::Variable(name) => format!("variable:{name}"),
        Section::StateMachine(name) => format!("machine:{name}"),
        Section::Asset => "asset".to_string(),
    }
}

/// A pin from `{ node, pin }`.
fn pin_of(value: Option<&serde_json::Map<String, Value>>, what: &str) -> Result<PinRef, ToolError> {
    let object = value.ok_or_else(|| ToolError::new(format!("`{what}` is required")))?;
    let node = object
        .get("node")
        .and_then(Value::as_u64)
        .ok_or_else(|| ToolError::new(format!("`{what}.node` is a node id")))?;
    let pin = object
        .get("pin")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError::new(format!("`{what}.pin` is a pin name")))?;
    Ok(PinRef::new(NodeId(node as u32), pin))
}

fn ids_of(args: &Args, name: &str) -> Result<Vec<NodeId>, ToolError> {
    let ids: Vec<NodeId> = args
        .array(name)?
        .iter()
        .filter_map(Value::as_u64)
        .map(|id| NodeId(id as u32))
        .collect();
    if ids.is_empty() {
        return Err(ToolError::new(format!(
            "`{name}` needs at least one node id"
        )));
    }
    Ok(ids)
}

fn pos_of(args: &Args, name: &str) -> Result<[f32; 2], ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok([0.0, 0.0]);
    };
    if values.len() != 2 {
        return Err(ToolError::new(format!("`{name}` is [x, y], two numbers")));
    }
    let read = |index: usize| {
        values[index]
            .as_f64()
            .map(|value| value as f32)
            .ok_or_else(|| ToolError::new(format!("`{name}[{index}]` is not a number")))
    };
    Ok([read(0)?, read(1)?])
}

fn settings_of(args: &Args) -> Result<BTreeMap<String, PropertyLiteral>, ToolError> {
    let Some(object) = args.value("settings")?.and_then(Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    object
        .iter()
        .map(|(key, value)| Ok((key.clone(), value::literal_from_json(value)?)))
        .collect()
}

impl ToolSet for GraphTools {
    fn area(&self) -> &'static str {
        "graph"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "graph.list" => return self.list(args),
            "graph.open" => {
                let name = self.open_graph(args.text("path")?)?;
                let document = self.open.get(&name).expect("just opened");
                return Ok(ToolOutput::json(describe(&name, document, None)?));
            }
            "graph.create" => return self.create(args),
            "graph.catalog" => return self.catalog(args),
            "graph.coverage" => return coverage(args),
            "graph.search" => return self.search(args),
            "graph.compile" => return self.compile(args),
            "graph.add_connected_node" => return self.add_connected_node(args),
            "graph.connect" => return self.connect(args),
            "graph.collapse_to_function" => return self.collapse(args, false),
            "graph.collapse_to_macro" => return self.collapse(args, true),
            "graph.arrange" => return self.arrange(args),
            "graph.split_pin" => return self.split_pin(args),
            "graph.find" => return self.find(args),
            "material.add_node" => return self.material_add_node(args),
            "material.connect" => {
                self.material_document(args)?;
                return self.connect(args);
            }
            "material.compile" => return self.material_compile(args),
            "material.preview" => return self.material_preview(args),
            _ => {}
        }
        // The rest need only the document.
        let name = match args.opt_text("graph")? {
            Some(relative) => self.open_graph(relative)?,
            None => self
                .current
                .clone()
                .ok_or_else(|| ToolError::new("no graph is open: call `graph.open` first"))?,
        };
        let document = self
            .open
            .get_mut(&name)
            .ok_or_else(|| ToolError::new(format!("`{name}` is not open")))?;
        let section = |args: &Args| section_of(document, args.opt_text("section").ok().flatten());
        match desc.name {
            "graph.describe" => {
                let section = section_of(document, args.opt_text("section")?)?;
                Ok(ToolOutput::json(describe(&name, document, Some(&section))?))
            }
            "graph.add_node" => {
                let section = section(args)?;
                let id = failed(document.add_node(
                    &section,
                    args.text("key")?,
                    pos_of(args, "pos")?,
                    settings_of(args)?,
                ))?;
                document.end_interaction();
                Ok(ToolOutput::json(
                    json!({ "node": id.0, "section": section_name(&section) }),
                ))
            }
            "graph.disconnect" => {
                let section = section(args)?;
                let pin = pin_of(args.object("pin")?, "pin")?;
                failed(document.disconnect(&section, &pin))?;
                document.end_interaction();
                Ok(ToolOutput::json(
                    json!({ "node": pin.node().0, "pin": pin.pin() }),
                ))
            }
            "graph.remove" => {
                let section = section(args)?;
                let ids = ids_of(args, "nodes")?;
                failed(document.remove(&section, &ids))?;
                document.end_interaction();
                Ok(ToolOutput::json(json!({
                    "removed": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                })))
            }
            "graph.move" => {
                let section = section(args)?;
                let ids = ids_of(args, "nodes")?;
                failed(document.move_items(&section, &ids, pos_of(args, "delta")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(json!({
                    "moved": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                })))
            }
            "graph.set_pin_value" => {
                let section = section(args)?;
                let pin = pin_of(args.object("pin")?, "pin")?;
                let literal = args
                    .value("value")?
                    .map(value::literal_from_json)
                    .transpose()?;
                failed(document.set_pin_value(&section, pin.node(), pin.pin(), literal))?;
                document.end_interaction();
                Ok(ToolOutput::json(node_json(document, &section, pin.node())?))
            }
            "graph.set_setting" => {
                let section = section(args)?;
                let node = NodeId(args.int("node")?.max(0) as u32);
                let literal = args
                    .value("value")?
                    .map(value::literal_from_json)
                    .transpose()?;
                failed(document.set_setting(&section, node, args.text("setting")?, literal))?;
                document.end_interaction();
                Ok(ToolOutput::json(node_json(document, &section, node)?))
            }
            "graph.comment" => {
                let section = section(args)?;
                let text = args.opt_text("text")?.map(str::to_string);
                if let Some(ids) = args.opt_array("nodes")?
                    && !ids.is_empty()
                {
                    let ids = ids_of(args, "nodes")?;
                    let id = failed(document.comment_selection(
                        &section,
                        &ids,
                        &text.unwrap_or_else(|| "Comment".into()),
                    ))?;
                    document.end_interaction();
                    return Ok(ToolOutput::json(json!({ "comment": id.0 })));
                }
                let node = NodeId(args.int("node")?.max(0) as u32);
                failed(document.set_node_comment(&section, node, text))?;
                document.end_interaction();
                Ok(ToolOutput::json(node_json(document, &section, node)?))
            }
            "graph.add_variable" => {
                let variable = args.text("name")?.to_string();
                let ty = type_of(args.text("type")?)?;
                failed(document.add_variable(&variable, ty))?;
                if let Some(default) = args.value("default")? {
                    let literal = value::literal_from_json(default)?;
                    failed(document.set_variable(&variable, |v| v.default = Some(literal)))?;
                }
                document.end_interaction();
                Ok(ToolOutput::json(variable_json(document, &variable)?))
            }
            "graph.set_variable" => {
                let variable = args.text("name")?.to_string();
                let ty = args.opt_text("type")?.map(type_of).transpose()?;
                let default = args
                    .value("default")?
                    .map(value::literal_from_json)
                    .transpose()?;
                let flags = args
                    .opt_array("flags")?
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(flag_of)
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?;
                let tooltip = args.opt_text("tooltip")?.map(str::to_string);
                let category = args.opt_text("category")?.map(str::to_string);
                failed(document.set_variable(&variable, |v| {
                    if let Some(ty) = ty {
                        v.ty = ty;
                    }
                    if let Some(default) = default {
                        v.default = Some(default);
                    }
                    if let Some(flags) = flags {
                        v.flags = flags;
                    }
                    if let Some(tooltip) = tooltip {
                        v.tooltip = Some(tooltip);
                    }
                    if let Some(category) = category {
                        v.category = Some(category);
                    }
                }))?;
                document.end_interaction();
                Ok(ToolOutput::json(variable_json(document, &variable)?))
            }
            "graph.rename_variable" => {
                let to = args.text("to")?.to_string();
                failed(document.rename_variable(args.text("name")?, &to))?;
                document.end_interaction();
                Ok(ToolOutput::json(variable_json(document, &to)?))
            }
            "graph.remove_variable" => {
                let variable = args.text("name")?.to_string();
                failed(document.remove_variable(&variable))?;
                document.end_interaction();
                Ok(ToolOutput::json(json!({ "removed": variable })))
            }
            "graph.add_function" => {
                let section = failed(document.add_function(args.text("name")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(
                    json!({ "section": section_name(&section) }),
                ))
            }
            "graph.set_function_signature" => {
                let function = args.text("name")?.to_string();
                let inputs = params_of(args, "inputs")?;
                let outputs = params_of(args, "outputs")?;
                let flags = args
                    .opt_array("flags")?
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(function_flag_of)
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?;
                failed(document.set_function_signature(&function, |f| {
                    if let Some(inputs) = inputs {
                        f.inputs = inputs;
                    }
                    if let Some(outputs) = outputs {
                        f.outputs = outputs;
                    }
                    if let Some(flags) = flags {
                        f.flags = flags;
                    }
                }))?;
                document.end_interaction();
                Ok(ToolOutput::json(function_json(document, &function)?))
            }
            "graph.add_macro" => {
                let section = failed(document.add_macro(args.text("name")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(
                    json!({ "section": section_name(&section) }),
                ))
            }
            "graph.set_macro_signature" => {
                let name = args.text("name")?.to_string();
                let inputs = pin_params_of(args, "inputs")?;
                let outputs = pin_params_of(args, "outputs")?;
                failed(document.set_macro_signature(&name, |m| {
                    if let Some(inputs) = inputs {
                        m.inputs = inputs;
                    }
                    if let Some(outputs) = outputs {
                        m.outputs = outputs;
                    }
                }))?;
                document.end_interaction();
                let def = document
                    .asset()
                    .macro_def(&name)
                    .ok_or_else(|| ToolError::new(format!("no macro `{name}`")))?;
                let pins = |list: &[ackee_engine::graph::asset::Param]| {
                    list.iter()
                        .map(|p| json!({ "name": p.name, "type": p.ty.to_string() }))
                        .collect::<Vec<_>>()
                };
                Ok(ToolOutput::json(json!({
                    "name": name,
                    "inputs": pins(&def.inputs),
                    "outputs": pins(&def.outputs),
                })))
            }
            "graph.set_locals" => {
                let function = args.text("name")?.to_string();
                let locals = locals_of(args)?;
                failed(document.set_locals(&function, locals))?;
                document.end_interaction();
                let def = document
                    .asset()
                    .function(&function)
                    .ok_or_else(|| ToolError::new(format!("no function `{function}`")))?;
                Ok(ToolOutput::json(json!({
                    "name": function,
                    "locals": def
                        .locals
                        .iter()
                        .map(|l| json!({ "name": l.name, "type": l.ty.to_string() }))
                        .collect::<Vec<_>>(),
                })))
            }
            "graph.declare_event" => {
                let event = args.text("name")?.to_string();
                let params = fields_of(args, "params")?.unwrap_or_default();
                // A new event whose parameters are refused is not left declared without them.
                let added = !document.asset().events.iter().any(|e| e.name == event);
                if added {
                    failed(document.add_event(&event))?;
                }
                if let Err(error) = document.set_event_params(&event, params) {
                    if added {
                        document.undo();
                    }
                    return failed(Err(error));
                }
                document.end_interaction();
                Ok(ToolOutput::json(events_json(document)))
            }
            "graph.rename_event" => {
                failed(document.rename_event(args.text("name")?, args.text("to")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(events_json(document)))
            }
            "graph.remove_event" => {
                failed(document.remove_event(args.text("name")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(events_json(document)))
            }
            "graph.declare_struct" => {
                let name = args.text("name")?.to_string();
                let fields = fields_of(args, "fields")?.unwrap_or_default();
                let added = !document.asset().structs.iter().any(|s| s.name == name);
                if added {
                    failed(document.add_struct(&name))?;
                }
                if let Err(error) = document.set_struct_fields(&name, fields) {
                    if added {
                        document.undo();
                    }
                    return failed(Err(error));
                }
                document.end_interaction();
                Ok(ToolOutput::json(types_json(document)))
            }
            "graph.declare_enum" => {
                let name = args.text("name")?.to_string();
                let values = enum_values_of(args)?;
                let added = !document.asset().enums.iter().any(|e| e.name == name);
                if added {
                    failed(document.add_enum(&name))?;
                }
                if let Err(error) = document.set_enum_values(&name, values) {
                    if added {
                        document.undo();
                    }
                    return failed(Err(error));
                }
                document.end_interaction();
                Ok(ToolOutput::json(types_json(document)))
            }
            "graph.rename_type" => {
                failed(document.rename_type(args.text("name")?, args.text("to")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(types_json(document)))
            }
            "graph.remove_type" => {
                failed(document.remove_type(args.text("name")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(types_json(document)))
            }
            "graph.add_event_graph" => {
                let section = failed(document.add_event_graph(args.text("name")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(
                    json!({ "section": section_name(&section) }),
                ))
            }
            "graph.copy" => {
                let section = section(args)?;
                let text = failed(document.copy(&section, &ids_of(args, "nodes")?))?;
                Ok(ToolOutput::json(json!({ "text": text })))
            }
            "graph.paste" => {
                let section = section(args)?;
                let ids =
                    failed(document.paste(&section, args.text("text")?, pos_of(args, "pos")?))?;
                document.end_interaction();
                Ok(ToolOutput::json(json!({
                    "pasted": ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                })))
            }
            "graph.undo" | "graph.redo" => {
                let undo = desc.name == "graph.undo";
                let moved = if undo {
                    document.undo()
                } else {
                    document.redo()
                };
                if !moved {
                    return Err(ToolError::new(if undo {
                        "there is nothing to undo"
                    } else {
                        "there is nothing to redo"
                    }));
                }
                Ok(ToolOutput::json(json!({
                    "applied": moved,
                    "dirty": document.is_dirty(),
                })))
            }
            "graph.save" => {
                failed(document.save())?;
                Ok(ToolOutput::json(json!({ "path": name })))
            }
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

impl GraphTools {
    fn list(&self, args: &Args) -> Result<ToolOutput, ToolError> {
        let kind = args.opt_text("kind")?;
        let session = self.session.borrow();
        let root = session.root().to_path_buf();
        let entry = |kind: &'static str, module: Option<&String>, path: &std::path::Path| {
            let name = crate::paths::relative(&root, path);
            compact([
                ("path", json!(name)),
                ("kind", json!(kind)),
                ("module", maybe(module.cloned())),
                ("open", json!(self.open.contains_key(&name))),
                (
                    "dirty",
                    json!(self.open.get(&name).is_some_and(GraphDocument::is_dirty)),
                ),
            ])
        };
        let mut graphs: Vec<Value> = Vec::new();
        if kind.is_none() || kind == Some("component") {
            graphs.extend(
                session
                    .editor()
                    .graph_files()
                    .iter()
                    .map(|(module, path)| entry("component", Some(module), path)),
            );
        }
        if kind.is_none() || kind == Some("animation") {
            graphs.extend(
                session
                    .editor()
                    .animation_graph_files()
                    .iter()
                    .map(|path| entry("animation", None, path)),
            );
        }
        if kind.is_none() || kind == Some("behaviour") {
            graphs.extend(
                session
                    .editor()
                    .behaviour_graph_files()
                    .iter()
                    .map(|path| entry("behaviour", None, path)),
            );
        }
        Ok(ToolOutput::json(compact([
            ("graphs", json!(graphs)),
            ("current", maybe(self.current.clone())),
        ])))
    }

    fn create(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let relative = args.text("path")?.to_string();
        let kind = match args.opt_text("kind")? {
            None | Some("component") => GraphKind::Component,
            Some("function_library") => GraphKind::FunctionLibrary,
            Some("macro_library") => GraphKind::MacroLibrary,
            Some("animation") => GraphKind::Animation,
            Some("behaviour") => GraphKind::Behaviour,
            Some("state_machine") => GraphKind::StateMachine,
            Some("types") => GraphKind::Types,
            Some("material") => GraphKind::Material,
            Some(other) => return Err(ToolError::new(format!("`{other}` is not a kind"))),
        };
        let path = self.session.borrow().project_path(&relative)?;
        // The suffix says what the file holds, so an animation graph can't be written as
        // a module component or the other way round.
        if !relative.ends_with(kind.extension()) {
            return Err(ToolError::new(format!(
                "a {} file's name ends with `{}`",
                match kind {
                    GraphKind::Animation => "animation graph",
                    GraphKind::Behaviour => "behaviour graph",
                    GraphKind::StateMachine => "state graph",
                    GraphKind::Material => "material graph",
                    _ => "graph",
                },
                kind.extension()
            )));
        }
        if path.exists() {
            return Err(ToolError::new(format!("`{relative}` already exists")));
        }
        // What the editor's New Graph menu starts from too.
        let asset = ackee_editor_core::graph_editor::starting_asset(kind);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
        }
        let mut document = GraphDocument::with_asset(&path, asset);
        failed(document.save())?;
        let name = {
            let session = self.session.borrow();
            crate::paths::relative(session.root(), &path)
        };
        self.open.insert(name.clone(), document);
        self.current = Some(name.clone());
        let document = self.open.get(&name).expect("just inserted");
        Ok(ToolOutput::json(describe(&name, document, None)?))
    }

    fn catalog(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let wanted = args.opt_text("category")?.map(str::to_ascii_lowercase);
        let offset = args.opt_int("offset")?.unwrap_or(0);
        let limit = args.opt_int("limit")?;
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        let ctx = ackee_engine::graph::GraphContext::new(document.asset(), &section);
        let mut entries: Vec<Value> = registry
            .catalog(&ctx)
            .iter()
            .filter(|entry| {
                wanted
                    .as_ref()
                    .is_none_or(|wanted| entry.category.to_ascii_lowercase().contains(wanted))
            })
            .map(|entry| {
                json!({
                    "key": entry.key,
                    "title": entry.title,
                    "category": entry.category,
                })
            })
            .collect();
        entries.sort_by(|a, b| a["key"].as_str().cmp(&b["key"].as_str()));
        let total = entries.len();
        let (shown, next) = page(&entries, offset, limit);
        Ok(ToolOutput::json(compact([
            ("section", json!(section_name(&section))),
            ("nodes", json!(shown)),
            ("total", json!(total)),
            ("nextOffset", next),
        ])))
    }

    fn search(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let query = args.text("query")?.to_string();
        let limit = args.opt_int("limit")?.unwrap_or(25).clamp(1, 200) as usize;
        let connect_to = args.object("connect_to")?.cloned();
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;

        // A pin to connect to has to be resolved before the search, so the registry can say
        // which nodes would wire to it.
        let wire = match &connect_to {
            None => None,
            Some(object) => {
                let pin = pin_of(Some(object), "connect_to")?;
                let def = document
                    .resolve(&registry, &section, pin.node())
                    .ok_or_else(|| ToolError::new("the pin's node is unknown"))?;
                let found = def
                    .pins
                    .iter()
                    .find(|candidate| candidate.name == pin.pin())
                    .ok_or_else(|| {
                        ToolError::new(format!("the node has no pin `{}`", pin.pin()))
                    })?;
                Some((found.dir, found.kind.clone()))
            }
        };
        let hits = document.search(
            &registry,
            &section,
            &query,
            wire.as_ref().map(|(dir, kind)| (*dir, kind)),
        );
        let nodes: Vec<Value> = hits
            .iter()
            .take(limit)
            .map(|hit| {
                json!({
                    "key": hit.entry.key,
                    "title": hit.entry.title,
                    "category": hit.entry.category,
                    "score": hit.score,
                })
            })
            .collect();
        Ok(ToolOutput::json(json!({
            "section": section_name(&section),
            "nodes": nodes,
            "total": hits.len(),
        })))
    }

    fn add_connected_node(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let from = pin_of(args.object("from")?, "from")?;
        let dir = match args.text("direction")? {
            "out" => PinDir::Out,
            _ => PinDir::In,
        };
        let key = args.text("key")?.to_string();
        let pos = pos_of(args, "pos")?;
        let settings = settings_of(args)?;
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        let id = failed(
            document.add_connected_node(&registry, &section, &from, dir, &key, settings, pos),
        )?;
        document.end_interaction();
        Ok(ToolOutput::json(json!({
            "node": id.0,
            "section": section_name(&section),
        })))
    }

    fn connect(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let a = pin_of(args.object("a")?, "a")?;
        let b = pin_of(args.object("b")?, "b")?;
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        failed(document.connect(&registry, &section, a.clone(), b.clone()))?;
        document.end_interaction();
        Ok(ToolOutput::json(json!({
            "a": { "node": a.node().0, "pin": a.pin() },
            "b": { "node": b.node().0, "pin": b.pin() },
        })))
    }

    fn collapse(&mut self, args: &Args, into_macro: bool) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let ids = ids_of(args, "nodes")?;
        let name = args.text("name")?.to_string();
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        let call = failed(if into_macro {
            document.collapse_to_macro(&registry, &section, &ids, &name)
        } else {
            document.collapse_to_function(&registry, &section, &ids, &name)
        })?;
        document.end_interaction();
        let kind = if into_macro { "macro" } else { "function" };
        Ok(ToolOutput::json(json!({
            "call": call.0,
            "section": format!("{kind}:{name}"),
        })))
    }

    fn arrange(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        use ackee_editor_core::graph_arrange::Alignment;
        let registry = self.registry();
        let how = args.text("how")?.to_string();
        let ids = match args.opt_array("nodes")? {
            Some(_) => ids_of(args, "nodes")?,
            None => Vec::new(),
        };
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        let alignment = match how.as_str() {
            "auto" | "straighten" => None,
            "left" => Some(Alignment::Left),
            "right" => Some(Alignment::Right),
            "top" => Some(Alignment::Top),
            "bottom" => Some(Alignment::Bottom),
            "centre" | "center" => Some(Alignment::Centre),
            "middle" => Some(Alignment::Middle),
            other => return Err(ToolError::new(format!("`{other}` is not a way to arrange"))),
        };
        failed(match alignment {
            Some(alignment) => document.align(&registry, &section, &ids, alignment),
            None if how == "auto" => document.auto_arrange(&registry, &section),
            None => document.straighten(&registry, &section, &ids),
        })?;
        document.end_interaction();
        let positions: Vec<Value> = document
            .asset()
            .bodies()
            .into_iter()
            .find(|(s, _)| *s == section)
            .map(|(_, body)| {
                body.nodes()
                    .iter()
                    .map(|n| json!({ "node": n.id.0, "pos": n.pos }))
                    .collect()
            })
            .unwrap_or_default();
        Ok(ToolOutput::json(json!({ "positions": positions })))
    }

    fn split_pin(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let node = NodeId(args.int("node")?.max(0) as u32);
        let pin = args.text("pin")?.to_string();
        let input = match args.text("direction")? {
            "in" => true,
            "out" => false,
            other => {
                return Err(ToolError::new(format!(
                    "`{other}` is not a direction: write `in` or `out`"
                )));
            }
        };
        let split = args.bool("split", true)?;
        let document = self.document(args)?;
        let section = section_of(document, args.opt_text("section")?)?;
        failed(match (input, split) {
            (true, true) => document.split_input(&registry, &section, node, &pin),
            (true, false) => document.recombine_input(&section, node, &pin),
            (false, true) => document.split_pin(&registry, &section, node, &pin),
            (false, false) => document.recombine_pin(&section, node, &pin),
        })?;
        document.end_interaction();
        Ok(ToolOutput::json(node_json(document, &section, node)?))
    }

    fn find(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let query = args.text("query")?.to_string();
        let limit = args.opt_int("limit")?.unwrap_or(50).clamp(1, 500) as usize;
        let root = self.session.borrow().root().to_path_buf();
        let hits = ackee_editor_core::graph_search::search_project(&root, Some(&registry), &query);
        let total = hits.len();
        let hits: Vec<Value> = hits
            .into_iter()
            .take(limit)
            .map(|hit| {
                compact([
                    ("graph", json!(crate::paths::relative(&root, &hit.path))),
                    ("section", json!(section_name(&hit.section))),
                    ("node", maybe(hit.node.map(|n| n.0))),
                    ("kind", json!(format!("{:?}", hit.kind).to_lowercase())),
                    ("text", json!(hit.text)),
                ])
            })
            .collect();
        Ok(ToolOutput::json(json!({ "total": total, "hits": hits })))
    }

    fn compile(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let registry = self.registry();
        let document = self.document(args)?;
        let found = document.compile(&registry);
        let errors = found
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity == ackee_engine::graph::diagnostic::Severity::Error
            })
            .count();
        let diagnostics: Vec<Value> = found
            .iter()
            .map(|diagnostic| {
                compact([
                    (
                        "severity",
                        json!(match diagnostic.severity {
                            ackee_engine::graph::diagnostic::Severity::Error => "error",
                            _ => "warning",
                        }),
                    ),
                    ("section", json!(section_name(&diagnostic.location.section))),
                    ("node", maybe(diagnostic.location.node.map(|node| node.0))),
                    ("pin", maybe(diagnostic.location.pin.clone())),
                    ("message", json!(diagnostic.message)),
                ])
            })
            .collect();
        Ok(ToolOutput::json(json!({
            "ok": errors == 0,
            "errors": errors,
            "warnings": found.len() - errors,
            "diagnostics": diagnostics,
        })))
    }
}

// ----- Material graphs (Phase 74) -----------------------------------------------------------

impl GraphTools {
    /// The material graph a `material.*` call works on, refusing any other kind of graph.
    fn material_document(&mut self, args: &Args) -> Result<&mut GraphDocument, ToolError> {
        let document = self.document(args)?;
        if !document.asset().is_material() {
            return Err(ToolError::new(
                "not a material graph: `material.*` works on `*.matgraph.ron` files",
            ));
        }
        Ok(document)
    }

    fn material_add_node(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let key = args.text("key")?;
        let key = match key.strip_prefix("material.") {
            Some(_) => key.to_owned(),
            None => format!("material.{key}"),
        };
        if ackee_engine::graph::material_node(&key).is_none() {
            return Err(ToolError::new(format!("no material node `{key}`")));
        }
        let pos = pos_of(args, "pos")?;
        let settings = settings_of(args)?;
        let document = self.material_document(args)?;
        let section = section_of(document, None)?;
        let id = failed(document.add_node(&section, &key, pos, settings))?;
        document.end_interaction();
        Ok(ToolOutput::json(json!({ "node": id.0, "key": key })))
    }

    /// Compiles the open material graph's current state for both tiers.
    fn material_compile(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        let asset_root = self.session.borrow().asset_root().to_owned();
        let mut switches = BTreeMap::new();
        if let Some(Value::Object(set)) = args.value("switches")? {
            for (name, on) in set {
                switches.insert(name.clone(), on.as_bool().unwrap_or(false));
            }
        }
        let want_wgsl = args.bool("wgsl", false)?;
        let asset = self.material_document(args)?.asset().clone();
        let loader = |path: &str| {
            ackee_engine::graph::GraphAsset::load(&asset_root.join(path)).map_err(|e| e.to_string())
        };
        let mut tiers = serde_json::Map::new();
        for (name, tier) in [
            ("full", ackee_engine::materials::Tier::Full),
            ("downlevel", ackee_engine::materials::Tier::Downlevel),
        ] {
            let compiled = ackee_engine::materials::compile_material(
                &asset,
                ackee_engine::materials::CompileOptions {
                    tier,
                    switches: &switches,
                    loader: &loader,
                },
            );
            let entry = match compiled {
                Ok(compiled) => {
                    let program = &compiled.program;
                    let mut entry = json!({
                        "ok": true,
                        "domain": program.domain.label(),
                        "instructions": compiled.instructions,
                        "values": program.instructions.len(),
                        "parameters": program.parameters.iter().map(|p| json!({
                            "name": p.name,
                            "vector": p.vector,
                            "default": p.default,
                        })).collect::<Vec<_>>(),
                        "textures": program.textures.iter().map(|t| json!({
                            "name": t.name,
                            "slot": ackee_engine::materials::TEXTURE_SLOTS[usize::from(t.slot)],
                            "srgb": t.srgb,
                            "sampled": t.sampled,
                        })).collect::<Vec<_>>(),
                        "globals": program.globals,
                    });
                    if want_wgsl && tier == ackee_engine::materials::Tier::Full {
                        entry["wgsl"] = json!(ackee_engine::materials::wgsl::generate(program));
                    }
                    entry
                }
                Err(error) => json!({
                    "ok": false,
                    "error": error.message,
                    "node": error.at.as_ref().map(|(_, node)| node.0),
                }),
            };
            tiers.insert(name.to_owned(), entry);
        }
        Ok(ToolOutput::json(Value::Object(tiers)))
    }

    /// Draws the open material graph, or one node's value, on the CPU.
    fn material_preview(&mut self, args: &Args) -> Result<ToolOutput, ToolError> {
        use ackee_engine::materials::preview::{
            PreviewMesh, preview_surface, preview_value, program_for_node,
        };
        let (asset_root, out) = {
            let session = self.session.borrow();
            let out = match args.opt_text("out")? {
                Some(relative) => Some(session.project_path(relative)?),
                None => None,
            };
            (session.asset_root().to_owned(), out)
        };
        let mesh = match args.opt_text("mesh")? {
            Some(name) => PreviewMesh::parse(name)
                .ok_or_else(|| ToolError::new(format!("no preview mesh `{name}`")))?,
            None => PreviewMesh::Sphere,
        };
        let size = args.opt_int("size")?.unwrap_or(64).clamp(8, 512) as u32;
        let time = args.opt_number("time")?.unwrap_or(0.0) as f32;
        let node = args.opt_int("node")?.map(|n| NodeId(n.max(0) as u32));
        let pin = args.opt_text("pin")?.map(str::to_owned);
        let asset = self.material_document(args)?.asset().clone();
        let switches = BTreeMap::new();
        let loader = |path: &str| {
            ackee_engine::graph::GraphAsset::load(&asset_root.join(path)).map_err(|e| e.to_string())
        };
        let options = ackee_engine::materials::CompileOptions {
            tier: ackee_engine::materials::Tier::Full,
            switches: &switches,
            loader: &loader,
        };
        let textures = |program: &ackee_engine::materials::Program| {
            let mut bindings = ackee_engine::materials::Bindings::default();
            for texture in &program.textures {
                let Some(file) = &texture.default else {
                    continue;
                };
                if let Ok(image) = ackee_engine::asset::load_image(asset_root.join(file)) {
                    bindings.textures[usize::from(texture.slot)] =
                        Some(ackee_engine::materials::CpuTexture::from_rgba8(
                            image.width,
                            image.height,
                            &image.rgba8,
                            texture.srgb,
                        ));
                }
            }
            bindings
        };
        let image = match node {
            Some(node) => {
                let pin = match pin {
                    Some(pin) => pin,
                    None => {
                        let found = asset.event_graphs[0]
                            .nodes
                            .iter()
                            .find(|n| n.id == node)
                            .ok_or_else(|| ToolError::new(format!("no node {}", node.0)))?;
                        let entry = ackee_engine::graph::material_node(&found.key)
                            .ok_or_else(|| ToolError::new("not a material node"))?;
                        let (_, outputs) =
                            ackee_engine::graph::material_pins(entry, &found.settings);
                        outputs
                            .first()
                            .map(|(name, _)| name.clone())
                            .ok_or_else(|| ToolError::new("the node has no output"))?
                    }
                };
                let (program, value) = program_for_node(&asset, node, &pin, options)
                    .map_err(|e| ToolError::new(e.to_string()))?;
                preview_value(&program, value, &textures(&program), mesh, size, time)
            }
            None => {
                let program = ackee_engine::materials::compile(&asset, options)
                    .map_err(|e| ToolError::new(e.to_string()))?;
                if program.domain != ackee_engine::graph::MaterialDomain::Surface {
                    return Err(ToolError::new(
                        "only a surface graph previews as a whole: name a `node` to see a \
                         value",
                    ));
                }
                preview_surface(&program, &textures(&program), mesh, size, time)
            }
        };
        let pixels = (image.width * image.height) as f64;
        let mean: Vec<f64> = (0..3)
            .map(|c| image.rgba8.chunks(4).map(|p| f64::from(p[c])).sum::<f64>() / pixels / 255.0)
            .collect();
        if let Some(path) = &out {
            let picture = ackee_engine::asset::ImageData {
                width: image.width,
                height: image.height,
                rgba8: image.rgba8.clone(),
            };
            picture
                .save_png(path)
                .map_err(|e| ToolError::new(format!("cannot write `{}`: {e}", path.display())))?;
        }
        Ok(ToolOutput::json(compact([
            ("size", json!(image.width)),
            ("covered", json!(image.covered)),
            ("cut", json!(image.cut)),
            ("mean", json!(mean)),
            (
                "file",
                maybe(out.map(|p| p.to_string_lossy().replace('\\', "/"))),
            ),
        ])))
    }
}

// ----- Describing ---------------------------------------------------------------------------

fn describe(
    name: &str,
    document: &GraphDocument,
    section: Option<&Section>,
) -> Result<Value, ToolError> {
    let asset = document.asset();
    let variables: Vec<Value> = asset.variables.iter().map(variable_value).collect();
    let body = match section {
        None => Value::Null,
        Some(section) => body_json(document, section)?,
    };
    Ok(compact([
        ("path", json!(name)),
        (
            "kind",
            json!(match asset.kind {
                GraphKind::Component => "component",
                GraphKind::FunctionLibrary => "function_library",
                GraphKind::MacroLibrary => "macro_library",
                GraphKind::Animation => "animation",
                GraphKind::Behaviour => "behaviour",
                GraphKind::Synth => "synth",
                GraphKind::Material => "material",
                GraphKind::StateMachine => "state_machine",
                GraphKind::Types => "types",
            }),
        ),
        ("dirty", json!(document.is_dirty())),
        ("variables", json!(variables)),
        // Only a component that declares events, and only a types asset, say anything.
        ("events", {
            let events = events_json(document)["events"].clone();
            if events.as_array().is_some_and(Vec::is_empty) {
                Value::Null
            } else {
                events
            }
        }),
        ("structs", {
            let types = types_json(document);
            if asset.structs.is_empty() {
                Value::Null
            } else {
                types["structs"].clone()
            }
        }),
        ("enums", {
            let types = types_json(document);
            if asset.enums.is_empty() {
                Value::Null
            } else {
                types["enums"].clone()
            }
        }),
        (
            "eventGraphs",
            json!(
                asset
                    .event_graphs
                    .iter()
                    .map(|graph| graph.name.clone())
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "functions",
            json!(
                asset
                    .functions
                    .iter()
                    .map(|function| function.name.clone())
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "macros",
            json!(
                asset
                    .macros
                    .iter()
                    .map(|macro_def| macro_def.name.clone())
                    .collect::<Vec<_>>()
            ),
        ),
        (
            // Only animation graphs have any, and a graph without them says nothing.
            "stateMachines",
            maybe_list(
                asset
                    .state_machines
                    .iter()
                    .map(|machine| {
                        json!({
                            "name": machine.name,
                            "entry": machine.entry,
                            "states": machine
                                .states
                                .iter()
                                .map(|state| json!({ "name": state.name, "pose": state.pose }))
                                .collect::<Vec<_>>(),
                            "transitions": machine
                                .transitions
                                .iter()
                                .map(|transition| json!({
                                    "from": transition.from,
                                    "to": transition.to,
                                    "condition": transition.condition,
                                    "duration": transition.duration,
                                    "priority": transition.priority,
                                    "automatic": transition.automatic,
                                }))
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
        ),
        ("section", maybe(section.map(section_name))),
        ("body", body),
    ]))
}

/// One section's nodes, wires and comments.
fn body_json(document: &GraphDocument, section: &Section) -> Result<Value, ToolError> {
    let asset = document.asset();
    let body = match section {
        Section::EventGraph(name) => asset
            .event_graphs
            .iter()
            .find(|graph| graph.name == *name)
            .map(|graph| (&graph.nodes, &graph.links, &graph.comments)),
        Section::Function(name) => asset
            .function(name)
            .map(|function| (&function.nodes, &function.links, &function.comments)),
        Section::Macro(name) => asset
            .macro_def(name)
            .map(|macro_def| (&macro_def.nodes, &macro_def.links, &macro_def.comments)),
        _ => None,
    };
    let (nodes, links, comments) = body
        .ok_or_else(|| ToolError::new(format!("the graph has no `{}`", section_name(section))))?;
    Ok(json!({
        "nodes": nodes.iter().map(node_value).collect::<Vec<_>>(),
        "links": links
            .iter()
            .map(|link| json!({
                "from": { "node": link.from.node().0, "pin": link.from.pin() },
                "to": { "node": link.to.node().0, "pin": link.to.pin() },
            }))
            .collect::<Vec<_>>(),
        "comments": comments
            .iter()
            .map(|comment| json!({
                "id": comment.id.0,
                "text": comment.text,
                "pos": comment.pos,
                "size": comment.size,
            }))
            .collect::<Vec<_>>(),
    }))
}

fn node_value(node: &ackee_engine::graph::asset::Node) -> Value {
    let pins: serde_json::Map<String, Value> = node
        .pins
        .iter()
        .map(|(name, literal)| (name.clone(), value::literal_json(literal)))
        .collect();
    let settings: serde_json::Map<String, Value> = node
        .settings
        .iter()
        .map(|(name, literal)| (name.clone(), value::literal_json(literal)))
        .collect();
    compact([
        ("id", json!(node.id.0)),
        ("key", json!(node.key)),
        ("pos", json!(node.pos)),
        ("pins", Value::Object(pins)),
        ("settings", Value::Object(settings)),
        ("comment", maybe(node.comment.clone())),
    ])
}

fn node_json(
    document: &GraphDocument,
    section: &Section,
    node: NodeId,
) -> Result<Value, ToolError> {
    let body = body_json(document, section)?;
    body["nodes"]
        .as_array()
        .and_then(|nodes| {
            nodes
                .iter()
                .find(|value| value["id"] == json!(node.0))
                .cloned()
        })
        .ok_or_else(|| ToolError::new(format!("the section has no node {}", node.0)))
}

fn variable_value(variable: &ackee_engine::graph::asset::Variable) -> Value {
    compact([
        ("name", json!(variable.name)),
        ("type", json!(variable.ty.to_string())),
        (
            "default",
            variable
                .default
                .as_ref()
                .map_or(Value::Null, value::literal_json),
        ),
        (
            "flags",
            json!(
                variable
                    .flags
                    .iter()
                    .map(|flag| format!("{flag:?}").to_lowercase())
                    .collect::<Vec<_>>()
            ),
        ),
        ("tooltip", maybe(variable.tooltip.clone())),
        ("category", maybe(variable.category.clone())),
    ])
}

fn variable_json(document: &GraphDocument, name: &str) -> Result<Value, ToolError> {
    document
        .asset()
        .variables
        .iter()
        .find(|variable| variable.name == name)
        .map(variable_value)
        .ok_or_else(|| ToolError::new(format!("no variable `{name}`")))
}

fn function_json(document: &GraphDocument, name: &str) -> Result<Value, ToolError> {
    let function = document
        .asset()
        .function(name)
        .ok_or_else(|| ToolError::new(format!("no function `{name}`")))?;
    let params = |list: &[ackee_engine::graph::asset::Param]| {
        list.iter()
            .map(|param| json!({ "name": param.name, "type": param.ty.to_string() }))
            .collect::<Vec<_>>()
    };
    Ok(json!({
        "name": function.name,
        "inputs": params(&function.inputs),
        "outputs": params(&function.outputs),
        "flags": function
            .flags
            .iter()
            .map(|flag| format!("{flag:?}").to_lowercase())
            .collect::<Vec<_>>(),
    }))
}

// ----- Reading arguments ---------------------------------------------------------------------

fn type_of(text: &str) -> Result<TypeExpr, ToolError> {
    TypeExpr::parse(text).map_err(|error| ToolError::new(format!("`{text}`: {error}")))
}

fn flag_of(name: &str) -> Result<ackee_engine::graph::asset::VariableFlag, ToolError> {
    use ackee_engine::graph::asset::VariableFlag;
    Ok(match name {
        "replicated" => VariableFlag::Replicated,
        "save_game" => VariableFlag::SaveGame,
        "transient" => VariableFlag::Transient,
        "read_only" => VariableFlag::ReadOnly,
        "hidden" => VariableFlag::Hidden,
        other => {
            return Err(ToolError::new(format!(
                "`{other}` is not a variable flag; they are replicated, save_game, \
                 transient, read_only and hidden"
            )));
        }
    })
}

fn function_flag_of(name: &str) -> Result<ackee_engine::graph::asset::FunctionFlag, ToolError> {
    use ackee_engine::graph::asset::FunctionFlag;
    Ok(match name {
        "pure" => FunctionFlag::Pure,
        "server" => FunctionFlag::RpcServer,
        "client" => FunctionFlag::RpcClient,
        "multicast" => FunctionFlag::RpcMulticast,
        "reliable" => FunctionFlag::Reliable,
        other => {
            return Err(ToolError::new(format!(
                "`{other}` is not a function flag; they are pure, server, client, \
                 multicast and reliable"
            )));
        }
    })
}

/// Macro pins: like [`params_of`], with `exec` and `wildcard` too.
fn pin_params_of(
    args: &Args,
    name: &str,
) -> Result<Option<Vec<ackee_engine::graph::asset::Param>>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    values
        .iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| ToolError::new(format!("`{name}` holds objects")))?;
            let pin = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new(format!("a `{name}` entry needs a `name`")))?;
            let text = object
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new(format!("`{pin}` needs a `type`")))?;
            let ty = ackee_engine::graph::PinType::parse(text)
                .map_err(|error| ToolError::new(format!("`{text}`: {error}")))?;
            Ok(ackee_engine::graph::asset::Param::new(pin, ty))
        })
        .collect::<Result<Vec<_>, ToolError>>()
        .map(Some)
}

/// Declared fields or event parameters: `name` and `type` each.
fn fields_of(
    args: &Args,
    name: &str,
) -> Result<Option<Vec<ackee_engine::graph::FieldDecl>>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    values
        .iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| ToolError::new(format!("`{name}` holds objects")))?;
            let field = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new(format!("a `{name}` entry needs a `name`")))?;
            let ty = type_of(
                object
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new(format!("`{field}` needs a `type`")))?,
            )?;
            Ok(ackee_engine::graph::FieldDecl::new(field, ty))
        })
        .collect::<Result<Vec<_>, ToolError>>()
        .map(Some)
}

/// An enum's values: a `name` each and an optional `number`.
fn enum_values_of(args: &Args) -> Result<Vec<(String, i32)>, ToolError> {
    let values = args
        .opt_array("values")?
        .ok_or_else(|| ToolError::new("`values` is required"))?;
    let mut next = 0i32;
    values
        .iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| ToolError::new("`values` holds objects"))?;
            let name = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("a value needs a `name`"))?;
            let number = match object.get("number") {
                None | Some(Value::Null) => next,
                Some(number) => number
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| ToolError::new(format!("`{name}`'s number is not an i32")))?,
            };
            next = number.wrapping_add(1);
            Ok((name.to_owned(), number))
        })
        .collect()
}

/// A graph's declared events.
fn events_json(document: &GraphDocument) -> Value {
    json!({
        "events": document
            .asset()
            .events
            .iter()
            .map(|event| json!({
                "name": event.name,
                "params": event
                    .params
                    .iter()
                    .map(|p| json!({ "name": p.name, "type": p.ty.to_string() }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

/// A `types` graph's structs and enums.
fn types_json(document: &GraphDocument) -> Value {
    let asset = document.asset();
    json!({
        "structs": asset
            .structs
            .iter()
            .map(|decl| json!({
                "name": decl.name,
                "fields": decl
                    .fields
                    .iter()
                    .map(|f| json!({ "name": f.name, "type": f.ty.to_string() }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        "enums": asset
            .enums
            .iter()
            .map(|decl| json!({
                "name": decl.name,
                "values": decl
                    .values
                    .iter()
                    .map(|(name, number)| json!({ "name": name, "number": number }))
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    })
}

/// A function's locals: `name`, `type` and an optional `default` as a scene writes it.
fn locals_of(args: &Args) -> Result<Vec<ackee_engine::graph::Local>, ToolError> {
    let values = args
        .opt_array("locals")?
        .ok_or_else(|| ToolError::new("`locals` is required"))?;
    values
        .iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| ToolError::new("`locals` holds objects"))?;
            let name = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new("a local needs a `name`"))?;
            let ty = type_of(
                object
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new(format!("`{name}` needs a `type`")))?,
            )?;
            let default = object
                .get("default")
                .map(crate::value::literal_from_json)
                .transpose()?;
            Ok(ackee_engine::graph::Local {
                name: name.to_owned(),
                ty,
                default,
            })
        })
        .collect()
}

fn params_of(
    args: &Args,
    name: &str,
) -> Result<Option<Vec<ackee_engine::graph::asset::Param>>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    values
        .iter()
        .map(|value| {
            let object = value
                .as_object()
                .ok_or_else(|| ToolError::new(format!("`{name}` holds objects")))?;
            let param_name = object
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError::new(format!("a `{name}` entry needs a `name`")))?;
            let ty = type_of(
                object
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::new(format!("`{param_name}` needs a `type`")))?,
            )?;
            Ok(ackee_engine::graph::asset::Param::new(param_name, ty))
        })
        .collect::<Result<Vec<_>, ToolError>>()
        .map(Some)
}

/// `graph.coverage`: every ABI call with the engine nodes that make it, or why there are none.
fn coverage(args: &Args) -> Result<ToolOutput, ToolError> {
    let wanted = args.opt_text("call")?.map(str::to_ascii_lowercase);
    let offset = args.opt_int("offset")?.unwrap_or(0);
    let limit = args.opt_int("limit")?;
    let all = ackee_engine::script_host::graph_coverage();
    let with_nodes = all.iter().filter(|c| !c.nodes.is_empty()).count();
    let entries: Vec<Value> = all
        .iter()
        .filter(|c| wanted.as_ref().is_none_or(|w| c.call.contains(w.as_str())))
        .map(|c| match c.excluded {
            Some(why) => json!({ "call": c.call, "excluded": why }),
            None => json!({ "call": c.call, "nodes": c.nodes }),
        })
        .collect();
    let total = entries.len();
    let (shown, next) = page(&entries, offset, limit);
    Ok(ToolOutput::json(compact([
        ("calls", json!(shown)),
        ("total", json!(total)),
        ("withNodes", json!(with_nodes)),
        ("nextOffset", next),
    ])))
}
