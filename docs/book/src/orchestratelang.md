# OrchestrateLang

[OrchestrateLang](https://github.com/Immanuel-Fowler/OrchestrateLang) is a language for
coordinating work: workers, events and stateful services are part of the language, and programs
compile to native Rust. In Ackee Game Engine it is both:

- a **scripting layer** over a C++, Rust or graph project, coordinating its components and running
  Python code through landline serverlets, and
- a **gameplay language** a project can be written in on its own.

## Setting up

Install OrchestrateLang **0.7.0 or newer** (the engine is tested against 0.15.1) so
`orchestrate` is on the `PATH`, or point
`ACKEE_ORCHESTRATE` at it. Ackee checks the compiler version before generating a module.

```sh
cargo install --git https://github.com/Immanuel-Fowler/OrchestrateLang --tag v0.15.1 --locked --force orchestrate
orchestrate --help
```

Generated OrchestrateLang crates require Rust 1.89 or newer, covered by Ackee's
Rust 1.96 minimum. Python landlines need Python 3.10 or newer.

Version 0.4.0 also supports Zig and Swift FFI and TypeScript FFI and landlines through
the same generated library integration. These are optional: Zig requires Zig 0.16+,
Swift requires Swift 5.10+, and TypeScript requires TypeScript 7 and Bun at build time.
TypeScript landline executables are embedded in generated libraries; players do not
need Bun installed. These new foreign-language backends build for the host target only.

## A project in OrchestrateLang

```text
ackee new quests --lang orchestrate
ackee run quests
```

This creates:

```toml
# ackee.toml
[project]
name = "quests"
language = "orchestrate"

[demo]
components = ["Orchestrator"]

[orchestrate]
entry = "scripts/main.orch"   # the default
io_driver = false             # the default: on only when the program needs it
```

The program's runtime gets Tokio's IO driver exactly when the compiled program declares
something that starts a child process -- a Python or TypeScript landline or a secret
serverlet, in the entry file or an imported module (the compiler's `NEEDS_IO_DRIVER`).
A program that only ticks and handles events runs without it, and that matters: with the
driver on, a tick that has to park does so through the operating system's poller, about
12.7 us a frame on an M2, more than ten times everything else an update does. A tick whose
body never waits runs on the calling thread and parks nowhere at all (`tick_sync`).
`io_driver = true` forces the driver on for a program that reaches a process some other
way; it never creates another runtime or changes who owns the program's tasks.

Generated development builds optimize the adapter and generated script dependencies
at level 3, while retaining line-table debug information. Compare build profiles
as well as runtime configuration when measuring against native scripting layers.

and a `scripts/main.orch` that raises the demo cube it runs on:

```orchestrate
on_start {
    print("quests started on entity " + to_string(engine.self_entity()))
}

on_tick(dt: float) {
    let me = engine.self_entity()
    let position = engine.position(me)
    let height = position.y + dt * 0.5
    if height > 1.0 {
        height = 0.0
    }
    engine.set_position(me, Vec3 { x: position.x, y: height, z: position.z })
}

orchestrator main() {}
```

## A scripting layer over another project

Add `[orchestrate]` to any C++, Rust or graph project:

```toml
[project]
name = "arena"
language = "rust"

[orchestrate]
entry = "scripts/main.orch"
```

`ackee build` then builds two modules: `arena` and `arena_orch`, which holds the Orchestrator.
The layer loads after the project's module and before its graph modules, so graphs can call it.
In `[demo] components`, name it `arena_orch.Orchestrator`.

## The Orchestrator component

`ackee build` compiles the program into a module with one component, `Orchestrator`. Put it on
an entity in a scene or prefab:

```ron
(
    name: Some("Director"),
    components: [(type: "Orchestrator")],
),
```

It starts the program on its first update (`on_start` runs), then runs its `on_tick(dt)` hooks
every frame and `on_fixed_tick(step)` hooks every fixed step, each followed by the events queued
for it. Despawning the entity stops the program (`on_stop` runs).

## One Orchestrator per world

**Put one Orchestrator in a scene, not one per gameplay entity.** An Orchestrate program is the
scripting layer for a whole world — a director that coordinates the C++, Rust and graph
components on everything else. The program owns one Tokio runtime, and all its workers, events,
tasks and landlines live inside it. That is the unit: one program, one runtime, per module per
world.

So the first Orchestrator of a module to start in a world owns its program. A second one in the
same world is refused: it logs an error naming the entity that already has it, stays stopped
(`is_running()` is false, `is_duplicate()` is true), and does **not** start a second program or a
second runtime. Nothing else about the world changes, so a scene that grew a stray Orchestrator
keeps playing with the one it started with.

```text
error: `arena_orch` already runs its OrchestrateLang program on entity 3 in this world; the
Orchestrator on entity 9 will not start a second one. One Orchestrator runs the whole program:
put workers, events and tasks inside it instead of adding components.
```

When the owner's program ends — the entity is despawned, play ends, the program calls
`stop_orch()`, or a start or tick fails — the world is free again, and the next Orchestrator to
*start* takes it. One that was already refused stays refused rather than quietly taking over
later, so the program does not move between entities behind your back; respawn its entity, or
reload the scene, to hand it over deliberately. Worlds are independent: a networked game's server and client worlds, or the
editor's play-in-editor session and its client views, each run their own program, and so does
each world in a test.

If you want per-entity behaviour, write it inside the program: give each entity's work its own
worker or event handler and reach the entities through `engine.find_entity`, `engine.call` and
the property functions below. Adding components is the wrong axis to scale on — every extra
Orchestrator would be an extra runtime, and that is what this rule prevents.

| Property | |
|---|---|
| `deterministic` | Runs lifecycle and event hooks on engine time, for replays. Workers (`automatic`), serverlets and landlines aren't allowed in this mode. |
| `python` | The Python interpreter for landlines (empty: `ORCH_PYTHON`, then `python3`) |
| `shutdown_grace_ms` | How long stopping the program waits for landline processes |

The program's workers, event handlers and landline calls only run during the owning component's
callbacks, on the engine's thread. Nothing runs between frames.

## Calling the engine

The engine's prelude, appended to your entry file when it's built, declares the `Vec3`, `Quat`
and `Transform` structs and the `engine` host functions. Entities are `int` values (0 means no
entity).

| Function | |
|---|---|
| `self_entity() -> int` | The Orchestrator's entity |
| `find_entity(name: string) -> int` | The first entity with this name |
| `entity_name(entity: int) -> string` | |
| `is_alive(entity: int) -> bool` | |
| `despawn(entity: int) -> bool` | |
| `spawn_prefab(path: string, position: Vec3) -> int` | Its components arrive at the end of the frame's script update |
| `position(entity: int) -> Vec3`, `set_position(entity: int, position: Vec3) -> bool` | World position |
| `rotation(entity: int) -> Vec3`, `set_rotation(entity: int, rotation: Vec3) -> bool` | Euler degrees (pitch, yaw, roll), as scene files write them |
| `rotate_x` / `rotate_y` / `rotate_z` `(entity: int, radians: float) -> bool` | Turns the entity as `Transform::rotate_*` does: composed onto the current rotation |
| `scale(entity: int) -> Vec3`, `set_scale(entity: int, scale: Vec3) -> bool` | |
| `transform(entity: int) -> Transform`, `set_transform(entity: int, transform: Transform) -> bool` | The whole transform (`position`, `rotation: Quat`, `scale`) in one engine call each way |
| `turn_x` / `turn_y` / `turn_z` `(rotation: Quat, radians: float) -> Quat` | `rotate_*` on a value, with no engine call |
| `call(entity: int, component: string, function: string) -> bool` | Calls a function without arguments on a component in any language |
| `call_float(entity: int, component: string, function: string, argument: float) -> float` | Passes one `f32` and returns a numeric result |
| `get_float` / `set_float`, `get_int` / `set_int`, `get_bool` / `set_bool`, `get_text` / `set_text` `(entity: int, component: string, field: string[, value])` | Reads and writes a component's properties; numbers are converted to the property's own type |
| `action_pressed(action: string) -> bool`, `action_down(action: string) -> bool`, `axis(name: string) -> float` | Input actions and axes |
| `play_sound(path: string, volume: float)`, `set_status(text: string)` | |
| `global(name: string) -> float`, `set_global(name: string, value: float)` | Globals shared with all gameplay code and saved with the game |
| `elapsed() -> float` | Seconds since the game started |
| `broadcast(name: string, payload: string)` | Emits the Orchestrator's `message` event |
| `is_server() -> bool`, `has_authority(entity: int) -> bool` | Networking |

Called while no Orchestrator callback runs (from `on_stop` during hot reload, for example), a
function does nothing, logs a warning and returns its default.

Each `engine` function is one call into the engine, so a tick that reads and writes several
parts of a transform is cheapest as `transform`, edits, `set_transform`:

```orchestrate
on_tick(dt: float) {
    let me = engine.self_entity()
    let transform = engine.transform(me)
    transform.rotation = engine.turn_y(transform.rotation, dt)
    transform.position.y = 1.0
    engine.set_transform(me, transform)
}
```

### Foreign Rust and the SDK

A Rust foreign module (`load_foreign "rust"` in a `module.orch`, declared in an `.orch_ffi`
sidecar) is compiled into the generated crate, and `ackee build` gives that crate the
engine's `ackee` and `ackee_orchestrate` crates as dependencies. Foreign code can use the
SDK's types (`ackee::Vec3`, `ackee::Quat`, ...) and call the engine through
`ackee_orchestrate::engine` -- the same functions as the prelude's `engine.*`, with the same
rule that they work only during the Orchestrator's callbacks. A sidecar may declare more
crates of its own under `[dependencies]`, in Cargo's inline form.

```rust
pub fn stamp(dt: f64) -> f64 {
    1000.0 + ackee_orchestrate::engine::elapsed() + dt
}
```

## Talking to C++, Rust and graphs

Components in any language send the program messages through the Orchestrator's `send`
function, and the program's `on message` handlers run on its next tick:

```rust
if let Some(director) = ctx.find_entity("Director") {
    ctx.call_function(director, "Orchestrator", "send", &[Value::String("pulsed"), Value::String("3")]);
}
```

```orchestrate
on message(name: string, payload: string) {
    if name == "pulsed" {
        engine.set_status("pulsed " + payload)
    }
}
```

A component the program called (through `engine.call`, say) can't call `send` during that call:
the engine refuses to call a component while its own callback is running, and the Orchestrator's
callback is what is running. Set a flag and send from that component's own `on_tick`, as
`samples/orchestrate_showcase_rust` does.

In the other direction, `engine.broadcast(name, payload)` emits the Orchestrator's
`message(name, payload)` event, which C++ and Rust components subscribe to and graphs handle with
`on.Orchestrator.message`. `is_running()` tells whether the program is still going, and
`is_duplicate()` whether this Orchestrator was refused because another one in the world already
owns the program.

## Python

Landline serverlets run their handlers in Python, and may be granted `engine` functions:

```orchestrate
serverlet Quests via python(source: "quests.py") {
    grant call engine.set_status
    on complete(pulses: int) -> int
}

let quests = start Quests()
```

```python
from orchestratelang import landline

class Quests(landline.Serverlet):
    def __init__(self):
        self.completed = 0

    def complete(self, pulses: int) -> int:
        if pulses % 3 == 0:
            self.completed += 1
            self.host.engine.set_status(f"Quests completed: {self.completed}")
        return self.completed

landline.serve(Quests)
```

The Python file is embedded in the module when it's built. Python itself is not: players need an
interpreter, found through the Orchestrator's `python` property, `ORCH_PYTHON` or `python3`. Give
landlines called every frame a `budget` so a slow call can't hold up the frame (see
OrchestrateLang's landline documentation).

The [OrchestrateLang showcase](samples.md#orchestratelang-showcase) puts all of this together.

## Building, hot reload and packaging

`ackee build` writes the entry file merged with the prelude beside it as
`.<entry>.ackee.orch` (compile errors name that file, with your line numbers unchanged), compiles
it into `.ackee/orchestrate/<module>/scripts` and builds the module crate next to it. Both are
generated; add `.ackee/`, `.orch_cache/` and `.*.ackee.orch` to `.gitignore` (projects from
`ackee new` do).

Rebuilding while a game or the editor runs hot-reloads the module like any other. The program
starts again from scratch: its state lives in the program, not in reflected properties. Each
reload keeps the previous copy of the module loaded until the game exits, so code that
OrchestrateLang's runtime may still use is never unloaded.

`ackee package` and `ackee package --server` ship the OrchestrateLang module next to the others.
`--static` isn't supported for OrchestrateLang modules yet.

## Limits

- A typed `on_tick(dt, input) -> Output` isn't supported; use untyped `on_tick(dt: float)`.
- A program's state isn't saved, and restarts with its component.
- Python isn't bundled with packaged games; web builds aren't supported.
- Known compiler limitations: a string used after being concatenated fails to compile (use it first); and a
  host call that returns a value, as the last statement of an `if` block, fails to compile (bind
  the result with `let`).
