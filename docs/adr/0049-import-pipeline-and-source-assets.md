# ADR 0049: Everything becomes glTF, in a crate games never link, and the settings file is the recipe

- **Status:** Accepted
- **Date:** 2026-09-23

## Context
The engine loads glTF 2.0 and nothing else, and it loads it well: every skin, morph target,
material extension and variant (Phases 19 and 20). That was enough while every asset in the
repository was generated or exported from Blender by us. It is not enough for the people the
engine is for. An indie developer has a folder of FBX from a store and a Poly Haven texture set; a
studio has Maya, 3ds Max, ZBrush, Substance Painter, Marmoset and Houdini, each exporting with its
own habits — centimetres, Z up, DirectX normal maps, `UCX_` collision meshes. And much of what
the web hands out as glTF is compressed with extensions the `gltf` crate refuses at validation:
its list of accepted required extensions has seven names on it and meshopt, Draco, quantization
and Basis Universal are not among them.

Three constraints shaped the answer.

**The runtime stays pure Rust.** Every runtime crate passes `cargo check --target
wasm32-unknown-unknown`, and the good decoders are C and C++: ufbx is a C file, meshoptimizer is
C++, Basis Universal's transcoder is C++. The cook lives in `ackee_engine`, which is a runtime
crate, so "decode it when cooking" would put all of them in every game.

**Loose files and packs must agree.** A development build reads the asset directory; a shipped
one reads a pack. Two paths that see different formats are two engines.

**Imports must be reproducible.** The engine's rule is that the same inputs give the same bytes.
An import that depends on which machine ran it, or on hand edits nobody recorded, breaks that for
every asset that came from outside.

## Decision

### An import writes glTF, and the runtime never sees anything else
`ackee_import` reads a source — FBX, OBJ, a compressed glTF, or a plain glTF — into the same
`ModelData` the glTF importer produces, applies the settings, and writes a plain `.glb` through the
exporter Phase 20 built for the character creator. A plain glTF with settings that change nothing
is **copied**, with the buffers and images it names, so an artist's file arrives byte for byte.
The cook, the player and hot reload only ever see glTF, which is what makes loose files and packs
agree without a second loader.

### The importers live in a crate nothing in a game links
`ackee_import` is used by `ackee`, the editor and the MCP server. The player and the server never
depend on it, directly or through another crate. That is the whole reason it can link ufbx,
meshoptimizer and Basis Universal while the runtime keeps passing the wasm check. Draco came in as
`draco-core`, a pure Rust decoder, because the C++ library's bindings need cmake and libclang.

### The settings file is the recipe
Where a model came from and how is recorded in an `import` section of `<model>.model.ron`, the
settings file virtual geometry already used: the source (relative to the model inside the
project, so the project can move), a hash of its bytes, the preset, and every setting. Reimport
reads that file and nothing else. Committing the model and its settings is enough for anyone to
rebuild the model from its source; nothing lives in an editor's memory or a hidden cache. A hash
rather than a modification time, because a checkout, a copy or a sync rewrites times and not
bytes.

What an import writes beside the model — generated levels, collision meshes — is recorded in the
same file (`LodDesc.imported`, `colliders`, `sockets`), marked as the import's, so a reimport can
replace its own files and remove the ones it no longer makes, and never touches anything written by
hand. An import refuses to overwrite a file it did not write.

### Units and axes are converted in the geometry, not above it
FBX says what units and axes it was saved in, and ufbx converts them. The choice was between a
root transform (scale 0.01, a quarter turn) above an untouched file and converting the geometry
itself. A root transform leaves every joint translation and every animation key in centimetres
under a scale, and a rig, a ragdoll, a socket offset or a clip shared with another character reads
those numbers as metres. So the geometry is converted, pivots baked, and Maya's segment scale
compensation turned into ordinary transforms. A file saved in centimetres with Z up arrives exactly
as its metre, Y-up twin. For glTF, which is metres and Y up by definition, the settings' own scale
and up axis go in the skeleton's root and the rigid primitives' transforms, where inverse binds and
morph deltas are untouched.

### Animation is sampled, not copied
FBX curves are Euler angles about pivots with pre- and post-rotations; copying their keys into
glTF's quaternion channels is wrong for most rigs. Every stack is baked at the file's frame rate
and keys a straight line already gives are dropped.

### Studio conventions are honoured in every format
`UCX_`, `UBX_` and `USP_` meshes become colliders, `_LOD0` to `_LODn` become levels, `SOCKET_`
nodes become sockets — in FBX, OBJ and glTF alike — because those are the names artists already
give objects, and a team moving from Unreal should not have to rename anything.

### Textures: a side-car the cook and the loader both read
A texture's settings — size per tier, colour space, compression, mip filter, the DirectX green
flip, channel remapping — live in `<texture>.texture.ron`, applied by the cook *and* by the
loose-file loader, so a flipped normal map looks the same before and after packaging. The Full
tier's limit is applied when cooking; the Downlevel limit at load, by starting further down the
one mip chain the pack holds. A texture without a side-car cooks exactly as it did.

### Presets are data, not code
A tool's habits are an `*.importpreset.ron`: the engine ships nine, compiled in, and a project adds
or overrides its own in `import_presets/`. Nothing in the engine knows what Maya is.

## Consequences
- A studio pipeline that exports FBX, OBJ or glTF from any tool works without the engine depending
  on the tool, and a build machine can run `ackee import --batch`.
- The runtime and the cook are unchanged in kind: still glTF, still pure Rust.
- UASTC textures are decoded to pixels at import and compressed again to BC7 by the cook, not
  transcoded straight across; the cook cannot link the transcoder. The loss is small next to
  UASTC's own, and it is the price of the second constraint.
- Imports are deterministic, and tested so: two imports of one source write the same bytes.
- Every imported file is traceable to a source by its settings file, which also makes the
  editor's "source changed" prompt and reimport cheap.

## Not done
- **Punctual lights** in glTF are accepted and counted in a warning, not made into entities.
- **FBX in-between blend shapes** keep only their full-weight shape.
- **Generated levels** are not made for skinned models, and drop vertex colours and morph targets.
  *(Update 2026-12-08: skinned models get them since Phase 75f. Phase 35e also added BVH motion as a
  source, with a tenth built-in preset.)*
- **USD and USDZ** are not read; they are on the stretch list.

## Alternatives considered
- **Import at cook time** (Unity's library cache, in effect): the cook is a runtime crate, so this
  would put C++ in every game, and loose files would need the same decoders at run time.
- **A native Ackee model format** (Unreal's `.uasset`): the cooked model already exists for packs,
  and glTF is what every other tool can open again. Keeping glTF in the asset directory means an
  imported model can go back to Blender.
- **Assimp**: one library for every format, but weaker than ufbx on skins, blend shapes and PBR
  materials, and a much larger C++ build.
- **The Autodesk FBX SDK**: free of charge but proprietary, with redistribution terms; Phase 20
  already ruled it out, and ufbx reads what it reads.
