# Textures and meshes for small cards

A game is authored for the best machine and has to fit the others: a 4 GB card at Low, a 6 GB
card at Medium ([Graphics presets](scalability.md)). Most of a scene's video memory is its
textures, and after them its vertices. Phase 75 gives a project the tools to make both smaller
where nobody can see it, and to say per kind of texture what each preset keeps
([ADR 0119](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0119-textures-and-meshes-for-small-cards.md)).

Everything here is **opt-in**: a project that changes nothing cooks and draws exactly what it
did.

## Smaller block formats

By default a colour or data map cooks to BC7 and a normal map to BC5, one byte a texel. Two
formats hold half that:

| Format | Holds | Bytes a texel | Good for |
|---|---|---|---|
| BC4 | one channel, sampled as (r, 0, 0, 1) | ½ | occlusion, height and other masks read from red |
| BC1 | opaque RGB | ½ | colour and roughness-metal maps without alpha, where it holds the picture |

A texture's settings file asks for one, or for the smallest that holds it:

```ron
// textures/wall_ao.png.texture.ron
(compression: Bc4)
// textures/wall_albedo.png.texture.ron
(compression: Small)
```

`Small` picks **BC4** for a texture every material slot using it reads from red alone (the
occlusion and height slots; a skin material's occlusion map is not one, because skin keeps its
cavity in green), **BC1** for an opaque eight-bit colour or data map whose top level BC1 holds
within 35 dB, and otherwise what `Auto` would. A whole project takes `Small` for every texture
left on `Auto` with one line:

```toml
[cook]
small_textures = true
```

or for one cook with `ackee cook --small-textures`, which is how to see what it would save. A
map of fine colour noise (gravel photographed close, say) fails BC1's test and keeps BC7.

A cook for iOS writes ASTC in place of the BC formats: 4×4 blocks, or 8×8 for a texture that
asked to be small and that 8×8 holds.

## Better mips

`mip_filter: Kaiser` builds a texture's levels with a Kaiser-windowed sinc instead of a 2×2
box: sharper at distance, colour filtered in linear light. On a normal map it also makes every
level's vectors unit length again, so bumps do not flatten into a dull, too-smooth surface far
away. Masked foliage keeps its density with `alpha_coverage`:

```ron
// foliage/fern.png.texture.ron
(mip_filter: Kaiser, alpha_coverage: Some(0.5))
```

Each level's alpha is scaled so as many of its texels pass the cutoff as the full-size texture
has, so a fern at 50 m is as full as at 5 m instead of thinning out. Give the material's own
`alpha_cutoff`. The filter's weights are worked out with exact arithmetic only, so the same
texture cooks to the same bytes everywhere.

## Texture groups

`texture_quality` caps every material texture alike. Groups say it per kind of texture, per
preset:

```toml
[texture_groups.world]
folders = ["textures/world", "models/props"]
high = { max_size = 2048 }
medium = { max_size = 1024 }
low = { max_size = 1024, lod_bias = 1 }

[texture_groups.characters]
folders = ["characters"]
low = { max_size = 2048, priority = 4.0 }
```

The presets are the four `texture_quality` levels: `ultra` (0), `high` (1), `medium` (2) and
`low` (3). In a preset a group's `max_size` replaces that level's own limit for its textures —
larger or smaller, so the characters above stay at 2048 on Low while ungrouped textures drop to
512 — `lod_bias` drops that many more top levels, and `priority` is how much sooner the
[texture streamer](texture-streaming.md) reads the group's levels than an ungrouped texture's.
A texture belongs to the group whose folder holds it (the longest folder wins) or to the one its
settings file names with `group: Some("characters")`. A preset change takes hold at the next
scene load, like `texture_quality` itself.

## UDIM sets

A hero asset painted as UDIM tiles is named by its pattern:

```ron
(template: Skin, texture: Some("characters/ada/skin.<UDIM>.png"))
```

