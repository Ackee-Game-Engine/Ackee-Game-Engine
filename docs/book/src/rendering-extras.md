# Rendering extras

Phase 63 adds three things a finished game tends to want and the renderer did not have: lens
flares, crowds drawn from vertex animation textures, and post effects the game writes itself.
Each costs nothing until a scene asks for it: a frame with no flare, no crowd and no effect is
byte for byte the frame it was before.

## Lens flares

A light with a `lens_flare` section flares in the camera's lens while it is on screen and not
hidden:

```ron
(
    name: Some("Sun"),
    transform: (rotation: (-55.0, 30.0, 0.0)),
    directional_light: Some((intensity: 1.2)),
    lens_flare: Some((flare: Some("effects/sun.flare.ron"), intensity: 0.8)),
),
```

The flare's elements lie on the line from the light through the centre of the screen: a glow
and a halo at the light, and ghosts along the line and past the centre. A `*.flare.ron` says
what they are (`FlareDesc`); without one the default flare is a glow, a faint halo and four
ghosts.

```ron
(
    intensity: 0.6,
    glow_size: 0.06,                 // shares of the screen's height
    halo_radius: 0.3, halo_width: 0.015, halo_color: (0.7, 0.8, 1.0),
    ghosts: [
        // offset: 0 at the light, 1 at the centre, 2 mirrored across it
        (offset: 1.4, size: 0.05, color: (0.4, 0.6, 0.9), softness: 0.8),
    ],
)
```

Directional, point and spot lights flare; a spot light only towards the camera, a sun or moon
only above the horizon. The flare is added to the lit frame before the temporal filter and the
bloom, so the bloom spreads it as it spreads anything bright. Its brightness is the asset's,
divided by the frame's exposure, so it looks the same in a dark cave and at noon; the light's
colour tints it.

**Occlusion** is read per pixel: sixteen taps of depth round the light's place on screen, each
counting where the scene is no nearer than the light (for the sun, where there is sky). On the
Full tier, when the frame builds a depth pyramid (it does whenever the depth pre-pass runs:
the temporal filter, ambient occlusion, reflections or an upscaler), the taps read a level of
the pyramid as coarse as they are far apart, so each stands for its whole cell. Otherwise,
and on the Downlevel tier, they read the depth target itself. A sun's flare also fades through
the cloud deck, by the same column of cloud the shading's sun term integrates.

## Crowds: vertex animation textures

A crowd is one entity drawing many members of one baked mesh, each playing a clip of its own,
in one instanced draw. The clips are baked into two textures, every vertex's position and
normal at every frame, so a member needs no skeleton: the vertex stage reads its two frames and
blends them.

The bake is described by a `*.vat.ron`:

```ron
(
    model: "models/robot.gltf",
    clips: [(name: "Idle", fps: 30.0), (name: "Walk", fps: 30.0), (name: "Wave", fps: 30.0)],
)
```

`ackee cook` bakes it into `<asset>.vat` (two RGBA32F textures, 4,096 texels wide and as many
rows as it takes, in the mesh's own space); a game run straight from the asset folder bakes it
as the scene loads. In the editor, a **Crowd** section's **Bake** button writes one for a
skinned model with every clip it has and uses it.

```ron
(
    name: Some("Crowd"),
    transform: (translation: (-9.0, 0.0, -5.0)),
    vat_crowd: Some((
        vat: "robots.vat.ron",
        shadows: true,
        instances: [(position: (0.0, 0.0, 0.0), yaw: 90.0, clip: "Wave")],
        grid: Some((columns: 4, rows: 3, spacing: 1.4, clip: "Idle", seed: 7)),
    )),
),
```

Members are placed one by one (`instances`), on a grid (`grid`, each starting at a time of its
own from the seed), or both. They play on the fixed step: a member's time moves by its speed
times the step, so a crowd is the same at every frame rate, on every machine and in a replay,
and its hash is in the game report (`crowds`). A crowd plays with or without a renderer, so a
headless server has its members where the clients draw them.

Drawing is one instanced draw a crowd, with shadows (when asked) and motion vectors for the
temporal filter. Each frame the CPU works out each member's two frames and tests it against the
view, a sphere test and an 80-byte copy each; ten thousand members lay out in well under a
millisecond. Members out of view of a crowd without shadows are not handed to the renderer at
all. Both tiers draw crowds the same way: the members are vertex attributes and the textures
are read with `textureLoad`, which the Downlevel tier has.

The textures' rows are as wide as the GPU allows, up to 4,096 texels. An asset with more
texels than the GPU's largest texture holds is refused with what it would need (and its crowd
not drawn) rather than made into a texture the GPU cannot hold; bake fewer frames a second or
fewer clips.

A crowd seen from far away does not need every member animated every frame, or drawn as a
mesh at all. A `lod` section draws it by distance from the camera:

```ron
vat_crowd: Some((
    vat: "robots.vat.ron",
    grid: Some((columns: 100, rows: 100, spacing: 1.5, clip: "Walk")),
    lod: Some((
        near: 25.0,          // every baked frame, blended, nearer than this
        mid: 60.0,           // every second baked frame out to here, every fourth beyond
        cull_distance: 250.0, // nobody drawn past this (0: no limit)
        impostor: Some((distance: 80.0, fade: 8.0, clip: "Idle", time: 0.0)),
    )),
)),
```

