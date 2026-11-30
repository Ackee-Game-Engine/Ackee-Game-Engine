# Copyright (c) 2026 Ackee Technologies LLC. SPDX-License-Identifier: MIT OR Apache-2.0 (see LICENSE-MIT and LICENSE-APACHE at the repository root).
"""Unit tests for the arithmetic and the file the face capture tool writes.

These run under the system Python, with neither MediaPipe nor OpenCV installed:

    python tools/face_capture/tests/test_face_capture.py
    python -m unittest discover tools/face_capture/tests

The rotation conventions are built here from scratch -- the matrices are multiplied out in
this file, not taken from the tool -- so a test that passes says the tool agrees with the
documented convention, not with itself.
"""

import contextlib
import io
import json
import math
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import face_capture as fc  # noqa: E402


# --------------------------------------------------------------------------------------
# Rotations built here, independently of the tool
# --------------------------------------------------------------------------------------


def matmul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def rot_x(angle):
    c, s = math.cos(angle), math.sin(angle)
    return [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]


def rot_y(angle):
    c, s = math.cos(angle), math.sin(angle)
    return [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]


def rot_z(angle):
    c, s = math.cos(angle), math.sin(angle)
    return [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]


def character_rotation(yaw, pitch, roll):
    """The engine's YXZ composition: yaw about +Y, then pitch about +X, then roll about +Z."""
    return matmul(rot_y(yaw), matmul(rot_x(pitch), rot_z(roll)))


def to_canonical(rotation):
    """A rotation in the character's space, put back into MediaPipe's canonical face space.

    The change of basis is `C = diag(-1, 1, -1)` and it is its own inverse, so the way back
    is the same conjugation as the way out.
    """
    c = (-1.0, 1.0, -1.0)
    return [[c[i] * rotation[i][j] * c[j] for j in range(3)] for i in range(3)]


def as_mediapipe_matrix(yaw, pitch, roll, translation=(0.03, -0.02, -45.0)):
    """A 4x4 facial transformation matrix, row-major, for a head at these engine angles."""
    rotation = to_canonical(character_rotation(yaw, pitch, roll))
    rows = [rotation[i] + [translation[i]] for i in range(3)]
    rows.append([0.0, 0.0, 0.0, 1.0])
    return [cell for row in rows for cell in row]


IDENTITY_MATRIX = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    0.0, 0.0, 0.0, 1.0,
]  # fmt: skip


# --------------------------------------------------------------------------------------


class TestCategoryMapping(unittest.TestCase):
    def test_names_are_mapped_by_name_and_neutral_is_dropped(self):
        row = fc.blendshape_row(
            {
                "_neutral": 0.9,
                "jawOpen": 0.25,
                "Mouth Smile Left": 0.5,
                "eyeBlinkRight": 1.0,
                "somethingElse": 1.0,
            }
        )
        self.assertEqual(len(row), 52)
        self.assertAlmostEqual(row[fc.COLUMNS.index("jawOpen") - 1], 0.25)
        self.assertAlmostEqual(row[fc.COLUMNS.index("mouthSmileLeft") - 1], 0.5)
        self.assertAlmostEqual(row[fc.COLUMNS.index("eyeBlinkRight") - 1], 1.0)
        # `_neutral` folds to `neutral`, which is no shape, and neither is a typo.
        self.assertEqual(sum(1 for value in row if value > 0.0), 3)

    def test_tongue_out_is_zero_because_mediapipe_has_no_tongue(self):
        # MediaPipe's model reports `_neutral` and 51 ARKit shapes; `tongueOut` is the one
        # ARKit name it does not have, and the column is written all the same.
        mediapipe_names = ["_neutral"] + [s for s in fc.ARKIT_SHAPES if s != "tongueOut"]
        self.assertEqual(len(mediapipe_names), 52)
        row = fc.blendshape_row({name: 0.5 for name in mediapipe_names})
        self.assertEqual(row[fc.ARKIT_SHAPES.index("tongueOut")], 0.0)
        self.assertEqual(sum(1 for value in row if value == 0.5), 51)

    def test_pairs_and_clamping(self):
        row = fc.blendshape_row([("jawOpen", 1.4), ("cheekPuff", -0.2)])
        self.assertEqual(row[fc.ARKIT_SHAPES.index("jawOpen")], 1.0)
        self.assertEqual(row[fc.ARKIT_SHAPES.index("cheekPuff")], 0.0)

    def test_the_folding_rule_matches_the_engines(self):
        self.assertEqual(fc.arkit_index("jaw_open"), fc.arkit_index("JawOpen"))
        self.assertEqual(fc.arkit_index("Mouth Smile Left"), fc.arkit_index("mouthSmileLeft"))
        self.assertIsNone(fc.arkit_index("_neutral"))
        self.assertIsNone(fc.arkit_index("mouthSmile_L"))


