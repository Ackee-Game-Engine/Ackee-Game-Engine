<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
<!-- Copyright (C) 2026 Ackee Technologies LLC -->

# The Ackee character add-on for Blender

A free Blender add-on that exports a character the way the Ackee engine's
importer wants it: one glTF binary, written by Blender's own bundled exporter
with the right settings, and beside it the side-car files the exporter has no
way to write — ARKit shape names, LOD groups, hair grooms and cloth parameters.

The side-cars are specified in the book, in
[Character side-car files](../../docs/book/src/reference/character-sidecars.md).
That page, and not this add-on, is what the engine's loaders are written from.

It also sends any selection to a running Ackee editor — the **live link** — or
writes it straight into a project's asset directory.

Requires Blender 4.2 LTS or newer. It uses `bpy`, `mathutils` and the Python
standard library, nothing else. The only network it touches is a socket to an
editor on the same computer (`127.0.0.1`), and only when you use the live link.

## Installing

As an extension (4.2 and newer): **Edit > Preferences > Get Extensions**, the
drop-down at the top right, **Install from Disk…**, and pick a zip of this
directory. `blender_manifest.toml` and `__init__.py` are at its root, which is
where Blender looks.

The legacy route still works: **Edit > Preferences > Add-ons > Install…** and
pick `ackee_character.py` on its own, then tick "Ackee Character". The file
carries a `bl_info` block for exactly this.

## Using it

The panel is **Ackee** in the 3D viewport's sidebar (`N`).

1. Parent the character's meshes to its armature, and the hair — curves objects
   or a mesh with a hair particle system — to the armature or to one of those
   meshes. The add-on exports what hangs below the armature.
2. Name the ARKit expressions so they fold onto the standard names: case and
   `_ - . space` are ignored, so `Jaw_Open`, `jawOpen` and `JAW OPEN` all count
   as `jawOpen`, but `mouthSmile_L` does not — write `mouthSmile_Left`.
3. Name LOD meshes `Body_LOD0`, `Body_LOD1` and so on (`.LOD1`, `-lod1` and
   `lod1` are read too). Add an `ackee_screen_height` custom property to a mesh
   to override its level's switching height.
4. Paint a vertex group called `cloth` on anything that simulates: 0 stays
   pinned to the skin, 1 is fully simulated. Set `ackee_cloth_stiffness` and the
   other `ackee_cloth_*` custom properties on the object to tune it, and
   `ackee_hair_*` on a hair object for strand widths, colours and clumping.
5. Select the armature and press **Export Character**. The report — bones,
   influences per vertex, ARKit coverage, LODs, grooms — is printed to the
   console and kept in the panel.

Headless, for a build script:

```sh
blender -b character.blend --python-expr \
  "import bpy; bpy.ops.ackee.export_character(filepath='out/hero.glb')"
```

The operator takes `filepath`, `cloth_group` (default `cloth`) and
`write_sidecars` (default on). Nothing about the export depends on the
interface, so a farm and an artist get the same bytes.

The add-on leaves the .blend as it found it. Cloth weights are written into a
`_CLOTH` mesh attribute so that they survive the glTF's own vertex order, and
the attribute is removed again once the export is done; the selection is put
back too.

## The live link

The **Send to Ackee Editor** panel sits under the character panel in the same
sidebar tab.

1. Set **Project** to the Ackee project's folder (the one with `ackee.toml`),
   and **Folder** to where under the asset directory the models should go
   (`live_link` by default).
2. In the editor, turn the live link on (**Edit > Preferences > Live link**).
   It writes `.ackee/livelink.json` into the project, which is how the add-on
   finds it.
3. Select what to send and press **Send to Editor**. The editor imports it
   through its usual pipeline and, the first time, places it in front of the
   camera; every later send of the same name updates the model where it
   stands. Tick **Send on save** to send the selection every time the .blend
   is saved.

**Export to Ackee** writes the selection into the project's asset directory
as a `.glb` without an editor running; the editor's import picks it up.

The protocol — framed JSON and bytes on a localhost socket, with a token from
`.ackee/livelink.json` — is specified in the book, in
[Live link protocol](../../docs/book/src/reference/live-link.md). The editor's
side is written from that page, so the two share no code.

## Testing

The parts that decide a file's bytes — the `.ackhair` writer, the ARKit name
folding, the LOD grouping and the RON writers — are plain functions that do not
need Blender, so they are tested with the system Python:

```sh
python tools/blender/tests/test_ackhair.py
python tools/blender/tests/test_livelink.py
python -m py_compile tools/blender/ackee_character.py tools/blender/ackee_livelink.py
```

`test_livelink.py` runs a fake editor on a real localhost socket, so the
framing, the token and the answer are checked the way the editor sees them.

## Licences

**This directory is GPL-3.0-or-later. The engine is not.** See `LICENSE` beside
this file.

An add-on imports `bpy`, and the Blender Foundation's position is that a
distributed add-on is therefore a derivative of Blender and must be GPL. So this
one is, and the boundary is drawn so that the GPL reaches nothing else:

- The add-on shares no code with the engine. Nothing here is generated from
  engine sources and nothing in the engine is generated from here.
- It talks to the engine only through files — a glTF binary and the side-cars the
  book specifies — and the live link's socket, whose protocol the book specifies
  too. Neither a file format nor a protocol is a linked library.
- It is not part of the Rust build. `cargo build` never sees this directory,
  `ackee cook` does not run it, and no crate depends on it.
- It is never shipped inside a packaged game. It runs on an artist's machine,
  before the assets go anywhere near `ackee package`.

For the same reason no code is copied from other add-ons. MakeHuman is AGPL-3.0
and MPFB is GPL; Rigify and the glTF exporter ship with Blender under the GPL.
The engine's character pipeline uses MakeHuman's and Blender Studio's **CC0 data
files** — base meshes, targets, skins — and ports no line of code from any of
them. Everything in `ackee_character.py` and `ackee_livelink.py` is written from the Blender Python API
documentation.

Calling `bpy.ops.export_scene.gltf` is using Blender's API, which is what an
add-on is for; it is not copying the exporter.

Each sample that ships an asset records where it came from and under what
licence in a `LICENSES.md` beside it, which is what the export report's last
line is there to remind you of.
