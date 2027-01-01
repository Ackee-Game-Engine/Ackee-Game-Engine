# Data and systems

There are two ways to write gameplay, and a game can use both on the same entities.

- A **behaviour** is an object on an entity. The engine calls its `on_tick` once per entity,
  and it reaches other entities one call at a time. It can hold anything: strings, vectors,
  C++ classes with virtual functions. It is the right tool for the player, a door, a boss, a
  menu: things there are few of, each with its own logic.
- **Data and systems** split the two apart. A **data component** is plain data stored in the
  engine's own component columns. A **system** is a function the schedule runs once a frame
  over every entity that matches its query, handed rows in bulk. It is the right tool for
  things there are many of and that all follow the same rule: ten thousand agents, bullets,
  crops, a simulation, an RTS's units.

The `swarm` sample (`samples/swarm_rust`, `samples/swarm_cpp`) is both at once. Its agents are
data moved by systems, spawned and despawned through commands, and its player is a behaviour
that steers through them and reads the same data. On the reference machine the same flocking
step over 50,000 agents takes 63 ms (16 fps) as behaviours and 0.66 ms (1,514 fps) as systems.
Even on one thread, the systems take 2.08 ms (482 fps). [`docs/perf.md`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/perf.md#data-and-systems-against-behaviours-phase-26)
has the full table.

Data and systems need ABI 1.52 (`ACKEE_DATA_SYSTEMS_MINOR`). A module built against an older
ABI keeps loading and running as it did.

## Data components

A data component is a `#[repr(C)]`, `Copy` struct of plain fields:

```rust
use ackee::prelude::*;

#[derive(Data, Clone, Copy, Default, Debug, PartialEq)]
#[repr(C)]
pub struct Boid {
    pub velocity: Vec3,
    pub seed: u32,
}
```

```cpp
struct Boid {
    ackee::Vec3 velocity{};
    std::uint32_t seed = 0;
};
ACKEE_DATA(Boid, velocity, seed);
```

In C++, `ACKEE_DATA` goes at global scope, before anything uses the type in a query.
It checks `std::is_trivially_copyable_v` and standard layout at compile time, as `#[derive(Data)]`
checks `Copy` and `#[repr(C)]`.

**The field rules.** A data component may hold numbers, booleans, vectors, quaternions,
matrices, colours, enums, entities, and fixed-size arrays and nested structs of those. It may
not hold a string, an asset path or a dynamic array. Those own memory on the heap, and a data
component is moved by copying its bytes. A module that declares one is refused at load, with
the field named. Text belongs in a behaviour or a resource set by the scene.

The defaults are the type's `Default` (Rust) or its member initializers (C++). Fields are
reflected like a behaviour's properties: `#[property(…)]` in Rust and `ACKEE_DATA_FIELD(Type,
field, ackee::replicated, …)` in C++ take the same options.

A data component is a component type like any other. A scene or prefab names it
(`(type: "swarm_rust.Boid", properties: {"seed": 7})`), the inspector shows and edits it, and
`entities_with` finds it. Its full name is `module.Type`, and its short name works wherever only
one module declares it.

## Systems

A system is an ordinary function. Its parameters say what it reads and writes, and the SDK
turns them into the declaration the engine schedules by, so the two cannot drift apart.

```rust
/// Moves every agent along its velocity.
#[system(stage = update, parallel, after = "steer")]
fn fly(ctx: &SystemCtx, mut boids: Query<(&mut Transform, &Boid)>) {
    let dt = ctx.delta_seconds();
    for (at, boid) in boids.iter() {
        at.translation += boid.velocity * dt;
    }
}
```

```cpp
void fly(ackee::SystemCtx& ctx, ackee::Query<ackee::Write<ackee::TransformData>, ackee::Read<Boid>> boids) {
    const float dt = ctx.delta_seconds();
    for (auto [at, boid] : boids) {
        at.translation += boid.velocity * dt;
    }
}
ACKEE_SYSTEM(fly, ackee::update, ackee::parallel_system, ackee::after("steer"));
```

The module lists them:

```rust
ackee::module!(
    "swarm_rust",
    [Pilot],                                       // behaviours, as before
    data: [Boid, Hive, Repeller],
    resources: [Flock, Grid],
    systems: [hatch, bin, steer, fly, catch, draw],
);
```

In C++, `ACKEE_DATA`, `ACKEE_RESOURCE` and `ACKEE_SYSTEM` register themselves, as
`ACKEE_REGISTER` does for behaviours. A system is addressed as `module.system`
(`swarm_rust.fly`). `ACKEE_SYSTEM_NAMED(catch_, "catch", …)` gives a C++ function a system name
it cannot have itself.

### Queries and filters

| Rust | C++ | Yields | Means |
|---|---|---|---|
| `&T` | `Read<T>` | `&T` / `const T&` | entities with `T`, read |
| `&mut T` | `Write<T>` | `&mut T` / `T&` | entities with `T`, written; every row visited counts as changed |
| `Marked<T>` | `Marked<T>` | `Mut<T>` | written, but only the rows written through count as changed |
| `Entity` | `Entity` | the entity | |
| `With<T>` | `With<T>` | nothing | only entities that have `T` |
| `Without<T>` | `Without<T>` | nothing | only entities that do not |
| `Added<T>` | `Added<T>` | nothing | only rows whose `T` was added since this system last ran |
| `Changed<T>` | `Changed<T>` | nothing | only rows whose `T` was added or changed since then |

In Rust, the fetched terms are the query's first parameter, as one type or a tuple, and the
filters are its second: `Query<(Entity, &Transform), With<Boid>>`. In C++ they are one list,
and a row is a structured binding over the fetched terms in order.

A system may have several queries. Each walks in the engine's order, which is the same at any
thread count. `iter()` (or a range-for) walks rows. `runs()` (`for_each_run` in C++) hands
over each run of rows as a whole, with its entity slice and its offset in the walk.

**Change detection.** A `&mut T` / `Write<T>` term stamps every row it visits, whether or not
the system changed it. That is cheap and right for a system that writes everything, as `fly`
does. For a system that writes a few rows, use `Marked<T>`. Its rows deref to read freely and
stamp themselves the first time they are written through (`*row = …` or `row.field = …` in Rust,
`row.write()` in C++), so `Changed<T>` downstream sees exactly what moved:

```rust
#[system(stage = update)]
fn cap(mut charges: Query<Marked<Charge>>) {
    for mut charge in charges.iter() {
        if charge.level > 1.0 {
            charge.level = 1.0; // only this row counts as changed
        }
    }
}
```

**What is refused.** These are compile errors in both SDKs:

- a query that writes a component another of its terms reaches;
- a `Write<T>` of a read-only engine component;
- a resource reached twice where one of the accesses writes it.

These refuse the module at load, with the system named:

- a term naming no data component;
- a resource nothing declares;
- an ordering against a label no stage has, or one in another stage;
- a system that is both parallel and main-thread;
- a predicted system outside `FixedUpdate`;
- two queries where one writes a component the other reaches;
- a parallel system that writes a resource.

Refusals go to the log and the editor's Problems panel.

### Engine components

These engine components can be query terms:

- `Transform` (`TransformData` in C++), read or written;
- `GlobalTransform` (`GlobalTransformData`), read only;
- `Parent` (`ParentData`), read only;
- `CrowdAgent` (`CrowdAgentData` in both SDKs), a walking crowd's agent, read or written (see
  [Crowds](crowds.md#agents-as-data)); never spawned or inserted by a command.

They share the engine's own layout byte for byte, so a query walks them in place. Parenting
still goes through the hierarchy calls.

Since ABI 1.57 ([ADR 0157](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0157-engine-components-as-data.md))
these can be query terms too, read or written, with the same name in both SDKs:

| Term | Fields | Kept in step |
|---|---|---|
| `Velocity` | `linear`, `angular` | written into the physics before each step, read back after it |
| `PointLight` | `color`, `intensity`, `range`, `temperature`, `radius`, `shadows` | read at the start of a frame, written back at its end |
| `SpotLight` | the point light's, plus `inner_angle`, `outer_angle`, `volumetric` | the same |
| `DirectionalLight` | `color`, `intensity`, `ambient`, `temperature`, `angular_diameter`, `shadows` | the same |
| `Camera` | `fov_y_radians`, `near`, `far` (C++: `near_plane`, `far_plane`), `active` | the same |
| `Tunnel` (ABI 1.60) | `radius`, `height`, `length`, `openings` | `radius` |
| `WaterBody` (ABI 1.61) | `level`, `target`, `rate`, `area`, `color`, `clarity` | all but `area` |
| `InWater` (ABI 1.61) | `body`, `depth`, `submerged` | none |
| `Road` (ABI 1.62) | `length`, `width`, `raised`, `grade` | none |
| `RoadJunction` (ABI 1.62) | `reach`, `roads` | none |
| `Drivetrain` (ABI 1.66) | `gearbox`, `gear`, `next_gear`, `shifting`, `rpm`, `throttle`, `clutch`, `torque` | `gearbox` |
| `VehicleAids` (ABI 1.66) | `traction`, `antilock`, `stability`, `traction_slip`, `brake_slip` | all |
| `VehicleDamage` (ABI 1.66) | `suspension`, `aero`, `engine`, `gearbox` | all |
| `DrivingLine` (ABI 1.66) | `length`, `seconds`, `slowest`, `places`, `closed` | |
| `DriverAgent` (ABI 1.66) | `line`, `skill`, `aggression`, `mistakes`, `pace`, `seed`, `distance`, `offset`, `rounds` | all but the last three |
| `DeformableMesh` (ABI 1.66) | `harmless`, `give`, `radius`, `deepest`, `damage`, `dents`, `parts_off` | the first four |
| `Assembly` (ABI 1.67) | `mass`, `centre`, `parts`, `failed`, `wear` | none |
| `EngineModel` (ABI 1.67) | `rpm`, `throttle`, `heat`, `torque`, `power`, `boost`, `mixture`, `knock`, `fuel` | `heat`; without a vehicle also `rpm` and `throttle` |
| `VehicleSetup` (ABI 1.67) | `front_` and `rear_` `pressure`, `camber`, `toe`, `spring`, `bump`, `rebound`, `bar`, `ride_height` and `preload`; `final_drive`, `gear1` to `gear8`, `brake_torque`, `brake_bias`, `steer_ratio`, `wing1`, `wing2` | all |
| `RoadNetwork` (ABI 1.65) | `reach`, `length`, `roads`, `junctions`, `lanes`, `built` | `reach` |
| `Gate` (ABI 1.64) | `half_extents`, `group`, `order`, `flags`, `layers`, `passes`, `last` | all but `passes` and `last` |
| `TrafficDriver` (ABI 1.63) | `lane`, `distance`, `speed`, `side`, `goal_lane`, `goal_distance`, `state`, `kinds`, `length`, `pace`, `acceleration`, `braking`, `headway`, `gap` | all but `state` |
| `ScheduledRoute` (ABI 1.63) | `timetable`, `stop` | both |

Each is the engine's copy of the runtime values of a component whose own layout isn't frozen:
rigid bodies get a `Velocity`, lights and cameras their data component, and both go when their
source does. A write is checked before it reaches the engine (a negative range becomes zero, a
non-finite velocity is ignored). Only the fields a system changed are written back, so a push or
a light change a behaviour makes in the same frame stays. Commands cannot insert them. The rules
that copy them are `engine data.pull`, `engine data.apply`, `engine data.velocity in` and
`engine data.velocity out`, and each can be switched off like any other rule.

A `Tunnel` is on the entity `terrain_tunnel_create` answers. Writing its `radius` builds the tunnel
again; the rule is `terrain.tunnels` ([Holes and tunnels](gameplay-api.md#holes-and-tunnels)).

A `WaterBody` is on every body of water, a scene's or one a game poured. Write `target` and `rate`
to send it to another level; the rule is `water.fill`
([Filling and draining water](gameplay-api.md#filling-and-draining-water)). An `InWater` is on what
has a collider while it is in water, kept by `water.contact`: `on_added = InWater` runs a system for
what fell in, and the events `water.Enter` and `water.Exit` carry a `WaterEvent` with the body.

```rust
#[system(stage = update, parallel)]
fn push(mut bodies: Query<&mut Velocity>) {
    for velocity in bodies.iter() {
        velocity.linear.x = 2.0;
    }
}
```

The SDKs name them `engine.Velocity` and so on, so a module's own data component called
`Velocity` stays its own: a module's own data always wins over an engine component of the
same name, and `engine.` always means the engine's. `engine_components()` lists every term a
query can name, and `component_schema(name)` (C++: `component_fields(name)`) gives a term's
size, version and fields with their types and offsets, for tools and other languages. A
published layout never changes; a different one would get a new name.
`samples/engine_data_rust` rolls balls by their velocity and dims a lamp.

An engine built with the `deterministic` feature keeps its transforms in a narrower layout
(its physics switches the maths library's SIMD off, and the rotation is no longer aligned to
16 bytes), so that build offers no `Transform` or `GlobalTransform` term: a system that names
one is refused when its module loads, with a message that says why. Behaviours'
`transform()` calls work in every build.

### Stages and ordering

`stage =` is `pre_update`, `fixed_update`, `update` or `post_update`. A fixed-update system runs
once per fixed step, and `ctx.delta_seconds()` is the step.

`before = "…"` and `after = "…"` name another system of the same module (`"steer"`), another
module's (`"other.steer"`) or one of the engine's labels, as MCP's `scene.schedule` lists
them. A system with no ordering runs after the stage's behaviours (`scripts`,
or `scripts fixed` on the fixed step) and before the engine's physics.

Module systems join the engine's schedule as its own systems do. The schedule places every
system in a layer by what it reads and writes, and runs systems that cannot see each other's
data side by side.

### Triggers

Since ABI 1.58 ([ADR 0158](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0158-triggers.md))
a system can have one trigger. It then runs, at its place in its stage, only when the trigger
fired since its last run:

| Rust | C++ | Runs when |
|---|---|---|
| `on_event = "name"` | `ackee::on_event("name")` | the event was raised |
| `on_added = T` | `ackee::on_added<T>()` | `T` was added to an entity |
| `on_changed = T` | `ackee::on_changed<T>()` | `T` was added to an entity or changed on one |
| `on_removed = T` | `ackee::on_removed<T>()` | `T` left an entity, or one with it was despawned |

`T` is a data component or an engine component a query can name. Added and removed also take a
behaviour, by its name as a string. Without a trigger a system runs every time its stage does:
every frame, or every fixed step in `fixed_update`.

```rust
#[system(stage = fixed_update, after = "physics", on_event = "physics.CollisionBegin")]
fn landed(events: Events, mut commands: Commands) {
    for event in events.iter() {
        if let Some(hit) = event.data::<PhysicsEvent>() {
            commands.send_event(hit.other, "game.Hit", &Damage { amount: 5.0 });
        }
    }
}
```

An `Events` parameter gives what fired the system, oldest first: the entity (none for an event of
the whole world) and the data it carries. The entity may have been despawned since. For added,
changed and removed the entities are what fired, with no data. The `Added` and `Changed` filters
of a triggered system's queries also count from its own last run. A system sees everything
that was there as added the first time it runs, and its own writes do not fire it again. In a
parallel system every piece sees all the events.

`send_event(entity, name, &data)` raises an event from a behaviour or a main-thread system at
once; any other system raises it through its `Commands`. The data is a `#[derive(Data)]` type in
Rust or any trivially copyable type in C++, up to 4096 bytes, and the reader must ask for the
type the sender used: data of another size reads as none. `trigger_event` raises one
without data. Both also reach [observers](reactivity.md#observers) on that entity.

The engine raises:

| Event | On | Data |
|---|---|---|
| `physics.CollisionBegin`, `physics.CollisionEnd` | each of the two entities | `PhysicsEvent`: `other` |
| `physics.TriggerEnter`, `physics.TriggerExit` | each of the two entities | `PhysicsEvent` |
| `physics.ContactForce` | each of the two entities | `ContactForceEvent`: `other`, `magnitude`, `force` |
| `physics.JointBroken` | the joint's entity | `PhysicsEvent` |
| `net.ClientConnected`, `net.ClientDisconnected`, `net.ClientAway`, `net.ClientRejoined` | the world | `NetEvent`: `client`, `previous` |
| `replicated.<component>.<field>` | the entity, on a client | none; for a field with a [`notify`](reflection.md) |

An event waits for every stage to have a turn, however many frames a fast display shows between
two fixed steps. A system whose rule is off for longer than that misses it. While the game
is paused the log keeps the newest 65,536. A `predicted` system cannot have a trigger, since the
ticks it runs again for are past. `samples/triggers_rust` lights a lamp when a ball lands.

### Rules

Every labelled system of the schedule is a **rule**: the engine's own (`physics`, `water`,
`crowds`, `wind field`, ...) and every module system (`my_game.steer`). A rule can be switched
off and on again, or replaced (ABI 1.56, [ADR 0156](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0156-rules.md)).
A rule that is off keeps its place in the order, so switching it on again puts it back where
it was. A switch takes effect from the next stage on.

