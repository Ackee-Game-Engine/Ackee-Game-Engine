# ADR 0153: Six things a game asked for

- **Status:** Accepted
- **Date:** 2026-11-30
- **Builds on:** [ADR 0055](0055-navigation-meshes.md) (navigation),
  [ADR 0053](0053-toon-shading-and-outlines.md) (ink outlines),
  [ADR 0062](0062-a-visibility-switch.md) and [ADR 0070](0070-an-appearance-override.md)
  (engine components that reach down the hierarchy),
  [ADR 0071](0071-scalability-settings.md) (scalability settings),
  [ADR 0123](0123-generated-abi-shims.md) (the ABI's host table),
  [ADR 0151](0151-data-and-systems.md) (ABI 1.52)

## Context

Fogbound moved from the engine of 2026-10-01 (ABI 1.20) to `main` (ABI 1.52) on 2026-11-30. Most
of what its design document had written down as missing was there by then: typed text, a way to
delete a save, sounds at a position, a pause, preloading, material graphs, a low latency mode.
Six things were still not, each of them something the game had worked round:

1. **A navigation link's far end.** A path hands back the point on the floor where a link
   starts and, as its next point, where it lands. A player climbing a ladder is moved by the
   game from the ladder's foot to its top, and the game kept each ladder's rise in a table of
   its own (`LADDER_RISES`).
2. **The clock.** Gameplay could not read the date or the time, so saves were ordered by a
   counter and no menu could say when one was made.
3. **A particle setting.** Every other cost a graphics preset turns down has a setting by
   name; particles were scaled by hand, emitter by emitter, through `rate`, the one of the
   relevant fields `set_field` reached.
4. **Mirrored instances.** A scale of `(-1, 1, 1)` drew a mesh inside out, so the game
   mirrored its models in Blender.
5. **An outline through walls.** The ink outline is of the whole picture and stops at the
   first surface. A perk that shows enemies through cover had no outline to show them with.
6. **Planar reflections.** The lake's reflection was a second set of models, mirrored by hand
   and placed under the water.

The owner asked for all six in one change.

## Decision

### 1. `nav_link`: a link's two ends (ABI 1.53)

`nav_link(link: AckeeEntity, out: *mut AckeeNavLink) -> bool`, read-only and allowed in a
parallel tick. `AckeeNavLink` is 40 bytes: `start` and `end` in the world, `kind`, `flags`
(`ACKEE_NAV_LINK_BIDIRECTIONAL`, `_ENABLED`, `_JOINED`), `radius` and `cost`.

- **The ends are the link's own**, the entity's position and its `nav_link` section's `end`
  carried into the world, as the navigation was last built with them. Not the snapped points a
  path hands back: those depend on which way the link is crossed and on the agent, and a path
  already gives them.
- **The source is the navigation**, `NavWorld::link(id)`, not the scene's component: it is
  what paths use, it knows whether the link is switched on, and it answers the same question
  `nav_set_link_enabled` does ("does the navigation have a link of this entity's?"). False for
  an entity with no link, a link no walking agent may use, and a link the bake generated from a
  ledge, which has no entity.
- `JOINED` is new information: a link whose end is too far from any floor is in the
  navigation and no path can take it. A game placing ladders wants to be told.

Rust `nav_link(entity) -> Option<NavLinkInfo>` and C++ `std::optional<NavLinkInfo>`, with
`span()`. The type is `NavLinkInfo` in both, because the C++ SDK's `NavLink` is already a path
point's link.

### 2. `clock_now`: the wall clock (ABI 1.53)

`clock_now(out: *mut AckeeClock) -> bool`. `AckeeClock` is 16 bytes: `unix_seconds` (`i64`, UTC),
`utc_offset_seconds` (`i32`) and `flags` (`ACKEE_CLOCK_SIMULATED`).

A wall clock is the one input a deterministic engine has no business handing gameplay, so the
decision is mostly about keeping it from mattering:

- **One answer a frame.** The engine sets `ackee_core::WallClock` once, as the frame's time
  advances (`ackee_engine::wall_clock::advance`), and every read gets that.
- **A run that takes no real time gets a clock that repeats.** With a fixed step (a headless
  simulation, a parity run, a test, `ackee render`), the clock is 2000-01-01 00:00:00 UTC plus
  the whole seconds the run has run. Parity compares C++ with Rust byte for byte; a game that
  prints the time must print the same one twice.
- **A replay answers what its recording answered.** Input recordings gain format 7: the clock
  each time it changed, from the first frame the game read it. A recording of a game that
  never reads the clock has no clock in it and is written byte for byte as before; that is why
  the clock is recorded from the first read and not from the first frame. The first read is
  seen a frame late, so the frame it happened on is recorded with what it was told.
- **Play in the editor reads the machine's clock.** It is played in real time.
- **Nothing is refused in a network session.** Each machine reads its own clock, which is
  right for a clock on a HUD and wrong for anything that must agree; the documentation says
  so. Refusing it would take the save stamp away from co-op games, which need it as much.
- **The local offset comes from the operating system**: `GetTimeZoneInformation` on Windows,
  `localtime_r` elsewhere, three `unsafe` blocks in `ackee_engine` (allow-listed). No time zone
  crate: the engine wants one number.

The SDKs add `Clock` and `DateTime` (`utc()`, `local()`, `iso_date()`, `iso_time()`,
`seconds_since()`). Dates are worked out by whole-number arithmetic (Hinnant's
`civil_from_days`), written out the same in Rust and C++, so the two give the same date; the
probes compare them.

*Rejected:* a `time_now() -> f64`. A double holds seconds since 1970 exactly, but says nothing
of the local offset or of whether the clock is the machine's.

### 3. `particle_density`: a scalability setting that draws fewer particles

A graphics setting by name, 0 to 1, default 1, kept and restored with the other scalability
settings (ADR 0071). No ABI change.

- **It thins what is drawn, not what is simulated.** Particles are part of the simulation: a
  game report hashes them, `particle_count` reads them, physics collisions fire events from
  them. ADR 0071's rule is that a preset changes pictures and memory and nothing else, and a
  replay must not depend on the player's graphics options. So the frame's copy of an emitter
  loses the share left undrawn (with its trails and its mesh particles), and the emitter the
  game steps keeps every one. The CPU's simulation cost stays; the GPU's, which is where a
  screen of smoke costs, goes down with the setting.
- **Which particles** is a hash of each one's number in its emitter, so a particle is drawn
  for its whole life or not at all, and a lower setting keeps a subset of a higher one.
- **Two kinds of emitter are left whole**: one that says `keep_density: true` (a muzzle flash
  of one particle must not be the half that is dropped), and one whose particles collide with
  the frame's depth, whose hits come back into the simulation.

`ParticleEmitter`'s reflected fields gain `max_particles` and `area`, for a game that scales one
effect by hand. Lowering the cap under what is alive takes none away: they die out.

*Rejected:* scaling `rate` and `max_particles` in the simulation. It saves CPU time too, and
makes every report and replay depend on a graphics option.

### 4. Mirrored instances wind the right way

A model matrix with a negative determinant turns every triangle's winding round on screen.

- **The vertex path** gets a second set of pipelines with a clockwise front face
  (`PipelineKey::mirrored`): forward, depth reuse, morphing, material graphs and the G-buffer.
  Culling and `front_facing` are then both the mesh's own, with no change to a shader. They
  are built at start with the rest, sixteen forward pipelines more and their depth-reuse and
  G-buffer halves.
- **A mirrored draw always takes the vertex path.** A meshlet bucket holds many objects and
  has one pipeline; splitting buckets by handedness, or turning corners round in the meshlet
  shaders, is work for a case that is rare. The cost is that a mirrored static mesh is culled
  by the CPU's frustum test and not by the GPU's clusters.
- **The pre-pass** draws both faces through one set of pipelines whose fragment stage turns a
  back face's normal round. Its vertex stage hands a mirrored object's normal over already
  turned. No second set of pre-pass pipelines.
- **The bitangent** a tangent's `w` stands for is turned with the mirror
  (`object_handedness`), in every vertex stage, in virtual geometry's resolve and in ray hits.
- **Virtual geometry** places its own corners, so it turns them round itself:
  `vg_triangle_placed` in every raster of the visibility buffer and every reader of it.
- **What else derives a face from its corners** is turned the same way: a ray hit's geometric
  normal, the voxel clipmap's face normal, and a physics triangle mesh's indices.

*Rejected:* a reversed copy of a mesh's indices for mirrored draws (no new pipelines, but the
renderer keeps no mesh data to make one from); drawing mirrored instances without culling and
discarding by a corrected facing (a `discard` in the opaque shaders takes early depth testing
from every draw).

