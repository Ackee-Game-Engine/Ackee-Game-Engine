# The launcher

The Ackee Launcher is the program you open first. It lists your projects, makes new ones,
knows which engines are on your machine, says what your toolchain is missing, and opens the
editor.

```bash
target/debug/ackee launcher
```

`ackee launcher` starts `ackee_launcher`, which is built beside `ackee`, the player and the
editor. You can also start that program directly. Starting the editor with no project opens
the launcher too (`ackee_editor --no-project` opens an empty scene instead), and the editor's
File menu has **Project Launcher**, **Open Project...** and **Recent Projects**.

The launcher has five pages, down its left side.

## Projects

Every project the launcher knows, as cards or as rows. A project gets on the list when you
make it, when you open it (`ackee new` and `ackee edit` in a terminal count), or when you add
it here with **Add existing** or **Scan a folder**.

A card shows the project's picture, title, folder, language, whether it is 2D or 3D, and its
engine. The picture is `thumbnail.png` beside `ackee.toml` if you put one there, and otherwise
the one the editor saves when you save a scene.

**Open** builds the project's module and opens it in its engine's editor. The build's output
appears at the bottom of the window as it is printed; if the build fails, the errors stay
there. A project that is already open in an editor says so, and its button brings that window
forward instead of opening a second one.

A card that cannot simply open says why, and its button deals with it:

| The card says | Its button |
|---|---|
| Its folder is not there any more | **Remove** takes it off the list. A project on a drive that is unplugged stays listed until you remove it |
| Its engine is not on the Engines page | **Add its engine** lists the checkout the project builds against |
| Its engine has moved or gone | **Point at…** rewrites the one path in the project's `Cargo.toml` or `CMakeLists.txt` to an engine you choose ([`ackee retarget`](reference/cli.md#ackee-retarget)) |
| Its engine is not built yet | **Build engine** goes to the Engines page |
| It was saved by a newer engine | The launcher asks before opening it with an older one |

The `...` on a card has the rest: **Run** (build and play), **Show in folder**, **Pin to the
top**, **Point at engine**, and **Remove from the list**, which never deletes a file.

## New Project

A gallery of what the chosen engine can make: a blank project and the four starter games
([Your first game](first-game/index.md)). Choose one, then:

- **Title**: what the launcher lists the project as. Any text.
- **Name**: the module's name and the folder's. Letters, digits and `_`. It is written from the
  title until you type one yourself.
- **Language**: C++, Rust or graphs.
- **Location**: the folder the project's folder is made in. The launcher remembers the last
  one.
- **Graphics**: what the project draws with. **Template's own** leaves each scene as the
  template set it up. A preset (**Performance**, **Balanced**, **High fidelity**) turns the
  switches under it on and off, and each switch can then be changed by hand: anti-aliasing,
  ambient occlusion, bloom, reflections, ray-traced reflections, dynamic global illumination
  and motion blur. They are written to the project's `ackee.toml` as
  [`[graphics]`](reference/cli.md#ackee-new) and laid over every scene; the editor's
  **Graphics** menu changes them later. The list is the chosen engine's own, so an engine
  from before it had one shows no Graphics here.
- **Engine**: the engine that makes it, and that it builds against.

**Create project** has that engine's `ackee new` make it, and opens it in the editor if the
box is ticked.

## Engines

An engine is a source checkout and the folder its programs were built in. The first time the
launcher runs it lists the engine it was built with. **Add an engine** lists another checkout.

Each engine shows its version, the scripting ABI it loads, the commit and compiler it was
built with, and whether it is ready, not built or missing. One engine is the default: new
projects are made with it.

- **Build** and **Rebuild** run `cargo build` for `ackee`, the player, the editor and the
  launcher, as debug or release, with the output shown and a **Stop** button. A first build
  takes several minutes.
- **Check** has that engine's [`ackee doctor`](reference/cli.md#ackee-doctor) look at your
  machine and lists what it found, each with how to fix it. For the two optional Microsoft
  libraries (the DirectX Shader Compiler and the Agility SDK), **Fetch it** runs the engine's
  own script after telling you what it downloads. Nothing is downloaded unasked.
- The `...` has **Make default**, **Show in folder** and **Remove from the list**.

The launcher links no engine. Everything it shows about one, it asked that engine's own
`ackee`, so one launcher works with engines older and newer than itself. An engine from before
the launcher existed is listed and can open projects; it cannot list its templates or samples.

## Samples

The samples the chosen engine comes with, each in the languages listed. **Play** builds and
plays one. **Open** opens it in the editor where it is, inside the engine. **Copy** copies it
out as a project of your own: the project and the asset folders it uses are copied side by
side into a folder you choose, and the copy builds on its own
([`ackee samples copy`](reference/cli.md#ackee-samples-and-what-the-engine-says-about-itself)).

## Learn

The first steps in order, and links into this book. A link opens the copy of the book built
beside the engine (`mdbook build docs/book`) where there is one, and its source online
otherwise. Nothing on this page, or the Samples page, needs the network.

## Where the lists are kept

The lists of projects and engines are yours, not any project's. They are two small files in
your settings folder: `%APPDATA%\Ackee` on Windows, `~/Library/Application Support/ackee` on
macOS, and `$XDG_CONFIG_HOME/ackee` (or `~/.config/ackee`) elsewhere. The launcher, `ackee` and the editor all write them.
[`ackee projects` and `ackee engines`](reference/cli.md#ackee-projects-and-ackee-engines) do
from a terminal what the pages do, and `launcher.toml` beside them holds the launcher's own
settings:

```toml
after_open = "stay"   # or "minimize" or "close": what the launcher does once a project's
                      # editor has opened
```

## What it does not do yet

Engines are source checkouts you build. The launcher does not download a prebuilt engine,
update itself or an engine, or install anything: a [release archive](getting-started.md#download-a-build)
is downloaded and unpacked by hand. It has no account to sign in to, no store and no news feed.
