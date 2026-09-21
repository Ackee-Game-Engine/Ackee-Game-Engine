# The character creator

A character starts as a **base** — one skinned model with sliders — and becomes a person through a
**recipe**: eighteen numbers, a skin, an eye colour, a haircut and an outfit. Baking the recipe
writes a self-contained character: a glTF, its levels of detail, a ragdoll, a rig, a retarget
profile, its materials, its maps, its grooms and the `*.character.ron` that names them all.

Two bakes of one recipe are the same bytes, so a baked character is something to commit.

The creator is `crates/ackee_character`, a headless library. There is no editor tab for it yet;
what follows is the API and the file formats, which is all of it.

## The pack

`content/humans` is a content pack: a base, an index, six painted skins, five painted eye maps,
three outfits and four grooms.

```ron
// content/humans/pack.ron
(
    name: "ackee",
    base: "base.humanbase.glb",
    sliders: [
        (name: "gender", label: "Gender", group: Body, region: Whole,
         minimum: -1.0, maximum: 1.0, two_sided: true),
        // ... seventeen more
    ],
    skins: [
        (name: "porcelain", label: "Porcelain", melanin: 0.06, redness: 0.55, roughness: 0.48,
         texture: Some("skins/porcelain.png")),
        // ... five more
    ],
    eyes: [
        (name: "brown", colour: (0.135, 0.07, 0.03), texture: Some("eyes/brown.png")),
        // ... five more
    ],
    grooms: [
        (name: "bob", file: "hair/bob.ackhair", joint: "head", always: false),
        // ... three more hairstyles
    ],
    outfits: [
        (name: "casual", label: "Casual suit", file: "outfits/casual.glb"),
        (name: "dress", label: "Elegant dress", file: "outfits/dress.glb", cloth: [
            (mesh: "skirt", stiffness: 0.85, bending: 0.12, damping: 0.03,
             max_distance: 0.22, self_collision: false, wind: 1.0),
        ]),
        (name: "jacket", label: "Sports jacket", file: "outfits/jacket.glb"),
    ],
    parts: [
        (material: "Brows", template: Masked, base_color: (1.0, 1.0, 1.0, 1.0), roughness: 0.45,
         double_sided: true, alpha_cutoff: 0.06, texture: Some("brows")),
        // ... Eyes, Teeth, Tongue and Lashes
    ],
    credits: [
        "Copyright (C) 2020 Data Collection AB, https://www.datacollection.se",
        // ... the other two the base's own files name
    ],
)
```

A `texture` on a skin or an eye colour is an image inside the pack, used in place of the atlas
those numbers would otherwise have generated. `parts` says how to shade each material the base
carries beside the skin — the eyes, the teeth, the tongue, the brows and the lashes — and
`credits` is whoever the pack's own files credit, which its `LICENSES.md` repeats.

An outfit's `cloth` is a list, one entry per piece of the garment that simulates. Only the dress
has one, and it names the `skirt` piece rather than the whole dress.

**No groom in this pack is `always: true`.** Brows and lashes are geometry on the base — alpha-cut
card sheets fitted through their own proxy files — rather than strand grooms, so nothing is worn
whatever the recipe says. The field stays because a pack that grooms its brows can still set it.

The three outfits are MakeHuman garments fitted through their `.mhclo`: `casual` is
`female_casualsuit01`, `dress` is `female_elegantsuit01` and `jacket` is `female_sportsuit01`. The
dress is cut at the hip into a skinned `dress` piece and a simulated `skirt` piece of 256 vertices
and 252 particles. The names `casual`, `dress` and `jacket`, and the piece names `dress` and
`skirt`, are the ones they always were.

### Where the pack comes from

`content/humans` is a **processed subset of MakeHuman's CC0 asset library**, built by
`crates/ackee_engine/examples/make_human_assets`. The library itself is not committed:
`scripts/fetch-makehuman.ps1` (or `scripts/fetch-makehuman.sh`) unpacks it into
`target/makehuman-src/` — MakeHuman's system asset pack, the `skins01`, `faceunits01`,
`eyebrows01` and `eyelashes01` community packs, and MPFB's `src/mpfb/data/` directory by sparse
clone. The scripts are run by hand: nothing in the build, the tests or CI downloads anything.

