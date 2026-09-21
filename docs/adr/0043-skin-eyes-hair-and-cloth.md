# ADR 0043: A person is skin, eyes, hair and cloth, and none of them is a new pipeline

- **Status:** Accepted
- **Date:** 2026-09-19

## Context
Phase 20: the engine draws a human somebody would put on a poster.

[ADR 0041](0041-character-assets-and-skinning.md) got the geometry right — every primitive of a
model, 256 joints, eight influences, morph targets, one skinning pass a frame into the geometry
arena. A correctly skinned human still does not read as one. Four things give it away, and each of
them is a surface the metallic-roughness model has no answer for.

**Skin** is not a diffuse surface. Light goes in, wanders a few millimetres, and comes back out
somewhere else and redder; shaded as an opaque dielectric it reads as painted plastic however good
the albedo map is. **An eye** is a lens over a picture: the iris is behind a curved cornea of a
different index, so it slides as the head turns, and an eye drawn as a decal on a sphere is a
sticker. **Hair** is a hundred thousand fibres a tenth of a pixel wide — a geometry problem, a
transparency problem, a shading problem and a simulation problem at once — and a mesh cap of hair
is the single loudest tell in real-time rendering. **Cloth** is a surface that has to move like
something the body is not wearing rigidly, and a cape skinned to a spine swings with the spine.

The constraint on all four is the same, and it is not GPU time. It is that the renderer already
binds **exactly sixteen sampled textures** in a fragment stage, which is all a WebGL2-class device
is promised, and its forward pass is already at that limit. Five new surface types, each with its
own maps and its own lighting, is five more binding layouts and a multiple of the material
pipelines the renderer already builds — and then a Downlevel tier that has to state its behaviour
for all of them. Phase 20 could have been a phase about pipeline permutations.

## Decision

### Skin, eyes and teeth are a uniform flag on the layered material, not new pipelines
`Skin`, `Eye`, `Teeth`, `Tearline` and `EyeOcclusion` are **templates** of the existing layered
`Lit` material. What distinguishes them at draw time is a **surface kind in the material uniform**,
branched on in `forward_shading.wgsl`. The set of pipeline keys stays what it was and the binding
layout does not move at all.

The maps ride in **slots a face was never going to use for what they were named after**:

| Slot | `Lit` | `Skin` | `Eye` |
|---|---|---|---|
| `emissive_map` | emissive | the region mask, one region per channel | the iris |
| `clearcoat_map` | coat and its roughness | the tiling pore normal, in X and Y | the vein map |
| `sheen_map` | sheen RGB, roughness A | three wrinkle maps stacked in rows | — |

A `Skin` material therefore has no emissive, no clearcoat and no sheen map of its own, and that is
a real loss written down rather than an omission: nothing about a cheek needs any of the three.
Naming a `skin:` block on an `Eye` material, or a wrinkle drive with no `wrinkle_map` to drive, is
**refused when the file is read** rather than ignored when it is drawn.

The sixteen are counted per *stage*, which is what later left room for the Downlevel blendshape
path to take one **vertex**-stage texture for its morph deltas without the fragment stage moving.

The alternative — a pipeline per surface kind — is the shape the code wants and costs a uniform
branch's worth of divergence to avoid. A face is a handful of draws in a frame of thousands; the
branch is free and the permutations were not.

**The profiles.** `DiffusionProfile::skin()` is 4.4, 1.6 and 0.9 millimetres per channel, red
furthest, from d'Eon and Luebke's three-layer fit of human dermis with Christensen and Burley's
per-channel normalized profile. Sclera and teeth have shorter built-in profiles of their own. A
`Skin` material with no `diffusion:` still scatters like skin, because the template is what says
what it is; a `*.diffusion.ron` overrides it for a character with measurements of their own.
Specular is two GGX lobes — the oil film's tight highlight at `roughness` and the rough layer's
broad skirt at `roughness * lobe_ratio` — because one lobe fitted to a face is either too sharp at
the nose or too soft at the forehead.

