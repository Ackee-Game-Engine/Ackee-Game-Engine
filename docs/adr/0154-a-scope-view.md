# ADR 0154: A scope's lens

- **Status:** Accepted
- **Date:** 2026-12-09
- **Builds on:** [ADR 0153](0153-six-things-a-game-asked-for.md) (planar reflections, the
  renderer's one other second view), [ADR 0123](0123-generated-abi-shims.md) (the ABI's host
  table), [ADR 0135](0135-touch-and-the-phone.md) (ABI 1.54)

## Context

A game with rifle scopes in the manner of Escape from Tarkov magnifies inside the scope's lens
and nowhere else: the world round the lens stays at the player's own field of view, and the
game darkens it with a vignette of its own. Narrowing the camera's field of view magnifies the
whole screen, which is the other kind of scope. What the game needs is a second picture each
frame, from the same eye, through a narrower frustum, shown in a circle.

The renderer had one camera. Its one second view was the planar reflection's (ADR 0153), which
is a reduced view: no terrain, no foliage, no local lights and no fog, because the clusters,
the froxels and the terrain's and foliage's choice of detail belong to the camera. A scope on
a game played outdoors over terrain and grass that shows neither is no scope.

## Decision

### A world resource and one call (ABI 1.55)

`ackee_render::ScopeView { fov_degrees, center, radius, feather }`, a world resource: present,
a lens is drawn; absent, none is. Gameplay sets it with `scope_view_set(view: *const
AckeeScopeView) -> bool` (`ACKEE_SCOPE_VIEW_MINOR`, the one call of ABI 1.55; null takes the lens
away), `set_scope_view(Option<ScopeView>)` and `has_scope_view()` in Rust, their twins in C++,
and Set Scope View and Clear Scope View in graphs.

- **`fov_degrees` is the lens's whole diameter**, vertically, held to no wider than the
  camera's own. How much a thing is magnified then depends on the lens's size on screen too:
  `2 * radius * tan(camera / 2) / tan(fov / 2)` times. The documentation gives the inverse for a
  game that wants an exact number.
- **The centre is 0 to 1 from the window's left and top, the radius a share of its height**, so
  a lens stays round in any window and stays where the game's vignette is drawn.
- **It stays as set**, across frames and scene loads, until the game changes it. A resource
  rather than renderer state, so the lens belongs to the world that asked for it: an editor's
  play session that ends takes its lens with it.
- **False where nothing will be drawn**: a view that is not one (left as it was), no renderer
  (a headless run), and the Downlevel tier.

### The lens is the camera's eye

The lens looks from the camera's position along the camera's forward; only its projection is
narrower. Its frustum is therefore inside the camera's, and its eye is the camera's eye. That
is what lets it borrow nearly everything the planar reflection could not:

- **The terrain and the foliage as the camera chose them.** Their nodes and instances are picked
  per camera, by distance from its eye and by its frustum; the lens's eye is the same and its
  frustum is inside, so the camera's picks hold everything the lens can see. The lens draws
  them again through their own forward pipelines under its own frame group. So do the crowds
  and the impostors.
- **The lamps, the decals, the fog and the haze, found through the camera's pixel.** A fragment
  finds its light cluster, its froxel and its aerial-perspective texel by its pixel and its
  depth along the view. The lens's depth along the view is the camera's (the same eye, the same
  forward), and its pixel is turned into the camera's by a scale and an offset about the
  middle: the frame uniform gains `view_remap`, and `camera_pixel()` in `common/frame.wesl` is
  what `cluster_of`, `aerial_haze`, `fog_at` and the planar reflection read. The camera's is one
  and nothing, so its shaders read what they read. The sky's two passes gain the same in 0 to 1,
  for the cloud deck and the fog laid over the sky, and the lens has its own sky and background
  uniform and group, made the first frame a lens is drawn.
- **The rooms.** What the camera's rooms and portals left out is out of the lens's view too.

