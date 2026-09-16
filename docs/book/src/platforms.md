# macOS and the web

The same project ships to a Mac as an application bundle and, when the web half of this phase
lands, to a browser as a page. Both are `ackee package` with a `--target`, and neither changes
your gameplay code.

## macOS

```bash
target/debug/ackee package my_game --target macos
```

```text
my_game/dist/my_game/
  My Game.app/
    Contents/Info.plist              identifier, version, icon, minimum macOS
    Contents/MacOS/my_game           the player
    Contents/Resources/game.toml     how the player starts the game
    Contents/Resources/my_game.ackpak
    Contents/Resources/AppIcon.icns
```

The bundle is named after the window title, and everything but the executable lives in
`Contents/Resources` — including the gameplay module, so `game.toml` and the paths it names stay
together. Double-click it, or `open "My Game.app"`.

Settings come from `[macos]` in `ackee.toml`, and all of them have defaults:

```toml
[macos]
bundle_id = "com.example.my-game"   # default: com.ackee.<name>
version = "1.0"
category = "public.app-category.games"
minimum_system_version = "11.0"
icon = "assets/icon.png"            # square PNG; default: the Ackee mark
```

Set `bundle_id` before you release: it is how macOS (and Apple's notary service) knows your app,
and the default is a placeholder you don't own.

### Signing and notarization

```bash
target/debug/ackee package my_game --target macos --static --sign "Developer ID Application: You (TEAMID)"
```

Signing turns on the **hardened runtime**, which notarization requires. The hardened runtime
also validates libraries: a process may only load code signed by the same team, so a game that
loads its gameplay module as a library will fail to start on a player's machine. Packaging
refuses that combination rather than letting you find out after shipping. Use `--static`, which
links the module into the player — or, if you must ship a loadable module, pass
`--entitlements` with a file granting `com.apple.security.cs.disable-library-validation`.

Notarization is a separate step, with your own credentials:

```bash
ditto -c -k --keepParent "My Game.app" MyGame.zip
xcrun notarytool submit MyGame.zip --apple-id you@example.com --team-id TEAMID --password <app-password> --wait
xcrun stapler staple "My Game.app"
```

`--universal` builds for Apple Silicon and Intel and joins them with `lipo` (it needs
`--static`, and both targets installed: `rustup target add x86_64-apple-darwin`).

Saves go to `~/Library/Application Support/<name>/saves`, and the engine's pipeline cache to
`~/Library/Caches/<name>`.

### Hot reload on Apple Silicon

Nothing to do: arm64 requires every library to be signed, so the engine re-signs its own copy of
your module ad hoc each time it loads one. `ackee build` in another terminal reloads as usual.

## The web

Shipping to a browser is the other half of this phase and lands with it; this chapter gains a
web section then.
