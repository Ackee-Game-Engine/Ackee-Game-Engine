# ADR 0044: A face is fifty-two names, and a character is a recipe

- **Status:** Accepted
- **Date:** 2026-09-19

## Context
Phase 20, the two halves that are about *getting a human into the engine* rather than about
drawing or animating one: a facial performance captured from an actor, and a character built
from sliders.

Both are the parts of a digital-human pipeline that are normally bought. MetaHuman Creator is a
web service; Live Link Face is an iPhone app; the good base meshes and the good clothes are
marketplace products. The roadmap's rule for this phase is that everything is **free to use and
to ship**, which is a stricter thing than free of charge, and it rules out most of that list.

What is left is: a published vocabulary of blendshape names that every free tool already emits; a
CSV; a couple of Apache-2.0 Python libraries and an MIT command-line program, both of which live
on the user's machine rather than in this repository; and a base human that this repository can
generate for itself, because a mesh it computes is a mesh it owns.

## Decision

### The fifty-two ARKit names are the facial vocabulary
`ackee_asset::face::ARKIT_SHAPES` is the fifty-two names in alphabetical order, and that order is
the order of every curve in a clip, every weight on the wire and every row of the face map.

They were chosen because they are the vocabulary the free tools already share: MediaPipe's Face
Landmarker emits them, Live Link Face records them, Blender rigs and VRM avatars are routinely
authored to them. **They are names in a public specification, not software**, so adopting them
commits the engine to no vendor, no runtime and no licence — which is exactly what adopting a
capture *tool* as the convention would have done.

Names are matched after folding: lower case, with `_`, `-`, `.` and space removed. `Jaw_Open`,
`jawOpen`, `JAW OPEN` and `jaw.open` all fold to `jawopen`. Nothing further is inferred:
`mouthSmile_L` folds to `mouthsmilel`, which is not `mouthsmileleft`, and does not match. Guessing
that `_L` means `Left` would have been one rule, and then `.l`, and then `_lf`, and then a rig
where `L` meant something else.

### A capture is a CSV; a clip is `*.facecap.ron`
Everything that captures a face writes the same CSV — a `time` column, up to fifty-two shape
columns and nine optional rotation columns in radians — and `ackee facecap` turns it into a clip.
The specification is `docs/book/src/reference/face-capture.md`; the engine cannot tell the routes
apart, which is the point. A tool that stops being free, or stops being maintained, or wants a
phone you do not own, is replaced by another one that writes the same columns and nothing
downstream changes.

A `*.facecap.ron` is version 1 and holds:

- `rate` and `frames`, the clip resampled to `FACECAP_RATE` (60 Hz);
- `curves`: one string per ARKit shape, in `ARKIT_SHAPES` order, base64 of **run-length pairs
  (count, value) at 8 bits each**. A shape that never leaves zero is an **empty string**, so the
  fifty shapes a take never touches cost two characters apiece;
- `head`, `left_eye`, `right_eye`: base64 of yaw, pitch and roll per frame as little-endian `i16`
  **hundredths of a degree**, and an empty string where the rotation never leaves identity.

Text rather than binary, because a facial performance is something a director reviews and a
version control system stores. Quantizing on the way *out* — `to_ron` rounds the weights to 8 bits
and the angles to hundredths of a degree — means a clip that is loaded and saved gives the same
text back, so a committed clip does not churn.

Hundredths of a degree is 0.17 milliradians over ±327°, which is more angular resolution than any
of the capture routes actually has, and it is an `i16` rather than a float because the file is
text and a rounded integer is short.

### The degrees-or-radians rule is a heuristic, and is written down as one
The columns are specified as radians, which is what ARKit reports. Capture tools disagree anyway.
`FacePerformance::from_csv` therefore scans **every rotation cell of every row** before it builds
a frame, and if any of them exceeds `TAU` it reads **the whole file** as degrees.

It is a guess. It is a good guess — a head cannot turn six radians, and no capture reports one —
and it is wrong for exactly one input: a file in radians in which some angle legitimately exceeds
6.28, which would mean a head that has spun round. It flips the whole file rather than one column,
because a file with one column in degrees and the rest in radians is a file nobody wrote on
purpose. The alternative was a `--degrees` flag that every user gets wrong once, silently, and
discovers when the head spins fifty-seven times too far.

