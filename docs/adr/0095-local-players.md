# ADR 0095: Local players as views of one input; Steam Input as a pad that answers by action

- **Status:** Accepted (Phase 60)
- **Date:** 2026-10-09

## Context

The engine had one player's worth of input: an `Input` with every key, button and pad, an input
map read against it, and "the player's pad" being whichever pad was used last. Phase 60 asked for
up to four local players, each on their own device with their own bindings and rumble, for
Steam Input, and for gyro, adaptive triggers and HD haptics where the hardware has them.
Split-screen stays rejected while there is one camera.

## Decision

### A player reads a view of the input

`Input::view(device)` is the frame's input with every other device taken away: the keyboard and
mouse without pads, or one pad as the player's pad, alone. Each local player holds a copy of the
project's input map with its own running state (contexts, triggers' memory, the player's
bindings), and reads it against their view. The action map's code is not touched to know about
players. A player is the whole map, run against less input.

The machine-wide calls are unchanged. A game that never lets players join reads input exactly
as before, and every existing replay is unchanged.

### Joining and reconnecting follow from the input

Players join on a join press from a device nobody has, while the game allows it. A lost pad
returns to its player by identity, gilrs's UUID folded to 64 bits or Steam Input's handle, or
by slot where the backend cannot say. All of it is computed from the frame's input, so a
recording of the devices is a recording of the players. Pad identities, capabilities and motion
are in recordings (format 5).

### Steam Input is a pad whose actions come from the platform

Steam Input does not report buttons; it reports the game's actions by name. Each controller
becomes a pad slot, from the last slot down, and its actions are stored with the slot. Action
resolution ORs a platform action of the same name into every action, and adds its analog value
into an axis or vector of that name. Gameplay keeps reading `Jump`, and a context is Steam's
action set: the topmost context of the local player on that controller's pad, or of the game's
own map for a pad nobody plays on (per player since 2026-10-10; at first every controller took
the game's). While Steam Input has controllers, gilrs is not polled. Steam would otherwise also
hand them over as XInput pads.

The Steam Input calls are optional symbols in the Steamworks shim, so a shim built before them
still loads, with gilrs as before. The controller layer is a trait in `ackee_platform_services`
(`ControllerInput`), with a recording implementation that tests drive.

### The extras are requests a pad may refuse

Motion, trigger effects and haptics are per-pad capabilities. A request to a pad without the
capability returns false and queues nothing, so absent hardware changes nothing. The backend that
owns the pad plays what is queued.

## Consequences

- ABI 1.41 adds eighteen calls and the `Steam` pad family. A module built against an older ABI
  sees family 5 as one it does not know, and Rust code matching `PadFamily` exhaustively needs
  the new arm.
- Cloning the input for each player each frame costs a few kilobytes per player. Four players
  is the limit.
- The Steamworks half of the Steam Input code compiles only against Valve's SDK, which CI does
  not have. It is checked by review and on a machine with the SDK, not by the test suite.
- Glyphs come from Steam as file paths outside the asset directory, which rich text draws as
  images.
