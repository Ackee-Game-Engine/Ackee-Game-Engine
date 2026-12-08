# Properties, functions and events

Reflected properties are what the engine can see of a component: the inspector shows them,
scenes and saves store them, and hot reload keeps their values. Functions and events let the
engine, other components (in either language), visual scripts and networking call into a
component by name.

## Property types

| Type | Rust | C++ |
|---|---|---|
| Numbers, `bool` | `i32`, `i64`, `u32`, `u64`, `f32`, `f64`, `bool` | `std::int32_t`, ..., `float`, `double`, `bool` |
| Vectors and colors | `Vec2`, `Vec3`, `Vec4`, `Quat`, `Mat4`, `Color` | `ackee::Vec2`, `Vec3`, `Vec4`, `Quat`, `Mat4`, `Color` |
| Text | `AString` | `ackee::String` |
| Asset path | `AssetPath` | `ackee::AssetPath` |
| Entity | `Entity` | `ackee::Entity` |
| Enum | `#[derive(ackee::Enum)] #[repr(i32)] enum` | `enum class : std::int32_t` plus `ACKEE_ENUM` |
| Struct | `#[derive(ackee::Struct)] struct` | `struct` with `ACKEE_STRUCT` |
| Dynamic array | `AArray<T>` | `ackee::Array<T>` |
| Fixed array | `[T; N]` | `std::array<T, N>` (through an alias) |

`AString` and `ackee::String` work like `String` and `std::string`, and `AArray` and
`ackee::Array` like `Vec` and `std::vector`. Their contents live in memory the engine
allocates, so the engine can write them into your component (after a hot reload, from a scene
or a save) and your component frees them, or the other way round. Arrays can hold any property
type except arrays. Elements the engine creates start as zero bytes, which every property type
handles.

Entity references are stored in scenes and saves by the target's scene id (see
[Scenes](#scenes)).

```rust
use ackee::prelude::*;

#[derive(ackee::Enum, Clone, Copy, PartialEq)]
#[repr(i32)]
pub enum Mood {
    Calm = 0,
    Angry = 3,
}

#[derive(ackee::Struct, Default)]
pub struct Stats {
    #[property(range(0.0, 100.0))]
    health: f32,
    title: AString,
}

#[derive(Component, Default)]
pub struct Inventory {
    #[property(tooltip = "Who owns it", category = "Identity")]
    owner: AString,
    #[property]
    items: AArray<AString>,
    #[property(replicated, notify = on_mood)]
    mood: Mood,
    #[property]
    stats: Stats,
    #[property(transient)]
    cache: u32,
}
```

```cpp
enum class Mood : std::int32_t { Calm = 0, Angry = 3 };
ACKEE_ENUM(Mood, Calm, Angry);   // at global namespace scope, every enumerator

struct Stats {
    ACKEE_STRUCT(Stats)
    ACKEE_PROPERTY(float, health, ackee::range(0.0, 100.0)) = 100.0f;
    ACKEE_PROPERTY(ackee::String, title);
};

class Inventory : public ackee::Component {
    ACKEE_COMPONENT(Inventory)
public:
    ACKEE_PROPERTY(ackee::String, owner, ackee::tooltip("Who owns it"), ackee::category("Identity"));
    ACKEE_PROPERTY(ackee::Array<ackee::String>, items);
    ACKEE_PROPERTY(Mood, mood, ackee::replicated, ackee::notify("on_mood")) = Mood::Calm;
    ACKEE_PROPERTY(Stats, stats);
    ACKEE_PROPERTY(std::uint32_t, cache, ackee::transient) = 0;
};
ACKEE_REGISTER(Inventory);
```

`ACKEE_PROPERTY` is a macro, so a type with a comma (`std::array<int, 3>`) needs an alias
(`using Slots = std::array<int, 3>;`).

## Property options

| Rust `#[property(...)]` | C++ | Effect |
|---|---|---|
| `range(min, max)` | `ackee::range(min, max)` | Limits in the inspector |
| `step = x` | `ackee::step(x)` | Drag increment in the inspector |
| `tooltip = "..."` | `ackee::tooltip("...")` | Inspector tooltip |
| `category = "..."` | `ackee::category("...")` | Groups properties in the inspector |
| `read_only` | `ackee::read_only` | Shown but not editable |
| `hidden` | `ackee::hidden` | Not shown |
| `transient` | `ackee::transient` | Not saved and not kept across hot reloads |
| `save_game` | `ackee::save_game` | Saved in save games |
| `replicated` | `ackee::replicated` | Sent to clients (networking) |
| `notify = f` | `ackee::notify("f")` | Replicated; calls the function `f` when a new value arrives |
| `quantize(min, max, bits)` | `ackee::quantize(min, max, bits)` | Packing for replication |

## Functions

Mark methods that the engine, other components and visual scripts may call:

```rust
#[ackee::functions]
impl Inventory {
    #[function(graph)]
    fn add_item(&mut self, ctx: &mut Context<'_>, name: &str, count: i32) -> i32 {
        self.items.push(AString::from(name));
        ctx.emit_event("item_added", &[Value::String(name), Value::I32(count)]);
        self.items.len() as i32
    }

    #[function(pure, graph)]
    fn total(&self) -> i32 { ... }
}
```

```cpp
    std::int32_t add_item(std::string_view name, std::int32_t count) {
        items->push_back(ackee::String(name));
        emit_event("item_added", name, count);
        return static_cast<std::int32_t>(items->size());
    }
    std::int32_t total() const;

    ACKEE_FUNCTIONS(
        ACKEE_FUNCTION(add_item, ackee::graph, ackee::params("name", "count")),
        ACKEE_FUNCTION(total, ackee::pure, ackee::graph))
```

In Rust the `ctx` parameter is optional. C++ can't see parameter names, so name them with
`ackee::params`; keep them equal to the Rust names when you write a component in both languages.

Parameters and results can be numbers, `bool`, vectors, `Quat`, `Color`, entities and enums;
parameters can also be text (`&str` or `String` in Rust, `std::string_view` or `std::string` in
C++). Options: `pure`, `graph`, `server`, `client`, `multicast` and `reliable` (the last four
are for networking).

## Events

Declare the events a component emits, then emit them from any callback or function:

```rust
#[derive(Component, Default)]
#[event(item_added(name: &str, count: i32), mood_changed(mood: Mood))]
pub struct Inventory { ... }
```

```cpp
    ACKEE_EVENTS(
        ACKEE_EVENT(item_added, ackee::param<std::string_view>("name"), ackee::param<std::int32_t>("count")),
        ACKEE_EVENT(mood_changed, ackee::param<Mood>("mood")))
```

The engine checks the arguments and delivers events after the script update. Engine code can
subscribe with `ScriptHost::subscribe` or collect them with `ScriptHost::take_events`.

## Calling other components

| Rust | C++ | |
|---|---|---|
| `ctx.call_function(e, "Door", "open", &[Value::F32(2.0)])` | `call_function(e, "Door", "open", 2.0f)` | Calls a function; returns its result |
| `ctx.field(e, "Door", "owner")` | `get_field(e, "Door", "owner")` | Reads a property |
| `ctx.set_field(e, "Door", "gold", Value::I64(5))` | `set_field(e, "Door", "gold", std::int64_t{5})` | Writes a property |

The component may be written in either language. A component can't call itself (or read its own
fields) this way while one of its callbacks is running; call the method directly instead.

