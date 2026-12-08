# ADR 0098: Flares read depth, crowds bake on the CPU and play on the step, effects are WGSL behind one interface

- **Status:** Accepted (Phase 63)
- **Date:** 2026-10-09

## Context

Phase 63 asked for three rendering extras:

- lens flares from the sun and bright lights, hidden by depth and faded by clouds, on both tiers;
- vertex animation textures: a bake tool and a material path that plays them on instanced meshes
  with a per-instance clip, time and speed, which is how Phase 67's crowds will be drawn;
- post effects a game supplies at Phase 23 D1's stages, in WGSL against a fixed interface,
  with parameters set at run time.

Each had to leave a frame without it exactly as it was, and each had to give the same frames
from C++ and Rust.

## Decision

### Flares: quads on the CPU's line, occlusion per pixel from depth

The CPU projects each flaring light and lays its elements out on the line through the screen's
centre. They go to the GPU as instanced quads, a few dozen at most. Occlusion is sixteen depth
taps per pixel round the light, read from the depth pyramid on the Full tier when the frame built
one, and from the depth target otherwise. It is not a query or a readback, so a flare is never a
frame late and both tiers do it. The cloud fade evaluates `common/clouds.wgsl`'s column in the
vertex stage: the same field the shading's sun term reads, so a flare dims under the cloud that
shades the ground. Brightness is divided by the exposure, so a flare is an artistic choice and
not a measurement of the light.

### VAT: baked on the CPU in f32, frames chosen on the CPU, members as vertex attributes

The bake skins the mesh on the CPU, frame by frame, with the same palette code the animator
uses, so a baked frame is the skinned pose to the bit (the test compares them). Clips sit one
after another in two RGBA32F textures, 4,096 texels wide, row-major by frame then vertex. Any mesh
fits under the device's width limit, and the vertex stage finds a texel with one multiply and
one divide.

The CPU decides which two frames each member is between, and how far. The GPU never sees a clip,
a time or a speed, only `frames: (a, b, t)` per instance. Phase 67 will drive members from
data-component systems on the fixed step, so crowds play on the step here as well: the
members' times are game state, hashed into the report, and the same in a replay and on a
headless server. Members reach the GPU as an instance vertex buffer, as foliage's do, with
the last frame's placement and frames for the motion vectors. The Downlevel tier draws them
with no storage buffers. The pipelines are built the first frame a crowd is drawn, so the many
renderers the tests make pay nothing.

Culling is per member on the CPU (a sphere from the bake's bounds); shadows take every member.
A compute cull like foliage's would win only past tens of thousands of members, and Phase 67c
will measure that against the reference GPU.

**Amended (2026-10-10).**

- *The device's texture limit.* The textures were made 4,096 wide and as tall as the bake was,
  up to 16,384 rows, with nothing asking the device. `Renderer::create_vat` now lays the
  texels out as wide as the device's 2D textures allow (still up to 4,096; the shader is told
  the width, so any width reads the same texels) and refuses an asset that would need more rows
  than the device has, with the rows, the width and the limit in the error
  (`RenderError::TooLarge`); the engine logs it once and leaves that crowd undrawn. Splitting
  a VAT over several textures would cost every member a branch and a second bind for an asset
  that is already 64 million texels, which no crowd needs.
- *Members that cannot be drawn.* The engine kept each member's last placement in a list
  indexed by the instances it drew, so a member skipped for a missing clip gave every member
  after it the next one's placement, and wrong motion vectors. The history is kept by member
  now, and a member that is not drawn has none.
- *Bands, culling and impostors (Phase 67c).* A crowd with a `lod` section is drawn by distance
  bands from the camera: every baked frame near, every second or fourth farther (held, not
  blended, and chosen from the member's own clip time, so a band is the same at any frame rate),
  an octahedral impostor of the mesh in one pose past a distance, cross-faded over a fade with
  the members' meshes, and nothing past a cull distance. The impostor is the one Phase 51g
  bakes for anything, from the VAT frame posed as a still mesh. The renderer works out each
  member's share of the cross-fade from its own camera (the fourth number of an instance's
  frames), which is the camera the impostor's fade is drawn from, so the two dithers meet
  exactly. Members out of the view of a crowd without shadows are no longer handed to the
  renderer at all; their placement is still worked out, so one coming back into view moves
  from where it was. A crowd without a `lod` section is drawn as before, every member every
  frame.
