# The editor

```bash
target/debug/ackee edit samples/blaster_rust
```

`ackee edit` builds the project's gameplay module and opens its startup scene in the Ackee
Editor. It works the same for C++ and Rust projects: the editor sees reflected properties from
either language.

![The Ackee Editor](images/editor.png)

## Panels

- **Viewport:** the scene camera, or the game camera while playing. Right-drag to look (with
  WASD/QE to fly), middle-drag to pan, Alt+left-drag to orbit, the wheel to zoom, **F** to
  frame the selection. Click to select, Ctrl+click to add to the selection. **W / E / R**
  switch between the move, rotate and scale gizmos, with local/world space and snapping in the
  toolbar; the gizmo works in world space, also on children. Drag prefabs and models from the
  content browser into the view to place them.
  - A selected point light shows how far it reaches, a spot light its cone (and the brighter
    inner cone), and a light probe volume its box with a dot for every probe.
  - The toolbar's view menu shows the scene **Lit** or as a debug view: **Albedo** (material
    colors), **Normals**, **Light clusters** (how many point and spot lights reach each part of
    the view: blue for none, green, red at 16, white beyond), **Shadow cascades** (red, green,
    blue and yellow bands for the sun's shadow cascades) and **Overdraw** (brighter where
    surfaces are drawn over each other).
  - The toolbar's **Physics** toggle outlines every collider, joint and contact, while editing
    (colliders where the scene puts them) and in play mode (where the simulation has them).
  - The selection's own collider is outlined in green and its joint drawn in orange: the
    anchor cross and axis, a hinge's arc between its limits, a slider's travel, a rope's
    reach, a ball joint's swing cone and twist range. With the toolbar's **Collider** toggle
    on, the scale tool (R) resizes the collider's shape instead of the entity: boxes by axis,
    balls by the largest change, capsules and cylinders along and across their axis.
  - **Simulate** in the toolbar runs two seconds of physics on the selected bodies while
    everything else stays put, and keeps where they land (one undo step). Use it to drop props
    onto the floor or settle a pile of crates. Only primitive colliders take part.
  - **Ragdolls:** a skinned entity's inspector has a Ragdoll section (add it from the
    component menu): the asset file, the starting mode, motor strength and balance, the mass
    for a generated ragdoll and the get-up clips. **Generate** builds a ragdoll from the
    skeleton and skin weights, saves it next to the model as `<model>.ragdoll.ron` and names
    it in the entity, all as one undo step; the skeleton view lists every joint with a mark
    on the ones that have bodies; the bones list edits each bone's shape, offset, rotation,
    mass share, drive and joint limits in the file, with undo. The selection's bones are
    outlined in the scene view (magenta) with their swing cones and twist ranges, and
    **Preview** simulates the ragdoll loose in a copy of the scene for three seconds and draws
    where its bones go (cyan) without changing anything.
- **Hierarchy:** the scene as a tree, with a filter. Create entities from presets (Empty, Cube,
  Sphere, Plane, Capsule, Physics Cube, Directional Light, Point Light, Spot Light, Camera,
  Sprite, 2D Camera, Particle Emitter), at the top level or as children (right-click > Create Child); rename, duplicate
  (Ctrl+D) and delete them. Ctrl+click adds to the selection and Shift+click selects a range;
  duplicate, delete and dragging act on the whole selection as one undo step.
  - Drag entities onto another entity to make them its children, or onto the top or bottom
    edge of a row to place them before or after it. Dropping below the last row moves them to
    the top level (so does right-click > Unparent). Entities keep their place in the world.
  - Children that a prefab defines are shown greyed out under the instance. They belong to the
    prefab, so they can't be edited, moved or deleted on their own; children you add to an
    instance are saved on the instance.
- **Inspector:** edits every engine component (transform, mesh, material, camera, directional,
  point and spot light, light probes, terrain, streaming source, rigid body, collider, joint,
  character controller, replicated, sprite, 2D camera, particles, animator, ragdoll, character,
  socket) and gameplay
  component properties, with a language badge for each component. Prefab instances show
  overridden values, which you can reset. **Add Component** adds any of them except a joint.
  - Engine components are drawn from their reflected fields (ranges become sliders, colors
    color pickers, asset paths drop targets).
  - To set an entity property, drag an entity from the hierarchy onto the field. Copies made with
    Duplicate point at each other's copies.
- **Scene Settings:** the environment (sky and sky intensity, exposure, bloom, anti-aliasing,
  ambient occlusion, gravity) and globals.
- **Content Browser:** the asset directory. Open scenes, place prefabs and models, and drag
  textures onto material or sprite texture fields.
