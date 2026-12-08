# ADR 0081: Streaming worlds as added scenes in namespaces

- **Status:** Accepted (Phase 43)
- **Date:** 2026-10-08

## Context

Before Phase 43 a scene was the whole world: `scene_load` replaced it at the end of a frame,
only terrain tiles streamed, and rooms and portals culled what was loaded without anything
loading or unloading by where the player was. Phase 43 asked for additive scenes (43a),
sub-levels edited together and saved apart (43b), streaming volumes on 32b's preload whose
frames do not depend on the disk (43c), loading screens (43d), and an ABI with both SDKs, a
split sample that replays as its whole-scene twin, and additive loading in a networked session
with the server deciding (43e).

## Decision

### An added scene is a namespace

Every added scene gets a namespace, 1 and up, and its authored entity ids are shifted into it:
`(namespace << 43) | id`. Authored ids stay below `1 << 40` (runtime ids start there), so the
shift leaves room for them and their scene's runtime ids, and 10 bits of namespace stay inside
a double's 53 for gameplay that reads ids as numbers. Removing a scene despawns exactly the live
entities whose ids are in its namespace -- its roots, through the script host so `on_end_play`
runs and the engine's cleanup either way -- so nothing has to remember which entities a scene
made. Entity references inside a scene resolve in its own namespace, so files written apart
never collide, and a save records the added scenes so their entities come back with their ids.

Considered: a list of entities per scene. It would need keeping in step with every despawn,
reparent and save, and would still leave two files' entity 7s colliding.

### Sub-levels are added scenes the scene lists

A scene's `sub_levels` are added scenes the engine adds when it spawns the scene (those marked
loaded) or leaves for volumes and gameplay. The editor opens them into the one document with
their ids in the level's namespace and each top-level entity tagged with its level, so every
edit, undo step and view works unchanged; saving splits the document by level and writes a file
only where its text changed, which is what keeps an edit to one level from touching the others
in version control. New entities get ids no level has, so they can go anywhere; references
between levels are not kept, since at run time each level resolves its own.

### Frames never wait on the disk's speed, only on its result

A streaming volume asks for its levels' preload when a source comes within its margin and adds
them when a source is inside, and the add waits for the preload exactly as 32b's prefab spawns
do. The decision depends only on positions the simulation has, and the wait makes the frame that
adds a level contain the whole level whether the I/O workers were fast or slow. A slow disk costs
a long frame, never a different one; the margin is there so it usually costs nothing. A scene
change is the same idea turned around: it preloads first and only then becomes a load, with the
old scene's scripts running every frame meanwhile to draw the screen.

Considered: adding a level when its preload reports ready. Smoother on a slow disk, but the
frame it arrives on would depend on the disk, and a replay would diverge.

### The server lists, the clients follow

Clients do not stream for themselves. The server sends its added scenes -- namespace and path --
whole whenever the list changes and to each joining client, on the reliable channel, and clients
reconcile in the server's namespaces. Because a namespaced authored id derives a network id
(namespace above 24 bits of local id, below the allocated range), the server's entities in an
added scene are the client's without spawn messages, as level entities always were: the server
counts every entity whose id is derived as a level entity, whenever its scene was added.
Gameplay's scene calls do nothing on a client, and a scene engine code adds on a client anyway
goes again on the next frame, held to the server's last list.

## Consequences

- Authored ids above 2^24 in a networked game, or more than 127 added scenes at once, fall back
  to allocated network ids (and spawn messages); the editor numbers from 1, so neither is near.
- A namespace is reused after its scene is removed; a reference kept across that by gameplay
  would point into the new scene. Handles, not ids, are what gameplay keeps.
- HLOD proxies and a world-partition grid are left for when a game's world needs them. (Built in
  Phase 77 on these added scenes: [ADR 0116](0116-long-views.md).)
