# ADR 0029: macOS and the web

- **Status:** Accepted
- **Date:** 2026-09-16

This record covers Phase 11, which ships on two platforms. The macOS decisions are here; the
web ones follow as an addendum when that milestone lands, as ADR 0028 does for terrain.

## Context
Phase 11 takes the engine to two platforms it was written for but never ran on: macOS, where
the toolchain and the application shell differ from Windows and Linux, and the web, where the
engine's assumptions about dynamic loading, the file system and threads do not hold at all.

macOS is the milder of the two. It needs the Mac application shell — a bundle, an icon, the
menus the system owns, signing and notarization — and one thing that is not cosmetic: a dylib
must carry a valid code signature to be mapped on Apple Silicon, which the hot-reload path walks
straight into.

It also shares three seams with the web half, which is why they are one phase. Both change how a
gameplay module gets into the process, where saves go, and what `ackee package` emits. Both
depend on static linking (Phase 6) for related reasons: the web cannot load a library at all,
and a signed Mac build cannot load one signed separately.

## Decision

### The macOS runtime
- **Hot reload signs its copies.** The script host already shadow-copies a module library before
  loading it, so the original can be rebuilt while the game runs. Every copy is now re-signed ad
  hoc (`codesign -s - -f`) before it is loaded. A failure warns and lets the load report what
  dyld says, which is a better message than anything this could invent.
- **The editor installs the menus macOS owns.** winit creates the `NSApplication` and leaves its
  menu bar empty, so a Mac build has no application menu and none of the shortcuts the system
  expects — Cmd+Q above all. The application and Window menus are built with `objc2-app-kit`,
  which winit already depends on. The editor's own commands stay in its egui menu bar inside the
  window, and their shortcuts were already egui's `COMMAND` modifier, which is Cmd here; only
  the labels needed to follow.
- **Retina needed no change**, which is worth recording because it looks like it should. The
  player sizes its surface in physical pixels and draws the in-game UI in `UI_HEIGHT` units,
  converting the cursor to the same units, and `egui_winit` tracks the editor window's scale
  factor.

### Packaging
- **`ackee package --target macos` writes a `.app`.** The player goes in `Contents/MacOS`;
  `game.toml`, the pack, graph modules and the module library go in `Contents/Resources`, so the
  launcher config and the paths it names stay together. A bundled player finds its config
  through `launcher_beside`, which looks next to the executable and then in `../Resources`.
- **The icon is written here, not by `iconutil`.** `.icns` is a container of PNGs for the sizes
  this needs, so the CLI writes one directly and packaging needs no Apple tooling — it could run
  from another platform if the executable came from somewhere else.
- **Signing refuses a loadable module.** `--sign` uses the hardened runtime, which notarization
  requires and which validates libraries: a process may only load code signed by the same team.
  A gameplay module signed separately therefore fails to load *after* shipping, not while
  packaging. So that combination is refused, pointing at `--static`, or at an entitlements file
  granting `com.apple.security.cs.disable-library-validation`. Nested libraries are signed
  before the bundle, rather than with `--deep`, which is meant for verifying a signature and
  re-signs inner code with the outer entitlements.
- **`[macos]` in `ackee.toml`** carries the bundle identifier, version, category, minimum system
  version and icon, all with defaults, so a project that never ships on a Mac needs no section.
  The identifier is the one field worth setting before a release: `com.ackee.<name>` is a
  placeholder the project does not own.
- **`--universal`** builds the static player for both Mac architectures and joins them with
  `lipo`.

### Saves
- **Saves go through a store, not a path.** `SaveStore` has `read`, `write`, `remove` and
  `slots`; `DirectorySaveStore` is the file per slot native games always had, and
  `MemorySaveStore` is for tests and headless runs. The engine's save path no longer builds a
  path of its own. This is shared with the web half, which needs it because a page has no file
  system; macOS needs only the per-user directory, but the seam belongs with the trait.
- **Per-user directories follow the platform:** `~/Library/Application Support/<game>/saves` and
  `~/Library/Caches/<game>`, beside the existing `%APPDATA%` and `$XDG_DATA_HOME` locations.

## Consequences
- **Signing and loadable modules are mutually exclusive** unless the developer grants the
  entitlement. In practice a shipped Mac build is a `--static` build, which is what Phase 6 made
  possible and what the web will require outright.
- **`codesign` and `lipo` are needed to package for macOS**, so `--target macos` runs on a Mac
  and says so elsewhere. Everything except the executable and its signature — the layout, the
  plist, the icon — is written by the CLI itself.
- **Slot names are reduced** to ASCII letters, digits and underscores before they reach a file
  system or a database key. A save slot is a name gameplay code chose, not a path.
- **A `.app` is a directory**, so packaging over a previous one has to recognise it: a directory
  holding a `.app` with a `game.toml` inside counts as a package to replace.
