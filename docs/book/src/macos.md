# macOS, iPhone and iPad

Ackee runs on Macs with Apple silicon, and from one it packages games for the Mac, the iPhone and
the iPad, in Rust and C++. A game of graphs alone runs on the Mac with `ackee run`, and neither
`--target macos` nor `--target ios` packages one yet; one with
a Rust or C++ module may have graphs beside it on both.

This chapter is the machine: setting up, building, running on a device, and what a store takes.
What a game needs to be *played* on a phone or a tablet (touch, the screen, presets, heat, live
edits, purchases) is in [Phones and tablets](mobile.md).

Uploading a build to App Store Connect from `ackee` is not built yet, nor is moving parts of a game
to on-demand downloads: upload with Xcode or Transporter.

## What you need

- A Mac with Apple silicon. Intel Macs are not supported: the engine and the games it
  packages are built for Apple silicon only.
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
content and `game.toml` in `Contents/Resources`, and an `.icns` made from `[package] app_icon`
(a square PNG of 1024 pixels or more), or else from `[package] icon` (the `.ico`'s PNG images of
16 to 256 pixels). What the bundle says about the game
comes from `ackee.toml`:

```toml
[macos]
bundle_id = "com.studio.my-game"     # without one: com.example.<name>, which no store takes
version = "1.2.0"                    # what players see; 1.0 by default
build = "42"                         # 1 by default
category = "public.app-category.action-games"
```

The bundle is signed ad hoc, which runs on your own Mac. To give it to anyone else, sign it
with your Developer ID for the hardened runtime and have Apple notarize it. This is the
default way to ship a Mac game:

```bash
xcrun notarytool store-credentials ackee     # once: you sign in here, not Ackee
ackee package my_game --target macos \
    --sign "Developer ID Application: Studio (TEAMID)" --notarize ackee
```

`--notarize <profile>` zips the app, sends it with `notarytool submit --keychain-profile
<profile> --wait`, staples the ticket to the app and has Gatekeeper (`spctl --assess`) check
it. If Apple refuses it, the package fails with the issues from Apple's log. `--entitlements
<file>` adds entitlements to the signature. Your certificates and the notary credentials stay
in your keychain; Ackee only names the profile, never reads them and never signs in to an
Apple account.

### The Mac App Store

```bash
ackee package my_game --target macos --mac-app-store \
    --sign "Apple Distribution: Studio (TEAMID)" \
    --installer-sign "3rd Party Mac Developer Installer: Studio (TEAMID)" \
    --provisioning-profile ~/Downloads/My_Game_Mac_App_Store.provisionprofile
```

makes `dist/my_game-mac-app-store/<Title>.app` in the App Sandbox and, beside it,
`<Title>.pkg`, the installer package App Store Connect takes (upload it with Transporter or
`xcrun altool`). The store build is not notarized: the store signs what it ships. Without
`--entitlements` it has the sandbox alone (`com.apple.security.app-sandbox`); a file of your
own must turn the sandbox on too, or the package is refused. The provisioning profile is
copied into the bundle as `embedded.provisionprofile` without being read.

Without the identities the build is signed ad hoc and its package left unsigned, which
installs and runs only on your own Mac. That is the way to try the sandbox before you send a
build: the game's files then live in its container, `~/Library/Containers/<bundle id>/Data`,
where the paths below point inside a sandboxed app.

## Metal on Apple silicon

Every Apple GPU draws with the Full tier. What each adds on top of it is asked of the device
when the renderer starts; `cargo test -p ackee_render --test metal -- --nocapture` prints it.
An Apple M2 (macOS 26) reports:

| Capability | M2 | What it decides |
|---|---|---|
| Full tier | yes | forward and deferred, clustered lights, dynamic GI, GPU particles |
| GPU-driven meshlets | yes | compute culling and indirect draws |
| Mesh shaders | offered, not used | Metal's meshlets use the compute cull (below) |
| 64-bit atomics | yes | virtual geometry rasterized in one pass |
| Ray queries | yes | traced shadows, reflections and GI |
| Bindless materials | yes | a traced hit reads the material it lands on |
| Forced early depth | yes | texture streaming's feedback keeps the depth test first |
| ASTC and BC textures | yes | cooked textures upload as they are |
| Opacity micromaps, DLSS, Mega Geometry | no | NVIDIA's; the portable paths draw instead |

Three things make Metal draw what the other backends draw (Phase 100A2), each held by the
renderer's tests on the M2:

- **Mesh shaders are not used on Metal.** wgpu offers them on an M2, but the frames it drew
  with them lost every model drawn through meshlets. The compute cull draws the same frame, so
  Metal takes it, and the log says why.
- **`[[early_fragment_tests]]` reaches Metal**, so texture streaming's feedback keeps the depth
  test before the shader there as on Vulkan and D3D12 (a change to the engine's copy of wgpu,
  `third_party/PATCHES.md`).
- **A crossfade's dither is decided before the shading.** A model crossing between two levels
  of detail draws both, each keeping its share of a 4×4 dither. Tested after the lighting, as
  it was, the M2's Metal compiler answered as if the draw were not fading, in some builds and
  not others: the finer level drew whole and the coarser one not at all, in the forward pass
  and over the pre-pass's depth alike. Each entry point now asks first and discards where it
  always did, which changes nothing on the other backends.

## Where a game keeps things

| What | Where |
|---|---|
| saves | `~/Library/Application Support/<game>/saves` |
| settings | `~/Library/Application Support/<game>` |
| caches | `~/Library/Caches/<game>` |

On iPhone and iPad the same three live in the app's container, under `Library/Application
Support/<game>` and `Library/Caches/<game>`. A mod or DLC pack there may carry only data: one
with graphs or native libraries is refused, with the App Store's rule 2.5.2 as the reason.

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
deployment_target = "16.0"         # the default, and the oldest Ackee builds for (16.3 in C++)
purchases = false                  # true for a game with in-app purchases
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

To build and run on a connected iPhone or iPad from a terminal, name your team and a bundle id
your team can register, and let Xcode make the profile:

```text
xcodebuild -project dist/blaster-ios/blaster.xcodeproj -target blaster -sdk iphoneos \
  DEVELOPMENT_TEAM=ABCDE12345 PRODUCT_BUNDLE_IDENTIFIER=com.studio.blaster -allowProvisioningUpdates
