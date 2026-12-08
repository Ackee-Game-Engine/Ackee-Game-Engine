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

Since ABI 1.51 gameplay also holds and moves a playing sequence:

```rust
ctx.bind_sequence(intro, "Guard", guard);   // before its first tick: the track for "Guard" plays on `guard`
ctx.pause_sequence(intro, true);            // holds where it is; false goes on from there
ctx.seek_sequence(intro, 4.0);              // written at 4 s on its next tick, without the moments between
let close = ctx.play_shot("cutscenes/intro.sequence.ron", "Close"); // one shot alone, start to end
let fade = ctx.screen_fade();                // how far the frame is faded, 0 to 1
```

C++ has the same names. A binding names a path one of the sequence's tracks, cuts or keys uses,
or a path under one (`"Lamp/Shade"` with `"Lamp"` bound), and is refused once the sequence has
started. A seek makes only the moments exactly at the time sought; back to 0 fires the keys at 0
once. A shot plays from its start, firing what is keyed there, and stops at its end without
reaching the next shot's cut. Every handle works with every sequence call, whichever call
started it. Graphs have **Pause Sequence**, **Resume Sequence**, **Seek Sequence**, **Bind
Sequence**, the latent **Play Shot** (it waits for the shot to end), **Start Shot** and **Screen
Fade** under Sequences.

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

## Cinematics

Phase 81 adds what a cutscene or a trailer is cut from ([ADR 0118](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0118-cinematics.md)).

### Curves, shots, sub-sequences, fades and takes

```ron
// cutscenes/reveal.sequence.ron
(
    shots: [
        (name: "Approach", start: 0.0, end: 4.0, camera: "Dolly"),
        (name: "Reveal", start: 4.0, end: 7.0, camera: "Crane"),
    ],
    curves: [
        // A number keyed with tangents: Auto (smooth, no overshoot), Flat, Linear, Step, Free.
        (target: "Dolly", component: "CineCamera", field: "rail_position", curve: [
            (time: 0.0, value: 0.0, mode: Flat), (time: 4.0, value: 1.0, mode: Flat),
        ]),
        // One number of a vector (0 to 3), or a rotation's angle about X, Y or Z in degrees.
        (target: "Gate", component: "Transform", field: "rotation", channel: Some(1), curve: [
            (time: 4.0, value: 0.0), (time: 6.0, value: 95.0, mode: Linear),
        ]),
    ],
    subsequences: [(time: 4.0, sequence: "cutscenes/birds.sequence.ron", start: 1.0, length: 3.0)],
    fades: [(time: 0.0, to: 1.0), (time: 0.0, seconds: 1.0, to: 0.0), (time: 6.0, seconds: 1.0, to: 1.0)],
    takes: [(time: 4.5, target: "Guard", take: "takes/wave.take.ron")],
    captions: [(time: 4.2, speaker: Some("Guard"), text: "guard.halt", seconds: 2.0)],
)
```

