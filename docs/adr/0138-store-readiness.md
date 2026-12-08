# ADR 0138: Store readiness

- **Status:** Accepted for the decisions below; the measurements they set up were taken in Phase 100A23 (`docs/perf.md`)
- **Date:** 2026-12-03
- **Phase:** 100A25 to 100A28
- **Builds on:** [ADR 0016](0016-static-module-linking.md) (one binary with the modules linked in),
  [ADR 0071](0071-scalability-settings.md) (scalability settings),
  [ADR 0135](0135-touch-and-the-phone.md) (touch and the phone as a platform)

## Context

A game is ready for Apple's stores (and, in Part B, Google's) when four things are true: it can
sell what it sells without the engine carrying a store's SDK, it has the icons and launch
screen each store asks for, it plays the same on the device as on the desktop, and it keeps
within what the device can give it. Phase 100's items 100A25 to 100A28 are those four. This
records what was decided for each; whether the samples meet them is measured on the devices.

## Decision

1. **Stores are shims, never the core.** In-app purchases are one trait,
   `ackee_platform_services::purchases::Purchases`: ask for products, buy one, restore, and poll
   for what the store answered. StoreKit 2 is a shim in the app around the game: a Swift
   file `ackee package --target ios` writes into the Xcode project of a game with
   `[ios] purchases = true`, which registers itself with the player through C functions (iOS
   loads no libraries at run time, so it cannot be loaded beside the player as the Steam shim
   is, and StoreKit 2 is Swift's alone). Google Play Billing's is Part B's. The engine ships two backends: `NullPurchases` (no store: nothing is for sale, a purchase answers
   `Unavailable`) and `TestStore` (a catalogue in memory whose next purchase can be made to
   succeed, be cancelled or fail, recording every call). Every answer comes through `poll`, even
   the null store's, because every real store answers frames later; a game written against the
   null store cannot assume otherwise. Ads and push notifications will take the same shape when
   a game asks for them.
2. **App assets come from one image.** `[package] app_icon`, one square PNG of 1024 pixels or
   more, becomes the macOS `.icns` (16 to 1024 pixels at 1x and 2x) and the iOS and iPadOS icon
   set the Xcode project lists. The launch screen is a plain black storyboard written with the
   project, so the game's first frame follows it without a flash. Store screenshots are taken
   from the editor's device preview (100A18): `ackee edit --screenshot shot.png --play N
   --device N --store` renders the game alone at the device's own pixels, 1320×2868 for the
   iPhone 6.9-inch class and 2064×2752 for the 13-inch iPad, the sizes App Store Connect asks
   for. Android's adaptive icons are Part B's.
3. **Parity is checked on the device as on the desktop.** The same recorded session played in
   deterministic mode gives the same report on the simulator, on the device and on the desktop
   (100A27), as the `.app` smoke run already checks against the desktop package on the Mac.
4. **Budgets are per reference device, in milliseconds and frames per second.** `docs/perf.md`
   holds a frame-time, memory and size budget for each of the iPhone 14, the iPad Pro and the
   MacBook Pro, with the sample, tier and preset each is held to. A budget is met only for a
   ten-minute run in which the heat controller did not step the preset down. Memory budgets are
   half of what the system lets an app take, so the driver and the system keep room.
5. **The platform line says what runs.** macOS, iOS and iPadOS were to be listed as supported only
   once Part A's closing list was ticked. Two of its lines now wait on other work (the owner,
   2026-12-08: uploads to the App Store on Antwork, builds started from Windows for another
   time), and the villa misses its budget on the iPad, so the lists in the README and the book
   name the three platforms, which the samples run on, and say that the upload is not built.

## Consequences

- No store SDK, ad network or push service is linked into the engine or its player; a game
  that sells nothing ships none of their code.
- A purchase flow is testable on a desktop with the test store, in both SDKs' tests and in CI.
- The budgets are written before the devices are measured, so 100A23's rows either meet them
  or say by how much they miss; the numbers are not chosen to fit what was measured.
- The README and the book name macOS, iOS and iPadOS among the platforms, with what is missing.
