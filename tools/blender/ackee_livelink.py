# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Ackee Technologies LLC
#
# This file is part of the Ackee add-on for Blender. It is licensed
# GPL-3.0-or-later; see the LICENSE file beside it. It shares no code with the
# Ackee engine and talks to it only through the protocol described in
# docs/book/src/reference/live-link.md.
"""Send models from Blender to a running Ackee editor.

"Export to Ackee" writes the selection as a glTF binary into a project's asset
directory. "Live link" sends it to an editor instead, over a socket on this
machine, every time the .blend is saved or the button is pressed; the editor
imports it and updates the model in the scene where it already stands.

The protocol is framed bytes on a localhost TCP socket (see the book's "Live
link protocol" page). Everything that decides those bytes is a plain function
below that does not need Blender, so the protocol is tested with the system
Python:

    python tools/blender/tests/test_livelink.py
"""

import json
import os
import re
import socket
import struct
import tempfile

try:  # pragma: no cover - exercised inside Blender only
    import bpy
    from bpy.props import BoolProperty, StringProperty
    from bpy.types import Operator, Panel, PropertyGroup
    from bpy.app.handlers import persistent
except ImportError:  # pragma: no cover - the path the unit tests take
    bpy = None

    def _stub_property(*_args, **_kwargs):
        return None

    def persistent(function):
        return function

    BoolProperty = _stub_property
    StringProperty = _stub_property
    Operator = object
    Panel = object
    PropertyGroup = object

# ---------------------------------------------------------------------------
# The protocol
# ---------------------------------------------------------------------------

PROTOCOL_VERSION = 1
MAGIC = b"ACKL"
MAX_HEADER = 65536
MAX_PAYLOAD = 1 << 30
ENDPOINT_FILE = os.path.join(".ackee", "livelink.json")
DEFAULT_FOLDER = "live_link"
ANSWER_TIMEOUT = 30.0

_NAME = re.compile(r"^[A-Za-z0-9_\-. ]+$")


class LiveLinkError(Exception):
    """Something the user has to fix: no editor, a wrong project, a bad name."""


def read_endpoint(project):
    """Reads `<project>/.ackee/livelink.json`: the port and the token."""
    path = os.path.join(project, ENDPOINT_FILE)
    try:
        with open(path, "r", encoding="utf-8") as handle:
            endpoint = json.load(handle)
    except FileNotFoundError:
        raise LiveLinkError(
            "no editor is listening for this project: turn the live link on in "
            "the editor (Edit > Preferences > Live link) and try again"
        ) from None
    except (OSError, ValueError) as error:
        raise LiveLinkError(f"cannot read {path}: {error}") from None
    if endpoint.get("version") != PROTOCOL_VERSION:
        raise LiveLinkError(
            f"the editor speaks live link version {endpoint.get('version')}, "
            f"this add-on speaks {PROTOCOL_VERSION}"
        )
    for key in ("port", "token"):
        if key not in endpoint:
            raise LiveLinkError(f"{path} has no {key}")
    return endpoint


def check_name(name):
    """A model name the editor will take: letters, digits, `_ - .` and spaces."""
    name = name.strip()
    # A name of dots alone would name a folder (`.` or `..`) rather than a model.
    if not name or not _NAME.match(name) or set(name) == {"."}:
        raise LiveLinkError(
            f"'{name}' cannot name a model: use letters, digits, spaces, _ - and ."
        )
    return name


def check_folder(folder):
    """An asset-relative folder with forward slashes that stays inside the assets."""
    folder = (folder or DEFAULT_FOLDER).replace("\\", "/").strip("/")
    parts = folder.split("/")
    if not folder or any(part in ("", ".", "..") for part in parts) or ":" in folder:
        raise LiveLinkError(f"'{folder}' is not a folder inside the asset directory")
    return folder


def asset_directory(project):
    """The project's asset directory: the directory of the startup scene that
    `ackee.toml`'s `[game] scene` names. Blender 4.2 and newer ship Python 3.11,
    whose standard library reads TOML."""
    import tomllib

    manifest = os.path.join(project, "ackee.toml")
    try:
        with open(manifest, "rb") as handle:
            parsed = tomllib.load(handle)
    except FileNotFoundError:
        raise LiveLinkError("pick the project folder, the one with ackee.toml") from None
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise LiveLinkError(f"cannot read {manifest}: {error}") from None
    scene = parsed.get("game", {}).get("scene")
    if not scene:
        raise LiveLinkError("the project has no [game] scene, so it has no asset directory")
    return os.path.normpath(os.path.join(project, os.path.dirname(scene)))