class TestColumns(unittest.TestCase):
    #: The contract, spelled out. The Rust reader lower-cases the header and folds the shape
    #: names, so this is one of several spellings it accepts -- but it is the one written.
    EXPECTED_HEADER = (
        "time,"
        "browDownLeft,browDownRight,browInnerUp,browOuterUpLeft,browOuterUpRight,"
        "cheekPuff,cheekSquintLeft,cheekSquintRight,eyeBlinkLeft,eyeBlinkRight,"
        "eyeLookDownLeft,eyeLookDownRight,eyeLookInLeft,eyeLookInRight,"
        "eyeLookOutLeft,eyeLookOutRight,eyeLookUpLeft,eyeLookUpRight,"
        "eyeSquintLeft,eyeSquintRight,eyeWideLeft,eyeWideRight,"
        "jawForward,jawLeft,jawOpen,jawRight,"
        "mouthClose,mouthDimpleLeft,mouthDimpleRight,mouthFrownLeft,mouthFrownRight,"
        "mouthFunnel,mouthLeft,mouthLowerDownLeft,mouthLowerDownRight,"
        "mouthPressLeft,mouthPressRight,mouthPucker,mouthRight,"
        "mouthRollLower,mouthRollUpper,mouthShrugLower,mouthShrugUpper,"
        "mouthSmileLeft,mouthSmileRight,mouthStretchLeft,mouthStretchRight,"
        "mouthUpperUpLeft,mouthUpperUpRight,noseSneerLeft,noseSneerRight,tongueOut,"
        "HeadYaw,HeadPitch,HeadRoll,"
        "LeftEyeYaw,LeftEyePitch,LeftEyeRoll,"
        "RightEyeYaw,RightEyePitch,RightEyeRoll"
    )

    def test_the_header_is_exactly_this(self):
        self.assertEqual(fc.HEADER, self.EXPECTED_HEADER)

    def test_the_columns_are_time_then_the_shapes_alphabetically_then_the_rotations(self):
        columns = self.EXPECTED_HEADER.split(",")
        self.assertEqual(len(columns), 62)
        self.assertEqual(columns[0], "time")
        shapes = columns[1:53]
        self.assertEqual(len(shapes), 52)
        self.assertEqual(shapes, sorted(shapes), "the shapes are alphabetical")
        self.assertEqual(len(set(shapes)), 52)
        self.assertEqual(
            columns[53:],
            [
                "HeadYaw",
                "HeadPitch",
                "HeadRoll",
                "LeftEyeYaw",
                "LeftEyePitch",
                "LeftEyeRoll",
                "RightEyeYaw",
                "RightEyePitch",
                "RightEyeRoll",
            ],
        )

    def test_numbers_are_six_decimals_and_never_minus_zero(self):
        self.assertEqual(fc.format_number(0.5), "0.500000")
        self.assertEqual(fc.format_number(-0.0), "0.000000")
        self.assertEqual(fc.format_number(-1e-9), "0.000000")
        self.assertEqual(fc.format_number(-0.25), "-0.250000")
        with self.assertRaises(ValueError):
            fc.format_number(float("nan"))


