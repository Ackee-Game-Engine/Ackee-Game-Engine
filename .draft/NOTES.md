# Phase 13f draft: shading that reads the probes

Drafted in this worktree while 13e's local CI ran, on `phase-13f-gi-shading` off main.
Nothing here is compiled. This is the milestone where a rendered frame finally changes.

## The chain

`common/lighting.wgsl`'s ambient functions gain a step in front of what they do now:

```
dynamic probes  ->  baked probe volume  ->  image-based lighting  ->  ambient hemisphere
```

Each falls back where the one before it has no coverage, and they blend rather than switch, so
a camera walking out of the probe cascades doesn't pop. In code that is one more `mix`:

```wgsl
let baked = probe_light(position, n);                 // what Phase 7 already does
let dynamic = ddgi_irradiance(position, n, v);        // new, rgb + coverage in a
var irradiance = mix(sky_irradiance, baked.rgb, baked.a);
irradiance = mix(irradiance, dynamic.rgb, dynamic.a);
```

The Downlevel tier keeps exactly what it has: no probes, no change, one `#ifdef`.

## `ddgi_irradiance`, in `common/probes.wgsl`

The standard DDGI read, and the reason the distance moments exist:

1. **Bias the sample point** away from the surface it is on:
   `position + n * 0.2 + v * 0.8 * spacing * 0.75`. Without it every surface reads the probe it
   is lying against and self-shadows.
2. **Pick the cascade**: the finest whose box contains the biased point, fading out over the
   outer probe of the coarsest so coverage reaches 0 smoothly at the edge.
3. **The eight probes of the cell**, each weighted by:
   - the trilinear weight of its corner;
   - a wrap-around cosine, `((dot(dir_to_probe, n) + 1) * 0.5)² + 0.2`, so probes behind the
     surface count for little;
   - **Chebyshev**: sample the distance atlas in the direction from the probe to the point;
     with mean `m` and mean-square `m2`, variance is `abs(m*m - m2)`, and when the point is
     further than `m` the weight is `variance / (variance + (d - m)²)`, cubed. This is what
     keeps a lit room's light out of the dark one next door.
   - the probe's own live flag from the state texture (0 kills it outright);
   - a small crush: weights under 0.2 are squared, so a probe that barely counts doesn't tint
     the result.
4. Sum, divide by the total weight, and return coverage 1 inside the grid.

Reading the irradiance itself is one bilinear sample of the octahedral map through the tile's
border — which is what the border in 13d is for. The atlases therefore need a **sampler** in
the frame bind group, and the textures must be `TEXTURE_BINDING` with filtering (they are).

## The bind group question, again

The forward shader needs four more things: the probe frame uniform, the irradiance atlas, the
distance atlas and the state texture. They go in the **frame bind group at 13, 14, 15, 16, on
the Full tier only** — `clustered::gpu::frame_layout` already branches on `full` for bindings
3 to 5, so this follows the same shape, and `common/lighting.wgsl` declares them under
`#ifdef TIER_FULL`.

`Renderer::rebuild_frame_bind_group` then needs the probe views, so `ProbeVolumes` grows
accessors for its three textures and its uniform, and the frame bind group has to be rebuilt
when the probes are turned on or off (it already rebuilds when ambient occlusion changes —
same mechanism, `frame_ao` becomes a small struct or gains a field).

**Careful:** when the probes are off, those four bindings still have to be *something*. Bind
1x1 placeholders, the way `probes.rs` binds a placeholder volume, and let the shader see
coverage 0 — cheaper and simpler than two frame layouts.

## Turning it on from a scene

Nothing outside the renderer can reach `ProbeSettings` yet. The smallest honest hookup:
`EnvironmentDesc` in `ackee_scene::format` gains `dynamic_gi: bool` (default false), the game
plugin passes it to `Renderer::set_probe_settings` where it applies the rest of the
environment, and the book's Scenes page documents it. The editor's GI panel is 13h; the sample
that uses it is 13i.

## Tests

`crates/ackee_render/tests/ddgi.rs`:
- **The bounce shows up:** a white floor beside a strongly red wall, rendered once with the
  probes off and once on. With them on, the floor near the wall is measurably redder; with
  them off, it is exactly what it was before this milestone (which also proves nothing else
  moved).
- **The leak does not:** two rooms either side of a wall, one brightly lit, the camera in the
  dark one. The dark room's floor stays dark — this is the Chebyshev test, and the test should
  fail if the distance moments are ignored (worth checking by hand once, by forcing the
  Chebyshev weight to 1).
- **Fading out:** a surface far outside the cascades shades exactly as it does with the probes
  off, so the fall-back is seamless.
- The Downlevel tier is untouched: the same scene on both tiers differs only where the Full
  tier's probes reach.

Plus the parity screenshots will move for the first time in this phase — for the gi sample
only, once it exists. Until then nothing that renders today has the probes on, so the CI
screenshot set should still come out identical.