**The eye refracts.** The view ray refracts at the cornea (index 1.376), travels `iris_depth` to
the iris plane and samples there, which is what makes the iris slide under the cornea rather than
sit on it. On Downlevel the iris is offset along the view vector's tangent-space direction instead,
which is the same formula to first order and is why the two tiers agree at SSIM 0.98.

**The pupil follows the scene, at a fixed rate.** It dilates between `pupil_min` and `pupil_max`
with the luminance the exposure system has already measured, smoothed by a filter that steps at a
**fixed rate rather than by frame time**. That is the whole reason it is not a per-frame lerp: a
replay at a different frame rate would otherwise have differently sized pupils, and a pupil is
exactly the kind of thing a golden-image test notices.

### Hair is strands, expanded on the GPU, resolved as order-independent transparency
A groom is an `.ackhair` file of guide strands. Three things happen to it.

**Children are grown at upload, from an integer hash.** A groom ships its guides and its clump and
frizz parameters; the hundred thousand strands that are drawn are generated from them. The hash is
integer arithmetic on the strand index, so two uploads — two machines, two runs, two languages —
grow the same hair. Shipping the children would be shipping a hundred times the file for something
that is a function of it.

**A compute pass expands guides into ribbons.** Guides are resampled by arc length to eight points
a strand at import, and the pass turns a point into a camera-facing quad of the strand's width.
Strands are drawn with **coverage as alpha** — a strand thinner than a pixel is drawn a pixel wide
and correspondingly fainter, which is what stops a head of hair shimmering as it moves — into
**weighted, blended order-independent transparency** (McGuire and Bavoil, 2013), resolved
**before** TAA and the camera effects so that hair is anti-aliased and has depth of field like
everything else.

**Shading is Marschner with local dual scattering.** R, TT and TRT lobes (Marschner et al., 2003)
with a local dual-scattering term (Zinke et al., 2008) for the multiple scattering that makes blonde
hair blonde; self-shadowing is a **deep opacity map** from the light (Yuksel and Keyser, 2008).
Guides at clump width **write depth and motion vectors**, so TAA, depth of field and ambient
occlusion all see hair without any of them being taught about ribbons.

**Cards are the far level of detail and the whole of hair on Downlevel.** They are built from the
same guides, so a groom does not need a second authored asset, and they are dithered against the
TAA jitter at the switch; cards and strands agree at SSIM 0.9 there.

**The simulation is XPBD on compute, or the engine's.** The compute solver mirrors
`ackee_anim::xpbd::StrandSim` to within 12 mm after 60 ticks. The engine can supply the guide
points instead, and supplied guides win: that is the path that repeats bit for bit.

### Cloth is a painted mesh, welded, coloured and solved in one workgroup
A cape is not a new kind of geometry. It is an ordinary mesh whose vertices carry a paint weight in
glTF's `_CLOTH` attribute: zero pins a vertex where skinning puts it, one lets the solver have it.

**Particles are welded positions.** A UV seam is two render vertices at one place with two tangents;
simulating them separately opens the seam on the first step. So the particles are the *distinct
positions*, welded by exact bits (with negative zero folded into zero) rather than by a tolerance,
because welding has to be a function of the file and of nothing else for the CPU and GPU paths to
be the same cloth.

**Constraints are graph-coloured.** Distance constraints on the edges and bending constraints
across them, built in exactly the order `ackee_anim::xpbd::ClothSim` builds them, then coloured
greedily so that no two constraints of one colour share a particle. XPBD converges in a handful of
iterations because each correction is seen by the next (Macklin, Müller and Chentanez, 2016); a
thread per constraint would have two threads writing one particle and losing one of the two
corrections. A colour is a conflict-free parallel sweep, and a barrier between colours puts the
Gauss–Seidel ordering back. A 1,936-particle cape colours into thirteen sweeps.

