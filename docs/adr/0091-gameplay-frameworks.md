# ADR 0091: Gameplay rules live in the engine, below the languages

- **Status:** Accepted (Phase 54, in part)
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
effect; it does not re-simulate the ticks between.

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
  because its own rules were the same shape (base plus adds times multiplies).
- Tags in `tags.ron` are checked by logging where they are used, not by refusing to load: a
  typo is visible without stopping a level.
- Effects and tables are read by path, loaded once and cached; a changed file needs a reload of
  the libraries (the editor's hot reload does it), not of the scene.
- Replicating tags and attributes rides the existing replication sources; effects in flight are
  server state, and clients see their modifiers through the attributes.