### 5. `Highlight`: an outline that shows through walls

An engine component, `Highlight { color, width, mode, fill }`, reached from gameplay by name as
`Appearance` and `Visibility` are: no ABI call, nothing in a scene file. The nearest one up the
hierarchy wins.

- **Drawn from a mask.** The highlighted entities' meshes are drawn again into an R8 target
  through the pre-pass's vertex stages (`motion.wgsl`, two more fragment entry points), so
  skinned, posed, morphing and swaying meshes land where the pre-pass put them: once with no
  depth test and once over the pre-pass's depth. What is written is the blend constant, a
  code for the look and whether the mesh is seen there, so no per-object table is needed and
  the object buffer, which has no room, is not touched.
- **A pass over the frame** lines the mask's edges within each look's width and fills what is
  hidden. It goes after everything that blends and before the reactive mask and the temporal
  filter. The colour is undone for the tonemapper as the ink's is, and is neither lit nor
  fogged: it is a mark on the screen.
- **Looks, not entities.** Up to fifteen different (colour, width, mode, fill) a frame;
  entities with the same look share a silhouette. Where two looks overlap on screen the
  higher-numbered shows, and seen beats hidden, so the result does not depend on draw order.
- **A highlighted entity is drawn wherever it is**: by the vertex path (the GPU's occlusion
  cull would drop what a wall hides), not culled by rooms, and as its mesh where an impostor
  would stand in.