### `*.facemap.ron` introduces a performance to a character
A performance is authored against ARKit's vocabulary and not against anybody's character. Where
the character's morph targets carry the ARKit names (after folding) they are driven directly and
there is nothing to configure. Where they do not, the character names a `*.facemap.ron`: per ARKit
shape, a list of `FaceDrive`s naming a morph target and either a `from`/`to` range or a `curve` of
`(ARKit weight, target weight)` points.

Three properties follow from `ResolvedFaceMap::apply` and each is deliberate. Several shapes may
feed one target and **add up**, because two ARKit shapes really can be two halves of one rig's
control. A shape may feed several targets, because one rig's smile is two. And **a target nothing
drives is left alone**: a performance writes the shapes it drives and leaves every other target of
the model where it was, so a body shape a game is holding is not reset by somebody speaking.

### Rhubarb's cues are a table, not an integration
`ackee lipsync` runs Rhubarb Lip Sync as `rhubarb -f tsv -q <wav>` and converts the mouth cues it
prints. `parse_rhubarb` reads `<seconds>\t<shape>` lines with shapes `A`–`H` and `X` for rest;
`viseme_weights` maps each to a handful of ARKit weights (`A` is `mouthClose` 0.35 with both
`mouthPress` at 0.4; `D` is `jawOpen` 0.72 with the lower lip down; `F` is `mouthPucker` 0.8), and
`visemes_to_performance` holds each until the next with `DEFAULT_BLEND` (0.06 s) of cross-fade —
which reads as speech, where zero pops.

**Rhubarb is not bundled and not downloaded.** It is MIT licensed, which means it *could* be, and
that is not the same as it being ours to ship: an engine that quietly pulls a binary off the
internet during a build is a supply chain nobody asked for. It is looked for at `--rhubarb`, then
in `RHUBARB`, then on `PATH`, and the error when it is at none of those says where to get it.
`--cues <file.tsv>` converts cues that already exist and runs nothing, which is how the command
works on a machine without Rhubarb and how it is tested.

The recording's length comes from the WAV's own header (the `fmt ` chunk's byte rate against the
`data` chunk's length) rather than from the last cue, so a performance lasts as long as the audio
and a character's mouth does not stop moving three words before the line ends.

### The face is a layer after the graph, not a node inside it
`update_faces` runs in `FixedUpdate` at `FACES`: after the animation graphs, so the face wins over
the graph for the shapes it drives, and before the rigs, so a look-at gameplay has set has the
last word on where the head is pointing. It writes, in order: the performance's weights (or a
blink) through the face map into `MorphWeights`; the manual weights `face_set_weight` has set,
over those; and the head and eye rotations, **layered onto** the pose the graph produced rather
than replacing it, through `Animator::set_corrected_pose` — so a character nodding while it talks
keeps both, and the correction is dropped each step so the turns do not stack.

A face node in the tree was the obvious alternative and it is wrong twice: the face has to win
over whatever the graph decided (a performance is a recording of a person, not one input among
several), and a cross-fade between two states would cross-fade the speech as well. If a later
milestone needs to pick between performances *inside* the tree, that is an `anim.face` node
feeding this same code, and the layer stays for everything else.

The jaw follows `jawOpen` rather than a recorded rotation, at 0.45 radians of full weight: a
capture gives the shape, and a rig whose jaw is a joint has to be told to open it.

### Blinking is a function of a seed and a tick
With nothing playing, a face blinks. `blink_frame(seed, ticks, step)` walks the blinks from time
zero until the one covering now — gaps drawn from the seed and the blink's index, two to six
seconds, each blink 0.12 s, eased — and the whole sequence is therefore a pure function of the
seed. Two runs of a scene blink identically; two characters in a crowd do not blink together; and
the cost is the same every tick, which is what a replay needs. The seed is the entity's `SceneId`,
which is stable across runs, machines and thread counts in a way an entity index is not.

### Fifty-two weights, six bits, fifteen times a second
`FACE_WEIGHT_BITS` is 6 and `FACE_WIRE_RATE` is 15 Hz, so a talking character costs thirty-nine
bytes a refresh and about six hundred bytes a second. A face is a slow thing beside a body: at
fifteen a word still lands on the right frame.

The rate is achieved by **holding the value between refreshes** rather than by asking replication
for one, because replication sends a field when it changes and has no per-source rate — the same
trick the ragdoll's network pose uses. The held value is snapped through `encode_weights` /
`decode_weights`, so a client is shown exactly what the server is showing rather than a rounding
of it.

