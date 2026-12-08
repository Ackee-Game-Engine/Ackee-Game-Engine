# ADR 0135: Touch and the phone as a platform

- **Status:** Accepted
- **Date:** 2026-12-03
- **Phase:** 100A20
- **Builds on:** [ADR 0123](0123-generated-abi-shims.md) (the ABI's host table),
  [ADR 0125](0125-abi-1-51.md) (graph nodes through a row's own mode),
  [ADR 0153](0153-six-things-a-game-asked-for.md) (ABI 1.53)

## Context

Phase 100 puts the engine on phones and tablets. The platform crate has had touch since 100A14:
`Touches` keeps the fingers down and recognizes taps, double taps, long presses, swipes, pinches
and rotations from them, timed by the frame clock; an input map binds `Gesture(...)`; on-screen
controls stand in for a pad's sticks and buttons. 100A16, 100A17 and 100A19 brought the rest of
what a phone says of itself: a safe area, an orientation, motion sensors, haptics, permissions
with the reason text from `ackee.toml`, and whether the app is in front.

All of that was reachable from the engine's Rust and from nowhere else. A gameplay module could
press an action from a tap, but could not ask where the finger was, keep its buttons out of the
notch, buzz on a hit, or ask for the microphone before voice chat.

## Decision

**ABI 1.54 adds eleven calls** after `clock_now` (`ACKEE_MOBILE_MINOR`):

| Call | Answers |
|---|---|
| `touch_count`, `touch(index)` | The fingers down, in the order they touched (`AckeeTouch`). |
| `gesture_next(index)` | The gestures of this frame, read from 0 until it answers false (`AckeeGesture`). |
| `safe_area` | Insets from each edge (`AckeeInsets`). |
| `orientation`, `set_orientation(lock)` | Which way up; free, portrait or landscape. |
| `sensor_read(sensor)` | The accelerometer (g) or the gyroscope (radians a second). |
| `haptic_play(kind, intensity)` | One of seven haptics. |
| `permission_request(p)`, `permission_state(p)` | The microphone, the camera and notifications. |
| `app_lifecycle_state` | Active, inactive or in the background. |

*Update 2026-12-08:* ABI 1.54 also carries six in-app purchase calls after these
(Phase 100A25, [ADR 0138](0138-store-readiness.md)), seventeen in all.

The choices behind them:

1. **Positions are UI units.** A finger, a gesture's place, a swipe's length and the safe area
   are converted as `mouse_position` converts the cursor: 720 units tall, the player's UI scale
   included. A game lays out its buttons in the units it draws them in, and a recording of a
   touch game replays in a window of another size (100A14 keeps touches in UI units for the same
   reason).
2. **Gestures are read by index, not by a callback.** `gesture_next(i)` is the pattern
   `system_query_next` set: no buffer the module has to size, and the frame's gestures are a
   list the host already holds. A gesture is one 24-byte struct for all nine kinds: its kind,
   a place, a direction (a swipe's) and one number (a swipe's length, a pinch's scale, a
   rotation's angle), rather than a union.
3. **The phone is a resource, and a desktop is a phone with nothing.** `ackee_platform::device::
   Device` holds the safe area, orientation, lock, sensor readings, a haptic queue and the
   lifecycle. The iOS layer fills it (100A7) and Android's will (100B); it takes the haptics a
   game queued each frame. A world without one answers as a desktop: no insets, no sensors, no
   haptics, active, and turned the way the window is (landscape left when the window is at
   least as wide as it is tall). A game written against the calls runs unchanged in `ackee
   run` and in the editor, and the editor's device preview (100A18) is a `Device` the editor
   fills.
4. **Permissions never loop.** `permission_request` puts up the system's prompt only for a
   permission never asked; afterwards it answers where it stands. A game may ask every frame
   and the player sees one prompt. A permission with no reason in `[permissions]` is
   unavailable, since iOS would refuse to show the prompt (and App Review would refuse the
   build). Without a `Permissions` resource, as on a desktop, everything is granted.
5. **Modes.** Reads are `parallel`; `set_orientation`, `haptic_play` and `permission_request`
   change the world or the platform and are `host`, refused in a parallel tick.
6. **`ACKEE_INPUT_DEVICE_TOUCH`** is what `last_input_device` answers after a finger touches
   down, and `input_binding_name` takes it, so prompts can switch to touch glyphs.

**Both SDKs** wrap the calls with the same names and answers (`touches`, `gestures`,
`safe_area`, `orientation`, `set_orientation`, `sensor`, `haptic`, `request_permission`,
`permission`, `lifecycle`, `has_mobile`) and answer as a desktop on a host older than 1.54.
**Graph nodes** go under Input|Touch (`touch_count`, `touch`, `gesture`) and Platform|Mobile
(`safe_area`, `device_orientation`, `set_orientation`, `sensor`, `haptic`, `request_permission`,
`permission_state`, `app_lifecycle`), each through its row's own mode, so none adds `unsafe`.

## Consequences

- A gameplay module can be written for a phone and tested on a desktop: every call has a
  desktop answer, and the probes check both.
- `probe_rust.Handheld` and the C++ probe's `CppHandheld` read every call on a phone that
  `Device` describes and report the same numbers to the bit. `probe_abi_1_53`, frozen against
  the 1.53 table, still loads and calls `clock_now` where 1.53 put it.
- The SDKs' `InputDevice` gains `Touch`. Rust code that matched on it exhaustively needs an arm
  for it.
- What fills `Device` on iOS (UIKit's safe area and orientation, Core Motion, Core Haptics,
  `UIApplication`'s state) is the iOS runtime's (100A7), and needs a device to verify.