- **Nothing in the frame while nothing is highlighted**, and the frame is then byte for byte
  what it was.

*Not highlighted:* virtual geometry, terrain, foliage, crowds, hair strands and particles,
which are not drawn entity by entity. *Rejected:* generalising the editor's selection outline
(there is none on the GPU: the editor projects boxes on the CPU); a stencil (every depth target
is `Depth32Float`).

### 6. `PlanarReflection`: a mirror that draws the scene again

A component and a scene section, `planar_reflection`, on an entity whose local XZ plane is the
mirror. The renderer draws the scene a second time, from the camera's mirror image in that
plane, into a texture at a share of the frame's size, and a surface lying in the plane reads
it in `ambient_specular`, in front of the screen-space and traced reflections.

This reopens "Several cameras, render targets and render layers" (*Reviewed against Bevy and
not planned*), in the one form that does not need what that entry said was missing. The
renderer's history belongs to one camera, so the mirror's view has none:

- **A reduced view.** Opaque and masked meshes through the vertex path's own forward
  pipelines, lit by the main light with its cascades, the extra directional lights, the sky
  and the probes. No local lights (the clusters are the camera's), no fog or haze (the
  froxels are the camera's), no ambient occlusion, contact shadows or screen-space or traced
  reflections, nothing that blends, and no terrain, foliage, crowds, hair or virtual geometry.
- **Its own frame uniform and frame bind group**, the camera's with the view replaced and the
  camera's screen-space inputs switched off, and a stand-in where the reflection itself is
  bound. The pass draws into the texture the main view then reads.
- **The near plane on the mirror** (Lengyel's oblique projection), so nothing behind the
  mirror is in it, and **the picture flipped left to right**, so a mirror image's triangles
  wind the way the pipelines expect; the texture is read flipped back.
- **One mirror a frame**, the nearest in view that the camera is in front of. No mirror in
  view, no pass.
- **The Full tier.** Downlevel has no texture unit left for it
  (`tests/binding_budget.rs`), and keeps the reflections it had.

A surface takes the reflection by where it is, not by its material: within `distance` of the
plane, facing the way the plane faces, and smooth enough. Water takes it with everything else
that calls `ambient_specular`.

*Not drawn in the mirror, and why it was left:* local lights need clusters built for a second
view; terrain and foliage choose their detail per camera on the GPU. Each can come later
without changing how a mirror is asked for.

## Consequences

- **ABI 1.53**, two calls, `ACKEE_NAV_LINK_ENDS_MINOR` and `ACKEE_CLOCK_MINOR`. They share the
  minor with `pad_steam_input`, which reached `main` first and has the table's first 1.53 entry;
  these two follow it (587 calls in all), added before 1.53 shipped.
  `probe_abi_1_52`, written by hand against the 1.52 table, still loads and finds `data_handle`
  where 1.52 put it. The probes `Chronicler` and `CppChronicler` read the same link and the
  same clock and agree to the bit.
- **Input recording format 7**, written only for a game that read the clock.
- **Start-up builds more pipelines**: the mirrored halves of the forward, depth-reuse and
  G-buffer sets, and four more per material graph.
- **A frame with no highlight, no mirror in view, no mirrored instance and a particle density
  of 1 draws what it drew.**
- Three more `unsafe` blocks in `ackee_engine`, for the local offset.

## Tests

- `ackee_script_host`: `link_ends_and_the_clock_from_gameplay_code` and its C++ twin (a real
  navigation with a joined ladder and a link in the air; a set clock), the frozen 1.52 probe;
  `sdk/cpp/tests/sdk_behavior.cpp` on a fake 1.53 host and an older one.
- `ackee_engine::wall_clock`: a fixed step counts from the epoch and repeats; real time reads
  the machine; a recording keeps the clock from the first read and a replay answers it.
- `ackee_render/tests/particles.rs`: a density draws its share on both tiers and leaves the
  emitter whole; `keep_density`; back at 1 the frame is the first one.
- `ackee_render/tests/mirrored.rs`: a lopsided, normal-mapped ball mirrored by its transform
  against the same mesh mirrored by hand, on six draw paths, and as a virtual model; a
  one-sided wall keeps its front.
- `ackee_render/tests/highlight.rs`: seen and hidden in each mode on both tiers, the fill, the
  hierarchy, the frame unchanged without one, the line steady under the temporal filter.
- `ackee_render/tests/planar.rs`: a floor mirrors what stands on it, the right way up and
  the right way round; nothing behind the mirror is in it; without a mirror the frame is what
  it was.
