# Faces and capture

A face is fifty-two numbers. The engine's facial vocabulary is the ARKit blendshape names —
`jawOpen`, `mouthSmileLeft`, `browInnerUp` and forty-nine others — and everything that moves a
face, whether it is a recorded performance, a lip-sync pass or a line of gameplay code, writes
weights against those names.

They were chosen because they are what the free tools already emit, and because **they are names
in a public specification rather than software**: adopting them ties the engine to no vendor, no
runtime and no licence. A character whose morph targets carry those names can play any
performance; one whose targets are called something else is introduced to them with a face map.

Names are matched after folding — lower case, with `_`, `-`, `.` and spaces removed — so `Jaw_Open`,
`jawOpen` and `JAW OPEN` are all `jawOpen`. Nothing further is guessed: `mouthSmile_L` is not
`mouthSmileLeft`, and either gets renamed or gets a mapping.

## The three capture routes

Every route writes the same CSV: a `time` column, a column per ARKit shape, and nine optional
rotation columns for the head and the two eyes in radians. The engine cannot tell them apart,
which is the point — a tool that stops being free, or stops being maintained, or wants a phone you
do not own, is replaced by another one that writes the same columns, and nothing downstream
changes. The contract is [Face capture files](reference/face-capture.md).

| | MediaPipe (`tools/face_capture/face_capture.py`) | Live Link Face | Any other ARKit CSV |
|---|---|---|---|
| Needs | A webcam or a video file, and Python | A recent iPhone | Whatever wrote it |
| Licence | Apache-2.0 libraries and a model you download | Free of charge, **proprietary**, Apple hardware | Theirs |
| Shapes | 51 — no `tongueOut` | All 52 | Usually all 52 |
| Head pose | Fitted from the image; drifts at large angles | From ARKit's tracker; better | Theirs |
| Deterministic | From a video file, yes | No | — |

The engine is tested against the MediaPipe route, because it is the one every contributor can run.
Live Link Face is better if you have the phone, and **nothing in the engine depends on it**: the
engine reads the CSV it writes, and would read that CSV if the app disappeared tomorrow. None of
the three is privileged in the loader.

### Running the MediaPipe tool

Nothing ships with the engine. Two packages and one model file are yours to fetch, once:

```sh
pip install mediapipe opencv-python
```

and `face_landmarker.task` from the MediaPipe Face Landmarker model page, the bundle with
blendshapes and the facial transformation matrix. Then:

```sh
python tools/face_capture/face_capture.py \
    --model face_landmarker.task --video clip.mp4 --out take01.csv
```

`--camera 0` captures live instead, `--preview` shows the frames as they go by (`q` or escape
stops and writes what it has), `--max-seconds` caps the take, and `--fps` says what rate a video
really is where the file does not report one. Two flags matter for how the take looks:

- `--smooth 0.0..1.0` is a one-pole low-pass over the weights and the angles, quoted as the share
  of the old value kept every sixtieth of a second and scaled to the real frame interval. Per-frame
  estimates always jitter; 0.5 takes it off without lag you can see.
- `--mirror` for a selfie-mirrored source: it swaps each `…Left` column with its `…Right` partner
  and flips the yaw and the roll, which are the two angles a reflection changes.

A capture from a **video file** is deterministic: timestamps come from the frame index and the
file's frame rate, never from a clock, and every number is written with six decimals and `\n` line
endings, so two captures of one file are byte-identical and a take is reviewable in a diff. A
camera cannot promise that.

The script itself is the engine's, under the Ackee Engine License like the rest of the repository. MediaPipe and
OpenCV are Apache-2.0 and are imported at run time on your machine; the repository ships no code
and no model of theirs, so there is nothing of theirs to redistribute and nothing reaches a
packaged game. `cargo build` never sees the directory and `ackee cook` never runs it.

## From a CSV to a clip

```sh
ackee facecap take01.csv
```

writes **`take01.facecap.ron`** beside the CSV (`--out` puts it elsewhere), and prints how many
frames it wrote and how long they last, which of the fifty-two shapes actually move, and whether
head and eye rotation was captured.

The clip is resampled to 60 frames a second. Weights are quantised to 8 bits and run-length coded
as base64, so the fifty shapes a take never touches cost an empty string apiece and a minute of
face is a few tens of kilobytes of text. Rotations are stored as `i16` hundredths of a degree.
Saving a clip that was loaded gives the same text back, so a clip in version control does not
churn.