**One dispatch a garment, and one workgroup** — because a workgroup is the only scope a barrier
has. The dispatch reads the skinned pose out of **the posed arena copy the skinning pass has just
written**, solves, and writes the result back into the same copy. From there nothing else in the
renderer learns what cloth is: the forward pass draws the copy, the cascades draw it again, the ray
scene is refitted over it, and the motion vectors come out of the kept positions the dispatch also
overwrote. A cape is skinning that moved further.

**Engine-supplied positions are the Downlevel path and the deterministic one.** A WebGL2-class
device has no compute pass and no arena; there the engine steps `ackee_anim::xpbd::ClothSim` and
hands the world-space particles in, and the renderer rebuilds the normals around them and writes
them into a vertex buffer of that entity's own. The same path runs on the Full tier wherever a run
has to be reproducible, because the only way to promise two tiers draw the same frame is to draw it
the same way.

### The engine hosts both, on the fixed step, off the final pose
The renderer knows how to draw and step a groom and a garment. It does not know which entity wears
which, where a scalp or a hip is this tick, or that `*.cloth.ron` exists. That is the engine's half,
and it is built the same way twice.

**Where in the schedule.** `HAIR` runs in `FixedUpdate` **after the ragdoll read-back**, which is
the first point in a tick at which the pose is final: the animation graph has played, the rig has
corrected it, and a limp character's bones have come back out of the physics world. `CLOTH` runs
immediately after `HAIR`, off the same pose and for the same reason. The order between the two is a
choice rather than a dependency — neither reads the other — and it is fixed so that the one call
that advances the renderer's two compute solvers (`Renderer::step_simulations`) is made by
whichever system runs first and is not made twice. Both walk their entities in `Entity::to_bits`
order and read the fixed step and nothing else, so `ACKEE_THREADS=1` and the default agree to the
bit.

**Hair is a child entity per groom.** An ECS holds one component of a type per entity and a person
has four grooms, so a character's grooms live on children of their own, carrying nothing but the
hair, with no name and no scene identity — so saves, reports and the editor's outliner do not see
them. `HairRoot::JointOf` names the entity whose palette to read, so a child and the character
itself are told the same thing and the renderer resolves both against the palette it skinned that
entity by this frame. Nothing about the root is rewritten per tick.

**A groom is rooted with a skinning matrix, not with a joint's transform.** An `.ackhair`'s points
are in the *character's* space — the armature's own, the space the skin is in — so what carries one
to the posed scalp is `palette[joint] * bind_global`, where `bind_global` takes the groom's points
into the character's bind space and is the identity for every side-car groom. Handing in the
joint's transform instead applies its position and rotation a second time; that is what hung the
portrait's bob about a metre and a half over Ada's head until Phase 20 fixed it, on the CPU path
and the GPU path alike. The collision capsules are the other way round — authored about their own
bone's origin, so they are placed with the globals — which is why the two are worked out side by
side in `update_hair` rather than shared.

**Cloth is on the entity itself**, because `ClothRenderer::part` names a primitive of the *drawing*
entity's model and a child entity draws nothing. One garment an entity, therefore; see "Not done".

**Capsules come from the ragdoll**, posed each tick from the bones' own spaces, shared by both
systems and ranked differently by each: hair takes the head, neck, chest, spine and both upper arms
(six), and cloth takes the hips, spine, chest, both legs, both arms and the head (twelve, which is
`MAX_CLOTH_CAPSULES` exactly). A cape that could not feel a shin would walk through a leg; hair
never reaches one.

**Cloth's particles are skinned on the CPU** where the engine is the one stepping. The renderer
reads the skinned pose out of the arena copy for free; the engine has no copy, so it does
linear-blend skinning for the *particles alone* — the eight influences of the render vertex each
particle was welded from, against the animator's final pose — which is a few thousand
multiplications for a cape rather than the tens of thousands a whole mesh would be. Morph targets
are deliberately left out of it: a garment bound to a blendshape is not a thing anyone has, and
folding the morph pass in would charge every garment for a shape nothing paints.