xcrun devicectl device install app --device <device> dist/blaster-ios/build/Release-iphoneos/blaster.app
```

The first install asks the phone to turn on Developer Mode (Settings → Privacy & Security) and
to trust the Mac.

### Running on a device while you work

`ackee run --device` does all of that in one step for a development build, and stays attached:
it packages the game for the device's SDK, builds it with Xcode (the build's log goes to
`dist/<name>-ios/build/`, and only its errors to the terminal), installs it, launches it and
streams the game's log into the terminal until the game ends or you press Ctrl+C, which ends
the game too.

```text
ackee devices                                   # what this Mac can reach
ackee run games/blaster --device                # the connected iPhone or iPad, else the booted simulator
ackee run games/blaster --device="iPhone 17"    # a simulator by name (booted if it is not)
ackee run games/blaster --device=00008110-00194D403AB8401E --team ABCDE12345
ackee run games/blaster --device --frames 600   # ends the game after 600 frames
```

`--device` alone takes the one connected iPhone or iPad, or else the one booted simulator, and
asks you to name one when there are more. A device is named by its UDID or its name, as
`ackee devices` lists them (`--json` for tools). It has to be paired with the Mac, unlocked and
in Developer Mode; a phone on the same network as the Mac is reached without a cable once it
has been paired. A run waits for a locked phone to be unlocked, as iOS opens no app on one. The
first launch of a new build compiles the game's shaders (about nine seconds on an iPhone 14,
under a second after that); the startup splash shows meanwhile, and the game answers iOS
throughout, because the shaders compile on a thread of their own.

A build for a device is signed by Xcode for a team: `--team`, then `[ios] team`, then the
`ACKEE_IOS_TEAM` environment variable, with the Apple account signed in to Xcode (Xcode ▸
Settings ▸ Accounts). The device is the build's destination, so a phone or tablet the team has
not seen yet is registered on it, as Xcode's own Run does, and the profile Xcode makes
includes it; without an account in Xcode only a profile it already has is used, and a device
that profile does not list refuses the install. A game whose
bundle id is still `com.example.<name>` runs as `dev.ackee.<name>.<team>`, an id the team can
register; set `[ios] bundle_id` to run as the game itself. The run says when the game's first
frame is up. iOS lets no app quit itself, so a run given `--frames` ends the game's process
when the frames are done, which only development builds are asked to do.

**Files to and from the game.** What follows `--` goes to the game as its own arguments. On a
device the game runs in its app's `Documents`, so a file it names without a folder (a
screenshot, a trace, a report) is written there; `--pull` copies it back to
`dist/<name>-ios/pulled/` once the game ends, and `--push` puts a file there before it starts,
such as a replay for it to play. `ACKEE_LOG`, `ACKEE_RENDER_TIER`, `ACKEE_GRAPHICS` and the
engine's other switches set where `ackee` runs reach the game too.

```text
ackee run games/blaster --device --push play.ron --pull shot.png \
    -- --replay play.ron --frames 600 --screenshot shot.png