Times come from a `Timecode`, `time`, `seconds`, `timestamp_ms` or `frame` column; a file with
none of them is read as rows `--rate` apart (60 by default).

**Radians or degrees is a guess, and a good one.** The columns are specified as radians, which is
what ARKit reports, but capture apps disagree. So `ackee facecap` scans every rotation cell of
every row first, and if any of them passes a full turn it reads the **whole file** as degrees — a
head cannot turn six radians. It is a heuristic: the one input it gets wrong is a file in radians
with a legitimate angle above 6.28, which would be a head that had spun round. If a performance
looks deranged, that is the first thing to check.

## Lip sync

```sh
ackee lipsync line042.wav
```

runs [Rhubarb Lip Sync](https://github.com/DanielSWolf/rhubarb-lip-sync) as
`rhubarb -f tsv -q <wav>` and turns the mouth cues it prints into a `*.facecap.ron`, holding each
shape until the next and cross-fading into it over `--blend` seconds (0.06 by default, which reads
as speech where zero pops). Rhubarb's nine shapes — `A` to `H`, and `X` for rest — are the classic
animation mouth chart, and each maps to a handful of ARKit weights: `A` closes the lips for P, B
and M; `D` is the wide open one; `F` is the pucker; `G` puts the teeth on the lip for F and V.

The performance lasts as long as the audio, not as long as the last cue: the length comes from the
WAV's own header, so a character's mouth does not stop three words before the line ends.

**Rhubarb is not bundled and not downloaded.** It is MIT licensed, which means it *could* be, and
that is not the same as it being ours to ship — an engine that quietly pulls a binary off the
internet during a build is a supply chain nobody asked for. Install it yourself and put it on
`PATH`, or pass `--rhubarb <path>`, or set the `RHUBARB` environment variable; the command looks
in that order and, finding nothing, says all of this. `--cues <file.tsv>` converts cues that
already exist and runs nothing, which is how the command works on a machine without Rhubarb and
how it is tested.

## Playing a performance

A character with a `face:` section gets a face:

```ron
// characters/guard.character.ron
(
    model: "models/guard.glb",
    face: Some((map: Some("guard.facemap.ron"), jaw: Some("jaw"),
                left_eye: Some("leftEye"), right_eye: Some("rightEye"))),
)
```

`jaw`, `left_eye` and `right_eye` name joints of the skeleton, and may be left out for a rig that
does those with shapes alone. `map` is a `*.facemap.ron`, and is left out for a character whose
morph targets already carry the ARKit names. A character with a rig or an animation graph gets a
face without asking; naming a `face:` section is how a character with neither asks for one.

```rust
// Rust
let me = ctx.entity();
ctx.play_face_performance(me, "voice/line042.facecap.ron", false);
// ... and when the conversation ends
ctx.stop_face(me);
```

```cpp
// C++
const ackee::Entity me = entity();
play_face_performance(me, "voice/line042.facecap.ron", false);
// ... and when the conversation ends
stop_face(me);
```

The path is relative to the asset directory. A performance plays from its start, at the fixed
step; the last argument loops it. Stopping falls back to blinking. A file that will not load is
logged and the face keeps doing what it was doing.

The face is a **layer after the animation graph**, not a node inside it. It runs each fixed step
after the graphs and before the rigs, and it writes, in this order:

1. the performance's weights (or a blink, when nothing is playing) through the face map into the
   entity's morph weights, over whatever the graph put there;
2. the manual weights gameplay has set, over those;
3. the head and eye rotations the performance carries, **layered onto** the pose the graph
   produced rather than replacing it — so a character nodding while it talks keeps both.

A performance is a recording of a person, not one input among several, which is why it wins over
the graph for the shapes it drives. It is also why it is not a pose node: a cross-fade between two
states inside the blend tree would cross-fade the speech as well.

The jaw joint follows `jawOpen` rather than a recorded rotation, because a capture gives the shape
and a rig whose jaw is a joint has to be told to open it.

## Face maps

If the character's morph targets carry the ARKit names — after folding, so `Jaw_Open` counts —
there is nothing to configure. Otherwise, or if the rig has no key for some of the fifty-two, or
if its smile is twice as strong as ARKit's, it gets a `*.facemap.ron`:

```ron
// guard.facemap.ron
(
    shapes: {
        // One ARKit shape driving one target through a reduced range.
        "mouthSmileLeft": [(target: "SmileL", from: 0.0, to: 0.5)],
        // One shape driving two targets: this rig's smile is a mouth and a cheek.
        "mouthSmileRight": [
            (target: "SmileR", to: 0.5),
            (target: "CheekR", to: 0.3),
        ],
        // A calibration curve where a straight line is not close enough.
        "jawOpen": [(target: "JawDrop", curve: [(0.0, 0.0), (0.3, 0.05), (0.7, 0.6), (1.0, 1.0)])],
    },
)
```

`from` and `to` are the target's weight for ARKit weights 0 and 1, linear between them; `curve`
replaces both with sorted `(ARKit weight, target weight)` points, interpolated linearly. A shape
the map does not mention drives the morph target of its own name, if the model has one. A key that
is not one of the fifty-two is an error naming it.

Three properties are worth knowing:

- **Several shapes may feed one target and they add up**, because two ARKit shapes really can be
  two halves of one rig's control.
- **One shape may feed several targets**, because one rig's smile is two.
- **A target nothing drives is left alone.** A body shape set in the character creator survives a
  performance playing over the face.

`ackee import` lists the ARKit shapes a character answers to and the ones it does not, which is
the quickest way to find out why a take plays with a dead upper lip.

## Holding a shape by hand

```rust
// Rust
ctx.set_face_weight(me, "browInnerUp", worry);
ctx.set_face_weight(me, "browInnerUp", -1.0); // release it
```

```cpp
// C++
set_face_weight(me, "browInnerUp", worry);
set_face_weight(me, "browInnerUp", -1.0f); // release it
```

A manual weight is written after the performance every step, so it holds over a clip and over a
take. A negative weight gives the shape back. The name must be one of the fifty-two; for a body
slider or any other target, use `set_morph_weight` (see [Characters](characters.md#morph-weights)),
which writes straight into the entity's weights.

## Blinking and looking

With nothing playing, a face blinks by itself. The gaps are between two and six seconds, a blink
takes 0.12 s, and the whole sequence is a pure function of a per-entity seed taken from the
entity's scene id: two runs of a scene blink identically, two characters in a crowd do not blink
together, and the cost is the same every tick, which is what a replay needs.

A performance carries eye rotations, and a **rig** has `left_eye` and `right_eye` look-at chains
(see [Rigs and IK](rigs-and-ik.md)). The rigs run after the face, so a gameplay look-at has the
last word:

```rust
// Rust
if let Some(player) = ctx.find_entity("Player") {
    let eyes = ctx.transform_of(player).unwrap_or_default().translation + Vec3::new(0.0, 1.6, 0.0);
    ctx.look_at(me, "left_eye", eyes, 1.0);
    ctx.look_at(me, "right_eye", eyes, 1.0);
}
```

```cpp
// C++
if (const auto player = find_entity("Player")) {
    const ackee::Vec3 eyes = get_transform(*player).value_or(ackee::Transform{}).translation
                             + ackee::Vec3{0.0f, 1.6f, 0.0f};
    look_at(me, "left_eye", eyes, 1.0f);
    look_at(me, "right_eye", eyes, 1.0f);
}
```

The eight `eyeLook*` ARKit shapes are there and a character generated by the creator leaves them
empty, because its eyes turn on their own joints and a shape duplicating that would fight it. A
rig that does its eyes with shapes instead maps them in its `*.facemap.ron` as usual.

## Networking

A face replicates as fifty-two weights at **six bits each**, refreshed fifteen times a second —
thirty-nine bytes a refresh, about six hundred bytes a second for a character that is talking. A
face is a slow thing beside a body: at fifteen a word still lands on the right frame.

The server snaps its own weights onto the six-bit grid and holds them between refreshes, so what a
client is shown is exactly what the server is showing rather than a rounding of it. A client that
is being sent weights stops evaluating its own performance and its own blinking and shows what it
is told, because a client playing its own take would not be showing the face the server is talking
with.

Everything else about it follows [Networking](networking.md): play performances on the server, and
a client's own `play_face_performance` changes only its copy.

## When a performance looks wrong

| | |
|---|---|
| The head is mirrored, or the smirk is on the wrong side | The source was selfie-mirrored; re-capture with `--mirror` |
| The head spins wildly | Degrees in a radians column, or a rotation triple with one column missing, which reads as no rotation at all |
| The face jitters | Per-frame estimates always do; capture again with `--smooth 0.5` |
| The mouth moves and nothing else does | The character has targets for the mouth and none for the brows and eyes; check `ackee import` before suspecting the take |
| The tongue never moves | MediaPipe has no `tongueOut`; the column is there and it is zero |

More of this, and the exact column contract, is in
[Face capture files](reference/face-capture.md).