**The report hashes what the engine steps.** `GameReport.hair` and `GameReport.cloth` are FNV-1a
over the particle bits, by entity name, and each map is **omitted from the JSON when it is empty**,
so a scene with no hair and no cloth writes exactly the bytes it always did. A groom or a garment
the compute pass moves lives on a GPU and has nothing the engine could hash, which is precisely why
a run that wants to be compared asks for the CPU one — `environment: (hair: Cpu, cloth: Cpu)`.

**One wind for the world.** `simulation::Wind` is a resource, set from `environment.wind` at scene
load and by `simulation::set_wind` afterwards, because wind is weather: a storm rolling in is
gameplay changing one number, not a scene being reloaded.

## Consequences

**Measured, at 1080p on the RTX 4070.** A bust — skin and eyes — costs **0.37 ms** of the 1 ms the
roadmap allows, nearly all of it the scattering blur (`examples/bust.rs`). **100,032 strands** of
hair cost **2.97 ms** in all, inside the 3 ms allowed (`examples/hair.rs`). A **1,936-particle
cape** costs **0.40 ms** of the 0.5 ms allowed (`examples/cloth.rs`); coarse self-collision roughly
doubles it, which is why it is off by default. Each example prints its own breakdown, so these are
a command rather than a memory.

**Every kind of light shades the layers, not only the sun.** `layered_local_light_contribution`
and `layered_area_light_contribution` in `crates/ackee_render/src/shaders/common/lighting.wgsl`
take a point, spot, rect or disc light through the same layered surface the directional path uses,
so skin's second specular lobe and its fuzz, a clearcoat's coat and cloth's sheen are all there
under a lamp. It had to be: a portrait is lit by a softbox and by nothing else, and a face shaded
by a panel through the base slab alone would have been a face shaded as though the templates were
not there.

**A frame with no hair and no cloth adds no passes and allocates nothing.** That is what let three
milestones land inside a phase without a golden image moving.

**The Downlevel blendshape gap [ADR 0041](0041-character-assets-and-skinning.md) left open is
closed**, in the same phase and after these three: a morphing mesh applies its eight
largest-weighted shapes in the vertex shader from a per-mesh delta texture, so a WebGL2-class
device no longer draws a neutral face. The sixteen morphing pipeline keys are built the first
frame one is needed, so nothing that has no shapes pays for them.

**Two more resources and four more components on a character.** `HairSimulation` and
`ClothSimulation` are the engine's halves; `HairRenderer` and `ClothRenderer` are the renderer's.
A headless world gets the simulations alone, which is what keeps a replay and a parity run playing
out on a server that has no device at all.

**The CPU cloth path has a hard ceiling.** `MAX_DOWNLEVEL_CLOTH_VERTICES` is 2,000 particles.
Past it the engine warns once and leaves the garment skinned rather than spending a millisecond a
frame on one cape; the renderer says the same thing about the same number from its own side.

## Not done

- **Hair does not cast into the shadow cascades.** Strands write depth in the main view and a deep
  opacity map from the light for their *own* self-shadowing; a head of hair casts no shadow onto the
  shoulders below it.
- **Cards do not follow the GPU simulation.** Cards are rebuilt from guides *the engine hands in*,
  which is the Downlevel and deterministic path, so those move. The compute solver's guides live in
  a storage buffer the card vertices are never rewritten from, so a groom the GPU is simulating
  snaps back to its groomed shape at the LOD switch.
