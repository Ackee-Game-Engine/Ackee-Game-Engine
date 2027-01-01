# Navigation

A scene can carry navigation meshes: the floor its agents can walk, baked from the scene's
static colliders for each size of agent, with links for everything that is not walking —
jumps, drops, ladders, lifts, climbing — and areas that cost more to cross. Gameplay asks for
paths in either language. The design is [ADR 0055](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0055-navigation-meshes.md).

## Turning it on

Navigation is a section of the scene's environment. A scene without it has none, and runs
exactly as it did.

```ron
environment: (
    navigation: Some((
        agents: [
            (name: "hollow", radius: 0.4, height: 1.8, step_height: 0.45, max_slope: 45.0),
            (name: "brute", radius: 1.0, height: 2.6, step_height: 0.5),
            (name: "wisp", radius: 0.3, fly: true),
            (name: "crawler", radius: 0.5, climb_height: 4.0, drop_height: 6.0),
        ],
        areas: [(name: "water", id: 2, cost: 3.0), (name: "door", id: 3, cost: 1.0)],
        bounds: Some((min: (-60.0, -2.0, -50.0), max: (60.0, 20.0, 50.0))),
        tile_size: 48,
    )),
),
```

| Field | Default | |
|---|---|---|
| `agents` | one `human` | Each gets a mesh of its own: `radius` (kept off walls), `height` (clearance), `step_height`, `max_slope` in degrees. `drop_height` generates one-way drop links off ledges that high or lower; `climb_height` generates two-way climb links up walls. `fly: true` gets a 3D grid instead of a mesh. `area_costs`, `excluded_areas` and `excluded_links` are the agent's own filter. |
| `cell_size`, `cell_height` | 0.3, 0.2 | The voxel the bake works in, in metres |
| `tile_size` | 48 | Cells a tile; a tile is what rebakes when something changes |
| `bounds` | everything, grown a little | The box that is baked |
| `layers` | every layer | The collision layers whose colliders are floor and walls |
| `areas` | none | Area types beyond `none` (0) and `walkable` (1), ids 2 to 63, with a cost per metre |
| `min_region_area`, `merge_region_area` | 6, 36 m² | Islands smaller than the first are dropped; regions smaller than the second merge |
| `max_edge_len`, `max_edge_error` | 12 m, 1.3 cells | How walls are simplified |
| `detail_sample_dist`, `detail_max_error` | 1.8 m, 0.2 m | How closely heights follow the floor |
| `follow_edits` | `false` | Bakes the tiles over ground, tunnels, roads and water that the game changes, without `nav_rebuild` |
| `fly_cell_size` | 1 m | A flyer's grid cell (at least twice its radius) |

**What is baked** is every collider that does not move: no body, or a fixed one, and no
character controller; sensors are left out. Mesh colliders count with their triangles, terrain
with its heights. Floors over floors, stairs, ramps and interiors all come out of the same bake:
the voxels keep every surface in a column.

## Links and areas

Two entity sections place what the bake cannot find:

```ron
(name: Some("Ladder"), transform: (translation: (4.3, 0.0, 8.0)),
 nav_link: Some((end: (1.4, 3.0, 0.0), kind: Ladder, bidirectional: true))),
(name: Some("Pond"), transform: (translation: (-8.0, 0.0, 8.0)),
 nav_area: Some((area: "water", size: (4.0, 2.0, 4.0)))),
```

A `nav_link` starts at its entity and lands at `end`, in the entity's frame. `kind` is `Jump`,
`Drop`, `Ladder`, `Lift`, `Climb` or `Custom`; `radius` is how far each end may be from the
mesh; `cost` multiplies its length; `agents` limits it to agent types by name; `enabled` is how
it starts. A `nav_area` box paints its area onto the floor inside it (`none` cuts a hole).

Walls and ceilings for a crawling enemy are crossed by links — generated from `climb_height`, or
placed as `Climb` links — which the game animates along the collider. There is no mesh on walls.

## From gameplay

```rust
// Rust
if let Some(hollow) = ctx.nav_agent("hollow")
    && let Some(path) = ctx.nav_path(hollow, ctx.transform().translation, target)
{
    for point in &path.points {
        if let Some((NavLinkKind::Ladder, Some(ladder))) = point.link {
            // Climb `ladder` from here to the next point.
        }
    }
}
```

