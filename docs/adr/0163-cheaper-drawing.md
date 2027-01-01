# ADR 0163: Cheaper drawing

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0071](0071-scalability-settings.md) (quality settings), [ADR 0162](0162-large-editable-worlds.md) (dense scenery)

## Context

A city on a real valley took 48 to 78 ms a frame on an Apple M2, and the profiler could not say on
what: Apple's GPUs take timestamps only where a pass begins and ends, and the engine asked for them
between passes. Dynamic resolution, without GPU times, went by the processor's clock. The plan was a
row of quality settings (sky, ground, shadows) that trade looks for time.

## Decision

**Passes carry their own timestamps where that is all a GPU can do.** Whatever begins a render or
compute pass asks for a pair of queries, which belongs to the graph pass being recorded; the
upscalers, which know nothing of the renderer, ask through a function it gives them. Such a GPU
overlaps passes, so each moment is counted once, for the pass that finishes next. The passes then add
up to the frame, and dynamic resolution goes by that sum.

**Measure first, and keep what was measured.** With times to go by, three of the planned settings
turned out to buy nothing and were not added:

- Ground with one layer and no normal maps: 0.5 to 2 ms, once the ground was fixed as below.
- One tap instead of nine for distant shadows: nothing.
- Redrawing distant cascades less often: all the cascades together are 1.3 ms.

**What costs is code, not texture reads.** Two things held most of the time, and neither shows in the
picture when it goes:

- *Arrays indexed by a variable.* An Apple GPU keeps those in memory rather than registers. The ground
  blended its eight layers in three of them. One or two layers, which is most ground, are now blended
  by name. FSR's shading-change pass sorted two such arrays at every pixel; its samples have names now.
- *Code behind tests that fail.* A lit surface asks about toon bands, clouds, tunnels, light and
  reflection probes and two kinds of reflections. A frame with none of them pays for the code all the
  same. The ground and foliage are built a second time without it (`PLAIN_LIGHT`), and the renderer
  picks by the values those tests read. Only those two, since they fill a landscape and each build is
  more pipelines to make at the start.

**The sky's tables are kept while the sun, the moon, the air and the clouds stand still**, and the
haze's while the view does as well.

**An editor nobody touches draws ten frames a second.** Not none: a changed file, a message from an
assistant and a finished build are noticed by a frame.

## Consequences

- No call was added, and the scripting ABI stays at 1.62. A game gets this by moving to the engine.
- The ground, foliage and sky draw the picture they did. FSR's differs by rounding.
- `depth_reuse`, a setting since before this, is worth trying where much is hidden behind other things.
  It stays off by default, because a surface seen from behind can look different.
- A feature that lights a surface and can be absent needs its test in `plain_light` in the renderer
  and its early answer in `common/lighting.wesl`; `plain_light_draws_the_same_ground` holds the two
  builds together.