```rust
// The game's own physics, in place of the engine's.
#[system(stage = fixed_update, parallel, replaces = "physics")]
fn fall(ctx: &SystemCtx, mut balls: Query<(&mut Transform, &mut Ball)>) { /* ... */ }

#[system(stage = update, main_thread)]
fn controls(ctx: &SystemCtx) {
    let mut engine = ctx.engine();
    if engine.key_pressed(Key::Space) {
        let on = engine.rule_state("my_game.fall") != Some(RuleState::On);
        engine.set_rule_enabled("my_game.fall", on);
    }
}
```

- `replaces = "label"` (C++: `ackee::replaces("label")`) names an engine rule in the same
  stage. While the module is loaded, that rule does not run and this system runs in its place.
  A rule can be replaced only once, and a replaced rule cannot be switched on.
- `rule_state`, `rule_stage`, `set_rule_enabled` and `rules()` are on the engine's API (C++:
  the same on `ackee::Component`, with `has_rules()`). Graphs have **Rule State** and
  **Set Rule Enabled**.
- `[rules] disabled = ["wind field"]` in `ackee.toml` starts rules off for the whole game. A
  scene's `rules: {"physics": false}` switches rules while the scene is loaded. A name that no
  rule has is warned about once.
- The Systems panel lists every rule with a switch. MCP has `scene.rules` and
  `scene.set_rule`.

