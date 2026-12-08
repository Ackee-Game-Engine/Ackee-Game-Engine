# Importing assets

The engine loads one model format, glTF 2.0, and loads it thoroughly: every skin and morph
target, the material extensions, variants and sockets. Everything else comes in through an
**import**, which reads a file another tool wrote, turns it into the plain glTF the engine loads,
and writes that into the project with a note of where it came from. The editor's import dialog,
`ackee import --into`, the MCP server's `assets.import`, the asset library and the Blender live
link are all the same import underneath.

## Where assets come from

Most assets are not made in an engine. The usual path for a finished model is a chain of tools,
and every one of them can hand its work to Ackee:

| Step | Free | Paid, and what Ackee reads from it |
|---|---|---|
| Modelling, retopology, UVs | Blender | Maya, 3ds Max: FBX |
| Sculpting | Blender's sculpt mode | ZBrush: FBX or OBJ, usually decimated through Blender or Maya |
| Baking and texturing | Blender, ArmorPaint, Material Maker | Substance 3D Painter and Designer, Marmoset Toolbag: PNG, EXR and glTF |
| Procedural | Blender geometry nodes | Houdini: glTF and FBX |
| Ready-made | Poly Haven, ambientCG (CC0) | Fab, TurboSquid, CGTrader: FBX, OBJ, glTF — read each item's licence |

Nothing in the engine depends on a paid tool. They are reached through what they export, with a
[preset](#presets) for each one's habits.

## What an import reads

| Source | What comes through |
|---|---|
| **glTF** (`.gltf`, `.glb`) | Everything the engine loads. A file that needs nothing changed is **copied as it is**, with the buffers and images beside it, byte for byte. |
| **Compressed glTF** | `KHR_mesh_quantization`, `EXT_meshopt_compression` and `KHR_meshopt_compression`, `KHR_draco_mesh_compression` and `KHR_texture_basisu` (KTX2 in UASTC or ETC1S) are decoded into a plain `.glb`: what gltf-transform, Sketchfab and the stores often ship. |
| **FBX** (binary and ASCII, 6.x to 7.7) | Meshes, per-face materials, two UV sets, vertex colours, skins with up to twelve influences, blend shapes, every animation stack, embedded and external textures. PBR materials (Stingray PBS, Arnold and OpenPBR standard surface, 3ds Max's physical material, Blender's exports) become metallic-roughness; Phong and Lambert become the nearest rough dielectric, with a warning. |
| **OBJ** with its MTL | Meshes, materials, `map_Kd`, `map_Bump`/`norm`, and the PBR extension (`Pr`, `Pm`, `map_Pr`, `map_Pm`). Missing normals are generated smooth, with a 60° crease. |
| **BVH** (Biovision motion capture) | The hierarchy, every joint's channels in the order the file gives them (a root with six, limbs in ZXY or ZYX or any other), and the motion, as a skeleton with no mesh and one clip at the file's frame rate, named after the file. A character's `animations` list [retargets](animation-graphs.md#retargeting) it by body part. |
| **Images** | PNG, JPEG, EXR, TIFF, TGA, WebP and DDS (DXT1–5), anywhere a texture is named. 16-bit and float images keep their precision through the mip chain. |

FBX arrives in metres with Y up whatever it was saved in: the importer honours the units and
axes the file records and converts the geometry itself, so a joint's translation and a clip's
keys are in metres too and a rig, a ragdoll or a shared animation reads them as it expects. A
file saved in centimetres with Z up lands at exactly the size and orientation of its metre, Y-up
twin.

A BVH says nothing about its unit, so it is read as **centimetres** and converted to metres. The
`scale` setting takes a file in another unit: 2.54 for inches, 100 for metres, and 5.644 for the
CMU motion-capture database's BVH conversions, which keep its own unit of 1/0.45 inch (the
`cmu_bvh` preset). A skeleton that comes out under half a metre or over three metres tall is
warned about, naming these. A retarget does not mind the unit, since it scales the hips' travel
by the two skeletons' hip heights; playing the clip on the imported skeleton itself does.

