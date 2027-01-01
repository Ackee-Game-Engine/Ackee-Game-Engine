# ADR 0161: The illusion of water

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0155](0155-runtime-terraforming.md) (terraforming), [ADR 0157](0157-engine-components-as-data.md) (engine components as data), [ADR 0158](0158-triggers.md) (triggers)

## Context

Water was placed by a scene and stayed as it was. Nothing could fill a trench a game dug, flood a
valley, empty a dock or foul a lake. An ocean, which has no outline, appeared in any hole dug below
its level the moment it was dug.

## Decision

**No fluid is simulated.** A body has one level, and its level moves. A simulation costs every
frame, has to be made the same on every machine, and gives a game little it can plan with. Three
rules make a moving level look like water, all worked out from the ground's corners:

- *It stands only where it could have run to.* A flood from where it was poured finds, for every
  corner, the lowest level at which water comes to it over the ridges between.
- *A hollow past a ridge fills from its own floor.* When the water tops a ridge it waits there
  while the next hollow fills, and then the whole rises on.
- *It follows the ground.* What is dug beside it is such a hollow, and a dam across it parts it into
  two bodies, each with a level of its own. Where the dam goes, they become one.

It rises no higher than where it would run off into the sea.

**A body is an entity.** The plan had an id. As with tunnels, an entity has a lifetime and a place
in queries already. Every body wears `WaterBody`, the scenes' included, and all but rivers take a
new level: a flood is a lake told to rise. Underneath, poured water is a `WaterBodyComponent` with
a shape of its own, so physics, drawing, sound and the ABI 1.35 queries did not have to learn of it.

**The sea can be kept off ground.** `water_keep_out` was not in the plan, and a canal could not be
dug without it: the ocean would have been in it from the first spadeful.

**What pours in is a picture and a push.** `water_add_inflow` draws the falling sheet and the foam
where it lands, and makes a current that carries what floats. It adds no water, so a game says both
how fast a body fills and what that looks like. The plan gave an inflow a strength; it has a width
too, for a pipe and a breach are not one size. `water_clear_inflows` and `water_body_at` were also
added, to stop one and to find what a dam parted.

**Contact is data.** What has a collider wears `InWater` while it is in water, and `water.Enter` and
`water.Exit` say when that changes. What moves is looked at each step, and what stands still every
sixteenth.

**Rules do the work**, and can be switched off like any other: `water.fill` moves levels and follows
the ground, `water.contact` marks what is in water, `water.surface` shows it.

## Consequences

- Nine calls are added to the table, and nothing in it changes. They are not for graphs, as the
  terraforming calls are not. Scenes' water looks and behaves as it did.
- Water that stands still costs next to nothing. Surveying the ground costs by area: about 40 ms
  for a square kilometre of metre cells in a development build, when it is poured and when the
  ground under or beside it changes. Large bodies are surveyed less often, up to a quarter of a second
  apart. A body covers a million corners at most, and the ground past them is a wall to it.
- Water does not flow: a level is the same all over a body, and nothing runs downhill where it could
  not stand. A river's level cannot be changed.
- The end of the map is a wall.
- The sea's edge at kept-off ground is a straight cut. Leave a bank standing, or have an inflow
  cover it.
- Poured water has no waves of its own, only ripples.
- The water under an ocean's inflow does not foam, as its surface is drawn round the camera; it
  has the sheet, the ripples and the current.
- Ground that water leaves stays dark and dries where a scene has weather, as rain does.
- Nothing is saved, as with all terraforming.

## Not yet

- Bodies kept in save slots by the engine.
- Water that finds its own way downhill.
- Navigation that follows a moving shore.
