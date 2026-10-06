# ADR 0072: Levels of detail that are whole models, and textures shared by what they hold

- **Status:** Accepted
- **Date:** 2026-10-01

## Context
Fogbound's Veilwood authors every asset for its Ultra preset and scales it down by levels of
detail (`samples/fogbound_assets/DESIGN.md` §5, *Assets*): a giant birch is a trunk in bark and a
crown in alpha-tested leaves, four levels deep, the last an opaque shell; the kit's pieces, the
bosses and the props each carry several materials. Building them found three limits in how a
scene loads a model's levels:

1. **A level replaced the model's first primitive only.** The entity's further primitives
   (`MeshParts`) drew at full detail at every distance beside it, so a tree's leaves -- most of its
   triangles and all of its overdraw -- never got coarser.
2. **A level wore the model's material.** `LodLevel::material` existed in the renderer and nothing
   set it, so a far level of leaves made into an opaque shell still drew through the alpha-tested
   pipeline.
3. **A model's embedded images were uploaded once per file.** Levels exported from one source, and
   kit pieces exported with one atlas, each cost a GPU copy of the same picture; the foliage unit
   had to halve its ground atlas and give its far levels a four-pixel stand-in.

Every scene written before has to draw what it drew.

## Decision

### A level can be the whole model
`MeshLods::level_parts` holds each level's further primitives with their materials, one list per
level (the first usually the entity's own `MeshParts`). Empty is the old rule: the entity's parts
draw at every level. With lists, a static model draws each chosen level's own parts at that
level's fade, so a crossover dithers between the fine bark-and-leaves and the coarse pair as it does
between the trunks; a skinned model does the same, each level's parts in the level's posed slots.

A model asks for it in its settings: `lod_primitives: true` in `<model>.model.ron` says every
level's glTF is the whole model, each of its primitives wearing its own glTF material, and the engine
builds the lists as it loads the levels. A character asks the same in its `*.character.ron`, where
each level's further primitives are dressed by the character's `materials` as the model's are, and
a level with fewer primitives than the model is then kept rather than skipped. Opt-in, because a
model whose level files happen to carry several primitives today draws its first one only.

### A level can wear its own material
`LodDesc::material` names a material file a level's mesh wears instead of the entity's. The engine
loads it as a shared material and gives it back with the entity, as it does the further primitives'
materials of levels that carry them.

### Textures are shared by what they hold
A model's embedded image is now found first by a fingerprint of the texture -- its size, encoding and
every byte, folded eight bytes at a time -- and then by comparing it in full with the images
already uploaded under that fingerprint. A match shares the GPU texture; a matching fingerprint
alone never does. Material files' textures were already shared by path. A texture two files share
is not rewritten in place by one file's hot reload, since that would change the other model; that
file's models take the new picture at the next load.

## Consequences
- The Veilwood's trees, kit, props and bosses scale every primitive by distance; far leaves can be
  an opaque shell; one atlas costs one texture however many pieces carry it.
- Render materials are still made per model file (a glTF material is read out of its own file), so a
  level's parts wear materials equal to, but not the same handles as, the model's. They are small;
  the textures under them are what is shared.
- Fingerprinting costs a pass over each embedded image at load: a few milliseconds for a 4K atlas.
- An import that rewrites a model's settings keeps the flag but replaces the imported levels, so a
  level's `material` written by hand on an imported entry is lost by a reimport; write it on a level
  the import does not own, or set it again.
- Tests: `crates/ackee_render/tests/surface_detail.rs` (each level draws its own further
  primitives, a far shell in its own material, the old rule without lists),
  `crates/ackee_render/tests/gpu_skinning.rs` (a skinned level's own parts), and
  `crates/ackee_engine/tests/lods.rs` (a whole-model chain loaded from files with a level's
  material, freed with the entity; the old rule; a character's whole levels; two files' identical
  picture sharing one texture).
