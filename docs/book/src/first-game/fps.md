# The first-person shooter

```bash
target/debug/ackee new my_shooter --template fps --lang rust --dir ..
```

A firing range. Walk with WASD, look with the mouse (or the arrow keys, or the right stick),
fire with the left button (or left Ctrl, or the right trigger), reload with R and jump with
Space. Three shots knock a target down; it stands up again three seconds later. The round lasts
ninety seconds.

| Component | Where | What it does |
|---|---|---|
| `Player` | the `Player` capsule | Turns with the mouse and keys, walks where it faces with the character controller, jumps, and fires: a ray from the eye along the view, sparks where it lands, and the `fps/shot.effect.ron` effect on a target it hits. Reloads by itself when the magazine is empty. |
| `Range` | the `Game` entity | The round's clock and the heads-up display: crosshair, score, time, ammunition. |
| `Target` | every target (`fps/target.ron`) | Sways if it has a `sway`, goes down when its `health` attribute reaches zero, scores its `points`, and stands up again. |

The camera is a child of the player, at its eye; the player turns it about the vertical and the
camera's own rotation is the pitch. Health is an attribute of the target prefab
(`attributes: Some({ "health": ... })`) and a shot is an effect that takes 34 from it at once
([Gameplay frameworks](../gameplay-frameworks.md)), so damage is data: change the number in
`fps/shot.effect.ron` and every language's game does what it says.

The globals the game keeps (the report's numbers): `score`, `shots`, `hits`, `reloads`,
`targets_down`, `ammo`, `reloading`, `time_left`, `round_over`.

## Things to try

- **A tougher target.** In `assets/fps.level.ron`, give one target more health:
  `(prefab: Some("fps/target.ron"), name: Some("Target1"), transform: ..., attributes: Some({ "health": (base: 200.0, min: 0.0, max: 200.0) }))`.
  Six shots now. (A target stands up with its health set back to 100 in `Target`; make that the
  attribute's own maximum to keep the change.)
- **A moving target.** Give a target `components: [(type: "Target", properties: { "sway": 3.0, "sway_speed": 1.5 })]`.
- **A faster rifle.** Lower the player's `fire_interval` from 0.15 to 0.08 seconds.
- **A longer round.** Set the `Range`'s `round_seconds` on the `Game` entity.
- **More range.** Put more targets down the range from the starter pack's `fps/target.ron`, or
  cover from `prefabs/crate.ron` and `prefabs/barrel.ron` ([Level design](level-design.md)).
