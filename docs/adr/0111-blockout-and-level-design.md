# ADR 0111: Level design: sections the editor builds from, generated files named by their inputs, and boolean subtraction that is the same everywhere

- **Status:** Accepted (Phase 78)
- **Date:** 2026-10-26

## Context

Levels are built from imported models, and before the art exists a level designer needs to
block a space out, lay roads and fences along curves, paint variation onto placed props,
scatter dressing, and turn what was built into prefabs. Phase 78 asked for those tools in the
editor while Blender stays the modelling tool: parametric blockout shapes with deterministic
boolean subtraction that become static meshes with collision and automatic UVs and go to
Blender through Phase 24's link; a general spline with meshes bent along it and instances on it;
per-instance vertex paint, with texture blends through Phase 74's layers (not built yet);
placement tools; and prefabs from the level, with Phase 47a's variants edited from the viewport.

Three facts shaped the design. The renderer caches meshes by path and never reloads one. A game
should not need to know about any of this: blockouts must collide and draw through the paths
every imported model already takes, cooked and packaged the same way. And "the same blockout
yields byte-identical meshes in every run" has to hold on the Windows machine and on the Linux
CI alike.

## Decision

### Three sections the editor builds from, and nothing new for the game

`ackee_scene::level_design` adds `blockout`, `spline` and `vertex_paint` sections to an entity.
Each is a *source*. The editor builds what it describes into the entity's ordinary sections in
the same edit: a `mesh` naming a generated `.glb`, a `TriMesh` collider of the same file, and
for a spline its instances as children named `Spline Instance N`. One hook,
`Editor::derive_level_design`, runs on every edit that reaches the history (`perform` and
`apply_step`), so the inspector, the MCP server's `set_section`, a paste, a prefab and an undo
all keep the mesh in step with its section. A game loads none of the three sections: it draws
and collides with what the editor wrote, which cooks, packs, streams and bakes like any model.

An entity carries at most one of the three. Taking a `blockout` section off keeps its mesh,
which turns the blockout into a plain static mesh; taking `vertex_paint` off puts the model it
was painted on back. A collider the designer chose themselves (a box, the hull of another
model) is left alone; only a collider that names a generated file is the section's.

Rejected: building the meshes at load time in the engine. That would need a way to give the
renderer, the physics, the cook and the light bake an in-memory mesh, each its own change in
code other phases are editing now, and every one of them already reads a `.glb` path.

### Generated files are named by what they were built from

A generated file is `generated/<blockout|spline|paint>/<key>.glb` under the asset directory,
where the key is FNV-1a over the generator's version, the section's RON text and, for paint and
bends, the source model's bytes. So:

- the same section always names the same file, and two identical blockouts share one;
- a changed section never shows a stale mesh, because the path changes with it;
- undo writes nothing back, because the earlier file is still there;
- a file that is missing (a checkout without `generated/`, or one removed after a drag) is
  rebuilt from the section when an edit that names it is applied, and
  `Editor::rebuild_level_design` rebuilds every file a scene names.

The files are meant to be committed beside the scene. A drag writes a file per frame; when the
interaction ends, the files written during it that the scene no longer names are removed. Bends
and paint carry the source model's materials and textures, and exporting those again on every
frame of a drag would take seconds. So a spline's bend and instances wait while a handle is
dragged (`set_defer_splines`): the scene view draws the curve, and `rebuild_spline` builds the
rest into the drag's own undo step when it ends. A paint stroke changes colours in memory
(`PaintStroke`), which the scene view draws as dots over the model, and is written once when
it ends: one undo step and one file.

### Boolean subtraction that is the same everywhere

`ackee_geometry::blockout` builds each shape as convex polygons: a profile pushed along an
axis, with caps tiled by convex pieces, and a right-handed basis so a counter-clockwise profile
faces out. Cuts are subtracted in order by the BSP-tree method (Laidlaw, Trumbore and Hughes, as
`csg.js` writes it). Everything is `f64` built from the four exactly rounded operations and the
square root. Sine and cosine come from `ackee_geometry::exact::sin_cos_degrees`: a reduced
Taylor series in basic arithmetic, exact at quarter turns, because each platform's maths library
rounds `sin` its own way. The algorithm runs sequentially over polygon lists whose order the
input fixes; positions are quantized to 1/65,536 m and welded through an ordered map; and a
corner of one polygon that lies on another's edge (a T-junction, left by a cut or by a cap's
tiling) is put into that edge, with that polygon fanned from its centre, so the mesh is closed
and nothing sparkles through. UVs are box-projected from the face normal in metres times a
scale, so a cut's reveal has the wall's texel density. A test pins six mesh hashes: five shapes
and a wall with a doorway and a round window.

