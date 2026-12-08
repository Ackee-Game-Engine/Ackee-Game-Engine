# ADR 0045: The weather is one small state on the fixed step, and everything else reads it

- **Status:** Accepted; extended by [ADR 0090](0090-weather-over-the-world.md) (Phase 53: this state
  becomes the base of a field with regions, storms, forecasts and a climate)
- **Date:** 2026-09-22

## Context
Phase 21: the sky moves, and the game can say so.

Before this the engine had a sky image cooked once ([ADR 0018](0018-baked-gi-and-ibl.md)), then
a computed one whose sun was wherever the scene's directional light pointed
([ADR 0040](0040-atmosphere-and-volumetrics.md)), a `simulation::Wind` resource that nothing
moved, and a hard-coded foliage direction. None of that is a *notion of weather*. The problem is
not that a static scene looks static; it is that there was nowhere for "it is raining harder now"
to live.

Look at what one sentence like that has to reach. Cloud cover belongs to the sky, the shadows and
the exposure. Wetness belongs to the materials, the terrain shader and the friction under a
rolling ball. The wind belongs to the hair, the cape, the grass, the smoke and the banner. Rain
belongs to a GPU field of drops, to two audio beds and to the ground getting darker. A number
owned privately by each of those is five numbers to keep in step, and the fifth one is always the
one somebody forgot.

There is a harder constraint on top of it, and it is the one that decides the shape of everything
below. Ackee's promise is that a scene replays: same scene, same input, same bytes, on one thread
or twenty, in C++ or in Rust, and in a networked game on every machine at once
([ADR 0014](0014-physics-snapshots-and-determinism.md),
[ADR 0020](0020-networking-model.md)). Weather is the first system in the engine that is
*supposed* to be random — gusts and lightning are — and the first one whose state is a thing the
player watches for minutes at a time rather than a frame. A weather that drifted would fail parity
long before anyone noticed it looked wrong.

## Decision

### One resource, advanced in `FixedUpdate`, that everything else reads
`ackee_engine::weather::Weather` is a world resource, inserted from `environment.weather`
(`WeatherDesc`) at scene load and **absent otherwise**. Its absence is meaningful and is checked
for everywhere: a scene written before Phase 21 runs, renders and reports exactly as it did.

It is advanced by one system, on the label `weather`, in `FixedUpdate` before `animation fixed`,
and it is a **parallel** system because it can say exactly what it touches — `FixedTime`, the
active camera's transform, `Weather`, `simulation::Wind` and `audio::Ambience`. Nothing else in
the fixed step writes any of those, so the whole of the weather runs beside the network input and
the interpolation rather than after them.

What follows it in the same step is a short chain, and the order is the dependency: `weather` →
`weather events` → `wind field` → `surface state` → `surface tracks` → (the pose chain) →
`audio delayed` → `ambience`; `lightning` spawns this tick's bolts after the events. In
`PostUpdate`, before the transforms, `sun and moon` turns the lights and `probe keyframes` and
`surface parameters` feed the renderer.

**The fields.** Ten continuous ones — cloud cover, precipitation intensity, wetness, snow cover,
fog density, wind direction, wind speed, wind gustiness, lightning rate, temperature — plus a
precipitation *kind* that switches, and the clock and the place (time of day, day length,
latitude, date) which are not weather at all but where and when the scene is.

`WEATHER_FIELDS` is that order, and the order is the hash's, so it is not free to change: a run
recorded before a reshuffle would not compare with one after it.

### Everything moves, nothing jumps: a field is a transition
Each of the ten is a `Transition` — a current value, the value the walk **started** from, a
target, elapsed and duration — eased by the classic `3t² − 2t³`. `Weather::set_target(field,
value, seconds)` is how gameplay asks for weather, and asking for a storm over two minutes is one
call rather than a coroutine nudging ten numbers a frame.

Two details that are not decoration. The curve is a smoothstep rather than a straight line because
a linear ramp is a jump at both ends: the moment the wind starts rising and the moment it stops
are both visible, and easing hides them for one multiply. And `start` is kept beside `current`
because the curve is measured from where the walk *began* — easing from the current value every
tick flattens into an exponential and never arrives.

