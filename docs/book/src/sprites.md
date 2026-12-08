# 2D games and sprites

A 2D game is a scene with a `camera_2d` and `sprite` entities. Everything else (physics,
particles, prefabs, UI, input) works the same as in 3D. `samples/blaster_rust` and
`samples/blaster_cpp` are complete 2D games.

## The 2D camera

```ron
(
    name: Some("Camera"),
    transform: (translation: (0.0, 0.0, 10.0)),
    camera_2d: Some((height: 18.0, clear_color: (0.01, 0.01, 0.03, 1.0))),
)
```

An orthographic camera looking down -Z at the XY plane. `height` is how many world units fit
vertically; the width follows the window's aspect ratio (18 units tall is 32 wide at 16:9).
Move the camera with its transform. A scene with a 3D `camera` renders that one instead.

For 2D games, set `tonemapping: false` in the scene's `environment` so sprites keep their exact
colors, and set `gravity: (0.0, 0.0, 0.0)` unless things should fall.

## Sprites

```ron
(
    name: Some("Ship"),
    transform: (translation: (0.0, -6.0, 0.0)),
    sprite: Some((
        texture: Some("textures/ship.png"),
        size: (1.6, 1.6),
        layer: 5,
    )),
)
```

| Field | Default | |
|---|---|---|
| `texture` | none | Image file; without one, a solid quad |
| `color` | `(1.0, 1.0, 1.0, 1.0)` | Linear RGBA tint (alpha fades the sprite) |
| `size` | `(1.0, 1.0)` | World units, multiplied by the transform's scale |
| `anchor` | `(0.5, 0.5)` | Pivot: `(0, 0)` bottom-left, `(0.5, 0.5)` center |
| `layer` | `0` | Higher layers draw on top; equal layers draw back to front by Z |
| `flip_x`, `flip_y` | `false` | |
| `sheet` | `(1, 1)` | The texture is a grid of frames: columns, rows |
| `frame` | `0` | Frame index, left to right, then top to bottom |
| `animations` | none | Named frame ranges |
| `play` | none | Animation to start with |
| `nine_slice` | none | Borders that keep their size as the sprite stretches ([Nine-slices](two-d.md#nine-slices)) |
| `normal_map` | none | An image [2D lights](two-d.md#2d-lights) shade the sprite by |

Sprites are drawn with alpha blending and light up the bloom when their color is above the
bloom threshold. Rotation around Z and non-uniform scale work as expected.

## Sprite sheets and animations

```ron
sprite: Some((
    texture: Some("textures/hero.png"),
    sheet: (8, 2),
    animations: [
        (name: "Idle", first: 0, last: 3, fps: 6.0),
        (name: "Run", first: 8, last: 15, fps: 12.0),
        (name: "Jump", first: 4, last: 6, fps: 10.0, looping: false),
    ],
    play: Some("Idle"),
)),
```

```rust
// Rust
ctx.play_sprite(me, "Run");            // restarts only if a different animation was playing
ctx.set_sprite_frame(me, 0);           // stops the animation on a fixed frame
ctx.set_sprite_flip(me, facing_left, false);
ctx.set_sprite_color(me, Color::rgba(1.0, 1.0, 1.0, 0.5));
```

```cpp
// C++
play_sprite(me, "Run");
set_sprite_frame(me, 0);
set_sprite_flip(me, facing_left, false);
set_sprite_color(me, ackee::Color::rgba(1.0f, 1.0f, 1.0f, 0.5f));
```

## Collisions in 2D

There are two ways to collide in 2D:

- **3D physics on a plane.** Give sprites colliders (`Ball` or thin `Cuboid`s), keep
  everything at the same Z, and use sensors with `overlaps()` for hits, as Blaster does.
- **2D physics.** For a game that simulates bodies in the plane, see
  [Tilemaps, 2D physics and 2D lights](two-d.md).