Everything used was explicitly released as CC0, which is what `content/humans/LICENSES.md` says,
file by file. MakeHuman's application code is AGPL-3.0 and MPFB's is GPL, and **none of either was
read or ported**: `crates/ackee_character/src/makehuman/` implements six file formats — Wavefront
OBJ with groups, `.target` and `.target.gz`, `.mhclo`, `.mhmat`, and the rig and skin-weight
JSON — from the data files themselves and from the published description of each.

Rebuilding the pack is two commands, the first of them once:

```sh
scripts/fetch-makehuman.ps1   # or scripts/fetch-makehuman.sh
cargo run --release -p ackee_engine --example make_human_assets
```

It prints the base's vertex, triangle, joint, primitive and morph-target counts, each groom's
strands, each outfit's pieces and vertices and how much of the body it hides, then every file it
wrote with its size, and asserts the whole pack stays inside 48 MiB — it is committed, so it has
to stay small. It then bakes one sample character as a check that it can be, and writes nothing.
The pack as committed is 39.36 MiB: 30 of that is the six 2048² skins and 3.4 the five 1024² eye
charts.

With no library on the disk the generator falls back to the base `ackee_character` builds out of
arithmetic: a figure whose surface, skin, eyes, clothes and hair are all computed, which needs
nothing downloaded and is what the crate's own tests use. That fallback writes a different and
much smaller pack, so the generator says which of the two it is doing, loudly.

## The base

A base is a `.glb`. It opens in any viewer, and its morph targets are exactly two kinds of thing:

- **sliders**, named `body.<name>+` / `body.<name>-` and `face.<name>+` / `face.<name>-`;
- **expressions**, named by the fifty-two ARKit shapes.

A target whose name is neither is refused when the base is read, because a creator that silently
ignored a shape would bake a character missing it.

The shipped base is MakeHuman's hm08 mesh: 20,421 vertices and 35,944 triangles in six primitives
— `Body`, `Eyes`, `Teeth`, `Tongue`, `Brows` and `Lashes` — on 163 joints, 1.659 m tall, with 88
morph targets, which is eighteen sliders as thirty-six targets and the fifty-two ARKit
expressions. MakeHuman's own naming survives on the skeleton (`root`, `spine01`–`spine05`,
`neck01`–`neck03`, `head`, `jaw`, `eye.L`, `clavicle.L`, `upperarm01.L`, `wrist.L`,
`upperleg01.L`, `foot.L`, `finger2-1.L` and the rest), and all fifty-five humanoid roles resolve
on it.

A slider is a **displacement field**: a function from a point in the figure's space to the metres
that point moves, never a scale on a joint. Two things follow. Vertices that share a position get
the same displacement, so the seams between the body, the head and an outfit stay shut. And a
shape can be evaluated on a mesh it was not authored on, which is how outfits and grooms follow
the body.

A slider with no `-` target applies its `+` target at a negative weight, which is exactly the
opposite shape. Every slider of the shipped base has one, because MakeHuman has a real shape in
both directions: being thin is not being heavy backwards, and a short figure is not a tall one
run in reverse either.

The eighteen sliders of the shipped base, each from −1 to 1:

| Panel | Sliders |
|---|---|
| Body | `gender`, `age`, `height`, `weight`, `muscle`, `shoulderWidth`, `hipWidth`, `legLength`, `headSize` |
| Face | `jawWidth`, `chinLength`, `noseLength`, `noseWidth`, `eyeSize`, `eyeSpacing`, `lipFullness`, `cheekbones`, `browHeight` |

`gender` and `age` are the two the older sixteen did not have: `gender` runs the whole figure from
MakeHuman's female shape to its male one, and `age` from a child's proportions to an old person's.
The other sixteen keep their names exactly, so a recipe written against the earlier pack still
loads.

Five of them — `gender`, `age`, `height`, `weight` and `muscle` — are **macro** sliders, and they
are built differently from the rest. MakeHuman states a macro as the whole figure at one corner of
its space rather than as a displacement, so the base is baked at MakeHuman's own default human
(every factor at a half, the three ethnicities at a third each) and each macro target is the
figure at that slider's corner minus that neutral figure. That is exact for one slider at a time
and approximate for two at once, which `crates/ackee_character/src/makehuman/build.rs` sets out in
full. The face sliders are MakeHuman's detail targets, which are additive displacement fields
already and carry across unchanged.