A wind direction is turned the short way round (`shortest_turn`), so asking a northerly to become
a north-westerly turns it 45 degrees rather than 315; once it has settled, and only then, the
bearing is folded back into `[0, 360)` so the number, and therefore the hash, stays bounded.

### Gusts and bolts come out of a stream keyed by the tick, not by a sequence
Random in a fixed step means seeded, and seeded is not enough: a generator carried forward from
tick to tick makes this tick's draw depend on how many draws every previous tick happened to take,
which is a dependency on the order systems ran in and on how many threads ran them.

So every draw is a **fresh SplitMix64 mixed from `[scene seed, domain constant, tick]`**.
`DOMAIN_GUST` and `DOMAIN_LIGHTNING` keep the two streams apart although they share a seed and a
tick. The seed is the *scene's* — the same one the foliage and the particles use — because a scene
that changed its seed to get different weather should get a different everything.

The gust is value noise rather than white noise: one draw every `GUST_PERIOD_TICKS` (30 ticks,
half a second) eased between the two nearest draws, because a gust redrawn every tick reads as a
shiver rather than as weather. The period is counted in ticks so the sequence depends on the tick
alone. A gust is never negative: a gust is a push above the mean and a lull is the absence of one.

Lightning is **at most one bolt a tick**, `rate × step / 60` against one draw. Not a proper
Poisson draw: at 60 Hz the cap is 3,600 strikes a minute and a storm asks for tens, so the two are
the same distribution to any accuracy that matters, and "did it strike this tick" is one
comparison that cannot consume a variable number of draws and desynchronise the stream. Where it
lands is an angle and `STRIKE_RADIUS · √u` around the camera, the square root spreading bolts
evenly over the disc rather than crowding them at the player's feet.

**A strike is a seed, not a shape.** `LightningStrike` is a tick, a position and a seed;
`ackee_engine::lightning::bolt_mesh` grows the whole forked channel from that seed alone — nothing
from the clock, the camera or whatever floating-point state ran before it. Two machines that agree
on a position and a seed, twenty bytes, draw the same kilometre and a half of lightning.

### Presets are profile overrides, blended after the volumes
A `*.weather.ron` (`ackee_scene::weather::WeatherPreset`) is a named weather: the targets each
field should move to, a default `transition`, and a `profile` — a `RenderProfile`, the *same*
override type a `*.volume.ron` carries ([ADR 0037](0037-render-volumes-and-profiles.md)).

That reuse is the decision. A preset is a volume that follows the weather instead of the camera,
so a field left out is a silence rather than an override, and the crossfade between two looks is
`ackee_scene::volume::blend` doing it rather than a second blend written for weather:
`Weather::profile_volumes` hands out the look being left at weight 1 and priority 0, and the look
being taken at the progress of its own transition and priority 1. The weather's volumes are
applied **after** the scene's and the camera's, so a storm darkens whatever a level already
decided it looked like.

A look still arriving is dropped rather than kept when a third preset is named, because a
crossfade of three looks is a mud.

`Weather::apply_preset` walks the fields and takes the look; `apply_preset_look` takes the look
alone, which is what a save needs — a save's state is already where the preset sent it, some time
ago, and setting the targets again would wind the weather back to the moment it was asked for.
That is what `WeatherDesc::preset_applied` records.

Presets are ordinary assets read through `ackee_vfs`, found by a bare name (`storm`) in
`content/weather` beside the assets and in the directories above them, or by a path taken
literally. The walk goes *above* the asset directory to find the engine's own six, and the cook
packs the asset directory only — so a game that ships presets has a `content/weather` of its own.

### The sun is arithmetic, and the lights flagged `sun` and `moon` are turned to match
`ackee_scene::weather::sun_direction(time_of_day, latitude, date)` is the textbook declination and
hour-angle pair. It lives one crate below the engine because three unrelated customers need the
same answer and two of them cannot see the engine: the engine turns the lights, `ackee_bake`
places the sun for a probe keyframe, and the editor draws the day's arc.