def build_request(token, name, folder, files, place=True):
    """The bytes of one request. `files` is a list of (relative path, bytes), the
    model's .glb first."""
    if not files or not files[0][0].lower().endswith(".glb"):
        raise LiveLinkError("the first file of a send must be the model's .glb")
    entries = []
    total = 0
    for path, data in files:
        path = path.replace("\\", "/")
        if path.startswith("/") or ".." in path.split("/") or ":" in path:
            raise LiveLinkError(f"'{path}' must be a relative path")
        entries.append({"path": path, "size": len(data)})
        total += len(data)
    if total > MAX_PAYLOAD:
        raise LiveLinkError("a send is limited to 1 GiB")
    header = {
        "version": PROTOCOL_VERSION,
        "token": token,
        "name": check_name(name),
        "folder": check_folder(folder),
        "place": bool(place),
        "files": entries,
    }
    encoded = json.dumps(header, sort_keys=True, separators=(",", ":")).encode("utf-8")
    if len(encoded) > MAX_HEADER:
        raise LiveLinkError("the request header is too long")
    return frame(encoded) + b"".join(data for _, data in files)


def frame(body):
    """`ACKL`, the body's length as a little-endian u32, the body."""
    return MAGIC + struct.pack("<I", len(body)) + body


def read_frame(stream_read):
    """Reads one framed JSON value with `stream_read(n) -> bytes`."""
    head = _read_exact(stream_read, 8)
    if head[:4] != MAGIC:
        raise LiveLinkError("the editor answered with something that is not the live link")
    (length,) = struct.unpack("<I", head[4:])
    if length > MAX_HEADER:
        raise LiveLinkError("the editor's answer is too long")
    return json.loads(_read_exact(stream_read, length).decode("utf-8"))


def _read_exact(stream_read, count):
    data = b""
    while len(data) < count:
        chunk = stream_read(count - len(data))
        if not chunk:
            raise LiveLinkError("the editor closed the connection before answering")
        data += chunk
    return data


def send(project, name, files, folder=DEFAULT_FOLDER, place=True, timeout=ANSWER_TIMEOUT):
    """Sends a model to the editor listening for `project` and returns its answer.
    Raises LiveLinkError with the editor's own message when it refuses."""
    endpoint = read_endpoint(project)
    request = build_request(endpoint["token"], name, folder, files, place)
    try:
        with socket.create_connection(("127.0.0.1", int(endpoint["port"])), timeout=5.0) as conn:
            conn.settimeout(timeout)
            conn.sendall(request)
            conn.shutdown(socket.SHUT_WR)
            answer = read_frame(conn.recv)
    except OSError as error:
        raise LiveLinkError(f"cannot reach the editor on port {endpoint['port']}: {error}") from None
    if not answer.get("ok"):
        raise LiveLinkError(answer.get("error", "the editor refused the model"))
    return answer


# ---------------------------------------------------------------------------
# Blender
# ---------------------------------------------------------------------------


def _export_selection(filepath):  # pragma: no cover - Blender only
    """The selection as a glTF binary, through Blender's bundled exporter, with the
    settings the engine's importer wants: Y up, tangents, no cameras or lights."""
    bpy.ops.export_scene.gltf(
        filepath=filepath,
        export_format="GLB",
        use_selection=True,
        export_yup=True,
        export_tangents=True,
        export_apply=True,
        export_cameras=False,
        export_lights=False,
        export_animations=True,
    )


def _model_name(context):  # pragma: no cover - Blender only
    settings = context.scene.ackee_live_link
    if settings.name.strip():
        return settings.name
    active = context.view_layer.objects.active
    return active.name if active else "Model"


def _send_selection(context):  # pragma: no cover - Blender only
    settings = context.scene.ackee_live_link
    project = bpy.path.abspath(settings.project)
    name = check_name(_model_name(context))
    with tempfile.TemporaryDirectory() as scratch:
        path = os.path.join(scratch, name + ".glb")
        _export_selection(path)
        with open(path, "rb") as handle:
            data = handle.read()
    return send(project, name, [(name + ".glb", data)], settings.folder, settings.place)


