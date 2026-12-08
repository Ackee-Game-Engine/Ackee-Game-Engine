# The editor

```bash
target/debug/ackee edit samples/blaster_rust
```

`ackee edit` builds the project's gameplay module and opens its startup scene in the Ackee
Editor. It works the same for C++ and Rust projects: the editor sees reflected properties from
either language. **Open** on a project's card in [the launcher](launcher.md) does the same.

The editor always has a project chosen for it. Started on its own with nothing to open
(`ackee_editor`, with no `--project` and no `--scene`), it starts the launcher and exits, so
that you choose one there. `ackee_editor --no-project` opens an empty scene instead, as it does
on a machine where the launcher has not been built.

![The Ackee Editor](images/editor.png)

The window reads from the top down: the menu bar, with the project and the open scene in the
middle of it (and a dot while there are unsaved changes); the toolbar, with the move, rotate
and scale tools, world or local axes, snapping with the three snap sizes (metres, degrees and
scale steps) and their **Presets**, surface snapping, measuring and **Simulate** on the left,
**Play**, pause and step in the middle, and **Build** and **[Graphics](#graphics)** on the
right; the docked panels; and the status bar.
While the game runs, the window wears a Rust-orange line along its top, the scene's name
becomes `PLAYING`, and the view is framed in the same color, so a running game is never
mistaken for the scene.

Its colors are the Ackee mark's: seed black panels, the aril yellow for the selection and
the active tool, Rust orange for play mode, and the C++ blue for prefabs and links. They
live in one module, `ackee_ui_kit::theme`, which every panel draws from and the launcher
wears too (the editor still calls it `ackee_editor::theme`). The interface is set
in Hanken Grotesk, and numbers, paths and code in Azeret Mono, the face of the Ackee wordmark;
both are bundled under the SIL Open Font License (`crates/ackee_ui_kit/fonts/`).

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
  WASD/QE to fly, and the wheel to set how fast), middle-drag to pan, Alt+left-drag to orbit,
  the wheel to zoom, **F** to frame the selection and **Home** everything. Click to select,
  Ctrl+click to add or take away, Shift+click to add, and drag a rectangle over empty space to
  select what is inside it. **W / E / R** (or **Space**, which goes round them) switch between
  the move, rotate and scale gizmos, with local/world space and snapping in the toolbar; the
  gizmo works in world space, also on children, and moves the whole selection around the
  primary entity. Alt-drag a gizmo handle to copy the selection and move the copies. Drag
  prefabs and models from the content browser into the view to place them on whatever is under
  the cursor. Right-click the scene for a menu about the selection and the point under the
  cursor: **Create Here**, cut, copy, **Paste Here**, duplicate, delete, select, hide, lock,
  **Snap to Floor** and framing.
  - The strip above the view holds what belongs to the view. On its left: the view angle —
    **Perspective**, or **Top**, **Bottom**, **Front**, **Back**, **Left** and **Right**, which
    look straight down an axis without perspective (the grid stands up to face the front and
    side views; turning the view goes back to perspective, and the right button pans an axis
    view); the **Show** menu — **Game View (G)**, which hides everything the editor draws over
    the scene, the grid and its spacing, camera and light icons, selection bounds and gizmos,
    physics shapes, the navigation, the [weather map](weather-map.md), rooms, the world axes in
    the corner, and **Stats** (frame rate, meshes drawn and
    culled, draw calls, lights, particles and entity counts), with the
    [path-traced reference](#checking-lighting-against-ground-truth), **Colour Vision** and
    **Language** previews ([Strings, captions and accessibility](accessibility.md)) and
    **Device**, which plays the Game view inside a phone's or tablet's screen
    ([Phones and tablets](mobile.md#trying-it-in-the-editor)); and the **Camera** menu — fly
    speed, field of view, bookmarks, piloting and snapping. On its right: the **Scene / Game**
    camera switch, the pipeline the view draws with (the project's, **Forward** or
    **Deferred**), the shading menu, and the **Physics** and **Collider** overlays.
  - **Split views:** the number at the strip's left splits the scene view in two, or in four
    as Unreal's 4-up. The first view is the rendered scene; the others are wireframe views,
    Top, Front and Side at first, each with its own camera, a view angle menu and a button to
    frame the selection in it. Everything works in them: selecting, rectangles, the gizmo, the
    context menu, snapping and measuring.
  - **Snapping to surfaces and vertices:** with **Surface** on in the toolbar, moving with the
    gizmo puts the selection on the surface under the cursor, its bottom resting there (and
    with **Align** on, turned to stand on it). Holding **V** while moving puts the pivot on the
    nearest vertex of another entity instead.
  - **Pivots:** Entity > Pivot puts the gizmo on the primary entity, the middle of the
    selection or the middle of its bottom, and right-click > **Set Pivot Here** on the point
    clicked; the selection turns and scales around it.
  - **Measure** (M, or the ruler in the toolbar): drag between two points to measure them,
    vertex to vertex with V held; the distance and its X, Y and Z stay up until the next
    measurement or Esc.
  - **Bookmarks:** Ctrl+1 to Ctrl+9 save the view, 1 to 9 go back to it.
  - **Piloting** (Camera > Pilot Selection, or Ctrl+Shift+P) looks through the selected
    entity, a camera or a light, and moving the view moves it; **Snap View to Selection** and
    **Snap Selection to View** do either once.
  - A selected point light shows how far it reaches, a spot light its cone (and the brighter
    inner cone), and a light probe volume its box with a dot for every probe.
  - The view's shading menu has Unreal's view modes first: **Lit**; **Unlit** (material
    colors); **Wireframe** (every entity's edges over a dark background, colliders in green, the
    selection in the accent color); **Lighting Only** (every surface a plain grey, lit as usual,
    with the mesh's own normals) and **Detail Lighting** (the same with the normal maps). Below
    them are the buffer and optimization views: **Normals**, **Light clusters** (how many point
    and spot lights reach each part of the view: blue for none, green, red at 16, white beyond),
    **Shadow cascades** (red, green, blue and yellow bands for the sun's shadow cascades),
    **Overdraw** (brighter where surfaces are drawn over each other) and the rest; and at the
    bottom the deferred pipeline's G-buffer, a channel at a time, in a view drawn deferred.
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
- **Place Actors** (a tab beside the hierarchy): every preset by category — Basic, Lights,
  Cameras, Visual Effects, Volumes, Physics and 2D — with a search and the ones placed lately at
  the top. Click one to place it in front of the camera, or drag it into the scene view to put
  it on the surface under the cursor. Besides the primitives, lights and cameras there are rect
  and disc lights, a sky atmosphere, a fog volume, a decal, a post process volume, light probe
  and reflection probe volumes, a wind zone, a reverb zone, a streaming volume, a room and a portal,
  trigger boxes
  and spheres and a blocking volume.
- **Hierarchy:** the scene as a tree, with a filter and an icon for what each entity is
  (light, camera, mesh, physics body, script, sprite, particles). Create entities from the presets
  Place Actors has, at the top level or as children (right-click > Create Child); rename (double-click or **F2**), duplicate
  (Ctrl+D) and delete them. Ctrl+click adds to the selection and Shift+click selects a range;
  duplicate, delete and dragging act on the whole selection as one undo step. Selecting in the
  scene view opens the entity's parents and scrolls it into sight.
  - The eye and the lock at the end of a row (shown when the row is hovered, and always once
    they are on) hide the entity in the scene view and lock it; on a selected row they change
    the whole selection. Hidden entities fade in the list, with their children.
  - Drag entities onto another entity to make them its children, or onto the top or bottom
    edge of a row to place them before or after it. Dropping below the last row moves them to
    the top level (so does right-click > Unparent). Entities keep their place in the world.
  - Children that a prefab defines are shown greyed out under the instance. They belong to the
    prefab, so they can't be edited, moved or deleted on their own; children you add to an
    instance are saved on the instance.
  - Right-click > Make Prefab writes the entity and its children to `prefabs/<name>.ron`
    (numbered if that file exists) and turns the entity into an instance of it, in place. It
    is one undo step, and undoing it takes the file away again.
- **Inspector:** edits the engine's components (transform, mesh, material, camera, directional,
  point, spot, rect and disc light, light probes, reflection probe, planar reflection, sky
  atmosphere, fog volume, decal, render volume, lens flare, terrain, streaming source and
  volume, rigid body, collider, joint, character controller, destructible, soft body,
  replicated, sprite, 2D camera, particles, trail, wind zone and motor, weather volume, storm
  cell, reverb zone, room, portal, navigation link and area, gameplay tags, attributes,
  abilities, smart object, state machine, pawn, camera rig, cinematic camera, blockout, spline,
  impostor, crowd, animator, ragdoll, character, socket) and gameplay component properties. The
  scene's other sections (2D physics and lights, world canvases, water and the rest) have no card:
  write them in the [scene file](scenes.md), or through an assistant's `scene.set_section`. Each component is a card that folds away, with its icon, a language
  tag on gameplay components (Rust in the mark's orange, C++ in its blue) and a menu at its
  right end that removes it; a component that comes from a prefab is tagged **PREFAB** and
  stays. The filter above the cards narrows them by name, which is the quick way to one
  component among a dozen. On a prefab instance, a property the instance overrides is marked
  with a dot in the accent color; the arrow at the end of its row, or a right-click on its
  label, puts it back to what the prefab says. **Add component** adds any of them except a
  joint. A card's menu also **copies** its values, **pastes** them into the same kind of
  component on any entity, and **resets** them to the defaults.
  - With several entities selected the inspector shows the primary one and says the others
    follow: a change is made to every selected entity that has the component, field by field
    (setting the X of three positions leaves their Y and Z alone), as one undo step. Adding or
    removing a component does so on all of them, and a gameplay property is set on every
    selected entity with that component.
  - Engine components are drawn from their reflected fields (ranges become sliders, colors
    color pickers, asset paths drop targets).
  - To set an entity property, drag an entity from the hierarchy onto the field. Copies made with
    Duplicate point at each other's copies.
- **Scene Settings:** the environment (sky and sky intensity, exposure, bloom, ambient
  occlusion, gravity), the scene's [sky asset](skies.md), [toon shading and
  outlines](rendering.md#toon-shading-and-outlines), the weather and the time of day (see
  [Weather](#weather) below), the [forecast](weather-map.md#forecasts), the
  anti-aliasing and upscaler (see [Upscaling](#upscaling) below), globals, and what the render
  volumes at the camera come to.
- **Content:** the asset directory: its folders as a tree down the left, and the open folder
  as tiles colored by kind, with the path above them and chips that narrow the folder to
  models, textures, materials, prefabs, scenes, graphs or sounds (folders always show). A
  texture's tile is the texture itself, and a model's or a material's is a drawing of it,
  rendered offscreen one at a time and kept in `<project>/.ackee/thumbnails` under a hash of
  the file, so it is drawn once and again only when the file changes. Click a tile to show the
  asset in the inspector (see [Importing assets](#importing-assets) below). Open scenes, place
  prefabs and models, and drag textures onto material or sprite texture fields. Drop files
  from Explorer on the panel to import them into the folder it shows.
  - **Search assets** looks through every folder under the open one, by name.
  - Right-click a tile to open it, show it in the file manager, copy its path, **Find
    References** (every file, and every entity of the open scene, that names it), **Rename**
    (every scene, prefab and asset that refers to it is rewritten; the open scene in memory, as
    an undo step, so its unsaved edits stay), **Duplicate**, or **Delete**, which says what
    still uses it and moves it into `<project>/.ackee/trash` rather than deleting it.
    Right-click between the tiles for **Import Files Here...**, **New Folder**, **New
    Material**, **New Particles**, **New Sequence** or **New Graph**; a material or a texture's menu also has **Assign to Selection**, and an
    imported model's has **Reimport** and **Open Source File**; an `.hdr` or `.exr` has **Make
    Sky** and a `*.sky.ron` **Use as Sky** ([Skies](skies.md)); and in a project under Git or
    Perforce every file has **Source Control** ([Source control](pipeline.md#source-control)).
  - **The asset database** (Phase 73) stands behind the browser: a registry of every file's
    id, type, tags, licence, references and sizes, kept current by the editor's file watcher
    (a look at the disk every two seconds, and after every file the editor writes). **Rename**
    and moving are one undo step that takes the asset's side-cars with it, rewrites every
    reference (a glTF's relative paths and the open scene in memory included), writes the
    asset's id down and leaves a redirect at the old path; see
    [Asset identity](importing.md#asset-identity-and-redirects). Ctrl+click (or Shift+click)
    tiles to select several.
  - The pickers beside the search narrow the folder to a **tag**, a **licence** (`none` for
    assets without one) or show a **collection** instead of the folder. A collection is a
    fixed list (**Add to Collection...** on a tile's menu) or a saved search (**Save Search as
    Collection** between the tiles), kept in `collections.ron` beside `ackee.toml` so the team
    shares them.
  - A tile's menu also has the **Reference Viewer** (what refers to the asset on the left, what
    it refers to on the right, soft references dimmed, as deep as asked; click an asset to
    centre on it), the **Size Map** (the cooked bytes and video memory under an asset or a
    level, each asset counted once under the first that brings it in, largest first, measured
    by the last cook and estimated from the sources before one) and **Edit Tags, Licence or
    Settings...**, which sets one property on every selected asset as one undo step: a tag
    added or taken away, a licence, or a field of each texture's `.texture.ron` or each
    model's `.model.ron`. Between the tiles: **Find Unused Assets** (nothing reaches them from
    a scene, the project's `[game]` files, a graph, the project's code or a redirect) and
    **Fix Redirects**.
- **Preview:** the asset clicked in the content browser on its own (the inspector's
  **Preview** opens it beside the inspector). A model is orbited (drag, and the wheel to come
  closer) over the scene's sky or any `.hdr` in the project, **Lit**, **Unlit**, as a
  **Wireframe**, as its **Normals** or as its **UV** layout, with a slider through its levels
  of detail and their triangle counts; a texture is shown a channel at a time (**RGBA**, **R**,
  **G**, **B**, **A**), which is how a packed occlusion-roughness-metallic map is read, and
  with **As cooked** on as the cook stores it, a mip level at a time; a
  material is shown on a sphere.
- **Library:** Poly Haven and ambientCG, searched and imported from without leaving the
  editor; see [The asset library](#the-asset-library) below. Off until **Online asset
  library** is turned on.
- **Material:** double-click a material file to edit it here: the material on a sphere, a cube
  or a plane in a preview of its own (lit by the scene's sky and a sun; drag it to turn it),
  and every property below. The preview changes as you edit; **Save** writes the file as an
  undo step and the scene's entities that use it update, **Revert** goes back to the file, and
  **Assign to Selection** puts it on the selected entities.
- **Console:** the engine log and build output. Each severity (info, warnings, errors, build
  output) has a switch with its count, **Collapse** folds a run of the same line into one with
  a count, and the filter narrows by text. The line at the bottom takes
  [console variables and commands](console.md#the-editor-and-mcp).
- **Problems:** what is wrong, in a list that stays: the compile errors and warnings of every
  open graph (a graph is compiled when it is saved, and **Compile open graphs** does them
  all), each a link to its node; imported models whose source has changed, each with
  **Reimport** and **Dismiss**; the warnings of this session's imports and what a walk of the
  asset directory finds — an imported model no `LICENSES.md` names, a texture too large for a
  tier or not a multiple of four, a material naming a map that is not there — each a link to
  its asset; under **Asset rules**, what the asset database finds each time a file is saved or
  changes on disk -- references that cannot be followed (a missing id, a redirected path) and
  the project's [`[assets]` rules](packaging.md#asset-checks) -- each with its asset, line and
  fix, a link to the asset; under **This GPU**, the features this machine has off and why; and
  the latest errors the log has seen.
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
  [Animation graphs](animation-graphs.md). So do the
  [other kinds of graph](visual-scripting.md#graph-files).

The **Window** menu has the rest, each described with its subject:

| Panel | What it is for |
|---|---|
| **Frame Debugger**, **Timeline** | The last frame's passes, and a trace's frames ([Profiling](profiling.md)) |
| **Network** | Networked play ([below](#playing-a-networked-game)) |
| **Audio** | Voices, buses, meters and why a sound is silent ([Audio](audio.md)) |
| **Animation** | Clips, retargeting, motion matching and keying ([The animator's desk](animators-desk.md)) |
| **Sequencer** | A sequence's tracks ([Sequences](sequences.md)) |
| **Particles** | An emitter or an effect, with a live preview ([Particles](particles.md#the-particle-editor)) |
| **Tiles** | Painting tilemaps ([Tilemaps](two-d.md#painting-in-the-editor)) |
| **Level Design** | Blockouts, splines, vertex paint and scattering ([Level design](level-design.md)) |
| **Procedural** | Point graphs ([Point graphs](point-graphs.md#in-the-editor)) |
| **World** | Streaming cells, data layers and the foliage brush ([The World panel](far-field.md#the-world-panel)) |
| **UI Designer** | Menus and HUDs as layouts ([In-game UI](ui.md#layouts-and-the-ui-designer)) |
| **Systems** | The modules' systems and resources ([Data and systems](data-and-systems.md#tools)) |
| **Find in Graphs** | Searching every graph ([Visual scripting](visual-scripting.md#the-graph-editor)) |
| **Pipeline**, **Source Control** | Batch actions and scripts; status, locks and check-outs ([Pipeline](pipeline.md)) |
| **Getting Started**, **Templates & Samples** | [Help](#help) |

The panels of the project's [editor extensions](editor-extensions.md) are listed after them.

## Working in the scene

The menus follow Unreal's: **Edit** holds undo, the clipboard, duplicate, delete and the
editor's preferences; **Select** and **Entity** hold what the table below does; right-clicking
the scene view or a hierarchy row shows the same commands for what was clicked. Every one is in
the command palette too.

| Keys | What they do |
|---|---|
| Ctrl+C, Ctrl+X, Ctrl+V | Copy, cut and paste entities (with their children). The clipboard is text, so entities paste into another scene or another editor. Pasted copies get fresh names and ids and land where the originals were; **Paste Here** puts them under the cursor. |
| Ctrl+A, Ctrl+I, Esc | Select everything, the inverse, nothing. **Select > Select Children**, **Select All Descendants** and **Select Parent** walk the tree; **Select Matching** picks every entity of the same kind, prefab, mesh or material as the primary one. |
| H, Shift+H, Ctrl+H | Hide the selection in the scene view, show only the selection, show everything again. Hidden entities aren't drawn, picked or selected by Ctrl+A; the game still has them. On a Mac, showing everything again is Option+H, since Cmd+H hides the application. |
| Ctrl+L | Lock the selection, or unlock it: the scene view won't pick a locked entity and the gizmo won't move it, though the hierarchy still selects it. |
| End | Snap the selection to the floor: each entity drops until the bottom of its bounds rests on what is under it (another entity or a terrain). |
| Ctrl+G, Ctrl+Shift+G | Group the selection under a new entity, "Group", at the bottom of their bounds; take groups apart again. Each is one undo step. |
| M, V | Measure; hold V to snap a move or a measure to a vertex. |
| G | Game view: hide everything the editor draws over the scene. |
| F2 | Rename the selected entity. |

Every command's shortcut can be changed: **Edit > Editor Preferences > Keyboard** lists them
all; click one and press the keys, clear it, or reset them all. A key given to one command is
taken from any other that had it, and the menus and the palette show the shortcuts as bound.

What is hidden and locked, and the camera bookmarks, are the editor's and not the scene's: they
are kept per scene in `<project>/.ackee/user.ron`, beside the graph breakpoints, so they last
between sessions without showing up in the scene file.

## Preferences, recent scenes and autosave

**Edit > Editor Preferences** sets how often the scene is autosaved, the snap sizes, the
camera's speed and field of view, the grid's spacing and what the scene view shows, whether
imported models are reimported as soon as their sources change (**Auto reimport**), whether the
Library tab may use the network (**Online asset library**, off until you turn it on), whether the
editor listens for Blender (**Live link**), and, on its Keyboard page, every shortcut. They are kept per project in `<project>/.ackee/editor.ron`, and the
toolbar's and the view's settings are saved there when the editor closes, so it opens the way
it was left.

**File > Open Recent** lists the last ten scenes. While the open scene has unsaved edits it is
autosaved every five minutes (or as often as the preferences say; 0 turns it off) to
`<project>/.ackee/autosave/`. If the editor closes without saving them, the next time the
scene opens the editor says so, and **File > Recover Autosave** brings the edits back as
unsaved changes of that scene; saving keeps them.

## Other projects and the launcher

A window keeps the project it was opened on. Another project opens in an editor of its own,
built first, exactly as `ackee edit` opens it from a terminal. Three entries of the **File**
menu do that:

- **Open Project...** asks for a folder: the one with `ackee.toml` in it. A folder that is not
  a project is refused, with the reason.
- **Recent Projects** lists up to ten projects from [the launcher's list](launcher.md#projects),
  in the launcher's order: pinned first, then the most recently opened. The project open in
  this window is left out, and so is one whose folder is gone.
- **Project Launcher** opens the launcher, and leaves the editor as it is.

The editor keeps the launcher's list up to date from its side:

- Opening a project in a window puts it on the list as opened now, as `ackee edit` and the
  launcher do. A screenshot run (`--screenshot`) and a measuring run (`--frames`) do not.
- **Saving a scene writes the project's picture**, `<project>/.ackee/thumbnail.png`: the scene
  view as it is at that moment, at most 640 pixels on its longer side. The launcher shows it on
  the project's card. A `thumbnail.png` you put beside `ackee.toml` wins over it. The same
  scene from the same camera gives the same file, byte for byte.
- While a project is open in a window, the editor holds `<project>/.ackee/editor.lock`, which
  is how the launcher knows the project is open and says so on its card. The lock is the
  operating system's, so an editor that crashed leaves none. Clicking that card asks the
  editor to come forward: the editor looks for the request about once a second, restores its
  window if it is minimised, and takes the focus. `ackee edit` on an open project does the same.
  A second editor started directly (`ackee_editor --project`) still opens; the launcher goes on
  meaning the first.

## Importing assets

Models and images come into the project through the import dialog. Drag files from Explorer
onto the Content panel to import them into the folder it shows, or onto the scene view to
import them into that folder and place each model where it lands (several side by side);
either one lights up while files are dragged over the window. **File > Import...** (or
**Import Files** in the command palette, or **Import Files Here...** on a folder) opens the
same dialog on an empty batch, to which files are added by path or through the small browser
beside the field — there is no system file dialog.

![The import dialog](images/editor_import_dialog.png)

The dialog lists the batch down the left: each file with its format and what reading it found
(read on a worker thread, so a large FBX never stalls the window). The selected file shows:

- **What it holds:** primitives, triangles, vertices, materials, images, joints and clips for a
  model, the size for an image, and the importer's warnings. A glTF that needs nothing changed
  is copied as it is, with every buffer and image it names.
- **Name** and **Overwrite:** the name it arrives as, and whether it may write over a file of
  that name that another source made.
- **Settings**, for a model: scale (on top of the source's own units, which become metres),
  up axis, merging meshes, keeping or regenerating tangents, the collider (none, by Unreal's
  `UCX_`/`UBX_`/`USP_` names, a box, a convex hull, the triangles or convex pieces), generated
  levels of detail and **Bake maps**, which bakes a high-poly model's normals, occlusion and other
  maps onto the model ([Importing assets](importing.md#settings)). **Apply to all** gives every model in the batch the same.
- **Licence:** author, an SPDX licence (`CC0-1.0`, `CC-BY-4.0`, ...) and the source URL. They
  write the file's line in the nearest `LICENSES.md` above the destination (a new one at the
  asset root when there is none), which is the file `ackee import` reads to tell whether a
  model is credited. **Apply to all** fills every file's.

**Into** is the destination folder under the asset directory (a folder that does not exist yet
is made). **Import** brings the batch in as **one undo step**: Ctrl+Z takes away every file it
wrote, the `LICENSES.md` lines and the entities placed from it, and puts back anything it wrote
over; Ctrl+Y imports again from the same sources. A file that fails does not stop the others:
it stays in the dialog with the reason, and the rest are in. Every import warning goes to the
Problems panel.

Each model imported this way records where it came from and how in the `import` section of its
`<model>.model.ron`. The editor watches those sources, inside the project or outside it, every
couple of seconds; when one changes the bell says so and the Problems panel offers
**Reimport**. With **Auto reimport** on (**Edit > Editor Preferences**) it reimports at once.
A reimport writes the same files at the same paths, so every entity that draws the model keeps
its place, its material overrides and its references, and the scene view picks the new model up
by itself. **Reimport Changed Sources** in the command palette does them all.

A model whose import gave it colliders — from Unreal's `UCX_`, `UBX_` and `USP_` names, or the
box, convex hull, triangles or convex pieces the **Collider** setting asks for — is solid wherever it is
placed: dropped on the scene view, dragged from the Content panel, placed from the library or
the live link. Each collider its `<model>.model.ron` lists becomes a child entity of the placed
model with a `collider` component, at its place in the model's frame (a hull or a triangle mesh
names the file written beside the model, `<model>_UCX0.glb` or `<model>_collision.glb`). The
scene describes one shape per entity, and a child's collider joins the body of the nearest
ancestor that has one, so giving the model a rigid body later makes the whole compound move;
without one it stands fixed. The children belong to the placement's undo step. A level placed
before the model had colliders is not changed by a reimport: the colliders come with a
placement, and nothing at run time reads the settings file.

`SOCKET_` nodes on a static model are listed in its Model Settings, by name and position, for
gameplay to read from the settings file. They are not attached to anything: a scene's `socket`
component rides on a joint of the parent's skeleton (or a socket its character names), and a
static model has no skeleton. On a skinned model a `SOCKET_` node below a bone is a joint, and
a `socket` component can name it.

### The asset inspector

Click an asset in the Content panel and the inspector shows it, until an entity is selected
again (or its close button is pressed). **Reimport**, **Open Source File** (in the program the
system gives its kind) or **Open**, **References** and **Preview** sit at the top.

![A model in the inspector](images/editor_asset_model.png)

For a model:

- **Model Settings:** its `<model>.model.ron` as a form — virtual geometry, the crossover
  between levels, each level's screen size and the import settings — with the colliders a
  placement gives it and the sockets it names. **Apply** saves the file as an undo step and,
  when the import settings changed, reimports the model with them in the same step; **Revert**
  goes back to the file.
- **Cost:** triangles and vertices per level of detail, the cooked size as `ackee cook` writes
  it, and the model's textures with their block format and memory on each tier: the Full tier
  block-compressed (BC7, or BC5 for a normal map, and RGBA8 for a size that is not a multiple
  of four), and the Downlevel tier at no more than 2048 on a side and decoded to RGBA8, as a
  WebGL2-class GPU takes it.
- **Import Report:** the same report the entity's Model section and `ackee import` show:
  joints, primitives, materials and clips, whether a `LICENSES.md` credits it, and its
  warnings.

A texture shows its size, its format, its size on disk, what its name says it is used as (a
colour, normal or data map, by the suffixes texture sets use) and the same per-tier table, as
its settings file makes it. Under it is **Texture Settings**, its `<texture>.texture.ron` as a
form:

![A texture's settings in the inspector](images/editor_texture_settings.png)

- **Largest on Full** and **Largest on Downlevel:** the most either side may be on each tier. A
  larger texture loses its top mip levels until it fits, so it is halved, never resampled;
  Downlevel is never more than 2048 whatever this says.
- **Colour space:** as the material slot using it says (sRGB for base colour and emissive,
  linear for the rest), or sRGB or linear whatever the slot.
- **Compression:** Auto (BC5 for a normal map, BC6H for an opaque HDR picture, BC7 for the
  rest), or BC7, BC5, BC6H, the half-size BC1 (opaque colour) and BC4 (one channel), the smallest
  that holds the texture, or none ([Smaller block formats](small-cards.md#smaller-block-formats)).
- **Mip filter:** Box averages, Kaiser is sharper and keeps normals unit length, Nearest keeps
  the top-left texel, for masks and pixel art.
- **Keep alpha coverage:** for masked foliage and fences, so they do not thin out with distance.
- **Texture group:** a group of `ackee.toml`'s `[texture_groups]`, over the one its folder puts it
  in ([Texture groups](small-cards.md#texture-groups)).
- **DirectX normal map:** turns green over, for maps Unreal's and Substance's DirectX presets
  write.
- **Channels:** where each of red, green, blue and alpha comes from (a channel, one minus a
  channel, 0 or 1), for a map packed in another order than glTF's occlusion, roughness and
  metallic: a Unity mask map, say.

While the form differs from the file, the cost it would have is shown under it; a combination
the cook would refuse (BC5 as sRGB, Downlevel larger than Full) says why and cannot be applied.
**Apply** saves the file as one undo step, **Revert** goes back to it and **Remove** deletes it,
also as an undo step. A texture without one has **Create Settings**, which writes an empty file
to fill in. The table above, the Preview tab's channel viewer and the scene view all follow the
saved file: the preview shows the channels moved and green turned over, and a loose run applies
the settings as the cook does.

### The asset library

The **Library** tab (**Window > Library**, or *Library* in the command palette; it opens beside
the Content panel) searches two free libraries, **Poly Haven** and **ambientCG**, for models,
texture sets and HDRIs. Everything on both is CC0, and neither needs an account.

![The Library tab](images/editor_library.png)

It is off until **Online asset library** is turned on in the preferences, or with the button the
tab shows until then; before that nothing in the editor reaches the network. Once it is on:

- The toggle at the top picks the library, by name, and the chips the kind: **Models**,
  **Textures** or **HDRIs**. The tab lists the most popular at first; type words and press
  Enter to search.
- Each result is a tile with its thumbnail and the library it comes from. Thumbnails are fetched
  one after another on a worker thread and kept in the per-user cache, under `thumbs/`, so a
  second look costs nothing.
- Click a tile for its name, its authors, its page (a link), its licence and the resolutions
  it comes in, from 1K up. An HDRI also has **360° Preview**, to look round it before importing.
- **Download and Import** downloads it at the resolution picked into the per-user cache
  (`%LOCALAPPDATA%\Ackee\library` on Windows, shared by every project), and imports it into
  the folder the Content panel shows: a model through the same pipeline as the import dialog,
  a texture set as a `*.material.ron` with its maps, an HDRI copied as its `.hdr`. **Place in
  front of the camera** places a model as it arrives, and **Use as the scene's sky** makes an
  HDRI the environment's sky; afterwards **Place in Scene** and **Use as Sky** do the same for
  the last one imported.

The search, the thumbnails and the download each run on a worker thread; only the import runs
on the editor's, between frames. The import, its `LICENSES.md` line (the asset's authors,
`CC0-1.0` and its page), the placed model or the new sky are **one undo step**: Ctrl+Z takes it
all back, and Ctrl+Y imports it again from the cache. Downloading the same asset again at
another resolution writes over the first, and undoing that puts the first back.

### The starter pack

The Library tab's **Starter pack** switch (Phase 91d) lists the engine's own pack,
`samples/starter_assets`: props (a crate, a drum, a boulder, a pillar, a pine, a modular wall, a
campfire, a rigged mannequin), models, materials, effects and sounds, all made for Ackee and all
CC0. It needs no network. **Place** (or **Add**, for what is not placed) copies the item into the
project's assets at the same path, with every file it names — a prefab's models and materials, a
material's textures, a prefab's effects — and places a prop in front of the camera. A file the
project already has the same bytes of is left alone, and one it has changed is never written
over; the status line says which. The starter templates have the whole pack already
([Your first game](first-game/index.md)).

## Help

Every panel's tab says what the panel is for when the pointer rests on it, and its right-click
menu opens the book's page on it; the links go to stable headings, and a test fails if a heading
they name is renamed. **Help > Getting Started** opens a panel that walks through making,
playing, changing and packaging a first game, a step at a time with its chapter. **Help >
Templates & Samples** makes a project from a starter template (pick one, a language, a name and
a folder, and **Make the Game**, then **Open It**) and lists the engine's samples, each opened in
an editor of its own. The game is made by `ackee new`, as the launcher's **New Project** makes
one, so it is on the launcher's list at once, and anything `ackee new` refuses is said in its
words; the samples are the list `ackee samples` prints. **Help > The Ackee Book** opens the book: the built one
(`mdbook build docs/book`) when it is beside the engine, its sources online otherwise.

### The live link

With **Live link** on in the preferences, or for one session with `ackee edit --live-link`, the
editor listens on a port of `127.0.0.1` for Blender's Ackee add-on (`tools/blender/`) and
writes where it listens, and a token, into `<project>/.ackee/livelink.json`, which is removed
when it stops. The status bar says so, with the port. The add-on's **Export to Ackee** sends the
selection as a `.glb` with its side-car files; the editor keeps what arrived under
`<project>/.ackee/livelink/<name>/` and imports it into the folder the add-on names
(`live_link` unless it says otherwise), as one undo step:

- The first send of a name imports `<folder>/<name>.glb`, copies the side-cars beside it, and,
  when the add-on asks, places it in front of the camera.
- Every later send of the same name is a reimport with the settings its `<name>.glb.model.ron`
  holds then: the entities that draw it keep their place and overrides, and the scene view
  shows the new mesh at once.

The live link needs a project, since the add-on finds it through the project's folder. The
protocol, which the add-on and the editor are each written from, is in
[Live link protocol](reference/live-link.md).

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

**Reverb zones** are another (**Add component > Reverb Zone**, or **Place Actors > Volumes >
Reverb Zone**): a box or a sphere with a preset (tunnel, station, stope, chapel, cavern, or its
own numbers), a blend distance and a priority, drawn as its shape with a fainter one inside where
it is heard in full ([Audio](audio.md#reverb-zones)).

**Rooms and portals** (**Place Actors > Volumes > Room** and **Portal**, or **Add component**)
divide an interior for room and portal culling ([3D rendering](rendering.md#rooms-and-portals)).
A room draws as a green box; a portal as its opening with a short tick on the side it calls its
front, blue while open and crossed out in red while shut. **Show > Rooms** draws every room and
portal at once, the rooms the last frame reached in green and the others grey, and the portals
the view went through in cyan: fly the camera through a building and watch what it draws.
**Show > Room Culling** turns the scene view's culling off, to see every room at once. **Fit
Room to Children** (the command palette, Ctrl+K) gives the selected group a room that holds
everything under it, which is how a level already divided into groups -- the ones a game
switches off with the visibility switch -- becomes rooms.

## Graphics

The **Graphics** button at the right of the toolbar is what the project draws with: one
switch each for anti-aliasing, ambient occlusion, bloom, reflections, ray-traced reflections,
dynamic global illumination and motion blur. A switch set to **On** or **Off** is laid over
every scene of the project, in the view from the next frame and in the game from its first;
one left at **Scene** is whatever each scene's Scene Settings say. The chips at the top set
all of them at once: **Scenes' own** hands every switch back, and **Performance**,
**Balanced** and **High fidelity** are the presets the launcher offers when a project is
made. The button names the preset in force.

The switches are the project's `[graphics]` table in `ackee.toml`
([`ackee new --graphics`](reference/cli.md#ackee-new) writes the same table), saved as they
are changed. With no project open they last until the editor closes. They are the settings
gameplay reads and writes by name, so a game's own options menu starts from them and has the
last word.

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
  cloth regions. **Rig debugger** records what an entity's rig does while the scene plays, a node
  at a time. See [Rigs and IK](rigs-and-ik.md) and [Character side-car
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

## Checking lighting against ground truth

**Show ▸ Path Traced Reference** replaces the view with the light baker's path tracer, seen from
the editor's camera. The image sharpens as samples accumulate while nothing moves (the count
is in the corner). Moving the camera or editing the scene starts it again. It traces what the
baker sees: geometry, base colours, emission, the lights and the sky. That is the indirect and
direct diffuse light that the probes, shadows and ambient terms should reproduce, so a corner
that is darker in the rendered view than here is light the renderer is missing. The view needs a
GPU of the Full tier.

It is exposed as the viewport is: by the scene's exposure multiplier, by the physical camera's
settings, or, where the scene meters, by metering the traced image as the auto-exposure would
once settled (the value is in the corner). Changing only the exposure re-exposes the samples
already taken instead of starting over.

## Prefabs

Right-click a prefab in the Content panel for two commands:

- **Edit Prefab** opens the prefab on its own, as a scene with just its entity and children.
  **Save** writes the prefab file, and **Back to Scene** returns to the scene you were in,
  with every instance showing the change.
- **Make Variant** writes `<name>_variant.ron` beside the prefab. A variant is a prefab based
  on another one: it has whatever the base has, plus whatever the variant overrides. Variants
  can be based on variants, and are resolved base first.

When an instance is selected, the Inspector's **Overrides** list shows each section and
script component the instance overrides. **Apply** writes the override into the prefab, so
every instance gets it. **Revert** takes it off this instance, so the prefab's value shows
through again. Each is one undo step, and undoing an apply restores the prefab file too.
Overrides work per component, as scenes always have: an instance replaces a component whole,
never a single field of it.

## Debugging native code

`ackee new` writes launch configurations into the project, and `ackee edit` writes any that
are missing:

- `.vscode/launch.json` and `.vscode/tasks.json`
- `.vs/launch.vs.json`, for Visual Studio's Open Folder

There are two configurations. **Edit** starts the editor on the project with its module
loaded: press Play and your components run under the debugger. **Play** starts the player on
the startup scene. Both use the debug build that `ackee build` makes (VS Code builds it first),
so breakpoints in your code bind. The module's path is where Cargo puts it: the workspace's
target directory, or `CARGO_TARGET_DIR` when it is set, and the library's own name from the
manifest. The debugger is Visual Studio's on Windows, and on Linux it
is CodeLLDB for Rust or GDB for C++. Files you have changed are never overwritten.

## Undo, saving and building

- **Ctrl+Z / Ctrl+Y** undo and redo every edit; drags merge into a single step.
- **Ctrl+S** saves the scene; **Ctrl+Shift+S** saves it under a new name. Unsaved edits are
  autosaved too (see [Preferences, recent scenes and autosave](#preferences-recent-scenes-and-autosave)).
  A save also keeps the scene view as the project's picture for the launcher
  ([Other projects and the launcher](#other-projects-and-the-launcher)).
- **Build** (toolbar, or Project > Build Gameplay Module) runs `ackee build`, and the editor
  hot-reloads the module when it finishes.
- **Project > Bake Lighting** bakes the scene's light probe volumes as the scene is now, saved
  or not, and shows the result right away ([Baked lighting](rendering.md#baked-lighting)). It
  bakes on the CPU unless **Bake Lighting on the GPU** is ticked under it
  ([Baking on the GPU](rendering.md#baking-on-the-gpu)); without a GPU to bake on it bakes on the
  CPU and the log says why. The log's last line is the time it took.
- **Project > Capture Reflections** draws the reflection probes that name a captured file
  ([Skies](skies.md)), and **Bake from Dynamic GI** fills the light probe volumes from the
  probes the viewport is tracing ([3D rendering](rendering.md)).
- **Project > Bake Navigation** bakes the navigation meshes the scene's
  `environment.navigation` asks for, in the background, writes `<scene>.nav` beside the scene and
  turns on **Show > Navigation**: polygons tinted by area, links as arcs, and, with two entities
  selected, the path between them for the agent type chosen under it — the path tester
  ([Navigation](navigation.md)). `nav_link` and `nav_area` entities have gizmos, and the Add
  Component menu has both.
- **Project > Package Game** runs `ackee package`
  ([Cooking and packaging](packaging.md)).
- **Project > Play on Device**, in an editor on a Mac, runs the game on a connected iPhone or
  iPad or in the Simulator ([macOS, iPhone and iPad](macos.md#running-on-a-device-while-you-work)).
- **Project > Project Settings** edits `ackee.toml`'s startup scene, input map, window
  (title, size, v-sync, [frame generation](upscaling.md#frame-generation),
  [Reflex](low-latency.md) and
  [dynamic resolution](upscaling.md#dynamic-resolution)) and
  collision layers (names and a matrix of which pairs collide), keeping the file's comments.
  Layer changes apply to the open scene right away.

## Screenshots without a window

The editor can render itself headless, which the tests and CI use:

```bash
target/debug/ackee edit samples/demo_cpp --screenshot editor.png --size 1600x900 --select Player
```

Add `--play 120` to press Play and capture the 120th frame, and `--graph path/to/File.graph.ron`
to open a graph in the graph editor first. `--device N` shows the Game view inside a phone's or
tablet's screen, and `--store` with it saves the game alone at that device's own pixels
([Phones and tablets](mobile.md#trying-it-in-the-editor)).