The tiles `skin.1001.png`, `skin.1002.png`, `skin.1011.png` (up to 1100: ten rows of ten) are
packed into one atlas, the top row highest, and the material reads it through a texture
transform, so the mesh's UVs stay in tile space as the paint tool left them. All tiles must be
one size; a missing tile inside the grid is black. The cook packs the atlas once and leaves the
tiles out of the pack. A model drawn this way renders as the same model would with the atlas
made by hand and its UVs moved into it. Every map of a UDIM material should be a set with the
same tiles: the transform applies to all of them.

Texture arrays — a layer per tile, without the half texel of bilinear filtering an atlas reads
across a tile's edge — are not built yet.

## Smaller vertices

A model's settings can ask for the compact vertex layout's precision:

```ron
// models/crate.glb.model.ron
(compact_vertices: true)
```

The compact vertex is 28 bytes instead of 56: positions stay 32-bit floats, normals and
tangents are octahedral pairs of 16-bit numbers (within a fiftieth of a degree), texture
coordinates half floats; skin weights go to 16 bits (a skinned vertex's weights 72 bytes to
48). Today the cook gives the model exactly that precision — what the compact layout will draw
is what it draws now, within two steps of 255 on a shiny ball — but the GPU still stores the
56-byte vertex, so the video memory saving waits on the renderer's compact layout. The
ray-tracing BLAS is built from positions, which do not change.

## Mesh tools

- **Levels for skinned meshes.** `import.lods` now generates levels for skinned models too: the
  levels keep the skeleton and every vertex follows the bones of the source vertex at its place
  (or the nearest). They are written beside the model as `_LOD1.glb` onwards for the
  character's levels file.
- **Convex decomposition.** `collider: Decompose` in a model's import settings cuts it into up to
  sixteen convex pieces (V-HACD, as the physics' own library has it), written beside it as
  `_UCX0.glb` onwards — the pieces a concave prop needs to be a dynamic body. The same model
  gives the same pieces every time.
- **The texture viewer.** In the Preview tab, *As cooked* shows a texture in the block format the
  cook gives it, decoded as the GPU samples it, a mip level at a time, with each level's size and
  bytes, and a channel at a time as before. `assets.texture_levels` gives the same over MCP.

## What it saves

`ackee cook --small-textures` against the default cook, with block compression on as a shipping
project has it (the samples' own projects cook uncompressed for the parity check) (each sample's scene and everything it brings in, as `ackee assets size` reports the
video memory after the cook; 2026-10-27):

| Sample | Default | `--small-textures` | Saved |
|---|---|---|---|
| villa | 52.6 MB | 42.6 MB | 10.0 MB (19%) |
| portrait | 31.4 MB | 26.5 MB | 4.8 MB (15%) |
| lights | 19.3 MB | 15.5 MB | 3.8 MB (20%) |
| seasons | 14.3 MB | 12.7 MB | 1.6 MB (11%) |
| blaster | 4.0 MB | 4.0 MB | 0 (sprites only, never block compressed) |

(MB here are MiB.) The totals include the models, skies and probes, which do not change; the
textures that did were halved. Every BC1 texture is within 35 dB of its source by the trial that
chose it. On disk the pack can grow a little (the portrait's 10.7 MB pack is 12.9 MB with BC1):
BC7's blocks compress further under the pack's own compression than BC1's do, and what a card has
to hold is the video memory, not the download.

What a game's presets save on a 4 GB or a 6 GB card depends on its own textures: Fogbound's High
and Medium presets on the lab's cards (Phase 68d) are still to be measured.

## Tests

`crates/ackee_asset/tests/small_cards.rs` (BC4 and BC1 choices, sizes, round trips and
determinism; the Kaiser filter against a reference written out the long way; normal maps
renormalised; foliage coverage kept), `crates/ackee_project/src/texture_groups.rs` and
`crates/ackee_engine/tests/texture_groups.rs` (a preset change moves each group's sizes as
written), `crates/ackee_engine/tests/udim.rs` (a UDIM model renders as its atlas version; the
cook packs the same atlas), `crates/ackee_engine/tests/compact_vertices.rs`,
`crates/ackee_import/tests/lods.rs` (skinned levels, convex pieces),
`crates/ackee_physics/tests/decomposition.rs` and `crates/ackee_mcp/tests/texture_levels.rs`.
