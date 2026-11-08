# ADR 0118: Cinematics -- a sequence is flattened before it plays, rigs are keyable components, a movie render reads the pre-pass, and a take keys every tick

- **Status:** Accepted (Phase 81)
- **Date:** 2026-10-27

## Context

Phase 42 built sequences (`*.sequence.ron`: property tracks, camera cuts and blends, clips,
sounds, emitters, events) played on the fixed tick, a Sequencer tab that keys and scrubs them,
and `ackee render --sequence`, which accumulates jittered sub-frames into PNGs. Phase 59e gave
sequences a caption track, Phase 80d a curve with tangents and keyed takes (`*.take.ron`), and
Phase 87c gameplay camera rigs. Phase 81 asks for what a cutscene and a trailer are made with:
an editor with keyframes and curves, sub-sequences, shots, cuts and fades (81a); cinematic
camera rigs -- rails, cranes, look-at, shakes, lenses with focus that tracks (81b); a movie
render with temporal accumulation, EXR in half and full float, passes and burn-ins (81c); a take
recorder (81d); and captions on the timeline (81e). The ABI is frozen at 1.50 for this round,
the renderer is being changed by other phases at the same time, and renders must be the same
bytes every run.

## Decision

### The curve is one type, below the scene

Phase 80d's `Curve` (keys, Auto/Flat/Linear/Step/Free tangents, Hermite segments) moved from
`ackee_anim` into a crate of its own, `ackee_curve`, which needs nothing but serde.
`ackee_anim::curve` re-exports it, so every path that named it still does, and `ackee_scene`'s
`SequenceDesc` keys fields with it (`curves`: a field, or one channel of a vector, colour or
rotation in degrees). The editor's one curve editor (`curve_widget::tangent_curve` and
`tangent_keys`) edits it in the Sequencer and in the Animation tab's Pose view alike. The
alternative, `ackee_scene` depending on `ackee_anim`, would have put wgpu, gltf and image under
the scene, the physics and the network crates.

### A sequence is flattened when it starts

Sub-sequences and shots are a way of writing a sequence, not a way of playing one. When a
sequence starts, `SequenceDesc::flatten` reads its sub-sequences (at most eight deep; one inside
itself is an error), moves their keys to where they are placed, keeps only the moments inside
the stretch that plays, and gives their property and curve tracks a *window* -- the stretch's
seconds on the parent's timeline -- outside which they do not write (on the step that leaves a
window the track writes the window's end, so a stretch ends exactly where it should). A shot
becomes a camera cut at its start. The player then plays one flat sequence, in the order Phase
42 fixed: the parent's keys before a sub-sequence's on the same tick, sub-sequences in their
listed order. The Sequencer's scrub flattens the same way, so scrubbing shows what plays. Fades
are a level the sequence moves (each fade key from where the last left it), held in a
`ScreenFade` resource and drawn over the frame under the captions. A take on the timeline poses
its character by overriding every joint with the take's pose (its base clip or the rest pose,
with its keys) for the take's length, and lets go when it ends.

### A time on a key reads the key

`property_animation::evaluate` now returns a key's own value when the time is exactly the key's
time (eases other than a 0-to-1 curve). Before, it returned the blend from that key at zero,
which is the same number for everything but a quaternion (renormalised by the slerp) and a
32-bit integer above 2^24. And a track writing a `Transform` field sets that field alone: the
reflected mirror rebuilt the whole transform and renormalised its rotation on every write, a
translation's too, which moved a rotation by a bit; a rotation that is not of unit length is
still normalised. Together they let a recorded take play back bit for bit; no sample's sequence
or property clip keys a transform, so no report changes.

### Cinematic rigs are components whose numbers are keyable

`ackee_gameplay::cine` is the arithmetic: a rail (a centripetal Catmull-Rom spline through points, walked by
distance, so a `rail_position` keyed at an even rate moves at an even speed), a crane (an arm
from a base -- the rail's point when there is one -- turned, raised and as long as keyed), a
look-at with lag, a focus that puts Phase 19's physical lens at the target's distance along the
view, and Phase 87c's seeded shake held for as long as the rig runs. `cine_camera` is a scene
section; the engine's `CineCamera` component carries the keyable numbers (`rail_position`,
`crane_yaw`, `crane_lift`, `crane_arm`, `focus_offset`, `shake_scale`), registered as an engine
component (ADR 0013), so a dolly move is a property or curve track like any other -- no new
track type. Rigs step on the fixed tick after the gameplay cameras, in entity order, reading no
clock. Lenses are the camera's own physical settings, keyable as `Camera.focal_length`,
`aperture` and `focus_distance`; a focus target needs a physical camera and says so once if it
has none. (Phase 78b's editor splines are baked to meshes and are not a run-time component yet;
a rail keeps its own points.)

