# Characters

A character is more than a skinned mesh. It is a body, eyes, teeth, lashes and clothes, each its
own primitive with its own material; one skeleton that every one of them is weighted to; fifty-two
shapes that move the face; lower levels of detail; a ragdoll; an animation graph; a rig; hair;
cloth; and the places a torch or a rifle hangs off it.

All of that is named by one file.

```ron
// characters/guard.character.ron
(
    model: "models/guard.glb",
    lods: [
        (model: "models/guard_lod1.glb", screen_height: 0.4),
        (model: "models/guard_lod2.glb", screen_height: 0.15),
    ],
    ragdoll: Some("models/guard.ragdoll.ron"),
    animations: ["animations/locomotion.glb"],
    animation_graph: Some("guard.animgraph.ron"),
    rig: Some("guard.rig.ron"),
    retarget: Some("guard.retarget.ron"),
    events: {
        "Walk": [
            (time: 0.15, name: "Footstep"),
            (time: 0.65, name: "Footstep"),
        ],
    },
    root_motion: true,
    hair: [
        (groom: "hair/crop.ackhair", joint: "head", material: Some("hair/brown.material.ron")),
    ],
    cloth: ["models/guard.cloth.ron"],
    materials: {
        "Skin": "materials/skin.material.ron",
        "Eyes": "materials/eyes.material.ron",
    },
    variant: Some("Winter"),
    face: Some((map: Some("guard.facemap.ron"), jaw: Some("jaw"),
                left_eye: Some("leftEye"), right_eye: Some("rightEye"))),
    sockets: [
        (name: "right_hand", joint: "rightHand", translation: (0.0, -0.02, 0.05)),
    ],
    morphs: { "bodyHeavy": 0.3 },
    shapes: Some("models/guard.shapes.ron"),
)
```

**Every field but `model` is optional.** A character file that names only a model behaves exactly
like a `Gltf` mesh with an animator, and everything else can be added later without the file
having to be rewritten. Paths are relative to the asset directory, like every path in a scene.

The full field list is in [the side-car reference](reference/character-sidecars.md), which also
specifies the files the character points at.

## Putting one in a scene

```ron
(
    name: Some("Guard"),
    transform: (translation: (2.0, 0.0, -4.0)),
    character: Some((asset: "characters/guard.character.ron")),
),
```

An entity with a `character` and no `mesh` draws the character's model: every primitive of it,
with the materials the file names, on one skeleton. The section takes two more fields:

| Field | |
|---|---|
| `variant` | The `KHR_materials_variants` variant worn, overriding the file's own |
| `foot_placement` | Whether the feet follow the ground under them; off by default, see [Rigs and IK](rigs-and-ik.md) |

The character's animation graph, rig and face are attached when it asks for them. A character with
no graph, no rig section, no `face:` and no foot placement is a skinned mesh with an animator, and
behaves exactly as one did before this existed.

## Importing a model

`ackee import` reads a model (or a `*.character.ron`, and then every model it names) and reports
on it without putting it in a scene:

```sh
ackee import models/guard.glb
```

It reports the joints against the 65,536-joint limit, each primitive with its vertex and triangle
counts, its material and how many influences its heaviest vertex has, the materials and the
`KHR_materials_variants` variants, the morph targets and how many of the fifty-two ARKit shapes
are among them, the animations and whether they key morph weights, the textures, what the model
comes to as a cooked model as it is and quantized, and who owns it.

**A model that will not import is an error and the command exits non-zero.** A skeleton of more
than 65,536 joints — what a 16-bit joint index can name — says how many it has, and suggests
removing helper and twist bones the mesh is not weighted to, or splitting the character.
Everything else is a warning and the command still succeeds:

| Warning | |
|---|---|
| Over 1,024 joints | What its palette costs a frame for each one drawn: `joints × 64` bytes, twice with last frame's for motion vectors |
| Weighted to joints past 192 | The Downlevel tier draws that primitive in skin sections, a draw each, and the report says how many |
| Vertices bound to more than eight joints | The Full tier skins all twelve; the Downlevel tier their eight strongest, renormalised |
| Missing ARKit shapes | A facial performance will not drive all of the face; a face map can name what the rig calls them instead |
| A texture over 4096 on a side | More memory than most machines have to spare on one character |
| No `asset.copyright` | Nothing in the file says who made it |
| No `LICENSES.md` above the model mentions it | See below |

