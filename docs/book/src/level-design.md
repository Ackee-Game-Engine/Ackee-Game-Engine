# Level design

The **Level Design** panel (**Window > Level Design**) holds the tools for building a level
before its art exists, and for dressing it afterwards. You block out spaces with parametric
shapes, lay roads, fences and cables along splines, paint colour onto placed props, scatter
dressing over surfaces, and turn what you built into prefabs. Blender stays the modelling tool;
blockouts go to it and come back as final art through the [live link](editor.md#the-live-link).
The design is in [ADR 0111](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0111-blockout-and-level-design.md).

## How it works: sections, and what the editor builds from them

A blockout, a spline and vertex paint are each a section of an entity (`blockout`, `spline`,
`vertex_paint`) that the editor *builds from*. Change the section, in the Inspector, through the
MCP server's `scene.set_section`, or by undoing, and the editor rebuilds the entity's `mesh` (a
generated `.glb`), its `TriMesh` collider and, for a spline, its instances. The game needs none of
the three (it keeps only a spline's curve, for gameplay to [follow](#splines)): it draws and collides with the generated meshes like any imported model,
so they cook, pack, stream and bake as models do.

Generated meshes live under `generated/` in the asset directory, named by a hash of what they
were built from. The same blockout always names the same file, so commit the folder with your
scenes. A missing file is rebuilt from its section the next time an edit names it, and the
editor's `rebuild_level_design` rebuilds every one a scene uses.

## Blockouts

The panel's **Blockout** row places a **Box**, **Stairs**, **Ramp**, **Arch** or **Cylinder** in
front of the camera. While snapping is on (the toolbar's magnet), the position and the size snap
to the move step. In the Inspector's **Blockout** card you set:

- the size in metres (width X, height Y, depth Z), and the shape's own counts: steps,
  segments, an arch's opening radius and the height of its straight sides;
- the **origin**: the middle of the base (the default, so the shape stands where you put it),
  the middle, or the corner with the smallest X, Y and Z (which keeps a grid-sized shape's edges
  on the grid);
- **UV repeats a metre**: the UVs are box-projected, so a texture keeps its size on every face,
  cut faces included;
- **Collision**: a `TriMesh` collider of the mesh, on by default.

Stairs and ramps rise towards -Z, the way the camera looks by default.

**Cuts** take shapes away: **Cut Doorway** puts a 1 m by 2.1 m opening through the middle of
the selected blockout, across its thinnest side. For a window or anything else, place a second
blockout where the hole should be, select it, then select the wall last, and press **Subtract**
(or **Level Design > Subtract from Last Selected** in the scene view's menu). The cutter becomes
one of the wall's cuts and is deleted. It may be moved, turned about Y and scaled along its own
axes. Cuts are kept in order in the section, so you can still change or remove any of them.

Subtraction is deterministic: the same blockout gives the same bytes in every run, on every
machine, and a test pins them. It is meant for blocking out. Faces are split where cuts cross
them, and there is no bevelling or UV editing beyond the automatic projection; that work belongs
in Blender.

### To Blender and back

Select the blockouts, give the model a name and a folder under **Blender**, and press **Send to
Blender**. The editor:

1. merges them into one model in the first one's space;
2. keeps it at `<project>/.ackee/livelink/<name>/<name>.glb`, which is the file to open in
   Blender;
3. imports it as `<folder>/<name>.glb`, as if the add-on had sent it.

When you send the finished model back from Blender's **Export to Ackee** under the same name,
it is a reimport of that file, and everything that uses it shows the final art in place. Tick
**Replace with the model** to have the first blockout take the imported model as its mesh and
collider straight away, and the others deleted. That is one undo step together with the import.

## Splines

**Spline** places a curve of two points. Select it to see its points (squares) and handles
(circles) in the scene view.

- Drag a point to move it, or a handle to shape the curve. Points move on the horizontal plane
  through themselves.
- **Ctrl+click** adds a point at the end, under the cursor.
- **Delete** with the cursor over a point removes it. A spline keeps at least two points.

A point without a handle of its own gets a smooth automatic one, drawn grey; dragging that
handle makes it the point's own. Each point also has a **roll**, which banks the curve there, and
**Closed loop** in the Inspector joins the last point to the first.

In the Inspector's **Spline** card:

- **Bend a mesh along it** bends a model's first primitive along the curve, its chosen axis
  (by default -Z, the way models face) running along the spline. **Repeat** lays copies end to
  end, each stretched a little so they fill the curve exactly; off, one copy stretches over the
  whole of it. **Collision** gives the spline a collider of the bent triangles.
- **Place instances on it** places a model or a prefab every **Spacing** metres, from **Start**
  to **End** metres in from the ends, offset to the right, up and ahead of the curve, turned to
  follow it or not, with a random turn and size from a **Seed**.

Instances are child entities named `Spline Instance 1`, `2`, and so on. Rebuilding replaces
those and keeps every other child. Rename one to keep it as your own.

While you drag a handle, only the curve is drawn; the bend and the instances are rebuilt when
you let go, and the whole drag is one undo step. The same spline always builds the same mesh
and the same instances, so undoing and redoing, or saving and opening again, changes nothing.
The curve is kept at run time too (ABI 1.51), in world metres through the entity's transform,
so gameplay can follow it: `ctx.spline_at(road, distance)` gives the position and the forward,
right and up directions that far along (clamped to the ends), `ctx.spline_length(road)` its
length and `ctx.spline_nearest(road, point)` the distance along it nearest a point. C++ has the
same names (`std::optional`), graphs **Spline At Distance**, **Spline Length** and **Nearest On
Spline** under World|Splines. A spline on a moving entity follows it, its curve remade when the
transform changes.

## Vertex paint

Turn on **Paint**, select a placed model, and drag over it in the scene view. The brush ring
shows its **radius** on the surface. **Strength** is how far each dab goes towards the colour,
fading out to the ring's edge. **Fill** paints every vertex and **Clear** takes the paint off.

Paint belongs to the one instance you painted, not to the model. The editor writes a copy of the
model with the colours as vertex colour, which the renderer multiplies into the base colour, and
the instance draws that copy; the model's other instances are untouched. A stroke is one undo
step. The colours are kept per vertex of the model's first primitive. If the model is reimported
with a different number of vertices, the editor refuses the old paint rather than smear it, and
says so.

Blockouts and splines are rebuilt from their sections, so they are not painted. Neither is
virtual geometry, which has no vertex path. Texture blends cannot be painted yet: the section
keeps room for them, but nothing paints them, and a material graph's **Paint Weights** node reads
zero.

## Placing

- **Snapping**: the toolbar's surface-snapping button puts what you move on the surface under
  the cursor, and the align button turns it to the surface's normal. Hold **V** to snap to the
  nearest vertex, and **M** measures. **Presets** next to the snap sizes sets them all at once
  (Blockout, Architecture, Props, Fine) and saves your own under a name; saved presets are kept
  in the project's editor preferences.
- **Scatter**: turn on **Brush**, choose a model or a prefab, and drag over any surface: meshes,
  blockouts or a terrain. Each dab drops up to **Per dab** instances under random points of the
  ring, at least **Spacing** apart, with a random turn of up to **Turn** degrees and a size in
  **Scale**. **Align to surface** stands them on the surface's normal, and **Sink** sets them
  slightly into it. Hold **Ctrl** to erase. Instances go into a group, `Scatter: <name>`, that you
  move, hide or delete as one. A stroke is one undo step, and the same strokes with the same
  **Seed** place the same instances.
- **Pivot**: **To bottom**, **To center** and **To gizmo pivot** move the selected group's origin
  without moving what it holds, so the gizmo turns and scales it around the new point. A mesh's
  own origin is its model's, so group the entity first. A prefab's root is moved by opening the
  prefab.

## Prefabs from the level

- **Make from selection** writes the selection to the prefab path, first grouping several
  entities at the middle of the bottom of their bounds, and puts one instance in its place. It
  is also on the scene view's menu as **Level Design > Make Prefab from Selection**.
- **Replace selection** swaps each selected entity for an instance of the prefab, where it
  stood. The ids are kept, so anything that referred to an entity refers to its replacement.

With a prefab instance selected, you can edit [variants](editor.md#prefabs) from the scene view:

- Change the instance, then press **Save as variant**: its changes become a new variant of its
  prefab, and the instance uses the variant with nothing left over.
- The drop-down below switches the instance between the prefabs of its family (the base and
  every variant of it), keeping its place and its own changes.
- **Apply all** writes every change the instance makes into the prefab or variant it uses, so
  every instance of that one gets them.

Each is one undo step.
