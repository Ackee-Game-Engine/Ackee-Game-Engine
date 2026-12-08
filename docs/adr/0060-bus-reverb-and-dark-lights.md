# ADR 0060: Reverb on a bus, reverb zones, and lights that are off

- **Status:** Accepted; occlusion, not modelled here, added by [ADR 0078](0078-sound-design.md)
- **Date:** 2026-09-29

## Context
Fogbound's fourth map, Shaft Nine, is a mine: drifts, lift stations, stopes, a chapel and a
cavern, most of it lit only by what the player carries and by circuits of string lights that
generators switch on and off. Its design contract (`samples/fogbound_assets/DESIGN.md` §7) asked
the engine for two things and no more.

**Reverb.** The audio had four buses (`master`, `ambience`, `sfx`, `music`) with volumes and
nothing else. A shot in a drift and a shot in the cavern sounded the same. The contract asks for a
reverb on a bus, eased to a preset per space (`tunnel`, `station`, `stope`, `chapel`, `cavern`,
none at the surface), with a line in the game report so replays compare, and a call for gameplay
(`sound_set_reverb`). Level design wants to place the spaces as volumes, the way render volumes,
fog volumes and wind zones are placed.

**Dark lights.** A point or spot light at intensity 0 was still gathered, counted against the
tier's light budget (4,096 on Full, 170 on Downlevel), binned into the clusters, and, if it cast
shadows and was near the camera, handed one of the eight shadow slots (two on Downlevel) ahead
of lights that were on. Shaft Nine switches its sixty string lights, three floodlamps and
forty-odd glowing fungus by intensity; a level whose generators are off would have spent its
shadow slots on darkness.

## Decision

### The reverb is ours, on every bus
`ackee_audio::reverb` is a Freeverb (eight lowpass-feedback combs and four all-passes a channel,
the right channel's delays 23 samples longer, Jezar's tunings scaled from 44.1 kHz) with a
pre-delay in front, in plain Rust, inserted as a kira `Effect` on each bus's track. Its four
parameters mean what kira's own reverb's do, so the contract's numbers carry over: `mix` is an
equal-power dry/wet crossfade, `feedback` the combs' gain, `damping` their low-pass coefficient;
`pre_delay` is added. `ReverbSettings::decay_seconds` turns a feedback into the low-frequency
RT60 (from the mean comb length) and `with_decay` goes the other way.

Kira's reverb was the contract's first idea. It is not used because of three things it does not
do: it cannot be run apart from a mixer, so its decay and stability cannot be tested; it eases
its parameters once per buffer, so the output depends on the device's buffer size; and it costs
its full price with the mix at zero, on every bus. Ours eases per sample (the same bytes in blocks
of 1, 64, 441 or 48,000), is a fixed sequence of `f32` operations (the same bytes on every run),
flushes everything written back into a delay line to zero below 1e-15 (a tail ends in zeros, not
in a crawl of subnormals), clamps feedback to 0.98 (stable under full-scale noise), and returns at
once when its mix is and stays at zero, clearing its delay lines the first time so a tail from
before it was turned off never comes back.

