# ADR 0056: Gamepads through gilrs, read as recorded input, and the mouse wheel

- **Status:** Accepted; on macOS and iOS the pads Apple supports are read through GameController
  since Phase 100A17, and native Steam Input came with [ADR 0095](0095-local-players.md)
- **Date:** 2026-09-28

## Context
The engine read only the keyboard and the mouse. Phase 5 left "Gamepads (gilrs)" open, and
Fogbound is going to Steam, where a large share of players will reach for a pad: menus, play,
prompts that say which button to press, and rumble all have to work with one. The mouse wheel
had a half-life too: `Input` summed it, but nothing recorded it, nothing could bind an action to
it and gameplay could not read it, so Fogbound's codex scrolled by dragging.

What constrained the design:

- **Determinism.** Every sample is checked by replaying recorded input at a fixed 60 Hz, and the
  C++ and Rust versions of a game must produce the same report byte for byte. A pad is analog and
  noisy; whatever it does has to reach gameplay through something a recording can hold.
- **The ABI only grows** ([ADR 0011](0011-abi-extension-tables.md)), and a module built against
  1.17 must still run on a 1.16 host, answering as if there were no pad.
- **Windows first.** macOS and the web are deferred (Phase 11); what builds today must still build,
  the wasm check included.
- **Steam.** With Steam Input on, which is Steam's default for PlayStation, Switch and generic pads,
  Steam hands the game a virtual Xbox 360 pad through XInput whatever is in the player's hands.
  Native Steam Input (action sets, glyphs from Steam) needs Steamworks and is out of scope.

## Decision

### gilrs reads the devices, and nothing else does
`ackee_platform` depends on gilrs 0.11 (MIT or Apache-2.0) on every target but wasm32. On Windows
its default backend is Windows.Gaming.Input, which sees Xbox pads, anything XInput (Steam Input's
virtual pads among them) and, through SDL's mapping database, most HID pads; on Linux it reads
evdev (the build needs libudev), on macOS IOKit. The wasm build has no pads until the web player
returns; gilrs's web backend is there to be switched on then.

`GamepadBackend` drains gilrs's events once a frame, before the frame runs, so that a button
pressed and released between two frames still counts as a press, and then sets every connected
pad's state from gilrs's own, so that a pad connected before the game started, or an event lost
while the window was in the background, is right within a frame. gilrs's default filters are
off: the engine applies its own deadzone, and gilrs's is per axis. A d-pad that is a hat arrives
as two axes and is turned into the four buttons.

The windowed player and the editor's play mode own a backend each. Pads are not read while the
window is out of focus (and what they held is released, as keys are), and not at all while a
recorded replay plays: a pad on the desk must not change a replay.

### One layout, named by position
Sixteen buttons: the four face buttons by compass point (`South` is A on Xbox, cross on
PlayStation, B on Nintendo), bumpers, the triggers as buttons, Select and Start, the stick clicks
and the d-pad; six axes: two sticks, up and right positive, and two triggers from 0 to 1. The
guide button is left out: Windows, the Xbox Game Bar and Steam all take it.

A pad's **family** (Xbox, PlayStation, Nintendo, or generic) is recognised from its USB vendor and
its name, and exists only for prompts. Valve's vendor id is Xbox, which is what Steam Input's
pads are. Positions never move with the family: a game that wants "confirm" on the right-hand
face button of a Nintendo pad remaps it itself.

### Deadzones in `Input`, on raw values
Pad state enters `Input` raw. Sticks get a **radial** deadzone (0.15) and an outer edge (0.95),
rescaled so that the value runs from 0 just past the deadzone to 1 at full deflection with its
direction kept; triggers a 0.05 deadzone, and a threshold (0.3, letting go 0.05 lower) past which
they are also buttons. Gameplay can change the stick deadzone and the trigger threshold
(`pad_set_deadzones`). No response curve is applied: `pad_stick` is linear past the deadzone, and
look curves, acceleration and aim assist are the game's to choose.

### The player's pad is the one used last
Up to eight pads are tracked by slot. `ACKEE_PAD_PLAYER` (0) is whichever pad was used last — a
button pressed, a stick pushed past half, a trigger pulled — which is what a single-player game
wants when a second pad is on the desk; 1 to 8 name the slots for local multiplayer. **The last
device** switches to the keyboard and mouse on a key, a mouse button, the wheel or a real mouse
movement (four counts in a frame, so a bumped desk does not), and to a pad by the same rule that
makes a pad the player's. Both follow from the input as it is applied, so a replay switches
prompts exactly where the session did.