Each slider names a **region** — face, body or whole — and its shape is multiplied by that
region's weight (a smoothstep across a band from the neck to the jaw) **before it is stored**.
That is the one liberty the base takes with the plan, and it is worth taking: the target in the
file is then the shape the slider actually applies, so the base is correct in any viewer, and
`face.headSize+` does not store a displacement over the whole body that would be multiplied away
a moment later.

Eight of the fifty-two expressions are named and empty on the shipped base: the four `eyeLook*`
pairs, because the eyes turn on their own joints and a shape duplicating that would fight it.
`tongueOut` has a shape, because the base has a tongue. All fifty-two names exist, so a
performance addresses them all.

## A recipe

A `*.creator.ron` is not a character — it is the instructions for one. Keeping the two apart is
what lets a character be rebuilt when the base improves, and what makes a saved character a few
hundred bytes rather than several megabytes.

```ron
// Ada.creator.ron
(
    name: "Ada",
    sliders: {
        "height": 0.4,
        "weight": -0.3,
        "jawWidth": 0.6,
    },
    skin: (preset: "olive", roughness: Some(0.52)),
    eyes: (colour: "green"),
    hair: Some((groom: "bob", root: Some((0.05, 0.03, 0.02)), tip: Some((0.14, 0.09, 0.05)))),
    outfits: ["dress"],
)
```

| Field | |
|---|---|
| `name` | What the character is called. It names its files, so it is not decoration |
| `base` | The base to morph from; the pack's own if left out |
| `sliders` | Slider values by name. A slider not mentioned is at zero |
| `skin` | A preset name, with optional `melanin`, `redness` and `roughness` overriding it |
| `eyes` | A colour name, with an optional linear-RGB `tint` in its place |
| `hair` | The groom on the head, with optional root and tip colours. Brows and lashes are part of the base mesh and are not chosen here |
| `outfits` | Outfits of the pack, worn together, in the order listed |

**Nothing is clamped.** A slider outside its range, a groom the pack does not have, a skin preset
spelled wrong: each is an error naming the thing that is wrong and what is wrong with it, rather
than a character that quietly is not the one that was asked for.

```rust
use ackee_character::{CharacterRecipe, HumanPack};

let pack = HumanPack::load(Path::new("content/humans"))?;
let recipe = CharacterRecipe::parse(&std::fs::read_to_string(path)?, path)?;
pack.validate(&recipe)?;
```

## Baking

```rust
use ackee_character::{BakeOptions, bake};

let baked = bake(&pack.base, &recipe, &pack, &BakeOptions::default())?;
let written = baked.write(Path::new("assets/characters"))?;
```

`BakeOptions` decides the maps and the levels:

| Field | Default | |
|---|---|---|
| `sizes` | 1024 / 512 / 256 | The skin atlas, the pore map and the iris chart |
| `levels` | `[0.5, 0.2]` | The fraction of the triangles each level below the first keeps |
| `screen_heights` | `[1.0, 0.4, 0.15]` | Where each level starts being used, the first included; one longer than `levels` |
| `micro_tiling` | 52.0 | How many times the pore map repeats across the skin atlas |
| `head_map` | 2048 | The head's own texture sheet, in texels; 0 leaves the head on the body's atlas |
| `mass` | 70.0 | What the ragdoll weighs, in kilograms |

`BakeOptions::small()` is the same thing with 64/32/32 maps, a 64-texel head sheet and one
level — a bake a test can afford. The head sheet is small rather than off, because the split is
part of what a bake is now and a test that skipped it would be testing a character nobody ships.

For a recipe named `Ada`, a default bake writes:

