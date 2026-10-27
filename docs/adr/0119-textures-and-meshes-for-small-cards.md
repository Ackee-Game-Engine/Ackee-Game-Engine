# ADR 0119: Textures and meshes for small cards

- **Status:** Accepted (Phase 75, milestone "Kitchen")
- **Date:** 2026-10-27
- **Numbering:** 0107–0118 belong to the Phase 68g agents built beside this one.

## Context

A game authored for the best machine has to fit a 4 GB and a 6 GB card at its Low and Medium
presets (ADR 0071). Fogbound's High and Medium presets overran their 6.2 and 4.2 GB budgets,
and the reasons were in the engine rather than the game:

- every material texture cooked to BC7 or BC5, one byte a texel, including one-channel masks
  (occlusion, height) that BC4 holds in half that, and opaque colour BC1 holds in half that;
- mips were a 2×2 box average, which blurs, normal-map mips were not renormalised (57b left
  it), and masked foliage thinned out at distance as its averaged alpha fell under the cutoff;
- `texture_quality` capped every material texture alike: a preset could not keep faces sharp
  while walls dropped;
- a hero asset painted as UDIM tiles had no way in;
- every vertex is 56 bytes on the GPU;
- skinned meshes got no generated levels of detail, collision of a concave prop was a hull or
  triangles, and there was no way to look at a cooked texture's levels.

Two constraints shaped everything: the cook stays pure Rust and deterministic, and every sample
that does not ask for the new behaviour must cook, render and report byte for byte as before.

## Decision

### Smaller block formats are chosen per texture, and only when asked (75a)

`TextureEncoding` gains `Bc1` and `Bc4` (cooked tags 5 and 6, added as values rather than a new
version, so older packs read). A texture's settings say `compression: Bc1`, `Bc4` or `Small`;
`[cook] small_textures = true` (or `ackee cook --small-textures`) makes `Auto` act as `Small`
for a whole project. `Small` is:

- **BC4** for a texture every material slot that uses it reads from red alone. The cook's
  usage now tells occlusion and height maps (`TextureUsage::mask`) from metallic-roughness
  (`data`); a skin material's occlusion stays `data`, because skin keeps its cavity in green.
  BC4 samples as (r, 0, 0, 1), which is what those slots read.
- **BC1** for an opaque eight-bit colour or data map whose top level BC1 holds within
  `BC1_MIN_PSNR` (35 dB over red, green and blue). The trial encodes the top level once and
  falls back to BC7; it is decided on the cooked top level, after any size limit.
- otherwise what `Auto` gives.

The encoders are `block_compression`'s CPU BC1 and BC4, already in the workspace with the
`bc15` feature. A mask cooks to the same BC7 bytes it always did under `Auto`.

*Rejected:* making `Small` the default. It changes the cooked bytes of every sample, and with
them parity screenshots, for a saving a project can take with one line.

### Better mips are a filter choice, and normals and coverage follow from it (75b)

`MipFilter::Kaiser` is a Kaiser-windowed sinc (width 3 texels of the smaller level, α = 4),
separable, in linear light, edges clamped. For halving the sinc is only evaluated at odd
multiples of a quarter, where sin(πx) is ±√½, and the Bessel function is its power series, so
the weights need only IEEE-exact operations and the bytes are the same on every machine. An odd
axis is halved by the box, so the level sizes are the box chain's. Under `Kaiser` a normal map
(BC5, or used only as a normal map) is renormalised at every level, each level filtered from
the renormalised one above. `alpha_coverage: Some(cutoff)` scales each level's alpha (a
24-step bisection) to keep the top level's share of texels at or above the cutoff (Castaño),
with the next level filtered from the unscaled alpha. The GPU mip path (57b) stays the integer
box filter; any other option builds its chain on the CPU.

*Rejected:* renormalising box mips by default — the GPU path is held to the CPU's bytes and
every sample's normal maps would change; Lanczos — its lobes ring more than Kaiser's on
the hard edges game textures have.

### Texture groups are folders with per-preset limits, applied at upload (75c)

