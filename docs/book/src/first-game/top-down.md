# The top-down arena

```bash
target/debug/ackee new my_arena --template top_down --lang rust --dir ..
```

A walled arena seen from above. Move with WASD (or the left stick); aim with the arrow keys (or
the right stick), which fires as it aims, or hold the left button (or Space) to fire the way you
face. On a phone or a tablet there are two on-screen sticks. Drones come in at the four gates, a wave at a time, each wave two bigger than the last; they
hurt by touch. Let your health run out and you are overrun: R starts again.

| Component | Where | What it does |
|---|---|---|
| `Arena` | the `Game` entity | Sends each wave in, a drone at the next gate every `spawn_interval`, waits `rest_seconds` once the arena is empty, ends the game when the ranger's health is gone, and draws the heads-up display. |
| `Bolt` | every bolt (`top_down/bolt.ron`) | Flies the way the ranger aimed when it was fired, hurts the first enemy its sensor touches (`bolt.effect.ron`), and stops at anything tagged `Solid`. |
| `Drone` | every drone (`top_down/drone.ron`) | Homes in on the ranger, touches it for `touch.effect.ron`, and scores its `points` when its health is gone. |
| `Ranger` | the `Ranger` | Moves on the ground, aims, fires bolts every `fire_interval`, and publishes its aim (`aim_x`, `aim_z`) for the bolts it fires. |

The camera is an `Orbit` rig that does not turn, high over the ranger
([Gameplay cameras](../gameplay-frameworks.md#gameplay-cameras)). A bolt has no physics body: the
`Bolt` component moves it and its sensor collider finds what it touches, which is all a fast,
small projectile needs. Walls, crates, barrels and pillars are tagged `Solid`.

The report's globals: `wave`, `alive`, `score`, `kills`, `shots`, `hits`, `hurts`,
`game_over`.

## Things to try

- **Bigger waves.** In `Arena`, `to_spawn` is set to `2 + wave * 2`; make it `3 + wave * 3`.
- **A tougher drone.** Raise the `health` in `top_down/drone.ron` and the `points` it is worth.
- **A spread shot.** Spawn three bolts in `Ranger` where it spawns one; the second and third
  need their own direction. The template's `Bolt` reads its direction from a global on its first
  tick; with `spawn_prefab_with` (ABI 1.51) each bolt can be given its own instead:
  `ctx.spawn_prefab_with("top_down/bolt.ron", &at, &[("Bolt", "dir_x", Value::F32(x)), ("Bolt",
  "dir_z", Value::F32(z))])` in Rust, `spawn_prefab_with("top_down/bolt.ron", at, {{"Bolt",
  "dir_x", x}, {"Bolt", "dir_z", z}})` in C++, and **Spawn Prefab With** in a graph.
- **Pickups.** Make a drone spawn a gem (`third_person/gem.ron` from the third-person template,
  or the starter pack's `models/gem.glb`) where it goes.
