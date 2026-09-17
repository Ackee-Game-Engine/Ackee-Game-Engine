# Phase 13i draft: the editor's side of dynamic GI

Drafted in this worktree while 13h's local CI ran, on `phase-13i-editor-gi` off main. Nothing
here is compiled.

The roadmap's editor item: "probe and voxel debug views, GI settings, and 'Bake from DDGI' to
produce a baked volume for the Downlevel tier."

## What is already there

- **The debug views cost nothing more.** `DebugView::ALL` drives the editor's view menu, so
  `Voxels` (13a) and `Probes` (13e) already appear in it. Check the menu renders them sensibly
  and that picking one on a Downlevel-tier editor doesn't look broken (both fall back to the
  lit scene).
- **The scene settings may already draw themselves.** `EnvironmentDesc` derives `Reflect`, and
  the editor's environment panel draws reflected fields generically, so `dynamic_gi` and
  `reflections` (13f, 13g) may already be checkboxes. Look before building anything: if they
  are, this item is about the *renderer's* settings, which no scene carries.

## GI settings that are not in the scene

`VoxelSettings::voxel_size` and `ProbeSettings::spacing` belong to the renderer, not to a
scene: they trade quality for milliseconds on the machine you are on. They go in the editor's
own settings (the user file, beside the graph breakpoints), as a **Lighting** section of the
viewport settings with:

- the clipmap's voxel size, with the extents it implies shown beside it (16 / 64 / 256 m);
- the probe spacing, likewise (16 / 64 m);
- a read-only line saying what they cost: "22 MB of voxels, 4.5 MB of probes", which is the
  honest way to present a quality slider.

They apply to the editor's viewport renderer only; a game gets the defaults until a later
milestone gives the scene a say.

## Bake from DDGI

The interesting one, and the reason the roadmap asks for it: the Downlevel tier has no clipmap
and no probes, so a scene lit by dynamic GI looks flat there. Baking the *live* probes into the
scene's light probe volume gives that tier the same light without a path tracer.

`Editor::bake_from_dynamic_gi()`:
1. requires a light probe volume in the scene (the same `LightProbesDesc` `ackee bake` fills)
   and the dynamic probes running in the viewport;
2. reads the DDGI cascade back (`Renderer::read_probes`), which already gives every probe's
   octahedral irradiance, where it moved to and whether it counts;
3. for each baked probe position, gathers the eight dynamic probes around it the way the
   shading does (trilinear, live only) and integrates each octahedral map into the L1
   spherical harmonics `ProbeVolumeData` stores — 64 texels a probe, so this is a few
   milliseconds for a whole volume, against seconds for the path tracer;
4. writes the `.probes` file through `BakedVolume::write`, so the result is the same file
   `ackee bake` would have produced and everything downstream (cooking, the Downlevel tier,
   `has_light_probes`) needs no change at all;
5. undo: the file is an asset, not a scene edit, so it follows whatever "Bake Lighting"
   already does — check whether that is an undo step or a plain write, and match it.

The conversion is the only new mathematics: irradiance `E(n)` from an octahedral map into
`L1` SH is the same projection `ackee_bake::tracer` already does with its rays. Look for a
function there to share rather than writing a second one.

## Tests

- `crates/ackee_editor_core/tests/` — a scene with a light probe volume and dynamic GI on,
  baked from the probes, then the written file compared against what the probes hold: a probe
  next to the red wall comes out red, one across the room does not.
  This needs a GPU, so it belongs where the editor's GPU tests already live (check whether
  `ackee_editor_core` has any; if not, the test goes in `ackee_render` against a small
  `ProbeVolumeData` built the same way, and the editor test only checks the plumbing).
- A Downlevel-tier render of the baked scene is brighter in the right places than the same
  scene with no volume — that is the whole point of the feature.

## Watch for

- The editor's screenshots will change if the Lighting section is added to a panel that is
  open in them. Expect one or two, and say which.
- `read_probes` blocks on the GPU; the bake is a button, so that is fine, but don't put it
  anywhere per-frame.