`--json` prints the same thing as an array of JSON reports, one per model, which is what a build
script reads.

### Joints and influences on each tier

| | Full tier | Downlevel (WebGL2-class) |
|---|---|---|
| Joints a skeleton may have | 65,536 | 65,536 |
| Joints one draw can pose | All of them | 192 — a mesh weighted to more is drawn in **skin sections** |
| Where the palette lives | A storage array as long as the skeleton | A uniform block of 192 matrices (12 KiB of the 16 such a device promises) |
| Influences a vertex | Twelve | Eight: a vertex with more keeps its eight strongest |
| Skinning | One compute pass a frame, into the geometry arena | In the vertex shader, once per view |
| Blendshapes | In the skinning pass | In the vertex shader, the eight largest a draw |

Up to **twelve influences** a vertex (glTF's `JOINTS_1`/`WEIGHTS_1` and `JOINTS_2`/`WEIGHTS_2`;
set your exporter to write all influences rather than the first four). An FBX keeps each vertex's
twelve heaviest and renormalises them. A file with more than twelve sets keeps the twelve heaviest
too.

A Downlevel device has no storage buffer to read a long palette from, so a mesh whose triangles
are weighted to joints past the 192 a uniform block holds is split at import into **skin
sections**: runs of its triangles, in order, each naming at most 192 joints, drawn one at a time
with a block of the palette gathered for it. The split is stored in the cooked model and nothing
has to be done to get it; a character under 192 joints gets none and draws in one piece, as it
always did. A section is a draw, so a large character costs a few more draws there — the import
report says how many. The [Limits](limits.md) page has every limit in one table.

### The licence rule

Every asset the engine ships has to be listed with its licence in a `LICENSES.md` beside it, and
`ackee import` warns when the model it is looking at is not in one:

```
warning: no `LICENSES.md` above the model mentions it by name; every asset the engine
         ships has to be listed with its licence
```

It climbs from the model's own directory up to the project root, takes the first `LICENSES.md` it
finds and checks whether the file name appears in it. Adding a line settles it:

```markdown
| File | What it is |
|---|---|
| `models/guard.glb` | Baked in the character creator from `content/humans`, which is MakeHuman's CC0 assets processed; CC0. |
```

The same rule is why the engine's own `content/humans` carries a `LICENSES.md` naming every file
in it. See [The character creator](character-creator.md) for what is in that pack and where free
bases can be fetched from.

## The Blender add-on

Four things a character needs have no place in glTF: which shape keys are the ARKit expressions,
which meshes are which level of detail, where the hair strands are, and how the cloth behaves.
They travel in **side-car files** written beside the `.glb` and sharing its stem, so `guard.glb`
is joined by `guard.shapes.ron`, `guard.lods.ron`, `guard.Hair.ackhair` and `guard.cloth.ron`.

`tools/blender/ackee_character.py` writes them. Install it through **Edit > Preferences > Get
Extensions**, the top-right drop-down, **Install from Disk…**, pointed at a zip of the directory.
Then, in the 3D viewport's sidebar (`N`), under the **Ackee** tab:

1. **Parent the meshes to the armature**, and the hair (curves objects, or a mesh with a hair
   particle system) to the armature or one of those meshes. The add-on exports what hangs below
   the armature.
2. **Name the ARKit expressions so they fold.** Case and `_ - . space` are ignored, so `Jaw_Open`,
   `jawOpen` and `JAW OPEN` all count as `jawOpen`. Nothing further is inferred: `mouthSmile_L`
   does not match `mouthSmileLeft` — write `mouthSmile_Left`.
3. **Name the LOD meshes** `Body_LOD0`, `Body_LOD1` and so on (`.LOD1`, `-lod1` and `lod1` are
   read too). An `ackee_screen_height` custom property overrides a level's switching height.
4. **Paint a vertex group called `cloth`**: 0 is pinned to the skin, 1 is fully simulated. Tune it
   with `ackee_cloth_*` custom properties on the object, and the hair with `ackee_hair_*` on the
   hair object.
5. **Select the armature and press Export Character.** The report — bones, influences per vertex,
   ARKit coverage, LODs, grooms — goes to the console and stays in the panel. Its last line is a
   reminder to list the file and its licence in the `LICENSES.md` beside it.