What the camera has of its *picture* rather than its eye is not borrowed: ambient occlusion,
the screen-space and traced reflections and the contact shadows are off in the lens. The
player's own weapon is in the camera's depth exactly where the lens is on screen, so anything
taken from the camera's pixels there (its occlusion, its depth, its colour) would be the
weapon's. For the same reason the lens's meshes do not use the GPU's occlusion cull, which is
the camera's depth pyramid: they go through the vertex path, culled on the CPU against the
lens's own frustum, as the mirror's do.

### Drawn after the camera, laid in before the picture is developed

- **A pass of its own** after the camera's forward pass, reading what it read, into a square
  target as many pixels across as the lens is on the window, between 64 and 1024. Terrain,
  foliage, crowds and impostors, then the opaque and masked meshes, then the sky.
- **Composited into the lit frame after the temporal filter and the upscaler**, whose histories
  would smear a picture that moves as differently from its motion vectors as a magnified one
  does, and before the post effects, the exposure, the bloom and the tonemapping, which then
  develop the lens and the frame round it alike. The interface is drawn later, over both. The
  edge is a ramp over the feather, or with no feather over the one pixel it crosses.
- **The upscaler's output can be drawn into** (`RENDER_ATTACHMENT`), which is the picture the
  lens is laid into when an upscaler runs.
- **The Full tier**, as the mirror is. The Downlevel tier is the one for devices a second scene
  pass a frame is too much for, and it has no froxels or cluster-binned decals for a lens to
  borrow. A game there zooms its camera instead.

### Left out of the lens

What blends (glass, particles, trails, water, precipitation), hair strands, virtual geometry,
draws shaded by a material graph or morphing in the vertex shader (as the mirror leaves them),
view models, ambient occlusion, contact shadows and screen-space and traced reflections. A
model's level of detail is the camera's choice, by its size in the camera's picture, so a far
model can be coarser in the lens than its size there would pick. Each can come later without
changing how a lens is asked for.

*Rejected:* drawing the lens from the camera's own forward pass by narrowing the camera (the
world round the lens must not move); a stencilled cut-out of the camera's frame (the same
pixels cannot hold both pictures); sampling the camera's frame for the lens's sky (the weapon
is in front of it there); a lens with its own clusters and froxels (a second light cull and
fog march a frame for what the camera's already hold).

## Consequences

- **ABI 1.55**, one call after `purchase_text` (`ACKEE_API_1_54_SIZE` 4,848 bytes);
  `AckeeScopeView` is 20 bytes. A frozen `probe_abi_1_54` still loads.
- **The frame uniform gains `view_remap`**, the sky's and the atmosphere's uniforms `remap`.
  `screen_occlusion` answers 1 without reading the texture where ambient occlusion is off,
  which is what the white texture bound there answered.
- **A frame with no lens draws what it drew**; nothing of the lens is made until one is asked
  for. With one, the cost is a second scene pass over a narrow view at up to a million pixels,
  with the terrain, the foliage and the sky again, and a composite over the lens's square.

## Tests

- `ackee_render/tests/scope.rs`: a lens magnifies what the camera looks at into its middle,
  the right way up and round and by as much as its focal length says, and the frame outside it
  is the frame without it, byte for byte, as is the frame after it is taken away; a feathered
  lens off the middle; terrain in the lens; a lamp and the fog light the lens as they light the
  frame (and do not with the camera's pixel taken as the lens's own); the Downlevel tier draws
  no lens.
- `ackee_render::scope`: a lens pixel is where the camera sees the same point, the field of view
  is held to the camera's, the target to 64 to 1024 pixels, and the lens placed by the window's
  height and scissored to the picture.
- `ackee_script_host`: the call with and without a renderer, on both tiers, refused input, and
  from Rust and C++ modules (`Scoper`, `CppScoper`); the frozen 1.54 probe;
  `sdk/cpp/tests/sdk_behavior.cpp` on a fake 1.55 host and an older one.