| File | |
|---|---|
| `Ada.glb` | The character: nine meshes (the base's six, the head cut off the first of them, and the dress's two), one skeleton, the sliders applied, the fifty-two expressions kept |
| `Ada_lod1.glb`, `Ada_lod2.glb` | The lower levels |
| `Ada.lods.ron` | Which level starts at which screen height |
| `Ada.shapes.ron` | Which morph target each ARKit shape is, and which the rig cannot make |
| `Ada.cloth.ron` | Only when an outfit is painted |
| `Ada.retarget.ron` | The humanoid roles its joints play |
| `Ada.rig.ron` | The IK chains, look-at chains and feet |
| `Ada.ragdoll.ron` | Bone shapes, masses, limits and drives |
| `Ada.bob.ackhair` | The groom, re-rooted onto this character's head; one file per groom worn |
| `Ada.Skin.material.ron`, `Ada.Head.material.ron`, `Ada.Eyes.material.ron`, `Ada.Teeth.material.ron`, `Ada.Tongue.material.ron`, `Ada.Brows.material.ron`, `Ada.Lashes.material.ron` | One per material the character carries, the head's included |
| `Ada_skin_base_colour.png`, `Ada_skin_occlusion_roughness.png`, `Ada_skin_pores.png`, `Ada_eye.png`, `Ada_brows.png`, `Ada_lashes.png` | The body's maps, loose beside the character for the material files to name |
| `Ada_head_base_colour.png`, `Ada_head_normal.png`, `Ada_head_occlusion.png`, `Ada_head_regions.png` | The head's own set: the body atlas resampled through the head's charts, and three maps derived from it |
| `Ada.creator.ron` | The recipe, so the character can be rebuilt |
| `Ada.character.ron` | The list that names all of the above |
| `LICENSES.md` | What each file is and that it is CC0 |

A character at 1K maps comes to 24.3 MiB across 28 files, the images being most of it — they are
embedded in the `.glb` and written loose beside it, the loose copies being what the material files
point at.

The `*.creator.ron` is deliberately **not** one of the character's references, so `ackee cook`
leaves it out of the pack: it is what the character was made from rather than part of one, and
requiring it would make a baked character impossible to ship without its source.

### What happens inside

Four steps, and the order is the whole of it.

1. **The surface moves.** Each primitive's rest positions become the base's plus every slider's
   target at its value.
2. **The joints follow.** A joint moves by the mean displacement of the vertices bound to it,
   weighted by how much each one is bound. Nothing else would do: a skeleton left where it was
   would put the knee of a short character halfway down its shin, and the generated ragdoll and
   rig would both inherit that.
3. **The feet go back on the ground**, by lifting the whole character until its lowest vertex sits
   on y = 0.
4. **The rest pose becomes the identity again**, with each joint's rest translation recomputed in
   its parent's new space and the inverse bind matrices inverted from the new globals — so the
   skinning palette at rest is the identity and the baked glTF is a character in its own right
   rather than one that needs the base to make sense.

Outfits are fitted by **proxy**: each cloth vertex was tied, when the outfit was authored, to the
three nearest vertices of the base body, and fitting is the same weighted sum twice over — the
vertex moves by its proxies' displacement, and its skin weights are its proxies' weights merged,
sorted heaviest first, truncated to eight and renormalised. Nothing about an outfit knows which
sliders exist, so a slider added tomorrow fits every outfit written today.

Poke-through is measured rather than remembered: a body vertex with cloth within three centimetres
is marked hidden, the list is eroded twice from its own edge, and the bake drops the body
triangles whose three corners are all hidden. The vertices stay where they are, because the morph
targets and the levels of detail are indexed by them.

Grooms move **rigidly by the displacement of their root**. Moving each point by its own nearest
vertex would stretch a ponytail towards whatever part of the head happened to be closest to its
tip; moving the whole strand by its root keeps the cut.

Skin and eyes are painted where the pack paints them and generated where it does not. A skin
preset or an eye colour may name a texture — this pack paints all six skins at 2048² and five eye
maps for its six colours, amber and hazel sharing MakeHuman's light brown, which is the one it
does not paint — and the bake writes that image in place of the atlas it would otherwise have
generated. Where there is no texture, the three numbers (melanin, redness, roughness) and the iris
colour generate a base colour atlas and an iris chart instead, which is how a skin tone moved off
its preset still has a map. The occlusion-and-roughness map (occlusion in red, roughness in
green), the tiling pore normal map, and the brow and lash sheets the base carries are written
either way. The eye image is both the sclera and the iris the `Eye` template wants.

