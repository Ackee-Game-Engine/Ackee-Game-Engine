# Visual scripting

> Phase 10 is done (the stretch `ackee graph export` is open). This chapter covers the graph file format, the nodes
> graphs can use, how graphs are compiled and run, graph modules in projects and packaged
> games, games written in graphs alone, the graph editor and the debugger; the plan is in
> [the roadmap](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/ROADMAP.md).

Graphs are a third way to write gameplay, next to C++ and Rust. A graph component is a
component like any other: its variables are reflected properties, so scenes, saves, the
inspector, hot reload and replication handle them the same way as properties declared with
`ACKEE_PROPERTY` or `#[property]`.

## Graph files

A graph lives in a `*.graph.ron` file in the asset directory. Each file is one of four kinds:

| Kind | Holds |
|---|---|
| `Component` | A gameplay component: variables, event graphs, functions and macros |
| `FunctionLibrary` | Functions any graph can call (no variables or event graphs) |
| `MacroLibrary` | Macros any graph can use, and nothing else |
| `Types` | Structs and enums the module's graphs, and other modules' code, use as they use a C++ or Rust module's |

The same editor and format serve five more kinds, each with an extension and a chapter of its
own: [animation graphs](animation-graphs.md) (`*.animgraph.ron`), [behaviour trees and state
machines](behaviour.md) (`*.behaviour.ron`, `*.states.ron`), [synths](procedural-audio.md)
(`*.synth.ron`) and [material graphs](rendering.md#material-graphs) (`*.matgraph.ron`).

The editor writes these files, but they are plain text and meant to be reviewed and merged
like code:

```ron
(
    version: 1,
    kind: Component,
    variables: [
        (name: "open_speed", type: "f32", default: Some(2.5), range: Some((0.1, 10.0))),
        (name: "is_open", type: "bool", flags: [replicated, save_game], notify: Some("OnIsOpen")),
        (name: "mode", type: "DoorMode", default: Some("Sliding")),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.TriggerEnter", pos: (0.0, 80.0)),
                (id: 3, key: "flow.Branch", pos: (320.0, 80.0)),
                (id: 4, key: "math.GreaterEqual.i32", pos: (160.0, 200.0), pins: {"B": 1.0}),
            ],
            links: [
                (from: (1, "then"), to: (3, "exec")),
                (from: (4, "Result"), to: (3, "Condition")),
            ],
        ),
    ],
    functions: [
        (
            name: "CanOpen",
            inputs: [
                (name: "keys", type: "i32"),
            ],
            outputs: [
                (name: "allowed", type: "bool"),
            ],
            flags: [pure],
        ),
        (
            name: "OnIsOpen",
        ),
    ],
)
```

### Variables

| Field | Meaning |
|---|---|
| `name` | A name made of letters, digits and `_`, not starting with a digit |
| `type` | The property type (below) |
| `default` | The value new instances start with, written like a scene property; the type's zero value when left out |
| `flags` | Any of `replicated`, `save_game`, `transient`, `read_only`, `hidden` |
| `notify` | For a replicated variable: a function of this graph, without inputs, that runs on clients when a new value arrives |
| `range`, `step` | Limits and increment in the inspector |
| `quantization` | `(min, max, bits)` for replication |
| `tooltip`, `category` | Shown in the inspector |

Types are written as text: `bool`, `i32`, `i64`, `u32`, `u64`, `f32`, `f64`, `vec2`, `vec3`,
`vec4`, `quat`, `color`, `mat4`, `string`, `entity`, `asset`; `array<T>` for a dynamic array
and `T[N]` for a fixed one; and the name of an enum or struct that a C++ or Rust module
declares (`DoorMode`, or `doors.DoorMode` to name the module). Enums and structs are looked
up when the graph is compiled, so a graph can be opened before its modules are built.

### Nodes and links

Every event graph, function and macro holds `nodes`, `links` and `comments`.

- **A node** has an `id` that stays the same for as long as the node exists, a `key` that
  says what it is (`flow.Branch`, `set.Transform.translation`, a module's
  `call.Pickup.Collect`; see [Nodes](#nodes)), a position, the values of input pins nothing is connected to (`pins`), and
  node `settings` such as a Sequence's number of outputs.
- **A link** connects an output pin to an input pin, each named by node id and pin name.
  Execution wires and value wires are both links.
- **A comment** is a box drawn behind nodes, with its own id from the same numbering.

If a node's key isn't known (a module that isn't loaded, a function that was renamed), the
graph still loads: the node is reported as a warning and kept exactly as written, so saving
doesn't lose it.

### Functions and macros

A function has `inputs` and `outputs` (values only), `flags` (`pure` for functions without
side effects; `rpc_server`, `rpc_client` or `rpc_multicast`, optionally with `reliable`, for
RPCs), `locals`, and optionally a `tooltip` and `category`. A macro's inputs and outputs may
also be `exec` pins, and `wildcard` pins that take the type of whatever is connected.

### Canonical files

Loading a graph puts it in a fixed order, and saving writes a fixed layout:

- nodes and comments sorted by id, and links sorted, without repeats;
- variables, functions and macros in the order you gave them;
- one variable, parameter, node, link or comment per line, with `\n` line ends on every
  platform.

Moving a node changes one line, and saving a graph you didn't change leaves the file as it
was. A file from a newer version of the format is refused with a message naming its version,
and a field this version doesn't know is an error, not silently dropped.

## Nodes

A node's key says what it is and where it comes from:

| Key | Node |
|---|---|
| `flow.Branch`, `flow.Sequence`, `flow.ForLoop`, `flow.ForEach`, `flow.While`, `flow.Gate`, `flow.DoOnce`, `flow.FlipFlop`, `flow.Select`, `flow.Reroute` | Flow control |
| `flow.SwitchInt`, `flow.SwitchString`, `flow.SwitchEnum.<Enum>` | One execution output per case, plus `Default` |
| `math.<Op>.<type>` | Math and comparisons for one type: `math.Add.f32`, `math.ToRadians.f32`, `math.Cross.vec3`, `math.RotationY.quat`, `math.LookAt.quat`, `math.Equal.enum` |
| `logic.And`, `logic.Or`, `logic.Xor`, `logic.Not` | Boolean logic |
| `string.Append`, `string.Length`, `string.Contains`, `string.From.<type>` | Text |
| `convert.<from>.<to>` | Number conversions: `convert.i32.f32` |
| `latent.Delay`, `latent.NextTick`, `latent.Tween` | Actions that wait (event graphs only) |
| `math.Ease` | An easing curve at a progress (`Alpha`, `Ease`), the SDKs' curves to the bit |
| `event.BeginPlay`, `event.Tick`, `event.FixedTick`, `event.EndPlay` | Lifecycle events |
| `event.CollisionBegin`, `event.CollisionEnd`, `event.TriggerEnter`, `event.TriggerExit`, `event.ContactForce`, `event.JointBroken` | Physics events on this entity |
| `event.InputPressed`, `event.InputReleased` | An input action, named by the `action` setting |
| `event.Custom` | A custom event, with `name` and `params` settings |
| `function.Entry`, `function.Return` | Where a function starts and returns |
| `macro.Entry`, `macro.Exit` | A macro's inputs and outputs |
| `self.get.<variable>`, `self.set.<variable>` | This graph's variables |
| `self.call.<name>`, `self.macro.<name>` | This graph's functions, custom events and macros |
| `local.get.<name>`, `local.set.<name>` | A function's local variables |
| `native.<name>` | Engine functions (below): `native.log`, `native.move_character` |
| `get.<Type>.<field>`, `set.<Type>.<field>` | A field of a component: `get.Transform.translation` |
| `call.<Type>.<function>` | A function of a component (C++, Rust or graph) or of a function library |
| `on.<Type>.<event>` | An event a component on this entity announces |
| `macro.<Library>.<name>` | A macro from a macro library |
| `net.HasAuthority` | Continues along `Authority` on the machine that decides the entity's state, `Remote` elsewhere |
| `net.IsLocallyControlled`, `net.IsServer` | Whether this machine's player controls the entity; whether this machine is a server |
| `event.RepNotify` | A replicated variable's new value arrived, named by the `variable` setting |

Component nodes have a `Target` pin: the entity to act on, or nothing for the graph's own
entity. Types can be written with their module (`call.keypad_rust.Keypad.CheckCode`) or
without it while only one module has that name.

There is no entry node for an animation clip's events. A physics event has one because the six
kinds are the engine's own and can be listed; a clip's moments are named by whoever authored the
character, so `on.<Type>.<event>` has nothing to offer a node for. A graph asks for them instead,
with `native.animation_event_fired` and the three nodes beside it — see
[Clip events](animation-graphs.md#clip-events).

### Engine functions

`native.*` nodes are the engine's functions. The ones that act for the graph's component go
through the same engine API C++ and Rust code uses, so they behave exactly like the SDKs'
functions; an `entity` pin left empty means the graph's own entity.

Every call of the scripting API is a node, or is reached another way and listed with the reason
(`get.*` and `set.*` for fields, `call.*` for functions, the `net.*` nodes, events): the
[Engine nodes](reference/graph-engine-nodes.md) reference is generated from the engine's own
table, so it lists every one of them with its pins. The table below is the original set and
the ones most graphs reach for first.

Since Phase 36 a node can have **several outputs**: `native.raycast_hit` gives `hit`, `entity`,
`position`, `normal` and `distance` on pins of their own, where `native.raycast` gives only the
entity, and `native.transform` gives location, rotation and scale together. And some nodes are
**latent**, like `latent.Delay`: `native.preload`, `native.move_to` and
`native.wait_for_animation_event` start, wait a tick or more, and leave by `Completed` or
`Failed`. They belong in event graphs, as every latent node does; a run that reaches one while it
is still waiting ends there and starts nothing. A latent node waiting when its graph goes -- the
entity despawned, the component removed, the module reloaded -- ends without running either
output, and what it started stops with it: a `move_to` stops walking.

| Function | Does |
|---|---|
| `log`, `set_status` | Writes to the log; sets the player's status line |
| `global`, `set_global` | Reads and writes a global number |
| `find_entity`, `entity_name` | The first entity with a name; an entity's name |
| `location`, `rotation`, `set_location`, `set_rotation` | An entity's world transform, as the SDKs' `transform` and `transform_mut` |
| `axis`, `action_pressed`, `action_down` | Input axes and actions (from the input map, or a networked player's input) |
| `move_character` | Moves a character controller and returns whether it is on the ground |
| `overlaps`, `raycast` | Entities in the entity's sensor; the first entity along a ray |
| `play_animation` | Plays an animation clip with a blend time |
| `play_sound`, `spawn_prefab`, `despawn` | Sounds, prefabs and despawns (at the end of the update) |
| `ui_screen_size`, `ui_rect`, `ui_text` | Draws the HUD this frame, in UI units (the screen is 720 tall); `align` is 0 left, 1 center, 2 right |
| `save_game`, `load_game` | Saves or loads a slot at the end of the frame |
| `elapsed`, `random` | Seconds since the game started; the game's seeded random numbers |
| `debug_line` | A line drawn this frame, in a colour, through the scene or on top of it |
| `debug_box`, `debug_sphere`, `debug_capsule`, `debug_circle`, `debug_arrow` | The SDKs' debug shapes, made of the same lines as `debug_box` and the rest in Rust and C++, to the bit |
| `set_animation_parameter_f32`, `_bool`, `_i32`, `_vec3`, `_text` | One parameter of the entity's animation graph; a pin has one type, so there is one node per type |
| `animation_parameter_f32`, `_bool`, `_i32`, `_vec3`, `_text` | Reads one back; a parameter the graph holds as another type reads as that type's zero |
| `play_animation_graph`, `animation_state` | Swaps the graph; the state a machine is in |
| `animation_event_fired` | Whether the entity's graph fired a clip event of that name in its most recent evaluation — what a footstep asks |
| `animation_event_count`, `animation_event_name`, `animation_event_clip` | How many it fired, and the name and clip of one by index |
| `set_ik_target`, `set_ik_target_rotated`, `clear_ik_target` | Points a rig chain at a world position, with or without a rotation, and releases it |
| `set_ik_target_socket` | A chain's end on another entity's socket, kept there as both move |
| `look_at`, `clear_look_at`, `set_foot_placement` | A look-at chain; feet that follow the ground |
| `socket_position`, `socket_rotation`, `socket_transform` | Where a socket is in world space: either, or both from one node |
| `set_morph_weight`, `morph_weight` | A blendshape by target name; a negative weight releases it |
| `set_face_weight`, `play_face_performance`, `stop_face` | An ARKit shape held over what is playing; a `*.facecap.ron`; back to blinking |
| `set_character_variant` | Wears one of the model's material variants |
| `set_wind`, `wind` | The wind every groom and every garment feels, in metres a second, world space. Neither has a `Target` pin: wind is weather, so there is one of it for the world |
| `weather_field`, `weather_set_field` | One field of the weather (an enum pin: `CloudCover`, `WindSpeed`, `Temperature`…), read, and sent towards a value over `seconds`. Setting one field asks every other for what it already has, so a walk in flight elsewhere ends where it has got to; a storm rolling in is a preset, not a field at a time |
| `weather_set_preset` | Applies a `*.weather.ron` by name (`storm`, `blizzard`) over `seconds` |
| `time_of_day`, `set_time_of_day` | Local solar time in hours, 0 to 24. The clock cuts rather than easing |
| `sun_direction` | A unit vector towards the sun; its `y` is negative below the horizon, which is how to tell night from day |
| `sound_play_loop`, `sound_set_volume`, `sound_stop` | Starts a looping sound and hands back its handle; changes its volume; stops it with a fade |
| `sound_set_reverb`, `sound_clear_reverb` | Takes a bus (0 master, 1 ambience, 2 effects, 3 music) from the reverb zones and eases its reverb to new settings; hands it back (ABI 1.19, [Audio](audio.md#reverb)) |

The three weather setters and `set_time_of_day` are **authority only**: on a client they fail
with an error on the node, because the server owns the weather (see
[Networking](networking.md#weather)). None of the weather nodes has a `Target` pin, for the
reason `set_wind` has none: there is one weather for the world. What each field means, and what a
preset is, are in [Weather and time of day](weather.md).

Two event nodes go with them, delivered to every graph that handles them:

| Event | Outputs |
|---|---|
| `event.WeatherChanged` | — (raised when a target is set, a preset applied or the clock moved, not every tick) |
| `event.Lightning` | `Position` (where the bolt struck) and `Distance` (metres from *this* entity, so a bolt is near for whoever is standing under it) |

Settings change a node's shape:

```ron
(id: 6, key: "flow.Sequence", settings: {"outputs": 3.0}),
(id: 7, key: "flow.SwitchString", settings: {"cases": ["red", "green"]}),
(id: 8, key: "event.Custom", settings: {"name": "Unlock", "params": [{"name": "by", "type": "entity"}]}),
(id: 9, key: "event.InputPressed", settings: {"action": "Jump"}),
```

### Networking

Graphs follow the same networking rules as C++ and Rust components (see
[Networking](networking.md)):

- **RPCs.** Give a custom event an `rpc` setting (`server`, `client` or `multicast`), and
  `reliable: true` if it must arrive:

  ```ron
  (id: 6, key: "event.Custom", settings: {"name": "Shoot", "rpc": "server", "reliable": true, "params": [{"name": "power", "type": "f32"}]}),
  ```

  Calling it with `self.call.Shoot` sends it where it runs; RPC-flagged functions of the graph and
  of C++ or Rust components are called the same way. RPC parameters can't be matrices, arrays
  or structs. Without a network session, an RPC simply runs where it is called.
- **RepNotify.** A replicated variable's `notify` function and any `event.RepNotify` for it run
  on clients when a new value arrives.
- **Authority.** `net.HasAuthority` splits execution between the machine that decides an
  entity's state and the others; `net.IsLocallyControlled` tells whether this machine's player
  controls it.

Every built-in node is in the [Graph nodes](reference/graph-nodes.md) list, which is generated
from the registry, so it can't leave one out. Phase 37 added what a designer reaches for first:

- **Arrays** (`array.*`): Make, Get, Set, Length, Add, Insert, Remove, Find, Contains, a
  seeded Shuffle and a stable Sort, and loops that break (`flow.ForEachWithBreak`,
  `flow.ForLoopWithBreak`) or run backwards (`flow.ReverseForEach`). An array is a value: a node
  that changes one answers a new one, so writing it back is a `self.set` after it.
- **Structs and enums**: `struct.Make`, `struct.Break` and `struct.SetMembers` for any
  reflected struct, a struct output split where it is linked from (`Value.Health`),
  `enum.ToString`, `enum.FromString` and `flow.ForEachEnum`. A `Types` asset declares structs and
  enums of the module's own.
- **Maths**: Sign, Frac, Wrap, MapRange, InRange, NearlyEqual, SmoothStep, Step, logarithms,
  bitwise operations and shifts, frame-rate-independent `math.InterpTo` for floats, vectors and
  rotations, Reflect, Project, ClampLength, RotateAround, Euler angles, forward, right and up.
  They are the SDKs' `mathf` functions, so a graph computes the same bits as C++ and Rust.
  `random.*` nodes draw from a stream the graph owns: a `u64` variable named by the `stream`
  setting, so one graph's draws never shift another's.
- **Text**: Substring, Split, Join, Replace, Find, Upper and Lower (ASCII), Trim, StartsWith,
  EndsWith, Compare, ParseInt and ParseFloat (with `Success`), and `string.Format` with `{0}`
  placeholders: the SDKs' `strings` helpers, byte for byte.
- **Flow**: `flow.MultiGate`, `latent.RetriggerableDelay`, `latent.WaitUntil` (asked once per
  fixed tick), and timers: `timer.Set` runs a custom event after a time, once or looping, and
  answers a handle for `timer.Clear`, `Pause`, `Unpause`, `IsActive` and `Remaining`. Timers are
  kept in a hidden saved variable, so a save or a hot reload carries them.
- **Events across entities**: a component graph declares `events` in its asset and raises them
  with `event.Emit.<name>`; C++, Rust and other graphs hear them. `event.Bind.<Component>.<event>`
  binds one of the graph's custom events (its `handler` setting) to the event of a component
  on another entity, and handlers run in the order they were bound; C++ and Rust bind with
  `bind_event`. `event.Destroyed` runs as the entity is despawned, and a server's graphs hear
  `event.ClientConnected` and `event.ClientDisconnected`. `native.has_component`,
  `add_component`, `remove_component` and `find_all_with_component` reach components by type.
- **Maps and sets**: `map<K, V>` and `set<T>` (keys are integers, strings, entities or enums)
  with `map.*` and `set.*` nodes, kept in key order. They live in the graph only: in locals,
  and in variables that are transient and neither replicated nor saved.

When a graph is checked, a node nobody knows (a module that isn't loaded) is a warning. Wrong
settings, pin values of the wrong type, links between pins that can't connect, events inside
functions, waiting inside functions, and changes inside pure functions are errors, each
pointing at the node and pin.

## How graphs run

Graphs are compiled before they run, and compiling reports every mistake it finds at the node
and pin where it is.

- **Execution wires** run impure nodes in order. When a wire ends, the chain ends; after a
  Sequence output or a loop body ends, the Sequence or loop carries on.
- **Pure nodes** (no execution pins, like math and Get nodes) compute their values right before
  a node that uses them runs, once for that run. If two nodes use the same pure node, it runs for
  each. A pure node that costs a lot and feeds many nodes is worth storing in a variable.
- **Event graphs keep their values.** Outputs of nodes in an event graph stay set after the event
  ends, so a later event, or the rest of an event after a Delay, can read them. That is also
  where Gate, DoOnce and FlipFlop remember their state. Functions start fresh on every call.
- **Latent nodes** (Delay, NextTick, Tween) pause the event and pick it up later. They can't be
  used in functions, which always run to the end.
- **Tween** blends `From` to `To` over `Duration` along its `Ease` pin's curve (the SDKs'
  `Ease`: `QuadIn` to `QuintInOut`, `Smoothstep`, `Smootherstep`, `Back*` and `Bounce*`), linear
  unless set; `Alpha` stays the share of the time gone. A linear Tween compiles to the code it
  always did, so graphs written before the pin are unchanged.
- **While loops** stop with an error after `max_iterations` iterations (100,000 unless set).
- **Macros** are copied in where they are used, so a change to a macro changes every use.
- **Speed:** a graph component's events cost about 9× the same component written in Rust (see `docs/perf.md`), mostly in the VM. Graph code suits gameplay logic; heavy per-frame
  work across many entities belongs in C++ or Rust, which graphs can call.

### Types and conversions

A link joins an output to an input of the same type, or of a type it converts to without losing
anything:

| From | To |
|---|---|
| `i32` | `i64`, `f32`, `f64` |
| `u32` | `u64`, `i64`, `f32`, `f64` |
| `i64`, `u64` | `f64` |
| `f32` | `f64` |
| `asset` | `string` |
| an enum | `i32` |

Other conversions, like `f32` to `i32`, need a `convert.<from>.<to>` node. Wildcard pins (on
Select, ForEach, Reroute, enum comparisons and Tween) take the type of what is connected to
their inputs, or failing that, their outputs.

### Errors and warnings

| Problem | Reported as |
|---|---|
| A link between types that don't convert | Error at the input pin |
| A wildcard nothing decides the type of | Error at the pin |
| Pure nodes feeding each other in a circle | Error listing the nodes |
| A node no execution wire reaches, whose output a running node reads | Error |
| A node no execution wire reaches otherwise | Warning |
| A function without an entry node | Warning |
| A value that comes from an unknown node | Error at the input pin |
| A macro that expands itself | Error at the macro node |
| Macros that together expand to more than 50,000 nodes in one graph | Error at the macro node where the limit is reached |

### When a graph goes wrong while running

A running event stops, with an error naming the node, when:

- it runs a million instructions without finishing (usually a loop that never ends);
- a While loop runs more times than its `max_iterations`;
- functions and custom events call each other more than 256 deep;
- an integer is divided by zero (floats give infinity instead);
- an array is read outside its length;
- the engine refuses a call, for example a function on an entity that doesn't have the component.

Whatever the event did before the error stays done, and the component keeps running: its next
events run normally. Integer arithmetic wraps around instead of failing, and converting a float
to an integer saturates (a huge float becomes the largest integer; NaN becomes 0).

Latent nodes pause an event until later: Delay for a number of seconds (zero or less means the
next frame), NextTick until the next frame, Tween every frame until its duration is over. If the
same event reaches a Delay it is already waiting at, that run ends there: a Delay isn't
restarted or doubled by firing its event again.

## Graph modules

The engine loads graphs as a module, the way it loads a C++ or Rust library: a directory of
`*.graph.ron` files. Each component graph becomes a component type named after its file, in
the module's name: `graphs/Door.graph.ron` in the module `doors` is `doors.Door`, and a scene
can add it as `Door`. Function and macro libraries are named after their files and are
available to every graph.

Graph components are components like any other:

- Their variables are properties: scenes and prefabs set them, the inspector shows them, saves
  keep them, and replicated ones replicate.
- They get BeginPlay, Tick (after resuming any Delay or Tween that finished), FixedTick and
  EndPlay, input action events, and events other components on the entity emit.
- C++ and Rust code calls their functions (with up to one output) and custom events by name,
  exactly as it calls each other's; graphs call C++ and Rust functions with `call.<Type>.*`.
- Editing a graph file reloads the module while the game runs: values you changed while
  playing stay, values still at their default take the new default, and new variables appear.
  A graph that no longer compiles is reported, and the previous version keeps running.

A graph module is compiled against the modules already loaded, so C++ and Rust modules load
first.

## Graphs in a project

A project lists its graph modules in `ackee.toml`, each with a module name and a directory
relative to the project:

```toml
[[graphs]]
name = "vault"
dir = "../graph_interop_assets/graphs"
```

`ackee run` and `ackee edit` load them after the project's module, in the order listed, and
`ackee package` copies their graph files into the package (as `graphs/vault/` beside the pack)
and lists them in `game.toml`. The player and the dedicated server take them on the command
line as `--graph vault=path/to/graphs`. From Rust, `app.load_graph_module("vault", dir)` (or
`ackee_engine::load_graph_module(&mut world, "vault", dir)`) loads one.

The graph interop sample (`samples/graph_interop_rust` and `samples/graph_interop_cpp`) is a
small example: a native `Keypad` with a graph-callable `check_code` function and
`code_accepted` / `code_rejected` events, and a `Door` graph beside it on the same entity. On
Enter the graph calls `call.Keypad.check_code`; its `on.Keypad.code_accepted` handler turns
the keypad's light green and starts raising the door, eased by the `Easing` function library's
`SmoothStep`. The keypad calls the graph back through `call_function(entity, "Door",
"Progress")` every frame. The same graphs run with either module and behave identically.

## Games written in graphs

A project can have no C++ or Rust at all. Create one with

```bash
target/debug/ackee new my_game --lang graph
```

Its `ackee.toml` says `language = "graph"` and lists at least one graph module (which may
have the project's name). `ackee build` compiles the graphs and reports their errors, `ackee
run` and `ackee edit` start without building anything, and saved graph changes reach a running
game straight away. `ackee package` ships the stock player with the graphs beside the pack;
`--static` doesn't apply.

`samples/demo_graph` is the demo written this way: `PlayerController`, `CameraFollow`, `Pickup`
and `ScoreManager` as graphs, on the demo's shared scene. They follow the Rust components
operation for operation, and the parity check requires the graph demo's report and screenshot
to be identical to the C++ and Rust demos'. The graphs are generated by
`samples/demo_graph/tools/generate_graphs.py`.

## The graph editor

![A graph open in the editor](images/graph_editor.png)

Double-click a graph in the content browser, or pick it from **File > Open Graph** (which lists
the project's graph modules), to open it in its own tab. The side panel lists the graph's
event graphs and functions (click one to show it), its variables, the selected node's pin
values and settings, and compile problems; the canvas shows the nodes.

- **Moving around:** scroll to zoom, drag with the middle or right button to pan, **Home** to
  fit the whole graph.
- **Adding nodes:** press **Space** or **Tab**, or double-click empty canvas, and type: the
  search matches loosely ("gcnt" finds Get count). Drag a wire out of a pin and let go on empty
  canvas to search only nodes that connect to it; the new node comes wired. The results are
  grouped by category, and the first row, the one **Enter** takes, is lit.
- **Wiring:** drag from a pin to another. Outputs connect to inputs, execution to execution,
  and values to the same type (or one that widens, like `i32` to `f32`). A value input and an
  execution output hold one wire, so a new one replaces it. Double-click a wire to add a
  reroute; right-click a node to disconnect a pin.
- **Selecting:** click, Shift+click to add, or drag a rectangle on empty canvas. Drag selected
  nodes to move them; a comment box moves the nodes inside it, and its corner resizes it.
- **Editing:** **Delete** removes the selection, **Ctrl+C / Ctrl+X / Ctrl+V** copy, cut and
  paste (as RON text, so graphs can be shared as text), **Ctrl+D** duplicates it, **C** puts a
  comment box around it, and **Collapse to Function** or **Collapse to Macro** in the
  right-click menu turns it into a function or macro of the graph with a call in its place.
- **Arranging:** **Arrange** in the right-click menu aligns the selection on an edge or a centre
  line, or straightens its wires (each node moves so its first wired input lines up with the
  pin it comes from). **Auto Arrange** lays the whole graph out in columns along its wires; the
  same graph always lands in the same place, and it undoes in one step. A minimap in the
  canvas's corner shows the whole graph and moves the view when clicked.
- **Pin values and settings:** select a node and set its unwired inputs in the panel, each with
  an editor of its type: a checkbox, number fields (a variable's Set takes the variable's
  `range` and `step`, and a number outside the range is refused, not clamped), vector fields,
  a rotation as pitch, yaw and roll in degrees, a colour picker, an enum's names, and a list of
  the project's files of the right kind for an asset (sounds for a sound, models for a model).
  What they write is what you would type: `2.5`, `true`, `"text"`, `[0.0, 1.0, 0.0]`. An entity
  pin can only be `none` in a graph, which belongs to no scene; wire one in.
- **Pins:** right-click a node to **Promote to Variable** one of its value pins (an input reads
  the new variable, which takes the pin's value as its default; an output is stored in it) or
  to **Split** a struct output into a pin per field (and **Recombine** it).
- **Variables, functions and macros:** add them in the panel. A function's card edits its
  inputs and outputs (`name: type`, comma-separated), its flags (pure, RPC kind, reliable)
  and its locals (`name: type = default`); a macro's takes execution (`exec`) and wildcard
  pins as well. Renaming a variable or function updates every node that uses it;
  **References** lists those nodes, and clicking one jumps to it. Double-click a call to one
  of the graph's functions to open it.
- **Finding:** **Window > Find in Graphs** searches every graph of the project, open or not, for
  nodes (by title or key), notes, comment boxes, variables, functions, macros and types; a hit
  opens its graph there. **Add Bookmark** in the canvas's menu keeps the view, listed in the
  same panel. In the node search, the star beside a node makes it a favourite, listed first.
  Bookmarks, favourites and the graph tabs that were open (reopened when the project opens
  again) are kept in `.ackee/user.ron`.
- **Compiling and saving:** **Compile** lists errors and warnings (click one to go to its
  node). **Ctrl+S** saves; a game running in the editor reloads the graph. Undo and redo
  (**Ctrl+Z**, **Ctrl+Y**) work on the graph while its tab has focus.

## Debugging graphs

Breakpoints stop a graph while you play in the editor. Select nodes and press **F9** to set or
clear them; they show as red dots. They belong to you, not to the graph:
the editor keeps them in the project's `.ackee/user.ron`, which stays out of version control.

When a graph component reaches a node with a breakpoint, play pauses there. The rest of that
frame has already run (other components, physics and rendering finish normally); the stopped
event waits. While paused you can:

- **Step over** to the next node of the same function or event (or back in its caller),
  **step into** the functions and custom events the graph calls, or **step out** to the node
  after the call.
- Read the **call stack**: the node the run stopped at, then the nodes that called into it.
- Read a node's **pin values**: the last value on an output pin (event graph pins keep their
  values between events; a function's pins are readable while it is stopped).
- **Continue**, or press Play, to run until the next breakpoint.

In the graph editor the stopped node has a yellow outline and the nodes that called into it an
orange one, hovering an output pin shows its value, and **F5**, **F10**, **F11** and
**Shift+F11** continue and step. Every debugged instance also records the nodes that ran
recently; the canvas highlights the nodes and wires that ran in the last frames. You can debug every instance of a graph, or only the
components of one entity.

The **Debugger** panel is the same state as lists. It comes forward by itself when a graph
stops, and holds the **Continue** and step buttons, the **call stack**, the paused
component's **variables** with what they hold at that moment, every **breakpoint** (with a
button to remove it), and the nodes that **ran before** the stop, newest first. Clicking a row
opens its graph with that node selected and centered, whether or not the graph was open.

Breakpoints can be narrowed. In the panel, each breakpoint takes a **condition**, an
expression over pins and variables written like the graph's maths (`Index == 3`, `health <
max_health * 0.25`, `#7.Value > 0` for node 7's `Value` output): it stops only while the
condition holds, computed exactly as the nodes would compute it. A **hit count** stops only on
the nth hit, from the nth on, or every nth (hits are counted while the condition holds, and the
panel shows how many there have been). A condition that can't be computed stops the run and
says why.

**Break on write**, beside a variable in the graph's panel, is a data breakpoint: play stops
right after the graph writes the variable (reading it doesn't stop), and the panel shows the
old and new values. **Watches** in the Debugger panel are expressions of the same kind,
computed in the stopped run.

A function another component or the engine called (from C++ or Rust) can't wait while you look:
its caller needs the outputs now. A breakpoint there still stops it, for an instant: the
Debugger panel lists it under **Stops in calls from code**, with where it was and what the
graph's variables held, and the run goes on. Tools driving the VM directly can step through
such a call (`Debugger::set_break_handler`).

The **Profiler** tab's **Graph nodes** section times each node while you play: how often it
ran and how long it took, from its start to the next node's (so its pure inputs count as its
own), slowest first. A row opens the node.