The simplifications are written down at `solar_declination` rather than discovered: the orbit is a
circle, there is no equation of time (solar noon is 12:00 every day, which is what "local solar
time" means), there are no time zones and no longitude, and the March equinox is pinned to noon on
day 80 — which is what makes the elevation there exactly 90° minus the latitude, a number a test
can hold the model to and a fact a level designer can rely on. The error against an almanac is
well under a degree, which is smaller than the sun is wide.

The moon is cruder still and says so: opposite the sun, at the sun's declination negated, walked
backwards by the synodic lag over 29.53 days so it rises about fifty minutes later each night and
its angle to the sun implies the right phase. Inclination, eccentricity, libration and parallax
are all absent. A night sky wants a moon in a plausible place at a plausible phase, and this puts
one there for ten lines of arithmetic.

`DirectionalLight::sun` and `::moon` are flags rather than a pair of named entities, so a scene
says which of its lights the clock owns. `update_sun_and_moon` runs in `PostUpdate` **before the
transforms are propagated**, so the rotation written is the one the frame draws with and the
cascades are fitted to. It writes the rotation and nothing else: what the sun *is* — its colour,
its intensity — belongs to the scene, and where it is belongs to the clock. Below the horizon the
renderer fades the light out (`ackee_render::horizon_fade`, full by 4°) rather than the engine
zeroing it, so nothing has to remember what an intensity was before something changed it.

**The flash is published, not written.** A bolt lends the sun its direction, `FLASH_INTENSITY`
(90 klx, against a scene sun near 1.15) and a mix towards `FLASH_COLOUR`, for `flash_frames`
ticks. That is done by the sun system from the value `Weather::flash()` publishes, because
`update_sun_and_moon` rewrites the rotation every frame and anything the fixed step wrote into the
light would be gone before the frame drew. What the sun was is saved once (`SunBeforeFlash`) and
put back bit for bit — not recomputed from the scene file, which would quietly undo whatever
gameplay had done to the light in those two ticks.

### Saves write the state, and the report hashes it
`Weather::to_desc` writes the state back into `environment.weather`, including any
`WeatherTransitionDesc` caught in flight, so a storm that was still rolling in goes on rolling in
rather than arriving on load. The intensity it writes is the transitioned field and not
`precipitation_intensity()`, which carries the post-strike pulse: a save taken in the three seconds
after a bolt would otherwise write the squall down as the weather, and every load of it would rain
a fifth harder than the one before.

`GameReport.weather` is FNV-1a over the **exact bits** of the tick, the clock, the place, the
kind, the gust, the two decaying spikes, the flash's frames and all five numbers of all ten
transitions, plus this tick's strikes. The bits rather than the values, because a weather that
differs in the last place of the wind speed will differ in the first place of it a minute later.
One number rather than a field per field: the weather is one state that moves together, and a
report listing the cloud cover beside the wind speed would compare no better and read a great deal
worse. It is `Option<u64>`, left out of the JSON entirely when a scene has no weather, so every
report written before this phase still compares byte for byte.

`GameReport.surface` sits beside it rather than inside it — see
[ADR 0046](0046-precipitation-surface-state-and-clouds.md).

### The server owns it; the message is the whole state, rarely
Everything else on the wire is a diff on a tick ([ADR 0021](0021-replication-schema.md)). The
weather is the opposite shape of problem: it is one small state that every machine can advance for
itself, because the clock is arithmetic, the transitions are arithmetic and the gust is a hash of
the seed and the tick. What a client cannot derive is the moment gameplay **decided** something.

So `WEATHER` is a reliable ordered message carrying the whole state — every field's whole
transition, the clock, the preset's *name*, the change counter and this tick's strikes — sent when
the server's `Weather::changes` moves, on any tick that drew a bolt, once a second otherwise as
the recovery mechanism, and immediately to a client the moment it is welcomed. A couple of hundred
bytes at 1 Hz is a rounding error beside one snapshot.

Each field travels as its **whole transition** rather than as the value in force. Told "the wind
is at 4 m/s" a client would hold there until the next message and then jump; told "4, walking to
12, 30 seconds into 90" it walks the rest of the way itself and the next message finds it already
close. That is what makes a message a second apart enough. `Transition::start` is public for
exactly this reason: a correction carrying only the current value and the target would have to
solve the smoothstep backwards, which is ill-conditioned at both ends of the curve.

A correction is applied outright — the message *is* the truth — and then `fast_forward` walks the
clock and the transitions by half the round trip, because a message describes the weather as it
was when it was sent. `fast_forward` advances nothing that is a decision: no gust is drawn (the
gust is a hash of *this* machine's tick, which has not moved) and no bolt is scheduled. It is the
walk, not the step.

**Authority is one flag that turns off one thing.** `Weather::has_authority` gates exactly the
scheduling of bolts, because that is the only place the simulation makes a decision rather than
carrying one out. Everything else runs identically on a client between messages. Bolts arrive with
the tick they were scheduled on, and on a lossy link that tick is routinely already simulated; a
late bolt is **fired late rather than dropped**, because a flash a sixth of a second after the
server's is a flash both players saw and a discarded one is a difference in what the game did. The
tick travels with it so the thunder's delay and the report still name the tick the weather decided
on. A repeat (same tick, same seed) is ignored, so a message resent at a transition does not
strike twice.

The preset's *look* is not on the wire; its name is, and the receiver loads the same
`*.weather.ron` from its own assets. The alternative is sending a render profile down the link
every second.

**The weather is in no handshake hash.** The join handshake refuses a client whose terrain hash
differs, because the two would be walking on different ground. A client that loaded the scene an
hour after the server did has an hour-old weather, and the right answer is to send it the current
one rather than to refuse it. Convergence, not agreement up front.

### ABI 1.15, and events that are polled
1.15 appends `weather_get`, `weather_set`, `weather_set_preset`, `time_of_day_get` / `_set`,
`sun_direction`, `weather_event_count` / `weather_event`, and `sound_play_loop`,
`sound_set_volume`, `sound_stop`.

The whole weather is **one `AckeeWeather` struct** rather than a getter and a setter per field,
because the weather moves together: a storm is cloud, rain, wind and lightning arriving over the
same two minutes, and fifteen calls to say so would be fifteen transitions of fifteen different
lengths. Reading gives the values *in force*, not the targets, so the idiom — read it, change what
the game cares about, pass it back — has every untouched field ask for what it already has.
`_reserved` is zero and reserved for later minors.

The three setters are **authority only**. A client gets `false` and a warning rather than a silent
`false`: a client setting its own weather would be corrected by the next message a second later,
which looks like a bug rather than like a rule, and a storm that silently does not arrive is a bug
that takes an afternoon to find. Gameplay on a client asks the server with an RPC.

**Native components poll; graphs are delivered to.** `weather_event_count` / `weather_event` is the
same shape the clip events took in 1.14, for the same reason — a callback pushed at gameplay
arrives in whatever order the modules happened to load in, and a count and an index are the same
in every language and on every run — and for a second reason that is this phase's own: the weather
happens to the *world*, so there is no entity for a callback to arrive on. The list stands for the
whole fixed step whatever reads it and is rebuilt at the start of the next, so every component
sees the same events in the same order. Gameplay's fixed tick runs *before* the weather of that
step, so `on_fixed_tick` sees the previous step's events.

Graphs are different because a graph *is* attached to an entity. `WeatherChanged` and `Lightning`
are published as `ScriptEvent`s under the pseudo-component `weather` — the same trick physics
contacts use with `PHYSICS_EVENTS` — to **every scripted entity**, because a bolt of lightning has
touched everyone, and `Lightning`'s `Distance` is measured from each entity in turn, so a bolt a
kilometre from the player is at the feet of whoever is standing under it. Dispatch only runs
handlers that exist, so an entity that ignores the weather costs one queued event and no call.

`Weather::changes` is a counter whose value means nothing; what matters is that it differs from
the one seen last. A server sends on its edge and the events system raises `WeatherChanged` on the
same edge, so neither has to diff ten transitions to notice that gameplay asked for a storm.

### Audio: loops through the request queue, buses in the report
`ackee_audio` grows handles, loops, pitch, fades, stops, four buses (`master`, `ambience`, `sfx`,
`music`), `ogg` decoding and a 64 MiB LRU cache of decoded frames that never evicts a clip a loop
is still playing.

Every change goes through `EngineRequests::audio` and is applied in one place, in the order it was
asked for, whether it came from a script, from the ambience controller or from the editor — because
a run has to be able to say afterwards exactly which loops it started and what it did to them, and
that is what the report's sound lines are. The one thing that cannot wait for the end of the frame
is the id, so the handle is allocated when the request is made, from the single counter inside
`Audio`, and travels in the request; gameplay can fade in the next line what it started in this
one.

Loop starts, volumes, pitches, fades and stops are recorded **after** the one-shots, and a one-shot
on the default bus is deliberately *not* given a line, because it is already in `Audio::played`
where the report's sound lines have always come from. Every report written before this phase is
unchanged.

The weather drives three ambience beds (wind, rain, snow) through `Ambience::inputs`: the wind's
level is the speed over `AMBIENCE_FULL_WIND` (15 m/s), and rain and snow follow the intensity of
whichever kind is falling, so a change from rain to snow crossfades the two rather than playing
both. A bed starts over 0.05 and stops under 0.02 — hysteresis, or a level hovering at the
threshold starts and stops a loop every tick — and refades only on a change of 0.05, over 1.5 s.

Thunder is a one-shot **delayed by distance** at 343 m/s through the same queue, at
`1 / (1 + d/500)` of full volume; the `audio delayed` system is registered at the end of the fixed
stage rather than with an `after` edge, because what it must follow is whatever wrote this tick's
state.

### Wind: one vector for the world, and the places where it is not
The weather writes `simulation::Wind` every tick — pushed rather than pulled, so hair, cloth,
foliage and particles go on reading the one resource they always read, and a scene without weather
keeps whatever set it last.

A world is not one wind, though: a fan throws a draught a metre wide, a vent blows up a shaft, a
barn is calm. A `wind_zone` entity section (box or sphere, local wind, `falloff`, `additive`) says
so, placed on an entity so that moving the fan moves its draught, with the wind and the extents in
the entity's **local** frame so a vent blows along its own −Z however the level is laid out.

`WindField` is a snapshot resource rebuilt once a tick on the `wind field` label, after the weather
and before hair and cloth, holding the global wind and each zone's world-to-local matrix.
`WindField::at` starts from the global wind; every *replacing* zone containing the point competes
and the **strongest weight wins** (two overlapping shelters are still one shelter, and summing them
would blow harder than either), the global wind mixing towards it by that weight; then every
*additive* zone adds its own scaled by its weight, which is what a fan in a gale does. Ties break
by entity and the zones are held in entity order, so the answer never depends on the order a query
walked the world in.

Sampling the snapshot is arithmetic over a short slice with no world access at all, which is what
lets the particle walk — a parallel system that may not query — ask what the wind is where each
emitter stands. Grooms, garments and emitters sample it **once each**, at their own position.

## Consequences

**A scene without `environment.weather` is untouched.** No resource, no systems doing work, no
grid, no `weather` or `surface` key in the report's JSON, and the renderer's default `WindFrame`
reproduces the old hard-coded foliage direction and amplitude exactly. That is what let ten
milestones land in one phase without an existing parity report or golden image moving.

**Two more things a scene author has to know are global.** The wind is one vector plus zones, and
the weather is one state — there is no per-entity weather and no `Weather` component, which is why
none of the graph nodes has a `Target` pin.

**A client's storm is the server's, one message a second.** Over 150 ms of latency and 5 % loss a
late joiner is in the storm on its first frame and every bolt matches by seed and position; what a
client pays for it is that its late bolts flash, spike and decay one trip late — the gust and rain
spikes are inside the hash, so a client that got a strike late gets the same storm shifted, not a
different one.

**The weather is the first engine system whose randomness is part of parity.** `GameReport.weather`
makes "two runs struck the same lightning" a checkable statement, including three seconds after
the bolt has left `strikes`, because the spikes and the flash outlive the tick that set them and
are hashed.

## Not done

- **No per-entity or per-region weather.** One state for the world. A region that wanted its own
  rain would need a volume-like blend over the state itself, which nothing in this design has.
  *Update 2026-12-08:* built in Phase 53, [ADR 0090](0090-weather-over-the-world.md).
- **`cloud_base`, `bolt_frames`, `flash_frames` and `thunder` are scene settings, not preset
  overrides.** A preset is a set of targets that the weather *walks* towards, and `cloud_base` is
  read only at the instant a bolt is built, so easing it would be easing a value nobody looks at
  in between. A real storm's cloud base is lower than a shower's, and saying so per preset is not
  possible today.
- **Thunder is one file at one pitch.** `set_pitch` takes a `SoundHandle` and only a loop has one,
  so a one-shot fired by path and volume cannot vary. Two or three files and a seeded pick is the
  answer, and the sample is where it belongs.
- **The moon lights nothing but itself.** A `moon`-flagged light is turned and faded like the sun,
  and the atmosphere draws its disc, but there is no star field, no seeded twinkle and no
  moonlight-specific treatment of the night sky. *Update 2026-12-08:* Phase 21 built the stars and
  the moon's scattering after this was drafted
  ([ADR 0046](0046-precipitation-surface-state-and-clouds.md), "Night"), and
  [ADR 0070](0070-an-appearance-override.md) lets the moon be the key light.
- **No time zones, no longitude, no equation of time**, and the moon is not an ephemeris. See the
  list at `solar_declination` and `moon_direction`.

## Alternatives considered

- **Replicating the weather through the snapshot path.** It is a state that changes every tick, so
  on the face of it it is exactly what replication is for. It does not fit: snapshots are diffs
  against a baseline each client acknowledges, and the weather is not per-client state — there is
  no baseline to diff against, and a delta that missed would leave a client wrong until the next
  *decision*, which could be minutes away. Sending the whole state on a reliable channel makes
  every message a complete correction and makes the once-a-second beat the whole recovery
  mechanism. It also keeps the weather out of the replication schema hash, which is what lets a
  client with an hour-old weather join rather than be refused.
- **Sending the value in force rather than the whole transition.** Four fewer floats a field and a
  client that jumps at every message. The whole walk is what lets a client simulate between
  messages, which is the only reason 1 Hz is enough.
- **Sending the preset's render profile rather than its name.** A profile a second on the wire, to
  deliver a file both machines already have.
- **Callbacks for native weather events.** The shape every engine reaches for first, and the one
  the clip events already rejected: a push arrives in module load order, which is not a property
  of the game. Here it is worse, because the weather has no entity, so a callback would have to
  invent one to arrive on. A count and an index are the same in every language and on every run.
- **A generator carried from tick to tick.** One line simpler and it makes this tick's gust depend
  on how many draws every earlier tick took — a dependency on system order and thread count, which
  is precisely what the determinism promise forbids. Mixing `[seed, domain, tick]` afresh costs a
  handful of multiplies.
- **A proper Poisson draw for strikes.** Correct, and it consumes a variable number of draws, which
  desynchronises the stream between two machines that disagree about one tick. One comparison a
  tick is the same distribution at the rates a storm uses.
- **Sending bolt geometry.** A kilometre and a half of tube per strike, to deliver something both
  machines can build from twenty bytes.
- **Dropping a bolt that arrived after its tick.** Tidier, and it means one player saw lightning
  and the other did not.
- **Per-particle wind sampling.** Every particle asking `WindField::at` where it is, so a smoke
  plume bends through a fan. It is a sample per particle per tick against a slice of zones, and
  the particle path is a *closed form* with no per-particle state to keep the answer in — the wind
  a particle carries is read once at birth and held as a constant velocity term. One sample per
  emitter, groom and garment is what the snapshot is built for.
- **A `Weather` component rather than a resource.** It would make "which weather?" a question, and
  the answer would always be "the one". Wind zones are the answer to the local-variation problem
  that this would have been aimed at.
- **A separate seed for the weather.** Two knobs where one does: a scene's seed already decides its
  foliage and its particles, and weather that ignored it would be the one random thing a level
  designer could not re-roll by changing one number.
- **Transitioning the time of day.** "It is now dusk" is a cut, and a scrubber in the editor and a
  `set_time_of_day` from gameplay both mean the same thing by it. The clock runs or it is moved;
  it does not ease.