### Bindings and the input map
`Binding` gains `PadButton(..)`, `PadAxis(axis, direction, threshold)` (a trigger or a stick
direction as a button, pressed on the frame it crosses the threshold) and `MouseWheel(Up | Down |
Left | Right)`, which is down on the frames the wheel turns and never held. `AxisBinding` gains
`analog`: pad axes with a scale, added to the keys' -1, 0 or 1 and clamped, so a keyboard and a
stick both move a player at full speed and a half-pushed stick walks. Every new field is optional,
so every existing map loads and is written back unchanged. Pad bindings read the player's pad.

### Recordings: pads and the wheel, version 2
A recording gains `pads`: connections (with the family and whether it can rumble),
disconnections, button presses and releases and raw axis values, each only when it changes. The
triggers are recorded as axes; their buttons follow from them when the recording plays, through
the same code. The mouse list gains `Wheel(dx, dy)` in lines. A file with pads in it says
`version: 2`; a file that says nothing is version 1 and means what it always did, and one that
has no pads is written exactly as version 1 wrote it, so no existing recording or checked-in
replay changes. A version newer than the engine's is refused rather than half read. Recording a
replay gives back the file it played.

### Rumble is output, and never recorded
`pad_rumble(pad, strong, weak, seconds)` replaces whatever that pad was doing (zeroes stop it).
`Input` keeps the last request per pad until the backend plays it through gilrs's force feedback
at the end of the frame; a pad without motors, a platform without force feedback, a headless run
and a replay accept it and feel nothing. Because it is output, the call's answer (false only
for a pad that is not there) is the same in all of them.

### The mouse wheel
The wheel is summed per frame in lines (notches): `y` positive for the wheel turned away from
the player. A touchpad's pixel scrolling is divided by the window's scale factor and by 40
logical pixels a line, about what a browser scrolls for a notch.

### ABI 1.17
Appended to `AckeeApi`: `pad_count`, `pad_connected`, `pad_button_down`, `pad_button_pressed`,
`pad_button_released`, `pad_axis`, `pad_stick`, `pad_family`, `pad_rumble`,
`pad_set_deadzones`, `last_input_device`, `input_binding_name` (the name of an action's or
axis's n-th binding on a device — `Space`, `MouseWheelUp`, `PadSouth`, `PadRightTrigger`,
`PadLeftStickUp`, `PadLeftStick` — which a game maps to its glyphs per family) and
`mouse_wheel`. The reads are safe in a parallel tick; rumble and the deadzones are writes and are
refused there. Both SDKs check the minor first and answer as a host without pads would.

Navigation (Phase 27, [ADR 0055](0055-navigation-meshes.md)) had planned on 1.17; this was
committed first, so navigation takes 1.18.

## Consequences
- A game plays with a pad through its input map without code, and reads pads directly when it
  keeps its own bindings, as Fogbound does. Prompts can follow the device and the family.
- Replays and parity tests cover pads and the wheel the way they cover keys; tests inject pads by
  writing a recording or calling `Input::connect_pad`, `set_pad_button` and `set_pad_axis`.
- The Linux build needs libudev's headers (`libudev-dev`), added to CI.
- gilrs and its dependencies enter the third-party notices through `Cargo.lock`.
- Nothing here has been checked with every pad on every backend: the layout depends on gilrs's
  mapping for pads that are not Xbox-class, and Nintendo pads through SDL's database report by
  position, as the layout does.

## Alternatives considered
- **XInput alone** (gilrs's `xinput` feature): four Xbox-class pads and nothing else unless Steam
  Input is on; Windows.Gaming.Input sees all of those and more.
- **SDL3's gamepad API**: the widest device support and Steam's own mappings, but a C library to
  build and ship on every platform for a feature gilrs covers well enough on Windows.
- **Steam Input** through Steamworks: action sets and Steam's own glyphs, but it needs the
  Steamworks SDK and only works under Steam. A game can add it later on top of this.
- **Deadzones in the backend**, recording the processed values: replays would then carry one
  machine's deadzone, and a setting changed in the options menu would not apply to them.
