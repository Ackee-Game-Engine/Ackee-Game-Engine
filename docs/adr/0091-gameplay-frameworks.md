# ADR 0091: Gameplay rules live in the engine, below the languages

- **Status:** Accepted (Phase 54)
- **Date:** 2026-10-09

## Context

Phase 54 asked for what Unreal and Unity ship for a game's own rules — gameplay tags,
attributes and effects, data tables, input contexts and smart objects — after both of the
engine's games wrote their own. The roadmap's tests ask that the order modifiers apply in is
fixed and identical in both languages, that a predicted effect the server rejects is rolled
back, that a CSV round trip is lossless, that a hold fires at its duration in a replay and that
two agents never claim one slot.

## Decision

### One crate of rules, reached from every language

`ackee_gameplay` holds the rules as plain data and functions, with no ECS, no I/O and no
engine: tags and queries, attributes and modifiers, effects and stacking, tables and CSV, smart
objects and claims. `ackee_scene::gameplay` puts them in a world: the components, the effect and
table libraries, the fixed-step systems and what gameplay asks. The script host reaches that
layer directly (it is below the engine), so ABI 1.37's calls are thin, and a Rust module, a C++
module and a graph all read an attribute's value from the same function. Identical results in
both languages follow from there being one implementation, not from two being kept in step.

### A fixed order, taken in the order modifiers landed

An attribute's value is `(base + Σ adds) × Π multiplies`, unless an override applies, in which
case the override with the highest priority — the latest of equals — is the value; the result
is clamped to the attribute's bounds. Sums and products run in application order, each modifier
numbered as it lands, so the float result does not depend on how a map was iterated.

### Prediction rolls back what it did

An effect applied as predicted remembers what it did to bases (an instant effect keeps its undo
until the server's word comes). Rejecting it removes its modifiers and restores the bases,
latest change first. This is the shape movement's correction already has, at the level of one
effect.

### The engine settles predictions as it corrects movement

A networked client's session keeps the tick it is predicting (`PredictionTick`), and an effect
gameplay predicts there records it (amended 2026-10-10; before, only gameplay's own
`settle_effect` ever settled one). When the server's state for a tick arrives:

- on an entity the client predicts, the comparison movement already makes decides: the state
  agrees, and the effects predicted up to that tick are confirmed; it does not, and every effect
  predicted there is undone, latest first, the server's state is taken, and the ticks since are
  played again, which predicts the later ones again;
- on any other entity, the server's attributes as of that tick answer every effect predicted up
  to it, applied or not: they are laid over the entity's, the predictions are dropped without
  undoing anything (an instance the server never applied goes, and the server's replicated values
  show what is in force), and the instant ones predicted since are done again over them, so a
  predicted hit stays shown until the server's word on it arrives.

### An amount is an attribute

An effect asset has fixed numbers, and a hit's damage is worked out by the game (the weapon, the
falloff, the armour). A modifier may name a `magnitude`, an attribute of the target whose value
its `value` is multiplied by as the effect lands (an attribute-based magnitude). The game sets a
meta attribute (`incoming_damage`) and applies the effect; the magnitude is read once, so a held
modifier keeps the amount it landed with. A modifier without one is exactly as it was.

### A table's row type is checked against the struct

A table names the reflected struct its rows are (`row_type`). The cook checks the cells against
the columns; the struct is known only where modules are loaded, so the check against it happens
there: the first time gameplay reads the table, the script host compares the columns with the
struct's fields (a component type, or a struct one of its module's components holds), and a
column that is not a field, a field with no column, or a type that differs is an error the
Problems panel lists, once. The table is still read by its columns. MCP's `gameplay.table`
reports the same.

### Input contexts are part of the input map

Contexts, triggers, modifiers and a player's overrides extend `InputMap`; a map without them
reads as it always did, and the existing `action_down`, `action_pressed` and `axis` answer
through the contexts. Triggers keep time on the real frame time, updated once a frame before
gameplay reads input, so a hold is as long paused as not and a replay fires it on the same
frame. Overrides are a file per player beside their settings, and a recording carries the
overrides in force (format 4) so a replay presses what the player pressed.

### Smart objects claim by entity

A slot's claim is its user's entity; claims are checked against the living each fixed step,
so a despawned user frees its slot without anyone having to remember to release it.

