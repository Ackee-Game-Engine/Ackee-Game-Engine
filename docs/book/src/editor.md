# The editor

```bash
target/debug/ackee edit samples/blaster_rust
```

`ackee edit` builds the project's gameplay module and opens its startup scene in the Ackee
Editor. It works the same for C++ and Rust projects: the editor sees reflected properties from
either language.

![The Ackee Editor](images/editor.png)

The window reads from the top down: the menu bar, with the project and the open scene in the
middle of it (and a dot while there are unsaved changes); the toolbar, with the move, rotate
and scale tools, world or local axes, snapping and **Simulate** on the left, **Play**, pause
and step in the middle, and **Build** on the right; the docked panels; and the status bar.
While the game runs, the window wears a Rust-orange line along its top, the scene's name
becomes `PLAYING`, and the view is framed in the same color, so a running game is never
mistaken for the scene.

Its colors are the Ackee mark's: seed black panels, the aril yellow for the selection and
the active tool, Rust orange for play mode, and the C++ blue for prefabs and links. They
live in one module, `ackee_editor::theme`, which every panel draws from. The interface is set
in Hanken Grotesk, and numbers, paths and code in Azeret Mono, the face of the Ackee wordmark;
both are bundled under the SIL Open Font License (`crates/ackee_editor/fonts/`).

The bell at the right of the menu bar keeps every notice the status bar has shown (saves,
builds, bakes, errors), newest first, with a dot while there are ones you have not seen; the
status bar itself forgets a notice after six seconds.

How the panels are arranged is yours, not the project's: the layout is saved when the editor
closes, in `<project>/.ackee/layout.ron` beside your breakpoints and out of version control,
and restored the next time the project opens. Graph tabs and client views belong to a session
and are not part of it. **Window > Reset Layout** goes back to the default.

## The command palette

**Ctrl+K** (or **Search or run** in the menu bar) opens one field that does anything with a
name: run a command (save, play, build, bake, the tools, the view), create any preset in
front of the camera, select and frame an entity, open an asset as a double-click in the
Content panel would (scenes and graphs open, prefabs and models are placed, a folder is shown),
or bring a panel forward. Typing matches loosely ("pl" finds Point Light) and the best match
leads; **Up** and **Down** move, **Enter** runs the lit row, **Tab** narrows the list to one
kind of thing, **Esc** closes it. Changing the scene from it is refused while the game runs,
as it is everywhere else.

## Panels

