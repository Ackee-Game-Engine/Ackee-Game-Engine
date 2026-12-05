# Phones and tablets

What a game needs to be played on a phone or a tablet, and how to try it on a desktop. The
setup, the Xcode project and the builds are in [macOS, iPhone and iPad](macos.md); Android is
Phase 100B.

> **Where this stands.** Everything on this page runs today on a desktop and in the editor's
> device preview, and is tested there. The iOS runtime that fills it from the device (UIKit's
> touches and safe area, Core Motion, Core Haptics, the thermal state, StoreKit) needs an
> iPhone or iPad to verify, and is not done yet. A game written against what is here runs
> unchanged when it is.

## Touch

The fingers and the gestures they make reach a game three ways:

- **The input map**, for a game written for a pad: `Gesture(Tap)`, `Gesture(SwipeLeft)` and
  the rest as bindings, and on-screen sticks and buttons that the map's pad bindings read.
- **Gameplay code** (ABI 1.54): `touches()` and `gestures()`, in UI units as the mouse is.
- **Graph nodes** under Input / Touch.

All three are in [Input](input.md#touch). Gestures are timed by the frame clock, so a replay
recognizes the same ones, and recordings keep every finger.

## The screen

A phone's screen is not a window's rectangle: its corners are rounded, a notch or a camera
takes a bite out of its top, and the home indicator sits along its bottom. `safe_area()` says
what they leave, as insets from each edge in UI units; a UI layout anchored to its safe zone
keeps inside them on every device and orientation ([UI](ui.md)).

`orientation()` says which way up the device is held, and `set_orientation` locks the game to
portrait or landscape within what `[ios] orientation` in `ackee.toml` allows. On a desktop the
window's shape is the orientation.

## Trying it in the editor

**Show → Device** in the scene view's header plays the Game view inside a phone's or tablet's
screen: the iPhone 14 and the iPad Pro, which are the reference devices, the 6.9-inch iPhone
and the 13-inch iPad whose sizes the App Store asks screenshots in, and common Android phone
and tablet sizes. The view shrinks to the screen's shape, with the body
around it, the notch drawn and the safe area dashed, and the game is told what a device would
tell it: the screen's size, its safe area and its orientation.

- **The mouse is a finger.** A click is a tap; a drag is a swipe. The game sees no mouse.
- **Hold Option (Alt) for two fingers**, the second mirrored about the screen's centre: drag
  away from the centre to pinch out, towards it to pinch in, round it to turn. Letting the
  modifier go mid-drag keeps both fingers down.
- **Turn the Device** in the same menu turns it to the next way the game allows, never upside
  down. A game that calls `set_orientation` turns it too.
- Haptics the game plays are written to the console.

The same picture without a window, for a store screenshot or a check of a layout, numbering the
devices from 0 in the menu's order:

```bash
ackee edit samples/blaster_rust --screenshot iphone.png --play 90 --device 0
```

**Store screenshots.** With `--store`, the picture is the game alone, drawn at the device's
own pixels with no editor or device body around it, which is what App Store Connect and Google
Play take. The list holds the two sizes App Store Connect asks for: the 6.9-inch iPhone
(`--device 2`, the iPhone 16 Pro Max, 1320 × 2868) and the 13-inch iPad (`--device 3`, 2064 ×
2752). A game locked to landscape is turned, and its screenshot with it:

```bash
ackee edit samples/blaster_rust --screenshot store-iphone.png --play 300 --device 2 --store
ackee edit samples/blaster_rust --screenshot store-ipad.png --play 300 --device 3 --store
```

## Motion, haptics and permissions

`sensor(Sensor::Accelerometer)` and `sensor(Sensor::Gyroscope)` read the device's own motion
(a pad's is `pad_motion`), and `haptic(kind, intensity)` plays one of seven haptics: light,
medium and heavy impacts, success, warning and error, and a picker's tick. A desktop has
neither, and says so.

The microphone, the camera and notifications are asked for through one call:
`request_permission`. Put the reason the player is shown in `ackee.toml`; it goes into the
app's Info.plist, and a permission with no reason is never asked for (iOS would refuse to show
the prompt):

```toml
[permissions]
microphone = "Talk to your team in voice chat."
```

The system's prompt goes up only the first time. Afterwards the call answers where the
permission stands, so a game can ask where the player reaches what needs it, every frame if
that is simplest, and the player still sees one prompt. A desktop grants everything.

`lifecycle()` says whether the app is in front. `Inactive` (a call, the app switcher, a system
sheet over the game) is the moment to pause.

## Presets, heat and battery

A phone draws with one of three presets, Mobile Low, Mid and High, each a full set of
[scalability](scalability.md) values: forward lighting only, baked GI rather than dynamic,
no ray tracing, smaller shadows, and virtual geometry only on High. GLES 3 phones draw with the
Downlevel tier, and every Apple GPU with the Full tier. Which preset a device starts on comes
from `content/devices.ron`, rules matched against the GPU's name and the device's memory, and a
game can put rules of its own in front.

As the device warms, the engine steps the cost down in order: the render scale, then the
preset, then 30 frames a second. It steps back up one step at a time once the device has stayed
cooler for ten seconds, so the game does not flicker between presets at a boundary. The
player's battery saver holds the preset at Mid or below and the frame rate at 30.

On macOS and iOS the window reads the device's thermal state and Low Power Mode from
`NSProcessInfo` once a second and applies what can change while the game runs:

| State | Resolution | Frame rate |
|---|---|---|
| nominal | as the game set it | as the game set it |
| fair | at most 85% | as the game set it |
| serious | at most 70% | as the game set it |
| critical | at most 50% | 30, or the game's own lower limit |
| Low Power Mode | as the state says | 30, or the game's own lower limit |

With dynamic resolution on, its upper bound comes down; without it, the render scale does.
What the game asked for comes back once the device is nominal again. The preset steps are
logged but not yet applied: a preset is chosen at start. A replay or a run with a fixed time
step is never stepped down, so it still reproduces itself. To try a game hot without heating
the device, set `ACKEE_THERMAL_STATE` to `fair`, `serious` or `critical`.

A window on screen is paced by the swapchain's vsync, and a 30 fps limit by the player's
frame limiter; a window that is not on screen is not paced at all. Pacing to the display
through `CADisplayLink`, which knows a ProMotion screen's rate and holds a 30 fps frame to
every other refresh, is not built yet (Phase 100A12).

The budgets each reference device is held to are in `docs/perf.md`, under *Phones, tablets
and the Mac*.

## Purchases

In-app purchases go through one interface whichever store sells them, so no store's SDK is in
the engine: StoreKit 2 on Apple's devices and Google Play Billing on Android are shims loaded
beside the player, as the Steam shim is. Without one there is no store, and a purchase answers
that nothing is for sale. A test store, whose next purchase can be made to succeed, be
cancelled or fail, is what desktop runs and a game's tests use.

A purchase is never answered at once on a real store: the game asks, the store's sheet comes
up, and the outcome arrives frames later. Write the flow that way from the start.
