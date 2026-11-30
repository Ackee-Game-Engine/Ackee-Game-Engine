# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Technologies LLC
"""Unit tests for the file formats the Ackee character add-on writes.

These run under the system Python, without Blender:

    python tools/blender/tests/test_ackhair.py
    python -m unittest discover tools/blender/tests
"""

import os
import struct
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import ackee_character as ack  # noqa: E402


class TestFloatFormatting(unittest.TestCase):
    def test_always_has_a_decimal_point(self):
        self.assertEqual(ack.fmt_float(1), "1.0")
        self.assertEqual(ack.fmt_float(0), "0.0")
        self.assertEqual(ack.fmt_float(-2.0), "-2.0")

    def test_trailing_zeros_go(self):
        self.assertEqual(ack.fmt_float(0.4), "0.4")
        self.assertEqual(ack.fmt_float(0.0125), "0.0125")
        self.assertEqual(ack.fmt_float(0.15), "0.15")

    def test_six_decimal_places(self):
        self.assertEqual(ack.fmt_float(1.0 / 3.0), "0.333333")

    def test_strings_are_escaped(self):
        self.assertEqual(ack.ron_string('a"b\\c'), '"a\\"b\\\\c"')


class TestArkitNames(unittest.TestCase):
    def test_there_are_fifty_two(self):
        self.assertEqual(len(ack.ARKIT_SHAPES), 52)
        self.assertEqual(len(set(ack.ARKIT_SHAPES)), 52)

    def test_they_are_alphabetical(self):
        self.assertEqual(list(ack.ARKIT_SHAPES), sorted(ack.ARKIT_SHAPES))

    def test_folding_removes_case_and_separators(self):
        for name in ("Jaw_Open", "jawOpen", "JAW OPEN", "jaw.open", "jaw-open"):
            self.assertEqual(ack.fold_name(name), "jawopen")

    def test_matching_maps_the_file_name_to_the_arkit_name(self):
        matched, missing = ack.match_arkit_shapes(
            ["Jaw_Open", "JAW OPEN", "eyeBlink_L", "Wrinkle"]
        )
        self.assertEqual(
            matched, {"JAW OPEN": "jawOpen", "Jaw_Open": "jawOpen"}
        )
        self.assertNotIn("Wrinkle", matched)
        self.assertNotIn("jawOpen", missing)
        self.assertIn("eyeBlinkLeft", missing)
        self.assertEqual(len(missing), 51)

    def test_a_full_rig_misses_nothing(self):
        matched, missing = ack.match_arkit_shapes(list(ack.ARKIT_SHAPES))
        self.assertEqual(len(matched), 52)
        self.assertEqual(missing, [])

    def test_missing_is_sorted(self):
        _matched, missing = ack.match_arkit_shapes([])
        self.assertEqual(missing, sorted(ack.ARKIT_SHAPES))

    def test_shapes_ron(self):
        matched, _missing = ack.match_arkit_shapes(["Jaw_Open", "Mouth Smile Left"])
        text = ack.write_shapes_ron(matched, ["tongueOut"])
        self.assertEqual(
            text,
            "(\n"
            "    shapes: {\n"
            '        "Jaw_Open": "jawOpen",\n'
            '        "Mouth Smile Left": "mouthSmileLeft",\n'
            "    },\n"
            "    missing: [\n"
            '        "tongueOut",\n'
            "    ],\n"
            ")\n",
        )


