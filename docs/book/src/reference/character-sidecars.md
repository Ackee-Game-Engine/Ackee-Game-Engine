# Character side-car files

A character comes into the engine as one glTF binary. Four things a character
needs have no place in glTF: which shape keys are the ARKit expressions, which
meshes are which level of detail, where the hair strands are, and how the cloth
behaves. Those travel in **side-car files** written next to the `.glb` and
sharing its stem, so `hero.glb` is joined by `hero.shapes.ron`, `hero.lods.ron`,
`hero.Hair.ackhair` and `hero.cloth.ron`.

[The Blender add-on](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/tree/main/tools/blender)
(`tools/blender/ackee_character.py`) writes them, but nothing depends on it:
this page is the specification, and a file that matches it loads whatever wrote
it. The add-on is GPL-3.0-or-later and lives outside the engine's build; the
files it writes are plain data and carry no licence of their own.

## What is optional

All of it. A character with no face has no `.shapes.ron`, one with no hair has
no `.ackhair`, and the loader treats each missing file as "this character does
not have that". A side-car is only written when it has content, so an empty
`shapes` map or an empty `levels` list never reaches disk. The `.glb` alone is a
complete character.

## `<character>.character.ron` — the character

The file that names the side-cars, and everything else the character is made of. Every field but
`model` is optional, a field that is not listed here is an error, and an optional value is written
`Some(...)`. [Characters](../characters.md) has what each is for.

| field | type | default | meaning |
| --- | --- | --- | --- |
| `model` | string | — | the `.gltf` or `.glb`; like every path here, relative to the asset directory |
| `lods` | list of `(model, screen_height)` | `[]` | the lower levels of detail, from the largest screen height to the smallest |
| `lod_primitives` | bool | false | each level's model carries all of the character's primitives and draws its own; off, a level replaces the model's first primitive only |
| `ragdoll` | `Option` string | none | a `*.ragdoll.ron`; one is generated from the skeleton without it |
| `animations` | list of strings | `[]` | other models whose clips this character also plays |
| `animation_graph` | `Option` string | none | an `*.animgraph.ron` |
| `rig` | `Option` string | none | a `*.rig.ron` |
| `retarget` | `Option` string | none | a `*.retarget.ron`: which joint plays which humanoid role |
| `chain_map` | `Option` string | none | a `*.chainmap.ron`, retargeting by chains instead of roles |
| `motion_databases` | list of strings | `[]` | the `*.mmdb.ron` and `*.chooser.ron` files the graph may name |
| `events`, `sync_markers` | map of clip to `[(time, name)]` | `{}` | named moments in a clip, and the points clips keep step by |
| `foot_sync_markers` | bool | false | finds `LeftFoot` and `RightFoot` markers for every clip `sync_markers` does not list |
| `notify_states` | map of clip to `[(name, begin, end)]` | `{}` | windows in a clip |
| `curves` | map of clip to `[(name, keys)]` | `{}` | float curves keyed on a clip |
| `layers` | map of layer to a map of clip to clip | `{}` | clip substitutions linked at run time |
| `root_motion` | bool | false | the clips' travel moves the entity instead of the pose |
| `hair` | list of `(groom, joint, colour, look, physics, simulate)` | `[]` | the grooms; `groom` and `joint` are required |
| `cloth` | list of strings | `[]` | `*.cloth.ron` side-cars |
| `materials` | map of string to string | `{}` | material files by the glTF material's name |
| `variant` | `Option` string | none | the `KHR_materials_variants` variant worn to begin with |
| `face` | `Option` `(map, jaw, left_eye, right_eye)` | none | the face map and the face's joints |
| `shapes` | `Option` string | none | a `*.shapes.ron` |
| `morphs` | map of string to f32 | `{}` | morph weights to begin with |
| `correctives` | list of `(morph, joint, pose, radius)` | `[]` | morph targets driven by a joint's pose, in degrees |
| `sockets` | list of `(name, joint, translation, rotation)` | `[]` | named places to attach things |
| `recipe` | `Option` string | none | the `*.creator.ron` it was baked from, for the editor |

## What the cook does with them

`ackee cook` puts every side-car in the pack beside the character that names it. The three RON
ones are parsed, so a file that will not read fails the cook rather than the shipped game, and a
`.ackhair` is copied byte for byte once its magic, its version and its length have been checked
against its own header. A `*.creator.ron` recipe is **not** packed: it is what a character was
made from rather than part of one, so it stays on disk beside the saves, and the cook report
says so.

## Conventions

- **Coordinates.** glTF's: right-handed, **+Y up**, −Z forward, metres. Blender
  is Z up, so the add-on converts every point it writes: Blender `(x, y, z)`
  becomes `(x, z, -y)`. Positions in the side-cars are in the **character's
  space** — the armature object's local space, the same space the glTF's skin
  is in — not world space and not the hair object's space.
