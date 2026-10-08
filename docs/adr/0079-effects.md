# ADR 0079: Effects: the CPU decides, the GPU draws

- **Status:** Accepted (Phase 41)
- **Date:** 2026-10-08

## Context

Before Phase 41 a particle's size and colour went in a straight line from birth to death, and an
emitter could do nothing else: no curves, flipbooks, collision, sub-emitters, mesh particles, soft
edges or trails, and no editor but the inspector. The Full tier placed particles in a compute pass
from their birth state and age (a closed form, `ParticleEmitter::motion`); the Downlevel tier did
the same sums on the CPU, and the two drew byte-identical pictures.

Phase 41 asked for all of those, with each item's Downlevel behaviour stated, a seeded emitter
replaying the same in C++ and Rust, and an emitter without the new fields drawing exactly as
before. The constraint that shaped every decision is the last two together: gameplay and replays
read particles, so whatever decides where a particle *is* must be the same on every tier and
every machine, while what it *looks like* may use the GPU.

## Decision

### Curves are baked, and read the same way twice

A curve or gradient is baked into 64 samples an emitter (`CurveTables`) when the emitter
changes, and read by linear interpolation between samples (`sample_table`) by the CPU and by
`particles.wgsl` alike. Baking rather than evaluating keys on the GPU keeps the shader's work a
fixed two loads, and reading the samples rather than the keys on the CPU is what keeps the two
tiers byte-identical. An emitter without curves keeps its two-number path, so old scenes draw as
they did.

### What cannot be placed in closed form is stepped on the CPU

A speed or drag curve has no closed form, and neither does a particle that bounces. Such
emitters are **stepped** on the CPU in sub-steps of at most 1/120 s, so the same frame times give
the same paths, and the compute pass takes each stepped particle where it is (a flag in its
state). This keeps one source of truth for position without a GPU read-back.

### Two collisions: one for the game, one for the picture

Collision against the physics scene (`physics: true`) is a CPU raycast along each stepped
particle's last segment, in an exclusive system after the particle walk, on every tier: it moves
particles, kills them and fires sub-emitters, so it is part of the simulation and replays.
Collision against the frame's depth (`depth: true`) is the Full tier's compute pass reading the
pre-pass, and changes only what is drawn -- a bounced or stuck particle is drawn off the surface,
a dead one hidden -- because a GPU read-back of the result would put the GPU's timing into
gameplay. The Downlevel tier draws without it, which the book says.

### Sub-emitters are emitters inside their parent

A sub-emitter is a `ParticleEmitter` held by its parent, read from a `*.particles.ron` file when
the entity is made (three levels at most), seeded from the parent's generator, fired from the
parent's update, and drawn as an emitter of its own. Files rather than inline descriptions let
effects share them, and the editor edits them as files. Nothing on the GPU knows they exist.

### Mesh particles go through the vertex path as meshes

A mesh particle is placed on the CPU (`mesh_instances`) and handed to the renderer as a static
mesh without an entity: model matrix from the particle's position, size and turn, and its colour
and alpha as an appearance override (ADR 0070), so the tint is a multiply and the fade is the
dither the opaque passes already do. They are forced onto the vertex path, because they are a
different set of instances every frame with a colour each, which the GPU-driven path's
persistent instance data is not for. Lighting, shadows, rooms culling and both tiers come free.

### Streaks ride in the instance's padding

A stretched billboard needs its velocity. The instance had twelve bytes of padding, so it carries
`velocity * stretch` there; the compute pass works the velocity out in closed form as the CPU
does, and the vertex shader lays the quad along the stretch as the screen sees it. The instance
did not grow, and an emitter without `stretch` writes zero there, as the padding was.

### Trails are a history on the CPU and a ribbon on the GPU

A trail is a short list of points on the CPU -- an entity's head moved after the sockets, a
particle's kept in step with the particle -- and is drawn one quad a pair of points, widened
toward the eye in the vertex shader by the expansion hair's strands already used, now
`common/ribbon.wgsl` for both. The points are the simulation's; only the widening is the GPU's, so
both tiers draw the same trails.

### The editor previews on the CPU

The particle editor's preview is the emitter on the CPU from a fixed seed at 1/60 s steps,
painted by the panel: the timeline can then seek to any time and show exactly what playing to it
shows, headless tests drive it, and it needs no GPU. Curve and gradient edits live in
`ackee_editor_core::curves`, so the widget is a thin layer that Phase 42 reuses.

## Consequences

- Particles a game reads are the same on every tier and in every replay; the Full tier adds only
  looks (depth collision).
- Stepped emitters cost CPU per particle per sub-step. They are the ones that asked for a curve
  of speed or drag, or for physics collision; most emitters are still placed by the GPU alone.
- Mesh particles and trails are built on the CPU each frame, so very large counts of them are a
  CPU cost; they are meant for tens to hundreds, not the hundred thousand a GPU emitter can draw.
- Sub-emitter and particle-mesh files are references the cook checks and the preloader loads.
