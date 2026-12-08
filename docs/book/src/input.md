# Input

Gameplay code asks for **actions** ("Jump") and **axes** ("MoveRight") rather than keys, so
controls can change without touching code. The input map is a RON file, named by `[game] input`
in `ackee.toml`:

```ron
(
    actions: {
        "Jump": [Key(Space), PadButton(South)],
        "Fire": [Key(KeyJ), Mouse(Left), PadAxis(axis: RightTrigger)],
        "NextWeapon": [Key(KeyQ), MouseWheel(Down), PadButton(North)],
    },
    axes: {
        "MoveRight": (negative: [Key(KeyA), Key(ArrowLeft)], positive: [Key(KeyD), Key(ArrowRight)], analog: [(axis: LeftStickX)]),
        "MoveForward": (negative: [Key(KeyS), Key(ArrowDown)], positive: [Key(KeyW), Key(ArrowUp)], analog: [(axis: LeftStickY)]),
    },
)
```

Key names follow the physical key layout: `KeyA` to `KeyZ`, `Digit0` to `Digit9`, `Space`,
`Enter`, `Escape`, `ArrowUp`, `F1` to `F12`, and so on. Mouse buttons are `Left`, `Right` and
`Middle`; `MouseWheel(Up)`, `Down`, `Left` and `Right` are the wheel turned that way this frame
(pressed on every frame it turns, never held). Pad bindings are described [below](#gamepads).

```rust
// Rust
if ctx.action_pressed("Jump") { /* just pressed this frame */ }
let right = ctx.axis("MoveRight"); // -1.0 ..= 1.0
```

```cpp
// C++
if (action_pressed("Jump")) { /* just pressed this frame */ }
const float right = axis("MoveRight"); // -1.0 ..= 1.0
```

`action_down` is true while any binding is held; `action_pressed` only on the frame one is
pressed.

## Networked actions and axes

In networked play a client sends the server what its player does every tick. Only the
actions and axes listed in the map's `networked` section travel (the rest stay local, for
menus and camera controls); the server's scripts read them through the same
`action_down`, `action_pressed` and `axis` calls for the entity the client owns. See
[networking](networking.md).

```ron
(
    actions: { "Jump": [Key(Space)], "Menu": [Key(Escape)] },
    axes: { "MoveRight": (negative: [Key(KeyA)], positive: [Key(KeyD)]) },
    networked: (actions: ["Jump"], axes: ["MoveRight"]),
)
```

## Raw keys and the mouse

`key_down(Key::Space)`, `key_pressed(...)`, `mouse_down(MouseButton::Left)`,
`mouse_pressed(...)` and `mouse_position()` read devices directly. The mouse position is in
[UI units](ui.md): (0, 0) is the top-left corner and the screen is 720 units tall.
`mouse_delta()` is the raw motion a first-person camera turns with, and `mouse_wheel()` (ABI
1.17) how far the wheel turned this frame, in lines (notches): `y` positive for the wheel turned
away from the player, `x` for a tilting wheel or a touchpad's sideways scroll. A touchpad's
pixel-precise scrolling comes in fractions of a line (40 logical pixels a line), so a list that
scrolls by `mouse_wheel().y * line_height` feels right with either.

## Gamepads