class TestHeadRotation(unittest.TestCase):
    def test_the_identity_matrix_is_a_face_at_rest(self):
        self.assertEqual(fc.head_angles(IDENTITY_MATRIX), (0.0, 0.0, 0.0))

    def test_known_angles_come_back(self):
        cases = [
            (0.0, 0.0, 0.0),
            (0.4, 0.0, 0.0),
            (0.0, -0.3, 0.0),
            (0.0, 0.0, 0.21),
            (0.35, -0.22, 0.13),
            (-1.1, 0.45, -0.6),
        ]
        for yaw, pitch, roll in cases:
            with self.subTest(angles=(yaw, pitch, roll)):
                matrix = as_mediapipe_matrix(yaw, pitch, roll)
                got = fc.head_angles(matrix)
                for expected, actual in zip((yaw, pitch, roll), got):
                    self.assertAlmostEqual(expected, actual, delta=1e-5)

    def test_a_matrix_of_rows_reads_the_same_as_a_flat_one(self):
        flat = as_mediapipe_matrix(0.2, 0.1, -0.05)
        rows = [flat[i * 4 : i * 4 + 4] for i in range(4)]
        self.assertEqual(fc.head_angles(flat), fc.head_angles(rows))

    def test_a_uniform_scale_is_not_a_rotation(self):
        # A fitted transform may be scaled; the angles must not care.
        flat = as_mediapipe_matrix(0.3, -0.2, 0.1)
        scaled = list(flat)
        for row in range(3):
            for column in range(3):
                scaled[row * 4 + column] *= 12.5
        for a, b in zip(fc.head_angles(flat), fc.head_angles(scaled)):
            self.assertAlmostEqual(a, b, delta=1e-9)

    def test_the_conversion_is_a_half_turn_about_y(self):
        # Equivalent statement of the same conjugation: yaw survives, pitch and roll flip.
        # If this and the matrix test both pass, the axis mapping is the documented one.
        yaw, pitch, roll = 0.3, -0.25, 0.4
        canonical = character_rotation(yaw, pitch, roll)  # read as if it were MediaPipe's
        flat = [0.0] * 16
        for i in range(3):
            for j in range(3):
                flat[i * 4 + j] = canonical[i][j]
        flat[15] = 1.0
        got = fc.head_angles(flat)
        for expected, actual in zip((yaw, -pitch, -roll), got):
            self.assertAlmostEqual(expected, actual, delta=1e-9)

    def test_a_matrix_with_no_rotation_is_refused(self):
        with self.assertRaises(ValueError):
            fc.head_angles([0.0] * 16)
        with self.assertRaises(ValueError):
            fc.head_angles([1.0, 2.0, 3.0])


class TestMirroring(unittest.TestCase):
    def test_sides_swap_and_the_middle_stays(self):
        row = fc.blendshape_row(
            {"mouthSmileLeft": 0.8, "eyeBlinkRight": 0.4, "jawOpen": 0.3, "mouthLeft": 0.6}
        )
        mirrored = fc.mirror_row(row)
        index = fc.ARKIT_SHAPES.index
        self.assertAlmostEqual(mirrored[index("mouthSmileRight")], 0.8)
        self.assertAlmostEqual(mirrored[index("mouthSmileLeft")], 0.0)
        self.assertAlmostEqual(mirrored[index("eyeBlinkLeft")], 0.4)
        self.assertAlmostEqual(mirrored[index("eyeBlinkRight")], 0.0)
        self.assertAlmostEqual(mirrored[index("jawOpen")], 0.3, msg="no side, no swap")
        self.assertAlmostEqual(mirrored[index("mouthRight")], 0.6, msg="a direction is a side")

    def test_every_shape_has_a_partner_and_mirroring_twice_is_nothing(self):
        for shape in fc.ARKIT_SHAPES:
            partner = fc.ARKIT_SHAPES[fc.MIRROR_PERMUTATION[fc.ARKIT_SHAPES.index(shape)]]
            if shape.endswith("Left"):
                self.assertEqual(partner, shape[:-4] + "Right")
            elif shape.endswith("Right"):
                self.assertEqual(partner, shape[:-5] + "Left")
            else:
                self.assertEqual(partner, shape)
        row = [i / 52.0 for i in range(52)]
        self.assertEqual(fc.mirror_row(fc.mirror_row(row)), row)

    def test_the_head_keeps_its_pitch_and_flips_its_yaw_and_roll(self):
        self.assertEqual(fc.mirror_angles((0.3, -0.2, 0.1)), (-0.3, -0.2, -0.1))

    def test_mirroring_a_capture_end_to_end(self):
        # A head turned to the subject's own left, seen in a mirror, is reported turned to
        # its right; --mirror puts it back.
        sample = fc.Sample(
            time=0.0,
            categories={"mouthSmileLeft": 0.9, "eyeLookOutRight": 1.0},
            matrix=as_mediapipe_matrix(-0.5, 0.2, -0.3),
        )
        plain = fc.frame_from_sample(sample)
        mirrored = fc.frame_from_sample(sample, mirror=True)
        index = fc.ARKIT_SHAPES.index
        self.assertAlmostEqual(plain.weights[index("mouthSmileLeft")], 0.9)
        self.assertAlmostEqual(mirrored.weights[index("mouthSmileRight")], 0.9)
        self.assertAlmostEqual(mirrored.head[0], 0.5, delta=1e-6)
        self.assertAlmostEqual(mirrored.head[1], 0.2, delta=1e-6, msg="pitch is not mirrored")
        self.assertAlmostEqual(mirrored.head[2], 0.3, delta=1e-6)
        # The eyes follow the swapped weights with no rule of their own: an out-looking right
        # eye in the mirror is an out-looking left eye in life.
        self.assertLess(plain.right_eye[0], 0.0, "the right eye looks out, to its own right")
        self.assertGreater(mirrored.left_eye[0], 0.0, "the left eye looks out, to its left")
        self.assertAlmostEqual(mirrored.right_eye[0], 0.0)