### ABI 1.14 carries a parameter as one tagged value, and reaches the engine through a bridge
An animation-graph parameter is a named variable of one of a handful of types, which is the
problem `AckeeValue` — reflection v2's tagged union — already exists for. So
`animation_set_parameter` takes one `AckeeValue` rather than the engine gaining
`animation_set_parameter_f32`, `_bool`, `_i32`, `_vec2`, `_vec3` and `_string`. The union also
carries the text an enumerator's name needs, which typed setters would not: a graph holds an enum
as its index, and a name is what gameplay has.

(The graph node registry *does* have one node per type — `set_animation_parameter_f32`, `_bool`,
`_i32`, `_vec3`, `_text` — because a graph pin has one type and there is nothing for a tagged
union to be on a canvas.)

The seventeen 1.14 calls cannot be implemented where they are declared. The character systems live
in `ackee_engine`, which depends on `ackee_script_host` in order to run scripts at all, so the
host cannot call them and a shared crate would have to carry the whole animation stack. The host
therefore declares a **`CharacterApi` trait** and the engine installs an implementation with
`ScriptHost::set_character_api`, the same way it installs an `EntityInputSource` for networked
input. With none installed, every call answers exactly as it does for an entity that has none of
those components — `false`, `None` or zero — because a host that cannot reach the character
systems must not look different from a character that has not got them.

Every 1.14 call is simulation and none of them reads the renderer, so a `--simulate` run does what
a windowed one does. That includes `character_set_variant`: the outfit is recorded on the
character with or without a renderer, and materials are rebuilt only where there is one.

## The character creator

### A base is a model, and its morph targets are the sliders
`ackee_character::base::HumanBase` is a skinned `ModelData` whose morph targets are exactly two
kinds of thing: **sliders**, named `body.<name>+` / `body.<name>-` and `face.<name>+` /
`face.<name>-`, and **expressions**, named by the fifty-two ARKit shapes. A target whose name is
neither is *refused* (`BaseError::StrayTarget`), because a creator that silently ignored a shape
would bake a character missing it.

That is the whole of the format. There is no creator-specific container: a base is a `.glb`, it
opens in any viewer, and the sixteen sliders are shape keys an artist can look at. The index
beside it (`pack.ron`) says which target is which slider, what its label and range are, and which
panel it belongs to.

A slider is a **displacement field** — a function from a point in the figure's space to the metres
that point moves — never a scale on a joint. Two things follow: vertices that share a position get
the same displacement, so seams between the body, the head and an outfit stay shut; and a shape
can be evaluated on a mesh it was not authored on, which is how outfits and grooms follow the
body. A slider with no `-` target applies its `+` target at a negative weight, which is exactly
the opposite shape; the two that have one — weight and muscle, where being thin is not being heavy
backwards — apply the authored shape instead.

### Region blending is folded into the target
Each slider names a region (face, body or whole) and its shape is multiplied by that region's
weight — a smoothstep across a band from the neck to the jaw — **before it is stored**. This is the
one liberty the base takes with the recipe, and it is worth taking: the target in the file is then
the shape the slider actually applies, so the base glTF is correct in any viewer, and
`face.headSize+` does not have to store a displacement over the whole body that is multiplied away
a moment later. The runtime cost of region blending is then zero, because there is nothing left to
blend.

### The joints follow the vertices bound to them
`morph::apply` runs four steps and the order is the whole of it: the surface moves; **each joint
moves by the mean displacement of the vertices bound to it, weighted by how much each is bound**;
the character is lifted so its lowest vertex sits on y = 0; and the rest pose is made the identity
again, with each joint's rest translation recomputed in its parent's new space and the inverse
bind matrices inverted from the new globals.

Nothing else would do. A skeleton left where it was would put the knee of a short character
halfway down its shin, and a ragdoll and an IK chain generated from that skeleton would both be
wrong in the same way.

### Skin and iris are generated, not painted
`skin::bake` writes four images from three numbers (melanin, redness, roughness) and an iris
colour: a base colour atlas, an occlusion-and-roughness map (occlusion in red, roughness in
green), a tiling pore normal map, and an iris chart. Sizes default to 1024 / 256 / 256.

A generated map is a map this repository owns, which is the licensing argument, and it is also the
only way a slider can change skin tone without shipping six atlases. The eye image serves as both
the `texture` and the `region_map` of the eye material, because the shader wants the sclera in one
and the iris in the other and one chart holds both.