`[texture_groups.<name>]` in `ackee.toml` names `folders` and, per preset, `max_size`,
`lod_bias` and `priority`. The presets are the four `texture_quality` levels (`ultra` 0 to
`low` 3), which is what a game's graphics menu already sets, so a preset change reaches the
groups through the same reload `texture_quality` triggers. A group's `max_size` *replaces*
the preset's own cap (a face may stay 2048 at Low), `lod_bias` drops that many more levels,
and `priority` multiplies the streamer's claim (weights in sixteenths; an ungrouped texture is
16, so ordering among ungrouped textures is unchanged). A settings file's `group` overrides
the folders. The section rides in `game.toml` for packaged games and is read from `ackee.toml`
for loose runs; `Renderer::upload_texture_data_in_group` applies it, and
`TextureGroupLimits::default()` is exactly the old upload.

### UDIM sets are one atlas and a texture transform (75d)

A material naming `hero.<UDIM>.png` gets its tiles (1001 to 1100) packed into one atlas, top
row highest, and its texture transform set to `u / columns, (v + rows − 1) / rows`, which takes
glTF-convention UDIM coordinates to the atlas. Mesh UVs are untouched. The cook writes the
atlas under the pattern's name with a `.udim` side entry holding the layout, and leaves the
tiles out of the pack; a loose run packs the tiles itself. A box mip chain of the atlas is the
tiles' own chains side by side.

*Deferred:* texture arrays. An array layer per tile avoids the atlas's bilinear half-texel at
tile edges and the size limit of one texture, but needs the material shaders to sample arrays
and a layer index per vertex, which is Phase 74's area while it is being rebuilt.

### Smaller vertices: the precision now, the layout later (75e)

`ackee_asset::compact_vertex` defines the 28-byte vertex — f32 position, octahedral normal and
tangent in two snorm16 each (the bitangent sign in the tangent's lowest bit), half-float UVs —
and 16-bit skin weights (72 → 48 bytes). A model's settings say `compact_vertices: true` and the
cook puts its attributes onto exactly the values that layout decodes to; nothing else changes.
So the image cost of the compact layout is decided, measured and tested now, and every other
model's cooked bytes are untouched.

*Deferred:* the GPU-resident compact layout. The geometry arena, the BLAS builder, the meshlet
and ray-hit shaders and the skinning pass all read the 56-byte vertex as storage; a second
layout means a second arena stride and pipeline variants across the vertex, shadow, pre-pass
and motion paths. Until it lands an opted-in model saves no video memory; `vertex_bytes`
reports what it will save. The BLAS is built from positions, which stay 32-bit, so its size
does not change with the layout.

### Mesh tools (75f)

- **Skinned LODs:** the import's simplifier now runs on skinned models; each output vertex takes
  the joints and weights of the source vertex at its position, or the nearest one (a grid
  search, lowest index on ties) for a vertex placed mid-edge. Levels keep the skeleton; morph
  targets and vertex colours are dropped. They are written beside the model for the
  character's levels file, as before.
- **Convex decomposition:** `collider: Decompose` cuts a model into up to 16 hulls with parry's
  V-HACD (already in the physics), written as `_UCX<n>` files like Unreal's convention; no
  physics runtime change, so the determinism hash is untouched.
- **Texture viewer:** the Preview tab's texture view gains "As cooked": the texture in its
  cooked block format, decoded as the GPU samples it, a mip level at a time, with each level's
  size and bytes; `assets.texture_levels` gives the same figures over MCP.

## Consequences

- No sample opts in, so cooked packs, parity reports, screenshots and the physics hash are
  unchanged; the savings are shown by cooking samples with `--small-textures` (see the book's
  *Textures and meshes for small cards*): the villa's scene from 52.6 to 42.6 MB of video
  memory, the portrait's 31.4 to 26.5 MB, lights' 19.3 to 15.5 MB, seasons' 14.3 to 12.7 MB.
- Transformed maps (`KHR_texture_transform`, UDIM) now pick their mip level from the
  transformed gradients. No sample has such a map, so no screenshot changes.
- Fogbound's presets and the 68d lab's 4 GB and 6 GB cards are not measured here (Fogbound is a
  separate, paused repository, and the lab does not exist yet); those remain open.
- No ABI change.