Nothing about the export depends on the interface, so a farm and an artist get the same bytes:

```sh
blender -b character.blend --python-expr \
  "import bpy; bpy.ops.ackee.export_character(filepath='out/guard.glb')"
```

**The add-on is GPL-3.0-or-later and the engine is not.** An add-on imports `bpy`, and the Blender
Foundation's position is that a distributed add-on is a derivative of Blender and must be GPL. So
it lives in `tools/blender/` under its own `LICENSE`, shares no code with the engine, talks to it
only through the side-car files — a file format is not a linked library — is not part of the Rust
build, and never ships inside a packaged game. Nothing in the engine depends on it either: the
side-car reference is the specification, and a file that matches it loads whatever wrote it.

## Materials

Each primitive wears the material its glTF gives it, unless the character file names a
replacement. The `materials` map is keyed **by the glTF material's name**, not by primitive index,
so re-exporting a character with its primitives in a different order changes nothing, and one skin
file serves every character whose body material is called `Skin`.

```ron
materials: {
    "Skin":  "materials/skin.material.ron",
    "Eyes":  "materials/eyes.material.ron",
    "Teeth": "materials/teeth.material.ron",
},
```

A face shaded as metallic-roughness reads as painted plastic, however good its maps are, so there
are templates for what a face is actually made of — `Skin`, `Eye`, `Teeth`, and the two small
shells `Tearline` and `EyeOcclusion`:

```ron
// materials/skin.material.ron
(
    template: Skin,
    base_color: (0.78, 0.6, 0.52, 1.0),
    roughness: 0.42,
    diffusion: Some("materials/skin.diffusion.ron"),
    skin: Some((
        lobe_ratio: 2.5,
        lobe_mix: 0.15,
        micro_tiling: 24.0,
        micro_strength: 0.6,
        fuzz: 0.2,
    )),
    region_map: Some("face/regions.png"),
    micro_map: Some("face/pores.png"),
)
```