A BVH's rest pose is the one where every rotation is zero, and the import makes two changes so
that it is the standing rest a retarget expects. The legs are stood straight down: the CMU
skeleton splays its thighs twenty degrees at zero rotation and takes the splay out in every frame,
and a source shorter at rest than when it stands would leave the character floating. And the take
is stood on the ground: the rest is raised until its lowest point is at zero (a CMU root's offset
is zero, which would put the hips on the floor), and the root's keys are moved down by the lowest
point the motion reaches, the floor it was captured on. Only rest rotations of joints the motion
turns are changed, so the clip itself is the file's. A malformed file is refused with the line
that is wrong.

## Importing

In the editor, drag files from Explorer onto the Content panel or the scene view, or use
**File > Import...**; the dialog is described in [The editor](editor.md#importing-assets). From
a terminal:

```bash
ackee import art/crate.fbx --into assets/props
ackee import art/crate.fbx --into assets/props --preset maya_fbx --scale 0.5
ackee import --reimport assets/props/crate.glb
ackee import --batch art --into assets/imported --preset substance_unreal --json
```

`--batch` imports every model under a folder, keeping its subfolders, in sorted order; one file
that fails does not stop the rest, and the command exits non-zero if any did — which is what a
build machine wants. See [the command reference](reference/cli.md#ackee-import).

An import writes `crate.glb` (or copies `crate.gltf`) and `crate.glb.model.ron` beside it:

```ron
(
    import: Some((
        source: "../../art/crate.fbx",
        source_hash: "9c0a6f1e2b3d4c5a",
        preset: Some("maya_fbx"),
        scale: 0.5,
        collider: Convention,
        lods: Some((count: 3, ratio: 0.5)),
    )),
    lods: [
        (screen_size: 0.5, imported: true),
        (model: Some("props/crate_LOD1.glb"), screen_size: 0.354, imported: true),
    ],
    colliders: [
        (shape: ConvexHull(mesh: "props/crate_UCX0.glb"), translation: (0.0, 0.5, 0.0),
         rotation: (0.0, 0.0, 0.0, 1.0)),
    ],
)
```

That file is the whole recipe: commit it beside the model and anyone can rebuild the model
from its source. **Reimport** reads it and nothing else. The source is named relative to the
model while it is inside the project, so the project can move, and absolutely otherwise. The
hash is of the source's bytes, so a changed source is noticed without trusting modification
times, which a checkout or a sync rewrites.

An import never overwrites a file it did not write: a model already at the destination from
somewhere else is an error, not a casualty. Settings written by hand — `virtual`, levels of
detail without `imported: true`, `error` — survive every import and reimport. And an import is
deterministic: the same source and the same settings write the same bytes on any machine at any
thread count.

## Settings

| Setting | |
|---|---|
| `scale` | A multiplier on top of the file's own units. |
| `up_axis` | `Auto` trusts the file. `Z` turns a model its file wrongly called Y-up — or an OBJ from a Z-up tool — the right way up. |
| `merge_meshes` | Merge the rigid primitives that share a material into one, baking their transforms. Skinned and morphing primitives are left alone. |
| `tangents` | `Keep` the file's tangents where it has them (a normal map baked against Maya's tangents needs Maya's tangents), or `Regenerate` them with MikkTSpace. |
| `materials` | Imported material slots, by name, mapped onto existing `*.material.ron` files. |
| `collider` | `Convention` (the named collision meshes below), `Box`, `Convex`, `Mesh`, `Decompose` (up to sixteen convex pieces, for a concave prop) or `None`. |
| `lods` | `(count, ratio)`: generate coarser levels with the quadric simplifier, each keeping `ratio` of the previous level's triangles. |
| `mesh_maps` | Bake a `high_poly` model's detail onto this one's UVs: normal and occlusion maps, and thickness, curvature and position when asked, at `size` texels, written beside the model with a material that uses them. |

## Studio naming conventions

The names artists already give objects for Unreal work here too, in every source format:

| Name | Becomes |
|---|---|
| `UCX_<mesh>` | A convex collider, written as `<model>_UCX<n>.glb` |
| `UBX_<mesh>` | A box collider, oriented to the mesh |
| `USP_<mesh>` | A sphere collider |
| `<mesh>_LOD0` … `_LODn` | The model and its levels of detail, written as `<model>_LOD<n>.glb` |
| `SOCKET_<name>` | A socket: a joint when it is under a bone, otherwise listed in the settings |

Collision meshes are taken out of the model. When the model is placed in a scene, the editor
gives it the colliders its settings list. Levels generated with `lods` are made only when the
source brings none of its own, and never for a skinned model.

## Presets

A preset is the settings one tool's files need, said once. The engine ships these, and a project
adds its own — or replaces one of these by using its name — as `*.importpreset.ron` files in an
`import_presets` folder beside `ackee.toml` or in the asset directory:

| Preset | For |
|---|---|
| `blender_gltf` | Blender's glTF exporter (and the add-on): nothing to convert, so a plain file is copied |
| `blender_fbx` | Blender's FBX exporter, with Unreal's naming conventions |
| `maya_fbx` | Maya: centimetres and Y up, the file's own tangents |
| `max_fbx` | 3ds Max: Z up and the file's units |
| `houdini` | Houdini's glTF and FBX outputs: pieces merged, three generated levels |
| `zbrush` | A decimated ZBrush sculpt: tangents rebuilt, four generated levels |
| `substance_gltf` | Substance 3D Painter's glTF PBR preset: packed ORM, OpenGL normal maps |
| `substance_unreal` | Substance's Unreal preset and anything textured for Unreal: DirectX normal maps, flipped |
| `marmoset` | Marmoset Toolbag bakes: MikkTSpace tangents to match the bake |
| `cmu_bvh` | The CMU motion-capture database's BVH files: its 1/0.45-inch unit to metres |

```ron
// import_presets/studio.importpreset.ron
(
    name: "Studio props",
    description: "Our prop pipeline: Maya FBX, generated levels, convex collision.",
    formats: ["fbx"],
    settings: (lods: Some((count: 2, ratio: 0.4)), collider: Convex),
    normal_maps: OpenGl,
)
```

## Textures and texture sets

A texture can have a settings file beside it, `<texture>.texture.ron`, which the cook and the
loose-file loader both apply, so a texture looks the same in development and in the shipped game:

```ron
// bricks_nor_dx.png.texture.ron
(
    max_size: (full: Some(4096), downlevel: Some(1024)),
    color_space: Linear,          // Auto | Srgb | Linear
    compression: Bc5,             // Auto | Bc7 | Bc5 | Bc6h | Bc1 | Bc4 | Small | None
    mip_filter: Box,              // Box | Kaiser | Nearest
    flip_green: true,             // a DirectX normal map
    // channels: where each channel comes from; alpha_coverage: Some(0.5) for masked foliage;
    // group: Some("world"), a group of ackee.toml's [texture_groups]
)
```

Every field is optional. The Full limit is applied when the game is cooked and the Downlevel
limit when it loads on a Downlevel GPU, from the same pack. HDR colour maps (EXR, floating-point
TIFF) cook to BC6H. `Bc1`, `Bc4`, `Small`, `Kaiser`, coverage and groups are described in
[Textures and meshes for small cards](small-cards.md). A texture without a settings file cooks exactly as it always has.

A folder of maps named the way Poly Haven, ambientCG, Substance or Quixel name them —
`bricks_diff_2k.png`, `Bricks105_NormalGL.png`, `crate_BaseColor.png`, `_ORM`, `_Roughness`,
`_AmbientOcclusion`, `_Displacement` — becomes a material when it is imported. Separate
occlusion, roughness and metallic maps are packed into one `<set>_orm.png` in the order the
engine reads them (R occlusion, G roughness, B metallic), an opacity map goes into the base
colour's alpha, a DirectX normal map gets a settings file that flips it, and when a set comes in
several resolutions the largest is used.

## The asset library

The editor's **Library** tab searches [Poly Haven](https://polyhaven.com) and
[ambientCG](https://ambientcg.com) — models, texture sets and skies, all CC0 — and imports what
you pick through the same pipeline, writing its `LICENSES.md` line for you. It needs the
**Online asset library** preference on, and nothing touches the network before it is. Downloads
are cached per user, so two projects share one. See [The editor](editor.md).

## The Blender live link

The add-on in `tools/blender/` sends Blender's selection to a running editor, which imports it
and updates the model in the scene where it already stands; **Send on save** does it every time
the `.blend` is saved. Turn it on with **Live link** in the editor's preferences or
`ackee edit --live-link`. The add-on is GPL and the engine is not, so the two share no code and
talk only through the protocol in [Live link protocol](reference/live-link.md); see the add-on's
README for installing it.

## Asset identity and redirects

Every asset has an **id**: 128 bits, written as 32 hex digits ([ADR 0105](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0105-asset-identity-and-the-registry.md)).
Until it is written down an asset's id is derived from its path, so a project that never asked
for ids has stable ones for as long as its files stay put. An id is written down when it has to
outlive the path -- before a rename or a move, when an asset is tagged or given a licence, and
by `ackee assets assign-ids` -- in one of two places:

- a RON asset keeps it in a **header**, leading comment lines starting `//@` that every RON
  reader skips:

  ```ron
  //@ (
  //@     id: "4c0f2b1e9d...",
  //@     tags: ["floor"],
  //@     refs: {"textures/brick.png": "8e1d..."},
  //@ )
  (base_color_texture: Some("textures/brick.png"))
  ```

- any other file keeps it in a side-car, `<file>.meta.ron` (`brick.png.meta.ron`), with the
  same fields as plain RON.

`refs` records the id of each asset the file names, so a reference outlives a move that left
its path behind. The cook strips headers and leaves `.meta.ron` files out, so ids, tags and
licences never reach a pack: `ackee assets assign-ids` changes no cooked byte. The editor's
saves keep a file's header; a script that rewrites RON files should keep the leading `//@`
lines too, or the file falls back to its derived id.

**Renaming and moving.** The content browser's **Rename**, the MCP tool `assets.move` and
`ackee assets move --asset A --to B` move the asset with its side-cars (`.meta.ron`,
`.texture.ron`, `.model.ron`, ...), rewrite every reference to it -- quoted paths in RON, TOML
and JSON files, a glTF's relative `uri`s, the `refs` tables and, in the editor, the open scene
in memory -- write its id down, and leave a **redirect** at the old path,
`<old>.redirect.ron`: `(to: "textures/floors/brick.png", id: "...")`. A folder moves file by
file. In the editor it is all one undo step. A redirect answers what the rename could not
reach: gameplay code that names a path as a string, files outside the asset directory, a file
that arrives later from another branch. The cook fails a reference that still names a
redirected path, with the file, the line and the new path; `ackee assets fix-redirects` (or
**Fix Redirects** in the content browser) rewrites every remaining reference -- the project's
Rust and C++ too, from the command line -- and removes the redirects. A packaged game never
follows a redirect: what it loads is what the cook packed.

A reference whose recorded id is found nowhere fails the cook naming the file and the line:

```text
materials/stone.material.ron:8: names `textures/brick.png` (asset 4c0f2b1e), which is not in
the asset directory, and no asset has its id -- restore the asset, or point the reference at
another one
```

`ackee assets` is the asset database from the command line:

| Action | What it does |
|---|---|
| `find [--text w] [--type T] [--tag T] [--licence L] [--folder F]` | Search the registry |
| `references --asset A` / `dependents --asset A [--all]` | What it uses / what uses it |
| `size --asset A` | The size map: cooked bytes and video memory under an asset or a level |
| `unused` | Assets nothing reaches |
| `validate` | The reference checks and the `[assets]` rules |
| `move --asset A --to B` | Rename or move, with redirects |
| `fix-redirects` | Rewrite references to redirected paths and remove the redirects |
| `assign-ids` | Write every id down |

Each takes `--json`. The registry's index is kept in `<project>/.ackee/assets/registry.ron`
and refreshed incrementally: only files whose size or modification time changed are read
again.

## Licences

Every asset a project ships should be credited in a `LICENSES.md` above it, and the import
report says when one is not. The import dialog, the library and the MCP server's `assets.import`
write the line when they are told who made the asset and under what licence. The importers
themselves (ufbx, meshoptimizer, Draco, Basis Universal, tobj) are part of the editor and the
`ackee` command, never of a packaged game.