```cpp
// C++
if (auto hollow = nav_agent("hollow")) {
    if (auto path = nav_path(*hollow, get_transform().translation, target)) {
        for (const ackee::NavPoint& point : path->points) {
            if (point.link && point.link->kind == ackee::NavLinkKind::Lift) {
                // Ride the lift from here to the next point.
            }
        }
    }
}
```

A path is its corners, from the start to the end. A point with a link is where the link starts,
and the next point is where it lands; how an enemy climbs a ladder or rides a lift is the game's.
When the goal cannot be reached the path ends as near as it gets and is `partial`.

The rest of the calls are in the [gameplay API](gameplay-api.md#navigation): the nearest point
on the mesh, the floor's height, a random point (seeded, so a replay repeats it), a raycast along
the floor, area costs per agent, links switched on and off, and rebuilds.

## When the level changes

Navigation does not watch the level. When gameplay changes it — a gate opens, a wall goes up —
it asks for the box to be rebuilt:

```rust
ctx.despawn(gate);
ctx.nav_rebuild(gate_min, gate_max);
```

The request is served once the frame's despawns are done and before the next frame: the tiles
in the box are rebaked for every agent type, and the navigation's version goes up. A path found
before can be checked with `nav_path_stale`, which is true only when a tile under it changed.

With `follow_edits: true` in the section, changes the game makes with the
[terraforming, tunnel, road and water calls](gameplay-api.md#roads-and-junctions) ask for
themselves, once they have rested for a few frames. Ground raised above the navigation's `bounds`
isn't baked, so leave them room.

A lift whose car is on another floor is a link switched off (`nav_set_link_enabled`), not a
rebuild.

## A link's two ends

A path through a link hands back the point on the floor where the link starts and, as its next
point, the point on the floor where it lands. A game that moves something along the link
itself wants the link's own ends: a player climbing a ladder goes from its foot to its top,
whichever way a path would have crossed it. `nav_link` gives them (ABI 1.53):

```rust
if let Some(ladder) = ctx.nav_link(ladder_entity) {
    // Where it starts and ends in the world, as the navigation was built with them.
    let rise = ladder.span();          // end - start
    let climbable = ladder.enabled && ladder.joined;
    let both_ways = ladder.bidirectional;
}
```

```cpp
if (const auto ladder = nav_link(ladder_entity)) {
    const ackee::Vec3 rise = ladder->span();
    const bool climbable = ladder->enabled && ladder->joined;
}
```

`start` is the entity's position and `end` the far end, the `nav_link` section's `end` carried
into the world; `kind`, `radius` and `cost` are the section's; `enabled` follows
`nav_set_link_enabled`; `joined` says both ends reached some agent's navigation, so paths can
take the link (a link with an end too far from any floor is known, and not joined). The answer
is nothing where the scene has no navigation, for an entity without a `nav_link`, for a link no
walking agent may use, and on an engine older than 1.53.

## Flyers

An agent type with `fly: true` gets a coarse 3D grid of free space instead of a mesh: the scene
rasterized at the flyer's cell, with everything under the ground solid. Paths go through it
without cutting corners and keep only the points they need; every call works on it as on a mesh.

## In the editor, the MCP server and the command line

**Project > Bake Navigation** bakes in the background and writes `<scene>.nav`; **Show >
Navigation** draws the result, and with two entities selected, the path between them. The MCP
server has `nav.bake`, `nav.path` and `nav.query` (nearest point, height, raycast, random point);
the settings are `scene.set_environment`'s `navigation` and the links and areas are
`scene.set_section`'s `nav_link` and `nav_area`, so an assistant lays out a level's navigation
with the tools it lays out the level with. On the command line, `ackee nav bake` and `ackee nav
info` ([Command-line tool](reference/cli.md#ackee-nav)).

## Cooking and determinism

`ackee cook` bakes the navigation of every scene that has the section and puts `<scene>.nav`
into the pack and beside the scene. The player uses it when its input hash matches what the
loaded scene holds, and bakes when it does not (a moved collider, a changed setting). The bake
and every query are byte-for-byte the same on one thread and many, so replays, parity between the
languages and `ACKEE_THREADS=1` hold with navigation in the game.