`samples/rules_rust` brings its own physics: its `fall` system replaces `physics`, and Space
switches it off and on again.

### Rules in a file

Since ABI 1.59 ([ADR 0159](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0159-rules-in-data.md))
a scene can name a file of rules, `rules_file: Some("level.data_rules.ron")`. Each rule says when
it runs, which entities it is for, and which function it calls with what. The code offers the
functions, and the file does the wiring:

```ron
(
    rules: [
        (
            name: "flash",
            on: Event("lamp.flash"),
            with: ["PointLight"],
            call: "my_game.set_light",
            params: {"lumens": 2400.0},
        ),
    ],
)
```

| Field | Meaning | Left out |
|---|---|---|
| `name` | unique in the file; the rule is `rules.<name>` to switches and orders | required |
| `call` | `module.function`, or a component's function as `Type.function` | required |
| `params` | the function's parameters, by name | none |
| `on` | `Event("x")`, `Added("T")`, `Changed("T")`, `Removed("T")` | every run of the stage |
| `with`, `without` | components an entity must have, and must not | the rule is for no entity |
| `stage` | `PreUpdate`, `FixedUpdate`, `Update`, `PostUpdate` | `Update` |
| `before`, `after` | rules of the same stage | as a system's |

A module's own function takes the rule's parameters, and is listed in the module:

```rust
#[rule_function]
fn set_light(ctx: &mut Context, lumens: f32) {
    let entity = ctx.entity();
    if let Some(light) = ctx.get_mut::<PointLight>(entity) {
        light.intensity = lumens;
    }
}

ackee::module!("my_game", [], functions: [set_light]);
```

```cpp
ACKEE_RULE_FUNCTION(set_light, (float lumens), ackee::params("lumens")) {
    if (auto* light = data_mut<ackee::PointLight>(entity())) {
        light->intensity = lumens;
    }
}
```

A component's function works too, in any language, including one made in a
[visual script](visual-scripting.md). Its rule is for the entities that have the component.

- Without a trigger the function is called for every matching entity each run. An event on an
  entity calls it for that entity if it matches, and an event of the world for every match. A
  rule with no `with` calls once, with no entity.
- `ctx.entity()` is the entity, `ctx.events()` the event behind the call, and
  `ctx.delta_seconds()` the time step.
- A parameter is a number, a bool, a string, an enum's variant, a vector, an array or a struct,
  written as a scene writes a property. It cannot be an entity.
- A rule that names something no loaded module has does not run. The log and the Systems panel
  say why, and the other rules go on. Rules are checked again when a module reloads.
- A running game reads the file again when it changes on disk.
- Rules run one at a time on the main thread. For thousands of entities each frame, write a
  system.

