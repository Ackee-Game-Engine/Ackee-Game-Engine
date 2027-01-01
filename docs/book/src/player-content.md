# Building and sharing

ABI 1.64. Tools for games in which players build, and a way for them to share what they made. The same calls are methods of `Context` in Rust and `Component` in C++.

## Putting things down

`place_cast` says where something would stand if it were put down where the player points. It puts nothing there: draw a ghost at the answer, and spawn when they click.

```rust
let rules = PlaceRules {
    grid: Vec3::new(1.0, 0.0, 1.0),
    half_extents: Vec3::new(0.5, 0.5, 0.5),
    yaw: self.turn,
    yaw_step: std::f32::consts::FRAC_PI_2,
    max_slope: 0.5,
    exclude: self.ghost,
    ..Default::default()
};
if let Some(place) = ctx.place_cast(origin, direction, &rules) {
    self.show_ghost(ctx, &place.transform, place.allowed());
    if clicked && place.allowed() {
        ctx.spawn_prefab("prefabs/wall.ron", &place.transform);
    }
}
```

The box of `half_extents` stands on the thing's origin. `blocked` says a solid collider is in it, `too_steep` that the surface is steeper than `max_slope`, and `out_of_bounds` that it is outside [`world_bounds`](gameplay-api.md#world-bounds).

**Snap points** join pieces. A prefab lists them under `snap_points`, or `snap_points_set` gives them to an entity:

```ron
// The next piece of fence joins at the far end: straight on (kind 1) or round a corner (kind 2).
snap_points: Some([
    (position: (0.0, 0.0, -2.0), direction: (0.0, 0.0, -1.0), kinds: 1),
    (position: (0.0, 0.0, -2.0), direction: (1.0, 0.0, 0.0), kinds: 2),
]),
```

With a `snap_radius`, a placing within that of a point with one of the `snap_kinds` goes to the point and faces its `direction`. What you spawned has its collider and snap points from the next step on, so code that lays a row puts down one piece a tick.

| Call | |
|---|---|
| `curve_sample` | A smooth curve through the points a player clicked, as places so many metres apart: what `road_build` and `lane_add` take |
| `volume_between` | The box between two corners they clicked |
| `surface_brush` | Places under a round brush on any surface, spread by a seed: where to paint, plant or strew |

## Gates

A gate is a box that notes which moving bodies pass it. Give one to an entity with `gate_set`, or in a scene:

```ron
gate: Some((half_extents: (6.0, 3.0, 0.25), group: 0, order: 2, one_way: true)),
```

Gates of a `group` are passed by their `order`, and round to the first again. `gate_progress` says which comes next for an entity, how many rounds it has made, and the times of its last and best. `gate_standings` lists everyone, the furthest first. A `one_way` gate counts only what goes along its forward, -Z.

Each pass raises `gate.Pass` on the gate with a `GatePass`, timed to a part of a step:

```rust
#[system(stage = fixed_update, after = "gates", on_event = "gate.Pass")]
fn rounds(events: Events, mut board: ResMut<Board>) {
    for pass in events.iter().filter_map(|event| event.data::<GatePass>()) {
        if pass.round() {
            board.add(pass.entity, pass.seconds);
        }
    }
}
```

Gates are the [`Gate`](data-and-systems.md#the-engines-own-data) query term, and the rule is `gates`. Saves keep them and who came how far. On a network client the rule stands still.

## Packages

`content_save` keeps entities, and what hangs from them, as a package beside the game's saves. What was made from the game's prefabs is kept as those prefabs with what was changed. `data` is text of your own to keep with it, such as roads to build or a time to beat.

```rust
ctx.content_save("my-course", &info, &self.parts, &roads);

match ctx.content_validate("my-course", "course.rules.ron") {
    Ok(problems) if problems.is_empty() => {}
    Ok(problems) => self.show(problems),
    Err(error) => self.show(vec![error]),
}
if let Some(prefab) = ctx.content_use("my-course", "course.rules.ron") {
    ctx.spawn_prefab(&prefab, &Transform::default());
}
```

`content_use` checks again and refuses a package with anything wrong. `content_list`, `content_info`, `content_data` and `content_hash` say what there is, and `content_release` and `content_delete` put it away. A reference from one saved entity to another is not kept, and an entity cannot be saved by a callback of its own.

No package may bring visual scripts or native code, or name files outside itself and the game. What else yours may hold is in a rules file:

```ron
(
    kinds: ["course"],
    max_bytes: 1048576,
    max_entities: 500,
    assets: Some(["prefabs/*.ron"]),
    components: Some([]),
    bounds: Some(((-200.0, -1.0, -200.0), (200.0, 50.0, 200.0))),
    counts: [(prefab: "prefabs/gate.ron", min: 3, max: 40)],
)
```

Leave `components` out only if every component of yours is safe with any values a player may write into it.

People can make packages by hand too. A folder with a `content.ron` (`title`, `kind`, `version`, `author`, `description`) and a `main.ron` prefab is packed, and checked by the same rules, with

```sh
ackee pack my-course --rules course.rules.ron
```

Files of a package name each other as `package:textures/sign.png`.

## The Workshop

On [Steam](platform-services.md), `workshop_publish` sends a package to the game's Workshop, and `workshop_status` says how it goes. Keep the item it ends with to publish the next version. `workshop_subscribe` and `workshop_items` are the player's subscriptions, and `workshop_open` shows an item's page. What the store installs is in `content_list` as `workshop-<item>`, and is checked and used as any package is.

Without a store the calls answer nothing. The Steam side is compiled only with the Steamworks SDK, and has not been run against Steam yet: try it with your app before you rely on it.

`samples/building_rust` and `samples/building_cpp` draw a course, put gates, blocks, fences and stones on it, save it, and build it again from the package.