class TestEyeAngles(unittest.TestCase):
    def angles(self, **weights):
        return fc.eye_angles(fc.blendshape_row(weights))

    def test_looking_in_and_out(self):
        # Positive yaw turns towards the character's own left. The left eye is on the left,
        # so *in* -- towards the nose -- is towards the right, and negative.
        left_in, _ = self.angles(eyeLookInLeft=1.0)
        self.assertAlmostEqual(left_in[0], -fc.EYE_YAW_MAX, delta=1e-9)

        left_out, _ = self.angles(eyeLookOutLeft=1.0)
        self.assertAlmostEqual(left_out[0], fc.EYE_YAW_MAX, delta=1e-9)

        # The right eye is the other way round: *in* is towards the character's left.
        _, right_in = self.angles(eyeLookInRight=1.0)
        self.assertAlmostEqual(right_in[0], fc.EYE_YAW_MAX, delta=1e-9)

        _, right_out = self.angles(eyeLookOutRight=1.0)
        self.assertAlmostEqual(right_out[0], -fc.EYE_YAW_MAX, delta=1e-9)

    def test_both_eyes_agree_when_the_gaze_moves_together(self):
        # Looking to the subject's own left: the left eye looks out, the right looks in, and
        # both yaws are positive and equal.
        left, right = self.angles(eyeLookOutLeft=0.6, eyeLookInRight=0.6)
        self.assertAlmostEqual(left[0], right[0], delta=1e-9)
        self.assertGreater(left[0], 0.0)

        left, right = self.angles(eyeLookInLeft=0.6, eyeLookOutRight=0.6)
        self.assertAlmostEqual(left[0], right[0], delta=1e-9)
        self.assertLess(left[0], 0.0)

    def test_up_is_positive_for_both(self):
        left, right = self.angles(eyeLookUpLeft=1.0, eyeLookUpRight=0.5)
        self.assertAlmostEqual(left[1], fc.EYE_PITCH_MAX, delta=1e-9)
        self.assertAlmostEqual(right[1], 0.5 * fc.EYE_PITCH_MAX, delta=1e-9)
        left, right = self.angles(eyeLookDownLeft=1.0, eyeLookDownRight=1.0)
        self.assertAlmostEqual(left[1], -fc.EYE_PITCH_MAX, delta=1e-9)
        self.assertAlmostEqual(right[1], -fc.EYE_PITCH_MAX, delta=1e-9)

    def test_opposite_weights_cancel(self):
        left, _ = self.angles(eyeLookInLeft=0.4, eyeLookOutLeft=0.4)
        self.assertAlmostEqual(left[0], 0.0, delta=1e-12)

    def test_the_maxima_are_the_documented_ones(self):
        self.assertAlmostEqual(math.degrees(fc.EYE_YAW_MAX), 30.0)
        self.assertAlmostEqual(math.degrees(fc.EYE_PITCH_MAX), 25.0)