### The movie render reads the frame the renderer already drew

`App::run_movie` is `run_capture`'s accumulation with more read back. The PNG is the average of
the sub-frames in linear light, as before. The EXR's colour is the scene's own linear light
before the post chain (`Renderer::read_hdr_pixels`), averaged the same way, beside the finished
frame in linear light (`display.*`); its passes are read on the middle sub-frame -- the
shutter's centre -- from the depth and motion pre-pass's own targets (`read_capture_passes`):
depth (as metres along the view, `Z`, always full float), world normals, and motion in pixels.
In a deferred frame the G-buffer's normals are already written back into the pre-pass's normal
target (ADR 0069, D5), so one readback serves both pipelines. Asking for passes only turns the
pre-pass on (`set_capture_passes`), which any frame with TAA or an upscaler has.

Object ids are the one new pass: `motion.wgsl` built with `OBJECT_IDS` is a pipeline permutation
like Ray Reconstruction's guides -- the same vertex stages, a fragment stage writing the
object's index + 1 into an R32Uint target over the pre-pass's depth (equal or nearer, no depth
write, the masked and dithered pixels discarded as the pre-pass discarded them). The renderer
keeps which entity each object index was, and the EXR's `id` channel is the FNV-1a hash of each
entity's path, so an object keeps its id across frames and renders; `object_ids.json` names
them. The ids cover the vertex path's draws on the Full tier; a capture that wants them draws
static meshes on the vertex path rather than the GPU-driven meshlet one (they draw the same
frame, `tests/meshlets.rs`), and virtual geometry, terrain, foliage, hair and particles are 0.

EXRs are written with the `exr` crate already in the lock (the version `image` builds), without
its thread pool, with sorted channels, ZIP compression and no custom attributes (whose
`HashMap` order would vary), so a frame is the same bytes every time. Burn-ins (title, shot,
lens, frame, timecode) are drawn into the PNG after the accumulation with a 5 by 7 bitmap font
of the engine's own, so they are sharp, the same everywhere, and never in the EXR. `--shot`
renders the frames from the one reaching the shot's start to the one before its end; `--fps`
sets the step a frame moves the game by.

### A take keys every tick, on the sequence's own clock

The take recorder keeps, at the end of each fixed tick, the targets' transforms (every named
top-level entity whose path finds it again, or the ones given) and the active camera. Its clock
is the fixed step added up tick by tick -- the very `f32` sum a playing sequence keeps -- so on
every tick of playback the sequence lands on a key and reads it exactly (above). A part of a
transform that never moved gets no track; a camera change is a cut. Recording from a replay
(`ackee run --simulate --replay r.ron --record-take t.sequence.ron`) makes the gameplay itself
exact, so the take is the run; played back where nothing else moves those entities, every tick
is where it was, bit for bit.

## Consequences

- A sequence plays one flat timeline; nothing in the player knows a sub-sequence existed, and a
  sub-sequence edited after its parent started is not seen until the parent starts again.
- `evaluate` at a key's exact time now returns the key's bits, and sequences and property clips
  write a transform's fields without renormalising the rest of it; scripts writing `Transform`
  through reflection are unchanged.
- The movie render's EXR colour is before exposure, bloom, depth of field and grading; the
  finished look is in `display.*` and the PNG.
- The object id pass misses what the vertex path does not draw; asking for ids moves static
  meshes off the meshlet path for that render.
- Path-traced stills (Phase 48b's reference view) through `ackee render` are not built: the
  tracer gathers the scene file, not the world a sequence has moved, so a still at a sequence's
  frame needs the scene gathered from the world first.
- Scripts and graphs cannot yet pause, seek or bind a sequence, or drive a rig or the recorder;
  those wait for ABI 1.51 (the needs are listed in the Phase 81 notes). *(2026-11-07: added in
  ABI 1.51, [ADR 0125](0125-abi-1-51.md): `sequence_pause`, `sequence_seek`, `sequence_bind`,
  `sequence_play_shot`, `sequence_fade`, `cine_camera_set` and `_get`, `cine_camera_look_at`,
  `cine_camera_focus_on`, `take_record_start` and `take_record_stop`.)*
