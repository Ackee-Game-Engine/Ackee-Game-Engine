# Your first component

A **component** is a piece of gameplay attached to an entity in a scene: a player controller,
a spinning pickup, a score counter. Components have **properties** (values the editor shows and
save games keep) and **lifecycle callbacks** the engine calls.

`ackee new` creates a project with one component, `Rotator`. Here it is in both languages.

## Rust

`src/lib.rs`:

```rust
use ackee::prelude::*;

/// Rotates its entity.
#[derive(Component, Debug)]
pub struct Rotator {
    #[property]
    degrees_per_second: f32,
}

impl Default for Rotator {
    fn default() -> Self {
        Self { degrees_per_second: 45.0 }
    }
}

impl Behaviour for Rotator {
    fn on_begin_play(&mut self, ctx: &mut Context<'_>) {
        ctx.info(format_args!("Rotator started ({} deg/s)", self.degrees_per_second));
    }

    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.transform_mut().rotate_y(self.degrees_per_second.to_radians() * dt);
    }
}

ackee::module!("my_game", [Rotator]);
```

- `#[derive(Component)]` describes the type to the engine; `#[property]` marks reflected fields.
  `Default` supplies the starting values.
- `Behaviour` holds the callbacks. Every method has a default, so implement only what you need.
- `Context` is your window into the engine: the entity's transform, input, physics, sounds,
  prefabs, UI and more (see [the gameplay API](gameplay-api.md)).
- `ackee::module!` names the module and lists its components. **The list order is the update
  order.**

## C++

`src/rotator.cpp`:

```cpp
#include <ackee/ackee.hpp>

#include <numbers>

class Rotator : public ackee::Component {
    ACKEE_COMPONENT(Rotator)
public:
    ACKEE_PROPERTY(float, degrees_per_second) = 45.0f;

    void on_begin_play() override {
        ackee::log_info("Rotator started ({} deg/s)", degrees_per_second.get());
    }

    void on_tick(float dt) override {
        transform().rotate_y(degrees_per_second * std::numbers::pi_v<float> / 180.0f * dt);
    }
};
ACKEE_REGISTER(Rotator);
```

- `ACKEE_COMPONENT` and `ACKEE_REGISTER` generate the type description and the C entry points.
- `ACKEE_PROPERTY(type, name) = default;` declares a reflected property. It behaves like the
  value; use `.get()` where a plain value is needed (such as a `std::format` argument).
- Engine functions are member functions of `ackee::Component`: `transform()`, `axis("MoveUp")`,
  `spawn_prefab(...)`, and so on. They mirror the Rust `Context` methods one to one.
- `CMakeLists.txt` lists the sources in `ackee_add_module`. **The source order is the update
  order.** When one game exists in both languages, keep this list in the same order as the Rust
  `module!` list.

## Property types

| Rust | C++ |
|---|---|
| `bool` | `bool` |
| `i32`, `i64`, `u32`, `u64` | `std::int32_t`, `std::int64_t`, `std::uint32_t`, `std::uint64_t` |
| `f32`, `f64` | `float`, `double` |
| `Vec2`, `Vec3`, `Vec4`, `Quat`, `Mat4`, `Color` | `ackee::Vec2`, `Vec3`, `Vec4`, `Quat`, `Mat4`, `Color` |
| `AString`, `AssetPath`, `Entity` | `ackee::String`, `ackee::AssetPath`, `ackee::Entity` |
| `AArray<T>`, `[T; N]`, enums, structs | `ackee::Array<T>`, `std::array<T, N>`, enums, structs |

Properties can also carry options such as ranges, tooltips and replication flags. See
[Properties, functions and events](reflection.md).

## Lifecycle

| Callback | When |
|---|---|
| `on_begin_play` | Once, on the first update after the component is added |
| `on_tick(dt)` | Every frame, with the frame time in seconds |
| `on_fixed_tick(step)` | Every fixed simulation step (60 per second by default), before physics, once play has begun |
| `on_end_play` | When the entity is despawned, if play had begun |

A panic in Rust or an exception in C++ is caught at the engine boundary and logged. It never
takes the engine down.

## Put it in a scene

A new project has no scene: `ackee run` attaches its components to a spinning demo cube. To make
a real game, add a scene and point `ackee.toml` at it:

```toml
[game]
scene = "assets/level.ron"
input = "assets/input.ron"
```

```ron
// assets/level.ron
(
    entities: [
        (
            name: Some("Camera"),
            transform: (translation: (0.0, 2.0, 6.0), look_at: Some((0.0, 0.0, 0.0))),
            camera: Some(()),
        ),
        (name: Some("Sun"), transform: (rotation: (-50.0, 30.0, 0.0)), directional_light: Some(())),
        (
            name: Some("Cube"),
            mesh: Some(Cube),
            material: Some((base_color: (0.9, 0.4, 0.2, 1.0))),
            components: [(type: "Rotator", properties: { "degrees_per_second": 90.0 })],
        ),
    ],
)
```

Components are referred to by type name only (`"Rotator"`), so the same scene works with a C++
or a Rust module. [Scenes and prefabs](scenes.md) describes the format in full.
