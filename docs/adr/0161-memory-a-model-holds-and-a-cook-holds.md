# ADR 0161: What a model holds, what a streamed texture keeps, and what a cook holds

- **Status:** Accepted
- **Date:** 2026-12-18
- **Builds on:** [ADR 0006](0006-content-packs.md) (content packs),
  [ADR 0068](0068-texture-streaming.md) (texture streaming)

## Context

A game of armoured vehicles (War-Sim) measured its 24-vehicle battle, played from loose files, at
a commit charge of 48 GB, until the run died of a failed 64 MiB allocation; the memory report
counted 41.7 GB live under `scripts` (the prefabs gameplay spawns) and 5.0 GB under `assets`
(the scene). The GPU held 2.6 GB. Cooking the same 3.4 GB project failed three times the same
way, with a commit charge of 43 GB.

Three things held it.

1. **Every model kept its images decoded, once per file that named them.** The render asset
   cache keeps each imported model for the next spawn, and a model was its triangles *and* its
   images, decoded to RGBA8. A vehicle's sheets are 4096 pixels, 64 MiB each decoded, kept in
   files beside its parts; every part (hull, turret, gun, wheels, tracks) and each of its levels
   of detail is a glTF that names them. One vehicle type held about 1.7 GB of the same few
   sheets, over and over; a battle of 24 types held 40 GB. The GPU had each sheet once, because
   uploads were shared by comparing the decoded images in full, which needed them all kept.
   The map's tiles did the same with their ground textures, which was the `assets` share.
2. **A loose texture that streamed kept its levels on the CPU.** With a texture budget
   (ADR 0068), a texture without a pack to read its levels from streamed from memory: its whole
   chain above the tail kept in RAM, 21 MiB for a 2048-pixel RGBA8 sheet, for the life of the
   texture.
3. **The cook held the whole pack, three times.** It cooked every file before writing any
   (`par_map` over all of them), then `PackWriter::to_bytes` made a copy of every stored entry
   and a third copy of the whole pack before the write. And each model cooked the images it
   named, so a sheet that twenty glTFs name was decoded and block-compressed twenty times.

## Decision

### A model's image files are material textures