class TestLodGrouping(unittest.TestCase):
    def test_suffix_forms(self):
        self.assertEqual(ack.parse_lod_name("Body_LOD0"), ("Body", 0))
        self.assertEqual(ack.parse_lod_name("Head.LOD1"), ("Head", 1))
        self.assertEqual(ack.parse_lod_name("cape-lod2"), ("cape", 2))
        self.assertEqual(ack.parse_lod_name("BodyLOD3"), ("Body", 3))
        self.assertEqual(ack.parse_lod_name("Body lod12"), ("Body", 12))

    def test_names_without_a_suffix(self):
        self.assertIsNone(ack.parse_lod_name("Body"))
        self.assertIsNone(ack.parse_lod_name("LOD0"))
        self.assertIsNone(ack.parse_lod_name("Body_LOD"))

    def test_default_screen_heights_halve_after_the_table(self):
        self.assertEqual(ack.default_screen_height(0), 1.0)
        self.assertEqual(ack.default_screen_height(1), 0.4)
        self.assertEqual(ack.default_screen_height(2), 0.15)
        self.assertEqual(ack.default_screen_height(3), 0.05)
        self.assertEqual(ack.default_screen_height(4), 0.025)
        self.assertEqual(ack.default_screen_height(5), 0.0125)

    def test_grouping_sorts_and_drops_meshes_without_a_suffix(self):
        levels = ack.group_lods(
            [
                ("Head_LOD0", "HeadMesh", None),
                ("Body_LOD0", "BodyMesh", None),
                ("Body_LOD1", "BodyMesh_low", None),
                ("Eyes", "EyesMesh", None),
            ]
        )
        self.assertEqual(
            levels,
            [
                {"level": 0, "meshes": ["BodyMesh", "HeadMesh"], "screen_height": 1.0},
                {"level": 1, "meshes": ["BodyMesh_low"], "screen_height": 0.4},
            ],
        )

    def test_a_custom_property_overrides_the_screen_height(self):
        levels = ack.group_lods(
            [("Body_LOD1", "BodyMesh_low", 0.6), ("Head_LOD1", "HeadMesh_low", None)]
        )
        self.assertEqual(levels[0]["screen_height"], 0.6)

    def test_the_first_mesh_in_order_wins_the_override(self):
        levels = ack.group_lods(
            [("B_LOD1", "Beta", 0.3), ("A_LOD1", "Alpha", 0.7)]
        )
        self.assertEqual(levels[0]["meshes"], ["Alpha", "Beta"])
        self.assertEqual(levels[0]["screen_height"], 0.7)

    def test_lods_ron(self):
        text = ack.write_lods_ron(
            [
                {"level": 0, "meshes": ["Body", "Head"], "screen_height": 1.0},
                {"level": 1, "meshes": ["Body_low"], "screen_height": 0.4},
            ]
        )
        self.assertEqual(
            text,
            "(\n"
            "    levels: [\n"
            '        (level: 0, meshes: ["Body", "Head"], screen_height: 1.0),\n'
            '        (level: 1, meshes: ["Body_low"], screen_height: 0.4),\n'
            "    ],\n"
            ")\n",
        )


class TestClothRon(unittest.TestCase):
    def test_defaults(self):
        region = ack.ClothRegion(mesh="Cape")
        self.assertEqual(
            ack.write_cloth_ron([region]),
            "(\n"
            "    regions: [\n"
            '        (mesh: "Cape", stiffness: 0.9, bending: 0.2, damping: 0.02, '
            "max_distance: 0.15, self_collision: false, wind: 1.0),\n"
            "    ],\n"
            ")\n",
        )

    def test_regions_are_sorted_and_booleans_are_ron(self):
        text = ack.write_cloth_ron(
            [
                ack.ClothRegion(mesh="Skirt", self_collision=True),
                ack.ClothRegion(mesh="Cape"),
            ]
        )
        self.assertLess(text.index('"Cape"'), text.index('"Skirt"'))
        self.assertIn("self_collision: true", text)


class TestCoordinates(unittest.TestCase):
    def test_blender_z_up_becomes_gltf_y_up(self):
        self.assertEqual(ack.to_gltf_space((1.0, 2.0, 3.0)), (1.0, 3.0, -2.0))
        self.assertEqual(ack.to_gltf_space((0.0, -1.0, 0.0)), (0.0, 0.0, 1.0))


