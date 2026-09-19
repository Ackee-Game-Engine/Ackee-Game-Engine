# What is in `samples/portrait_assets`, and where it came from

Everything here was written or generated for this repository. **Nothing was downloaded, scanned,
bought or adapted from anywhere else**: there is no Mixamo animation, no MakeHuman or Blender
Studio mesh, no purchased character pack, no photographed HDRI, no captured face and no stock
texture. Ada is arithmetic — her body, her face, her skin, her eyes, her hair and her dress are
all built by the code in `crates/ackee_character`, and everything that moves her is built by the
code in `crates/ackee_engine/examples/make_portrait_assets`. There is nothing in this directory
that cannot be redistributed under the engine's own licence.

Everything but the four files at the bottom of the table is written by

```bash
cargo run --release -p ackee_engine --example make_portrait_assets
```

which writes the same bytes on every machine and every run, and comes to 4.8 MiB.

| File | What it is |
|---|---|
| `Ada.glb` | Ada herself: the morphed body with the triangles under her dress taken out, the dress fitted to it, her eyes, teeth and lashes, the fifty-two ARKit shapes, her 23-joint skeleton, her skin and eye maps embedded, the two wardrobe variants, and five clips. Baked by `ackee_character::bake` from the recipe below and the creator's own pack. |
| `Ada.creator.ron` | The recipe she was baked from: thirteen sliders, the olive skin preset, green eyes, the bob groom and the dress. A hundred and forty bytes that rebuild the eight megabytes above. |
| `Ada.character.ron` | The file that names all of it — model, ragdoll, rig, retarget profile, grooms, cloth region, materials, face joints, shapes, the animation graph she plays, the variant she starts in and where her feet land in the walk cycle. |
| `Ada.rig.ron`, `Ada.retarget.ron`, `Ada.ragdoll.ron` | Her IK and look-at chains, which joint plays which humanoid role, and the bodies and joints she falls as. All three are worked out from her skeleton by the bake. |
| `Ada.full.ragdoll.ron` | The ragdoll the bake wrote, whole. The one the scene uses has her shins and feet taken out, because a foot-placement ray currently stops inside them; this is the copy the engine's test holds it to, and what the scene goes back to when that is fixed. |
| `Ada.shapes.ron`, `Ada.cloth.ron`, `Ada.lods.ron` | Which of her morph targets each ARKit shape is (and which of the fifty-two she cannot make), the painted region of the dress that is simulated as cloth, and her one level of detail. |
| `Ada.bob.ackhair`, `Ada.brows.ackhair`, `Ada.lashes.ackhair` | Guide strands grown on her scalp and brow by `ackee_character::hair` and re-rooted onto the head her sliders gave her. No hair card, no groom file and no scan. |
| `Ada.Skin.material.ron`, `Ada.Eyes.material.ron`, `Ada.Teeth.material.ron` | The three face materials: skin with a diffusion profile and a pore map, an eye with cornea refraction, and teeth. |
| `Ada_skin_base_colour.png`, `Ada_skin_occlusion_roughness.png`, `Ada_skin_pores.png`, `Ada_eye.png` | Her maps at 1K, painted by `ackee_character::skin` out of value noise from a fixed seed. They are what a `*.material.ron` names; the `.glb` keeps its own embedded copies so it is a whole character on its own. |
| `portrait.animgraph.ron` | Her animation graph: an idle, a blend space on `speed` for the stroll, a get-up, and the breath added over all three. Written by `ackee_graph`'s own serializer, so the committed text is the canonical one and the graph editor reopens it unchanged. |
| `hello.facecap.ron` | The facial performance. **Synthesised, not captured**: a viseme sequence through `ackee_anim::face::visemes_to_performance` for the mouth, with blinks, brows and a smile written over it. Nobody was filmed; no Live Link Face or MediaPipe recording is in this repository. |
| `terrain/portrait.terrain.ron`, `terrain/portrait_tiles/0_0.tile` | The lawn: one 257 × 257 heightfield tile over 48 m, flat where the room stands and rising 2.2 m past it, with two untextured splat layers. Generated, and small enough to commit — the island in `samples/terrain_assets` is 46 MB and is not copied here. |
| `level.ron` | The scene, written by hand. Every prop in it but Ada is one of the engine's primitives — cube, sphere, plane — with a material on it, and the sky is computed by `sky_atmosphere` rather than photographed, so there is no HDRI here to license. |
| `input.ron` | The five actions: speak, hush, wardrobe, stroll, knock. |
| `replays/portrait.ron` | Twenty seconds of recorded key presses, written by hand: what the parity run plays. |
| `LICENSES.md` | This file. |

## What "free" means here

Phase 20's rule is that a character has to be free to **ship**, not only free to download. The
creator's content pack (`content/humans`, CC0, with a `LICENSES.md` of its own) is generated the
same way, and the tools the phase reads file formats from — MediaPipe's Face Landmarker
(Apache-2.0), Rhubarb Lip Sync (MIT), Live Link Face's CSV — are read as formats and shipped
nowhere near this directory. MakeHuman's and Blender Studio's CC0 base meshes make a fine base
for the creator and are deliberately **not** in this repository: `ackee_character` generates its
own, and `ackee_character::makehuman_import` is there for anyone who would rather fetch theirs.