```

A run without a window (`--screenshot`, `--simulate`, `--capture`) works on a device too: iOS
lets only the app in front use the GPU, so the game shows a plain black window while the run
goes on beside it, and ends when the run does.

**The same game on the device.** `ackee parity --device` runs each sample of
`samples/parity.toml`, its Rust project and its C++ one, here and on the iPhone, the iPad or the
Simulator, with the same input and on the same tier (the Simulator's is Downlevel, so this Mac's
run is too). Two things are checked:

- **The report** the game writes at the end (where everything is, its globals, the state of its
  physics) is this Mac's, byte for byte.
- **The frame** is this Mac's to within half a level on average, with at most 0.5% of the pixels
  more than three levels off. Two Apple GPUs round a blend or a filtered fetch a level apart here
  and there; a pass that did not run is tens of levels over thousands of pixels.

What each made is kept as `<name>_<language>_device` and `<name>_<language>_host`, `.png` and
`.json`. Only a game with a scene (`[game] scene`) is packaged for iOS, so the rows of `[demo]`
projects, such as the spinner, cannot run there.

```text
ackee parity platformer starter_third_person --device=00008112-0008381602F8201E --team ABCDE12345
```

The platformer, the top-down template and the third-person one pass in both languages on the
iPhone 14 and the 12.9-inch iPad Pro.

**C++ and the last digit.** For a C++ game to come to the same numbers as a Rust one, and as itself
in a debug build, the SDK turns off fused multiply-adds (Apple's processors do them by default)
and works out a rotation's sine and cosine together, as optimized code does. Maths of your own
that calls `std::sin` and `std::cos` on the same angle may differ in the last digit between a
debug build and a release one.

In the editor, **Project → Play on Device** lists the same devices: pick one, or Play on the
Connected Device, and the build, the install and the game's log follow in the console as
`[device]` lines. Stop on Device ends the run and the game.

**On the Simulator** the game runs on the Downlevel tier: the Simulator's GPU offers 23
sampled textures a shader stage and no cube map arrays, comparison samplers or indirect draws,
which the Full tier needs. An iPhone or iPad from the A13 on runs Full. A pad connected to the
Mac reaches a game in the Simulator as a plain gamepad.

The app has one scene, as UIKit requires of an app built with the iOS 27 SDK; the Xcode
project's `main.m` puts the game's window on it. A game fills the screen, without the status
bar, and the home indicator fades until the player touches the bottom edge.

The engine reads the screen's safe area (what the notch or Dynamic Island, the rounded corners
and the home indicator leave) from the window each frame, so `safe_area()` and the input map's
on-screen controls follow the phone when it turns. A side-scroller that only makes sense held
sideways says so in `ackee.toml`, as the platformer does:

```toml
[ios]
orientation = "landscape"
```

Gameplay's clipboard is UIKit's pasteboard on iOS and iPadOS, so text the game copies pastes
into other apps and the other way round. The first paste of text another app copied makes iOS
ask the player whether the game may paste it, as it asks of every app; where the player says
no, a paste reads what the game itself last copied.

## Building on a Mac from another machine

From Windows or Linux, `--remote` builds on a Mac over SSH and brings the result back:

```text
ackee package games/blaster --target macos --remote mac-mini          # <Title>.app
ackee package games/blaster --target ios --simulator --remote mac-mini  # a Simulator .app
ackee package games/blaster --target ios --remote mac-mini            # an .ipa (needs [ios] team)
```

The host is anything `ssh` reaches (`user@host`, or a name in `~/.ssh/config`), and it must log
in with a key or an agent: the build never waits at a password prompt. The engine and the
project are copied to `~/ackee-remote` on the Mac with `rsync` (or `tar` over SSH where there is
none), and the build stays there, so a second build compiles only what changed. The Mac's
memory decides how many compile jobs run at once, two on an 8 GB Mac; `[ios] remote_jobs = 1`
sets it. The Mac is given `--chunk`, `--build-id`, `--sign` and `--entitlements` as they were given
here; notarize and make Mac App Store builds on the Mac itself. The `.app` or `.ipa` comes back to `dist/` with `build.log`, and the command prints the
build's time and peak memory.

An `.ipa` is signed on the Mac by Xcode with the `[ios] team`'s certificate and profile. They
stay on the Mac; Ackee never reads them. Run `ackee doctor ios --remote mac-mini` first to see
what the Mac is missing.

## Store screenshots

The editor's device preview renders them at the sizes App Store Connect asks for: see
[Phones and tablets](mobile.md#trying-it-in-the-editor).

## Pipelines warmed before play

On the mobile tier the renderer builds a few pipelines the first frame that needs them (a
face that talks, a character's morphing shadow), and on a phone compiling one mid-frame is a
visible hitch. Record what a level builds with a test run:

```text
ackee_player --module <built module> --scene levels/villa.scene.ron \
    --replay replays/walkthrough.ron --record-pipelines
```

That adds them to `levels/villa.scene.pipelines.ron`, beside the scene. Check the file in:
the cook packs it with the level, and every run that loads the level builds the list first, so
its first frames build none. Recording again (another replay, another tier) adds to the list.
