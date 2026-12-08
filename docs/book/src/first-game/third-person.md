# The third-person action game

```bash
target/debug/ackee new my_quest --template third_person --lang rust --dir ..
```

A walled courtyard seen over the shoulder, with three enemies and six gems. Run with WASD, turn
with the mouse (or the arrow keys, or the right stick), swing the sword with the left button (or
J), dodge with Shift and jump with Space. On a phone or a tablet there
are on-screen sticks and buttons. Two cuts finish an enemy; an enemy that reaches you
bites. Collect the gems and beat the enemies to clear the courtyard.

| Component | Where | What it does |
|---|---|---|
| `Courtyard` | the `Game` entity | Keeps the round (gems found, foes beaten) and draws the heads-up display: health and stamina bars from the hero's attributes, the counts, the banner. |
| `Enemy` | every enemy (`third_person/enemy.ron`) | Chases the hero when it is within `sight`, bites it when it is within `reach` (the `bite` effect), plays its Run, Attack and Idle clips, and goes when its `health` attribute is gone. |
| `Gem` | every gem (`third_person/gem.ron`) | Spins and bobs; the hero takes it by walking into its sensor. |
| `Hero` | the `Hero` | Turns with the mouse, runs where it faces, jumps, dodges (paid for in `stamina`, which `stamina_regen.effect.ron` refills ten a second) and swings: every entity tagged `Enemy` in a sphere in front takes the `slash` effect. |

The camera is a **gameplay camera** ([Gameplay cameras](../gameplay-frameworks.md#gameplay-cameras)):
a `Follow` rig on the `Camera` entity, behind and over the hero's shoulder, which the engine moves
after the physics every step. No gameplay code places it; change its `offset`, `look_height` and
`lag` in the level. The hero and the enemies are the starter pack's mannequin in different
materials, playing its clips ([Animation](animation.md)).

The report's globals: `gems`, `kills`, `swings`, `hits`, `bites`, `dodges`, `deaths`, `cleared`.

## Things to try

- **A brute.** Copy `third_person/enemy.ron` to `third_person/brute.ron`, give it 250 health,
  `components: [(type: "Enemy", properties: { "speed": 1.6, "reach": 1.9 })]` and
  `transform: (scale: (1.4, 1.4, 1.4))`, and place one ([Gameplay](gameplay.md) does this in
  full).
- **A harder bite.** Change `third_person/bite.effect.ron` from -10 to -25.
- **A closer camera.** Give the rig `offset: (0.5, 1.9, 3.5)`.
- **A sprint.** The hero's `move_speed` is a property; raise it while Shift is held, in the
  component, the way `dodge_speed` is used.