`ackee_asset::load_gltf_deferred` imports a loose glTF without reading the images it keeps in
files of their own (a relative `uri`): each is an empty placeholder in the model's `images`, and
the import returns the file of each. The render asset cache loads models that way. A material
that samples such an image goes through `material_file_texture`, as a scene material naming the
file would: one GPU texture a file and colour space whoever names it, the file's texture group
and settings file applied, decoded once and not kept. The cache keeps triangles, materials and
skeletons only. Images inside the file (a `.glb`'s chunk, a `data:` URI) and every cooked model's
images are what they were.

What reads texels on the CPU reads the file when it needs it: a micromap bake at load, an
impostor bake (`with_model_images`). A preload starts the model's image files as texture jobs of
their own once the model is decoded, so they still decode on the I/O workers. Colliders, fracture
and soft bodies import the triangles alone.

`load_gltf` is unchanged: it still decodes everything, and every tool that wants a whole model
uses it.

### A loose texture streams by reading itself again

`MipSource::Rebuild` makes a streamed texture's levels again, all of them, when the streamer reads
any; nothing above the tail is kept between reads. `Renderer::upload_texture_data_reloadable`
takes a closure that loads the texture again, and a texture that would have streamed from memory
streams from it instead: a decoded image is brought down by the same halving to the size it was
uploaded at and its chain built again; a cooked one gives its levels. What it makes is checked
against the hashes taken at load, as a pack's levels are, so a file changed on disk since is
refused and the texture keeps its tail. The engine uploads every loose material texture that way.
A read costs a decode where it cost a copy; a streamed texture's levels are read once in a
battle, and on the I/O workers.

### The cook writes as it goes

`PackFileWriter` writes each entry's stored bytes to `<pack>.part` as it is added and keeps only
the index; `finish` writes the header and index and copies the data in behind them. Two entries
with the same contents are still stored once (the earlier copy is read back to compare where the
hashes match). Entries added in name order give exactly `PackWriter::to_bytes`'s bytes; the cook
adds them in its own order, which is fixed, so a cook is still byte-identical however many
threads ran it. `cook_to_file` cooks the files in batches of twice the worker count and hands each
batch's entries to the writer before the next, so a cook holds one batch, not the pack.

The images models keep in files are cooked once a file and usage for the whole cook, in a cache of
the last 384 MiB cooked (`ModelImages`); the cook goes through files in name order, a folder at a
time, so a vehicle's sheets are cooked once for all its parts. An image file that only models
name is left out of the pack, as an image packed into a sprite atlas is: the models carry it
cooked, and nothing in a packaged game reads the file.

The derived-data cache (Phase 73d) kept each file's entries whole, so the levels of a sheet
twenty models carry were twenty copies: War-Sim's cache came to 74 GB for an 8.4 GB pack. Entry
data of 64 KiB or more is now stored once under a key of its contents, and the file's entries
name it.

A `--gpu` cook hung twice with every worker idle: `ackee_gpu_jobs::run` held the shared
device's lock while a job's CPU half (a mip chain, a CPU encoder) waited on the task pool, and
the waiting worker ran another queued task that asked for the device. `tasks::inline` runs a
body's parallel helpers on the calling thread, with the same results, and a GPU job runs
inside it.

### Video memory nothing uses

With the process charged for its video memory as well (Windows counts it in the commit
charge), the battle's 2.6 GB of it mattered: the geometry arena held 303 MiB in a 571 MiB
buffer, grown to the next power of two, and the GPU allocator's 128-256 MiB blocks left 0.6 GB
of them empty. A region of the arena now grows by half again what it needs, and the allocator
takes blocks of 32 to 128 MiB of video memory (`wgpu::MemoryHints::Manual`).

### Models nothing asks for are let go

The render asset cache kept every model it imported until the scene changed. Without their
images that is a few hundred kilobytes a model, but a battle whose bots respawn in vehicles not
seen before meets more kinds as it goes, and War-Sim's grew by 100 MB between its second and
sixth minute. A model is now let go once nothing has asked for it in 3,600 frames
(`trim_model_cache`, once a frame, looking every 600); a spawn asks for every model it uses, so
a kind that keeps arriving stays. Its GPU meshes and textures stay with the renderer, and hot
reload reloads a model whose meshes are drawn whether the cache still holds it or not. A model a
preload decoded stays until a spawn has asked for it. Frames rather than time, so a fixed-step
run lets go of the same models on the same frames.

### The memory report says what the process and the caches hold

`trace.memory.json` gains `process` (working set and commit charge, now and at their peaks, from
`GetProcessMemoryInfo` on Windows), `cache` (the render asset cache's models, their mesh and image
bytes, and what preloads decoded) and `streaming.cpu_bytes` (what streamed textures keep on the
CPU). A run can be measured from its own report. `ackee_player --memory-report <file>` writes the
report without recording a trace, whose frames are a long run's largest growth otherwise.

## Consequences

- War-Sim's 24-vehicle battle on an RTX 4070, peak commit charge: 48 GB and an allocation
  failure before; 4.6 GB loose and 4.3 GB from its pack after, of which the tagged heap is
  0.56 GB and most of the rest is the GPU's own memory, which Windows charges to the process
  too. Its hangar: 4.5 GB before, 2.3 GB loose and 1.5 GB from the pack. Its cook: failed past
  43 GB before; 2.4 GB at its peak and nine minutes on the GPU after, for an 8.4 GB pack and a
  12 GB derived-data cache.
- A model's image that is a file of its own is now under its texture group and settings file at
  load, as it always was in a pack. One that would not decode used to fail the model's import;
  now the model loads and that texture is missing, logged.
- Loose textures stream a little slower: a level read is a decode. A file edited while the game
  runs no longer streams; hot reload replaces the texture as before.
- A pack's data is in cook order, not name order. Readers never depended on the order.
- `PackFileWriter` keeps the bytes of a name added twice, unnamed. The cook never adds a name
  twice.
- An image file only glTFs name is not in the pack. A game that also loads one by name from code
  (say, as a UI picture) must name it from a scene, a material or a sprite, or keep a copy.
