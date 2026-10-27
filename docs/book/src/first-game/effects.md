# Effects

*This lesson is waiting on Phase 76, the effect graphs, which are being built and are not in the
engine yet.* When they are, it will build the templates' effects as graphs: a muzzle flash and
smoke for the shooter, a trail behind the bolts of the top-down arena, embers that ride the wind
off the campfire.

Until then, the starter pack's effects are particle emitters, `assets/effects/*.ron`: sparks
where a shot lands, a puff of dust, an ember burst when an enemy goes, sparkles for a pickup and
a fire. The **Particles** panel (Window > Particles) edits one with a live preview
([Particles](../particles.md)), and gameplay spawns one where it is wanted:

```rust
ctx.spawn_prefab("effects/sparks.ron", &Transform::from_xyz(at.x, at.y, at.z));
```
