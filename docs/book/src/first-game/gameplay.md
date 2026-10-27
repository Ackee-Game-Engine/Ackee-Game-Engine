# Gameplay: a brute and a healing gem

The third-person template's courtyard gets a new kind of enemy, made without code, and gems that
heal, made with a few lines in each language. Make the game first:

```bash
target/debug/ackee new my_quest --template third_person --lang rust --dir ..
```

## Numbers are data

The courtyard's rules are mostly not in the code. An enemy's health is an **attribute** of its
prefab, the sword's cut and an enemy's bite are **effects** (files that change attributes), and
how fast an enemy runs is a **property** of its component ([Gameplay
frameworks](../gameplay-frameworks.md), [Properties](../reflection.md)):

| Where | What |
|---|---|
| `assets/third_person/enemy.ron` | `attributes: Some({ "health": (base: 100.0, ...) })` |
| `assets/third_person/slash.effect.ron` | The cut: `(attribute: "health", value: -50.0)` |
| `assets/third_person/bite.effect.ron` | The bite: `(attribute: "health", value: -10.0)` |
| `Enemy` in the code | `speed`, `sight`, `reach`, `bite_interval` |

## A brute, without code

Copy `assets/third_person/enemy.ron` to `assets/third_person/brute.ron` and change three things:
a name, more health, and a bigger, slower body:

```ron
(
    name: Some("Brute"),
    transform: (scale: (1.4, 1.4, 1.4)),
    collider: Some((shape: Capsule(half_height: 0.45, radius: 0.55))),
    character_controller: Some((step_height: 0.3, max_slope_degrees: 45.0, snap_to_ground: 0.3)),
    tags: Some(["Enemy"]),
    attributes: Some({ "health": (base: 250.0, min: 0.0, max: 250.0) }),
    components: [(type: "Enemy", properties: { "speed": 1.6, "reach": 1.9, "bite_interval": 2.0 })],
    mesh: Some(Gltf("models/mannequin.glb")),
    material: Some((asset: Some("materials/enemy.material.ron"))),
    animator: Some((clip: Some("Idle"))),
)
```

Place one in `assets/third_person.level.ron`, beside the other enemies:

```ron
(prefab: Some("third_person/brute.ron"), name: Some("BruteA"), transform: (translation: (8.0, 1.2, -4.0))),
```

and raise the `Courtyard`'s `foes_total` on the `Game` entity from 3 to 4. Five cuts finish the
brute. Nothing was compiled: the `Enemy` component is the same one, with other numbers.

## A healing gem, with code

A gem should give back some health. First the effect, `assets/third_person/heal.effect.ron`:

```ron
// A gem's worth of health: 25 at once (health never goes over its maximum).
(
    duration: Instant,
    modifiers: [(attribute: "health", value: 25.0)],
)
```

Then the gem applies it to the hero when it is collected. In Rust, in `Gem`'s `on_tick`, where
it adds to `gems`:

```rust
if touched {
    add_global(ctx, "gems", 1.0);
    if let Some(hero) = ctx.find_entity("Hero") {
        ctx.apply_effect(hero, "third_person/heal.effect.ron", false);
    }
    // ... the sound, the sparkle and the despawn, as before
```

In C++, in `src/gem.cpp`:

```cpp
if (touched) {
    add("gems", 1.0);
    if (const auto hero = find_entity("Hero")) {
        apply_effect(*hero, "third_person/heal.effect.ron", false);
    }
    // ... as before
```

In graphs, open `graphs/Gem.graph.ron` in the editor and, after the `Set Global gems` node, add
an **Apply Effect** node (`native.apply_effect`) whose `entity` comes from a **Find Entity** node
(`native.find_entity`, name `Hero`) and whose `effect` is `third_person/heal.effect.ron`.

Run it: the health bar fills a quarter when a gem is taken.

## Why the three languages agree

Every value the template keeps from one frame to the next is a property or a global, the
components update in a fixed order (the order `module!` lists them, the order of the C++
sources, the order of the graph files' names: alphabetical in every template), and the code does
the same arithmetic in the same order. That is why `samples/parity.toml` can require the C++,
Rust and graph versions to play a replay to the same bytes, and why a change made the same way
in each keeps them agreeing. Keep that in mind if you write the same game twice; one language
is all a game needs.