Rejected: a half-edge kernel or exact arithmetic. Blockouts need closed, deterministic solids
of tens to hundreds of faces, not a modelling suite, and Blender is where final art is made.

### Blender through the live link, in both directions

`export_blockouts_to_blender` merges the chosen blockouts into one model in the first one's
space. It hands the model to `receive_live_link` as if the Blender add-on had sent it: the file
is kept at `.ackee/livelink/<name>/<name>.glb`, the file to open in Blender, and imported as
`<folder>/<name>.glb`. When the artist sends the final model back under the same name, it is a
reimport of that file, which keeps every entity that uses it where it is. With `replace`, the
first blockout takes the model as its mesh and collider and the rest are deleted, in one undo
step with the import.

### Splines: Béziers with one handle, measured by a table

A spline is a chain of cubic Béziers through its points. Each point has one handle, which the
curve leaves along and arrives from the opposite way; without one it gets the Catmull–Rom
handle. Distances come from a table of 64 chords a segment. Frames are upright (forward ×
world up), turned by each point's roll. A mesh is bent by sending each vertex, by its place
along the mesh's forward axis, to the frame at that distance. It is repeated end to end and
stretched to fit, and the mapping of axes is right-handed so the mesh is never turned inside
out. A test holds the bend to a million-step walk of the curve within a millimetre. Instances
are spaced along it with seeded jitter. The editor bakes both, so a game sees a static mesh and
child entities. A script that wants to follow a spline at run time needs a call that ABI 1.51
does not have yet (recorded under "blockout (p78)" in the 1.51 needs). *(2026-11-07: ABI 1.51
has it, [ADR 0125](0125-abi-1-51.md). `ackee_engine::splines` keeps the section at run time as a `SplinePath`,
the curve carried through the entity's transform into world metres, and `spline_sample`,
`spline_length` and `spline_nearest` answer from it; the editor builds the same curve through the
function that moved there.)*

### Vertex paint is a copy of the model with `COLOR_0`

`vertex_paint` holds the source model's path, its first primitive's vertex count when painted,
and sRGB colours with alpha as runs of equal values, which keep a scene file short when most of
a mesh is one colour. The editor writes a copy of the source with linear `COLOR_0` (which the
renderer multiplies into the base colour) and points the entity's mesh at it, so one placed
instance of a rock is painted and the others are not, in every render path, with no renderer
change. If the source is reimported with another vertex count, the paint is refused with a
message rather than smeared over the wrong vertices.

**Texture blends are deferred to Phase 74.** The section already has `layers`: a weight per
vertex for each of Phase 74's material layers, by the layer's name, in the same vertex order
and the same runs. It is read and written so that paint survives a round trip through this
editor; nothing paints or draws it yet. When Phase 74 lands, the brush gains a layer channel
and the generated copy gains the weights as a vertex attribute its layered material reads. *Update 2026-12-08:* Phase 74 is built
([ADR 0117](0117-material-graphs.md)), but this is not: no brush paints `layers`, and the Paint
Weights node reads zero.

### Placement and prefabs

Surface and normal snapping, vertex snapping and the measuring tool were already in the
editor's scene view. Phase 78 adds four things.

- **Snap presets.** Built-in presets and ones the designer saves, kept in the editor's
  preferences.
- **A scatter brush** (`Editor::scatter_dab`, `erase_scatter`). It drops a model or a prefab
  onto whatever surface is under random points of its disc, with random turns and sizes, kept
  apart by a spacing, into a group of its own. The numbers come from the brush's seed and each
  dab's number, so the same strokes over the same scene replay. One stroke is one undo step.
- **Pivot editing** (`move_pivot`). It moves a group's origin while its children stay where
  they are.
- **Prefabs from the level.** A selection can become a new prefab (grouped first when there
  are several), entities can be swapped for instances of a prefab in place (keeping their ids,
  so references hold), an instance's changes can be saved as a variant of its prefab, an
  instance can switch to another variant of its family, and all of an instance's changes can be
  applied to the prefab or variant it uses.

## Consequences

- Scenes made with these tools carry a `generated/` folder of `.glb` files that must be
  committed with them; `rebuild_level_design` recreates any that are missing.
- A painted instance is its own mesh and is not instanced with its unpainted twins. That is fine
  for the dressing the tool is for, and wrong for thousands of copies, which want Phase 74's
  layers or a material parameter.
- The bend is CPU-built at edit time. A run-time spline mesh (a cable that moves) is not part of
  this phase.
- Each painted or bent copy that a session shows is uploaded to the GPU once and stays in the
  render cache until the editor closes, like every mesh the editor has loaded.
- The pinned blockout hashes change only on purpose, together with a bump of
  `GENERATOR_VERSION`.
