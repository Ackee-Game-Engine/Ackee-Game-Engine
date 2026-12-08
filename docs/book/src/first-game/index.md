# Your first game

This chapter takes you from nothing to a game of your own, packaged and ready to give to
someone, by way of a **starter template**: a small, finished game that `ackee new` makes a
project from. There are four, each in C++, Rust and graphs:

| Template | `--template` | What it is |
|---|---|---|
| [First-person shooter](fps.md) | `fps` | A firing range: walk, jump, look with the mouse, shoot targets that sway and fall, reload, beat the clock |
| [Third-person action](third-person.md) | `third_person` | A courtyard seen over the shoulder: run, dodge and swing a sword at enemies that chase you, collect gems |
| [Top-down arena](top-down.md) | `top_down` | An arena from above: move with one hand, aim and fire with the other, survive the waves |
| [Co-op survival](survival.md) | `survival` | A campfire in a clearing for one or two players: chop wood, keep the fire burning, drive off the night |

Each is dressed in the **starter pack**, the engine's own CC0 props, materials, effects and
sounds, so it looks like a game from the first minute. Pick the one closest to what you want to
make; the steps below are the same for every template and every language.

You need the tools built ([Installing and building](../getting-started.md)):

```bash
cargo build -p ackee_cli -p ackee_player -p ackee_editor
```

and, for C++, CMake 3.28 and a C++20 compiler. The commands below are run from the engine's
root, so the tools are `target/debug/ackee` and so on (with your `CARGO_TARGET_DIR`, if you set
one). The game goes beside the engine, in a folder of its own.

## Make a game from a template

```bash
target/debug/ackee new --templates
```

lists the four. Make one, here the shooter in Rust, in the folder above the engine's:

```bash
target/debug/ackee new my_game --template fps --lang rust --dir ..
```

Use `--lang cpp` for C++ or `--lang graph` for graphs alone: the three versions of a template
are the same game, number for number. The editor makes one too: **Help > Templates & Samples**
(or the **Getting Started** panel's first step) has the four, a language, a name and a folder. So
does [the launcher](../launcher.md#new-project), on its **New Project** page.

`my_game` holds:

| File | What it is |
|---|---|
| `ackee.toml` | The project: its name, language, level, input map and window ([reference](../reference/project-files.md)) |
| `src/lib.rs` (Rust), `src/*.cpp` (C++), `graphs/*.graph.ron` (graphs) | The gameplay: a few components, each a short file you can read in one sitting |
| `Cargo.toml` or `CMakeLists.txt` | How the module is built, against the engine where it is |
| `assets/fps.level.ron`, `assets/fps.input.ron` | The level and the controls |
| `assets/fps/` | The template's own prefabs, gameplay effects and the replay its tests play |
| `assets/models`, `textures`, `materials`, `sounds`, `effects`, `prefabs` | The starter pack |
| `assets/LICENSES.md`, `assets/pack.ron` | The pack's licence (CC0) and catalogue |

## Play it

```bash
target/debug/ackee run ../my_game
```

builds the gameplay module and starts the game in a window. The controls are on the bottom line
of the screen; Esc gives the mouse back and closes the window. To play it in the editor instead:

```bash
target/debug/ackee edit ../my_game
```

and press **Play** in the toolbar (**Stop** puts the scene back as it was).

Every template has a replay its tests play. Played without a window, it prints nothing on the
screen but writes what happened, the numbers your changes will move:

```bash
target/debug/ackee run ../my_game --simulate --frames 600 \
    --replay ../my_game/assets/fps/replays/play.ron --report report.json
```

`report.json` lists the globals the game keeps (`score`, `shots`, `hits`...) and where every
named entity ended up.

## Change it

Start with a change that needs no code. Every property a component has can be set where the
level places it. Open `assets/fps.level.ron`, find the player, and give the rifle a bigger
magazine and the player a faster walk:

```ron
components: [(type: "Player", properties: { "magazine": 30, "move_speed": 7.0 })],
```

Save and `ackee run` again: the HUD shows 30 rounds. The same line works whichever language the
game is in, because properties are the engine's, not the language's. In the editor the same
change is a number in the Inspector.

Then change the code. In Rust the defaults are in `impl Default for Player` in `src/lib.rs`; in
C++ they are on the `ACKEE_PROPERTY` lines in `src/player.cpp`; in graphs they are the variables
of `graphs/Player.graph.ron`, which the editor's graph editor opens. While `ackee run` is going,
`ackee build ../my_game` in another terminal reloads the module in the running game
([Hot reload](../hot-reload.md)); a saved graph reloads by itself.

The lessons change the templates one system at a time:

- [Gameplay](gameplay.md): tougher targets, a new kind of enemy, healing — attributes, effects
  and components.
- [Level design](level-design.md): new walls, cover and a ramp, from the starter pack and the
  editor's blockouts.
- [Animation](animation.md): the mannequin's clips, when they play, and making a new one.
- [UI](ui.md): the heads-up display, and moving it into a layout made in the UI Designer.
- [Audio](audio.md): a fire that crackles where it is, and footsteps.
- [Procedural](procedural.md): a forest scattered round the clearing by a point graph.
- [Materials](materials.md): a gem whose glow pulses, from a material graph.
- [Effects](effects.md): the campfire as a module stack, with a light in every flame.

Each template's own page lists what is in it and more things to try.

## Package it

```bash
target/debug/ackee package ../my_game --out ../my_game_dist
```

builds the module in release, cooks the assets into one pack and puts the player beside them,
named after the game:

```bash
../my_game_dist/my_game
```

runs it on a machine without Ackee or a compiler; the folder is the game. A graph game's graphs
travel beside the pack. `ackee package` notes that the player in it is a debug build when the
tools are: for a game you give away, build them in release (`cargo build --release -p ackee_cli
-p ackee_player`) and package with `target/release/ackee`. `THIRD-PARTY-NOTICES.txt` in the folder lists the licences of what the
package holds that is not yours; the starter pack is CC0 and needs nothing. [Cooking and
packaging](../packaging.md) covers icons, Steam, patches and the rest.

The packaged game plays the same replay to the same report:

```bash
../my_game_dist/my_game --simulate --frames 600 \
    --replay ../my_game/assets/fps/replays/play.ron --report packaged.json
```

That is the whole loop: make, play, change, package. The rest of the book is the detail of each
system, and the [samples](../samples.md) are bigger games to read.
