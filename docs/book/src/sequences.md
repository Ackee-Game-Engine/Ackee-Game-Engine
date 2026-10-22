# Sequences and montages

A door that swings when a switch is pulled, a light that flickers, a camera that sweeps over a
courtyard before the level starts, an attack played over a running walk: these are timelines,
and three kinds of asset hold them. All of them play on the fixed tick, so they do the same thing
on the same tick in C++, Rust and a graph, and in every replay.

## Property clips

A property clip (`*.propclip.ron`) keys fields of one entity and its children over time. A
track names its entity by child names from the clip's own (`"Hinge"`, `"Door/Hinge"`; empty is
the entity itself), a component and a field. Engine components are named as gameplay code names
them (`Transform`, `PointLight`, `Camera`), and a gameplay component by its type, so a clip can
turn a hinge, fade a lamp and count down a module's `fuse` field alike:

```ron
// clips/door.propclip.ron
(
    tracks: [
        (target: "Hinge", component: "Transform", field: "rotation", keys: [
            (time: 0.0, value: [0.0, 0.0, 0.0, 1.0], ease: Smooth),
            (time: 1.2, value: [0.0, 0.70710677, 0.0, 0.70710677]),
        ]),
        (target: "Lamp", component: "PointLight", field: "intensity", keys: [
            (time: 0.0, value: 0.0, ease: Step),
            (time: 0.2, value: 800.0),
        ]),
    ],
)
```

A key's `value` is written as a scene writes a property: a number, a list of numbers for a
vector, a colour or a quaternion, `true`/`false`, a string. `ease` is how it goes to the next
key: `Linear` (the default), `Step`, `Smooth`, or `Curve((keys: [...]))` from 0 to 1 over the
gap. Numbers and vectors blend in a line, quaternions along the sphere and integers round; a
bool, a string or an enum steps. `length` (0 for as long as the last key) and `looping` are the
clip's.

An entity plays one from the scene with `property_animation: Some((clip: "clips/door.propclip.ron"))`
(`playing`, `speed`), or from code:

```rust
ctx.play_property_clip(door, "clips/door.propclip.ron");
ctx.stop_property_clip(door);
```

A track whose component or field is not there -- a clip outlives the fields it was written
against -- is skipped with one warning, and the others play.

## Sequences

A sequence (`*.sequence.ron`) is a cutscene or a scripted moment over the whole scene. Its
entities are named by path from a top-level entity (`"Villa/Front door/Hinge"`), and it has a
track of each kind:

```ron
// cutscenes/intro.sequence.ron
(
    stop: Restore,
    properties: [
        (target: "Gate", component: "Transform", field: "translation", keys: [
            (time: 0.0, value: [0.0, 0.0, 0.0]), (time: 3.0, value: [0.0, 4.0, 0.0], ease: Smooth),
        ]),
    ],
    camera: [(time: 0.0, camera: "Crane"), (time: 2.5, camera: "Player camera", blend: 1.0)],
    animation: [(time: 0.5, target: "Guard", clip: "Salute", blend: 0.2)],
    audio: [(time: 0.0, sound: "sounds/gate.ogg")],
    particles: [(time: 2.9, target: "Gate/Dust", action: Burst(40))],
    events: [(time: 3.0, target: "Game", component: "Story", function: "intro_done")],
)
```

| Track | What it does |
|---|---|
| `properties` | Fields over time, transforms among them, as a property clip's tracks |
| `camera` | Cuts to a camera, or blends to it over `blend` seconds from wherever the frame was drawn from |
| `animation` | Starts a clip on a character's animator |
| `audio` | Plays a sound |
| `particles` | Bursts, starts or stops an emitter |
| `events` | Calls a function of a gameplay component -- Rust, C++ or a graph -- with `args` |

Every key that is a moment rather than a value happens once, on the fixed tick whose step
reaches its time, in the order of the tracks above and then of the keys in a track. `stop`
decides what a sequence leaves when it stops, at its end or part way: `Keep` everything as it
last set it, or `Restore` every field it keyed and every camera's state as they were before it
started.

```rust
let intro = ctx.play_sequence("cutscenes/intro.sequence.ron");
if let Some(intro) = intro && ctx.sequence_time(intro).is_none() { /* it has ended */ }
```

In a graph, **Play Sequence** waits until the sequence has ended (`Completed`) or fails if it does
not load; **Start Sequence** starts one without waiting and gives its handle.

An event's function can stop or ask after any playing sequence, its own included. Asked from
its own sequence's event, `sequence_time` is the time this tick moves the sequence to. A stop
takes effect at once -- `sequence_time` answers none from then on, and a sequence that stops
itself fires nothing keyed after that event -- and what it leaves (`Keep` or `Restore`) is put
in place at the end of that tick.

While a sequence plays, the game report a headless run writes carries its time and every number
its property tracks key, under `"sequences"` (`"cutscenes/opening.sequence.ron Sun
DirectionalLight.intensity": 0.35`), so two runs caught part way through a sequence compare by
what it was doing; outside a sequence the report has no such entry.

### The Sequencer

The editor's **Sequencer** tab shows a sequence's tracks on a timeline (double-click a
`.sequence.ron` in the Content panel, or **New Sequence** on a folder). Drag the playhead, or
play, to see the sequence in the scene view: what it keys is shown on the entities and put back
when you stop, and nothing is saved. Drag keys to move them, pick one to set its ease -- a curve
with the same widget the particle editor uses -- add a track for the selected entity's field, or
key it from what the scene shows now. Every change is an undo step.

### Rendering one

`ackee render` plays a sequence from the first frame instead of a replay, one PNG a frame, for
the sequence's length unless `--frames` says otherwise:

```sh
ackee render samples/villa_rust --sequence cutscenes/tour.sequence.ron --out frames --samples 8
```

## Montages

A montage plays a one-shot -- an attack, a reload, a wave -- into a named slot of a character's
animation graph, over whatever the graph is doing there, without owning its state machine. The
graph says where with a **Slot** node: the pose passed through, the slot's name, and the joint
the slot reaches down from (`Spine` for an upper body). What is under the slot runs as it always
does, so an attack on the upper body leaves the legs' walk exactly where it was.

```ron
// montages/combo.montage.ron
(
    clip: "Combo",
    sections: [(name: "Second", time: 0.6), (name: "Finish", time: 1.3)],
    blend_in: 0.1,
    blend_out: 0.2,
    speed: 1.0,
)
```

```rust
let combo = ctx.play_montage(me, "UpperBody", "montages/combo.montage.ron", None);
// ... on the next press, carry on into the second swing.
ctx.jump_montage(me, "UpperBody", "Second");
match ctx.montage_state(me, combo.unwrap()) {
    MontageState::Interrupted => { /* another montage cut it short */ }
    _ => {}
}
```

A montage named by a clip rather than a file plays that clip with the default blends. One played
into a slot that already has one interrupts it, and the first ends `Interrupted`; a stopped one
eases out and ends `Stopped`; one that plays to its end ends `Completed`. Its clip's events fire
as a clip's do. In a graph, **Play Montage** waits for the end and has an `interrupted` output.
A graph remembers how its last 64 montages ended; asked after an older one, it answers
`Unknown`. A graph whose file is reloaded starts again from nothing, and the montages it was playing end without a result.
