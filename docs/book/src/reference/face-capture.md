# Face capture files

A facial performance reaches the engine as a **CSV**: one row per captured
frame, a time column in seconds, and a column for each of the 52 ARKit
blendshapes. Every capture route writes that file and the engine cannot tell
them apart, which is the point. A tool that stops being free, or stops being
maintained, or asks for a phone you do not own, is replaced by another one that
writes the same columns, and nothing downstream changes.

This page is the contract. It is what `FacePerformance::from_csv` in
`ackee_anim` is written from, and what
[`tools/face_capture/face_capture.py`](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/tree/main/tools/face_capture)
is written to.

## The columns

```
time,browDownLeft,browDownRight,browInnerUp,…,noseSneerRight,tongueOut,
HeadYaw,HeadPitch,HeadRoll,
LeftEyeYaw,LeftEyePitch,LeftEyeRoll,
RightEyeYaw,RightEyePitch,RightEyeRoll
```

- **A header row is required.** Columns are found by name, never by position, so
  a file may carry extra columns the engine ignores and may leave out any it
  does not have.
- **`time`** — seconds from the start of the take, increasing. Rows are sorted
  and the first row's time becomes zero, so a clock-of-day timestamp is fine.
  `seconds` is read as a synonym; `timestamp_ms` is read as milliseconds; a
  `frame` column is read at the rate the importer was given; a Live Link
  `Timecode` (`HH:MM:SS:FF.fff`) is read at that rate too. With none of them,
  rows are assumed to be one frame apart.
- **The 52 shapes** — the ARKit names, weights in 0..1, anything outside that
  clamped. The full list is in [Character side-car
  files](character-sidecars.md), under `<stem>.shapes.ron`. A shape with no
  column stays at zero. Names are matched after folding — lower case, and the
  characters `_`, `-`, `.` and space removed — so `JawOpen`, `jaw_open` and
  `Jaw Open` are all `jawOpen`, whatever the tool that wrote them calls them.
- **The nine rotation columns** — optional, in **radians**, all three of a
  triple or none of it. A file with `HeadYaw` and `HeadPitch` but no `HeadRoll`
  is read as having no head rotation at all.

The capture tool writes every column, in the order above, with six decimals and
`\n` line endings, so two captures of one video file are byte-identical. Nothing
requires that of a file; it is what makes a capture reviewable in a diff.

## The rotation convention

Rotations are **relative to the character's rest pose**, in the character's own
space: right-handed, **+Y up**, the face looking down **−Z**, and so the
character's own right hand towards **+X**. They are composed **yaw about +Y,
then pitch about +X, then roll about +Z** — the YXZ order, which is what
`Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll)` builds.

| | positive means |
| --- | --- |
| yaw | the head turns towards the character's own **left** |
| pitch | the face tips **up** |
| roll | the head tilts towards the character's own **left** shoulder |

The eyes use the same three columns and the same signs, and their roll is always
zero: no capture route reports an eye rolling in its socket, and a face rig has
nowhere to put it.

**A worked example.** An actor turns twenty degrees to their own left, drops
their chin ten degrees, and keeps their head level:

```
time,…,HeadYaw,HeadPitch,HeadRoll,…
0.500000,…,0.349066,-0.174533,0.000000,…
```

because 20° is 0.349066 rad of yaw towards the character's left, and the chin
dropping is the face tipping *down*, which is negative pitch. Read back, that
row turns the head node by `Ry(0.349066) · Rx(−0.174533) · Rz(0)`. Note what is
**not** here: the columns are radians, not degrees, and they are angles about
axes, not a look-at direction. A capture that writes degrees produces a head
that spins fifty-seven times too far, which is the first thing to check when a
performance looks deranged.

## The three routes

| | MediaPipe (`face_capture.py`) | Live Link Face | any other ARKit CSV |
| --- | --- | --- | --- |
| what it needs | a webcam or a video file, and Python | a recent iPhone | whatever wrote it |
| licence | Apache-2.0 libraries, a model you download | free of charge, proprietary, Apple hardware | theirs |
| shapes | 51; no `tongueOut` | all 52 | usually all 52 |
| head pose | fitted from the image; drifts at large angles | from ARKit's tracker; better | theirs |
| eye rotation | inferred from the look weights | inferred from the look weights | theirs |
| deterministic | from a video file, yes | no | — |

The engine is tested against the MediaPipe route, because it is the one every
contributor can run. Live Link Face is better if you have the phone, and nothing
in the engine depends on it: it is read, not integrated. Any third file that
matches this page works, and none of the three is privileged in the loader.

Whichever route you use, record and export at as high a rate as the source
allows. The clip format stores 60 frames a second and the importer resamples to
it, so a 30 Hz capture is interpolated and a 120 Hz one is decimated; neither is
wrong, but the 30 Hz one has genuinely less in it.

## From a CSV to a face that moves

```sh
ackee facecap take01.csv
```

turns the CSV into **`take01.facecap.ron`**, a clip of 52 curves plus the head
and eye rotations at 60 Hz. The curves are quantised to 8 bits and run-length
coded, so the fifty shapes a take never touches cost nothing and a minute of
face is a few tens of kilobytes of text. Saving a clip that was loaded gives the
same text back, so a clip in version control does not churn. See [the
command-line reference](cli.md) for its options.

A clip is played by the character's **face**, a layer that runs after the
animation graph and writes the 52 weights and the three rotations over whatever
the graph produced. A performance is authored against the ARKit vocabulary and not
against your character, so the two have to be introduced:

- If the character's morph targets carry the ARKit names — after the folding
  rule, so `Jaw_Open` counts — the clip drives them directly and there is
  nothing to configure.
- If they do not, or if the rig has no key for some of the 52, or if its smile
  is twice as strong as ARKit's, the character gets a **`*.facemap.ron`**: per
  ARKit shape, which morph targets it drives, through what range or what
  calibration curve. Several shapes may feed one target and they add up; a
  target no shape drives is left alone, so a body shape set in the character
  creator survives a performance playing over it.

The import report lists the ARKit shapes a character answers to and the ones it
does not, which is the quickest way to find out why a take plays with a dead
upper lip.

## When a performance looks wrong

- **The head is mirrored, or the character smirks on the wrong side.** The
  source was selfie-mirrored. Re-run the capture with `--mirror`, which swaps
  each `…Left` column with its `…Right` partner and flips the yaw and the roll —
  under a reflection the pitch is the one angle that survives.
- **The head spins wildly.** Degrees in a radians column, or a triple with one
  of its three columns missing so the head is not read at all.
- **The face jitters.** Per-frame estimates always do. Capture again with
  `--smooth 0.5`.
- **The mouth moves and nothing else does.** The character has morph targets for
  the mouth and none for the brows and eyes. Check the import report before
  suspecting the take.
- **The tongue never moves.** MediaPipe has no `tongueOut`. Nothing is broken;
  the column is there and it is zero.
