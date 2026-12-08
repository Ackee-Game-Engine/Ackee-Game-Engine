# Hair and cloth

Hair and cloth are the two things on a character that the skeleton does not place. A groom hangs
off a joint and swings; a garment is pinned to the skin and swings away from it. They are authored
differently, they are shaded differently, and everything else about them — where they are hosted,
what they collide with, who steps them, what a report can say about them — is the same, which is
why they share a chapter.

[Rendering](rendering.md#hair) is where the shading and the compute passes are described.
This is the authoring and the runtime: what to put in Blender, what to put in a character file or
a scene, and what the engine does with it every fixed tick.

## Authoring in Blender

The [add-on](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/tree/main/tools/blender)
(`tools/blender/ackee_character.py`) writes the `.glb` and its side-cars from one export. It is
GPL-3.0-or-later and lives outside the engine's build; nothing depends on it, and
[the side-car reference](reference/character-sidecars.md) is the specification a file has to match
whatever wrote it.

**A groom** is a hair object in the scene: a Blender **hair curves** object, or a mesh with a
legacy **hair particle system**. Every curve, or every particle's hair keys, becomes one *guide*
strand. Child strands are **not** exported — they are generated at load from `children`, `clump`
and `frizz`, by integer arithmetic on the strand index, so two loads grow the same hair. Shipping
them would be a hundred times the file for something that is a function of it.

The groom's parameters are custom properties on the hair object, and each falls back to the
default in the reference's table:

| Property | Default | What it does |
| --- | --- | --- |
| `ackee_hair_root_width` | 0.00008 m | The fibre's width at the scalp; it tapers to the tip's. |
| `ackee_hair_tip_width` | 0.00002 m | |
| `ackee_hair_clump` | 0.4 | How tightly children follow their guide. |
| `ackee_hair_frizz` | 0.1 | How far they wander off it. |
| `ackee_hair_children` | 16 | Children grown per guide at load. |
| `ackee_hair_root_colour` | 0.09 0.05 0.03 | Linear RGB. The American spelling is accepted. |
| `ackee_hair_tip_colour` | 0.20 0.12 0.07 | |

Each groom is written as its own `<stem>.<Name>.ackhair` beside the `.glb`, in the character's
space — the armature object's local space, +Y up, metres. Not in the joint's: a bob is a cap of
points at head height about the armature's origin, and what carries such a point to the posed scalp
is the head joint's *skinning* matrix (its transform times its inverse bind), which is an entry of
the palette the skin is already drawn with. Groom the hair where the body is and the engine roots
it; move the points to the joint's origin and it will sit a head's height too high.

**Cloth paint** is a **vertex group** on the garment mesh, named `cloth` by default (the export
panel's *Cloth Group* changes it). The add-on writes its weights into the `_CLOTH` point attribute,
which the glTF exporter carries as a mesh primitive attribute because its name begins with an
underscore. The weight is how far a vertex may leave the skin:

- **0.0** — pinned. The vertex is exactly where skinning puts it, every tick, for nothing.
- **1.0** — fully simulated, on a leash of `max_distance` metres.
- **Between** — the leash is that fraction of `max_distance`.

Paint a **band** rather than a step. A collar pinned at 0 against a hem at 1 with no gradient
between them is a garment that creases along one row of vertices; a few centimetres of ramp costs
nothing and reads as a seam rather than as a fault.

The garment's parameters are custom properties on the *mesh object*, and are written into
`<stem>.cloth.ron`: `ackee_cloth_stiffness`, `_bending`, `_damping`, `_max_distance`,
`_self_collision`, `_wind`.

A mesh without the attribute does not simulate whatever the side-car says, and a mesh with the
attribute but no entry in the side-car simulates on the defaults. The attribute is what turns
simulation on.

## The side-cars

A `.ackhair` is a binary groom; a `.cloth.ron` is a list of the meshes that simulate and how:

```ron
(
    regions: [
        (mesh: "skirt", stiffness: 0.85, bending: 0.12, damping: 0.03, max_distance: 0.22, self_collision: false, wind: 1.0),
    ],
)
```

`mesh` is the **glTF mesh name** — in Blender terms the mesh *data* name, not the object name.
The [reference](reference/character-sidecars.md) has the full table and the units; the one field
that is not what it looks like is `damping`, which counts velocity **lost per step** where the
solvers count velocity **kept per second**. The engine converts with the world's own fixed rate as
the exponent, so at the usual 60 Hz `damping: 0.02` becomes `0.98^60 ≈ 0.298` kept a second, and a
game running its fixed step faster or slower loses the same fraction each of its own ticks.

## On a character

A character names its grooms and its cloth side-cars in its `*.character.ron`:

```ron
(
    model: "Ada.glb",
    ragdoll: Some("Ada.ragdoll.ron"),
    hair: [
        (groom: "Ada.bob.ackhair", joint: "head", simulate: Some(true)),
    ],
    cloth: ["Ada.cloth.ron"],
)
```

`hair` is a list of grooms, each on a joint of the character's skeleton. `cloth` is a list of
*files*, because the regions inside them name meshes of the model and the model is already named.

**One garment an entity.** A character whose model has several painted meshes simulates the
**first** of them and draws the rest skinned, and says so once in the log. The order is the one the
character named its side-cars in and each side-car named its regions in, followed by any painted
mesh no region mentioned, in the model's own primitive order. This is a limit of the renderer's
component rather than of the engine: `ClothRenderer` carries one `part`, and a child entity cannot
carry a second garment because `part` indexes the *drawing* entity's model and a child draws
nothing. [ADR 0043](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0043-skin-eyes-hair-and-cloth.md)
has what would have to change.

Hair has no such limit: each groom rides a child entity of its own, with no name and no scene
identity, so a person wears as many as they like.

## On an entity

Hair and cloth that belong to no person go on an entity of their own. A wig on a stand, a horse's
mane:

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

A flag, a curtain, a banner:

```ron
(
    name: Some("Banner"),
    transform: (translation: (0.0, 4.0, -12.0)),
    mesh: Some(Gltf("props/banner.glb")),
    cloth: Some((
        part: Some(1),
        blend: 1.0,
        params: (
            stiffness: 0.7,
            bending: 0.05,
            max_distance: 2.0,
            damping: 0.4,
            wind: 2.0,
            substeps: 2,
            iterations: 6,
            self_collision: false,
            teleport_distance: 0.5,
        ),
    )),
),
```

`part` says which primitive of the model is the cloth: leave it out for the entity's own mesh (the
model's first primitive), and `Some(i)` is the `i`th primitive after it. `simulate: false` draws
the garment skinned, and `blend` fades the simulation out — 0 is exactly the skinned mesh, byte for
byte, and costs nothing.

`params` is whole or not at all: whatever it does not set takes the renderer's own default, and
[Rendering](rendering.md#cloth) has the table of what each one does. A free-standing flag wants a
large `max_distance` — the leash is measured from where *skinning* has the vertex, and a flag's
skinning is its entity's transform, so a small leash is a flag glued to its pole.

An entity's `cloth:` block wins over a character's side-car on the same entity, and warns that it
did.

## Modes and determinism

Both simulations exist twice: in the renderer, as a compute pass, and in `ackee_anim::xpbd`, on the
CPU. They take the same numbers and the same capsules and end up in the same place; what differs is
who pays for them and what can be said about the result.

```ron
environment: (hair: Cpu, cloth: Cpu),
```

| Mode | What it means |
| --- | --- |
| `Auto` | The renderer's compute pass where there is one; the CPU headless, on a WebGL2-class device, and in a player built for deterministic physics. The default, and what every scene written before this had. |
| `Gpu` | The renderer's, wherever the device can. It falls back to the CPU where it cannot, because the alternative is hair and cloth that do not move. |
| `Cpu` | `ackee_anim::xpbd`, on the fixed step, hashed into the simulation report. |

The two fields are separate because the two costs are: a scene may want the hair it can hash and
the cape the GPU gives away, or the other way round. A groom and a garment decide which simulation
moves them when they spawn and never change their minds, so a mode set after the scene has loaded
does nothing until the next load.

**The CPU path repeats bit for bit.** Both systems run in `FixedUpdate`, walk their entities in a
stable order, read the fixed step and nothing else, and touch no clock, camera or thread count.
`ACKEE_THREADS=1` and the default produce the same report, and the report carries a hash per groom
and per garment:

```json
"hair": { "Ada/Ada.bob": … },
"cloth": { "Ada/skirt": … }
```

A character's hair is the character's name and the groom file's stem; its cloth is the character's
name and the *mesh* name. Cloth or hair a scene put on an entity of its own is that entity's name.
Each map is left out of the report entirely when it is empty, so a game with neither writes exactly
the bytes it always did.

Nothing the compute pass steps is in the report. It lives on a GPU and there is nothing to hash,
which is exactly why a run that wants to be compared asks for `Cpu`.

## Wind

Wind is weather, so it is one vector for the world rather than a setting per garment. A scene can
start it blowing:

```ron
environment: (wind: Some((3.0, 0.0, -1.5))),
```

in metres a second, in world space. That initialises the engine's `Wind` resource when the scene
loads and is not read again, so everything after that moves the weather itself. From gameplay, in
either language (ABI 1.14):

```rust
// Rust, in a component
ctx.set_wind(Vec3::new(12.0, 0.0, 0.0));
let blowing = ctx.wind();
```

```cpp
// C++, in a component
set_wind({12.0f, 0.0f, 0.0f});
const ackee::Vec3 blowing = wind();
```

and from engine code, which is the same resource:

```rust
// Rust, in a system
ackee_engine::simulation::set_wind(world, Vec3::new(12.0, 0.0, 0.0));
```

Neither call takes an entity, because this is the world's wind: it takes effect on the next fixed
tick, everywhere at once, and a vector that is not finite is refused rather than handed to every
particle in the world.

A scene that says nothing about wind leaves whatever is already blowing, which is how a storm
survives a load into the next level.

### Wind zones

A world is not one wind, though. A `wind_zone` section puts a patch of local wind on an entity —
a fan, a vent, an alley, the calm behind a barn — so that the draught is placed, turned and moved
the way everything else in a scene is:

```ron
(
    name: Some("Vent"),
    transform: (translation: (4.0, 0.0, -2.0), rotation: (0.0, 90.0, 0.0)),
    wind_zone: Some((
        shape: Box,               // or Sphere
        size: (1.0, 2.0, 4.0),    // half-extents, metres, local (a Box)
        radius: 3.0,              // metres (a Sphere)
        wind: (0.0, 0.0, -14.0),  // metres a second, in the entity's own frame
        falloff: 0.5,             // metres of blend at the edge
        additive: false,          // true adds to the wind already blowing
    )),
)
```

The wind is written in the entity's **local** frame and turned into the world by the entity's
rotation, so a vent that blows along its own −Z goes on blowing along its own −Z however the level
is laid out; the extents are local too, so an entity's scale scales its zone. A zone's weight is 1
well inside it, falls to 0 across `falloff` metres of its edge and is 0 outside.

`ackee_engine::wind::wind_at(world, position)` is the answer at a point, and it is the global wind
blended with the zones that reach it:

1. every **replacing** zone (`additive: false`) containing the point competes and the **strongest
   weight wins** — two overlapping shelters are still one shelter, not two — and the global wind is
   mixed towards the winner's wind by that weight;
2. every **additive** zone then adds its own wind scaled by its weight, which is what a fan in a
   gale does.

Ties go to the lower entity and the zones are kept in entity order, so the answer never depends on
which order a query happened to walk the world in.

The `wind field` system rebuilds a `WindField` snapshot once a fixed tick, after `weather` and
before the hair and the cloth, holding the global wind and every zone's placement; sampling it is
arithmetic with no world access, which is what lets the particle walk ask what the wind is where
each emitter stands. **Hair and cloth sample it once per groom and per garment**, at the root,
not per particle: a head of hair is tens of centimetres across and a cape is a metre, and a wind
gradient inside a hairstyle is a cost with nothing to show for it.

What a groom or a garment does with it is theirs: `physics: (wind: ...)` on a groom and
`params.wind` on cloth scale the world's, and zero ignores it. A strand is dragged towards the
wind's own speed, because a fibre has no face to catch it with; a cloth triangle is pushed by how
squarely it faces the wind. Both wobble on a small deterministic gust drawn from `seed`, so a flag
does not hang still in a perfectly even breeze. A groom's seed is the engine's to pick and is a
hash of the wearer's scene id — its name, where a scene gave it no id — and the groom's own path,
never of anything the run decides: a crowd wearing one bob gusts thirty different ways, and the
same scene twice gusts the same way.

## What they collide with

The character's ragdoll — its `*.ragdoll.ron`, or the one the skeleton suggests when it names none
— is posed each tick and its bones become capsules. Neither simulation goes near the physics world:
a capsule is the bone's own shape multiplied by the joint's model-space transform, which costs a
matrix a bone.

- **Hair** takes six: the head, the neck, the chest, the spine and both upper arms. A hand is not
  something a strand reaches.
- **Cloth** takes twelve: the hips, the spine, the chest, both upper and lower legs, both upper and
  lower arms, and the head. A cape that could not feel a shin would walk through a leg.

A skeleton whose joints play no recognisable humanoid role gets none, and whatever is on it
simulates and passes through it. That is the honest answer for a creature nobody has described to
the engine, and it is better than a guess that puts a capsule through a wing.

## In the schedule

Both run in `FixedUpdate`, after the ragdoll read-back, which is the first point in a tick at which
the pose is final: the animation graph has played, the rig has corrected it, and a limp character's
bones have come back out of the physics world. `HAIR` is first and `CLOTH` follows it; the order
between them is fixed only so that the one call advancing the renderer's two compute solvers is
made once.

Gameplay that wants to run before or after either orders itself with the labels:

```rust
use ackee_engine::game::labels::{CLOTH, HAIR};
app.add_system_to(Stage::FixedUpdate, system(my_system).after(CLOTH));
let _ = HAIR;
```

**A teleport is a reset.** Move an entity further than `teleport_distance` (half a metre by
default) in one tick and the cloth is put back exactly where skinning has it, at rest, rather than
dragged across the room at the speed the cut implies; hair does the same at a quarter of a metre.
A sprint is centimetres a tick and is never mistaken for a cut.

## Performance, and the limits

At 1080p on an RTX 4070: a hundred thousand strands cost about 3 ms in all, and a cape of just
under two thousand particles about 0.4 ms.
`cargo run --release -p ackee_render --example hair` and `--example cloth` print their own
breakdowns.

- **A scene with no grooms and no painted meshes adds no passes and allocates nothing.** Neither
  feature costs anything until something uses it.
- **Cloth on the CPU is capped at 2,000 particles** (`MAX_DOWNLEVEL_CLOTH_VERTICES`). Past it the
  engine warns once and the garment follows the skin. Particles are *welded positions*, so a mesh
  with UV seams has fewer particles than vertices — but budget by vertices and be pleased.
- **Self-collision is off by default** and roughly doubles the cost of the solve. A cape over a
  body does not need it; a skirt with a slit does.
- **`substeps` and `iterations` multiply.** The default 2 and 4 are eight constraint sweeps a tick.
  Raise `iterations` before `substeps`: a sweep is cheaper than an integration.
- **`blend: 0.0` is free**, which makes it the right thing for a far level of detail or a paused
  cut-scene.
- **Twelve capsules a garment and eight a groom** are the renderer's hard limits; a longer list is
  truncated nearest-first, so a garment keeps the hips and loses an arm rather than the other way about.
- **Morph targets do not move cloth.** A garment's particles are skinned by the joints alone. A
  blendshape that moves a chest moves the skin under the garment and not the garment.
- **Hair does not cast into the shadow cascades**, and cards do not follow the renderer's own
  simulation — they do follow guides the engine hands in. Both are written down in
  [ADR 0043](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0043-skin-eyes-hair-and-cloth.md).
