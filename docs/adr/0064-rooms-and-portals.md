# ADR 0064: Rooms and portals

- **Status:** Accepted
- **Date:** 2026-09-30

## Context
Fogbound's planned city map, Downtown Ashford (`samples/fogbound_assets/MAPS_PLANNED.md`), is six
to eight times Main Street, with many enterable buildings of several storeys. The renderer's CPU
work grows with everything in the world, not with what can be seen: every frame it reads every
mesh, chooses its level of detail and builds the forward list, a caster list per shadow view and
the object buffer from all of them, and every light in the view's frustum takes a place in the
cluster lists and, if it casts, a shadow view -- even behind two walls. The GPU's occlusion
culling (meshlets and virtual geometry) hides most of the geometry on the GPU, after the CPU has
paid for it, and does nothing for the lights. ADR 0062's visibility switch fixed Shaft Nine, whose
levels are 38 m of rock apart and whose game knows which level the player is on; a building's
rooms are a door apart, and which of them can be seen depends on where the camera stands, which
way it looks and which doors are open. That is the classic job of rooms (cells) and portals.

Phase 23 took the item because it works during extraction and so follows the owned packet
(step 1), and it needs neither the renderer split nor the render thread.

## Decision

### Authoring: two entity sections
- `room: RoomDesc { half_extents, offset }` -- a box in the entity's frame, so its rotation
  turns it and its scale scales it; `offset` lets a room fitted to a group sit off the group's
  origin. A room is the space inside the walls. Convex volumes beyond a turned box were not
  added: an L-shaped room is two rooms joined by an always-open portal, which the walk handles
  with no new shape to test.
- `portal: PortalDesc { size, open }` -- a rectangle of `size` in the entity's X and Y facing
  along its Z, open or shut. **Which rooms it joins is found, not named**: the room containing a
  point in front of it (at 0.05, 0.2, 0.4, 0.7 and 1 m along +Z) and the one behind; a side with
  no room is the outside; where several rooms contain a point the smallest wins. A portal with
  the same region on both sides joins nothing. Naming rooms would have meant entity references
  that prefabs and copies break; finding them makes a door a prefab like any other.
- **From the visibility switch's groups:** a group of entities becomes a room with **Fit Room
  to Children** (the editor) or `rooms.fit` (MCP): the box around everything under it, in the
  group's frame, pulled in by an inset. This is an authoring step rather than a runtime shape:
  a group's bounds would have to be recomputed whenever anything under it moved, and a group
  made for gameplay is not always a room (the roadmap's risk), so a person decides.

### Culling: a walk during extraction
Each frame the extraction builds the graph from the world's `Room` and `Portal` components (a
handful of boxes; nothing is cached) and walks it (`ackee_render::rooms`):

- The camera's region is the smallest room containing the eye. An eye in no room but inside a
  portal's opening within a metre of its plane (in a doorway, between two rooms' walls) starts
  on both sides of it; otherwise it starts **outside**.
- From a region, every **open** portal is tried. The eye must be on the region's side of it
  (a portal seen from behind shows nothing); the portal's rectangle is clipped to the current
  frustum (Sutherland--Hodgman) and, if anything is left, the frustum is narrowed to it: a plane
  through the eye and each edge of what was left, the portal's own plane facing away, and the
  original far plane, each pushed out by a centimetre so an edge exactly on a rim is not lost to
  rounding. An eye within 15 cm of a portal's plane and inside its opening stands in it and
  passes its whole frustum through.
- A portal seen exactly edge on from outside its opening shows nothing. A portal already on the
  current path is not taken again (cycles end), the walk goes 32 portals deep at most, and after
  4,096 crossings it gives up and reaches every room -- culling nothing is always correct. A
  room is visited once per path, with that path's frustum, so two doors into a room each show
  their own part of it. On an eight-by-eight open-plan floor of wall-wide portals, looked across
  diagonally, the walk takes about 200 crossings.
- **The outside is a region like a room**, whose portals are the buildings' doors and windows.
  A camera in the street walks through the windows it can see into the rooms behind them, and a
  walk from a room that reaches the outside goes on through other buildings' windows.

**What is kept:** anything whose bounds reach into a reached room (grown by 10 cm), or reach out
of every room -- a corner of its box in no room, again with 10 cm of margin, so a picture hung on
a wall is in its room. **The outside is always drawn**: the street, terrain and foliage, the
buildings' shells and the floor slabs. A wall between two rooms the walk did not reach is inside
both rooms' margins and is left out with them. Tested against the reached rooms rather than by
which room owns them, so a light hanging in one room whose reach goes through an opening into a
visible one stays.

