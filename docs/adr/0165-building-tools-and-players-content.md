# ADR 0165: Building tools and players' content

- **Status:** Accepted
- **Date:** 2027-01-01
- **Builds on:** [ADR 0157](0157-engine-components-as-data.md) (engine data), [ADR 0158](0158-triggers.md) (events that run systems), [ADR 0162](0162-large-editable-worlds.md) (ground and roads built in the game)

## Context

Games that let players build need the same things whatever is built: a ghost that shows where a piece
would stand, pieces that line up, curves through a few clicks, and a way to keep, share and
check what was made. What was made then has to be safe to open on someone else's computer.

## Decision

**`place_cast` answers and changes nothing.** It says where a thing would stand, on a grid, a snap
point or along a surface, and what stands against it. The game draws its own ghost, asks its own
questions about money or permission, and spawns. An engine that placed things itself would have to
know all of that.

**Snap points are a prefab's.** A point has a place, a way out and kinds, as bits with the game's own
meaning. What snaps faces that way, so fences, walls and track join end to end.

**A gate is a box with a place in an order.** It looks at the way each body came between steps, so a
fast one is not missed and a pass is timed to a part of a step. Who came how far, rounds and
standings follow from the order alone. Checkpoints, laps, obstacle courses and queues are all this.

**Content is a package: one file with a manifest and a prefab.** It uses the pack format the engine
ships games in. What was made from the game's prefabs is kept as those prefabs with what was changed,
so packages are small and get the game's later fixes. They are used from a folder of their own,
`user/<name>/`, and so cannot stand in for a file of the game.

**A package is checked before it is used, and the open file that was checked is the one used.** Some
things no package may do: bring visual scripts or native code, name files outside itself and the
game, or take files away. The rest is the game's, in a rules file: how big, how many of what, which
assets and components, where. `ackee pack` checks by the same code.

**Workshop items are content like any other.** What the store installs is listed, checked and used the
same way, because a file from the store is no safer than a file from anywhere else.

## Consequences

- Twenty-two calls are added to the table, and nothing in it changes. They are not for graphs.
- A thing that was spawned has its collider and snap points from the next step on, so pieces placed in
  one tick do not see each other. People click more slowly than that; code that lays a row places one
  a tick.
- A reference from one saved entity to another is not kept in a package, and of a thing made from
  a prefab only its place, name, changed properties, gate and snap points are.
- An entity whose own callback is running cannot be saved by it: nobody else may read its component
  until the callback returns.
- A package's hash tells two players whether they have the same files. It is no proof against someone
  who sets out to make two alike.
- The Steam part of this is written against Steamworks' documented interface. It is compiled only where
  the Steamworks SDK is, as the rest of the shim is, and has not been run against Steam yet.