- **Units.** Metres and seconds. Scalars in 0..1 are named as such below.
- **Colours.** Linear RGB, not sRGB.
- **Text files.** UTF-8, LF line endings, no byte-order mark. They are
  [RON](https://github.com/ron-rs/ron) structs, read with `ron::from_str`.
  Floats are written with up to six decimal places and always with a decimal
  point, so `1.0` and `0.0125`, never `1` or `1.25e-2`.
- **Mesh names** are the **glTF mesh names** — in Blender terms the mesh *data*
  name (`object.data.name`), not the object name. glTF nodes take object names
  and glTF meshes take data names, and every side-car that names a mesh means
  the mesh. The LOD suffix (`_LOD0`) is read from the **object** name, because
  that is where artists put it; the names in `lods.ron` are still mesh names.
  When the two differ, the export report prints both.
- **Order.** Everything is sorted by name before it is written, so two exports
  of one .blend are byte-identical.

## The `_CLOTH` attribute

Cloth weights ride inside the glTF rather than in a side-car, because a glTF's
vertex order is not Blender's: the exporter splits vertices by normal, UV and
material, so a list of weights indexed by Blender's vertex number would land on
the wrong vertices. An attribute follows the split.

`_CLOTH` is a **float custom attribute on the point domain** of a mesh, which
the glTF exporter writes as a mesh primitive attribute named `_CLOTH` with
`componentType` 5126 (float) and type `SCALAR`, one value per vertex. It is
exported because its name begins with an underscore and the exporter has custom
attributes turned on.

- `0.0` — the vertex is pinned; it follows the skin exactly.
- `1.0` — the vertex is fully simulated.
- Between — the solver blends the simulated position towards the skinned one.

A mesh without the attribute does not simulate, whatever `cloth.ron` says. A
mesh with the attribute but no entry in `cloth.ron` simulates with the defaults
in the table below.

## `<stem>.shapes.ron` — ARKit shape names

The engine's facial convention is the 52 ARKit blendshapes
(`ackee_asset::face::ARKIT_SHAPES`). A rig's shape keys are rarely named that
way exactly, so this file maps the names **as they appear in the glTF** to the
ARKit names, and lists the ARKit shapes the rig has no key for, so the import
report can say what a performance will not drive.

```ron
(
    shapes: {
        "Jaw_Open": "jawOpen",
        "Mouth Smile Left": "mouthSmileLeft",
    },
    missing: [
        "browDownLeft",
        "browDownRight",
        "tongueOut",
    ],
)
```

Both fields are always present; either may be empty. The keys of `shapes` are
morph target names as the glTF carries them — the exporter writes shape key
names into `mesh.extras.targetNames`, which is why the add-on turns extras on.
The values, and every entry of `missing`, are ARKit names from the list below.

**The folding rule.** A shape key matches an ARKit shape when the two are equal
after folding: lower case, and the characters `_`, `-`, `.` and space removed.
So `Jaw_Open`, `jawOpen`, `JAW OPEN` and `jaw.open` all fold to `jawopen` and
match `jawOpen`. Nothing else is inferred: `mouthSmile_L` folds to
`mouthsmilel`, which is not `mouthsmileleft`, and does not match. Rename the key
or write the mapping by hand.

More than one key may map to one ARKit shape; the engine drives all of them
with that shape's weight. Names that match nothing are left out of the file
entirely and stay ordinary morph targets.

The 52 names, alphabetical, are:

```
browDownLeft        browDownRight       browInnerUp         browOuterUpLeft
browOuterUpRight    cheekPuff           cheekSquintLeft     cheekSquintRight
eyeBlinkLeft        eyeBlinkRight       eyeLookDownLeft     eyeLookDownRight
eyeLookInLeft       eyeLookInRight      eyeLookOutLeft      eyeLookOutRight
eyeLookUpLeft       eyeLookUpRight      eyeSquintLeft       eyeSquintRight
eyeWideLeft         eyeWideRight        jawForward          jawLeft
jawOpen             jawRight            mouthClose          mouthDimpleLeft
mouthDimpleRight    mouthFrownLeft      mouthFrownRight     mouthFunnel
mouthLeft           mouthLowerDownLeft  mouthLowerDownRight mouthPressLeft
mouthPressRight     mouthPucker         mouthRight          mouthRollLower
mouthRollUpper      mouthShrugLower     mouthShrugUpper     mouthSmileLeft
mouthSmileRight     mouthStretchLeft    mouthStretchRight   mouthUpperUpLeft
mouthUpperUpRight   noseSneerLeft       noseSneerRight      tongueOut
```

## `<stem>.lods.ron` — level of detail groups

```ron
(
    levels: [
        (level: 0, meshes: ["Body", "Head"], screen_height: 1.0),
        (level: 1, meshes: ["Body_low", "Head_low"], screen_height: 0.4),
        (level: 2, meshes: ["Body_lower"], screen_height: 0.15),
    ],
)
```

- `level` — `u32`, 0 is the closest. Levels are written in increasing order and
  no level appears twice, but a gap is possible when an artist skips one; the
  loader reads the list, it does not index it.
- `meshes` — the glTF meshes drawn at that level, sorted. A mesh appears at one
  level only.
- `screen_height` — `f32` in 0..1: the fraction of the viewport's height the
  character's bounds cover at which this level *starts* being used. Levels are
  chosen by taking the first one whose `screen_height` the projected height is
  still at or above, so the values fall as the level rises.

Levels come from object names ending in a LOD suffix: `Body_LOD0`, `Head.LOD1`,
`cape-lod2`, `BodyLOD3` — the separator (`_`, `.`, `-`, space) is optional and
the case is ignored. An object whose whole name is the suffix (`LOD0`) is not a
LOD. Meshes with no suffix are not in the file and are always drawn.

Default screen heights are 1.0, 0.4, 0.15 and 0.05, halving after that (0.025,
0.0125, …). A mesh may override its level's value with an `ackee_screen_height`
custom property, which the exporter writes into the file; when more than one
mesh of a level carries one, the first in the level's sorted mesh order wins.

## `<stem>.<groom>.ackhair` — hair

One file per groom, where `<groom>` is the hair object's name with anything
outside `A-Z a-z 0-9 _ -` replaced by `_`: `hero.Hair.ackhair`,
`hero.Eyebrows.ackhair`. A character has as many as it has hair objects, and
they are found by listing the directory, not by name.

The file holds **guide strands**. Child strands are generated at load from
`children`, `clump` and `frizz`; they are not in the file.

Binary, little-endian, version 1:

```
offset  type        field
0       [u8; 8]     magic            "ACKHAIR\0"
8       u32         version          1
12      u32         strand_count     S
16      u32         point_count      P   (sum over strands)
20      f32         root_width       metres, default 0.00008
24      f32         tip_width        metres, default 0.00002
28      f32         clump            0..1, default 0.4   (how strongly children follow their guide)
32      f32         frizz            0..1, default 0.1
36      u32         children         child strands generated per guide at load, default 16
40      f32[3]      root_colour      linear RGB, default 0.09 0.05 0.03
52      f32[3]      tip_colour       linear RGB, default 0.20 0.12 0.07
64      u32[S]      first_point      index of each strand's first point; strictly increasing; first_point[0] = 0
64+4S   f32[3][P]   positions        strand points, root first; every strand has at least 2 points
```

A strand's point count is `first_point[i+1] - first_point[i]` (or
`P - first_point[i]` for the last). No padding, no trailing bytes: the file is
exactly `64 + 4 * S + 12 * P` bytes long.