### Outfits are fitted by proxy; grooms are re-rooted
Each cloth vertex is tied, at authoring time, to the three nearest vertices of the base body
(`proxy::bind`, weights the inverse of distance, ties broken on vertex index). Fitting is then the
same weighted sum twice over: the cloth vertex moves by its proxies' displacement, and its skin
weights are its proxies' skin weights merged, sorted heaviest first, truncated to eight and
renormalised. **Nothing about an outfit knows which sliders exist**, so a slider added tomorrow
fits every outfit written today, and an outfit has no file beyond its mesh — the binding and the
list of body vertices it covers are functions of the two meshes and are rebuilt when the pack
loads.

Poke-through is handled by measurement rather than by memory: a body vertex with cloth within
three centimetres is listed as hidden, the list is eroded twice from its own edge, and the bake
drops the body triangles whose three corners are all hidden. Vertices stay in place, because the
morph targets and the levels of detail are indexed by them.

A groom moves **rigidly by the displacement of its root**. Moving each point by its own nearest
vertex would stretch a ponytail towards whatever part of the head happened to be closest to its
tip; moving the whole strand by its root keeps the cut and puts it where the head now is.

### A second simplifier, because the first one invents vertices
`ackee_geometry::simplify` is the engine's simplifier (ADR 0036) and is the wrong one here. It
works on the virtual-geometry vertex — position, normal, texture coordinates, tangent — and is free
to put the survivor of a collapse at the midpoint of the edge. Both are right for what it is for
and wrong for a character: **there is no sensible midpoint of two sets of eight bone weights, and
a morph target's delta at an invented vertex would have to be invented too.**

`ackee_character::simplify` collapses `b` **onto** `a`. Every surviving vertex is one of the
originals, at its original position, and the kept vertices are a subset of the input's in the
input's order — so texture coordinates, both sets of joints and weights, vertex colours, the cloth
paint and every one of the fifty-two morph targets carry over by index and are never interpolated.
That restriction is the whole design.

What it costs is the usual: the edge chosen is the cheapest by the Garland–Heckbert quadric at one
of its two *ends* rather than at the optimum, so a level comes out a little coarser for the same
triangle count than a simplifier free to move vertices would manage. Topology is welded by
position, so a texture seam is one vertex and the surface stays connected across it — at the cost
of a little texture pulled across each seam at the lower levels — and boundary vertices (a hem, the
neck ring) are locked, because losing those changes the silhouette.

### A bake is a pure function
`bake(base, recipe, pack, options)` reads no clock, draws from no random source, starts no thread
and iterates no hash map, and every sum of floats happens in a fixed order: `BTreeMap`s throughout,
grooms and cloth regions sorted by name, collapse candidates sorted by `(cost, a, b)`, proxy and
skin bindings breaking ties on index, normals summed through a `BTreeMap` because adding floats in
a hash map's order would make them depend on where the allocator put things. The PNGs are written
with the same encoder and settings `ackee_asset::export_glb` embeds its copies with, so a map
written beside a character and the copy inside its `.glb` are the same bytes.

Two bakes of one recipe are therefore the same bytes, which is what makes a baked character
something to commit.

A bake writes the character's `.glb`, a `.glb` per lower level, `*.lods.ron`, `*.shapes.ron`,
`*.cloth.ron` (only where something is painted), `*.retarget.ron`, `*.rig.ron`, `*.ragdoll.ron`,
one `*.ackhair` per groom, a `*.material.ron` per glTF material, the four generated maps as loose
PNGs, the `*.creator.ron` recipe, the `*.character.ron` that names all of it, and a `LICENSES.md`.

The recipe is written but is deliberately **not** among the character's references, so the cook
leaves it out of the pack: it is what a character was made from rather than part of one, and
requiring it would make a baked character impossible to ship without its source.

### Free by construction
`content/humans` is generated by `crates/ackee_engine/examples/make_human_assets`, which is code in
this repository. The base human is arithmetic, its skin and eyes are arithmetic, its clothes are
offset shells of its own surface and its hair is curves grown on its scalp. Every file is
therefore this repository's own work and is released under CC0, and that is what its `LICENSES.md`
says, file by file. The generator asserts a 12 MiB budget on the pack, because it is committed.

`makehuman_import` is a **reader for two plain-text formats** and nothing else: Wavefront OBJ, and
a `.target` file, which is one `<vertex index> <dx> <dy> <dz>` per line with `#` comments. A
`*.humanbase.ron` table says where the OBJ is, what scale and up-axis it uses, and which target
file is which slider or expression. MakeHuman's and Blender Studio's CC0 *data* is a fine base for
the creator and **is not in this repository**: the table names files on the user's own disk, and
nothing downloads anything.

