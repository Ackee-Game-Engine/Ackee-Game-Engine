# Required components and observers

Phase 66 adds two pieces of reactivity to the ECS. Both are opt-in: a world where nothing
declares a requirement or registers an observer behaves exactly as it did before.

- A component can **require** others. Adding it to an entity that lacks them adds them too, with
  their defaults.
- An **observer** runs when a component is added to an entity, changes, or is removed, or when
  a named event is triggered on an entity.

## Required components

```rust
// Every Hero has a Health and an Inventory, whoever adds it.
ctx.require_component("my_game.Hero", "my_game.Health");
ctx.require_component("my_game.Hero", "my_game.Inventory");
```

```cpp
require_component("my_game.Hero", "my_game.Health");
```

A requirement is met when the component arrives: when a scene or prefab spawns it, when gameplay
adds it, or when a bundle in engine code includes it. This happens before anything else can see
the entity.

- Requirements are met in the order they were declared.
- A required component's own requirements follow at once.
- A requirement the entity already meets is left alone, keeping that component's value.
- [Data components](data-and-systems.md) take part like any other component: one can require
  another, require a behaviour or be required by one, and is inserted with its type's defaults
  (after a hot reload, the new layout's). Observers watch them too, including the ones a
  system's commands add and remove.

Each requirement is therefore inserted once, in a fixed order, whatever shape the requirements
take. A component cannot require itself. Requirements last until the modules are unloaded, which
ends every requirement gameplay declared; a module declares them again when it loads, as it does
its observers.

In engine code, the same thing is `World::require` (with a constructor) or
`World::require_default::<A, B>()`.

### Declared in the module

Since ABI 1.49 a component can say what it requires where it is declared, so the requirements
hold from the moment its module loads and nothing has to call `require_component` first:

```rust
#[derive(Component, Debug, Default)]
#[require(Health, "Transform")] // a type of this module, and any component by name
pub struct Hero {
    #[property]
    speed: f32,
}
```

```cpp
ACKEE_REGISTER(Hero);
ACKEE_REQUIRE(Hero, "Health", "Transform");
```

A component graph lists them in its asset: `requires: ["Health", "Transform"]`.

Names are resolved as `require_component` resolves them, the declaring module's own type first.
The host resolves a module's declarations once it has registered its components; a name no
module has yet (another module's component) waits, and is tried again after every later load,
so modules can require each other's components whatever order they load in. Declarations end
when their module unloads, and a hot reload reads them again. An engine older than 1.49 ignores
them.

## Observers

```rust
let me = ctx.entity();
// When any entity gets a Burning component, call on_ignited(entity) on this one.
ctx.observe(me, "my_game.FireAlarm", "on_ignited", Observe::Added("my_game.Burning"));
// When a door is opened, wherever it is.
ctx.observe(me, "my_game.FireAlarm", "on_door", Observe::Event("door_opened"));
// And somewhere else:
ctx.trigger_event(door, "door_opened");
```

```cpp
observe(entity(), "my_game.FireAlarm", "on_ignited", ackee::Observe::added, "my_game.Burning");
trigger_event(door, "door_opened");
```

An observer names a function of one of the module's components on an entity. That function is
called with the entity the trigger happened to, as any other call to a component function is.
`observe` returns an id that `stop_observing` takes. An observer whose entity is despawned stops
by itself.

| Trigger | When it runs |
|---|---|
| `Added` | The component was added to an entity that did not have it. |
| `Changed` | The component's value changed on an entity that already had it, since that observer last looked. Its own writes do not count. |
| `Removed` | The component is about to be removed, or its entity despawned. |
| `Event` | `trigger_event` fired the event on an entity. |

## When observers run

Added, Changed and Event observers run at the **command flush**, which the schedule runs at the
end of every stage (ADR 0034). Triggers are handled in the order they happened, and each
trigger's observers in the order they were registered. Whatever an observer does is observed in
turn: inserting, removing, spawning or triggering. A flush keeps running until nothing is
pending, up to 64 rounds, and anything still pending after that waits for the next flush.

The flush is serial, so an observer never runs on a worker thread. Parallel systems queue their
changes in their own command queues, which the stage merges in its serial order. A chain of
observers therefore gives the same world, in the same order, at one thread or many.

Removed observers run **before** the component goes, so they can still read it. A despawn tells
them for every component of the entity before the engine frees what it held for that entity (its
materials, terrain, groom and place in the scene's id map). In engine code, `World::notify_despawn`
does this, and the despawn that follows does not tell them again.

A Changed observer looks at what changed since it last looked, in entity order, after the
queued triggers. What it writes itself, directly or through commands, is applied and marked as
seen before it looks again, so an observer that clamps or normalises the component it watches
does not call itself. It does see what other observers wrote: in the same round if they ran
before it, in the next if after.

Gameplay observers (the functions above) are called on the main thread, in the same order, from
a queue the script host drains at the start of its next update or fixed update. So a gameplay
observer of a removal runs **after** the removal: the component, or the whole entity if it was
despawned, is gone by then, and the observer is called with the entity's id only. To read a
component as it leaves, observe it from engine code, or keep what you need in the observer's own
component.

## What it is not

Hierarchies are not kept by observers. Parenting stays above the ECS (ADR 0009), with its own
calls.