Pads are read through [gilrs](https://gitlab.com/gilrs-project/gilrs): on Windows through
Windows.Gaming.Input, which sees Xbox pads, anything XInput and most other USB and Bluetooth pads;
on Linux through evdev. On a Mac, an iPhone and an iPad, Apple's GameController framework reads
the pads Apple supports (DualSense and DualShock 4, Xbox, Switch Pro and MFi pads), with their
rumble, adaptive triggers, haptics and motion; on a Mac, gilrs reads any other pad through IOKit.
Pads can come and go while the game runs; up to eight are tracked.

`cargo run -p ackee_platform --example pads` reads this machine's pads for a few seconds and
prints what the engine sees of them, a quick check that a pad is recognised.

Every pad has one layout, named by **position**:

| Button | Xbox | PlayStation | Nintendo |
|---|---|---|---|
| `South` | A | Cross | B |
| `East` | B | Circle | A |
| `West` | X | Square | Y |
| `North` | Y | Triangle | X |
| `LeftBumper`, `RightBumper` | LB, RB | L1, R1 | L, R |
| `LeftTrigger`, `RightTrigger` | LT, RT | L2, R2 | ZL, ZR |
| `Select`, `Start` | View, Menu | Share or Create, Options | -, + |
| `LeftStick`, `RightStick` (clicks) | LS, RS | L3, R3 | LS, RS |
| `DPadUp`, `DPadDown`, `DPadLeft`, `DPadRight` | d-pad | d-pad | d-pad |

The axes are `LeftStickX`, `LeftStickY`, `RightStickX`, `RightStickY` (from -1 to 1, **up and
right positive**) and `LeftTrigger`, `RightTrigger` (0 to 1).

### In the input map

- `PadButton(South)` binds a button.
- `PadAxis(axis: RightTrigger)` binds an axis pushed past a threshold one way, as a button: a
  trigger, or a stick direction (`PadAxis(axis: LeftStickY, direction: Negative, threshold:
  0.7)`). The threshold defaults to 0.5 and the direction to `Positive`. It is pressed on the
  frame the axis crosses it.
- An axis's `analog` list adds pad axes to its keys: `analog: [(axis: LeftStickX)]`, with
  `scale: -1.0` to invert one. The keys give -1, 0 or 1, the sticks their value; the sum is
  clamped, so both move the player at full speed and a half-pushed stick walks.

Pad bindings read **the player's pad**: whichever pad was used last. Maps written before pads
load unchanged.

### Reading pads directly

A game with its own rebindable controls, or its own look curve, reads the pad itself (ABI 1.17):

```rust
// Rust
use ackee::prelude::*;
let walk = ctx.pad_stick(Pad::PLAYER, PadStick::Left); // radial deadzone, no curve
let look = ctx.pad_stick(Pad::PLAYER, PadStick::Right);
let firing = ctx.pad_axis(Pad::PLAYER, PadAxis::RightTrigger) > 0.5;
if ctx.pad_pressed(Pad::PLAYER, PadButton::South) { /* jump */ }
ctx.rumble(Pad::PLAYER, 0.8, 0.3, 0.15); // heavy motor, light motor, seconds
```

```cpp
// C++
const ackee::Vec2 look = pad_stick(ackee::PadStick::Right);
if (pad_pressed(ackee::PadButton::South)) { /* jump */ }
rumble(0.8f, 0.3f, 0.15f);
```

`Pad::PLAYER` (`ackee::Pad::player()`, the default in C++) is the pad used last; `Pad::slot(n)`
names slots 0 to 7 for local multiplayer. A pad that is not there reads as nothing held.

- **Deadzones.** Sticks have a radial deadzone of 0.15, rescaled so that the value starts from
  zero just past it and reaches 1 at full deflection with its direction kept; triggers have a
  small deadzone of their own, and count as buttons (`PadButton::RightTrigger`) past 0.3.
  `set_pad_deadzones(stick, trigger)` changes both, for an options menu.
- **No curve.** `pad_stick` is linear past the deadzone. Look sensitivity, a response curve,
  turn acceleration and aim assist are the game's: the engine imposes none.
- **Rumble** replaces what the pad was doing (zeroes stop it). It is output: a pad without
  motors, a replay and a headless run accept it and feel nothing.

### Prompts

`last_input_device()` says whether the player last touched the keyboard and mouse or a pad (a
real mouse movement counts, a bumped desk does not), and `pad_family()` whose labels the pad
carries: Xbox, PlayStation, Nintendo, or generic, from the device's vendor and name.
`binding_names("Jump", InputDevice::Gamepad)` gives the names of an action's bindings on a
device (`Space`, `MouseLeft`, `MouseWheelUp`, `PadSouth`, `PadRightTrigger`, `PadLeftStickUp`,
`PadLeftStick`) for a game to turn into its glyphs.

A key prompt names the key as the player's keyboard prints it: `key_label(Key::W)` is `W` on a
QWERTY keyboard and `Z` on an AZERTY one (ABI 1.22). Key codes name a key by its place on a US
keyboard, which is what bindings should do, so the code is the same for everyone and only the
label changes. The engine asks Windows for the active layout when the window opens, and learns
from every key the player presses; a key it knows nothing about reads as its US name.

### Steam

A game that ships with the Steamworks shim (Phase 44b) and has **Steam Input** configured gets
the controllers from Steam's own layer (Phase 60b). Steam hands the game named **actions**
rather than buttons: the player, or Steam's community configurations, bind them per
controller, the Steam Deck's own controls included, and Steam draws the glyphs. The engine
turns each Steam Input controller into a pad slot, counting down from the last one, whose
actions answer to the input map's names. `action_down("Jump")` reads a Steam controller's
`Jump` action as it reads a key or a pad button, and an axis or a context's vector adds the
analog action of the same name. The topmost active input context names the action set,
`Default` without one, so the game's Steam Input configuration names its action sets after its
contexts. A controller a local player plays on follows that player's own contexts
(`player_push_context`); one nobody plays on follows the game's. Rich text's `[icon=Jump]` shows Steam's glyph on a Steam pad. `on_steam_deck()` says
whether the game runs on a Steam Deck, and the Steam Controller and the Deck report the `Steam`
pad family.

`pad_steam_input(pad)` (ABI 1.53) says whether Steam Input reads a pad, `Pad::PLAYER` for the
player's. It is true from the frame the controller connects, before the player presses
anything, so a game can choose its prompts at once: Steam's glyphs for a Steam pad, and its
own for a pad it reads itself. A settings screen can leave a Steam pad's bindings to Steam
(the player changes them in Steam's controller configuration) rather than offering button
rebinding that would not reach it. Without Steam, in `ackee run` without the shim, and with
Steam Input off for the game, it is false for every pad. A replay keeps only a Steam pad's
actions, so it knows the pad as Steam's from its first recorded action.

While Steam Input has the controllers the engine does not read pads through gilrs, which would
see the same pads again. Without Steam, or with Steam Input off for the game, Steam hands every
controller over as an **Xbox pad** through XInput, and gilrs reads it as before.

Rumble, trigger effects and haptic pulses asked of a Steam pad go to Steam. Recordings keep a
Steam pad's actions as it reported them (recording format 5), so a replay plays them back
without Steam.

### Focus and replays

Pads are not read while the window is in the background (what they held is released, as keys
are), nor while a recorded replay plays, so a pad on the desk cannot change a replay. In the
editor a pad reaches the game while it plays and its view has focus, as the keyboard does.

## Touch

On a phone, a tablet or a touchscreen, `Input::touches()` holds the fingers down (their
position, where they touched down and, where the screen measures it, their pressure) and the
gestures recognized this frame: tap, double tap, long press, swipe, pinch and rotate. Gestures
are timed by the engine's frame clock, so a replay recognizes the same ones.

A game written for a pad plays by touch through its own input map, two ways:

- **Gestures as bindings.** `Gesture(Tap)`, `Gesture(DoubleTap)`, `Gesture(LongPress)`,
  `Gesture(SwipeLeft)` (and `Right`, `Up`, `Down`), `Gesture(Pinch)` and `Gesture(Rotate)`
  press an action on the frame the gesture is recognized:

  ```ron
  "Jump": [Key(Space), PadButton(South), Gesture(Tap)],
  "Dodge": [PadButton(East), Gesture(SwipeLeft), Gesture(SwipeRight)],
  ```

- **On-screen controls.** The map's `touch_controls` declares virtual sticks and buttons, each
  standing for a pad stick or button. The map's pad bindings read them beside the player's pad,
  so `PadButton(South)` is pressed by the on-screen button and `analog: [(axis: LeftStickX)]`
  moves with the on-screen stick. Each control keeps the finger that touched it until it lifts,
  so a thumb drifting off the stick keeps steering.

  ```ron
  touch_controls: (
      sticks: [(
          stick: Left,
          place: (anchor: BottomLeft, offset: (20.0, 20.0), size: (520.0, 420.0)),
          radius: 90.0,
      )],
      buttons: [(
          button: South,
          place: (anchor: BottomRight, offset: (70.0, 60.0), size: (180.0, 180.0)),
          label: "JUMP",
      )],
  ),
  ```

  A control's `place` is in UI units (the screen is 720 tall): `size` across and down, `offset`
  in from the edges its `anchor` names (`TopLeft`, `Top`, `TopRight`, `Left`, `Center`,
  `Right`, `BottomLeft`, `Bottom`, `BottomRight`), measured from the safe area, so a control
  stays clear of a phone's notch, rounded corners and home indicator and follows the screen when
  it turns. A stick is `Floating` (the default: it centres where the thumb lands in its place) or
  `Fixed`; its `radius` is how far the thumb moves for a full push, a third of its place's
  smaller side where left out.

  The engine draws them over the game, a ring and a knob for each stick and a disc with its
  label for each button, at the layout's `opacity` (0.6 where left out). With `show: Auto`, the
  default, they show on a phone or tablet until a pad is used, and on any other machine once a
  finger touches the screen, until a key or a pad is used; `Always` and `Never` override it.
  `samples/platformer_assets/input.ron` declares a stick and a jump button.

  **The player's own layout** (Phase 100A15). The player can make the controls fainter or
  bolder, bigger or smaller, and move each one, and it is kept with their settings, so it
  outlives every save. An options screen sets it with the settings calls it already has
  (`set_setting`):

  | Setting | |
  |---|---|
  | `touch.opacity` | 0 to 1; unset, the layout's `opacity` |
  | `touch.size` | every control's size times this, 0.5 to 2; unset, 1 |
  | `touch.arrange` | 1 while the player drags the controls into place, 0 to play |
  | `touch.stick0.x`, `touch.stick0.y` | how far the first stick is moved, in UI units |
  | `touch.button0.x`, `touch.button0.y` | the same for the first button; `button1` the next |

  While `touch.arrange` is 1 the controls are drawn fully opaque, and a finger that lands on
  one carries it instead of pressing it; where it is let go is written to its `touch.*`
  settings. A control is grown about its centre and never leaves the safe area, however far it
  is dragged. Setting the offsets back to 0 puts each where the map declared it.

  A game can also build its own with `Input::set_touch_controls` (`ackee_platform::onscreen`),
  with swipe areas for looking or aiming; those it places and draws itself.

The player's device (`Input::last_device`) is `Touch` from the moment a finger touches down,
so prompts can show touch rather than pad glyphs.

Recordings (format 8) keep every finger's events in UI units, as they keep the cursor, so a
replay touches the same places in a window of another size, and gestures and on-screen
controls come out the same.

### From gameplay code

Gameplay reads the fingers and gestures in UI units, as it reads the mouse (ABI 1.54):

```rust
// Rust
for gesture in ctx.gestures() {
    if let ackee::Gesture::Swipe { direction, .. } = gesture {
        dash(direction);
    }
}
if let Some(finger) = ctx.touches().first() {
    aim_at(finger.position);
}
```

```cpp
// C++
for (const ackee::Gesture& gesture : gestures()) {
    if (gesture.is_swipe()) {
        dash(gesture.direction);
    }
}
```

The same version brings what else a phone has. Each answers on a desktop as a desktop is: no
insets, no sensors, no haptics, everything granted, always in front.

| Call | What it says |
|---|---|
| `safe_area()` | What the notch, the rounded corners and the home indicator leave, as insets from each edge in UI units. Keep buttons and text inside it. |
| `orientation()`, `set_orientation(lock)` | Which way up the device is held; free, portrait or landscape, within what `[ios] orientation` allows. On a desktop, the window's shape. |
| `sensor(Sensor::Accelerometer)`, `sensor(Sensor::Gyroscope)` | The device's own motion, in g and radians a second (a pad's is `pad_motion`). |
| `haptic(kind, intensity)` | Light, medium or heavy impacts; success, warning and error; and a selection tick. |
| `request_permission(p)`, `permission(p)` | The microphone, the camera and notifications. The system's prompt goes up only for a permission never asked, so a game can ask where the player reaches what needs it; asking again after a no answers `Denied`. A permission `ackee.toml` gives no reason for in `[permissions]` is `Unavailable`. |
| `lifecycle()` | `Active`, `Inactive` (a call or the app switcher over the game: pause it) or `Background`. |

`last_input_device()` answers `Touch` after a finger touches down. Graphs have the same as nodes
under **Input / Touch** and **Platform / Mobile**.

## Local players

Up to four people can play at one machine, each on their own device: the keyboard and mouse
together are one device, and each pad another. Split-screen is not part of this; the players
share the screen.

Joining is off until the game turns it on. While it is on, a device nobody has joins by pressing
South or Start on a pad, or Enter on the keyboard; the press that joins is not also an action
of the player who joined. Players are numbered from 0 in the order they joined.

```rust
// Rust
ctx.set_players_joining(true);
for player in 0..ctx.player_count() {
    let walk = ctx.player_axis(player, "MoveRight");
    if ctx.player_action_pressed(player, "Jump") {
        // player `player` jumps
    }
}
```

```cpp
// C++
set_players_joining(true);
for (std::uint32_t player = 0; player < player_count(); ++player) {
    const float walk = player_axis(player, "MoveRight");
    if (player_action_pressed(player, "Jump")) { /* ... */ }
}
```

Each player reads only their own device, through their own copy of the input map. They have
their own input contexts (`player_push_context`), and their own bindings: `player_rebind`
binds what their device pressed, kept in `bindings.<n>.ron` beside player 0's `bindings.ron`.
`player_rumble` rumbles a player's pad. `player_info` says which device a player has.
`player_events` lists who joined, whose pad went, whose came back and who was removed
(`remove_player`) this frame.

A pad that disconnects leaves its player waiting (`lost`), reading nothing. When it comes back
it is theirs again, whichever slot it lands in: the engine knows a pad by its identity where the
backend can say (gilrs's UUID, Steam Input's handle), and otherwise by its slot. The calls
without a player (`action_down`, `axis`) still read every device together, so a game that never
lets anyone join reads input as it always did. Everything here follows from the devices' input,
so a recording replays the players.

The demo has a couch: with two pads, the second to join gets a robot of its own, and the first
robot answers to player 0 alone (`samples/demo_assets/replays/couch.ron`).

## Motion, adaptive triggers and haptics

Some pads have more than buttons and sticks: motion sensors (DualShock 4 and DualSense, Switch
Pro, Steam Controller and Steam Deck), triggers that push back (DualSense), and voice-coil
haptics. `pad_capabilities(pad)` says which a pad has. `pad_motion(pad)` reads its gyroscope
(radians a second) and accelerometer (metres a second squared, gravity included).
`set_trigger_effect(pad, right, effect)` sets a feedback, weapon or vibration effect, and
`haptic_pulse(pad, right, strength, seconds)` plays a short pulse. A pad without the hardware
says so, and asking it changes nothing. The extras come through Steam Input, and on macOS and
iOS through GameController, which plays rumble and pulses through the pad's own haptics and
trigger effects through a DualSense's adaptive triggers; gilrs reports none of them.

## Typed text

A text field reads `input_text()`: what the player typed this frame, from the keyboard and the
input method editor, as UTF-8 (ABI 1.22). Control characters are not in it — Backspace, Enter and
the arrows are keys, read with `key_pressed` — so a field appends the text and handles the keys
itself.

```rust
// Rust
if self.focused {
    self.name.push_str(&ctx.input_text());
    if ctx.key_pressed(Key::Backspace) {
        self.name.pop();
    }
}
```

```cpp
// C++
if (focused) {
    name += input_text();
    if (key_pressed(ackee::Key::Backspace) && !name.empty()) {
        name.pop_back();
    }
}
```

`set_text_capture(true)` turns the IME on while the field has focus and `set_text_capture(false)`
turns it off when it loses it. It is off until a game asks, and should be off during play: an
active Japanese or Chinese IME takes the keys a game moves with, composing WASD into text instead
of passing it on. The window applies the change at the end of the frame. What the IME composes
is in `input_text()` once the player commits it. Since ABI 1.51 `input_composition()` reads what
is being composed, to draw at the caret, `set_ime_area(...)` says where the candidate window
goes, and `clipboard()` and `set_clipboard(...)` paste and copy. The [widget kit](ui.md)'s text
field does all of this for you.

## An action's bindings

An options menu reads and sets an action's bindings with `input_bindings` and
`set_input_bindings` (ABI 1.49), by context (`""` for the map's own actions) and action:

```rust
use ackee::{InputBinding, Key, PadAxis};
let keys = ctx.input_bindings("on_foot", "jump"); // the player's own, or the map's
ctx.set_input_bindings(
    "on_foot",
    "jump",
    &[
        InputBinding::Key(Key::Space),
        InputBinding::PadAxis { axis: PadAxis::LeftY, negative: false, threshold: 0.8 },
    ],
);
```

```cpp
const std::array<ackee::InputBinding, 1> space{ackee::InputBinding::key(ackee::Key::Space)};
set_input_bindings("on_foot", "jump", space);
```

A binding is a key, a mouse button, the wheel turned one way, a pad button, or a pad axis pushed
one way past a threshold. (A gesture bound in the map is not among those the SDKs read or set.)
The bindings set are the player's, kept with their others in
`bindings.ron` beside the settings and recorded with a replay; `reset_binding` puts the map's
back. Breachline's controls menu is built on these: two keys an action, Apply, and a key taken
from whichever action had it.

## Recording and replaying

```bash
target/debug/ackee run my_game --record session.ron
```

```bash
target/debug/ackee run my_game --replay session.ron
```

A recording lists key events by frame number, what the mouse did (where the cursor went,
how far the mouse itself moved, which is what `mouse_delta` reads while the cursor is captured,
its buttons and its wheel), what each pad did and what touched the screen.

```ron
(
    events: [
        (frame: 300, key: Escape, down: true), (frame: 302, key: Escape, down: false),
    ],
    mouse: [
        (frame: 20, input: Move(x: 640.0, y: 369.0)),
        (frame: 22, input: Button(button: Left, down: true)),
        (frame: 24, input: Button(button: Left, down: false)),
        (frame: 200, input: Motion(dx: -150.0, dy: 20.0)),
        (frame: 240, input: Wheel(dx: 0.0, dy: -1.0)),
        (frame: 320, input: Leave),
    ],
)
```

A recording with a pad in it is format version 2:

```ron
(
    version: 2,
    events: [],
    pads: [
        (frame: 0, pad: 0, input: Connected(family: Xbox, rumble: true)),
        (frame: 0, pad: 0, input: Axis(axis: LeftStickY, value: 1.0)),
        (frame: 45, pad: 0, input: Button(button: South, down: true)),
        (frame: 47, pad: 0, input: Button(button: South, down: false)),
        (frame: 90, pad: 0, input: Axis(axis: RightTrigger, value: 0.8)),
    ],
)
```

Pads are recorded by slot as they arrive and go, with each button press and release and each
axis's raw value when it changes; the deadzones are applied as the recording plays, through the
same code as live input. Triggers are recorded as axes.

Typed text is format version 3: each frame's text, as `input_text` read it, so a replay types
exactly what the player typed.

Four more versions each add one thing: 4 the player's own [bindings](#an-actions-bindings), 5 a
[Steam](#steam) pad's actions, 6 what an input method was composing, and 8 the
[touches](#touch).

The wall clock is format version 7: what `clock()` answered each time the answer changed, from
the first frame the game read it (`clock: [(frame: 12, unix_seconds: 1796081400,
utc_offset_seconds: -18000)]`), so a replay of a game that stamps its saves stamps them the
same. A recording of a game that never reads the clock has none and is written as before
([The gameplay API](gameplay-api.md#the-date-and-time)).

```ron
(
    version: 3,
    events: [(frame: 40, key: Enter, down: true), (frame: 41, key: Enter, down: false)],
    text: [(frame: 12, text: "Ad"), (frame: 13, text: "a")],
)
```

A file names its version only when it has what that version added, so a recording without text
is written exactly as version 2 (with pads) or version 1 (without) wrote it. A file without
`version` is version 1 and has no pads; every older version still replays, and one from a newer
engine is refused. Tests inject pads the same way, or through
`Input::connect_pad`, `set_pad_button` and `set_pad_axis`.

A cursor position is in [UI units](ui.md) - 720 tall, (0, 0) at the top left - which is
what gameplay reads and what a menu is laid out in, so a recording made in one window plays
in any window of the same shape, and one can be written by hand from a menu's own
coordinates. A run without a window (`--simulate`, `--screenshot`) takes the size it renders
at, or 1280 by 720 where it renders nothing. A recording with no `mouse` in it is one from
before there was one, and means what it always did. During a replay the engine runs at a fixed 60 Hz
step, so physics, randomness and gameplay play out exactly the same way on any machine. The
sample tests use this to check that the C++ and Rust versions of a game behave identically.