MakeHuman's application code is AGPL-3.0 and MPFB's is GPL. None of either was read and none was
ported. What is implemented is two file formats, from their documentation.

## Consequences

**Anything that runs on the machine rather than in the build is untested here.** Nothing that
imports `bpy` or `mediapipe` could be run on the build machine, so `tools/blender/ackee_character.py`
and `tools/face_capture/face_capture.py` are covered only by the parts of them that are arithmetic
and file formats — `tools/blender/tests/test_ackhair.py` and
`tools/face_capture/tests/test_face_capture.py`, the latter of which asserts that neither
`mediapipe` nor `cv2` ends up in `sys.modules` and drives the whole tool through `--from-json`.
Whether the add-on's panel draws, whether Blender 4.2's glTF exporter still takes every option it
is handed, and whether the Face Landmarker's blendshape names have not moved are checked by a
person with that software installed. The engine side is held to the *file formats* instead, which
is the boundary the whole licensing position rests on anyway.

**The Character tab in the editor is not wired up.** `ackee_editor` and `ackee_editor_core` do not
depend on `ackee_character`; the crate is reachable from library calls, the `make_human_assets`
example and `crates/ackee_engine/tests/character_cook.rs`. The crate's own module documentation
describes the tab as its consumer, which is the plan rather than the tree, and the book chapter
documents the headless API instead.

**The creator's simplifier is a second simplifier.** Two quadric edge-collapse implementations now
live in the repository with different rules about where a survivor may sit. They are not
interchangeable and neither can be deleted; the comment at the top of
`ackee_character::simplify` is there so the next person does not try.

**A face costs a `MorphWeights` write a tick per character**, whether or not anything is playing,
because blinking is a thing a face does. A character with no face component costs nothing, and a
face is only attached when the character file asks for one — a `face:` section, a rig, or an
animation graph.

**Eight of the fifty-two shapes are deliberately empty on the generated base** (`eyeLookDown*`,
`eyeLookIn*`, `eyeLookOut*`, `eyeLookUp*`), because the eyes turn on their own joints and a shape
duplicating that would fight it, and `tongueOut` is empty because the figure has no tongue. All
fifty-two names exist on the model, so a performance addresses them all and nine of them do
nothing. The import report says which.

## Alternatives considered

- **A capture format of our own**, binary, with the tool writing it directly. Then the tool is the
  format, a second capture route has to be written against our specification rather than against a
  column header it already emits, and the CSV — which is what every one of these tools already
  produces — has to be converted by something anyway. The CSV *is* the integration point, and it is
  the reason no capture route is privileged in the loader.
- **Binary `*.facecap.ron`.** Smaller, and unreviewable. A minute of face is a few tens of
  kilobytes of text after the run-length coding, which is small enough that the diff is worth more
  than the bytes.
- **Floats for the head rotation.** Three floats a frame in text is wider than three `i16`s in
  base64, and 0.17 milliradians is finer than any route measures.
- **A `--degrees` flag.** Every user gets it wrong once, and finds out when the head spins
  fifty-seven times too far. The heuristic gets it right without being asked and is documented as a
  heuristic.
- **Inferring `_L` as `Left`.** One rule, then five, then a rig where it means something else. The
  folding rule stops at punctuation and case, and the rest is a mapping written by hand.
- **The face as a pose node.** See the decision: a cross-fade between two states would cross-fade
  the speech.
- **Typed ABI setters per parameter type.** Six calls in the table instead of one, no way to name an
  enumerator, and an argument for a seventh the day a parameter gains a type. `AckeeValue` already
  carries all of it.
- **Putting the character calls in a crate both the host and the engine depend on.** That crate ends
  up containing the animation runtime, the rig, the face and the renderer's `Animator`. The trait is
  seventeen methods and one `Box<dyn>`.
- **Shipping MakeHuman's CC0 base and targets.** Legally fine and practically a large binary blob in
  a repository that already worries about its size, plus a per-asset licence audit for every piece of
  community clothing anybody wanted to add. Generating the base makes the whole question go away and
  makes the pack this repository's own.
- **Reusing `ackee_geometry::simplify` for character LODs.** It invents vertices, and a character's
  vertices carry eight bone weights and fifty-two deltas each. See the decision.
- **Bundling Rhubarb.** MIT permits it. It is still a binary this project would be redistributing and
  building a download step for, to save one `apt install`-shaped instruction.