class ACKEE_PG_live_link(PropertyGroup):  # pragma: no cover - Blender only
    project: StringProperty(
        name="Project",
        description="The Ackee project folder (the one with ackee.toml)",
        subtype="DIR_PATH",
    )
    folder: StringProperty(
        name="Folder",
        description="Where under the asset directory the model goes",
        default=DEFAULT_FOLDER,
    )
    name: StringProperty(
        name="Name",
        description="The model's name in the project; the active object's when empty",
    )
    place: BoolProperty(
        name="Place in the scene",
        description="Put the model in front of the editor's camera the first time it arrives",
        default=True,
    )
    on_save: BoolProperty(
        name="Send on save",
        description="Send the selection to the editor every time the .blend is saved",
        default=False,
    )
    status: StringProperty(name="Status")


class ACKEE_OT_export_to_ackee(Operator):  # pragma: no cover - Blender only
    """Write the selection into the project's asset directory as a glTF binary"""

    bl_idname = "ackee.export_to_ackee"
    bl_label = "Export to Ackee"
    bl_options = {"REGISTER"}

    def execute(self, context):
        settings = context.scene.ackee_live_link
        project = bpy.path.abspath(settings.project)
        try:
            name = check_name(_model_name(context))
            folder = check_folder(settings.folder)
            target = os.path.join(asset_directory(project), *folder.split("/"))
            os.makedirs(target, exist_ok=True)
            _export_selection(os.path.join(target, name + ".glb"))
        except LiveLinkError as error:
            self.report({"ERROR"}, str(error))
            return {"CANCELLED"}
        settings.status = f"Exported {name}.glb"
        return {"FINISHED"}


class ACKEE_OT_live_link_send(Operator):  # pragma: no cover - Blender only
    """Send the selection to the running editor now"""

    bl_idname = "ackee.live_link_send"
    bl_label = "Send to Editor"
    bl_options = {"REGISTER"}

    def execute(self, context):
        settings = context.scene.ackee_live_link
        try:
            answer = _send_selection(context)
        except LiveLinkError as error:
            settings.status = str(error)
            self.report({"ERROR"}, str(error))
            return {"CANCELLED"}
        verb = "Updated" if answer.get("reimported") else "Sent"
        settings.status = f"{verb} {answer.get('model', '')}"
        for warning in answer.get("warnings", []):
            self.report({"WARNING"}, warning)
        return {"FINISHED"}


class ACKEE_PT_live_link(Panel):  # pragma: no cover - Blender only
    bl_label = "Send to Ackee Editor"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Ackee"

    def draw(self, context):
        settings = context.scene.ackee_live_link
        layout = self.layout
        layout.prop(settings, "project")
        layout.prop(settings, "folder")
        layout.prop(settings, "name")
        layout.prop(settings, "place")
        layout.prop(settings, "on_save")
        row = layout.row(align=True)
        row.operator(ACKEE_OT_live_link_send.bl_idname, icon="EXPORT")
        row.operator(ACKEE_OT_export_to_ackee.bl_idname, icon="FILE_TICK")
        if settings.status:
            layout.label(text=settings.status)


@persistent
def _on_save(_scene_or_path, *_args):  # pragma: no cover - Blender only
    context = bpy.context
    settings = getattr(context.scene, "ackee_live_link", None)
    if settings is None or not settings.on_save or not context.selected_objects:
        return
    try:
        answer = _send_selection(context)
        settings.status = f"Sent {answer.get('model', '')} on save"
    except LiveLinkError as error:
        settings.status = str(error)


_classes = (
    ACKEE_PG_live_link,
    ACKEE_OT_export_to_ackee,
    ACKEE_OT_live_link_send,
    ACKEE_PT_live_link,
)


def register():  # pragma: no cover - Blender only
    for cls in _classes:
        bpy.utils.register_class(cls)
    bpy.types.Scene.ackee_live_link = bpy.props.PointerProperty(type=ACKEE_PG_live_link)
    bpy.app.handlers.save_post.append(_on_save)


def unregister():  # pragma: no cover - Blender only
    if _on_save in bpy.app.handlers.save_post:
        bpy.app.handlers.save_post.remove(_on_save)
    del bpy.types.Scene.ackee_live_link
    for cls in reversed(_classes):
        bpy.utils.unregister_class(cls)
