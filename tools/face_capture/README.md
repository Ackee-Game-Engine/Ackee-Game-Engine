<!-- Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root). -->

# The Ackee face capture tool

A single Python script that watches a face — through a webcam or in a video
file — and writes the CSV the engine turns into a facial performance. It needs
no account, no subscription, no phone and no licence fee, and nothing it uses
follows a shipped game.

```sh
python tools/face_capture/face_capture.py \
    --model face_landmarker.task --video clip.mp4 --out take01.csv
ackee facecap take01.csv                 # take01.facecap.ron, ready to play
```

The CSV format is specified in the book, in
[Face capture files](../../docs/book/src/reference/face-capture.md). That
page, and not this script, is what the engine's reader is written from: a file
that matches it loads whatever wrote it, and this tool is one of three ways to
get one.

## What you have to install

Nothing ships with the engine. Two packages and one model file are yours to
fetch, once:

```sh
pip install mediapipe opencv-python
```

Then download **`face_landmarker.task`** from the MediaPipe **Face Landmarker**
model page on Google AI Edge, in the section on the bundle with blendshapes and
the facial transformation matrix. (No direct URL is printed here, because the
one that is correct today is not the one that will be correct in a year. Find
the model page, take the task bundle, and keep the file next to your captures.)
Point `--model` at wherever you put it.

The script imports `mediapipe` and `cv2` **inside** the functions that run a
capture, so the module imports, and every function that does arithmetic works,
on a machine with neither. That is not tidiness: it is what lets the tests run
anywhere, and what lets `--from-json` work on a build machine that has no
camera and no interest in acquiring one.

## Using it

```
python face_capture.py --model face_landmarker.task
                       (--video clip.mp4 | --camera 0 | --from-json frames.json)
                       --out take01.csv
                       [--fps 60] [--max-seconds N] [--smooth 0.0..1.0]
                       [--mirror] [--preview]
```

| option | what it does |
| --- | --- |
| `--model` | the `face_landmarker.task` bundle. Required for `--video` and `--camera`, refused with `--from-json`, which runs no model. |
| `--video` | a video file. Read at its own frame rate and timestamped by frame index, so the same file gives the same CSV on every machine and in every run. |
| `--camera` | a camera index, usually `0`. Timestamped by the clock, because frames arrive when the device sends them. |
| `--from-json` | a dump of per-frame results, described below. |
| `--out` | the CSV to write. |
| `--fps` | the frame rate a video file does not report, or one to ask a camera for. A camera's driver may ignore it. |
| `--max-seconds` | stop after this much captured time. |
| `--smooth` | a one-pole low-pass on the weights and the angles. The number is the share of the old value kept every 1/60 s, scaled to the frame that actually arrived, so a clip at 30 frames a second is smoothed by the same amount of *time* as one at 60. `0` is off; `0.5` takes the jitter off without a lag you can see; `0.9` is slow and deliberate. |
| `--mirror` | the source is selfie-mirrored. Swaps every `...Left` weight with its `...Right` partner and flips the head's yaw and roll. |
| `--preview` | show the frames as they are captured, with the time and whether a face was found. `q` or escape stops the capture and writes what it has. |

At the end it prints how many frames it captured, how many of them had no face
in them, how long the take is, and what to run next.

Record with the camera at eye height, with the face lit from the front and
filling a good part of the frame, and start and end at rest — a take that
begins on a neutral face is much easier to place in a scene.

### `--from-json`

The same pipeline, reading results someone else produced:

```json
[
  {"t": 0.0,       "blendshapes": {"jawOpen": 0.31, "mouthSmileLeft": 0.12},
                   "matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1]},
  {"t": 0.0166667, "blendshapes": null, "matrix": null}
]
```

- `t` — seconds. (`time` is read too.)
- `blendshapes` — shape names to weights, spelled any way the folding rule
  accepts. `null`, or absent, means no face was detected in that frame.
- `matrix` — the 4×4 facial transformation matrix, row-major, in MediaPipe's
  canonical face space. `null` for no head pose.

This exists for two reasons. It is how the tests drive the whole tool without
MediaPipe installed, and it is how you use a detector that runs somewhere else:
MediaPipe has a JavaScript build and an Android one, so a face captured in a
browser tab or on a phone can be dumped to JSON and converted here, with the
mirroring, smoothing and conventions handled in one place instead of three.

## The other two routes

The engine reads a capture CSV, not a tool. There are three ways to make one and
the engine cannot tell them apart:

1. **This tool**, on MediaPipe. Free to use and free to ship, works on any
   machine with a camera, and is the route every engine feature is tested
   against.
