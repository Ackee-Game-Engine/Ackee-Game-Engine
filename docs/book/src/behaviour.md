# Behaviour trees and perception

Phase 45 gives agents a way to decide and to notice: a **behaviour graph** that runs a tree on
the fixed step, a **blackboard** of typed keys every language shares, **perception** that sees,
hears and feels, and **environment queries** that find places to go. The
[hound sample](samples.md#hound) uses all four.

## An agent in a scene

```ron
(
    name: Some("Hound"),
    blackboard: Some((keys: [
        (name: "target", type: Entity, replicated: true),
        (name: "last_sensed", type: Vector),
        (name: "post_a", type: Vector, default: Some((-12.0, 0.0, -12.0))),
    ])),
    perception: Some((
        sight: Some((range: 16.0, angle: 140.0, eye_height: 0.6, layers: [])),
        hearing: Some((sensitivity: 1.0)),
        damage: true,
        memory: 3.0,
        teams: ["player"],
        target_key: Some("target"),
        location_key: Some("last_sensed"),
    )),
    perceivable: Some((team: "hounds", height: 0.6)),
    behaviour: Some((tree: "ai/hound.behaviour.ron")),
)
```

## Behaviour graphs

A `*.behaviour.ron` is a graph asset of kind `Behaviour`: a `tree` and the functions it calls.
It has no event graphs and no variables; what an agent remembers is on its blackboard.

| Node | Does |
| --- | --- |
| `selector` | Runs its children in order until one succeeds; fails if none does |
| `sequence` | Runs its children in order until one fails; succeeds if none does |
| `parallel(all)` / `parallel(any)` | Runs every child each step; finishes when all succeed (or one fails), or when one succeeds (or all fail), and aborts the rest |
| `task(function("Name"))` | Calls a function of the asset taking nothing; a `bool` answer is whether it succeeded |
| `task(wait(seconds))` | Succeeds after that many seconds of fixed steps |
| `task(latent(function: "move_to", args: {...}))` | Starts a latent engine function (`move_to`, `play_montage`, `play_sequence`, `preload`, ...) and polls it each step; `args` are `value(...)` or `key("name")` by parameter name, and what is left out is the type's zero (the agent itself, for an entity) |
| `task(external("bite"))` | Waits for gameplay code to finish it (`behaviour_task`, `finish_behaviour_task`) |

| Decorator | Does |
| --- | --- |
| `condition(function: "Name", invert: false)` | Enters the node only when the function answers true |
| `observer(key: "target", condition: is_set, aborts: own \| lower \| both)` | Enters the node only while the key holds something; `own` aborts it when that stops, `lower` aborts the running lower-priority branch of its selector when that starts |
| `tags(of: agent \| key("target"), query: "Prey, !Status.Dead", aborts: ...)` | Enters the node only while the [gameplay tags](gameplay-frameworks.md#gameplay-tags) of the agent (the default) or of the entity the key holds match the query; no entity, no match. `aborts` as an observer's |
| `cooldown(seconds)` | Not entered again until that long after it last ended |
| `loop(count)` | Runs again when it succeeds, `count` times in all (0 is for ever), from the next step |
| `time_limit(seconds)` | Aborted, and failed, after running that long |

A node may name a `completed` function taking one `bool`, run when the node finishes on its
own. It is **not** run when the node is aborted, and an aborted latent task is cancelled where
the engine function has a cancel (a path stops being walked; a montage eases out).

Trees run at `BEHAVIOURS`, once a fixed step, after the scripts' fixed tick and perception and
before the animation and the physics. Agents are walked in entity order and the runner reads no
clock but the step, so a replay runs the same branches on the same ticks. Only the machine with
authority runs trees.

In the editor, a behaviour graph's **Tree** panel lists the tree, edits a node's kind and
decorators as text, and while playing lights the running branch of the first agent running it
(`Editor::behaviour_branch` reads the same headless).

## Blackboards

A key has a type for life: `Bool`, `Int`, `Float`, `Vector`, `Entity` or `Name`. A read as
another type, or of a key the blackboard lacks, answers nothing; such a write is refused. A key
is *set* when it holds something other than its type's zero, which is what observers ask.
Writes go straight to the component, so what one language writes the next reads the same step.
Keys flagged `replicated` reach clients as graph variables do.

```rust
let me = ctx.entity();
ctx.set_blackboard_float(me, "alarm", 0.75);
if ctx.blackboard_is_set(me, "target") { /* ... */ }
```

```cpp
set_blackboard_float(entity(), "alarm", 0.75f);
if (auto target = blackboard_entity(entity(), "target")) { /* ... */ }
```

## Perception

- **Sight**: a cone of `angle` degrees and `range` metres from the eye, and a ray on `layers`
  (all, when empty) that must reach the target before anything else. Targets are entities with
  `perceivable`, on a team the agent perceives (`teams`, or every team but its own).
- **Hearing**: a noise is heard within its loudness times the agent's `sensitivity`. A
  positional sound (`sound_play_at`) is a noise as loud as its `max_distance × volume`, from no
  one; `report_noise(position, loudness, instigator)` makes one from someone.
- **Damage**: `report_damage(victim, instigator, amount)` is felt by the victim.

What is sensed is remembered for `memory` seconds. The source the agent is most aware of (sensed
most recently, then damage over sight over hearing, then nearest) goes into `target_key`, and
where it was sensed into `location_key`; a noise from no one moves only `location_key`. The
lines of sight are cast in parallel, laid out and gathered in entity order, so the result is the
same at one thread and many.

Perception runs before the tick's physics step, so a wall spawned or streamed in since the last
step is not yet in the world the rays search; it blocks a sight line anyway (exactly, or by its
bounds for a mesh not built yet), so nothing is seen through it on its first tick.

## Environment queries

```ron
(
    generator: ring(around: agent, radius: 6.0, count: 16),
    tests: [
        (test: line_of_sight(from: key("target")), filter: Some((0.0, 0.0)), weight: 0.0),
        (test: distance(to: agent), weight: -1.0),
    ],
)
```

Generators: `ring(around, radius, count)`, `grid(around, half_extent, spacing)` and
`navmesh(around, radius, count)` (reachable points, each from its own seed). Tests:
`distance(to)`, `line_of_sight(from, height, layers)`, `path_length(from)` (unreachable points
are dropped) and `dot(from)`. A test's `filter` keeps points whose value is in the range; its
`weight` adds its value scaled to 0..1 (negative prefers low). Points come back best first, and
equal scores keep the order they were generated in, in every language.

```rust
if let Some(best) = ctx.env_query(me, "ai/cover.query.ron").and_then(|p| p.first().copied()) {
    ctx.set_blackboard_vector(me, "cover", best.position);
}
```

The graph nodes are under **AI** in the palette (`AI|Blackboard`, `AI|Behaviour`,
`AI|Perception`, `AI|Queries`); see the [ABI reference](reference/abi.md) for the calls.