- **Console:** the engine log and build output.
- **Profiler:** frame times and a per-scope breakdown ([Profiling](profiling.md)).
- **Terrain:** creates terrains, and sculpts, paints and plants the selected one with brushes in
  the viewport, with heightmap import and export; see [Terrain](terrain.md#editing-terrain).

- **Character:** the character creator, on the project's content pack; see [The character
  creator](#the-character-creator) below.

- **Graph editor:** visual scripts open in their own tabs; see
  [Visual scripting](visual-scripting.md#the-graph-editor). An animation graph
  (`*.animgraph.ron`) opens in the same editor, with pose pins and state machines; see
  [Animation graphs](animation-graphs.md).

## Characters

Double-clicking a `*.character.ron` in the content browser selects it and opens the
**Model** section of the inspector. The section is also there for any entity that draws a
character or a glTF mesh, and it is the same view either way.

- **The import report** heads it: joints, primitives, shapes and clips, with every warning
  `ackee import` would print (a skeleton over the Downlevel joint limit, an 8K texture, a
  model with no line in `LICENSES.md`). See [Characters](characters.md).
- **Preview** plays the model on an entity of its own, spawned into the editor's live world
  beside the scene and left out of the document. Pick a clip, drag the scrub bar, press Play,
  hold a shape at a weight with the morph sliders, try an outfit from the variant combo or a
  level of detail from the LOD combo. None of it is saved: a preview never makes the scene
  unsaved, and closing it takes it away again.
- **Skeleton** lists every joint, parents first. Clicking one highlights it in the scene
  view, and the four checkboxes above the list decide what is drawn over the character:
  **Bones** (a line from each joint to its children with a cross at each joint), **Sockets**
  (three axes wherever something is attached), **IK** (the rig's limb chains, which way each
  knee or elbow is poled, the targets anything is being pulled to and the rays the feet cast)
  and **Hair** (the grooms' guide strands).
- **Primitives**, **Sockets**, **Hair** and **Cloth** list what the character is made of:
  the meshes with their materials and the material each outfit variant puts on them, the
  joints things attach to, the grooms with their strand and point counts, and the painted
  cloth regions. See [Rigs and IK](rigs-and-ik.md) and [Character side-car
  files](reference/character-sidecars.md).
- **Face performance** plays a `*.facecap.ron` on the preview through the character's face
  map and says which of the fifty-two ARKit shapes this character cannot make. Double-clicking
  a `*.facecap.ron` in the content browser plays it on whatever the preview is showing. See
  [Faces and capture](faces-and-capture.md).

Two inspector sections go with them. **Character** names the `*.character.ron` an entity
wears, picks its outfit from the variants the model actually has, and turns foot placement on;
where the character was baked in the creator, **Edit in the creator** opens the recipe it came
from. **Socket** puts a child entity on a joint of the parent's skeleton — the combo offers
the parent's joints and the sockets its character names — with an offset and a rotation.

## The character creator

The **Character** tab (Window menu) builds a human from a content pack: the project's
`content/humans` where it has one, else the engine's, else whatever `ACKEE_HUMAN_PACK` names.
Double-clicking a `*.creator.ron` opens it here.

- **Body** and **Face** hold the pack's sliders, each between its own limits. Nothing is
  clamped: a value the base cannot make is refused, by name, on the line under the panel.
- **Skin** picks a preset and moves melanin, redness and roughness off it; **Eyes** is a row
  of swatches; **Hair** picks a groom and the colours its strands fade between; **Outfits**
  are checkboxes, worn together in the order they are ticked.
- **Undo** and **Redo** are the creator's own: a slider drag is one step, and none of it is in
  the scene's history.
- **Save recipe** writes the `*.creator.ron` — a hundred bytes naming the base, the sliders
  and the selections, not a character.
- **Bake character** writes a self-contained character at the asset root: the glTF, its levels
  of detail, a ragdoll, a rig, a retarget profile, the grooms, the shape and cloth side-cars,
  a material file per material the base carries with the maps they name, the recipe and a
  `LICENSES.md`. They name each other by their bare names, which is why they go at the root of
  an asset directory and nowhere else.
  Two bakes of one recipe write the same bytes, so a baked character can be committed.
  **Bake and place** also puts it in the open scene, as one undo step.

See [The character creator](character-creator.md) for the pack's format and the bake's
output, and [the MCP reference](reference/mcp-tools.md) for the `character.*` and `creator.*`
tools, which do all of this headless.

## Playing

**Ctrl+P** or **Play** runs the scene inside the editor with the game camera; the game gets the
keyboard and mouse while the viewport has focus (Esc releases it). **Pause** and **Step**
freeze and advance single frames. **Stop** restores the scene exactly as it was before you
pressed Play.

### Playing a networked game

The **Network** panel (Window menu) sets how Play plays the scene: **Standalone**, **Listen
server + clients** or **Dedicated server + clients**, with one to four clients and the
latency, jitter, packet loss, duplicates and reordering every client's link has. With a
server mode, Play makes the editor's world the server and starts a world per client in the
same process, each with its own copy of the scene and the gameplay modules, connected over the
loopback transport.

Each client gets a **Client N** view beside the viewport, showing its game camera; drag it
anywhere like any panel. Click a view to play as that client (a green border shows which
view has the keyboard); click the viewport to go back to the server (a listen server's own
player). Every view shows its world's stats in the corner: round-trip time, packet loss,
kilobits a second each way, snapshot size and mispredictions. The Network panel lists them all
while playing. Pause, Step and Stop apply to every world; Stop closes the client views.

See [Networking](networking.md) for what the worlds exchange.

## Undo, saving and building

- **Ctrl+Z / Ctrl+Y** undo and redo every edit; drags merge into a single step.
- **Ctrl+S** saves the scene; **Ctrl+Shift+S** saves it under a new name.
- **Build** (toolbar, or Project > Build Gameplay Module) runs `ackee build`, and the editor
  hot-reloads the module when it finishes.
- **Project > Bake Lighting** bakes the scene's light probe volumes as the scene is now, saved
  or not, and shows the result right away ([Baked lighting](rendering.md#baked-lighting)).
- **Project > Package Game** runs `ackee package`
  ([Cooking and packaging](packaging.md)).
- **Project > Project Settings** edits `ackee.toml`'s startup scene, input map, window and
  collision layers (names and a matrix of which pairs collide), keeping the file's comments.
  Layer changes apply to the open scene right away.

## Screenshots without a window

The editor can render itself headless, which the tests and CI use:

```bash
target/debug/ackee edit samples/demo_cpp --screenshot editor.png --size 1600x900 --select Player
```

Add `--play 120` to press Play and capture the 120th frame, and `--graph path/to/File.graph.ron`
to open a graph in the graph editor first.
