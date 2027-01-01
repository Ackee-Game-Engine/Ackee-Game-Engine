# ADR 0159: Rules declared in data

- **Status:** Accepted
- **Date:** 2026-12-31
- **Builds on:** [ADR 0156](0156-rules.md) (rules), [ADR 0158](0158-triggers.md) (triggers)

## Context

What a game does when something happens was written into a system: its trigger, the entities it
looks for and its numbers were all code, so changing any of them was a build. Visual scripts
could not be systems at all.

## Decision

**A scene names a rules file.** `rules_file` is a RON file of rules, each with a name, a stage,
a trigger, the components an entity must and must not have, its order, and a call with
parameters. It is separate from the scene so that several scenes can share one and so that it can
be reloaded without starting the scene again. It is not the scene's `rules` map, which switches
rules, nor the environment's `rules`, which is a match's.

**Code is functions called by name.** A call is a module's own function (`my_game.open_door`) or
a component's (`my_game.Door.open`). The second kind exists in every language already, and a
visual script's functions are its component's, so a graph can be what a rule calls. The first kind
is a table in the module's description (`AckeeModuleExt::functions`) in the shape a component's
functions have. The plan had a registering call; a table is read and checked with the rest of the
module, and goes with it at a reload.

**Who it is for.** Without a trigger a rule calls once for each entity that matches, on every run
of its stage. With one, an event on an entity calls for that entity if it matches, and an event of
the world calls for every entity that matches. A rule that names no components calls once. A
component's function implies its component. The function finds its entity as `ctx.entity()` and the
one event behind the call in `ctx.events()`.

**Each is a rule like any other.** A data rule is a main-thread system called `rules.<name>`, so
the switches, the listing, the order and the trigger all work as they do for a module's system.

**Checked, and never fatal.** A file's functions, parameters and their types, components, trigger
and order are checked when the scene loads and again when a module comes, goes or reloads. A rule
that does not fit is left out with its reason logged and listed, and the rest run. An order that
goes round in a circle is dropped, where a module's would stop the game: this is data, often being
edited while the game runs.

**`system_delta`** gives the running rule's time step. A system has it in its context; a function
called for a rule had no way to ask.

## Consequences

- Wiring changes without a build, and the file is read again when it changes on disk.
- Rules run one at a time on the main thread, with a lookup for each call. Work over thousands of
  entities every frame belongs in a system.
- A parameter cannot be an entity, since a file has no name for one that lasts.
- A component's function has no `events()`: it may be called by anything.
- Only the main scene's file is used. Scenes added to it bring entities, not rules.