- **Viewport:** the scene camera, or the game camera while playing. Right-drag to look (with
  WASD/QE to fly), middle-drag to pan, Alt+left-drag to orbit, the wheel to zoom, **F** to
  frame the selection. Click to select, Ctrl+click to add to the selection. **W / E / R**
  switch between the move, rotate and scale gizmos, with local/world space and snapping in the
  toolbar; the gizmo works in world space, also on children. The strip above the view holds what
  belongs to the view: the **Scene / Game** camera switch, the shading menu, and the
  **Physics** and **Collider** overlays. Drag prefabs and models from the
  content browser into the view to place them.
  - A selected point light shows how far it reaches, a spot light its cone (and the brighter
    inner cone), and a light probe volume its box with a dot for every probe.
  - The view's shading menu shows the scene **Lit** or as a debug view: **Albedo** (material
    colors), **Normals**, **Light clusters** (how many point and spot lights reach each part of
    the view: blue for none, green, red at 16, white beyond), **Shadow cascades** (red, green,
    blue and yellow bands for the sun's shadow cascades) and **Overdraw** (brighter where
    surfaces are drawn over each other).
  - The view's **Physics** toggle outlines every collider, joint and contact, while editing
    (colliders where the scene puts them) and in play mode (where the simulation has them).
  - The selection's own collider is outlined in green and its joint drawn in orange: the
    anchor cross and axis, a hinge's arc between its limits, a slider's travel, a rope's
    reach, a ball joint's swing cone and twist range. With the view's **Collider** toggle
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
- **Hierarchy:** the scene as a tree, with a filter and an icon for what each entity is
  (light, camera, mesh, physics body, script, sprite, particles). Create entities from presets (Empty, Cube,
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
  character controller, replicated, sprite, 2D camera, particles, wind zone, animator, ragdoll,
  character, socket) and gameplay
  component properties. Each component is a card that folds away, with its icon, a language
  tag on gameplay components (Rust in the mark's orange, C++ in its blue) and a menu at its
  right end that removes it; a component that comes from a prefab is tagged **PREFAB** and
  stays. The filter above the cards narrows them by name, which is the quick way to one
  component among a dozen. On a prefab instance, a property the instance overrides is marked
  with a dot in the accent color; the arrow at the end of its row, or a right-click on its
  label, puts it back to what the prefab says. **Add component** adds any of them except a
  joint.
  - Engine components are drawn from their reflected fields (ranges become sliders, colors
    color pickers, asset paths drop targets).
  - To set an entity property, drag an entity from the hierarchy onto the field. Copies made with
    Duplicate point at each other's copies.
- **Scene Settings:** the environment (sky and sky intensity, exposure, bloom, ambient
  occlusion, gravity), the weather and the time of day (see [Weather](#weather) below), the
  anti-aliasing and upscaler (see [Upscaling](#upscaling) below) and globals.
- **Content:** the asset directory: its folders as a tree down the left, and the open folder
  as tiles colored by kind, with the path above them and chips that narrow the folder to
  models, textures, materials, prefabs, scenes, graphs or sounds (folders always show). A
  texture's tile is the texture itself; thumbnails are made off the UI thread and remade when
  the file changes. Open scenes, place prefabs and models, and drag textures onto
  material or sprite texture fields.
- **Console:** the engine log and build output. Each severity (info, warnings, errors, build
  output) has a switch with its count, **Collapse** folds a run of the same line into one with
  a count, and the filter narrows by text.
- **Problems:** what is wrong, in a list that stays: the compile errors and warnings of every
  open graph (a graph is compiled when it is saved, and **Compile open graphs** does them
  all), each a link to its node, and the latest errors the log has seen.
- **History:** the scene's undo steps, newest first, with undone steps above the current one.
  Click a step to undo or redo as far as it. Steps an attached
  [assistant](assistants.md) made carry its mark, and the menu bar shows when one is
  attached; click that to switch it between editing and read-only.
- **Profiler:** frame times and a per-scope breakdown ([Profiling](profiling.md)).
- **Debugger:** the graph debugger's call stack, live variables, breakpoints and stepping; see
  [Debugging graphs](visual-scripting.md#debugging-graphs).
- **Terrain:** creates terrains, and sculpts, paints and plants the selected one with brushes in
  the viewport, with heightmap import and export; see [Terrain](terrain.md#editing-terrain).

- **Character:** the character creator, on the project's content pack; see [The character
  creator](#the-character-creator) below.

- **Graph editor:** visual scripts open in their own tabs; see
  [Visual scripting](visual-scripting.md#the-graph-editor). An animation graph
  (`*.animgraph.ron`) opens in the same editor, with pose pins and state machines; see
  [Animation graphs](animation-graphs.md).

## Weather

The **Weather** card in Scene Settings is the scene's `environment.weather` section: the
clock, the sky, the ground and the storm in one place. A scene that has no weather says so and
offers to add it; the card's menu takes it away again.

- **Preset:** the `*.weather.ron` presets the project can name — the engine's six (clear,
  overcast, drizzle, storm, blizzard, fog) and any others in a `content/weather` directory
  beside the assets or above them — plus every loose `*.weather.ron` under the asset root,
  named by its path. Choosing one names it in the scene, which applies it on load.
- **Time of day** is a scrubber over the whole day with the time beside it, and **Advance
  time** is the clock's switch and how many real seconds a game day takes.
- Then a slider per field, out of the format's own limits: latitude and date, cloud cover, fog,
  wetness, snow cover and temperature, the precipitation's kind and how hard it falls, the
  wind's bearing, speed and gustiness, and, under **Storm**, the strikes a minute, the cloud
  base, how long a bolt and a flash last, and the thunder to play.

**While the game is playing** the card is tagged `live` and edits the running world instead of
the scene file: each slider sets a *target* the weather walks to over the **Transition**
seconds beside the clock (two by default), the scrubber snaps the time of day, and a preset
rolls in over the same transition. Nothing of this reaches the scene — stopping play puts back
what the file says. An attached [assistant](assistants.md) reads and writes the same two states
through `scene.weather_get` and `scene.weather_set`.

**The day's arc** is drawn in the viewport whenever the card is on screen, and whenever a light
flagged `sun` or `moon` is selected: the sun's path over twenty-four hours at the scene's
latitude and date, sampled every half hour, the moon's fainter behind it, a marker with a plumb
line on each at the current time, and the horizon circle they rise over. It is centred on the
selected light, or on the scene's origin, and sized to the camera's distance. Half of each arc
is below the horizon, which is the half of the day that body is down.

**Wind zones** are an entity section (**Add component > Wind Zone**): a box or a sphere of
local wind, written in the entity's own frame, that adds to the weather's wind or replaces it
inside its edge falloff — a fan, a vent, or the shelter of a barn.

## Upscaling

The **Upscaling** card in Scene Settings is the scene's `anti_aliasing`, `upscaler_quality` and
`sharpness`, drawn together because they only mean something together: the quality lists each
mode with the render scale it gives ("Balanced · 59%"), and it and the sharpness grey out while
no upscaler is chosen. Each change is one undo step, saved with the scene.

**This machine** says, in the player, which paths would run here and why not, one line each:
FSR (FSR 3.1, or TAA with FSR 1 on a device without compute), DLSS, Ray Reconstruction and frame
generation, and whether the project has frame generation on. The editor never runs DLSS itself
— its viewport draws a `Dlss` scene with FSR — so these answers come from the GPU and the files
beside the editor, and the player checks the driver when it starts.

**In the viewport**, and tagged `live` while playing: the upscaler drawing, the render and
output sizes, the mip bias and the jitter cycle. The viewport's shading menu has **Motion
vectors**, **Reactive mask** and **Guide buffers** for looking at what an upscaler is given (the
last is black in the viewport, which never runs Ray Reconstruction). See
[Upscaling and frame generation](upscaling.md#in-the-editor).

The card's last line, **Dynamic resolution**, says how the player would time the frames on this
GPU: by the GPU's own timestamps, or by the CPU's frame interval where it has none, in which case
a budget with vsync on wants to sit a little above the display's refresh. The setting itself is a
`[window]` one, in **Project Settings**: a switch, and while it is on the GPU budget in
milliseconds and the lowest and highest render scale, which keep the lower no higher than the
upper as either is dragged. See [Dynamic resolution](upscaling.md#dynamic-resolution).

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
- **Project > Project Settings** edits `ackee.toml`'s startup scene, input map, window
  (title, size, v-sync, [frame generation](upscaling.md#frame-generation) and
  [dynamic resolution](upscaling.md#dynamic-resolution)) and
  collision layers (names and a matrix of which pairs collide), keeping the file's comments.
  Layer changes apply to the open scene right away.

## Screenshots without a window

The editor can render itself headless, which the tests and CI use:

```bash
target/debug/ackee edit samples/demo_cpp --screenshot editor.png --size 1600x900 --select Player
```

Add `--play 120` to press Play and capture the 120th frame, and `--graph path/to/File.graph.ron`
to open a graph in the graph editor first.
