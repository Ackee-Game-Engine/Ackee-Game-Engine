# ADR 0059: Animators that follow another, and a clip's time as a field

- **Status:** Accepted
- **Date:** 2026-09-29

## Context
Fogbound's first-person view models are separate models on one skeleton. The weapon is one
model; the survivor's hands are another, in either body; the sleeves are a third, in eight
styles, and the suit's sleeve carries the shirt cuff under it as a fourth. The survivor the
player made decides which hands and which sleeve are spawned, and they are spawned as children
of the weapon's entity. For a reload to move the magazine, the hand that carries it and the
sleeve round that hand together, every one of those pieces has to be posed alike every frame.

Every skinned model already gets its own `Animator`. The character creator kept its pieces in
step by spawning them in the same frame and playing the same clips, so their clocks advance
alike. That does not survive a piece spawned later (a sleeve changed mid-clip), a clip
restarted on one piece and not another, or clips duplicated into every piece: 342 arm models,
each with a copy of its weapon's clips.

A reload also has to last exactly as long as the gameplay says. Its length changes with perks
and upgrades, and the gameplay puts the ammunition in at the moment the magazine seats. Speed
scaling a clip from outside drifts from the gameplay's own clock, and the gameplay API could
read an animator's time but not set it.

## Decision

### `follow`
`Animator::follow` (scene `AnimatorDesc::follow`, reflected `Animator.follow`). After every
animator has been advanced and sampled, `update_animations` gives each follower its leader's
pose: the leader is the nearest ancestor by `Parent` whose animator does not itself follow, so
a chain of followers reaches the one that plays clips, whatever order they are visited in. The
match is by joint name, kept per leader skeleton and made once; a joint the leader has not got
keeps the follower's rest pose. The follower's overrides still apply on top and its palette is
built from the copy as usual. A follower without a leader plays its own clips.

Matching by name rather than index lets each piece carry only its own joints: a sleeve needs
the forearm, not the weapon's slide. Copying *local* poses means a piece's own rest pose is the
leader's for every joint the leader keys; a rig that differs between pieces (two bodies'
fingers) keeps those joints unkeyed in the leader and keys joints whose rest is the same in
every piece.

### `time`
The reflected `Animator` has `time` (the base layer's clip time, `set_time` on write). A game
sets it every frame from its own clock through `set_field`, and the animator's own advance by
the frame's delta happens after the scripts, so the game writes its time less that delta.

## Consequences
- No ABI change: `follow` is a scene field and both are reflected fields, reached through
  `component_set_field`.
- Following costs one pose copy per follower per frame and a walk up its parents.
- Morph weights do not follow; nothing needs them to yet.
- Written scenes keep their bytes: `follow` is left out when false.