**The eye chart is the eyeball seen face on**, with the pupil in the middle of the image and the
back of the ball spread around the rim, and it is drawn that way because the `Eye` template
measures the iris as a *circle*: `iris_radius` is one number compared against
`length(uv - iris_centre)`. A longitude-and-latitude chart covers twice as much of the ball per
unit of `u` as it does per unit of `v`, so that circle is an ellipse on the eyeball, and the mask
meant to be the iris swallows the white. Three numbers come out of measuring MakeHuman's painting
rather than its layout -- where the pupil is, how wide it is and where the iris ends -- so the
chart is calibrated to the iris somebody painted and `texture_pupil` is the pupil they painted.
The chart is drawn about the normal of the cornea's own rim, which is the one thing in the mesh
that says which way that eye looks.

**The lids are baked part way open.** MakeHuman's neutral face has the upper lid sitting on the
pupil -- eleven degrees of the eyeball, measured from the optical axis to the highest point a lid
leaves showing -- so the base applies 0.6 of its own `eyeWide` shapes to the neutral and leaves the
fifty-two alone. Every expression is a delta from wherever the neutral is, so a blink still shuts
and a brow raise still raises.

### The head

MakeHuman's atlas is one chart for a whole body, and a body is mostly not a face. hm08 gives the
head island about a quarter of the sheet and the front of the face about a tenth of it, so a 2048
skin holds a face six hundred texels across — and a portrait lens puts that face across most of a
1080-line frame. Nothing in the shading fixes that; the texels are not there.

So the bake **cuts the head off the body** (`ackee_character::head`) and gives it a primitive, a
material and a texture set of its own.

* **The cut** runs round the narrowest horizontal section of the neck, measured on the mesh rather
  than assumed. Each triangle goes to one side whole, so the cut follows edges that already exist,
  and a vertex both sides use is duplicated with the same position, normal, tangent, joints,
  weights and morph deltas. Only the texture coordinate differs, which is the one thing that has
  to. `head.rs`'s own tests hold it to that.
* **The charts** are the head's UV islands, found by walking its triangles, repacked to fill the
  sheet at one common scale — one scale rather than a per-island fit, because the pore map is
  tiled by a single number and an island magnified twice as much as its neighbour would wear pores
  half the size. For hm08 the scale comes out at about 1.5, so a 2048 head sheet carries the face
  at about two and a quarter times the texels the body atlas gave it.
* **The maps** are resampled out of the body's atlas through those charts (Catmull-Rom, which is a
  magnification and adds no detail on its own) and then sharpened by what the magnification cost,
  with a fine generated grain above the source's own Nyquist. Beside the base colour go three
  **derived** maps: a tangent-space normal and a cavity, both taken from the high-frequency
  luminance of that same base colour, and a region mask rasterised from the mesh.
* **Derived is derived.** A normal map taken from a photograph's luminance is an inference about
  what the photograph's shading implies, not a measurement of a face. It is used because it is the
  only high-frequency information the CC0 library actually holds, and at a little over half
  strength beside a generated pore map it puts detail where a face has it rather than uniformly
  over it.
* **The region mask** is measured off the shapes rather than guessed off the atlas: `mouthPucker`
  moves the lips and nothing else, `noseSneer*` moves the nose, `eyeBlink*` moves the lids, so the
  support of those targets gives regions that follow the mesh through every slider the creator
  has. The four channels are lips, T-zone, cheeks and under-eye, and `SkinDesc::region_roughness`
  turns each into a multiplier: a lip is wet and smooth, a T-zone is oily, a cheek is whatever the
  painting painted.
* **The scalp is darkened** towards the hair standing on it, along `hair::scalp_coverage`'s own
  hairline, so the darkening and the strands are one hairline rather than two drawings of one.
* **The body's atlas is then halved.** With the head on a sheet of its own the body is carrying a
  face nothing samples — read once at bake time and never at run time — so the character ships the
  body's half of a body atlas at half the size.

The head is also **subdivided once, at the first level of detail only**. What a face shows at
portrait distance that a body at walking distance does not is its own silhouette: a jaw line, an
ear and the outline of a cheek are a chain of straight segments at hm08's density and read as
facets however the shading is smoothed, because an outline is geometry and no normal map fixes an
outline. It is Loop and not Catmull-Clark because the mesh that reaches the bake is triangles —
hm08 is quads and the importer fans them, which is the only place the quads still existed.

