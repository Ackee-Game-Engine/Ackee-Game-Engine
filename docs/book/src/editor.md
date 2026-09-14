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
  point and spot light, light probes, rigid body, collider, character controller, sprite,
  2D camera, particles, animator) and gameplay
  component properties, with a language badge for each component. Prefab instances show
  overridden values, which you can reset. **Add Component** adds any of them.
  - Engine components are drawn from their reflected fields (ranges become sliders, colors
    color pickers, asset paths drop targets).
  - To set an entity property, drag an entity from the hierarchy onto the field. Copies made with
    Duplicate point at each other's copies.
- **Scene Settings:** the environment (sky and sky intensity, exposure, bloom, tonemapping,
  anti-aliasing, ambient occlusion, gravity, random seed) and globals.
- **Content Browser:** the asset directory. Open scenes, place prefabs and models, and drag
  textures onto material or sprite texture fields.
- **Console:** the engine log and build output.
- **Profiler:** frame times and a per-scope breakdown ([Profiling](profiling.md)).

## Playing

**Ctrl+P** or **Play** runs the scene inside the editor with the game camera; the game gets the
keyboard and mouse while the viewport has focus (Esc releases it). **Pause** and **Step**
freeze and advance single frames. **Stop** restores the scene exactly as it was before you
pressed Play.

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

Add `--play 120` to press Play and capture the 120th frame.
