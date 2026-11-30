#!/usr/bin/env python3
# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Capture a facial performance to the CSV the Ackee engine reads.

    python face_capture.py --model face_landmarker.task --video clip.mp4 --out take01.csv
    python face_capture.py --model face_landmarker.task --camera 0 --out take01.csv --preview
    python face_capture.py --from-json frames.json --out take01.csv

The output is one row per captured frame: a `time` column in seconds, the 52 ARKit
blendshape weights in alphabetical order, and nine rotation columns in radians. That is
exactly what `FacePerformance::from_csv` in `crates/ackee_anim/src/face.rs` reads, and what
`ackee facecap take01.csv` turns into a `*.facecap.ron` clip. The same file format comes out
of Live Link Face and out of any other ARKit capture, so nothing downstream knows or cares
which route a performance took.

MediaPipe and OpenCV are optional. They are imported inside the functions that drive a
camera or a video file, so this module imports, and every function that does arithmetic
works, on a machine that has neither. `--from-json` runs the whole pipeline with no
third-party package at all.

Coordinates and rotations
-------------------------
The engine's character space is glTF's: right-handed, **+Y up**, the face looking down
**-Z**, and so the character's own right hand towards **+X**. Rotations are composed **yaw
about +Y, then pitch about +X, then roll about +Z** (the YXZ order `glam`'s
`Quat::from_euler(EulerRot::YXZ, yaw, pitch, roll)` means), in radians, relative to the rest
pose. Positive yaw turns the head to the character's own **left**, positive pitch tips the
face **up**, positive roll tilts the head towards the character's own **left** shoulder.

