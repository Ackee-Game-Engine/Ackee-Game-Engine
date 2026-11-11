# Effects: a fire that lights the clearing

The survival template's campfire is one particle emitter, `assets/effects/fire.ron`, plus a
single warm light. Turn it into a module stack and let its flames light the stones and logs.
Make the game first:

```bash
target/debug/ackee new my_camp --template survival --lang rust --dir ..
```

## The fire as modules

`effects/fire.ron` is an entity with a `particles` block, one field per setting. An effect
(`*.fx.ron`) says the same as stacks of modules, a **spawn**, an **update** and a **render**
stack per emitter ([Effects: module stacks](../particles.md#effects-module-stacks-phase-76)).
Write `assets/effects/fire.fx.ron`:

```ron
(
    emitters: [(
        name: "flames",
        spawn: [Rate(60.0), Capacity(120), Lifetime((0.5, 1.1)), Speed((0.8, 1.8)),
                Cone(direction: (0.0, 1.0, 0.0), spread: 18.0), Area((0.35, 0.05, 0.35))],
        update: [Gravity((0.0, 1.0, 0.0)), Drag(0.8)],
        render: [Size((0.45, 0.08)),
                 Color(start: (4.0, 1.6, 0.35, 0.9), end: (1.2, 0.2, 0.05, 0.0)),
                 Additive(true),
                ],
    )],
)
```

and make `effects/fire.ron` name it, in place of its `particles`:

```ron
(effect: Some("effects/fire.fx.ron"))
```

The fire looks as it did: every field is one module. The editor's **Particles** tab opens the
`*.fx.ron` and edits it a module at a time, with a preview and a timeline.

## A light in every flame

Add one module to the render stack, after `Additive(true)`:

```ron
Light((color: (1.0, 0.55, 0.2), intensity: 400.0, range: 3.0, max_lights: 4, fade_with_alpha: true)),
```

Up to four of the flames at once are point lights in their own colour, dimming as they fade, so
the stones and logs flicker where a lit particle passes. Give the effect a `budget` after
`emitters` and the debugger warns when it passes it:

```ron
budget: (particles: Some(200), lights: Some(4), cpu_ms: Some(1.0)),
```

## Things to try

- Lower the `Campfire`'s own `point_light` in `survival.level.ron` and let the flames carry more
  of the glow.
- Add the fire-and-smoke sample's smoke emitter (`samples/fire_smoke_assets/effects/fire.fx.ron`),
  whose CPU module swirls the puffs.