`Audio::set_bus_reverb(bus, settings, seconds)` records `AudioEvent::BusReverb`, whose report line
is `bus sfx reverb 0.25 0.55 0.6 0.008 0.5` (`mix feedback damping pre_delay seconds`) or
`bus sfx reverb off 0.5`, and sends the change to the audio thread, which writes it through a
kira command writer to the effect (the latest change before the renderer's next buffer wins).

The five presets are `ReverbPreset`, in the contract's numbering: `tunnel` 0.25/0.55/0.6,
`station` 0.2/0.45/0.5, `stope` 0.35/0.75/0.4, `chapel` 0.4/0.85/0.5, `cavern` 0.45/0.88/0.3, with
pre-delays of 8 to 45 ms by the size of the space.

### Reverb zones are a scene section
`reverb_zone` on an entity (`ReverbZoneDesc`): a box of `half_extents` in the entity's frame or a
sphere of `radius`, a `preset` (or `Custom` with its own four numbers), a `blend` in world metres
and a `priority`. Once a fixed tick (`update_reverb_zones`, after the ambience) the zones at the
listener, the active camera, are blended: a zone's weight is 1 `blend` metres in from its face
and 0 at it; the zones are walked highest priority first, a priority's zones sharing, by weight,
the part of the blend their summed weight claims of what is left. The mix is the claimed parts'
sum (so a listener half out of every zone hears half the reverb) and the other three numbers their
weighted average (so a space keeps its character as it fades). A station inside a mine-wide tunnel
zone is thereby the station inside, both at its doors and the tunnel beyond. The walk is in
(priority, entity) order, so the sums are the same everywhere.

The zones drive the `sfx` and `ambience` buses; the music is not in the room. A bus gets a new
value only when the blend has moved by 0.02 on some number or turned on or off, eased over 0.25 s,
so a doorway is a handful of report lines and not one a tick.

The blend is in metres whatever the entity's scale, unlike a wind zone's falloff: Shaft Nine's
zones are unit boxes scaled to their rooms ("a box (its scale)"), and a blend in local units would
be a blend in room-widths.

### Gameplay overrides a bus: ABI 1.19
Appended to `AckeeApi` (ADR 0011), minor 19:

- `sound_set_reverb(host, bus, mix, feedback, damping, pre_delay, seconds) -> AckeeStatus`
- `sound_clear_reverb(host, bus, seconds) -> AckeeStatus`

with `ACKEE_BUS_MASTER`/`AMBIENCE`/`SFX`/`MUSIC` (0 to 3, the audio's own bus indices) and
`ACKEE_REVERB_MINOR`. Both post an `AudioRequest` (`BusReverb`, `ClearBusReverb`) applied at the
end of the frame in order with every other audio change; both are refused in a parallel tick, as
loops are; a bus that is not one is `ACKEE_ERROR`. Setting a bus holds it: the zones keep working
out what they would give it but do not send it, until `sound_clear_reverb` hands it back and it
eases to their value (to none, for `master` and `music`). The contract's call had no pre-delay;
it is in the ABI because a call cannot grow a parameter later.

The Rust SDK adds `Bus`, `Reverb` (with `OFF`, the five presets and `PRESETS`) and
`ctx.set_bus_reverb` / `clear_bus_reverb` / `has_bus_reverb`; the C++ SDK `ackee::Bus`,
`ackee::Reverb` (`Reverb::cavern()` and the rest), `ackee::reverb_presets` and the same three
calls, exported from the module. Both answer `false` on an older host. Graphs get
`native.sound_set_reverb` and `native.sound_clear_reverb`. Native code has
`audio::set_bus_reverb` and `audio::clear_bus_reverb`.

The zones would not have made the ABI unnecessary: they cover where the listener is, and a game
also changes a space's sound for reasons that are not places (a cave-in closing a stope, a
cutscene, a menu over the game).

### A light that is off is not a light
`LocalLight::is_dark`: a point, spot, rect or disc light whose strongest colour channel times its
intensity (in the renderer's candela, or candela a square metre for an area light) is at or under
1e-4, or is not a finite number, is dropped where the frame's lights are gathered, before the
budget, the clusters, the shadow slots, the fog's per-pixel beams and the characters' light
estimate. Nothing downstream changes, and nothing is allocated either way: the light and shadow
buffers are sized for the tier's budget, and the gathered list is built every frame already.

The threshold is a ten-thousandth of a candela because no exposure the engine offers lifts that
off black, and a fade from 0 to full crosses it in its first instant. A light switched by setting
its colour to black is dark too.

## Consequences
- A bus's reverb, on, costs about 2.2 ms per second of stereo 48 kHz audio (0.22 % of a core);
  off, nothing measurable. A hundred dark lights beside four lit ones cost 0.31 ms a frame against
  0.28 ms for the four alone, where counted they cost 2.4 ms; see `docs/perf.md`.
- Reports gain `bus <bus> reverb ...` lines, only in runs whose scenes have zones or whose games
  call the reverb; every existing report reads as it did.
- The reverb is not positional: a shot in the stope heard from the drift outside has the drift's
  reverb, not the stope's. Sends per sound (a sound's own wet level) would fix that and are not
  built; the game already makes distance by volume.
- Only the listener's position picks the reverb. Occlusion (a wall between the player and a
  sound) is not modelled.
- The editor places zones (Place Actors > Volumes > Reverb Zone, Add Component > Reverb Zone),
  draws them with their full-strength inner shape, and `scene.set_section` writes `reverb_zone`.
- The visibility switch the contract lists as "only if the budget needs it" is not built here
  ([ADR 0062](0062-a-visibility-switch.md) built it later the same day).