class TestSmoothing(unittest.TestCase):
    def step(self, factor, count, interval=1.0 / 60.0):
        """A step from a rest face to a wide-open jaw, `count` frames of it."""
        jaw = fc.ARKIT_SHAPES.index("jawOpen")
        samples = [fc.Sample(time=0.0, categories={"jawOpen": 0.0})]
        samples += [
            fc.Sample(time=(i + 1) * interval, categories={"jawOpen": 1.0})
            for i in range(count)
        ]
        take = fc.build_take(samples, smooth=factor)
        return [frame.weights[jaw] for frame in take.frames]

    def test_a_step_is_followed_geometrically(self):
        self.assertEqual(self.step(0.0, 3), [0.0, 1.0, 1.0, 1.0])
        values = self.step(0.5, 3)
        self.assertEqual(values[0], 0.0)
        for expected, actual in zip([0.5, 0.75, 0.875], values[1:]):
            self.assertAlmostEqual(expected, actual, delta=1e-12)

    def test_the_factor_is_per_sixtieth_of_a_second(self):
        # Half the rate, so one frame of it should land where two frames at 60 did.
        slow = self.step(0.5, 1, interval=1.0 / 30.0)
        self.assertAlmostEqual(slow[1], 0.75, delta=1e-12)

    def test_the_retention_curve(self):
        self.assertEqual(fc.smoothing_retention(0.0, 1.0 / 60.0), 0.0)
        self.assertEqual(fc.smoothing_retention(1.0, 1.0 / 60.0), 1.0)
        self.assertAlmostEqual(fc.smoothing_retention(0.5, 1.0 / 60.0), 0.5)
        self.assertAlmostEqual(fc.smoothing_retention(0.5, 1.0 / 30.0), 0.25)
        self.assertEqual(fc.smoothing_retention(0.5, 0.0), 1.0, "no time, no new value")

    def test_angles_are_smoothed_too(self):
        samples = [
            fc.Sample(time=0.0, categories={"jawOpen": 0.0}, matrix=IDENTITY_MATRIX),
            fc.Sample(
                time=1.0 / 60.0,
                categories={"jawOpen": 0.0},
                matrix=as_mediapipe_matrix(0.4, 0.0, 0.0),
            ),
        ]
        take = fc.build_take(samples, smooth=0.5)
        self.assertAlmostEqual(take.frames[1].head[0], 0.2, delta=1e-6)


class TestMissingFaces(unittest.TestCase):
    def test_a_frame_with_no_face_repeats_the_one_before(self):
        samples = [
            fc.Sample(time=0.0),
            fc.Sample(time=0.1, categories={"jawOpen": 0.4}, matrix=as_mediapipe_matrix(0.2, 0, 0)),
            fc.Sample(time=0.2),
            fc.Sample(time=0.3),
            fc.Sample(time=0.4, categories={"jawOpen": 0.1}),
        ]
        take = fc.build_take(samples)
        jaw = fc.ARKIT_SHAPES.index("jawOpen")
        self.assertEqual(take.missing, 3)
        self.assertEqual(take.frames[0].weights, (0.0,) * 52, "the first frames rest")
        self.assertEqual(take.frames[0].head, (0.0, 0.0, 0.0))
        self.assertAlmostEqual(take.frames[1].weights[jaw], 0.4)
        for held in (2, 3):
            self.assertAlmostEqual(take.frames[held].weights[jaw], 0.4)
            self.assertAlmostEqual(take.frames[held].head[0], take.frames[1].head[0])
            self.assertEqual(take.frames[held].time, samples[held].time, "at its own time")
        self.assertAlmostEqual(take.frames[4].weights[jaw], 0.1)

    def test_a_held_frame_is_not_smoothed_away(self):
        samples = [
            fc.Sample(time=0.0, categories={"jawOpen": 1.0}),
            fc.Sample(time=1.0 / 60.0),
        ]
        take = fc.build_take(samples, smooth=0.5)
        jaw = fc.ARKIT_SHAPES.index("jawOpen")
        self.assertEqual(take.frames[1].weights[jaw], 1.0)


