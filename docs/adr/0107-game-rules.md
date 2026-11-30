# ADR 0107: Game rules: state graphs, abilities built from effects, cameras as data, a thin match, typed records, and deeper trees

- **Status:** Accepted (Phase 87)
- **Date:** 2026-10-26

## Context

Phases 45 and 54 built behaviour trees, perception, tags, attributes, effects, tables and smart
objects ([ADR 0083](0083-behaviour-trees.md), [ADR 0091](0091-gameplay-frameworks.md)). What
every game still wrote for itself was the rest of a game's rules: an enemy as an enum of states
and a `match`, an ability's cost and cooldown and its predicted cue, the camera behind the
player, who is playing and what survives a level change, and save data with a shape that changes
as the game is made. Phase 87 asked for all of them, built from the pieces that exist, with no
ABI change until the single 1.51 step after the 68g build agents.

## Decision

### State graphs are a graph kind with an interpreter, like behaviour trees

`GraphKind::StateMachine` (`*.states.ron`) holds a `machine` — states with `enter`, `tick` and
`exit` functions, a `tick` schedule (`every`) and a `score`; transitions on an event, a
condition and a time in the state (`after`), by priority then file order, from a state or from
`*`; event bindings; and a `utility` that moves between scored states — and the asset's
functions, compiled to the same bytecode and run on the same VM, through the same script host,
as a behaviour tree's. `ackee_graph::state_graph::StateRunner` interprets it, as `TreeRunner`
interprets a tree, so the debugger reads the state and a trace of changes (with their reasons)
directly and the editor lights the state of the first entity running the file.