MediaPipe's facial transformation matrix maps its canonical face model into its metric
camera space. Both are right-handed with x to the image's right and y up, and **+Z points
out of the face, towards the camera** -- a face looking straight down the lens has the
identity rotation. So the canonical frame and the engine's frame differ by a half-turn about
Y: the canonical forward +Z is the engine's -Z, and the subject's own right (which is the
image's *left*, -X, when they face an unmirrored camera) is the engine's +X.

That change of basis is `C = diag(-1, 1, -1)`, which is `Ry(180 degrees)`: a proper rotation,
so handedness is preserved. The head's rotation in the engine's space is the conjugation

    H = C R C                (C is its own inverse)
    H[i][j] = c[i] * R[i][j] * c[j]     with c = (-1, +1, -1)

which negates every entry of the upper-left 3x3 where exactly one index is the middle one.
Because C is itself a rotation about Y, this is equivalent to keeping the yaw and negating
the pitch and the roll -- a useful check, not the implementation.

The angles come out of H with the standard YXZ extraction. Writing
H = Ry(yaw) Rx(pitch) Rz(roll),

    H = [ cy cr + sy sp sr,   -cy sr + sy sp cr,   sy cp ]
        [ cp sr,               cp cr,              -sp   ]
        [ -sy cr + cy sp sr,   sy sr + cy sp cr,   cy cp ]

so

    pitch = asin(-H[1][2])
    roll  = atan2(H[1][0], H[1][1])
    yaw   = atan2(H[0][2], H[2][2])

and when cos(pitch) is zero (the face straight up or straight down, which a head cannot
reach) the second and third rows degenerate together, so roll is pinned to zero and
yaw = atan2(-H[2][0], H[0][0]).

`--mirror`
----------
A selfie-mirrored source -- a webcam preview that flips the image, a phone's front camera,
a video someone already flipped -- shows a face whose left and right are swapped. MediaPipe
labels what it sees, so every `...Left` weight is really the subject's right, and the head's
rotation is the reflection of the real one. Reflecting through the plane x = 0 is
`S = diag(-1, 1, 1)`, and `S Ry(a) Rx(b) Rz(c) S = Ry(-a) Rx(b) Rz(-c)`: the composition
survives in the same order, the **yaw and the roll negate and the pitch does not**. So
`--mirror` swaps each `...Left` column with its `...Right` partner and negates the yaw and
the roll of the head. The eyes need nothing of their own: their angles are derived from the
weights *after* the swap, so they come out mirrored with them.

Eye rotations
-------------
ARKit has no eye pose, only four look weights per eye, so the angles are reconstructed from
them with a fixed maximum: 30 degrees horizontally, 25 vertically, which is about as far as
an eye travels before the head follows.

The left eye sits on the character's left, so looking *in* is looking towards +X -- towards
the character's right -- which is a **negative** yaw; looking *out* is positive. The right
eye is the other way round. Up is positive pitch for both.

    left  yaw = (eyeLookOutLeft  - eyeLookInLeft ) * EYE_YAW_MAX
    right yaw = (eyeLookInRight  - eyeLookOutRight) * EYE_YAW_MAX
    pitch     = (eyeLookUp<side> - eyeLookDown<side>) * EYE_PITCH_MAX

Eye roll is always zero; no capture route reports it.

Determinism
-----------
A video file gives the same CSV every time it is captured: timestamps come from the frame
index and the file's frame rate, never from the clock, smoothing is a fixed function of the
frame interval, the column order is fixed, and every number is written with six decimals and
an `\\n` line ending. A camera cannot promise that -- frames arrive when they arrive.
"""

from __future__ import annotations

import argparse
import importlib
import json
import math
import sys
from collections.abc import Iterable, Iterator, Mapping, Sequence
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Any

# --------------------------------------------------------------------------------------
# The facial convention
# --------------------------------------------------------------------------------------

#: The 52 ARKit blendshapes, alphabetical. The same list, in the same order, as
#: `ackee_asset::face::ARKIT_SHAPES`; the CSV's columns are in this order.
ARKIT_SHAPES: tuple[str, ...] = (
    "browDownLeft",
    "browDownRight",
    "browInnerUp",
    "browOuterUpLeft",
    "browOuterUpRight",
    "cheekPuff",
    "cheekSquintLeft",
    "cheekSquintRight",
    "eyeBlinkLeft",
    "eyeBlinkRight",
    "eyeLookDownLeft",
    "eyeLookDownRight",
    "eyeLookInLeft",
    "eyeLookInRight",
    "eyeLookOutLeft",
    "eyeLookOutRight",
    "eyeLookUpLeft",
    "eyeLookUpRight",
    "eyeSquintLeft",
    "eyeSquintRight",
    "eyeWideLeft",
    "eyeWideRight",
    "jawForward",
    "jawLeft",
    "jawOpen",
    "jawRight",
    "mouthClose",
    "mouthDimpleLeft",
    "mouthDimpleRight",
    "mouthFrownLeft",
    "mouthFrownRight",
    "mouthFunnel",
    "mouthLeft",
    "mouthLowerDownLeft",
    "mouthLowerDownRight",
    "mouthPressLeft",
    "mouthPressRight",
    "mouthPucker",
    "mouthRight",
    "mouthRollLower",
    "mouthRollUpper",
    "mouthShrugLower",
    "mouthShrugUpper",
    "mouthSmileLeft",
    "mouthSmileRight",
    "mouthStretchLeft",
    "mouthStretchRight",
    "mouthUpperUpLeft",
    "mouthUpperUpRight",
    "noseSneerLeft",
    "noseSneerRight",
    "tongueOut",
)

SHAPE_COUNT = len(ARKIT_SHAPES)

#: The nine rotation columns, in the order they are written. Radians, in the character's
#: space, composed yaw then pitch then roll.
ROTATION_COLUMNS: tuple[str, ...] = (
    "HeadYaw",
    "HeadPitch",
    "HeadRoll",
    "LeftEyeYaw",
    "LeftEyePitch",
    "LeftEyeRoll",
    "RightEyeYaw",
    "RightEyePitch",
    "RightEyeRoll",
)

#: Every column, in order: the time, the 52 shapes, the nine rotations.
COLUMNS: tuple[str, ...] = ("time",) + ARKIT_SHAPES + ROTATION_COLUMNS

#: The header row, exactly as it is written.
HEADER: str = ",".join(COLUMNS)

#: How far an eye is taken to turn at a look weight of 1.
EYE_YAW_MAX = math.radians(30.0)
EYE_PITCH_MAX = math.radians(25.0)

#: The frame interval `--smooth` is quoted against: the factor is the share of the old value
#: kept after this long, and other intervals are scaled to match.
SMOOTH_REFERENCE_INTERVAL = 1.0 / 60.0

#: The change of basis from MediaPipe's canonical face space to the character's space, as the
#: diagonal of `diag(-1, 1, -1)`. See the module docstring.
CANONICAL_TO_CHARACTER: tuple[float, float, float] = (-1.0, 1.0, -1.0)


def fold_name(name: str) -> str:
    """A shape name with case and the separators `_ - . space` taken out.

    The same folding `ackee_asset::face::arkit_index` does, so `Jaw_Open`, `jawOpen` and
    `JAW OPEN` are one shape and the tool reads whatever a capture calls them.
    """
    return "".join(c.lower() for c in name if c not in "_-. ")


_INDEX_BY_FOLDED_NAME: dict[str, int] = {
    fold_name(shape): index for index, shape in enumerate(ARKIT_SHAPES)
}


def arkit_index(name: str) -> int | None:
    """The column of an ARKit shape, or None when the name is not one of the 52.

    MediaPipe's `_neutral` folds to `neutral`, which is not a shape, so it returns None and
    the caller drops it.
    """
    return _INDEX_BY_FOLDED_NAME.get(fold_name(name))


def _mirror_partner(name: str) -> str:
    """The shape a mirror image reports in place of this one."""
    if name.endswith("Left"):
        return name[: -len("Left")] + "Right"
    if name.endswith("Right"):
        return name[: -len("Right")] + "Left"
    return name


#: For each column of a weight row, the column its value moves to under a mirror. Shapes with
#: no side (`jawOpen`, `mouthFunnel`, `browInnerUp`) map to themselves; `mouthLeft` and
#: `jawLeft` are sides too, being directions in the face's own frame.
MIRROR_PERMUTATION: tuple[int, ...] = tuple(
    _INDEX_BY_FOLDED_NAME[fold_name(_mirror_partner(shape))] for shape in ARKIT_SHAPES
)


# --------------------------------------------------------------------------------------
# Pure arithmetic: weights
# --------------------------------------------------------------------------------------


def blendshape_row(
    categories: Mapping[str, float] | Iterable[tuple[str, float]],
) -> list[float]:
    """A detector's categories as the 52 weights of a CSV row, clamped to 0..1.

    Mapping is **by name**, never by position: MediaPipe's own order is a property of its
    model file and is not the engine's. Names that are not ARKit shapes are dropped, which is
    what happens to MediaPipe's `_neutral`. Shapes nothing reports stay at zero -- MediaPipe's
    blendshape model has no `tongueOut`, so that column is always zero on this route.
    """
    items = categories.items() if isinstance(categories, Mapping) else categories
    row = [0.0] * SHAPE_COUNT
    for name, score in items:
        index = arkit_index(name)
        if index is not None:
            row[index] = min(max(float(score), 0.0), 1.0)
    return row


def mirror_row(row: Sequence[float]) -> list[float]:
    """A weight row as it would have been reported from an unmirrored source.

    Every `...Left` weight trades places with its `...Right` partner. Shapes with no side are
    left alone.
    """
    if len(row) != SHAPE_COUNT:
        raise ValueError(f"a weight row is {SHAPE_COUNT} values, not {len(row)}")
    mirrored = [0.0] * SHAPE_COUNT
    for index, value in enumerate(row):
        mirrored[MIRROR_PERMUTATION[index]] = float(value)
    return mirrored


# --------------------------------------------------------------------------------------
# Pure arithmetic: rotations
# --------------------------------------------------------------------------------------


def _as_rotation(matrix: Sequence[float] | Sequence[Sequence[float]]) -> list[list[float]]:
    """The upper-left 3x3 of a 4x4 transform, with its columns normalised.

    Accepts 16 numbers row-major or four rows of four, which is what MediaPipe hands over
    either way round. The columns are normalised because a fitted transform may carry a
    uniform scale -- the canonical face is not the size of the face in front of the camera --
    and a scale is not a rotation.
    """
    values = list(matrix)
    if len(values) == 4 and all(
        hasattr(row, "__len__") and len(row) == 4 for row in values  # type: ignore[arg-type]
    ):
        flat = [float(cell) for row in values for cell in row]  # type: ignore[union-attr]
    elif len(values) == 16:
        flat = [float(cell) for cell in values]
    else:
        raise ValueError(
            "a transformation matrix is 16 numbers row-major or four rows of four, "
            f"not {len(values)} values"
        )
    if not all(math.isfinite(cell) for cell in flat):
        raise ValueError("the transformation matrix has a value that is not a number")
    rotation = [[flat[row * 4 + column] for column in range(3)] for row in range(3)]
    for column in range(3):
        length = math.sqrt(sum(rotation[row][column] ** 2 for row in range(3)))
        if length < 1e-9:
            raise ValueError("the transformation matrix has no rotation in it")
        for row in range(3):
            rotation[row][column] /= length
    return rotation


def to_character_space(rotation: Sequence[Sequence[float]]) -> list[list[float]]:
    """A rotation in MediaPipe's canonical face space, re-expressed in the character's.

    `H = C R C` with `C = diag(-1, 1, -1)`, which is the half-turn about Y between a face
    whose forward is +Z and a character whose forward is -Z. See the module docstring.
    """
    c = CANONICAL_TO_CHARACTER
    return [[c[i] * float(rotation[i][j]) * c[j] for j in range(3)] for i in range(3)]


def yaw_pitch_roll(rotation: Sequence[Sequence[float]]) -> tuple[float, float, float]:
    """The YXZ angles of a 3x3 rotation already in the character's space, in radians.

    The inverse of `Ry(yaw) Rx(pitch) Rz(roll)`; see the module docstring for the matrix the
    formulas are read off.
    """
    m12 = min(max(float(rotation[1][2]), -1.0), 1.0)
    pitch = math.asin(-m12)
    if abs(m12) > 1.0 - 1e-9:
        # Straight up or straight down: the yaw and the roll are the same rotation, so the
        # roll takes none of it. A head cannot get here; a corrupt matrix can.
        return math.atan2(-float(rotation[2][0]), float(rotation[0][0])), pitch, 0.0
    roll = math.atan2(float(rotation[1][0]), float(rotation[1][1]))
    yaw = math.atan2(float(rotation[0][2]), float(rotation[2][2]))
    return yaw, pitch, roll


def head_angles(
    matrix: Sequence[float] | Sequence[Sequence[float]],
) -> tuple[float, float, float]:
    """A MediaPipe facial transformation matrix as the head's yaw, pitch and roll.

    Radians, in the character's space, in the order the CSV writes them.
    """
    return yaw_pitch_roll(to_character_space(_as_rotation(matrix)))


def mirror_angles(angles: Sequence[float]) -> tuple[float, float, float]:
    """A head rotation read off a mirrored image, as the real one: yaw and roll negate."""
    yaw, pitch, roll = (float(angle) for angle in angles)
    return -yaw, pitch, -roll


def eye_angles(
    row: Sequence[float],
    *,
    yaw_max: float = EYE_YAW_MAX,
    pitch_max: float = EYE_PITCH_MAX,
) -> tuple[tuple[float, float], tuple[float, float]]:
    """The two eyes' (yaw, pitch) from a weight row, in radians.

    Returns `((left_yaw, left_pitch), (right_yaw, right_pitch))`. The signs are the
    character's: positive yaw turns an eye towards the character's own left, positive pitch
    lifts it. The left eye looking *in* is looking towards the character's right, so it
    subtracts; the right eye looking *in* is looking towards the character's left, so it
    adds.
    """
    if len(row) != SHAPE_COUNT:
        raise ValueError(f"a weight row is {SHAPE_COUNT} values, not {len(row)}")
    weight = lambda name: float(row[_INDEX_BY_FOLDED_NAME[fold_name(name)]])  # noqa: E731
    left = (
        (weight("eyeLookOutLeft") - weight("eyeLookInLeft")) * yaw_max,
        (weight("eyeLookUpLeft") - weight("eyeLookDownLeft")) * pitch_max,
    )
    right = (
        (weight("eyeLookInRight") - weight("eyeLookOutRight")) * yaw_max,
        (weight("eyeLookUpRight") - weight("eyeLookDownRight")) * pitch_max,
    )
    return left, right


# --------------------------------------------------------------------------------------
# Pure arithmetic: smoothing
# --------------------------------------------------------------------------------------


def smoothing_retention(factor: float, interval: float) -> float:
    """How much of the old value a one-pole filter keeps across `interval` seconds.

    `factor` is quoted per 1/60 s -- `--smooth 0.5` keeps half of the old value every
    sixtieth of a second -- and is scaled to the frame that actually arrived, so a capture at
    30 frames a second smooths by the same amount of *time* as one at 60. The result depends
    on nothing but its two arguments, so a file smooths identically on every machine.
    """
    if factor <= 0.0:
        return 0.0
    if factor >= 1.0:
        return 1.0
    if interval <= 0.0:
        # No time passed, so the filter has taken nothing new in.
        return 1.0
    return float(factor ** (interval / SMOOTH_REFERENCE_INTERVAL))


def smooth_towards(previous: float, current: float, retention: float) -> float:
    """One step of the low-pass: `retention` of the old value, the rest of the new."""
    return previous * retention + current * (1.0 - retention)


# --------------------------------------------------------------------------------------
# Frames and takes
# --------------------------------------------------------------------------------------


@dataclass(frozen=True)
class Frame:
    """One row of the CSV, before it is text."""

    time: float
    weights: tuple[float, ...]
    head: tuple[float, float, float]
    left_eye: tuple[float, float, float]
    right_eye: tuple[float, float, float]

    @staticmethod
    def empty(time: float = 0.0) -> Frame:
        """A rest face: every weight zero, every rotation identity."""
        zero = (0.0, 0.0, 0.0)
        return Frame(time, (0.0,) * SHAPE_COUNT, zero, zero, zero)


@dataclass(frozen=True)
class Sample:
    """What one frame of a capture produced, before any of it is interpreted.

    `categories` is None when no face was detected in that frame; `matrix` is None when a
    face was detected without a pose, which MediaPipe does not do but a hand-written JSON
    dump may.
    """

    time: float
    categories: Mapping[str, float] | None = None
    matrix: Sequence[float] | Sequence[Sequence[float]] | None = None


@dataclass
class Take:
    """A whole capture: the frames, and how many of them had no face in them."""

    frames: list[Frame]
    missing: int = 0

    @property
    def duration(self) -> float:
        if not self.frames:
            return 0.0
        return self.frames[-1].time - self.frames[0].time

    def to_csv(self) -> str:
        """The file's exact text: the header, one row per frame, `\\n` throughout."""
        return "".join([HEADER + "\n"] + [format_row(frame) + "\n" for frame in self.frames])


def format_number(value: float) -> str:
    """A number as the CSV writes it: six decimals, and no negative zero.

    Six decimals is a hundredth of a milliradian and a four-thousandth of a weight step, both
    well under what the clip format keeps, and it makes every row the same shape.
    """
    if not math.isfinite(value):
        raise ValueError(f"{value!r} cannot be written to a capture CSV")
    text = f"{value:.6f}"
    return "0.000000" if text == "-0.000000" else text


def format_row(frame: Frame) -> str:
    """One data row, without its line ending."""
    if len(frame.weights) != SHAPE_COUNT:
        raise ValueError(f"a frame is {SHAPE_COUNT} weights, not {len(frame.weights)}")
    values = (
        [frame.time]
        + list(frame.weights)
        + list(frame.head)
        + list(frame.left_eye)
        + list(frame.right_eye)
    )
    return ",".join(format_number(value) for value in values)


def frame_from_sample(
    sample: Sample,
    *,
    mirror: bool = False,
    previous: Frame | None = None,
    smooth: float = 0.0,
) -> Frame:
    """One sample as a frame, mirrored and smoothed as asked.

    A sample with no face repeats the previous frame's values at the new time, or rests when
    it is the first: a dropped detection should hold the face still, not snap it to neutral
    and back. Repeated frames are not smoothed -- there is nothing new to filter.
    """
    if sample.categories is None:
        return Frame.empty(sample.time) if previous is None else replace(previous, time=sample.time)

    row = blendshape_row(sample.categories)
    if mirror:
        row = mirror_row(row)
    if sample.matrix is None:
        head = (0.0, 0.0, 0.0)
    else:
        head = head_angles(sample.matrix)
        if mirror:
            head = mirror_angles(head)
    (left_yaw, left_pitch), (right_yaw, right_pitch) = eye_angles(row)
    frame = Frame(
        time=sample.time,
        weights=tuple(row),
        head=head,
        left_eye=(left_yaw, left_pitch, 0.0),
        right_eye=(right_yaw, right_pitch, 0.0),
    )
    if previous is None or smooth <= 0.0:
        return frame
    retention = smoothing_retention(smooth, frame.time - previous.time)
    blend = lambda before, after: smooth_towards(before, after, retention)  # noqa: E731
    triple = lambda before, after: tuple(  # noqa: E731
        blend(b, a) for b, a in zip(before, after)
    )
    return Frame(
        time=frame.time,
        weights=tuple(blend(b, a) for b, a in zip(previous.weights, frame.weights)),
        head=triple(previous.head, frame.head),
        left_eye=triple(previous.left_eye, frame.left_eye),
        right_eye=triple(previous.right_eye, frame.right_eye),
    )


def build_take(
    samples: Iterable[Sample],
    *,
    mirror: bool = False,
    smooth: float = 0.0,
) -> Take:
    """Every sample of a capture as a take. This is the whole of the tool's arithmetic."""
    take = Take(frames=[])
    previous: Frame | None = None
    for sample in samples:
        if sample.categories is None:
            take.missing += 1
        frame = frame_from_sample(sample, mirror=mirror, previous=previous, smooth=smooth)
        take.frames.append(frame)
        previous = frame
    return take


# --------------------------------------------------------------------------------------
# The JSON route
# --------------------------------------------------------------------------------------


def samples_from_json(data: object) -> list[Sample]:
    """A JSON dump of per-frame results as samples.

    The shape is a list of objects:

        [
          {"t": 0.0,       "blendshapes": {"jawOpen": 0.3, ...}, "matrix": [16 numbers]},
          {"t": 0.0166667, "blendshapes": null,                  "matrix": null}
        ]

    `t` is seconds (`time` is read too). `blendshapes` maps shape names to weights, spelled
    any way the folding rule accepts; null, or absent, means no face was detected in that
    frame. `matrix` is the 4x4 facial transformation matrix row-major, in MediaPipe's
    canonical face space, or null for no head pose. Rows are used in the order they are
    given.
    """
    if not isinstance(data, list):
        raise ValueError("the JSON must be a list of frames")
    samples: list[Sample] = []
    for number, entry in enumerate(data):
        where = f"frame {number}"
        if not isinstance(entry, dict):
            raise ValueError(f"{where}: each frame must be an object")
        raw_time = entry.get("t", entry.get("time"))
        if not isinstance(raw_time, (int, float)) or isinstance(raw_time, bool):
            raise ValueError(f"{where}: `t` must be the time in seconds")
        shapes = entry.get("blendshapes")
        if shapes is not None and not isinstance(shapes, dict):
            raise ValueError(f"{where}: `blendshapes` must be an object or null")
        matrix = entry.get("matrix")
        if matrix is not None and not isinstance(matrix, list):
            raise ValueError(f"{where}: `matrix` must be a list of numbers or null")
        samples.append(Sample(time=float(raw_time), categories=shapes, matrix=matrix))
    return samples


# --------------------------------------------------------------------------------------
# The MediaPipe route
# --------------------------------------------------------------------------------------


class MissingDependency(RuntimeError):
    """A package this capture needs is not installed."""


def _require(module: str, package: str, what: str) -> Any:
    """Import an optional package, or explain what to install.

    Nothing at import time depends on these, so the rest of this file -- and its tests --
    runs on a machine with none of them.
    """
    try:
        return importlib.import_module(module)
    except ImportError as error:
        raise MissingDependency(
            f"{what} needs the `{module}` package, which is not installed.\n"
            f"    pip install {package}\n"
            "Neither package ships with the engine and neither is needed to read or write "
            "a capture CSV; only running a capture needs them."
        ) from error


def _make_landmarker(model: Path) -> Any:
    """A Face Landmarker in VIDEO mode, one face, blendshapes and pose on."""
    _require("mediapipe", "mediapipe", "Running MediaPipe")
    from mediapipe.tasks import python as mp_python
    from mediapipe.tasks.python import vision

    if not model.is_file():
        raise FileNotFoundError(
            f"no model file at `{model}`. Download `face_landmarker.task` from the "
            "MediaPipe Face Landmarker model page (Google AI Edge) and pass it with "
            "--model; see the README beside this script."
        )
    options = vision.FaceLandmarkerOptions(
        base_options=mp_python.BaseOptions(model_asset_path=str(model)),
        running_mode=vision.RunningMode.VIDEO,
        num_faces=1,
        output_face_blendshapes=True,
        output_facial_transformation_matrixes=True,
    )
    return vision.FaceLandmarker.create_from_options(options)


def _detection_to_sample(time: float, result: Any) -> Sample:
    """One Face Landmarker result as a sample."""
    shapes = getattr(result, "face_blendshapes", None) or []
    matrices = getattr(result, "facial_transformation_matrixes", None) or []
    if not shapes:
        return Sample(time=time)
    categories = {
        category.category_name: float(category.score) for category in shapes[0]
    }
    matrix = list(matrices[0]) if matrices else None
    return Sample(time=time, categories=categories, matrix=matrix)


def mediapipe_samples(
    model: Path,
    *,
    video: Path | None = None,
    camera: int | None = None,
    fps: float | None = None,
    max_seconds: float | None = None,
    preview: bool = False,
) -> Iterator[Sample]:
    """Run the Face Landmarker over a video file or a camera, a sample per frame.

    A video file is read at its own frame rate and timestamped by frame index, so the same
    file gives the same samples on every machine and in every run. A camera is timestamped by
    the monotonic clock, because frames arrive when the device sends them; `--fps` is a
    request to the driver, not a promise.
    """
    cv2 = _require("cv2", "opencv-python", "Reading frames")
    mediapipe = _require("mediapipe", "mediapipe", "Running MediaPipe")
    landmarker = _make_landmarker(model)

    if (video is None) == (camera is None):
        raise ValueError("a capture reads either a video file or a camera, not both")
    if video is not None and not video.is_file():
        raise FileNotFoundError(f"no video at `{video}`")

    capture = cv2.VideoCapture(str(video) if video is not None else camera)
    try:
        if not capture.isOpened():
            source = f"`{video}`" if video is not None else f"camera {camera}"
            raise RuntimeError(f"could not open {source}")
        if camera is not None and fps:
            capture.set(cv2.CAP_PROP_FPS, float(fps))

        rate = fps
        if video is not None and not rate:
            reported = capture.get(cv2.CAP_PROP_FPS)
            rate = reported if reported and math.isfinite(reported) and reported > 0 else None
            if rate is None:
                rate = 30.0
                print(
                    "the video does not report a frame rate; assuming 30. Pass --fps to say "
                    "what it really is.",
                    file=sys.stderr,
                )

        import time as _clock

        started = _clock.monotonic()
        last_stamp = -1
        index = 0
        while True:
            ok, image = capture.read()
            if not ok:
                break
            if video is not None:
                seconds = index / float(rate)
            else:
                seconds = _clock.monotonic() - started
            if max_seconds is not None and seconds > max_seconds:
                break
            # MediaPipe's VIDEO mode refuses a timestamp that does not advance.
            stamp = max(int(round(seconds * 1000.0)), last_stamp + 1)
            last_stamp = stamp

            rgb = cv2.cvtColor(image, cv2.COLOR_BGR2RGB)
            frame = mediapipe.Image(image_format=mediapipe.ImageFormat.SRGB, data=rgb)
            result = landmarker.detect_for_video(frame, stamp)
            sample = _detection_to_sample(seconds, result)
            if preview:
                colour = (0, 200, 0) if sample.categories else (0, 0, 220)
                label = f"{seconds:7.2f}s  {'face' if sample.categories else 'no face'}"
                cv2.putText(
                    image, label, (12, 28), cv2.FONT_HERSHEY_SIMPLEX, 0.7, colour, 2
                )
                cv2.imshow("Ackee face capture", image)
                if cv2.waitKey(1) & 0xFF in (27, ord("q")):
                    break
            yield sample
            index += 1
    finally:
        capture.release()
        if preview:
            cv2.destroyAllWindows()
        closer = getattr(landmarker, "close", None)
        if callable(closer):
            closer()


# --------------------------------------------------------------------------------------
# The command line
# --------------------------------------------------------------------------------------


def write_csv(path: Path, take: Take) -> None:
    """Write a take, with `\\n` line endings on every platform."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as file:
        file.write(take.to_csv())


def summary(take: Take, out: Path) -> str:
    """What the tool says when it is done."""
    lines = [
        f"Wrote {out}",
        f"  frames           {len(take.frames)}",
        f"  without a face   {take.missing}",
        f"  duration         {take.duration:.2f} s",
    ]
    if take.missing and take.frames:
        share = 100.0 * take.missing / len(take.frames)
        lines.append(
            f"  {share:.0f}% of the frames had no face in them; those hold the frame before."
        )
    lines.append(f"Next: ackee facecap {out}")
    return "\n".join(lines)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="face_capture.py",
        description=(
            "Capture a facial performance to an Ackee face CSV, using MediaPipe's Face "
            "Landmarker on a webcam or a video file."
        ),
        epilog=(
            "MediaPipe and OpenCV are optional and are yours to install "
            "(pip install mediapipe opencv-python); the model file is yours to download "
            "from the MediaPipe Face Landmarker model page. Neither ships with the engine."
        ),
    )
    parser.add_argument(
        "--model",
        type=Path,
        help="the `face_landmarker.task` bundle; needed for --video and --camera",
    )
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--video", type=Path, help="a video file to read")
    source.add_argument("--camera", type=int, help="a camera index, usually 0")
    source.add_argument(
        "--from-json",
        type=Path,
        metavar="FILE",
        help="a JSON dump of per-frame results, instead of running MediaPipe",
    )
    parser.add_argument("--out", type=Path, required=True, help="the CSV to write")
    parser.add_argument(
        "--fps",
        type=float,
        help="the frame rate: the video's, when it does not say, or one to ask a camera for",
    )
    parser.add_argument(
        "--max-seconds", type=float, help="stop after this many seconds of capture"
    )
    parser.add_argument(
        "--smooth",
        type=float,
        default=0.0,
        metavar="0.0..1.0",
        help=(
            "a one-pole low-pass on the weights and the angles: the share of the old value "
            "kept every 1/60 s. 0 is off, 0.5 takes the jitter off without lag you can see, "
            "0.9 is slow. Default 0."
        ),
    )
    parser.add_argument(
        "--mirror",
        action="store_true",
        help="the source is selfie-mirrored: swap the left and right shapes and flip the "
        "head's yaw and roll",
    )
    parser.add_argument(
        "--preview", action="store_true", help="show the frames as they are captured"
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if not 0.0 <= args.smooth <= 1.0:
        parser.error("--smooth is between 0.0 and 1.0")
    if args.fps is not None and args.fps <= 0.0:
        parser.error("--fps is above zero")
    if args.max_seconds is not None and args.max_seconds <= 0.0:
        parser.error("--max-seconds is above zero")
    if args.from_json is None and args.model is None:
        parser.error("--model is required when capturing from a video or a camera")
    if args.from_json is not None and args.model is not None:
        parser.error("--from-json runs no model, so it takes no --model")

    try:
        if args.from_json is not None:
            text = args.from_json.read_text(encoding="utf-8")
            samples: Iterable[Sample] = samples_from_json(json.loads(text))
        else:
            samples = mediapipe_samples(
                args.model,
                video=args.video,
                camera=args.camera,
                fps=args.fps,
                max_seconds=args.max_seconds,
                preview=args.preview,
            )
        take = build_take(samples, mirror=args.mirror, smooth=args.smooth)
    except (MissingDependency, FileNotFoundError, RuntimeError, ValueError) as error:
        print(f"face_capture: {error}", file=sys.stderr)
        return 1
    except json.JSONDecodeError as error:
        print(f"face_capture: `{args.from_json}` is not valid JSON: {error}", file=sys.stderr)
        return 1

    if not take.frames:
        print("face_capture: the capture produced no frames", file=sys.stderr)
        return 1

    write_csv(args.out, take)
    print(summary(take, args.out))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
