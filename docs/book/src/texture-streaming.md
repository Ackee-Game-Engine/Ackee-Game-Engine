# Texture streaming

A game authored for its top preset has textures that do not fit a 4 or 6 GB card. Lowering
`texture_quality` makes every texture smaller everywhere; **texture streaming** keeps each
texture at the size the frames actually draw it, under a memory budget: the levels a near wall
needs are read in, and the levels nothing is close enough to need stay on disk
([ADR 0068](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0068-texture-streaming.md)).

```rust
// A 6 GB card's preset: material textures may take 1.5 GiB of video memory.
ctx.set_graphics("texture_budget_mb", 1536.0);
let resident = ctx.graphics("texture_resident_mb"); // what they take now
```

```cpp
set_graphics("texture_budget_mb", 1536.0f);
const bool streaming = graphics("texture_streaming_active") != 0.0f;
```

| Setting | Default | What it does | Takes hold |
|---|---|---|---|
| `texture_budget_mb` | 0 | the video memory streamed material textures may take, in MiB; 0 streams nothing and loads every level | on: next scene load; a new budget over one already on: next frame |
| `texture_resident_mb` | read-only | what the streamed textures take on the GPU now, in MiB | |
| `texture_streaming_active` | read-only | 1 where textures uploaded now stream: a budget is set and the GPU runs the Full tier | |

It is one of the [scalability settings](scalability.md): kept in the player's settings like the
others, and in force before the first scene of the next run loads. **0 is the renderer as it was**:
every level of every texture loaded, the shaders built exactly as before, every frame the same
bytes. A phone or a tablet starts with a budget, from its [mobile
preset](mobile.md#presets-heat-and-battery): 384, 768 or 1,536 MiB.

## What streams

Material textures at least 256 texels on their larger side: base colour, normal,
metallic-roughness, occlusion, emissive and the extension maps, from a cooked pack or loose
files alike. Sprites, UI images, terrain layers and the environment do not stream. Every texture
keeps its **tail** — its levels of 128 texels and smaller, 16 KiB of BC7 for the whole tail — so a
material always has something to sample and a frame never draws a hole.

The cook splits each such texture for it (`[cook] stream_textures`, on by default): the tail stays
in the texture's own pack entry and each level above it becomes a side entry of its own,
`<texture>.m<level>` (or `<model>.i<image>.m<level>` for an image inside a model). A pack stores
two identical levels once, however many textures name them. A game without a budget reads every
level as the texture loads and draws exactly what the whole texture drew.

```toml
[cook]
stream_textures = true   # the default
stream_min_size = 256    # the smallest texture that streams, on its larger side
```

## How it decides

The material shaders note, for one pixel in sixteen of the main camera's view each frame (a
different one each frame), the finest level each texture was sampled at, from the same gradients
the sample itself used. The renderer reads that back two frames later and:

- **reads** what each texture wants and does not have, the textures furthest from it and seen most
  often first, a few at a time — a texture has to want more for two frames running before it is
  read, so one stray frame does not load megabytes;
- **evicts** one level at a time when the budget is full: first levels finer than their texture
  now wants, then the least recently seen texture's top level. Tails are never evicted;
- **swaps** each texture to its new set of levels under the same handle, at most sixteen a frame.
  Materials, the ray-traced reflections' table and everything else keep pointing at the texture.

Levels are read on the I/O workers and never wait for the frame. A run with a fixed time step — a
replay, a capture, a parity screenshot — waits for each frame's feedback and for the reads it
starts instead, so it streams the same levels on the same frames every time, on one thread or
many.

## What it does not do

- **The Downlevel tier does not stream**: every level loads, as before.
- **The editor does not stream**: it shows every texture whole whatever a game's budget says.
- Only the main camera's view asks for levels: a texture seen only in a reflection, or only by the
  shadow maps, keeps its tail until a frame draws it on screen.
- A level arrives two or three frames after it is first wanted, so a texture can be soft for a
  moment when the camera cuts to it. A loading screen that wants a scene settled draws a few
  frames first; the tools call `Renderer::settle_texture_streaming` between frames.

## Seeing it

`render.stats` (the MCP server) reports `textureBytes` — every texture on the GPU — and a
`textureStreaming` block: the budget, what is resident, the reads, swaps and evictions so far, and
whether streaming has settled.

## Tests

`crates/ackee_render/tests/texture_streaming.rs` (a budget of zero byte-identical; 64 textures of
2048² under 64 MiB; the level the feedback asks for against the geometry's; an evicted texture
restored byte for byte; a settled scene drawing the fully resident frame; deterministic runs the
same pipelined and synchronous, twice, and across worker counts; traced reflections; the
Downlevel tier loading every level), the streamer's own tests in `texture_streaming.rs`, the
format's in `ackee_asset`, the cook's in `crates/ackee_engine/tests/texture_settings.rs`, and the
`texture_streaming` row of `samples/parity.toml`.
