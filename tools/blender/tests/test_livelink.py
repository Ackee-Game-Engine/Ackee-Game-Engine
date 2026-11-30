# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Technologies LLC
"""Unit tests for the live link's side of the protocol, without Blender.

    python tools/blender/tests/test_livelink.py

A fake editor listens on a real localhost socket, so the framing, the token
check and the answer are exercised end to end the way the editor sees them.
"""

import json
import os
import socket
import struct
import sys
import tempfile
import threading
import unittest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import ackee_livelink as link  # noqa: E402


def write_endpoint(project, port, token="secret"):
    os.makedirs(os.path.join(project, ".ackee"), exist_ok=True)
    with open(os.path.join(project, link.ENDPOINT_FILE), "w", encoding="utf-8") as handle:
        json.dump({"version": 1, "port": port, "token": token, "pid": 1, "project": project}, handle)


class FakeEditor:
    """Accepts one request, keeps what arrived and answers as the editor would."""

    def __init__(self, token="secret"):
        self.token = token
        self.server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self.server.bind(("127.0.0.1", 0))
        self.server.listen(1)
        self.port = self.server.getsockname()[1]
        self.header = None
        self.files = {}
        self.thread = threading.Thread(target=self._serve, daemon=True)
        self.thread.start()

    def _serve(self):
        conn, _ = self.server.accept()
        with conn:
            self.header = link.read_frame(conn.recv)
            for entry in self.header["files"]:
                self.files[entry["path"]] = link._read_exact(conn.recv, entry["size"])
            if self.header["token"] != self.token:
                answer = {"ok": False, "error": "the token does not match .ackee/livelink.json"}
            else:
                folder = self.header["folder"]
                answer = {"ok": True, "model": f"{folder}/{self.header['name']}.glb",
                          "reimported": False, "warnings": []}
            conn.sendall(link.frame(json.dumps(answer).encode("utf-8")))
        self.server.close()


class TestFraming(unittest.TestCase):
    def test_a_request_is_magic_length_header_then_files(self):
        request = link.build_request("t", "Crate", "props", [("Crate.glb", b"GLB!"), ("x.ron", b"()")])
        self.assertEqual(request[:4], b"ACKL")
        (length,) = struct.unpack("<I", request[4:8])
        header = json.loads(request[8 : 8 + length])
        self.assertEqual(header["version"], 1)
        self.assertEqual(header["files"], [{"path": "Crate.glb", "size": 4}, {"path": "x.ron", "size": 2}])
        self.assertEqual(request[8 + length :], b"GLB!()")

    def test_the_header_bytes_do_not_depend_on_dict_order(self):
        a = link.build_request("t", "A", "f", [("A.glb", b"1")])
        b = link.build_request("t", "A", "f", [("A.glb", b"1")])
        self.assertEqual(a, b)

    def test_the_model_comes_first(self):
        with self.assertRaises(link.LiveLinkError):
            link.build_request("t", "A", "f", [("A.ron", b"")])

    def test_paths_and_names_are_checked(self):
        with self.assertRaises(link.LiveLinkError):
            link.build_request("t", "A", "f", [("A.glb", b""), ("../evil.ron", b"")])
        with self.assertRaises(link.LiveLinkError):
            link.check_name("a/b")
        with self.assertRaises(link.LiveLinkError):
            link.check_name("..")
        with self.assertRaises(link.LiveLinkError):
            link.check_folder("../outside")
        self.assertEqual(link.check_folder("models\\blender/"), "models/blender")
        self.assertEqual(link.check_folder(""), link.DEFAULT_FOLDER)


class TestEndpoint(unittest.TestCase):
    def test_no_editor_says_how_to_start_one(self):
        with tempfile.TemporaryDirectory() as project:
            with self.assertRaises(link.LiveLinkError) as caught:
                link.read_endpoint(project)
            self.assertIn("Live link", str(caught.exception))

    def test_asset_directory_is_the_scenes(self):
        with tempfile.TemporaryDirectory() as project:
            with open(os.path.join(project, "ackee.toml"), "w", encoding="utf-8") as handle:
                handle.write('[project]\nname = "x"\n\n[game]\nscene = "../x_assets/level.ron"\n')
            expected = os.path.normpath(os.path.join(project, "..", "x_assets"))
            self.assertEqual(link.asset_directory(project), expected)


class TestRoundTrip(unittest.TestCase):
    def test_the_editor_receives_the_files_and_answers(self):
        editor = FakeEditor()
        with tempfile.TemporaryDirectory() as project:
            write_endpoint(project, editor.port)
            answer = link.send(project, "Crate", [("Crate.glb", b"glTF...")], "models/blender")
        editor.thread.join(5)
        self.assertEqual(answer["model"], "models/blender/Crate.glb")
        self.assertEqual(editor.files, {"Crate.glb": b"glTF..."})
        self.assertTrue(editor.header["place"])

    def test_a_wrong_token_is_refused_with_the_editors_words(self):
        editor = FakeEditor(token="other")
        with tempfile.TemporaryDirectory() as project:
            write_endpoint(project, editor.port, token="secret")
            with self.assertRaises(link.LiveLinkError) as caught:
                link.send(project, "Crate", [("Crate.glb", b"x")])
        editor.thread.join(5)
        self.assertIn("token", str(caught.exception))


if __name__ == "__main__":
    unittest.main()