A step is fixed in one order (entry on the first step; then events, then conditions and timers,
then utility, then the state's tick) and every time is whole fixed steps. That is what makes a
machine *twinnable*: the sentry sample's Rust and C++ modules write the same machine by hand,
following the documented order, and the parity row requires the three to report the same.

Events come from the engine (`send_event`), from a bound blackboard key (set by any gameplay
language, consumed by the machine) and from a bound input action. The key binding is how C++,
Rust and component graphs raise a machine's events before ABI 1.51 carries `send_event`
(since 2026-11-07 they also call `state_machine_send`).

Rejected: compiling a machine into a component graph's event graph. The state, the schedule and
the reasons would be graph variables and branches, unreadable to the debugger, and nothing about
the runner's order could be documented for a twin to follow.

### Abilities are effects, tags and tasks, settled as effects are

An `*.ability.ron` names a `cost` effect (instant, paid on commit), a `cooldown` effect (timed;
its tags, or its being in force, block reactivation), `required` and `blocked` tags,
`active_tags`, the tags it `cancels`, latent `tasks` (wait, wait for a gameplay event with a
timeout, apply an effect, fire a cue, commit, an external task gameplay finishes) and `cues`
(on activate, commit or end, with a sound). Cost and cooldown being effects means a client's
predicted activation needs no settlement of its own for them: they are Phase 54b predictions at
the activation's tick, undone or superseded with the rest.

The activation itself is settled at the same places in `netplay` as effects: confirmed when the
server's state for the tick agrees, taken back (no end cues, its serial given back) when it does
not, or answered by the server's replicated activation counts on an entity the client does not
predict. Cues carry `(ability, serial, cue)` keys; the client's count follows the server's when
it predicts nothing, so its next prediction has the server's next serial, and the server's
announcement of an activation the client predicted is skipped: a predicted cue plays once. Only
activation counts replicate (`GameplayAbilities`, one `u32` per granted ability): a cue list in
the replicated state would make every predicted entity's state differ from the server's.

Behaviour trees reach abilities without a script call: `task(ability("..."))` activates and
waits, and an abort cancels.

### Cameras are rigs as data, stepped after the physics

`ackee_gameplay::cameras` is arithmetic only: first person, follow, orbit and a spring arm whose
arm shortens at once against what a sphere cast meets and grows back with lag; shakes from
seeded integer-hash value noise (no random state); modifiers (a field-of-view kick and a local
offset with blend in and out); and a director blending view targets linearly or eased. The
engine steps rigs once a fixed step after the physics, in entity order, so a replay moves the
camera bit for bit.

### The match is thin; persistence is the engine's until Phase 26

`GameRules` (players, teams filled evenly, scores, kills, respawn timers, waiting, warm-up,
playing, ended, and a winner by score or a draw) is data stepped on the fixed tick, raising
events. Possession is a component (`pawn` sections, `possess`); a respawn spawns the rules'
`pawn` prefab at a `Rules.PlayerStart`. Resources survive a scene change and globals do not, so
the match, its players and `PersistentState` (named values) are resources. Phase 26's module
resources would let a game keep its own typed state; until they exist this is the engine's,
reached by name, and the dependency is recorded.

### Typed records with migrations, written on a worker

`ackee_scene::save_records`: a `SaveRecord` (a serde structure with a `KIND` and a `VERSION`,
and `migrate(from, value)` on RON values one version at a time) or a data `RecordSchema` (typed
fields, defaults, and `Rename`, `Add`, `Remove`, `Scale` steps) for languages without serde.
Records are slots as Phase 39a writes them — beside themselves, renamed, the old one kept as
`.bak`, read back — under a header naming the kind, version and checksum. A record newer than
the code is refused, not guessed at. The engine encodes on the calling thread (a copy of that
tick's state) and writes on a worker; the bytes are the inline write's. Finished writes go to
the cloud once a frame through Phase 44's `upload_save`, and Phase 44's fetch brings records
from another machine with the scene saves, because they share the `saves/` names.

### Trees get services; perception gets team and touch; queries get four generators

A `service(function, every)` decorator runs on entry and on its schedule while its node runs.
Touch is the agent's physics contacts after the last step and touches gameplay reports; the
team sense passes on what teammates within a radius sensed themselves this step, as the weakest
sense and never twice in a step. `Sense` gained `Team` (weakest) and `Touch` (between sight and
damage) without reordering the old senses. Environment queries gained `donut`, `cone`, `line`
and `path` (along the navigation path). The editor draws a behaviour tree on a canvas laid out
by `tree_layout`, with the running branch lit.

## Consequences

- Nothing that existed changes its numbers: the new scene sections, systems and replicated
  component do nothing for entities without them, the gameplay hash only grows rows for
  entities with abilities, and the report gains no field.
- ABI needs, for the 1.51 step: state machines (`state_machine_start`, `state_machine_send`,
  `state_machine_state`), abilities (`ability_grant`, `ability_revoke`, `ability_activate`,
  `ability_cancel`, `ability_active`, `ability_event`, `ability_finish_task`, `ability_cue_next`),
  cameras (`camera_view_target`, `camera_shake`, `camera_modifier_add`,
  `camera_modifier_remove`, `camera_rig_turn`), rules and players (`rules_join`,
  `rules_player`, `rules_score`, `rules_killed`, `rules_phase`, `pawn_possess`, `pawn_of`,
  `persist_set`, `persist_get`), records (`record_save`, `record_load` over a schema), and
  `ACKEE_SENSE_TEAM` and `ACKEE_SENSE_TOUCH` (until then the call reports a team sighting as
  sight and a touch as damage). The report of Phase 87 lists the signatures. *(2026-11-07: all
  added in ABI 1.51, [ADR 0125](0125-abi-1-51.md), with text kept out of the structs: a cue's
  names, a player's name and team, a persisted text and a record's fields go beside them. A
  module built before 1.51 is still told sight or damage for a team sighting or a touch.)*
- A state graph keeps no variables: its state is the blackboard, globals and components, as a
  behaviour tree's is.

## Addendum: typed state across scene changes (2026-11-15, Phase 26)

This record named Phase 26 as the way a game will keep typed state of its own. It is built.

- **Persistent module resources.** A module resource declared persistent (`ACKEE_DATA_PERSISTENT`,
  `#[resource(persistent)]`, `ACKEE_RESOURCE_PERSISTENT`) survives a scene change, as the match
  and `PersistentState` do. Every other module resource is reset to its defaults by the change,
  as the globals are cleared. A later scene's `resources` map does not overwrite a persistent
  one, and a save sets it.
- **The named values are a convenience over it.** A name that is a resource's field
  (`Resource.field`, or qualified) reads and writes that field. `persist_set` and `persist_get`
  in both SDKs and the graph nodes take the same names. Any other name is kept in
  `PersistentState` as before. A field cannot be forgotten: `forget` answers false.
- See [ADR 0151](0151-data-and-systems.md)'s addendum.