- **One cloth region per character entity.** `ClothRenderer` carries one `part`, and `cloth_for` in
  `cloth_pass.rs` finds at most one garment per entity; a child entity does not help, because `part`
  is resolved against the drawing entity's own model. A character whose model has several painted
  meshes simulates the first in file order, draws the rest skinned, and warns once naming them.
  Lifting it is one of two changes in `crates/ackee_render/src/cloth.rs` and
  `crates/ackee_render/src/cloth_pass.rs`: `ClothRenderer::part` becomes a list of parts with their
  own params, capsules and positions, or a `parts: Vec<ClothPart>` component sits beside it and
  `cloth_for` returns the entry whose part matches the draw's slot.
- **Self-collision is off by default, and coarse when it is on.** It is a spatial hash with a
  fixed radius clamped to half the mesh's shortest edge, and it roughly doubles the cost of the
  solve. A cape over a body does not need it; a skirt with a slit does, and pays for it.
- **The side-car's `damping` is authored per step, not per second.** A `*.cloth.ron` says how much
  velocity a vertex loses per *step* and both solvers want how much it keeps per *second*, so the
  engine converts with the world's own fixed rate as the exponent (sixty where a world has no
  fixed step to ask). A game running at another rate loses the share it was authored to lose on
  each of the ticks it gets, rather than cloth that changes character with the tick rate — which
  is the trade any authored-per-step number makes.

## Alternatives considered

- **A pipeline per surface kind.** Skin, eye, teeth, tearline and eye occlusion as their own
  material pipelines is the tidier data model and is five times the pipeline permutations, five
  binding layouts, and five behaviours to state for the Downlevel tier. A uniform flag costs a
  branch that a handful of draws a frame never notice.
- **A separate cornea mesh for the eye.** The straightforward way to get refraction, at the price of
  a second primitive, a second material and a transparent draw per eye. Refracting the view ray in
  the one material is the same picture for none of that.
- **A pupil smoothed by frame time.** One line shorter and not reproducible: two replays at two
  frame rates would have differently sized pupils, and a golden-image test would catch it as a
  rendering bug rather than as a clock.
- **Sorted alpha blending for hair.** Correct, and a sort of a hundred thousand camera-facing quads
  per frame. Weighted blended OIT is an approximation nobody has ever picked out of a head of hair,
  resolved in one pass.
- **Shipping the child strands in the file.** A hundred times the bytes for something that is a
  function of the guides and a seed. The integer hash is what makes it a function rather than a
  gamble.
- **Jacobi rather than graph colouring for cloth.** One parallel sweep over everything with each
  particle averaging the corrections aimed at it. It converges perceptibly more slowly — about three
  times the iterations to the same residual on the test cape, because averaging divides every
  correction by the number of constraints pulling on the particle. Colouring costs a few
  microseconds once, at upload, and nothing per frame.
- **Welding cloth particles by a tolerance.** Kinder to a mesh exported twice from two tools, and it
  makes welding a function of an epsilon rather than of the file: the CPU and GPU paths could then
  weld differently and the Downlevel contract would not be one. Exact bits with negative zero folded
  in is the rule, and an exporter that moves a vertex has moved a vertex.
- **A cloth pass that draws its own geometry.** Then shadows, rays, motion vectors and the depth
  pre-pass each need to know what cloth is. Writing back into the posed copy means none of them do.
- **Stepping the renderer's simulations once a frame.** `step_hair` and `step_cloth` accumulate, so
  a frame with three fixed ticks in it would advance the solvers by one frame rather than by three
  ticks, and a frame with none would leave the cloth still. The engine steps them from the fixed
  tick for the same reason physics runs there.
- **A `Wind` component per entity.** Wind is weather and weather is not per entity; a garment that
  wanted its own gust has `params.wind`, which scales the world's.
- **Hosting a character's second garment on a child entity**, as hair does. It does not work, and
  the reason is worth writing down rather than discovering twice: `ClothRenderer::part` indexes the
  *drawing* entity's primitives, and a child entity has no model to index. Faking it — a child that
  duplicates the parent's mesh — would double the draw and the skinning and still not be the same
  garment.
