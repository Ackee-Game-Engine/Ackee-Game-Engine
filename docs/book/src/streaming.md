# Streaming worlds

A scene no longer has to be the whole world. Scenes can be **added** beside the one that is
playing and taken away again, a scene can list **sub-levels** that the editor opens with it and
saves to files of their own, **streaming volumes** add and remove sub-levels by where the
player is, and a **scene change** can keep a loading screen up while the next scene loads. All
of it replays the same whatever the disk did, and in a networked game the server decides what
every client has loaded. A world too large to cut up by hand can be streamed as a grid of cells
instead: see [Long views](far-field.md).

## Additive scenes

`add_scene(path)` puts a scene's entities in the world at the end of the frame and returns a
handle; `remove_scene(handle)` takes exactly those entities away at the end of a frame, through
the same cleanup any despawn goes through (gameplay's `on_end_play` runs).

```rust
let town = ctx.add_scene("levels/town.ron");
// ... later
if let Some(town) = town {
    ctx.remove_scene(town);
}
```

```cpp
const ackee::SceneHandle town = add_scene("levels/town.ron");
// ... later
remove_scene(town);
```

`added_scene(handle)` says whether its entities are in yet (`Pending` until the end of the frame
it was added in, `Loaded` after, `None` once removed or if the file did not load). In a graph,
**Add Scene** waits until the scene is in and gives its handle.

**Ids.** Every added scene gets a *namespace*, and its authored entity ids are put in it:
entity 7 of the first added scene is `(1 << 43) | 7`. Two files written by different people can
both have an entity 7, and every entity's id says which scene it came from. References between
entities inside an added scene are resolved in its own namespace, so a door in `town.ron` that
points at entity 3 points at the town's entity 3. An added scene's globals join the world's where
the world has none of that name; its environment is the main scene's business and is ignored.

**Saves** record the added scenes, and their entities come back with their ids, so a loaded save
has them again.

## Sub-levels

A scene lists its sub-levels:

```ron
(
    sub_levels: [
        (path: "arena/pillars.ron"),
        (path: "levels/forest.ron", loaded: false),
    ],
    entities: [ ... ],
)
```

The ones `loaded` (the default) are added when the scene starts, in order; the others wait for a
streaming volume or for gameplay to add them. The scene itself is the *persistent* level.

**In the editor**, opening a scene opens its sub-levels with it: every level's entities are in
the one outliner, each top-level entity tagged with the level it is saved to. The picker at the
top of the outliner names the level new entities go to; **Move to Level** in an entity's menu
moves it (and its children) to another level, as an undo step. Saving writes each level to its
own file, and only the files whose contents changed: moving an entity from the town to the forest
and saving touches exactly `town.ron` and `forest.ron`. References between entities of different
levels are not kept; at run time each level resolves its own.

`samples/net_arena_assets/level_split.ron` is the net arena with its pillars, crates and pickups
as sub-levels; it replays byte for byte as the whole scene does, in Rust and in C++.

## Streaming volumes

A `streaming_volume` is a box that keeps scenes in the world while a *streaming source* is inside
it. The sources are the entities with a `streaming_source` (the player, usually), or the active
camera where there are none.

```ron
(
    name: Some("Town gate"),
    transform: (translation: (120.0, 0.0, 40.0)),
    streaming_volume: Some((
        half_extents: (60.0, 20.0, 60.0),
        levels: ["levels/town.ron"],
        margin: 30.0,
    )),
)
```

- Within `margin` metres of the box, the level starts **preloading** on the I/O workers (the
  same preload as `preload`), so its models and textures decode while the player walks up.
- Inside the box, the level is **added** at the end of the frame. The add waits for the
  level's preload first, as a prefab spawn does: what the frame holds is the same whether the
  disk was fast or slow; a slow disk makes that one frame long, never a different frame.
- Once no source is within the margin of any volume naming the level, it is **removed**. The
  margin is also the hysteresis: walking along a face does not load and unload it by turns.

A level the scene already added (one listed as loaded) or gameplay added is taken over rather
than added twice. The editor draws a volume's box and, around it, its margin.

## Loading screens

`change_scene(path)` replaces the scene like `load_scene`, but not at once: the next scene
preloads in the background, and the scene playing now keeps running -- its scripts every frame
-- until it is ready. Draw the loading screen from it, with `scene_change_progress()`:

```rust
fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
    if let Some(progress) = ctx.scene_change_progress() {
        let bar = Rect { x: 100.0, y: 500.0, width: 400.0 * progress, height: 20.0 };
        ctx.ui_rect(bar, Color::WHITE);
        ctx.ui_text(Vec2::new(100.0, 470.0), 24.0, "Loading", Color::WHITE, Align::Left);
    }
}
```

The screen is up on every frame of the load, from the frame the change was asked for in to the
frame at whose end the scene is replaced. The progress is the share of what the scene names that
has decoded, held at its highest, so a bar never goes back. Whether the old scene's world goes on
moving meanwhile is yours to say (`set_paused`). In a fixed-step run, such as a replay, a change
takes two frames whatever the disk.

## In networked play

The server decides which scenes are in the level. Whenever its list of added scenes changes, and
to every client that joins, it sends the list -- each scene's namespace and path -- and clients
add and remove scenes to match, in the server's namespaces. An added scene's authored entities
derive their network ids from their namespaced ids, so the server's crates are the client's
crates without a spawn message for any of them. On a client, `add_scene`, `remove_scene` and
`change_scene` do nothing and streaming volumes do not act: the server's volumes, measuring the
server's sources, decide for everyone. A scene engine code adds on a client anyway is taken
away again on the next frame.

## Reference

| Rust | C++ | Graph | ABI 1.29 |
|---|---|---|---|
| `ctx.add_scene(path)` | `add_scene(path)` | Add Scene (latent) | `scene_add` |
| `ctx.remove_scene(handle)` | `remove_scene(handle)` | Remove Scene | `scene_remove` |
| `ctx.added_scene(handle)` | `added_scene(handle)` | Scene Added | `scene_added_state` |
| `ctx.change_scene(path)` | `change_scene(path)` | Change Scene | `scene_change` |
| `ctx.scene_change_progress()` | `scene_change_progress()` | Scene Change Progress | `scene_change_progress` |

On an engine older than 1.29 the calls do nothing and answer `None`, `false` or
`AddedScene::None`. See [ADR 0081](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0081-streaming-worlds.md) for why it works this way.