- *Flares and the depth pyramid.* The flare pass reads the pyramid only where a frame built
  it, and is now declared to read it in the render graph, so it is ordered after the pass that
  builds it rather than after it by the order the passes happened to be added in. The tests
  draw several frames on one renderer, so the pyramid is built and read rather than the depth
  target every time, and a cloud deck is drawn so the fade through it is tested.
- *Flares on GL.* The flare shader loaded from the depth target as a depth texture, which wgpu's
  GL backend cannot do (and it cannot sample one without a comparison either), so on GL the
  renderer could not be made at all: the first run on a GPU found it. The depth target is bound
  as an unfilterable float texture now, which every backend reads with a plain load, and the
  pyramid's level is a signed number, which GLSL's texture queries want. The same texels on
  every backend, so no frame changed. On GL the renderer also builds its pipelines on one
  thread: wgpu-hal's GL context lock has a deadline that pipelines compiled side by side on the
  worker pool wait past.
- *VATs and post effects on GL.* The Downlevel VAT pipeline binds 18 textures: the frame's and
  the material's 16 for the fragment stage and the VAT's 2 for the vertex stage. wgpu checks
  each stage against 16, but wgpu-hal's GL backend numbered every texture of a pipeline in one
  table of 16 and panicked on the 17th. The vendored copy keeps 32 across the stages and 16 a
  stage, which GLES 3.0 guarantees (`third_party/PATCHES.md`, 7), rather than splitting the
  material or the frame for one pipeline. A post effect's depth is bound as a float texture for
  the reason the flares' is; `post_depth_at` reads the same value.

### Post effects: one interface, validated when added, frame settings carry them

An effect is a function `effect(input: PostInput) -> vec4<f32>`. The engine puts the
interface (bindings, `PostInput`, helpers) in front of it and its entry points after it, and
validates the whole with naga when the effect is added. A broken effect is refused with
naga's message, and the frame never fails on it. The list of effects and their parameters
lives in the frame's settings, so a render thread draws the parameters the simulation set for
that frame.

The stages map onto the existing chain without restructuring the composite:

- **before tonemapping:** the effect draws the post chain's source into a scratch texture,
  which is then copied back. The upscaled texture gained `COPY_DST` for it.
- **after tonemapping** and **before the UI:** the composite writes into one of two display
  scratch textures, effects ping-pong between them, the debug lines go between the two
  stages, and the last effect writes the output.

An identity effect is byte-identical at every stage. After tonemapping the stage runs after
FXAA or FSR 1 where they run, not between the tonemap and them. That is the honest place without
splitting the composite, which D1 may still do.

The game keeps its own copy of every effect's parameters. Gameplay reads back what it set on
a headless run, and the report shows it.

## Consequences

- A scene without flares, crowds or effects adds no pass, no pipeline and no texture: its frames
  are unchanged, which the tests check byte for byte.
- A crowd's mesh must be the one baked, vertex for vertex; loading checks the count.
- Tangents on a crowd are the mesh's, turned and squared to the animated normal: right for a
  crowd's normal maps, not exact.
- Post effects are not per-material shaders; materials stay templates (ADR 0039).
  *Update 2026-12-08:* since Phase 74 a material can be a graph instead, and a graph of the
  post-process domain can be an effect ([ADR 0117](0117-material-graphs.md)).
- ABI 1.44 adds eight calls: five for crowd members and three for post-effect parameters by name.

## Addendum: crowds' bands and impostors from gameplay (ABI 1.49, 2026-10-11)

`crowd_bands_set` and `crowd_bands_get` (`AckeeCrowdBands`: near, mid and cull distances) set and
read a crowd's `lod` bands; a crowd without a section answers the largest float for both bands
(every member plays every frame at any distance), and setting bands gives it a section without
an impostor, which only a scene asks to be baked. `impostor_set` (`AckeeImpostor`, a scene
`impostor` section's fields) gives any entity an impostor, waiting for its bake as a scene's
does and replacing one it had; `impostor_clear` takes it away and gives back its share.
