# Tints, fades and ghosts: the appearance override

A model drawn differently for a while -- a ghost made of a creature's own materials, a copy of
the player in fog, a piece of a level dissolving out, an enemy tinted while a spell holds it --
needs no second set of materials. Put an **`Appearance`** on the entity and the renderer draws
it, and everything under it, with its own materials under a **tint** and at an **opacity**
([ADR 0070](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0070-an-appearance-override.md)).

```rust
use ackee::{Color, Value};

// A ghost: the creature's own painting, washed a third of the way to fog-silver, two thirds there.
ctx.set_field(ghost, "Appearance", "tint", Value::Color(Color::rgba(0.78, 0.84, 0.90, 0.35)));
ctx.set_field(ghost, "Appearance", "opacity", Value::F32(0.65));

// A dissolve: the opacity from 1 to 0 over a second and a quarter.
ctx.set_field(piece, "Appearance", "opacity", Value::F32(1.0 - t / 1.25));
```

```cpp
set_field(ghost, "Appearance", "tint", ackee::Color::rgba(0.78f, 0.84f, 0.90f, 0.35f));
set_field(ghost, "Appearance", "opacity", 0.65f);
set_field(piece, "Appearance", "dither", std::uint32_t{5});
```

Every entity has the three fields, whether or not the component is there: one without reads the
plain values (a white tint at no share, opacity 1, dither 0), and writing any field adds the
component with the other two as they were. There is nothing to put in a scene file.

| Field | Type | What it does |
|---|---|---|
| `tint` | colour | rgb **multiplies** the material's base colour (white leaves it); the fourth component is how much of the result the tint colour then **replaces**: 0 a plain multiply, 1 the surface flat in the tint's colour, still lit and shadowed. Emissive light is the material's own. |
| `opacity` | `f32` | The share of the surface drawn, 0 to 1. At 0 the entity is in no view and casts nothing. |
| `dither` | `u32` | Which cells of the dither a fraction keeps first, 0 to 15 (higher values wrap). |

**What it reaches.** The entity and every descendant that has no `Appearance` of its own: the
nearest one wins, so a part that should stay plain under a tinted parent carries a plain one
(write any field back to its plain value). It covers meshes, skinned meshes (with their morphs and
cloth) and virtual meshes. It does not reach lights, particles, sprites, strand hair or terrain,
and it changes nothing but the pictures: physics, navigation, audio and gameplay see the entity as
before.

## The opacity is a dither

The renderer does not blend an overridden surface. It keeps the opacity's share of the cells of
a 4x4 ordered pattern and discards the rest, in the opaque passes. That is what lets a creature of
many overlapping pieces fade as one: nothing is sorted, depth is written, the shadow thins with the
surface (a caster keeps the same share of the shadow map's texels), and the ink outline rings the
surface where it stands rather than every gap in it.

- **With a temporal filter** -- TAA, FSR or DLSS -- the pattern turns every frame through its
  sixteen cells and the filter resolves it into a see-through surface. This is the look it is
  made for.
- **Without one** the pattern holds still: a screen door, which at 0.5 is a checkerboard. Use it
  for short fades, or keep a transparent material where a still frame has to look translucent.
- `dither` moves which cells are kept. Pieces of one model should share a value (the default), so a
  shirt's gaps don't show the body under it; two ghosts standing in each other can differ.

At low opacities the gaps are too wide to close, so the ink fades out below about a sixth.

## What it costs

Nothing, where nothing has one. An overridden mesh is drawn on the classic vertex path (as a
swaying or first-person material is) rather than the GPU-driven one, and a frame with an overridden
*virtual* model draws its virtual raster without early depth, so an override is for a few creatures
and a dissolve at a time rather than a whole forest. The ray-traced reflections and the voxel GI see
an overridden mesh untinted and whole until its opacity is 0.

## Tests

`crates/ackee_render/tests/appearance.rs` runs every case on both tiers (and on Direct3D 12 with
`WGPU_BACKEND=dx12`): a plain override is no override byte for byte, the tint is the colour a
material of that colour draws (toon shading included), the nearest override wins, the opacity keeps
its share, at 0 nothing is drawn or cast, the shadow thins, skinned and virtual models take it, the
ink rings a dithered block without inking its gaps, and TAA resolves the dither into grey.