Everything goes through the **same stencils**: positions, normals, tangents and every morph
target's deltas, which is what makes subdivision commute with morphing. A shape applied to the
subdivided head and the same shape applied first and then subdivided are the same mesh, because
both are the same linear map; a test holds them to it. Texture coordinates and skin weights are
*not* smoothed — a chart is a piecewise-linear map that refining must refine rather than reshape,
and a weight that drifted would have to be renormalised and stop being linear. Boundaries are
refined and not smoothed: the cut at the neck is a boundary and the body on the other side of it
is not subdivided, so boundary vertices stay where they are and a boundary edge's new vertex is
its midpoint, which lies on the straight edge the body still has.

What it costs, for Ada: the head goes from 3,825 vertices and 7,222 triangles to 14,867 and
28,888, and the subdivided targets are re-sparsified at a quarter of a millimetre — a quarter of a
texel of the head sheet at the distance the sheet was sized for. The levels below keep the coarse
mesh through the simplifier described next: they are chosen by screen height, and a head two
hundred pixels tall has no silhouette to lose.

### Cloth

A garment in the pack is a mesh and a colour, which is why a shirt used to read as a white shape.
`ackee_character::weave` generates a plain weave — warp over weft in the alternation a loom makes,
with fibre along each thread — as a tiling normal and a tiling occlusion-roughness, and the bake
hangs both on every outfit's material through the second UV set along with Phase 19's
`KHR_materials_sheen`. The sheen is most of what separates cloth from paper: light that grazes a
weave is scattered forward by the fibre standing off it, so a shirt has a bright rim along every
fold that its diffuse cannot account for.

The thread pitch is chosen to be **resolvable, not true**. A shirting weave is nearer half a
millimetre than two, and at half a millimetre the map is far below a pixel by the time a shirt is
in frame — which is how a normal map becomes a moiré rather than a fabric.

### What an outfit hides

A body vertex under an opaque garment is dropped, or the skin pokes through the cloth. Which
vertices those are is **measured outwards**: a ray along the vertex's own normal, three
centimetres long, and the vertex is covered when that ray meets the cloth. That is the question a
garment actually answers — is there cloth between this patch of skin and whoever is looking at it.
Asking instead whether *any* cloth vertex was within three centimetres, which is what this did
first, hid the throat above an open collar — whose nearest cloth is the collar's own rim a
centimetre below it — and the bake then deleted the chest the opening exists to show.

The lower levels come from a simplifier of the creator's own, not the engine's. The virtual
geometry simplifier is free to put the survivor of an edge collapse at the midpoint of the edge,
which is right for what it is for and wrong here: **there is no sensible midpoint of two sets of
eight bone weights, and a morph target's delta at an invented vertex would have to be invented
too.** So this one collapses one vertex *onto* the other. Every surviving vertex is one of the
originals, at its original position, so texture coordinates, both sets of joints and weights,
vertex colours, the cloth paint and every one of the fifty-two shapes carry over by index and are
never interpolated. The price is a level a little coarser for the same triangle count than a
simplifier free to move vertices would manage.

### Byte-identical

Nothing on the path from a recipe to these bytes reads the clock, draws from a random source,
starts a thread or iterates a hash map, and every sum of floats happens in a fixed order: sorted
maps throughout, grooms and cloth regions sorted by name, collapse candidates sorted by
`(cost, a, b)`, bindings breaking ties on index, normals summed through a sorted map because
adding floats in a hash map's order would make them depend on where the allocator put things. The
PNGs are written with the same encoder and settings the glTF exporter embeds its copies with, so a
map written beside a character and the copy inside its `.glb` are the same bytes.

Two bakes of one recipe are therefore identical, on any machine and at any thread count. That is
what makes committing a baked character reasonable, and it is what the crate's own tests hold it
to.

## Using a baked character

It is an ordinary character from here on:

```ron
(
    name: Some("Ada"),
    transform: (translation: (0.0, 0.0, -3.0)),
    character: Some((asset: "characters/Ada.character.ron", foot_placement: true)),
),
```

