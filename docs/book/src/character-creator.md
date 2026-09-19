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
| `sizes` | 1024 / 256 / 256 | The skin atlas, the pore map and the iris chart |
| `levels` | `[0.5, 0.2]` | The fraction of the triangles each level below the first keeps |
| `screen_heights` | `[1.0, 0.4, 0.15]` | Where each level starts being used, the first included; one longer than `levels` |
| `micro_tiling` | 52.0 | How many times the pore map repeats across the skin atlas |
| `mass` | 70.0 | What the ragdoll weighs, in kilograms |

`BakeOptions::small()` is the same thing with 64/32/32 maps and one level — a bake a test can
afford.

For a recipe named `Ada`, a default bake writes:

| File | |
|---|---|
| `Ada.glb` | The character: eight meshes (the base's six and the dress's two), one skeleton, the sliders applied, the fifty-two expressions kept |
| `Ada_lod1.glb`, `Ada_lod2.glb` | The lower levels |
| `Ada.lods.ron` | Which level starts at which screen height |
| `Ada.shapes.ron` | Which morph target each ARKit shape is, and which the rig cannot make |
| `Ada.cloth.ron` | Only when an outfit is painted |
| `Ada.retarget.ron` | The humanoid roles its joints play |
| `Ada.rig.ron` | The IK chains, look-at chains and feet |
| `Ada.ragdoll.ron` | Bone shapes, masses, limits and drives |
| `Ada.bob.ackhair` | The groom, re-rooted onto this character's head; one file per groom worn |
| `Ada.Skin.material.ron`, `Ada.Eyes.material.ron`, `Ada.Teeth.material.ron`, `Ada.Tongue.material.ron`, `Ada.Brows.material.ron`, `Ada.Lashes.material.ron` | One per material the base carries |
| `Ada_skin_base_colour.png`, `Ada_skin_occlusion_roughness.png`, `Ada_skin_pores.png`, `Ada_eye.png`, `Ada_brows.png`, `Ada_lashes.png` | The maps, loose beside the character for the material files to name |
| `Ada.creator.ron` | The recipe, so the character can be rebuilt |
| `Ada.character.ron` | The list that names all of the above |
| `LICENSES.md` | What each file is and that it is CC0 |

A character at 1K maps comes to 19.89 MiB across 24 files, the images being most of it — they are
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
