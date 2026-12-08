# Hot reload

Change code or assets while the game runs, and see the result without restarting.

## Code

```bash
target/debug/ackee run my_game
```

Leave the game running, edit a component, then build in a second terminal:

```bash
target/debug/ackee build my_game
```

The engine notices the new module and swaps it in:

1. It saves every component's reflected properties.
2. It unloads the old module and loads the new one. Modules are loaded from a shadow copy, so
   the compiler can overwrite the original.
3. It creates the components again and restores their properties. A property you changed at
   runtime keeps its value; one still at its old default picks up the new default.

State that isn't a property (plain fields, caches) starts fresh from `Default` or the C++
member initializers, so keep anything that must survive a reload in properties.

In the editor, the **Build** button does the same. A graph needs no build: saving it is enough.
[Data components](data-and-systems.md#hot-reload) are kept by field name and type.

## Assets

While a game runs from loose files, the engine also watches:

- the scene file (edits respawn the scene),
- textures (and their `.texture.ron` settings), materials and glTF models (edits re-upload them),
- in a source checkout, the engine's shaders (edits rebuild their pipelines).

Packaged games load from a content pack and don't watch files.