and the ordinary character API drives it:

```rust
// Rust
let me = ctx.entity();
ctx.set_face_weight(me, "mouthSmileLeft", 0.6);
ctx.play_face_performance(me, "voice/line042.facecap.ron", false);
```

```cpp
// C++
const ackee::Entity me = entity();
set_face_weight(me, "mouthSmileLeft", 0.6f);
play_face_performance(me, "voice/line042.facecap.ron", false);
```

**The sliders do not survive the bake.** They have been spent: the surface has moved, the joints
have followed, and the baked character's morph targets are the fifty-two expressions and nothing
else. A body shape is changed by editing the recipe and baking again, not at run time. What
survives is everything a face needs — see [Characters](characters.md#morph-weights) and
[Faces and capture](faces-and-capture.md).

Everything the bake wrote is named by the `*.character.ron`, so `ackee import` on it reports on
every model it names, and `ackee cook` packs the lot.

## Bringing your own base

The shipped pack is one base, and a base somebody already has is another. Blender Studio's human
base meshes are CC0, so is MakeHuman's target library laid out by hand, and either makes a fine
base for the creator. **Those files are not in this repository.** Fetch them yourself and point
`ackee_character::makehuman_import` at them with a `*.humanbase.ron` table:

```ron
// mh.humanbase.ron
(
    obj: "base.obj",
    scale: 0.1,
    up_axis: Y,
    targets: "targets",
    sliders: {
        "macrodetails/universal-stature-tall.target": "body.height+",
        "macrodetails/universal-stature-short.target": "body.height-",
    },
    expressions: { "expression/smile01.target": "smile" },
    arkit: { "mouthSmileLeft": { "smile": 0.7 } },
    rig_from_generated_base: true,
)
```

| Field | | |
|---|---|---|
| `obj` | `"base.obj"` | The mesh, a Wavefront OBJ |
| `scale` | `1.0` | MakeHuman's decimetres become metres at `0.1` |
| `up_axis` | `Y` | `Y` is glTF's and this engine's; `Z` is Blender's and MakeHuman's, and rotates `(x, y, z)` to `(x, z, -y)` |
| `targets` | `"targets"` | The directory of `.target` files |
| `sliders` | — | Target file to slider target name |
| `expressions` | — | Target file to one of the base's own expression names |
| `arkit` | — | ARKit shape to a weighted sum of those expressions |
| `rig_from_generated_base` | `true` | Transfer the generated base's skeleton and skin weights onto the imported mesh |

An OBJ carries no rig at all, which is what the last field is for: without it the base comes back
unskinned and a character baked from it is a shape with no animation. The transfer goes through
the same proxy binding an outfit is fitted with.

```rust
let base = ackee_character::makehuman_import::import(Path::new("mh.humanbase.ron"), "mh")?;
```

Two formats are implemented on this path and nothing else. Wavefront OBJ is a published format
older than most of us; a `.target` is one `<vertex index> <dx> <dy> <dz>` per line with `#`
comments, which this module implements from that sentence. Vertices are deliberately **not** split
by texture coordinate, because a `.target` addresses the OBJ's vertex numbers and splitting them
would put the deltas on the wrong vertices.

**MakeHuman's application code is AGPL-3.0 and MPFB's is GPL. None of it was read and none of it
was ported.** Community-made clothes and hair outside the packs that were released as CC0 are
licensed one by one and are never assumed to be free, which is why `content/humans` is built from
those packs and nothing else. Whatever you fetch, list it and its licence in a `LICENSES.md`
beside it — `ackee import` warns when a model is not in one.

## What is not there yet

- **A Character tab in the editor.** The content browser knows a `*.creator.ron` and a
  `*.humanbase.glb` when it sees one; editing a recipe with sliders and a live preview is not
  built, and the API above is what there is.
- **Wrinkle maps and region masks are not generated.** The `Skin` template takes them (see
  [3D rendering](rendering.md#skin-eyes-and-teeth)); the bake writes a base colour, an
  occlusion-and-roughness map, a pore normal and an iris, and a material that wants the other two
  names files of its own.
- **One base, one body type.** The shipped pack is a single 1.659 m figure with eighteen sliders.
  Bringing a richer base is the import path above.