`field` and `set_field` also reach the engine's own components:

| Component | Fields |
|---|---|
| `Transform` | `translation`, `rotation` (quaternion), `scale` |
| `Name` | `name` |
| `Camera` | `fov_degrees`, `near`, `far`, `clear_color`, `active`, and the [lens](rendering.md#a-physical-camera)'s `focus_distance`, `aperture`, `focal_length` and `exposure_compensation` |
| `CineCamera` | `rail_position`, `crane_yaw`, `crane_lift`, `crane_arm`, `focus_offset`, `shake_scale` ([Sequences](sequences.md)) |
| `Camera2d` | `height`, `clear_color`, `active` |
| `DirectionalLight` | `color`, `intensity`, `ambient`, `shadows`, `sun`, `moon` |
| `PointLight` | `color`, `intensity`, `range`, `shadows` |
| `SpotLight` | `color`, `intensity`, `range`, `inner_degrees`, `outer_degrees`, `shadows`, `volumetric` |
| `Sprite` | `color`, `size`, `anchor`, `layer`, `flip_x`, `flip_y` |
| `ParticleEmitter` | `emitting`, `rate`, `lifetime`, `speed`, `direction`, `spread_degrees`, `gravity`, `drag`, `size`, `color_start`, `color_end`, `max_particles` (`u32`: lowering it under what is alive takes none away), `area` (the spawn box's half extents) |
| `Animator` | `speed`, `playing`, `time`, `follow` |
| `MaterialParameter` | `name`, `value` |
| `Replicated` | `relevancy`, `distance`, `priority`, `interpolate`, `predict` |
| `StreamingSource` | `collider_radius` |
| `Visibility` | `visible`: the entity and everything under it drawn or not; every entity reads it, and writing it adds the component ([ADR 0062](https://github.com/Ackee-Game-Engine/Ackee-Game-Engine/blob/main/docs/adr/0062-a-visibility-switch.md)) |
| `Appearance` | `tint` (colour), `opacity` (`f32`), `dither` (`u32`): the entity and everything under it drawn with its own materials under a tint and at a dithered opacity; every entity reads it, and writing it adds the component ([Tints, fades and ghosts](appearance.md)) |
| `Portal` | `open`, `size`: a door or window between [rooms](rendering.md#rooms-and-portals) |
| `PlanarReflection` | `half_size`, `resolution`, `distance`, `strength`, `max_roughness`: a mirror's settings ([Rendering](rendering.md#planar-reflections)). The entity has to carry the component already, from its scene's `planar_reflection` |
| `Highlight` | `color` (colour; an alpha of 0 is none), `width` (`f32`, pixels at 1080 lines), `mode` (`u32`: 0 seen and hidden, 1 seen only, 2 hidden only), `fill` (`f32`): an outline round the entity and everything under it that can show through walls; every entity reads it, and writing it adds the component ([Highlights](highlights.md)) |
| `RigidBody`, `Collider`, `CharacterController`, `Terrain` | Their scene settings; read-only |

```rust
if let Some(OwnedValue::Value(Value::Vec3(p))) = ctx.field(door, "Transform", "translation") {
    ctx.set_field(door, "Transform", "translation", Value::Vec3(p + Vec3::Y));
}
```

```cpp
if (const auto p = get_field(door, "Transform", "translation"); p && p->as<ackee::Vec3>()) {
    set_field(door, "Transform", "translation", *p->as<ackee::Vec3>() + ackee::Vec3{0, 1, 0});
}
```

## Scenes

Scenes write text, asset paths and enum values as strings (`"Angry"`), arrays as lists and
structs as maps of field names:

```ron
components: [(type: "Inventory", properties: {
    "owner": "Ackee",
    "items": ["sword", "shield"],
    "mood": "Angry",
    "stats": { "health": 80.0, "title": "Hero" },
    "target": 12,
})],
```

An entity reference is the target's `id` (0 for none); the editor assigns ids and writes them for
you. The target may come later in the file. A reference to an id that doesn't exist is dropped
with a warning, and saves leave out references to entities that were despawned.
