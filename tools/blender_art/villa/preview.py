"""A quick look at the exported villa in Blender, before the engine sees it.

    G:/Blender/blender.exe --background --factory-startup --python tools/blender_art/villa/preview.py \\
        -- --export tools/blender_art/villa/export --out preview.png \\
           --camera 1.0,-0.2,11.0 --target 0.0,2.2,0.0 [--fov 42] [--size 960x540]

Loads every model in the export folder, places the columns, statues and cypresses where
`placements.json` says, and renders one frame with the Workbench engine under a low sun: a
check on the geometry, not on the materials. Positions are in the engine's frame (y up).
"""

from __future__ import annotations

import json
import math
import os
import sys

import bpy
from mathutils import Vector


def parse() -> dict:
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    opts = {"fov": "42", "size": "960x540"}
    for i in range(0, len(argv), 2):
        opts[argv[i].lstrip("-")] = argv[i + 1]
    return opts


def engine_to_blender(p):
    return Vector((p[0], -p[2], p[1]))


def load(path: str):
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=path)
    new = [o for o in bpy.data.objects if o not in before]
    return new


def main() -> None:
    o = parse()
    export = o["export"]
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    with open(os.path.join(export, "placements.json"), encoding="utf-8") as f:
        placements = json.load(f)
    for name in sorted(os.listdir(export)):
        if name.startswith("villa_") and name.endswith(".glb") and "lawn" not in name:
            load(os.path.join(export, name))
    proto = {}
    for name in ("column", "statue_a", "statue_b", "statue_c", "cypress"):
        objs = load(os.path.join(export, name + ".glb"))
        proto[name] = [ob for ob in objs if ob.type == "MESH"][0]
        proto[name].location = (0, 0, -1000)

    def place(name, pos, yaw, scale=1.0):
        src = proto[name]
        ob = bpy.data.objects.new(name, src.data)
        bpy.context.scene.collection.objects.link(ob)
        ob.location = engine_to_blender(pos)
        ob.rotation_euler = (0.0, 0.0, math.radians(yaw))
        ob.scale = (scale, scale, scale)

    for c in placements["columns"]:
        place("column", c["position"], c["yaw"])
    for s in placements["statues"]:
        place(s["model"], s["position"], s["yaw"])
    for t in placements["trees"]:
        place("cypress", t["position"], 0.0, t["scale"])

    cam_pos = [float(v) for v in o["camera"].split(",")]
    target = [float(v) for v in o["target"].split(",")]
    cam_data = bpy.data.cameras.new("cam")
    cam_data.angle_y = math.radians(float(o["fov"]))
    cam_data.sensor_fit = "VERTICAL"
    cam_data.clip_end = 1000
    cam = bpy.data.objects.new("cam", cam_data)
    bpy.context.scene.collection.objects.link(cam)
    cam.location = engine_to_blender(cam_pos)
    direction = engine_to_blender(target) - cam.location
    cam.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    scene = bpy.context.scene
    scene.camera = cam
    w, h = (int(v) for v in o["size"].split("x"))
    scene.render.resolution_x = w
    scene.render.resolution_y = h
    scene.render.engine = "BLENDER_WORKBENCH"
    shading = scene.display.shading
    shading.light = "STUDIO"
    shading.color_type = "MATERIAL"
    shading.show_shadows = True
    shading.show_cavity = True
    scene.display.light_direction = (0.6, 0.2, 0.75)
    scene.render.filepath = os.path.abspath(o["out"])
    bpy.ops.render.render(write_still=True)


main()
