# ADR 0160: Triangles in the UI

- **Status:** Accepted
- **Date:** 2026-12-17
- **Builds on:** [ADR 0001](0001-c-abi-over-cxx.md) (the C ABI),
  [ADR 0123](0123-generated-abi-shims.md) (the ABI table and its kinds)

## Context

A game with armoured vehicles shows what is inside one: the hull's plates and the crew, gun and
engine drawn flat in the hangar, and a small panel of the same picture where a shell struck. The
game projects the plates and the modules into the screen itself; what it needs from the engine is
a way to fill the shapes that come out. The UI could draw rectangles, rounded rectangles, borders,
gradients, images, nine-slices, text and turned quads. None of them is an arbitrary triangle, and
building one from thin quads is slow and leaves seams.

## Decision

### One call (ABI 1.58)

`ui_triangles(points, colors, count)` fills `count / 3` triangles. `points` and `colors` are each
`count` long, a colour to a vertex, blended across its triangle; a remainder is left out, and null
arrays or a count of 0 draw nothing. Positions are UI units, as every UI draw's are. In Rust,
C++ and graphs (`native.ui_triangles`, an array of `vec2` and an array of `color`). The SDKs take
two lists and send the shorter one's length down to a multiple of three.

The arrays are parallel rather than one array of a vertex struct so a game passes what it already
has, points and colours, and the ABI gains no new type.

### A command the UI already knows how to draw

`UiCommand::Triangles { points, colors }` is drawn by the renderer's `push_polygon`, the path the
rounded rectangles, gradients and turned quads take: each triangle scaled by the UI scale, cut by
the clip rectangle with its colours following the cut, and added to the solid batch. A screenful
of them is one draw call, and world canvases take them as they take the rest.

### A new kind for the ABI table

The host's shims are generated from the ABI table (ADR 0123), which had no kind for two arrays
that share one count. `SlicePair<T, U, N>` is that kind: `const T *, const U *, N` in C, `(&[T],
&[U])` to the engine function, a null array read as empty. It is one more `unsafe` block in
`ackee_abi_core`, under its Miri tests, and none in the host.

## Consequences

- Edges are hard. A game wanting soft edges draws a thin, fading strip of triangles round its
  shape.
- No texture: a triangle is filled with colour only. An image on a triangle would need texture
  coordinates, a call of its own if a game asks for it.
- The command holds a copy of every point and colour, 24 bytes a vertex: a picture of three
  thousand triangles is about 216 KB of commands a frame.