**What is left out of the packet:** meshes, skinned and virtual models, sprites, hair and cloth
(by a sphere about their entity), particle emitters (by their live particles' bounds), point,
spot and area lights -- a spot light by its cone and cap, not its sphere -- and with the lights
their shadow views, their places in the cluster lists and their beams in the fog (ADRs 0054 and
0061), decals, fog volumes, and reflection probes, which are then neither bound nor retraced. A
room's lights are culled by their reach, so a light whose range goes through a wall into a
reached room is drawn: this is exactly right for the renderer, whose unshadowed lights shine
through walls, and it is why lights should be ranged to their rooms.

**What is not culled, and why:**
- **The sun's views.** A directional light's shadow uses the sun's own view: sunlight through one
  window and out of another casts the shadows of the furniture between them onto a street the
  camera can see, and a culled room's table shades the floor of the next room through an open
  door. So a culled room's static meshes stay in the packet, flagged: the draw puts them in the
  cascades and the rain occlusion map and in no view of the camera or of a local light. On the
  GPU-driven path such a draw stays a meshlet draw marked *sun only* (`MESHLET_SUN_ONLY`): the
  camera's instance cull drops it first, and the cascades cull and draw it like any other. (Put
  on the CPU's cascade lists instead, as the first version did, the two-storey test block's
  cascade casters went from 49 to 640.) On the vertex path it is in the cascades' caster lists.
  They are carried only when a frame could use them: the sun casts shadows, rays are traced for
  reflections or probes, or the clipmap runs.
- **The ray scene (TLAS).** Culled rooms stay in the acceleration structure, limited as before by
  the traced reflections' and the probes' ray distance: a mirror, a glossy floor and a probe's
  ray all see what the camera cannot, and a TLAS that changed with the camera would light a room
  differently each time a door opened. The flagged meshes and the culled virtual models' proxies
  go on building it. Only their instance counts do not shrink.
- **The voxel clipmap** keeps them for the same reason. DDGI probes are cascades about the
  camera, not placed, and trace the full ray scene; they are not room-culled. Skinned models,
  hair and cloth in a culled room are left out entirely -- they are not in the ray scene's
  unposed set and a character's sun shadow through two windows was not worth posing it for.
- **Terrain and foliage** are outside by definition.

The decision is made on the main thread, during extraction, and travels in the packet: the lists
are shorter and the flagged meshes carry their flag. The draw reads nothing of the rooms, so a
render thread (Phase 23, step 5) draws exactly what the main thread culled; `tests/rooms.rs`
compares a pipelined run through the block and a door opening with the synchronous one, present
by present.

### Game access, and no ABI
- A door opens and shuts through the engine-component registry, `Portal.open` (with `size`),
  which both SDKs reach with `set_field` / `get_field`; the room beyond is back in the next frame
  read. No ABI (the ABI stays 1.19).
- `room_culling` is a named graphics setting (on by default), written straight to the renderer,
  and `rooms_reached` a read-only one; `Renderer::set_room_culling`, `room_culling` and
  `room_report` (the camera's room, the rooms and portals reached, what was culled) are the Rust
  API. A scene without rooms, a camera without perspective (the editor's axis views, 2D) and
  culling switched off take none of this path.

### Tools
The editor has the presets, the inspector cards, the gizmos (a room's box; a portal's opening,
its front tick, crossed out while shut), **Show > Rooms** (every room, green if the last frame
reached it; portals blue, red shut, cyan crossed), **Show > Room Culling** and **Fit Room to
Children**. MCP has `room` and `portal` as `scene.set_section` sections, `Room` and `Portal` as
`scene.create` presets, and `rooms.layout` (how the portals join, and the portals that join
nothing -- usually one set a little off its wall), `rooms.visit` (what a view from a point
reaches) and `rooms.fit`.

## Consequences
- Byte-identical where it should be: a scene without rooms is the same packet as before (every
  parity sample, at any thread count); inside a sealed room with its doors shut, through an
  opened door, and from the street, the test block's picture with culling on is the picture with
  it off, while the room's neighbours' lights and shadow views are gone from the frame.
- The numbers, from inside a room and from the street, off and on, and the frame against the
  same frame with only the reached rooms built, are in `docs/perf.md`.
- **A portal a little too small pops** what is just inside the door's edge: portals should be
  the opening's size or a little over. The walk's centimetre of slack covers rounding, not
  authoring.
- **Rooms must hold what they hold.** Something wholly inside a room is culled with it even if
  it is visible some other way (a room with a glass wall and no portal in it). Glass walls and
  railings over atria are portals.
- **The sun's casters are the CPU's price** of correct sun shadows: a sunlit many-room frame
  keeps every culled room's furniture in the cascades' lists. A scene lit only by its rooms (a
  night map, an interior) pays nothing for it, since nothing is carried when the sun casts no
  shadow.
- The walk is cheap because little is redone: the joined graph is kept while no room or portal
  moves (each frame reads the boxes and whether each portal is open), and where each mesh stands
  among the rooms is kept while it and the rooms stay put, so a still mesh costs a lookup a
  frame. On the 108-room block the extraction with culling on is 0.1--0.2 ms over culling off;
  without the second cache it was 0.65 ms over. A city of thousands of rooms would want the
  boxes themselves read on a change tick, as ADR 0062's hidden set is.
- **Measured** (`docs/perf.md`, the 108-room block at 1080p): from inside a room, 9 lights and 3
  shadow views where culling off had 135 and 8; without the sun's shadows the CPU work before
  submission is 0.64 ms against 1.26 off and 0.54 for a scene holding only the reached rooms
  (the roadmap's 25 % met); with them it is 1.50 ms, as off, because the culled rooms' meshes
  stay for the cascades (the roadmap's 25 % not met: the price of the sun decision above).
- Rooms never cull the outside. A camera deep inside a building with no windows in view still
  draws the street behind its walls; the GPU's occlusion culling is what hides it.