Every field of the `skin`, `eye` and `teeth` blocks has a default, so a material writes only what
it changes, and a `Skin` material with no diffusion profile still scatters like skin. What each
field does, which texture slot each map rides in, and how the Downlevel tier stands in for
refraction and the second specular lobe are all in
[3D rendering](rendering.md#skin-eyes-and-teeth).

The entity's own material still wins where it says anything; the character's map is what fills the
slot when the entity says nothing.

## Outfits

glTF's `KHR_materials_variants` is how a model carries several looks. The character file names the
one it wears to begin with, the scene can override it, and gameplay swaps it:

```rust
// Rust
let me = ctx.entity();
if season == Season::Winter {
    ctx.set_character_variant(me, "Winter");
} else {
    ctx.set_character_variant(me, "Default");
}
```

```cpp
// C++
const ackee::Entity me = entity();
if (season == Season::Winter) {
    set_character_variant(me, "Winter");
} else {
    set_character_variant(me, "Default");
}
```

Swapping a variant re-resolves the character's `materials` map too, because the map is keyed by
the material name the variant chose. Wearing a variant is simulation like the rest: the character
records the outfit it has on whether or not anything is drawing, and the name is checked against
the model's own variants either way; a run that is drawing rebuilds the entity's materials as
well.

`ackee import` lists the variants a model has, which is the quickest way to find out what to pass.

## Sockets

A socket is a named place on the skeleton with an offset. The character file declares them:

```ron
sockets: [
    (name: "right_hand", joint: "rightHand", translation: (0.0, -0.02, 0.05)),
    (name: "muzzle", joint: "rightHand", translation: (0.12, 0.0, -0.3)),
],
```

and a child entity rides one:

```ron
(
    name: Some("Torch"),
    mesh: Some(Gltf("models/torch.gltf")),
    socket: Some((joint: "right_hand")),
),
```

The child's local transform is overwritten every frame from the joint's model-space transform,
after the animation, the face, the rig and the ragdoll's read-back — so a torch follows a hand that
has just gone limp, in the same frame. A `socket` may also name a **joint** directly, since the
importer keeps every node below a joint as a weightless joint of the skeleton: the empty a rigger
put at the muzzle is a joint you can hang something on without declaring anything.

Gameplay asks where one is:

```rust
// Rust
if let Some((position, rotation)) = ctx.socket_transform(me, "muzzle") {
    ctx.spawn_prefab("prefabs/muzzle_flash.ron", &Transform { translation: position, rotation, ..Default::default() });
}
```

```cpp
// C++
if (const auto muzzle = socket_transform(me, "muzzle")) {
    spawn_prefab("prefabs/muzzle_flash.ron", ackee::Transform{muzzle->position, muzzle->rotation, {1.0f, 1.0f, 1.0f}});
}
```

See [Rigs and IK](rigs-and-ik.md) for reaching *for* another character's socket.

## Hair

A groom is a `.ackhair` file of guide strands, and a character names as many as it wears — scalp
hair, brows, lashes, a beard:

```ron
hair: [
    (
        groom: "Ada.bob.ackhair",
        joint: "head",
        colour: Some((root: (0.09, 0.05, 0.03), tip: (0.20, 0.12, 0.07))),
        physics: Some((shape: 0.2, damping: 0.4)),
    ),
    (groom: "Ada.brows.ackhair", joint: "head", simulate: Some(false)),
    (groom: "Ada.lashes.ackhair", joint: "head", simulate: Some(false)),
],
```

`groom` and `joint` are all that is required. `colour` retints the groom's own two colours, which
is what makes one bob blonde and the next one black without a second file; `look` sets the whole
of the shading model (the table in [Rendering](rendering.md#hair) is what each number means) and
`physics` how the strands move. `simulate` says whether they move at all — leave it out and the
engine decides by what the groom is, which means brows and lashes hold their groomed shape and
everything else swings. `material` is parsed and reserved: it was meant to name a `*.material.ron`
and hair is not shaded by the material system at all, so nothing writes it and nothing reads it.

Hair that is not part of a person — a wig on a stand, a horse's mane — goes on an entity of its
own instead, and reads the same but for the shape of the block:

```ron
(
    name: Some("Wig"),
    mesh: Some(Gltf("models/stand.gltf")),
    hair: Some((
        groom: "hair/bob.ackhair",
        joint: Some("head"),
        material: Some((root_colour: Some((0.6, 0.5, 0.3)), scatter: 1.4)),
        physics: Some((shape: 0.3)),
    )),
),
```

`joint` names a joint of the entity's own skeleton, or of the entity above it where this one has
none; leave it out and the groom is rooted to the entity's transform.

**Where the strands are, and what carries them.** A groom's points are in the *character's*
space — the armature's own, the space the skin is in, as
[the side-car reference](reference/character-sidecars.md) has it — and not in the joint's. So what
puts a strand on a posed scalp is that joint's **skinning matrix**: its model-space transform times
its inverse bind, which is exactly an entry of the palette the renderer already has for the skin.
Rooting a groom with the joint's transform instead would apply the joint's position and rotation a
second time and hang a bob a head's height above the head.

**How it is hosted.** An entity holds one of each component, and a person has four grooms, so a
character's hair lives on child entities of its own — one per groom, parented to the character and
carrying nothing else. Each entry names the entity whose palette to read and the joint to read out
of it, so a groom on a child and a groom on an entity with its own skeleton are rooted by one rule
and nothing about the root is rewritten per tick.

**What tells one head from the next.** Both solvers wobble the strands on a small gust drawn from a
seed, and the engine gives each groom one of its own: a hash of the wearer's scene id (or its name,
where a scene never gave it an id) and the groom's path. A crowd wearing one bob therefore does not
gust in unison, and the same scene run twice gusts identically.

**What it collides with.** The character's ragdoll — its file, or the one the skeleton suggests
when it names none — gives the head, the neck, the chest, the spine and both upper arms, and those
six are what the strands slide over. A skeleton whose joints play no recognisable humanoid role
gets none, and its hair simulates and passes through whatever it grows on; that is the honest
answer for a creature nobody has described.

**Which simulation.** The renderer steps the guides in a compute pass on a Full-tier GPU. The
engine steps `ackee_anim::xpbd::StrandSim` instead wherever that will not run or will not repeat —
headless, on a WebGL2-class device, and in a player built for deterministic physics — and hashes
the result into the simulation report beside the ragdolls and the poses. A scene may insist either
way:

```ron
environment: (hair: Cpu),
```

`Auto` is the default and is what every scene written before this had. Both paths take the same
numbers and the same capsules, so a groom looks the same under either; what differs is who pays
for it and whether two runs can be compared.

[Hair and cloth](hair-and-cloth.md) is the chapter on authoring both, the wind that blows on them
and what they cost. The wind itself is the weather's: a groom and a garment each sample the wind
field once, where they stand, so a character who walks into the lee of a wall has her hair and her
skirt drop while she is in it. See [Weather and time of day](weather.md#wind).

## Cloth

A garment is not a file. It is a **painted mesh** of the character's own model: the vertices carry
a weight in glTF's `_CLOTH` attribute, where zero pins a vertex to wherever skinning puts it and
one lets the simulation have it. The character names the side-cars that say how the painted meshes
behave:

```ron
cloth: ["Ada.cloth.ron"],
```

and a side-car is one entry per simulated mesh, by the glTF mesh's name:

```ron
(
    regions: [
        (mesh: "dress", stiffness: 0.85, bending: 0.12, damping: 0.03, max_distance: 0.22, self_collision: false, wind: 1.0),
    ],
)
```

The paint is what turns simulation on and the side-car only says how, so a painted mesh no region
names still simulates — on the defaults in
[the side-car reference](reference/character-sidecars.md) — and a region naming an unpainted mesh
does nothing but warn. The one field that is not what it looks like is `damping`, which counts
velocity lost per step where the solvers count velocity kept per second; the engine converts with
the world’s own fixed rate as the exponent.

Cloth that belongs to no person — a flag, a curtain, a banner — goes on an entity of its own and
names a primitive rather than a mesh:

```ron
(
    name: Some("Banner"),
    mesh: Some(Gltf("props/banner.glb")),
    cloth: Some((part: Some(1), params: (stiffness: 0.7, max_distance: 2.0, wind: 2.0))),
),
```

`part` is the primitive: leave it out for the entity's own mesh and `Some(i)` for the `i`th after
it. `simulate: false` draws the garment skinned and `blend` fades the simulation out, where 0 is
the skinned mesh byte for byte and costs nothing.

**One garment an entity.** An entity holds one cloth component and that component names one
primitive, so a character whose model has several painted meshes simulates the **first** — the
order its side-cars and their regions were written in, then any painted mesh no region mentioned,
in the model's own order — draws the rest skinned, and says so once. Hair got round the same limit
with a child entity per groom and cloth cannot, because the component indexes the *drawing*
entity's model and a child entity draws nothing.

**What it is pinned to.** Both the compute pass and the CPU simulation need this tick's *skinned*
position of every particle: a pinned one sits there exactly and a painted one stays within
`paint × max_distance` of it. The renderer reads them out of the posed copy the skinning pass has
just written. The engine, where it is the one stepping, skins the particles itself — linear blend
skinning of each particle's rest position by the eight influences of the vertex it was welded from,
against the same final pose — which is a few thousand multiplications for a cape. Morph targets are
left out of it: a blendshape moves the skin under a garment, not the garment.

**What it collides with.** The ragdoll's hips, spine, chest, both upper and lower legs, both upper
and lower arms and the head — twelve, posed each tick. Hair takes six from the head outwards; cloth
takes twelve from the hips outwards, because a cape that could not feel a shin would walk through a
leg. A skeleton with no recognisable humanoid bones gets none.

**Which simulation**, and a teleport, work exactly as they do for hair:

```ron
environment: (cloth: Cpu),
```

The CPU path is capped at 2,000 particles (particles are *welded* positions, so a seamed mesh has
fewer than it has vertices); past that the engine warns once and the garment follows the skin. A
move of more than `teleport_distance` — half a metre by default — in one tick puts the cloth back
on the skin at rest rather than dragging it across the room.

## Morph weights

A model's morph targets are named on the model, not per mesh, so one weight drives the shape of
that name on the face, the lashes and the beard at once. The character file can set some to begin
with:

```ron
morphs: { "bodyHeavy": 0.3, "noseWide": -0.2 },
```

and gameplay drives them by name:

```rust
// Rust
ctx.set_morph_weight(me, "bodyHeavy", heaviness);
let now = ctx.morph_weight(me, "bodyHeavy");
ctx.set_morph_weight(me, "bodyHeavy", -1.0); // release it
```

```cpp
// C++
set_morph_weight(me, "bodyHeavy", heaviness);
const float now = morph_weight(me, "bodyHeavy");
set_morph_weight(me, "bodyHeavy", -1.0f); // release it
```

Where the target is one of the fifty-two ARKit shapes **and** the entity has a face, the weight
goes on the face's manual layer, which is written after the animation every step, so it holds over
a clip and over a performance. Any other target is written straight into the entity's weights,
where the next clip- or face-driven write to that target replaces it — which is no loss for a body
slider, because nothing else drives one. See [Faces and capture](faces-and-capture.md).

A negative weight releases a manual hold. `morph_weight` reads back whatever set the weight, so a
shape a performance is driving reads as the performance has it.

## Levels of detail

A character's levels are separate models that share its skeleton:

```ron
lods: [
    (model: "models/guard_lod1.glb", screen_height: 0.4),
    (model: "models/guard_lod2.glb", screen_height: 0.15),
],
```

`screen_height` is the fraction of the viewport's height the character's bounds cover at which
that level starts being used, so the numbers fall as the level rises, and the file is refused if
they do not. Level 0 is the `model` itself.

A level is posed by the same palette, so it takes no more animation work than the level above it.

A model exported from Blender with `_LOD1`-suffixed objects also carries a `*.lods.ron` side-car,
which groups *meshes* inside one file rather than naming separate files. That file is checked and
packed by `ackee cook` and is the record of what the artist set up; **what the runtime chooses
between is the character file's `lods` list**, so a character whose levels are meshes inside one
`.glb` still needs that model split into files, or a `lods:` list of its own.

## Cooking

`ackee cook` puts every side-car in the pack beside the character that names it. The three RON
ones are parsed, so a file that will not read fails the cook rather than the shipped game, and a
`.ackhair` is copied byte for byte once its magic, version and length have been checked against
its own header. A `*.creator.ron` recipe is deliberately **not** packed: it is what a character was
made from rather than part of one.

Two `[cook]` settings in `ackee.toml` are about characters:

```toml
[cook]
quantize_meshes = true      # on by default
compress_animations = false # off by default
```

`quantize_meshes` snaps normals, tangents, morph deltas and skin weights onto the 16-bit grids the
cooked format stores, on **character** meshes only — the ones with morph targets or more than four
influences. Positions and texture coordinates are never touched, because collision, parity and
tiling all read them exactly. It is most of what makes a character small, and every other mesh is
stored bit for bit as it always was.

`compress_animations` drops the keyframes a clip can be rebuilt from within half a millimetre and
a twentieth of a degree. It is **off** by default and has to be: `ackee parity` compares a
packaged run against a loose-file run byte for byte, and a clip with fewer keys samples to a
slightly different pose. Turn it on when an hour of animation costs more than the half-millimetre
is worth, and expect parity to disagree with the loose files afterwards.

The encoder itself is lossless either way: it writes an attribute in 16 bits only when every value
already sits on the grid, so what goes into a pack comes out of it bit for bit.

## What is not there yet

- **Every blendshape at once on the Downlevel tier.** A WebGL2-class device has no compute pass
  to build the morph tables with, so it applies the shapes in the vertex shader instead — and
  the **eight largest** by absolute weight reach a draw, not all of them. A face at rest drives
  two or three and a talking one rarely more than six, so eight is usually every shape that is
  doing anything, and a face driven harder loses its smallest contributions rather than its
  expression. See [Blendshapes on the Downlevel
  tier](rendering.md#blendshapes-on-the-downlevel-tier).
- **Meshlets and the voxel clipmap for posed characters.** A posed copy never takes the GPU-driven
  meshlet path (see [GPU-driven rendering](gpu-driven.md)), and the voxelizer reads a mesh's
  vertices without its joints, so a skinned character lights a room from its bind pose in
  [dynamic GI](rendering.md).
- **Vertex colours.** `COLOR_0` is imported, exported and cooked; the renderer does not read it
  yet.
- **Generated skinned levels of detail.** A character's LOD list works; producing the lower levels
  from the top one, with the weights and the shapes preserved, is done by the character creator's
  own simplifier (see [The character creator](character-creator.md)) and not by `ackee cook`.
- **Asynchronous character loading.** A character is loaded while the entity spawns, which is what
  keeps replays and screenshots frame-exact. A budgeted background load is not built.
- **A Character tab in the editor.** The content browser knows the file kinds; the creator is a
  headless API for now.