class TestFromJson(unittest.TestCase):
    TWO_FRAMES = [
        {
            "t": 0.0,
            "blendshapes": {"_neutral": 0.7, "jawOpen": 0.25, "eyeLookOutLeft": 0.5},
            "matrix": None,
        },
        {
            "t": 0.5,
            "blendshapes": {"jawOpen": 0.5, "mouthSmileRight": 1.0},
            "matrix": [
                1.0, 0.0, 0.0, 0.0,
                0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0,
                0.0, 0.0, 0.0, 1.0,
            ],  # fmt: skip
        },
    ]

    def run_tool(self, frames, extra=()):
        """`--from-json` end to end, returning the bytes of the file it wrote."""
        with tempfile.TemporaryDirectory() as directory:
            source = os.path.join(directory, "frames.json")
            out = os.path.join(directory, "take01.csv")
            with open(source, "w", encoding="utf-8") as file:
                json.dump(frames, file)
            printed = io.StringIO()
            with contextlib.redirect_stdout(printed):
                code = fc.main(["--from-json", source, "--out", out, *extra])
            self.assertEqual(code, 0, printed.getvalue())
            with open(out, "rb") as file:
                return file.read(), printed.getvalue()

    def expected_text(self):
        columns = TestColumns.EXPECTED_HEADER.split(",")
        rows = []
        for time, weights, rotations in (
            (
                "0.000000",
                {"jawOpen": "0.250000", "eyeLookOutLeft": "0.500000"},
                {"LeftEyeYaw": "0.261799"},
            ),
            (
                "0.500000",
                {"jawOpen": "0.500000", "mouthSmileRight": "1.000000"},
                {},
            ),
        ):
            cells = ["0.000000"] * len(columns)
            cells[0] = time
            for name, value in {**weights, **rotations}.items():
                cells[columns.index(name)] = value
            rows.append(",".join(cells))
        return TestColumns.EXPECTED_HEADER + "\n" + rows[0] + "\n" + rows[1] + "\n"

    def test_two_frames_write_exactly_this(self):
        # 0.5 of eyeLookOutLeft is half of 30 degrees of yaw, towards the character's left:
        # radians(15) = 0.2617993877991494, six decimals 0.261799.
        written, printed = self.run_tool(self.TWO_FRAMES)
        self.assertEqual(written.decode("utf-8"), self.expected_text())
        self.assertNotIn(b"\r", written, "LF endings on every platform")
        self.assertIn("frames           2", printed)
        self.assertIn("without a face   0", printed)
        self.assertIn("ackee facecap", printed)

    def test_running_twice_gives_the_same_bytes(self):
        first, _ = self.run_tool(self.TWO_FRAMES)
        second, _ = self.run_tool(self.TWO_FRAMES)
        self.assertEqual(first, second)
        # Half a second apart, 0.6 per sixtieth is 0.6 ** 30, which is nothing at six
        # decimals: the filter is quoted against time, not against frames.
        self.assertEqual(self.run_tool(self.TWO_FRAMES, extra=["--smooth", "0.6"])[0], first)

        dense = [
            {"t": i / 60.0, "blendshapes": {"jawOpen": 0.0 if i == 0 else 1.0}}
            for i in range(4)
        ]
        plain, _ = self.run_tool(dense)
        smoothed_once, _ = self.run_tool(dense, extra=["--smooth", "0.6"])
        smoothed_twice, _ = self.run_tool(dense, extra=["--smooth", "0.6"])
        self.assertEqual(smoothed_once, smoothed_twice, "two runs, the same bytes")
        self.assertNotEqual(plain, smoothed_once, "and --smooth did something")

    def test_a_frame_with_no_face_is_counted(self):
        frames = [
            {"t": 0.0, "blendshapes": {"jawOpen": 1.0}},
            {"t": 0.1, "blendshapes": None},
            {"t": 0.2},
        ]
        written, printed = self.run_tool(frames)
        self.assertIn("without a face   2", printed)
        rows = written.decode("utf-8").splitlines()[1:]
        jaw = TestColumns.EXPECTED_HEADER.split(",").index("jawOpen")
        self.assertEqual([row.split(",")[jaw] for row in rows], ["1.000000"] * 3)

    def test_a_broken_dump_is_refused_clearly(self):
        with self.assertRaises(ValueError):
            fc.samples_from_json({"t": 0.0})
        with self.assertRaises(ValueError):
            fc.samples_from_json([{"blendshapes": {}}])
        with self.assertRaises(ValueError):
            fc.samples_from_json([{"t": 0.0, "matrix": 7}])
        self.assertEqual(fc.samples_from_json([]), [])

    def test_time_is_accepted_for_t(self):
        samples = fc.samples_from_json([{"time": 1.5, "blendshapes": {"jawOpen": 0.2}}])
        self.assertEqual(samples[0].time, 1.5)


class TestCommandLine(unittest.TestCase):
    def check_error(self, argv):
        stderr = io.StringIO()
        with contextlib.redirect_stderr(stderr):
            with self.assertRaises(SystemExit):
                fc.main(argv)
        return stderr.getvalue()

    def test_a_source_is_required_and_only_one(self):
        self.check_error(["--out", "x.csv"])
        self.check_error(["--out", "x.csv", "--camera", "0", "--video", "clip.mp4"])

    def test_a_model_is_required_for_a_real_capture(self):
        message = self.check_error(["--camera", "0", "--out", "x.csv"])
        self.assertIn("--model", message)

    def test_smooth_is_a_fraction(self):
        self.check_error(["--from-json", "f.json", "--out", "x.csv", "--smooth", "1.5"])

    def test_the_tool_imports_without_mediapipe_or_opencv(self):
        # The point of the lazy imports: this test file has just used every function that
        # matters, and neither package is installed here.
        self.assertNotIn("mediapipe", sys.modules)
        self.assertNotIn("cv2", sys.modules)
        with self.assertRaises(fc.MissingDependency) as caught:
            fc._require("a_package_that_is_not_installed", "nothing", "This")
        self.assertIn("pip install nothing", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