The Systems panel lists, adds, edits and removes the scene's rules. MCP has `scene.data_rules`,
`scene.set_data_rule`, `scene.remove_data_rule` and `scene.set_rules_file`.
`samples/data_rules_rust` is the triggers sample with its wiring in a file.

### Parallel and main-thread systems

A system is one of three kinds.

- **An ordinary system** walks its queries on whatever worker its layer gives it.
- **A `parallel` system** has its first query cut into pieces of 1,024 rows, and the pieces run
  at once across the workers. Its other queries walk whole in each piece, which suits small
  lookups such as `steer`'s repellers. It may read resources but not write them.
  `ctx.piece()` says which piece of how many it is running.
- **A `main_thread` system** runs alone on the main thread and may call anything a behaviour
  may: `ctx.engine()` hands over the whole engine API, and `swarm`'s `draw` draws its debug
  lines from one.

In the other two kinds, `ctx.engine()` has only what a parallel behaviour tick has. A call that
names an entity returns its default there; use a query instead.

Commands, which are described next, are allowed in all three. A parallel system's pieces queue
their commands separately, and the queues are applied in piece order. **Spawned entities get
the same ids at any thread count**, and the result is identical byte for byte at
`ACKEE_THREADS=1`.

## Commands

A system never changes what entities exist or what they have while it walks them. It queues the
change, and the queue is applied when the system finishes, in the stage's serial order:

