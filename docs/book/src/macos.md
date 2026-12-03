# macOS, iPhone and iPad

Ackee runs on Macs with Apple silicon, and packages games as macOS applications. This is
Phase 100's Part A in progress (see the roadmap), so the pieces below are the ones that are
in; iOS and iPadOS come next.

## What you need

- macOS 26 or newer. It is also the oldest macOS a packaged game runs on
  (`LSMinimumSystemVersion`); the engine, the C++ SDK and every game `ackee` builds target it.
- Xcode 26 (or only its command-line tools, for a desktop game), Rust, CMake and Git LFS.
- For `import ackee;`, Homebrew's LLVM 18: Apple clang builds C++20 and C++23 modules of the
  ordinary kind but not the named module.

`ackee doctor macos` checks a Mac for all of it, and `ackee doctor ios` for an iOS build
(Xcode 26, the iOS and Simulator SDKs, the `aarch64-apple-ios` targets). Add
`--remote <mac>` to check a Mac over SSH from another machine; the doctor logs in with a key,
runs a few read-only commands and installs nothing. It also says how many compile jobs a
build on that Mac runs at once, one for every 3 GB of memory: two on an 8 GB Mac.

## Running and the editor

The player and the editor run natively. The menu bar has the Mac's application menu: Cmd+Q
asks the window to close, so the editor asks about unsaved changes as its close button does,
and a game hears it as its window closing. The editor's menus show shortcuts as a Mac writes
them ("Cmd+Shift+S"); your shortcuts are kept as "Ctrl+..." so the same preferences work on a
PC. Show All is Option+H, since Cmd+H hides the application.

Hot reload works as on Windows: a module rebuilt while the player runs is copied, signed
again ad hoc (Apple silicon runs no code without a signature), and loaded with its state kept.

## Packaging

```bash
ackee package my_game --target macos
```

makes `dist/my_game-macos/<Title>.app`, with the game's modules linked into the player, its
content and `game.toml` in `Contents/Resources`, and the `[package] icon` turned into an
`.icns` (the `.ico`'s PNG images of 16 to 256 pixels). What the bundle says about the game
comes from `ackee.toml`:

```toml
[macos]
bundle_id = "com.studio.my-game"     # without one: com.example.<name>, which no store takes
version = "1.2.0"                    # what players see; 1.0 by default
build = "42"                         # 1 by default
category = "public.app-category.action-games"
```

The bundle is signed ad hoc, which runs on your own Mac. To give it to anyone else, sign it
with your Developer ID for the hardened runtime and have Apple notarize it:

```bash
ackee package my_game --target macos --sign "Developer ID Application: Studio (TEAMID)"
ditto -c -k --keepParent "dist/my_game-macos/My Game.app" my_game.zip
xcrun notarytool submit my_game.zip --keychain-profile <profile> --wait
xcrun stapler staple "dist/my_game-macos/My Game.app"
```

`--entitlements <file>` adds entitlements to the signature. Your certificates and the
notary credentials stay in your keychain; Ackee never reads them and never signs in to an
Apple account.

## Where a game keeps things

| What | Where |
|---|---|
| saves | `~/Library/Application Support/<game>/saves` |
| settings | `~/Library/Application Support/<game>` |
| caches | `~/Library/Caches/<game>` |

## iPhone and iPad

`ackee package --target ios` runs on a Mac and makes an Xcode project for one app that installs
on both iPhone and iPad:

```text
ackee package games/blaster --target ios               # the player for devices
ackee package games/blaster --target ios --simulator   # the player for the Simulator
```

Each run cooks the game into `Game/`, builds the player with the game's module linked in as a
static library for one SDK (`lib/iphoneos` or `lib/iphonesimulator`), and writes
`<name>.xcodeproj` around them. Package once for each SDK you need; the project links whichever
library is there for the SDK Xcode builds. The project's files are the same every time for the
same settings, so packaging again does not make Xcode reindex.

What the app says about itself comes from `ackee.toml`:

```toml
[ios]
bundle_id = "com.studio.blaster"   # com.example.<name> until set: no store accepts it
version = "1.2.0"
build = "42"
deployment_target = "16.0"         # the default, and the oldest Ackee builds for
orientation = "landscape"          # "any" (default), "portrait" or "landscape"
team = "ABCDE12345"                # the Apple developer team Xcode signs with

[permissions]
microphone = "Voice chat with your team"
camera = "Scan a friend's code"
```

iOS ends an app that asks for the microphone or camera without a reason, so a permission with
no reason in `[permissions]` is refused before the system is asked. `[package] app_icon` (one
square PNG of 1024 pixels or more) becomes the app icon set for every iPhone and iPad size.

Ackee never signs in to an Apple account or reads a certificate: open the project in Xcode,
pick a device and run it, and Xcode signs it with the team. To build for the Simulator from a
terminal:

```text
xcodebuild -project dist/blaster-ios/blaster.xcodeproj -target blaster -sdk iphonesimulator
```

Before the first build, add the Rust targets and, in Xcode's Settings → Components, the iOS
platform; `ackee doctor ios` reports either one missing:

```text
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
```

## Pipelines warmed before play

On the mobile tier the renderer builds a few pipelines the first frame that needs them (a
face that talks, a character's morphing shadow), and on a phone compiling one mid-frame is a
visible hitch. Record what a level builds with a test run:

```text
ackee_player --scene levels/villa.scene.ron --replay replays/walkthrough.ron --record-pipelines
```

That adds them to `levels/villa.scene.pipelines.ron`, beside the scene. Check the file in:
the cook packs it with the level, and every run that loads the level builds the list first, so
its first frames build none. Recording again (another replay, another tier) adds to the list.