The bands are chosen from each member's distance and its own clip time alone, so a band plays
the same at any frame rate and in a replay. Past the impostor's `distance` a member is drawn as
an octahedral impostor of the mesh in one pose of one clip (baked when the crowd is first
drawn), one quad each, and over `fade` metres the member's mesh dithers out as the impostor
dithers in, so no pixel opens up between them. Without a `lod` section every member is drawn
from the textures every frame, as before.

A crowd can also walk: a `walk` section makes its members agents that steer to goals
([Crowds](crowds.md)).

## Impostors for any model

Any entity drawing a model can give way to an octahedral impostor of it in the distance:

```ron
(
    name: Some("Water tower"),
    mesh: Some(Gltf("models/water_tower.glb")),
    impostor: Some((distance: 150.0, fade: 15.0, frames: 8, resolution: 128, hemisphere: true, shadows: true)),
),
```

When the model has arrived, the renderer bakes the impostor from what it draws (its mesh and
further primitives with their materials, or its last level of detail where it has levels), and
every entity drawing the same model with the same settings shares it: a thousand rocks of one
prefab are one bake and one draw. Nearer than `distance` the model draws as it always did; over
`fade` metres it dithers out as the impostor dithers in; past that the impostor is drawn alone,
as one quad, and with `shadows` it casts the shadow (turned to face the sun, with the views
nearest the sun's direction). The model itself stays in the ray scene, the voxel clipmap and the
sun's shadows where those are built, as a model behind a closed room's walls does, since they
want its real surface. Both tiers draw impostors.

From gameplay (ABI 1.44), a crowd's members are read, replaced, added and told which clip to
play:

```rust
let crowd = ctx.entity();
for member in 0..ctx.crowd_member_count(crowd) {
    ctx.play_crowd_clip(crowd, member, "Wave", member as f32 * 0.1, 1.0);
}
```

```cpp
for (std::uint32_t member = 0; member < crowd_member_count(me); ++member) {
    play_crowd_clip(me, member, "Wave", static_cast<float>(member) * 0.1f, 1.0f);
}
```

Gameplay gives an entity an impostor, or takes it away, with `set_impostor` and `clear_impostor`
(ABI 1.49): the same settings as the `impostor` section, baked when the renderer next can.

## Post effects

A game's own full-screen effect is a WGSL function written against a fixed interface the engine
puts in front of it, declared in a `*.post.ron` and listed by the scene's environment:

```ron
// effects/dusk.post.ron
(
    stage: AfterTonemap,
    shader: "effects/dusk.wgsl",
    parameters: [("strength", 0.0), ("tint", (1.0, 0.82, 0.62, 1.0))],
)
```

```ron
environment: (post_effects: ["effects/dusk.post.ron"]),
```

```wgsl
// effects/dusk.wgsl
fn effect(input: PostInput) -> vec4<f32> {
    let strength = params.values[0].x;
    let tint = params.values[1].rgb;
    let vignette = 1.0 - strength * 0.6 * smoothstep(0.2, 0.75, length(input.uv - 0.5));
    return vec4<f32>(mix(input.color.rgb, input.color.rgb * tint, strength) * vignette, input.color.a);
}
```

An effect runs at one of three **stages**:

| Stage | What `input.color` is |
|---|---|
| `BeforeTonemap` | The HDR picture after the temporal filter and the upscaler, before the bloom, the exposure and the tonemap: light, in the scene's units. |
| `AfterTonemap` | The display picture the composite (and FXAA or FSR 1, where they run) leaves, before the debug lines and the UI. |
| `BeforeUi` | The same picture once the debug lines are on it. |

Effects at one stage run in ascending `order`, each reading what the one before it wrote.

The **interface**, `PostInput`, gives each pixel its `uv`, `pixel` and the picture's `size`,
its `color`, the scene's `depth` there (0 at the near plane, 1 at the far plane and the sky),
its `motion` (zero where the frame drew no motion vectors) and the frame's `exposure`. Helpers
read elsewhere: `post_load(pixel)`, `post_sample(uv)` (filtered, for blurs and distortions),
`post_depth_at(uv)`, `post_motion_at(uv)`, `post_exposure()` and `post_seconds()`. An effect
has up to sixteen four-component parameters, `params.values[i]`, in the order its asset names
them.

An effect is checked when it is loaded: the interface, the effect and the engine's entry points
are parsed and validated together, and one that does not compile is left out with naga's
message rather than failing the frame. `ackee cook` checks them the same way.

Parameters are set by name from gameplay, from the next frame on, and read back; an effect is
turned on and off by name (its file's stem):

```rust
ctx.set_post_effect_parameter("dusk", "strength", [0.6, 0.0, 0.0, 0.0]);
let strength = ctx.post_effect_parameter("dusk", "strength");
ctx.enable_post_effect("dusk", false);
```

The game keeps its own copy of the parameters, so a headless run reads back what it set as a
windowed one does. An identity effect (`return input.color;`) leaves a frame byte for byte as it
was, at every stage.

The `shader` can also be a material graph with a `PostProcess` output, in place of WGSL. A post
effect is not a per-material shader: for a surface's own look, see
[Material graphs](rendering.md#material-graphs).

## The sample

The ragdoll playground (`samples/ragdoll_playground_rust` and `_cpp`) has a crowd of twelve
robots baked from the robot's idle, walk and wave. Three seconds in, a `Spectators` component
sets them all waving, a tenth of a second apart, and deepens the dusk post effect; the sun
carries a lens flare. The C++ and Rust runs give the same report, crowd hash included, and the
same frames.