## Consequences

- Breachline's health, damage and rebinding can move onto these without changing its numbers,
  because its own rules were the same shape (base plus adds times multiplies). Its damage and
  healing are gameplay effects (2026-10-10). Its rebinding is not yet: its controls menu binds
  two keys an action, applies on Apply and takes a key off whatever had it, which needs gameplay
  to read and write an action's bindings; ABI 1.37 only rebinds to what was pressed this frame.
  The calls are ABI 1.49's.
- Tags in `tags.ron` are checked by logging where they are used, not by refusing to load: a
  typo is visible without stopping a level.
- Effects and tables are read by path, loaded once and cached; a changed file needs a reload of
  the libraries (the editor's hot reload does it), not of the scene.
- Replicating tags and attributes rides the existing replication sources; effects in flight are
  server state, and clients see their modifiers through the attributes.

## Addendum: an action's bindings, and Breachline's rebinding (ABI 1.49, 2026-10-11)

`input_bindings_get(context, action, out, capacity)` reads an action's bindings as the player has
them (their override, or the map's), and `input_bindings_set(context, action, bindings, count)`
gives it a list of the player's own, saved with the others and recorded with a replay
(`AckeeBinding`: a key, a mouse button, the wheel, a pad button, or a pad axis with a direction
and a threshold). Breachline's rebinding moved onto them: its actions are the context `on_foot`,
gameplay reads them with `action_down` and `action_pressed`, and its controls menu reads each
action's first two keys or buttons and, on Apply, sets the actions that changed, keeping what it
does not show (a pad's buttons). Its seven replays, run with the module before and after the move
on the same engine, report the same, apart from the loose barrels and crates, whose positions
already differ between two runs of one module in one process.

## Addendum: tags as filters (Phase 54a, 2026-10-26)

The tag query became the filter of three systems that had their own forms, each written as a
query's text (`"Ground.Wet, !Area.Village"`: required, `?` one of several, `!` absent), and each
asking nothing — and so changing nothing — when it is left out:

- **Scatter.** A `*.scatter.ron` lists tagged `areas` (circles and turned boxes, in the
  terrain's metres; `areas_from_scene` reads a scene's tagged trigger volumes, and `ackee terrain
  obstacles`, the editor's *Keep clear of the scene* and MCP's `keep_clear` write them), and a
  layer's `tags` keeps a point only where the tags of the areas it falls in match. Ground in no
  area has no tags. The filter is applied after every draw, so a dropped point never moves
  another, and a dropped point never makes room for one of its own layer: outside the areas a
  filtered layer is exactly the unfiltered one.
- **Behaviour.** A `tags(of: agent | key("target"), query: "...", aborts: ...)` decorator
  enters its node only while the agent's tags, or those of the entity a blackboard key holds,
  match; `aborts` works as an observer's. Tags are the entity's own and its effects'
  (`tags_of`).
- **Weather.** A weather volume's `affects` makes it felt only by those whose tags match.
  `weather_for(entity)` samples the field at an entity with its tags; every question asked of a
  place (`weather_at`, the camera's local weather, the surface grid, the wind and the storms'
  steering) is asked with no tags, so a volume that asks for a tag leaves places alone and one
  that only excludes is felt there as before. The weather section's `tracks` says whose feet and
  bodies press tracks into the surface grid. Areas of the ground are not tagged for weather:
  volumes are already areas, and what they do to the ground is theirs.

`weather_for` is reachable from gameplay only through the engine until a later ABI step adds a
call for it. (ABI 1.51 added it.)

## Addendum: abilities, cameras, rules and records (Phase 87, 2026-10-26)

Phase 54 left abilities, costs and cooldowns to game code. Phase 87 builds them from this
ADR's parts, as [ADR 0107](0107-game-rules.md) records: an ability's cost and cooldown are
effects, its gates are tag queries, its running tags are part of `tags_of`, and a predicted
activation is settled where predicted effects are, its cost and cooldown being predicted effects
themselves. `GameplayAbilities` replicates each granted ability's activation count, which is
what the client settles against and what de-duplicates a predicted cue. `ackee_gameplay` also
gained `cameras` (rigs, shakes, modifiers, blends) and `rules` (a thin match), and the gameplay
hash gained a row for each entity with abilities (none without, so no report changed).
