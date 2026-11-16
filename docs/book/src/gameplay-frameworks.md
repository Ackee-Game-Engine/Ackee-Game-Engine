# Gameplay frameworks

Phase 54 gives a game the pieces both of the engine's games had written for themselves: gameplay
tags, attributes and the effects that change them, data tables, input contexts, and smart
objects that tell AI how they are used. Phase 87 builds the rest of a game's rules from them:
[abilities](#abilities) whose costs and cooldowns are effects, [gameplay
cameras](#gameplay-cameras), a thin [match with players and possession](#game-rules-and-players)
that survives scene changes, and [typed saves](#typed-saves) with versions and migrations.
State graphs, the other half of Phase 87, are in [Behaviour trees and
perception](behaviour.md#state-graphs).

The rules live in one place (the `ackee_gameplay` crate) and every language reaches them through
the scripting API (ABI 1.37), so a Rust module, a C++ module and a graph read the same numbers.

## Gameplay tags

A tag is a dotted name: `Status.Burning`, `Weapon.Rifle`, `Interaction.Sit`. Asking whether an
entity has a tag also matches tags under it, so `Status` matches `Status.Burning`.

A project declares its tags in `tags.ron` under the asset directory:

```ron
(
    tags: ["Status.Burning", "Status.Hasted", "Weapon.Rifle", "Furniture.Chair", "Interaction.Sit"],
    descriptions: { "Status.Burning": "On fire: takes damage over time." },
)
```

Declaring a tag declares its parents. Without the file every tag is allowed; with it, a tag the
file does not declare is logged where it is used (an entity's section, an effect, a smart
object, a call from gameplay).

An entity's own tags are a scene section, saved with the game:

```ron
(name: "Crate", tags: Some(["Destructible", "Material.Wood"]), ...)
```

An entity also carries the tags its effects grant, for as long as they last. Gameplay asks:

```rust
ctx.add_tag(me, "Status.Burning");
if ctx.has_tag(target, "Status") { /* burning, slowed, stunned... */ }
```

```cpp
add_tag(me, "Status.Burning");
if (has_tag(target, "Status")) { /* ... */ }
```

A **tag query** is the filter smart objects, scatter layers, behaviour trees and weather take.
Written as text, as the SDKs pass it and as files write it: tags separated by commas, each
required, `?` before one of several, `!` before one that must be absent —
`"Interaction.Sit, ?Furniture.Chair, ?Furniture.Bench, !Status.Broken"`.

### Tags as filters

- **Scatter layers** keep a point only where the tags of the areas it falls in match their
  `tags`. A scatter file lists tagged `areas` (a `Circle(radius)` or a turned `Box`, in the
  terrain's metres), and *Keep clear of the scene* (or `ackee terrain obstacles`) fills them
  from the scene's tagged trigger volumes:

  ```ron
  layers: [
      (name: "pines", place: Tree(0), radius: 4.0, tags: "!Area.Village"),
      (name: "reeds", place: Prefab("prefabs/reed.prefab.ron"), radius: 1.5, tags: "Ground.Wet"),
  ],
  areas: [
      (at: (48.0, 48.0), shape: Circle(20.0), tags: ["Area.Village"]),
      (at: (130.0, 40.0), shape: Box(half_extents: (20.0, 10.0), yaw: 0.0), tags: ["Ground.Wet.Marsh"]),
  ],
  ```

  Ground in no area has no tags, so a layer that asks for a tag grows only inside areas that
  have it.
- **Behaviour trees** gate a node on the agent's tags or its target's:
  `tags(of: key("target"), query: "Prey, !Status.Dead", aborts: both)` (see
  [behaviour trees](behaviour.md)).
- **Weather volumes** can be felt only by some: `affects: "Faction.Undead"` (see
  [weather over the world](weather-map.md)), and the weather's `tracks` says who leaves
  footprints.

## Attributes

An attribute is a number an entity has — health, stamina, speed — with a base and bounds:

```ron
attributes: Some({
    "health": (base: 100.0, min: 0.0, max: 100.0),
    "speed": (base: 5.0),
}),
```

Its **value** is its base with the modifiers effects lay over it, in a fixed order: the base,
plus every `Add`, times every `Multiply` — unless an `Override` applies, in which case the
override with the highest priority (the latest of equals) is the value — clamped to the bounds.
Sums and products are taken in the order the modifiers landed, so the result is the same bit for
bit in every language, and every language reads it from the engine.

```rust
let health = ctx.attribute(me, "health");        // the value now
let base = ctx.attribute_base(me, "health");     // before modifiers
ctx.set_attribute_base(me, "health", 50.0);      // within its bounds
```

A save writes each attribute's base.

## Effects

An effect is an asset, `*.effect.ron`, that changes attributes and grants tags:

```ron
// effects/burn.effect.ron: five damage a second for three seconds.
(
    duration: Timed(3.0),
    period: Some(1.0),
    modifiers: [(attribute: "health", value: -5.0)],
    tags: ["Status.Burning"],
    stacking: Refresh,
)
```

- `duration`: `Instant` changes the bases at once (an `Add` of −40 health is 40 damage) and is
  gone; `Timed(seconds)` holds its modifiers that long; `Permanent` until it is taken away.
- `period`: a timed or permanent effect with a period applies its modifiers to the bases every
  period instead of holding them — damage over time.
- `stacking`: `Independent` (each application its own), `Refresh` (one, restarted), or
  `Stack(max: n)` (one whose modifiers count up to `n` times).
- `modifiers`: `op` is `Add` (the default), `Multiply` or `Override` (with a `priority`).

```rust
let id = ctx.apply_effect(target, "effects/burn.effect.ron", false);
ctx.remove_effect(target, id.unwrap());
```

Effects run down on the fixed step, in entity order, so they are the same on every machine and
in every replay.

### Prediction

A client may apply an effect it expects the server to apply — its own shot's damage — as
**predicted**. In networked play the engine settles it as it corrects movement: the effect
remembers the tick it was predicted at, and when the server's state for that tick arrives it is
confirmed if the state agrees, or taken away with what it did to bases undone (and the ticks
since played again) if it does not. On an entity the client does not predict, the server's
attributes for that tick answer it, and hits predicted since are shown over them until their
own answer comes. `settle_effect(target, id, accepted)` is still there for a game that settles
its own predictions.

### Amounts worked out by the game

An effect's numbers are in its asset, but a modifier may take its amount from an attribute of the
target, read as the effect lands (`magnitude`). A game sets a meta attribute and applies one
effect for every hit:

```ron
// effects/hit.effect.ron
(
    duration: Instant,
    modifiers: [(attribute: "health", value: -1.0, magnitude: Some("incoming_damage"))],
)
```

```rust
ctx.set_attribute_base(target, "incoming_damage", damage_after_armour);
ctx.apply_effect(target, "effects/hit.effect.ron", false);
```

Breachline's hits and medkits are effects like these.

## Data tables

A data table is a typed, cooked asset, `*.table.ron`: columns with types, and rows of cells
keyed by name.

```ron
(
    row_type: Some("game.Weapon"),
    columns: [
        (name: "damage", type: Float),
        (name: "rounds", type: Int),
        (name: "automatic", type: Bool),
        (name: "label", type: Text),
        (name: "model", type: Asset),
    ],
    rows: [
        ("rifle", [Float(12.5), Int(30), Bool(true), Text("Rifle"), Text("models/rifle.glb")]),
        ("pistol", [Float(6.0), Int(12), Bool(false), Text("Pistol"), Text("models/pistol.glb")]),
    ],
)
```

A table converts to and from CSV (a header of `key` and the column names, a line a row) without
losing anything: floats are written in their shortest round-tripping form and text is quoted
where it must be. The cook checks every table — columns named once, keys unique, a cell of the
right type for every column, asset cells that exist — and an error names the line and the
column, counting a CSV's header as line 1.

`row_type` names the reflected struct a row is (a component type, or a struct one of the
module's components holds). The cook cannot see modules, so the first time gameplay reads a
table the engine checks its columns against that struct's fields: a column that is not a field,
a field without a column, or a type that differs is an error in the Problems panel, once. The
table is still read by its columns. MCP's `gameplay.table` reports the same.

```rust
let damage = ctx.table_cell("tables/weapons.table.ron", "rifle", "damage")
    .and_then(|c| c.as_f64());
for key in ctx.table_rows("tables/weapons.table.ron") { /* ... */ }
```

## Input contexts

An input map's `contexts` are sets of actions and axes that stack by priority — on foot, in a
vehicle, in a menu:

```ron
(
    actions: { "Jump": [Key(Space), PadButton(South)] },
    contexts: {
        "OnFoot": (
            active: true,
            actions: {
                "Interact": (bindings: [Key(KeyF)], trigger: Hold(seconds: 0.5)),
                "Dodge": (bindings: [Key(KeyQ)], trigger: DoubleTap(within: 0.3)),
            },
            vectors: {
                "Move": (
                    x: (negative: [Key(KeyA)], positive: [Key(KeyD)], analog: [(axis: LeftStickX)]),
                    y: (negative: [Key(KeyS)], positive: [Key(KeyW)], analog: [(axis: LeftStickY)]),
                    modifiers: [DeadZone(lower: 0.15)],
                ),
            },
        ),
        "Vehicle": (priority: 10, axes: { "Throttle": (binding: (positive: [Key(KeyW)])) }),
        "Menu": (priority: 100, blocks_lower: true, actions: { "Back": (bindings: [Key(Escape)]) }),
    },
)
```

Asking for an action walks the active contexts from the highest priority down (the latest
pushed of equals): the first that declares it answers. A context that `blocks_lower` hides
everything beneath it, the map's own actions included. A map without contexts reads exactly as
it always has.

```rust
ctx.push_input_context("Vehicle");
let steer = ctx.input_vector("Steer");
ctx.pop_input_context("Vehicle");
```

**Triggers** turn a binding into an action: `Down` (the default: held, and pressed on the frame
it goes down), `Hold(seconds)`, `Tap(max_seconds)`, `DoubleTap(within)`, `Chord(with: "Shift")`
(only while another action is held) and `Combo(steps: [...], within)` (other actions pressed in
order). Triggers keep time, on the real frame time, and a replay plays them on the frames they
fired live.

**Modifiers** shape an axis or a vector, in order: `DeadZone(lower, upper)` (radial for a
vector), `Invert`, `InvertX`, `InvertY`, `Swizzle` (swap a vector's x and y), `Scale(s)` and
`Curve(power)`.

### Rebinding

A player's own bindings are kept beside their settings, in `bindings.ron` (player 1's in
`bindings.1.ron`), keyed by `action` for the map's own and `context/action` for a context's. They
load at start and save when they change. An options screen asks for the next key:

```rust
// On the frame the player presses the new key:
ctx.rebind_action("OnFoot", "Interact");
// And to undo it:
ctx.reset_binding("OnFoot", "Interact");
```

A recording made with `--record` carries the bindings in force (format 4), and a replay puts
them in force, so it presses what the player pressed.

## Smart objects

A smart object is something in the world — a chair, a door, a cover point — that advertises how
it is used, in slots:

```ron
smart_object: Some((
    tags: ["Furniture.Bench"],
    slots: [
        (name: "left", offset: (-0.5, 0.0, 0.4), yaw: 180.0, tags: ["Interaction.Sit"], animation: Some("sit")),
        (name: "right", offset: (0.5, 0.0, 0.4), yaw: 180.0, tags: ["Interaction.Sit"], animation: Some("sit")),
    ],
)),
```

A behaviour graph or the player's interaction code finds free slots by tag query near a point
(nearest first, with where the user stands and which way they face), claims one, walks there,
plays the animation or runs the task, and releases it. A claim is what keeps two agents off one
chair; a slot whose user despawns is freed on the next fixed step.

```rust
if let Some(slot) = ctx.find_smart_slots("Interaction.Sit, !Status.Broken", here, 10.0).first() {
    if ctx.claim_slot(slot.object, slot.slot, me) { /* walk to slot.position */ }
}
```

## Abilities

An ability (`*.ability.ron`, Phase 87b) is what an entity *does* — a dash, a heal, a grenade —
built from effects, tags and tasks:

```ron
(
    tags: ["Ability.Dash"],
    cost: Some("effects/dash_cost.effect.ron"),          // instant: stamina -30
    cooldown: Some("effects/dash_cooldown.effect.ron"),  // timed, grants Cooldown.Dash
    required: "Status.Grounded, !Status.Rooted",
    blocked: ["Status.Stunned"],
    active_tags: ["State.Dashing"],
    cancels: ["Ability.Reload"],
    tasks: [ApplyEffect("effects/haste.effect.ron"), Cue("Cue.Dash.Trail"), Wait(0.25)],
    cues: [(cue: "Cue.Dash.Start", sound: Some("sounds/dash.ogg")), (cue: "Cue.Dash.End", on: End)],
)
```

An entity is granted abilities by its scene (`abilities: Some(["abilities/dash.ability.ron"])`)
or by gameplay, and activates one by name. Activation is refused while it runs, while the owner's
tags do not match `required` or carry a `blocked` tag, while its cooldown effect is in force (or
its tags are on the owner), and when the cost would take a base below zero. Activating it ends
running abilities carrying a tag in its `cancels`, fires its activation cues, pays the cost and
starts the cooldown (or does so at a `Commit` task), and runs its tasks in order: `Wait`,
`WaitEvent(event, timeout)` (a gameplay event sent to the owner; the timeout fails it),
`ApplyEffect`, `Cue`, `Commit` and `External(name)` (gameplay finishes it). It ends after the
last, firing its end cues; `active_tags` are the owner's while it runs.

**Prediction.** A client may activate an ability as a prediction. Its cost and cooldown are
predicted effects, settled as [effects are](#prediction); the activation is settled with them:
kept when the server's state agrees, rolled back when it does not — no activation, its serial
given back, no end cues. Cues carry the ability, the activation's serial and the cue, and the
server's activation counts replicate, so the copy of a cue a client predicted and the server's
announcement of the same activation play once.

A behaviour tree runs an ability as a task: `task(ability("abilities/dash.ability.ron"))`.

From gameplay (ABI 1.51, `has_game_rules()`), an ability is named by its file:

```rust
const DASH: &str = "abilities/dash.ability.ron";
ctx.grant_ability(me, DASH);
match ctx.activate_ability(me, DASH, !ctx.net_is_server()) {
    Ok(_activation) => {}
    Err(ackee::AbilityBlocked::OnCooldown) => { /* grey the button */ }
    Err(_) => {}
}
while let Some(cue) = ctx.next_ability_cue(me) {
    // cue.ability, cue.cue ("Cue.Dash.Trail"), cue.predicted
}
```

C++ has the same names; `activate_ability` returns an `AbilityActivation` (`id`, `blocked`).
`cancel_ability`, `ability_active`, `revoke_ability`, `send_ability_event` (for a `WaitEvent`
task) and `finish_ability_task` (an `External` task, succeeded or not) do the rest. A predicted
activation (the third argument) is the engine's own prediction, settled as above. Each entity
reads the cue log from its own place, once, oldest first. Graphs have the same under
Gameplay|Abilities, **Take Ability Cue** among them.

## Gameplay cameras

A `camera_rig` section (Phase 87c) on a camera entity drives it from the fixed step, after the
physics, following its `target` (a scene id; left out, the pawn player 0 possesses):

```ron
camera_rig: Some((rig: Some((
    mode: SpringArm(length: 5.0, pivot: 1.6, shoulder: 0.5, radius: 0.2, lag: 0.3),
    fov: 70.0,
    look_axes: Some(("LookX", "LookY")),
    turn_speed: 120.0,
    pitch_limits: (-70.0, 60.0),
)))),
```

| Mode | Places the camera |
| --- | --- |
| `FirstPerson(eye)` | At the target's eye, turned by the look axes |
| `Follow(offset, look_height, lag)` | At an offset in the target's frame, looking at a point above it, catching up with lag |
| `Orbit(distance, height, speed)` | Round the target, turning `speed` degrees a second |
| `SpringArm(length, pivot, shoulder, radius, lag, min_length)` | Back along the view from a pivot; a sphere cast shortens the arm at once against what it meets, and it grows back with lag |

A rig can also be a file (`asset: Some("cameras/third_person.camera.ron")`). With a director
(`set_view_target(camera, rig, seconds, curve)`), a camera shows another rig's view, blended
from what it showed (`Linear`, `EaseInOut`, `EaseOut`), with **shakes** (offsets from seeded
noise, faded out at the end) and **modifiers** (a field-of-view kick and an offset, blended in
and out) laid over it. Nothing reads a clock or a random number, so a replay moves the camera the
same, bit for bit.

From gameplay (ABI 1.51): `ctx.set_view_target(camera, rig, 0.5, CameraBlend::EaseInOut)`,
`ctx.shake_camera(&CameraShake { duration: 0.4, ..Default::default() }, 1.0)`, `ctx.add_camera_modifier(&modifier)`
(its id, for `remove_camera_modifier`) and `ctx.turn_camera_rig(rig, yaw, pitch)`, the same in
C++ and under Camera in graphs. The first view target starts the director; a shake or modifier
before it answers false.

## Game rules and players

A scene's environment names a match (`rules: Some("arena.rules.ron")`, Phase 87d):

```ron
(min_players: 2, warmup: 5.0, time_limit: Some(600.0), score_limit: Some(25),
 respawn_delay: 3.0, kill_score: 1, teams: ["Red", "Blue"], pawn: Some("prefabs/soldier.ron"))
```

Players join (onto the team with fewest players), score, are killed (a point to the killer unless
a teammate, the victim's pawn let go) and respawn after the delay — with `pawn`, the engine
spawns the prefab at the next player start (an entity tagged `Rules.PlayerStart`) and the player
possesses it. The match waits for enough players, warms up, plays to its limits and ends with a
winner or a draw, raising events gameplay reads. A `pawn: Some((player: 0))` section is the pawn
a player possesses when the scene comes in.

**Across scene changes** the match, its players and gameplay's persistent values
(`persist(world, "keys_found", PersistentValue::Int(2))`) go on: a scene change clears the
scene's entities and globals, not these, and the new scene's pawn sections give the players their
pawns again.

A game's own typed state lives in a **persistent module resource**: `#[resource(persistent)]`
in Rust, `ACKEE_RESOURCE_PERSISTENT` in C++ (see [Data and systems](data-and-systems.md#resources)).
A scene change resets every other module resource to its defaults, as it clears the globals, and
leaves a persistent one as it was; a later scene's `resources` map does not overwrite it, and a
save sets it like everything else. The named values are a convenience over it: a name that is
a resource's field, `Resource.field` or `module.Resource.field`, reads and writes that field
(`persist(world, "Totals.best", PersistentValue::Int(7))`), and any other name is kept by the
engine as before. A resource's field cannot be forgotten.

From gameplay (ABI 1.51): `ctx.join_match(name)` (the player's id), `ctx.match_player(id)` (its
name, team, score, kills, deaths, whether it is alive and when it respawns), `ctx.add_score(id,
points)`, `ctx.player_killed(victim, Some(killer))`, `ctx.match_phase()` (`MatchPhase::Waiting`,
`Warmup`, `Playing`, `Ended`), `ctx.possess(id, pawn)`, `ctx.pawn_of(id)`, and
`ctx.persist("keys_found", &PersistValue::Int(2))`, `ctx.persisted(name)` and
`ctx.forget_persisted(name)`. C++ has the same names (`PersistValue` a `std::variant`), graphs
the nodes under Game|Rules. Starting a match and reading its events and winner are still the
engine's.

## Typed saves

A scene save (`save_slot`) writes the whole world. A **record** (Phase 87e) is a typed structure
with a kind and a version — a campaign's progress, unlocks, a profile:

```rust
#[derive(Serialize, Deserialize)]
struct Progress { coins: i32, visited: Vec<String>, level: u32 }

impl SaveRecord for Progress {
    const KIND: &'static str = "progress";
    const VERSION: u32 = 2;
    fn migrate(from: u32, value: ron::Value) -> Result<ron::Value, String> {
        // 1 -> 2: `gold` became `coins`, and `level` is new.
    }
}

typed_saves::save_record(world, "campaign", &progress)?;   // written on the save worker
let (progress, written_at) = typed_saves::load_record::<Progress>(world, "campaign")?;
```

A record is written as a save slot is — beside itself, renamed over the old one, which becomes
`.bak`, and read back — with a header naming its kind, version and checksum. Reading one runs the
migrations from its version up to the code's, one version at a time; one written by a newer game
is refused. The record is copied as it is on the calling thread and written on a worker, byte for
byte what an inline write writes, and once written it goes to the store's cloud storage like a
scene save, and comes back on a machine that lacks it. A `*.schema.ron` (typed fields, defaults,
and `Rename`, `Add`, `Remove` and `Scale` migration steps) describes a record as data, which is
how C++, Rust modules and graphs reach records (ABI 1.51):

```rust
use ackee::RecordValue;
ctx.save_record("saves/progress.schema.ron", "slot1", &[
    ("level", RecordValue::Int(3)),
    ("name", RecordValue::Text("Ada".into())),
]);
if let Some(record) = ctx.load_record("saves/progress.schema.ron", "slot1") {
    let level = record.get("level");
}
```

C++ takes a span or an initializer list of `{name, value}`; graphs have **Save Record** and
**Load Record** under Game|Saves, each value as text read by its field's type. A load waits for
a write still on the worker, so it reads what was just saved; the fields come back in the
schema's order, migrated.

## Graph nodes

Every call is a graph node: `Gameplay|Tags`, `Gameplay|Attributes`, `Gameplay|Effects`,
`Gameplay|Tables`, `Gameplay|Smart Objects` and `Input|Contexts`. Phase 87's are
`Gameplay|Abilities`, `Camera`, `Game|Rules`, `Game|Saves` and `Behaviour|States` (ABI 1.51).