```rust
#[system(stage = update, after = "fly")]
fn catch(
    mut commands: Commands,
    mut flock: ResMut<Flock>,
    mut boids: Query<(Entity, &Transform), With<Boid>>,
    mut repellers: Query<(&Transform, &Repeller)>,
) {
    // …
    commands.despawn(entity);
}
```

The calls:

- `spawn((Transform, Boid { … }))` spawns an entity with a bundle of data components and
  `Transform` (in C++, `commands.spawn(transform, Boid{…})`).
- `insert(entity, value)` adds a data component, or replaces it.
- `remove::<T>(entity)` takes one off.
- `despawn(entity)` removes the entity.

`spawn` returns the new entity at once, so it can go into another spawn's fields
(`Target { entity: child }`). It is a placeholder until the queue is applied, which turns it
into the real entity everywhere it was used.

## Resources

A module resource is one value of plain data that the module's systems share: weights, counts,
a grid. It follows the field rules of a data component:

```rust
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Flock {
    pub cohesion: f32,
    pub max_speed: f32,
    pub caught: u32,
    // …
}
```

```cpp
ACKEE_RESOURCE(Flock, cohesion, max_speed, caught);
```

Systems take `Res<Flock>` to read it and `ResMut<Flock>` to write it. Those accesses order
the schedule as component accesses do. A behaviour reads it with `ctx.resource::<Flock>()` and
writes it with `ctx.resource_mut::<Flock>()` (`resource<Flock>()` / `resource_mut<Flock>()` in
C++).

