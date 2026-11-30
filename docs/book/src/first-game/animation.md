# Animation: the mannequin's clips

The heroes and enemies of the third-person, top-down and survival templates are the starter
pack's **mannequin**: a jointed figure with eleven bones and five clips — `Idle`, `Walk`, `Run`,
`Attack` and `Hit`. The level gives an entity the model and an animator that starts a clip:

```ron
mesh: Some(Gltf("models/mannequin.glb")),
material: Some((asset: Some("materials/hero.material.ron"))),
animator: Some((clip: Some("Idle"))),
```

and gameplay changes the clip. In the third-person template's `Hero`:

```rust
ctx.play_animation(me, "Attack", 0.08, false);                         // a swing, once
ctx.play_animation(me, if moving { "Run" } else { "Idle" }, 0.2, true); // otherwise, looping
```

The third number is how many seconds the new clip fades in over; the last says whether it
loops. C++ has the same call (`play_animation(me, "Attack", 0.08f, false)`) and graphs the
**Play Animation** node. Asking for the clip already playing does nothing, so calling it every
frame is how a component says what the figure should be doing.

## Flinch when bitten

Make the hero flinch when an enemy bites. In `Enemy`, where it applies the bite:

```rust
ctx.apply_effect(hero, "third_person/bite.effect.ron", false);
ctx.play_animation(hero, "Hit", 0.05, false);
```

(`play_animation(*hero, "Hit", 0.05f, false);` in C++.) The `Hero` waits a third of a second
after a swing before it goes back to Run or Idle; give it the same wait after a bite (a property
it sets when its health drops) and the flinch plays to the end.

## Seeing the clips

**Window > Animation** opens the Animator's Desk ([The Animator's Desk](../animators-desk.md)):
pick `models/mannequin.glb` to see its clips, scrub them, and see their events and curves. The
animation debugger there shows what a running game's figures are playing and blending.

## A clip of your own

The mannequin is made by a script in the engine, `tools/blender_art/starter/character.py`, run
in Blender 5.2 ([the README beside it](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/tools/blender_art/starter/README.md)).
Each clip is a function that keys bone rotations; add one (a wave: the right upper arm raised
and swung) to the list in `clips`, run the build, and copy the new `models/mannequin.glb` into
your project's `assets/models`. Any rigged glTF with clips works the same way, from Blender or
anywhere else ([Importing assets](../importing.md)); [Animation graphs](../animation-graphs.md)
blend clips by parameters instead of by calls.