Positions are in the character's space, in metres, glTF's +Y up, the root first
and the tip last. Widths taper linearly from `root_width` at the root to
`tip_width` at the tip, and the colour from `root_colour` to `tip_colour`, both
along the strand's normalised length.

A reader should check the magic and the version, refuse a version it does not
know, and check that the length matches `S` and `P` before it trusts either. A
groom with no strands is a 64-byte header; the exporter does not write one.

Parameters come from `ackee_hair_*` custom properties on the hair object
(`ackee_hair_root_width`, `_tip_width`, `_clump`, `_frizz`, `_children`,
`_root_colour`, `_tip_colour`; the American spelling is accepted for the
colours) and fall back to the defaults in the table.

## `<stem>.cloth.ron` — cloth parameters

One entry per mesh that has the `_CLOTH` attribute. The weights say *where* a
mesh simulates; this says *how*.

```ron
(
    regions: [
        (mesh: "Cape", stiffness: 0.9, bending: 0.2, damping: 0.02, max_distance: 0.15, self_collision: false, wind: 1.0),
    ],
)
```

| field | type | default | meaning |
| --- | --- | --- | --- |
| `mesh` | string | — | the glTF mesh name |
| `stiffness` | f32, 0..1 | 0.9 | how hard the distance constraints hold their rest length; 1 is inextensible |
| `bending` | f32, 0..1 | 0.2 | how hard the bending constraints resist folding; 0 is a rag, 1 is card |
| `damping` | f32, 0..1 | 0.02 | velocity lost per step; higher settles sooner and moves less |
| `max_distance` | f32, metres | 0.15 | how far a vertex may drift from where the skin would have put it, scaled by its `_CLOTH` weight |
| `self_collision` | bool | false | whether the solver keeps the mesh off itself; costs a broad phase |
| `wind` | f32 | 1.0 | how much of the weather's wind reaches the mesh; 0 ignores it |

Regions are sorted by `mesh`. A mesh named here without the `_CLOTH` attribute
is ignored — the attribute is what turns simulation on.

Values come from `ackee_cloth_*` custom properties on the object
(`ackee_cloth_stiffness`, `_bending`, `_damping`, `_max_distance`,
`_self_collision`, `_wind`) and fall back to the defaults above.

## What the exporter asks of glTF

So that a loader knows what to expect in the `.glb` beside these files, the
add-on drives Blender's bundled exporter with: GLB, +Y up, selected objects
only, skinning on with **all** influences (so a vertex with more than four
weights arrives as `JOINTS_1`/`WEIGHTS_1`), morph targets with their normals and
tangents, normals, tangents and texture coordinates, custom attributes (which is
what carries `_CLOTH`), materials, extras (which is what carries
`extras.targetNames`), and animations as actions with NLA strips. Modifiers are
not applied, so the armature modifier survives as a skin.

`KHR_materials_variants` — outfits — is left to the exporter's own interface:
variants are set up on the materials in Blender and the add-on does not touch
them.
