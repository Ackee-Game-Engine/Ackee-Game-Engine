# Level design: walls, cover and a ramp

The shooter's range gets a wall to shoot over, more cover and a ramp to a firing step, first
in the editor and then in the level file. Make the game first:

```bash
target/debug/ackee new my_shooter --template fps --lang rust --dir ..
target/debug/ackee edit ../my_shooter
```

## Props from the starter pack

The project has the whole starter pack in `assets/` ([its catalogue](../samples.md#the-starter-pack)),
and the editor lists it in the **Library** tab (Window > Library) under **Starter pack**: props,
models, materials, effects and sounds, each with a line on what it is.

1. In the **Library** tab, pick **Props**, and press **Place** beside **Modular wall**. The wall
   comes in front of the camera; its files were already in the project, so nothing was copied.
2. Move it with the gizmo (**W**), turn it (**E**) a quarter round, and put it across the range
   halfway to the targets. A wall is four metres long: **Ctrl+D** duplicates it, and with
   snapping on (the magnet in the toolbar) a copy moved four metres lines up with the first.
3. Place a **Wooden crate** or two behind it for a step, and a **Steel drum**.
4. **Ctrl+S** saves the level.

A prop from a pack your project does not have yet (in another project) is copied in with
everything it names (its model, materials, textures and effects) and then placed. A file of the
same name that you have changed is never overwritten; the status bar says so.

## A blockout ramp

For a shape the pack does not have, block it out
([Level design](../level-design.md#blockouts)): **Window > Level Design**, then **Ramp** in its
**Blockout** row. In the Inspector's **Blockout** card make it 3 m wide, 1 m high and 4 m deep;
**Collision** is on, so the player can walk up it. Put it against the crates. Later, **Send to
Blender** turns blockouts into one model to make the real thing from.

## In the level file

Everything the editor did is lines in `assets/fps.level.ron`, which you can write by hand just
as well. A wall across the range, and a second beside it:

```ron
(prefab: Some("prefabs/wall.ron"), name: Some("CoverWall1"), transform: (translation: (-2.0, 0.0, -2.0))),
(prefab: Some("prefabs/wall.ron"), name: Some("CoverWall2"), transform: (translation: (2.0, 0.0, -2.0))),
```

The wall prefab's origin is at the middle of its foot, so `translation`'s Y is the ground. A
prefab instance can change any section of the prefab: `material: Some((asset:
Some("materials/concrete.material.ron")))` makes this wall concrete. [Scenes and
prefabs](../scenes.md) has the whole format.

Play: the wall stops shots (the ray hits it, and the sparks show where) and the player.
