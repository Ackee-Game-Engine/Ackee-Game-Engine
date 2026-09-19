# Input

Gameplay code asks for **actions** ("Jump") and **axes** ("MoveRight") rather than keys, so
controls can change without touching code. The input map is a RON file, named by `[game] input`
in `ackee.toml`:

```ron
(
    actions: {
        "Jump": [Key(Space)],
        "Fire": [Key(KeyJ), Mouse(Left)],
    },
    axes: {
        "MoveRight": (negative: [Key(KeyA), Key(ArrowLeft)], positive: [Key(KeyD), Key(ArrowRight)]),
        "MoveForward": (negative: [Key(KeyS), Key(ArrowDown)], positive: [Key(KeyW), Key(ArrowUp)]),
    },
)
```

Key names follow the physical key layout: `KeyA` to `KeyZ`, `Digit0` to `Digit9`, `Space`,
`Enter`, `Escape`, `ArrowUp`, `F1` to `F12`, and so on. Mouse buttons are `Left`, `Right` and
`Middle`.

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

## Recording and replaying

```bash
target/debug/ackee run my_game --record session.ron
```

```bash
target/debug/ackee run my_game --replay session.ron
```

A recording lists key events by frame number, and what the mouse did: where the cursor
went, how far the mouse itself moved (which is what `mouse_delta` reads while the cursor is
captured), and its buttons.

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
        (frame: 320, input: Leave),
    ],
)
```

A cursor position is in [UI units](ui.md) - 720 tall, (0, 0) at the top left - which is
what gameplay reads and what a menu is laid out in, so a recording made in one window plays
in any window of the same shape, and one can be written by hand from a menu's own
coordinates. A run without a window (`--simulate`, `--screenshot`) takes the size it renders
at, or 1280 by 720 where it renders nothing. A recording with no `mouse` in it is one from
before there was one, and means what it always did. During a replay the engine runs at a fixed 60 Hz
step, so physics, randomness and gameplay play out exactly the same way on any machine. The
sample tests use this to check that the C++ and Rust versions of a game behave identically.