| Track | What it does |
|---|---|
| `curves` | A number keyed with a curve and its tangents (Phase 80d's): a field, or one channel of it |
| `shots` | Named stretches, each cutting to its camera at its start; a movie render names them in its burn-ins and can render one alone |
| `subsequences` | A stretch of another sequence (`start`, `length`; 0 to its end) played from `time` |
| `fades` | The whole frame faded to `color` (black by default): each key from where the last left it to `to` over `seconds` |
| `takes` | A `*.take.ron` posing a character from `time` for its length, over what its animator does |

A sub-sequence is played into its parent when the parent starts: its keys move to where it is
placed, only the moments inside its stretch happen, and its tracks write only inside it. The
parent's keys come before a sub-sequence's on the same tick. Sub-sequences nest eight deep; one
inside itself is refused.

### The Sequencer

The Sequencer tab shows each kind on its own row. Curve tracks draw their curve faintly along
the row; pick one (its name or a key) to edit it in the curve editor the Animation tab's Pose
view uses -- drag keys in time and value, double-click to add, right-click to remove, and set
each key's tangent. **Curve** adds a curve track for the selected entity's field (with a
channel, one number of it). Shots, cuts, sub-sequences, fades, takes and captions are blocks
as long as they last: drag one to move it, pick one to edit its fields. **Shot**, **Fade in**,
**Fade out**, **Sub-sequence** and **Take** add one at the playhead. Scrubbing shows the
sequence as it plays, sub-sequences and curves included.

### Cinematic cameras

A `cine_camera` section rigs a camera as a film crew would:

```ron
(name: Some("Dolly"), camera: Some((physical: Some((focal_length: 50.0, aperture: 2.0)))),
 cine_camera: Some((
    rail: Some((points: [(-6.0, 1.6, 8.0), (0.0, 1.8, 9.0), (6.0, 1.6, 8.0)])),
    crane: Some((height: 1.2, arm: 2.5, lift: 10.0)),
    look_at: Some((target: "Hero", offset: (0.0, 1.6, 0.0), lag: 0.3)),
    focus: Some((target: "Hero", lag: 0.2)),
    shake: Some((duration: 0.0, frequency: 1.5, rotation: (0.3, 0.4, 0.1), seed: 3)),
 ))),
```

The rail is walked by distance, so `rail_position` keyed from 0 to 1 at an even rate moves the
camera at an even speed. A crane stands on the rail's point (or its `base`) and swings its arm
by `crane_yaw`, `crane_lift` and `crane_arm`. Look-at turns the camera toward its target with
lag; focus puts the lens's focus at the target's distance along the view (a physical camera's,
Phase 19, so depth of field follows the actor). The handheld shake is held for as long as the
rig runs, scaled by `shake_scale`. All six numbers are the `CineCamera` component's fields, so
sequences key them with property or curve tracks; lenses are the camera's own
(`Camera.focal_length`, `aperture`, `focus_distance`).

Gameplay drives a rig too (ABI 1.51): `ctx.set_cine_camera(camera, CineControl::Rail, 0.5)` and
`ctx.cine_camera(camera, CineControl::CraneYaw)` set and read the six controls (`Rail`,
`CraneYaw`, `CraneLift`, `CraneArm`, `FocusOffset`, `Shake`; `ACKEE_CINE_*`), and
`ctx.cine_look_at(camera, "Hero", lag)` and `ctx.cine_focus_on(camera, "Hero", offset, lag)`
retarget it by name (an empty name turns it off). The same in C++, and under Camera|Cinematic in
graphs.

### The movie render

```sh
ackee render samples/villa_rust --sequence cutscenes/reveal.sequence.ron --out frames \
    --samples 16 --exr half --passes depth,normals,motion,id --burn-in --fps 24
```

Each frame is the average of `--samples` real steps of the game, jittered inside their pixels:
that is the anti-aliasing and the motion blur. Beside each PNG, `--exr half` (or `float`) writes
an OpenEXR with the scene's linear light before the post chain (`R`, `G`, `B`, `A`), the
finished frame in linear light (`display.R`, `display.G`, `display.B`) and the passes asked
for, read at the shutter's centre: `Z` (metres along the view, always full float; 1e10 where
nothing was drawn), `normal.X/Y/Z` (world space; the G-buffer's in a deferred frame),
`motion.X/Y` (pixels over the frame, y down) and `id` (each object's id, the hash of its path;
`object_ids.json` names them). `--burn-in` draws the sequence's name, the shot, the lens, the
frame and the timecode into the PNGs. `--shot Reveal` renders one shot. The same sequence
renders to the same bytes every time, in the forward and the deferred pipeline alike.

Object ids are drawn for meshes on the vertex path on the Full tier; virtual geometry,
terrain, foliage, hair and particles are 0.

### The take recorder

```sh
ackee run --simulate --replay replays/chase.ron --record-take cutscenes/chase.sequence.ron \
    --take-targets Player,Drone
```

records a run into a sequence: every tick, where each target is (every named top-level entity
without `--take-targets`) and which camera shows the frame. Each transform that moved is keyed
on every tick, on the sequence's own clock, so the sequence plays the run back exactly wherever
nothing else moves those entities -- and a replay makes the run itself exact. Edit it in the
Sequencer like any other: add shots, cut it into a trailer, key a camera over it.

Gameplay records one as well, for a kill-cam or a photo mode (ABI 1.51):
`ctx.record_take(&["Player", "Drone"])` (an empty list: every named top-level entity) and
`ctx.stop_take("takes/run.sequence.ron")`, which writes it under the save directory. A start is
refused while any take records; a path that is not plain and relative, or does not end in
`.sequence.ron`, is refused and the take goes on recording. Graphs have **Record Take** and
**Stop Take** under Sequences|Takes.

### Captions on the timeline

Captions (Phase 59e) sit on their own row as blocks as long as they show. Add one at the
playhead with who speaks and the line (or its string key), drag it to retime it, pick it to
change the speaker, the line or its seconds. They show as gameplay's `caption_show` shows them,
so a cutscene's lines are captioned with its sounds, in the player's language.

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