class TestAckhair(unittest.TestCase):
    def strands(self):
        return [
            [(0.0, 0.0, 0.0), (0.0, 0.1, 0.0), (0.0, 0.2, 0.0)],
            [(1.0, 0.0, 0.0), (1.0, 0.1, 0.0)],
        ]

    def test_header_layout(self):
        data = ack.pack_ackhair(self.strands())
        self.assertEqual(data[0:8], b"ACKHAIR\0")
        self.assertEqual(struct.unpack_from("<I", data, 8)[0], 1)
        self.assertEqual(struct.unpack_from("<I", data, 12)[0], 2)   # strands
        self.assertEqual(struct.unpack_from("<I", data, 16)[0], 5)   # points
        self.assertAlmostEqual(struct.unpack_from("<f", data, 20)[0], 0.00008, places=7)
        self.assertAlmostEqual(struct.unpack_from("<f", data, 24)[0], 0.00002, places=7)
        self.assertAlmostEqual(struct.unpack_from("<f", data, 28)[0], 0.4, places=6)
        self.assertAlmostEqual(struct.unpack_from("<f", data, 32)[0], 0.1, places=6)
        self.assertEqual(struct.unpack_from("<I", data, 36)[0], 16)
        root = struct.unpack_from("<3f", data, 40)
        tip = struct.unpack_from("<3f", data, 52)
        for got, want in zip(root, (0.09, 0.05, 0.03)):
            self.assertAlmostEqual(got, want, places=6)
        for got, want in zip(tip, (0.20, 0.12, 0.07)):
            self.assertAlmostEqual(got, want, places=6)

    def test_size_is_exact(self):
        data = ack.pack_ackhair(self.strands())
        self.assertEqual(len(data), 64 + 4 * 2 + 12 * 5)

    def test_first_point_is_strictly_increasing_and_starts_at_zero(self):
        data = ack.pack_ackhair(self.strands())
        first = struct.unpack_from("<2I", data, 64)
        self.assertEqual(first, (0, 3))

    def test_positions_round_trip(self):
        strands = self.strands()
        data = ack.pack_ackhair(strands)
        offset = 64 + 4 * len(strands)
        flat = struct.unpack_from("<15f", data, offset)
        expected = [value for strand in strands for point in strand for value in point]
        for got, want in zip(flat, expected):
            self.assertAlmostEqual(got, want, places=6)

    def test_a_reader_can_slice_the_strands_back_out(self):
        strands = self.strands()
        data = ack.pack_ackhair(strands)
        strand_count, point_count = struct.unpack_from("<2I", data, 12)
        first = struct.unpack_from(f"<{strand_count}I", data, 64)
        positions = struct.unpack_from(
            f"<{3 * point_count}f", data, 64 + 4 * strand_count
        )
        read_back = []
        for index in range(strand_count):
            start = first[index]
            end = first[index + 1] if index + 1 < strand_count else point_count
            read_back.append(
                [tuple(positions[3 * i: 3 * i + 3]) for i in range(start, end)]
            )
        self.assertEqual([len(strand) for strand in read_back], [3, 2])
        self.assertAlmostEqual(read_back[1][0][0], 1.0, places=6)

    def test_parameters_from_custom_properties_reach_the_header(self):
        params = ack.HairParams(
            root_width=0.0002,
            tip_width=0.00005,
            clump=0.75,
            frizz=0.25,
            children=32,
            root_colour=(0.5, 0.25, 0.125),
            tip_colour=(1.0, 0.5, 0.25),
        )
        data = ack.pack_ackhair(self.strands(), params)
        self.assertAlmostEqual(struct.unpack_from("<f", data, 28)[0], 0.75, places=6)
        self.assertEqual(struct.unpack_from("<I", data, 36)[0], 32)
        self.assertEqual(struct.unpack_from("<3f", data, 40), (0.5, 0.25, 0.125))

    def test_a_short_strand_is_refused(self):
        with self.assertRaises(ValueError):
            ack.pack_ackhair([[(0.0, 0.0, 0.0)]])

    def test_no_strands_is_a_header_only_file(self):
        data = ack.pack_ackhair([])
        self.assertEqual(len(data), 64)
        self.assertEqual(struct.unpack_from("<2I", data, 12), (0, 0))

    def test_the_writer_is_deterministic(self):
        self.assertEqual(
            ack.pack_ackhair(self.strands()), ack.pack_ackhair(self.strands())
        )

    def test_groom_file_names_are_safe(self):
        self.assertEqual(ack.groom_file_name("hero", "Hair"), "hero.Hair.ackhair")
        self.assertEqual(
            ack.groom_file_name("hero", "Hair Curves/2"), "hero.Hair_Curves_2.ackhair"
        )


class TestGltfSettings(unittest.TestCase):
    def test_the_settings_the_importer_wants(self):
        settings, dropped = ack.gltf_settings()
        self.assertEqual(dropped, [])
        self.assertEqual(settings["export_format"], "GLB")
        self.assertTrue(settings["export_yup"])
        self.assertTrue(settings["use_selection"])
        self.assertTrue(settings["export_skins"])
        self.assertTrue(settings["export_all_influences"])
        self.assertTrue(settings["export_morph_normal"])
        self.assertTrue(settings["export_tangents"])
        self.assertTrue(settings["export_attributes"])
        self.assertTrue(settings["export_extras"])
        self.assertEqual(settings["export_materials"], "EXPORT")

    def test_options_this_blender_does_not_know_are_dropped(self):
        known = set(ack.GLTF_SETTINGS) - {"export_nla_strips"}
        settings, dropped = ack.gltf_settings(known)
        self.assertNotIn("export_nla_strips", settings)
        self.assertEqual(dropped, ["export_nla_strips"])


class TestReport(unittest.TestCase):
    def test_joint_counts(self):
        report = ack.Report()
        ack.check_joint_count(report, 150)
        self.assertEqual(report.lines, [])

        report = ack.Report()
        ack.check_joint_count(report, 200)
        self.assertEqual(report.warnings, 1)
        self.assertIn("Downlevel", report.lines[0])

        report = ack.Report()
        ack.check_joint_count(report, 300)
        self.assertEqual(report.errors, 1)
        self.assertIn("300", report.lines[0])

    def test_influences(self):
        report = ack.Report()
        ack.check_influences(report, 8)
        self.assertEqual(report.lines, [])
        ack.check_influences(report, 9)
        self.assertEqual(report.warnings, 1)


if __name__ == "__main__":
    unittest.main()