2. **Live Link Face**, Epic's free iPhone app, which records the same columns
   from ARKit's own tracker. The app costs nothing but it is proprietary and it
   needs a recent iPhone, so nothing in the engine depends on it: the engine
   reads the CSV it writes, and would read that CSV if the app disappeared
   tomorrow. ARKit's tracker is better than MediaPipe's, and if you have the
   phone, use it.
3. **Any other ARKit CSV**. A header row with ARKit shape names is all it takes.
   Faceware, iClone, a studio's own rig — if it can export the 52 weights with a
   time column, the engine will play it.

## Limits

- **No tongue.** MediaPipe's blendshape model reports `_neutral` and 51 of the
  52 ARKit shapes; the one it has no output for is `tongueOut`. The column is
  written all the same, always zero, so the file's shape never changes. Live
  Link Face does report it.
- **Weights are per-frame estimates.** Nothing in the model knows what the face
  did a frame ago, so the weights jitter, particularly on the brows and around
  the eyes. Use `--smooth`; start at `0.5`.
- **One face.** The tool asks the detector for one and takes the first.
- **Head pose is a fit, not a measurement.** It comes from fitting the canonical
  face to the image, so it drifts with focal length, lens distortion and how
  far the subject is from the camera. Small head movement reads well; a full
  ninety-degree turn does not, and the blendshapes degrade there too.
- **Eye rotation is inferred**, not tracked: it comes from the four look weights
  per eye at a fixed maximum of 30° horizontally and 25° vertically. It is a
  convincing gaze, not a measured one.
- **A camera capture is not deterministic.** A video file is.

## Licences

**This script is part of the engine's repository and carries the engine's
licence**: MIT OR Apache-2.0, see `LICENSE-MIT` and `LICENSE-APACHE` at the
repository root.

What it *uses* is free too:

| | licence | how it is used |
| --- | --- | --- |
| MediaPipe (the `mediapipe` package) | Apache-2.0 | imported at runtime, on the user's machine, if the user installed it |
| `face_landmarker.task` (the model bundle) | Apache-2.0 | read at runtime, from a file the user downloaded |
| OpenCV (the `opencv-python` package) | Apache-2.0 | imported at runtime, to read frames |

Three things follow, and they are the whole of the licensing story:

- **Importing an Apache-2.0 library imposes nothing on the importing work.**
  The Apache Licence 2.0 grants rights in *its* work; it is not a copyleft
  licence and it does not reach across an import to the program doing the
  importing. This script keeps the engine's licence. Nothing in theirs asks
  otherwise.
- **The NOTICE and attribution obligations do not apply here, because nothing
  of theirs is redistributed.** Apache-2.0 section 4 binds whoever *distributes*
  the work or a derivative of it: ship the licence text, keep the notices, pass
  on the NOTICE file. This repository ships no MediaPipe code, no OpenCV code
  and no model file — the user installs the packages from PyPI, under the
  licences that come with them, and downloads the model from Google. We
  distribute nothing of theirs, so we have nothing of theirs to attribute. The
  table above is a courtesy and a record, not a NOTICE file. Were the engine
  ever to ship a copy of any of them — a packaged tool with MediaPipe inside it,
  say — that changes on the day it happens, and the licence files ship beside
  it.
- **None of it reaches a packaged game.** This is optional tooling that runs on
  a performer's machine, before the assets go anywhere near `ackee package`.
  `cargo build` never sees this directory, no crate depends on it, `ackee cook`
  does not run it, and a shipped game contains a `*.facecap.ron` clip — plain
  data, written by the engine's own CLI — and no trace of how the numbers in it
  were arrived at.

The ARKit blendshape names themselves are a published specification, not
software: adopting a vocabulary ties the engine to nobody.

## Testing

Everything that decides a number or a byte — the category mapping, the matrix
conversion, the eye angles, the mirroring, the smoothing and the CSV writer — is
a plain function with no third-party import, so it is tested with the system
Python:

```sh
python tools/face_capture/tests/test_face_capture.py
python -m unittest discover tools/face_capture/tests
python -m py_compile tools/face_capture/face_capture.py
```

The tests build the rotation conventions from scratch rather than importing them
from the tool, so a passing test says the tool agrees with the documented
convention and not merely with itself. What they cannot check is the one thing
no test on a machine without MediaPipe can: that MediaPipe's canonical face
space really is x right, y up and +z out of the face. The conversion is derived
from that assumption in the script's docstring; if a capture comes out with its
head rotations inverted, that assumption is where to look first.
