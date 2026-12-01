# Highlights: an outline that shows through walls

A game marks things for the player: the objective behind a wall, a teammate in the fog, the
door the cursor is on, the enemies a perk lets you see through cover. Put a **`Highlight`** on
the entity and the renderer draws a line round it, and round everything under it, where it is
seen and where something stands in front of it
([ADR 0153](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0153-six-things-a-game-asked-for.md)).

```rust
use ackee::{Color, Value};

// The objective: an amber line, three pixels wide, through anything in front of it.
ctx.set_field(objective, "Highlight", "color", Value::Color(Color::rgba(1.0, 0.7, 0.1, 1.0)));
ctx.set_field(objective, "Highlight", "width", Value::F32(3.0));

// Enemies seen through cover while a perk lasts: only where they are hidden, with a faint
// ghost of the body beside the line.
ctx.set_field(enemy, "Highlight", "color", Value::Color(Color::rgba(0.6, 0.9, 1.0, 1.0)));
ctx.set_field(enemy, "Highlight", "mode", Value::U32(2));
ctx.set_field(enemy, "Highlight", "fill", Value::F32(0.25));

// And off again: no alpha is no highlight.
ctx.set_field(enemy, "Highlight", "color", Value::Color(Color::rgba(0.0, 0.0, 0.0, 0.0)));
```

```cpp
set_field(objective, "Highlight", "color", ackee::Color::rgba(1.0f, 0.7f, 0.1f, 1.0f));
set_field(objective, "Highlight", "width", 3.0f);
set_field(enemy, "Highlight", "mode", std::uint32_t{2});
set_field(enemy, "Highlight", "fill", 0.25f);
```

Every entity has the four fields, whether or not the component is there: one without reads none
(a white line at no alpha), and writing any field adds the component with the others as they
were. There is nothing to put in a scene file, and no ABI call of its own: it is an engine
component reached by name, as [`Appearance`](appearance.md) and `Visibility` are.

| Field | Type | What it does |
|---|---|---|
| `color` | colour | The line's colour, linear RGB **as the screen shows it**: it is not lit, fogged or exposed, and comes out the same under any tonemapper and grade. Its alpha is how much of the line there is; 0 is no highlight |
| `width` | `f32` | The line's width in pixels at 1080 lines, outside the silhouette, up to 8. It scales with the frame's height (6 pixels at 2160 lines for 3), and a line asked for is never under a pixel |
| `mode` | `u32` | Where it shows. 0: where the entity is seen and where it is hidden, its whole silhouette. 1: only where it is the nearest surface, so walls cut the line off. 2: only where something stands in front of it, so nothing shows while it is in plain sight |
| `fill` | `f32` | How much of the colour fills the silhouette where it is hidden, 0 to 1: a ghost of the thing behind the wall. Never where the entity is seen |

## What it reaches

The entity's meshes and skinned meshes, and those of everything under it in the hierarchy. The
**nearest** `Highlight` up the hierarchy wins, so a weapon in a highlighted character's hand
is lined with the character, and a child that should not be carries one of its own with no
alpha.

Entities with the same four values share one silhouette: two highlighted crates standing
together get one line round both. A frame draws up to fifteen different looks; past that the
rest draw with the last.

Not virtual geometry, terrain, foliage, crowds, hair strands or particles, which are not drawn
entity by entity. A masked material is lined along what its cutoff keeps.

## How it is drawn, and what it costs

While nothing is highlighted, nothing is drawn and no pass is in the frame.

With a highlight, the highlighted meshes are drawn again into a one-byte mask the size of the
frame: once with no depth test, marking where each is, and once over the frame's depth, marking
where it is the nearest surface. They go through the same vertex stages the depth pre-pass
uses, so a skinned, posed, morphing or swaying mesh lands exactly where the picture has it.
A pass over the frame then lines the mask's edges and fills what is hidden. It runs after
everything that blends (so glass, smoke and rain do not hide a mark) and before the temporal
filter and the upscaler, which resolve the line like any other edge. A highlight therefore
needs the depth pre-pass, which the frame draws if it was not drawing one.

A highlighted entity is drawn by the vertex path, is not culled by rooms and portals, and keeps
its mesh at the distance where an impostor would stand in for it, so that the line can be drawn
from it wherever it is. It is still culled by the camera's view: a thing behind the player has
no line.

Both render tiers draw highlights the same way. They are not drawn in a debug view or under an
orthographic camera.
