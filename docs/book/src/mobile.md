# Phones and tablets

What a game needs to be played on a phone or a tablet, and how to try it on a desktop. The
setup, the Xcode project and the builds are in [macOS, iPhone and iPad](macos.md); Android is
Phase 100B.

> **Where this stands.** Everything on this page runs on a desktop and in the editor's device
> preview, and is tested there. On iOS the device fills it: UIKit's touches, safe area,
> orientation, keyboard and lifecycle, Core Motion's sensors, UIKit's haptics and the thermal
> state, checked on an iPhone 14 and a 12.9-inch iPad Pro (M2) with
> `samples/handheld_rust`, which logs what the device says once a second.

## Touch

The fingers and the gestures they make reach a game three ways:

- **The input map**, for a game written for a pad: `Gesture(Tap)`, `Gesture(SwipeLeft)` and
  the rest as bindings, and on-screen sticks and buttons that the map's pad bindings read.
- **Gameplay code** (ABI 1.54): `touches()` and `gestures()`, in UI units as the mouse is.
- **Graph nodes** under Input / Touch.

All three are in [Input](input.md#touch). Gestures are timed by the frame clock, so a replay
recognizes the same ones, and recordings keep every finger.

The platformer and the third-person and top-down templates show the first way: their input maps
declare on-screen sticks and buttons, which a phone shows and a desktop does not.

## The screen

A phone's screen is not a window's rectangle: its corners are rounded, a notch or a camera
takes a bite out of its top, and the home indicator sits along its bottom. `safe_area()` says
what they leave, as insets from each edge in UI units; a UI layout anchored to its safe zone
keeps inside them on every device and orientation ([UI](ui.md)).

`orientation()` says which way up the device is held, and `set_orientation` locks the game to
portrait or landscape within what `[ios] orientation` in `ackee.toml` allows. On a desktop the
window's shape is the orientation. On iOS the orientation is the window's scene's, and the lock
is asked of the scene as it changes. An iPad turns as the system says while the game may share
its screen with another app, which every app does on iPadOS, so a lock there holds only on an
iPhone; lay a game out for both shapes on an iPad.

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

## Live link: edits on the device

```bash
ackee run my_game --device --live
```

runs the game on the phone, tablet or Simulator and keeps it in step with the project. What you
save shows there a second or two later, with no new build and no reinstall:

- a scene (the level starts again), a material, a texture, a model or a UI layout;
- a gameplay graph, with its components' state kept, as on a desktop.

Rust and C++ modules are linked into an iOS app, which may load no others, so a change to one
needs a new run. If the link drops (the cable, the Wi-Fi, the app in the background) it connects
again by itself, and sends everything saved since the run began.

Any editor will do, Ackee's or a text editor: what counts is the file being saved. It works by
cable and over Wi-Fi, through the connection Xcode keeps to a paired device.

An AI assistant's live tools can look at the device's game too: the MCP tool `game.device` points
`game.state`, `game.set_property`, `game.call_function` and the others at it, so a value can be
tuned on the phone while you hold it.

The game takes nothing from anyone without the run's own token, which `ackee run` makes new each
time, and listens only in a run started with `--live`.

## Motion, haptics and permissions

`sensor(Sensor::Accelerometer)` and `sensor(Sensor::Gyroscope)` read the device's own motion
(a pad's is `pad_motion`), and `haptic(kind, intensity)` plays one of seven haptics: light,
medium and heavy impacts, success, warning and error, and a picker's tick. A desktop has
neither, and says so.

On iOS the sensors are Core Motion's, at 60 readings a second, in the device's own axes: x to
the right of the screen held upright, y to its top and z out of it, so a phone lying on its
back reads about (0, 0, -1) g. The haptics are UIKit's feedback generators, the impacts at the
intensity asked for. No iPad has haptics: there `haptic` answers false and plays nothing, and
a game can ask once and leave its haptics out of its options.

A text field that takes focus brings up the on-screen keyboard where the device has no
keyboard of its own, and takes it down when it lets go; the typed text arrives as the
desktop's does, and so does what an input method is composing (Japanese kana before they are
converted, a pinyin syllable), as `input_composition` with its caret, for the field to draw
in place. Delete and Return are the Backspace and Enter keys. A field that lets go while
something is being composed drops it, as a desktop IME that is turned off does. The
keyboard's height is logged as it comes and goes.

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

Off the screen (`Background`) nothing runs: the game's clock stops, and iOS may end the app
without another word. So as it leaves, the engine saves the game to the slot `background`, with
the player's settings and any save still being written; a game that wants to go on where the
player left loads that slot when it starts. Audio stops for a call and comes back after it.

## Presets, heat and battery

A phone draws with one of three presets, Mobile Low, Mid and High, each a full set of
[scalability](scalability.md) values: baked GI rather than dynamic,
no ray tracing or motion blur, and smaller shadows with plain edges.
Each draws at a share of the screen, and at no more than 1.7, 2.2 or 2.4 million pixels. GLES 3 phones draw with the
Downlevel tier, and every Apple GPU with the Full tier. Which preset a device should start on
is in `content/devices.ron`, rules matched against the GPU's name and the device's memory, which
a game can put rules of its own in front of. A game's rules are a `devices.ron` at
its assets' root. The preset is where the game starts: the player's own settings and graphics
settings gameplay sets by name come after it. `ACKEE_MOBILE_PRESET=mobile_low` (or `mobile_mid`,
`mobile_high`) picks one by hand, on a desktop too.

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
What the game asked for comes back once the device is nominal again. On a phone or tablet the
preset steps down too, one step when serious and to Low when critical. A replay or a run with a fixed time
step is never stepped down, so it still reproduces itself. To try a game hot without heating
the device, set `ACKEE_THERMAL_STATE` to `fair`, `serious` or `critical`.

### Keeping to the frame rate

A frame at 60 a second has 16.7 ms, and a phone's GPU spends most of it on the surfaces the
player sees. What it costs to draw one depends on what the scene has, whether or not the player
notices:

- **Plain scenes are cheapest by far.** A material with no layers (clear coat, sheen), scattering,
  relief or detail normal, in a scene with no toon shading, decals, surface weather or dynamic
  GI, draws with a forward shader that leaves the code for all of those out. With no lamps,
  reflections or cloud shadows either, it draws with one smaller still.
- **One of those in the frame is paid for across it.** A single decal puts every surface back on
  the whole shader, and one lamp puts them on the middle one. A lamp that only lights a corner
  may be worth baking.
- **A spot light's shaft in fog** is worked out at every pixel it crosses. The villa's one lamp
  takes 7.6 ms of an iPad's frame.
- **Full-screen effects** (depth of field, ambient occlusion, screen-space reflections) each read
  the whole picture several times.

`ackee run --device --pull run.ackt -- --frames 1500 --trace run.ackt` records a run, and
`ackee trace info run.ackt` says what it kept to. Read **how many frames were shown in how long**,
not the frame time: a phone slows its GPU down to what the display needs. Figures for the
reference devices are in `docs/perf.md`.

### Frame pacing

A frame rate limit at or above the display's rate is left to V-Sync. Below it, on macOS 14 and
later and on iOS, a window on screen waits for the display's refreshes rather than the clock:
a `CADisplayLink` on a thread of its own, asked for the limit's rate (on a ProMotion screen,
the system picks the refreshes that make it), starts each frame on the link's tick. Each
frame is also presented to stay on screen at least the limit's interval less half a refresh
(Metal's `presentDrawable:afterMinimumDuration:`). That second half is what keeps 30 frames a
second at two refreshes each. Without it, a frame the GPU finishes just before a refresh and
the next just after are shown one refresh and three apart, though they started evenly.

Where the link cannot hold the limit, the clock does, as on every other platform: a limit
that is not a whole number of the link's ticks (45 on a 60 Hz screen), a window that is
hidden or on no screen, and the driver's low latency mode. A replay or a fixed time step is
paced by nothing, as before. `ACKEE_DISPLAY_LINK=off` turns the link off, to compare.

On a 60 Hz MacBook Pro (M2), the spinner at 30 frames a second showed 270 of 274 frames for
exactly two refreshes, against 171 of 216 before. At 60, 369 of 371 frames were shown for
one refresh each. The figures are in `docs/perf.md`.

The budgets each reference device is held to are in `docs/perf.md`, under *Phones, tablets
and the Mac*.

## Progress in iCloud

A game that keeps its progress in the player's settings can have them kept in iCloud, so the
player finds them on their other devices and after deleting the app:

```toml
[platform.icloud]
most = ["game.*.score"]        # the greater value is kept: `*` is any one part of a name
least = ["game.*.time"]        # the lesser
bits = ["game.owned"]          # both values' bits
together = ["game.resume"]     # names starting like this come from one device
local = ["audio"]              # names starting like this stay on the device
```

Where two devices changed a setting, the later change is kept, but for those. What is under
`device.` and the graphics settings stay on the device. The app is signed for iCloud's key-value
storage, which holds 1 MB, so Xcode's team must be able to add iCloud to the app's id.

Settings from another device come before the game starts. They also come while it runs, as soon as
iCloud has them and the game says nothing in its hands would contradict them, as on a title
screen:

```rust
ctx.set_global("cloud.ready", if on_title { 1.0 } else { 0.0 });
if ctx.global("cloud.arrived") != self.arrived {
    self.arrived = ctx.global("cloud.arrived");
    self.load_progress(ctx);
}
```

## Purchases

In-app purchases go through one set of calls whichever store sells them, and no store's SDK is in
the engine. On iOS the store is the App Store, through a StoreKit 2 shim the Xcode project gets
when the game says it sells:

```toml
[ios]
purchases = true
```

The products themselves are set up in App Store Connect, under the game's bundle id.

A store answers later: the game asks, the store's sheet comes up, and the outcome arrives frames
after. So ask, and take what the store said every frame, in one component of the game's:

```rust
fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
    while let Some(event) = ctx.next_purchase_event() {
        match event {
            PurchaseEvent::Product { product, title, price, .. } => self.list(product, title, price),
            PurchaseEvent::Purchased { product, transaction } => {
                self.grant(&product);
                ctx.finish_purchase(&transaction);
            }
            PurchaseEvent::Restored { product } => self.grant(&product),
            _ => {}
        }
    }
}
```

- `request_products` asks the store's titles and prices, in the player's own currency. Show
  those, never a price of your own.
- `buy_product` puts up the store's sheet.
- `finish_purchase` tells the store the player has what they paid for. Until it is told, the
  store hands the purchase over again at each start, so a crash in between loses nothing: grant
  and save first, finish last.
- `restore_purchases` asks what the player owns, for a new device. Apple wants a button for it.

C++ has the same calls (`next_purchase_event` gives a `PurchaseEvent` with a `kind`), and graphs
have nodes under Platform / Purchases.

Without a store nothing is for sale: a purchase comes back `Unavailable`, and a list of products
is empty. To try a game's shop anywhere, name what a test store should sell:

```bash
ACKEE_TEST_STORE=remove_ads,coins:consumable ackee run my_game
```
