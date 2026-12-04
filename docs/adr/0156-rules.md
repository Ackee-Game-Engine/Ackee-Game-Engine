# ADR 0156: Rules

- **Status:** Accepted
- **Date:** 2026-12-04
- **Builds on:** [ADR 0153](0153-six-things-a-game-asked-for.md), Phase 26's module systems
  (ABI 1.52)

## Context

Ackee Engine is an ECS, but before this change only data and module systems were part of it.
The engine's own systems (physics, water, crowds, weather and the rest) always ran. A game
could add systems around them but could not stop one, check whether one was running, or put
its own in one's place. So a game that wanted its own physics, or no weather, had to work
against the engine. Being able to make a game entirely of data and systems is the main reason
to use Ackee Engine, so this was the first thing to fix.

## Decision

Every labelled system of the schedule is a **rule**: an entity with a `Rule` component (its
name, stage, module, whether it is on, and what replaces it). The schedule creates the rule
entities, keeps them up to date as module systems come and go, and reads them at the start of
every stage.

- **Switching off.** A rule that is off is skipped but keeps its place in the order, so
  switching it on again puts it back where it was. A switch takes effect from the next stage
  on.
- **Replacing.** A module system can declare `replaces = "physics"`, naming an engine label in
  the same stage. While the module is loaded, the replaced rule does not run and the replacer
  runs in its place: it inherits the replaced rule's predecessors and successors. A rule can be
  replaced only once, and a replaced rule cannot be switched on.
- **Lifetime.** Rule entities are not `SceneEntity`, so they are neither saved nor cleared with
  a scene. A module system keeps its rule entity, and its switch, across a hot reload.
- **Configuration.** A project's `[rules] disabled = [...]` starts rules off. The project's
  `game.toml` carries the list, and the player and server read it. A scene's `rules` map
  (`{"name": bool}`) switches rules while the scene is loaded, and they go back to their
  previous state when it unloads. A name that no rule has is kept until a rule with that name
  appears; the schedule warns about it once.
- **ABI 1.56** (`ACKEE_RULES_MINOR`) adds five calls after `terrain_paint`: `rule_count`,
  `rule_name`, `rule_state` (`ACKEE_RULE_ON`, `_OFF`, `_REPLACED`, or `_UNKNOWN`),
  `rule_stage` and `rule_set_enabled`. `AckeeSystemInfo` grows from 80 to 96 bytes with
  `replaces`. A module built against the old 80-byte struct has the missing bytes zero-filled,
  so it reads as replacing nothing. No existing entry changes.
- **Tools.** The editor's Systems panel lists every rule with a switch. While editing, the
  switch sets the scene's map and can be undone. While playing, it switches the running game's
  rule. MCP has `scene.rules` and `scene.set_rule`. Graphs have `Rule State` and
  `Set Rule Enabled` nodes.

## Consequences

- A game can turn off any engine system it does not want, and can put its own in place of the
  engine's (`samples/rules_rust` replaces `physics`).
- Rules are ordinary entities, so later phases can trigger them, declare them in data, and
  query them like any other entity.
- What one switch covers is limited by how the engine labels its systems: `physics` is the
  whole physics step. Finer control means splitting the labels, which later phases can do
  without changing the ABI.
- Rule entities use entity ids, so worlds have a few more entities than before.