Resources are reflected. The editor's **Systems** panel lists them below the systems, where
editing a field sets the value the scene starts it at (undoable, like any scene edit). MCP's
`scene.resources` and `scene.set_resource` do the same. The scene keeps them in its `resources`
map, and a save keeps their current values:

```ron
(
    resources: {
        "Flock": { "cohesion": 0.4, "max_speed": 7.0 },
    },
    entities: [ … ],
)
```

**Across scene changes.** A scene change resets a module resource to its defaults, as it
clears the globals. Declare it `#[resource(persistent)]` (`ACKEE_RESOURCE_PERSISTENT`, or
`ACKEE_RESOURCE_FLAGS` with `ACKEE_DATA_PERSISTENT`) to keep it: the first scene of a run sets
it from its `resources` map, later scenes leave it as it is, and a save sets it. Gameplay's
persistent values reach its fields by name (`persist("Totals.best", …)`; see
[Gameplay frameworks](gameplay-frameworks.md)).

Mark a field `transient` to keep it out of saves and scenes, and `hidden` to keep it out of the
inspector. `swarm`'s `Grid` is rebuilt every frame, so all of it is both.
`#[resource(replicated)]` (`ACKEE_RESOURCE_REPLICATED` in C++) sends the whole value from the
server to clients.

## Behaviours and data together

A behaviour reaches data components by type:

- `ctx.get::<T>(entity)` reads one.
- `ctx.get_mut::<T>(entity)` changes it, and the row counts as changed.
- `ctx.insert(entity, value)` and `ctx.remove::<T>(entity)` are deferred to the end of the
  update, as a system's commands are.
- `ctx.spawn_data(bundle)` spawns an entity with data, also deferred (Rust; in C++, spawn
  through a system's `Commands`).

In C++ the rest are `data<T>`, `data_mut<T>`, `insert_data` and `remove_data<T>`.

`swarm`'s `Pilot` is a behaviour on the player that writes its own `Repeller`. The systems that
catch agents read that same `Repeller` the next frame.

## Hot reload

Rebuild the module and the running game picks it up, as it does for behaviours.

- The module's systems are taken out of the schedule and its new ones put in.
- Each data component and resource whose layout changed is migrated field by field, by name:
  - a field kept with the same type keeps its value, wherever it moved in the struct;
  - a new field takes its default;
  - a field that was removed or changed type is dropped.

  Every entity, and every other field, survives, and the log lists what changed.
- A data type the new build no longer declares is taken off its entities with a warning. A scene
  that names it keeps the data, for when it comes back.

## Saves and networking

A save records every entity's data components and every module resource, as it records
behaviours' properties.

Data fields marked `replicated` join the replication schema and its hash, quantization
included, exactly like a behaviour's properties.

A `fixed_update` system marked `predicted` also runs during a client's re-simulation after a
correction, over the entities the client predicts and nothing else. That is how a client
predicts movement that a system drives, as it does for a behaviour's `on_fixed_tick`. A system
without the flag does not re-run.

## Tools

- **The editor's Systems panel** lists every module system with its stage, layer, access,
  flags and last time, ordered as the schedule runs them, and below them every module resource,
  editable. **Window → Systems** opens it.
- **The profiler** times each system under its label.
- **The Problems panel** shows declarations the engine refused.
- **MCP** has `scene.schedule` (the whole schedule, with every module system's access and
  layer), `scene.resources` and `scene.set_resource`.

## In 2D

Nothing here depends on a dimension. A 2D game's sprites are entities with a `Transform`, so a
system moves sprites exactly as it moves meshes. Data components, resources and commands are the
same, and the editor and MCP show them the same way.

## Not yet

- Systems written as graphs. A graph still attaches to an entity, and it reaches data
  components through reflected field access.
- Structural changes that take effect inside the system that makes them. They wait for the
  system's commands.
- Strings or dynamic arrays in data components.

[ADR 0151](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0151-data-and-systems.md)
records the design.
