# Co-op survival

```bash
target/debug/ackee new my_camp --template survival --lang rust --dir ..
```

A campfire in a clearing in a pine wood, for one or two players. Walk with WASD, chop wood or put
it on the fire with E, strike with Space. On a pad: the left stick, X (west) and A (south). A
second pad joins with Start and brings the second survivor in, in orange. By day, chop: a pine
gives three pieces of wood and falls. At night shades come out of the wood for the fire and drain
it; drive them off. Keep the fire burning through three nights.

| Component | Where | What it does |
|---|---|---|
| `Campfire` | the `Campfire` | Burns: its `fuel` attribute runs down two a second (`survival/burn.effect.ron`, a permanent effect with a period), and when it is gone the night has won. |
| `Director` | the `Game` entity | Runs the day and the night, sends the shades in at night from six places round the clearing, lets a second player join and brings their survivor in, and draws the heads-up display. |
| `Shade` | every shade (`survival/shade.ron`) | Goes for the fire and drains it (`drain.effect.ron`) until it is struck down. |
| `Survivor` | each survivor | One player: walks, chops the tree in reach (`chop.effect.ron` takes from its `wood`), feeds the fire (`log.effect.ron`), strikes shades in front (`strike.effect.ron`), and keeps its own wood (`wood_0`, `wood_1`). |
| `Tree` | every pine (`survival/tree.ron`) | Falls when its `wood` attribute is gone. |

**Co-op is built in.** Each survivor reads its own player's input (`player_axis`,
`player_action_pressed`; [Input](../input.md)) and keeps its own state, and everything they
share — the clock, the shades, the fire — is decided in one place, the `Director`, which is how a
host decides it for the players it has. Local co-op works today; playing it over the network is
the [Networking](../networking.md) chapter's `--listen` and `--connect` with the survivors'
state replicated, which the template does not do yet.

The camera is an `Orbit` rig over the fire that does not turn. The report's globals: `fuel`,
`night`, `is_night`, `fire_out`, `won`, `kills`, `chops`, `logs`, `drains`, `hits`, `wood_0`,
`wood_1`.

## Things to try

- **Longer days.** The `Director`'s `day_seconds` is 10 for the template's tests; 60 is a game.
- **A hungrier fire.** Change `burn.effect.ron`'s `-2.0` to `-3.0`.
- **More wood.** Give `survival/tree.ron` five pieces: `"wood": (base: 5.0, min: 0.0, max: 5.0)`.
- **A forest.** Scatter more pines with a point graph ([Procedural](procedural.md)).
- **A crackle.** Make the fire heard where it is ([Audio](audio.md)).
