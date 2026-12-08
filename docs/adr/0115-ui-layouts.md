# ADR 0115: UI layouts: data the SDKs lay out themselves, to the bit, and draw as immediate-mode widgets

- **Status:** Accepted (Phase 82)
- **Date:** 2026-10-27
- **Builds on:** [ADR 0007](0007-immediate-mode-ui.md) (immediate-mode UI)

## Context

Game UI is immediate mode (ADR 0007): gameplay code draws rectangles, text and images each frame,
and Phase 59f gave both SDKs a widget kit (buttons, toggles, sliders, lists, text fields, focus
and pad navigation) drawing the same commands from the same input. There was no layout system,
no designer and no animation: every menu was positions in code. Phase 82 asked for layout files
with anchors, stacks, grids, overlays, scroll areas, safe zones, size boxes, styles and themes
(82a), a designer panel (82b), tweens and state transitions (82c), a stack of screens with back
handling, input contexts and modal dialogs (82d), and MCP tools (82e), while ADR 0007 holds, the
ABI stays where it is until the single ABI 1.51 step, and both languages draw the same.

## Decisions

### 82a: a layout is data; each SDK lays it out in its own code

A `*.ui.ron` file is a tree of nodes. A node is placed in its parent's content rectangle by its
slot, as a Unity `RectTransform` is: anchors (fractions of the parent, min and max on each axis),
a pivot, a position and a size, the size being the node's size where an axis's anchors meet and
added to the stretch where they differ. Stacks (`HStack`, `VStack`, either way round) give each
child its fixed length or a share of what is left by weight; a `Grid` fills cells of a size from
the left or the right; a `Scroll` stacks its children, clipped, scrolled by a value; a `SafeZone`
keeps its children inside the screen's safe area; a `SizeBox` clamps a node's size and fits an
aspect ratio. Leaves are rectangles, the kit's panel, text, images and every kit widget. Styles
are named, and a theme overrides styles field by field and may replace the kit's colours.

**Values bind by name.** The game sets values on its `Ui` each frame (`ui.set("score", 120)`):
text reads them as `{score:05}` or `{hp:.1}`, `visible` shows a node while one is true (`!name`
while it is false), `opacity` fades a node and its children by one, `repeat` lays a node's
children out a value's number of times (lives, inventory slots), and widgets read and write
theirs (a toggle's bool, a slider's number, a list's index, a text field's text). A button or a
changed widget fires its node's id (`ui.fired("play")`). Numbers are formatted by the layout code
itself, digit by digit from integers, never by a language's own formatter.

**Three copies, one arithmetic.** The engine's copy (`ackee_scene::ui_layout`, with serde, strict
about unknown fields) is the editor's and the MCP tools'; the Rust SDK (`ackee::layout`) and the
C++ SDK (`ackee/layout.hpp`) each read the file with a small RON reader of their own and lay it
out with the same operations in the same order, each written as its own statement, and the C++
header turns floating-point contraction off for clang and GCC as `ease.hpp` does. The parity
tests (`layouts_lay_out_the_same` in Rust, `cpp_layouts_lay_out_the_same` in C++20 and C++23)
lay five layouts out at seven window sizes (16:9 at three sizes, 21:9, 4:3, portrait, 1366×768),
five UI scales (0.5 to 2) and two moments of their animations, 350 layouts a language, and
compare every rectangle, clip and opacity to the engine's bit for bit; a scripted run of a
layout's widgets over twelve frames and a scripted stack of screens log and draw the same in
both languages.

**Why not the ABI.** The roadmap's sketch put layout loading and named values in an extension
table. Laying out in the SDKs keeps parity provable now (the three copies are compared directly,
with no ABI step between them), keeps the draws the kit's (so screen readers hear the widgets as
before, ABI 1.49), and needs no host state. What the ABI is still needed for is reading the file
from the assets (a module embeds its layout's text until then: `include_str!` in Rust, CMake's
`ackee_embed_text` in C++), reloading it when the designer saves, and layouts in graphs, which
cannot hold an SDK object: those are in the ABI 1.51 list.

*ABI 1.51 (2026-11-07, [ADR 0125](0125-abi-1-51.md)).* `asset_read_text` and `asset_generation` read a layout
from the assets and count its changes, behind both SDKs' `Ui::load` and `reload_if_changed`.
Graphs reach layouts the engine holds through plain `AckeeApi` entries (`ui_layout_*`,
`ui_screen*`) rather than the sketched extension table, and the engine lays them out and draws
them with the Rust SDK's own `ackee::layout` and widget kit, which now draw on a `Canvas` trait
the host implements. The ABI stays immediate: a layout is still evaluated into the kit's draws.

### 82b: the designer previews with the engine's copy

The editor's UI Designer tab opens a layout under the asset directory or makes one from a
template, and draws it with the engine's copy at a chosen window size and UI scale, so what it
shows is what the game draws there. It previews in the pseudo-locale (Phase 70f) and marks every
text that no longer fits its node, previews a safe area, a theme, a state or an animation
scrubbed to a time, and steps a gamepad's focus through the widgets in the order the kit visits
them. A click selects; a drag moves the node, its corner sizes it, and its anchors drag without
moving it (the slot is solved again for the same rectangle, rounded to a hundredth). Every change
keeps an undo history, and a layout with a problem (an id used twice, a style, an animation's
node or a curve that is not there) is not written.

### 82c: tweens on the engine's curves, behind a curve interface

An animation is a set of tracks, each moving one node's X, Y, Width, Height, Opacity or Scale from
a value to a value after a delay, over a duration, by an easing curve; it may loop. A state sets
properties, and going to a state tweens every property any state sets from where it is to the
state's value (or back to rest) by the layout's transition. Tweens use Phase 31f's polynomial
curves (`ackee::ease`, identical to the bit in both languages) through a `TweenCurve` interface.
**Deviation:** the roadmap asked for Phase 81's curves, which do not exist yet (Phase 80's curve
editor is being built on another branch); when they do, they become one more kind of
`TweenCurve`, named by a track's `curve` beside its `ease`. *(Update 2026-12-08: the curves exist
(`ackee_curve`, [ADR 0118](0118-cinematics.md)), but a track still takes only an `ease`.)*

### 82d: a stack of screens in the SDKs

`Screens` is a stack of `Ui`s: every screen draws, bottom first; only the top one gets the input,
so a click under a dialog reaches nothing; back closes the top screen unless its layout says
`back: false`; a modal screen dims those under it; and a screen's layout can name an input
context (Phase 54d), made active while it is on the stack. What a screen's buttons do is the
game's: it pushes and pops in answer to `fired`.

### 82e: MCP tools edit through the same code

`ui.layouts`, `ui.layout` (the tree, with every node's rectangle at a window size and scale),
`ui.create` (from a template), `ui.add_node`, `ui.set_node` (a node's fields as the file has
them, its slot merged), `ui.move_node`, `ui.remove_node` and `ui.set_style` read and write the
files through `ackee_scene::ui_layout`; an edit that would leave a problem is refused with the
problem named and the file left as it was.

## The proof in this repository

The roadmap's "done when" names Fogbound, which lives in a separate repository that is paused.
In its place Ackee Blaster's HUD (score, lives, the fading title and the game over screen) is
rebuilt in both languages from `samples/blaster_assets/ui/hud.ui.ron`, and
`ackee_engine/tests/ui_layouts.rs` plays the parity replay and then 6,300 frames more (until the
game over screen has been up for 5,364 frames) through each language's module, hashing every
frame's UI commands: the hash was recorded from the hand-written HUD before it was replaced, and
both rebuilt HUDs give it, 34,024 commands, bit for bit. Fogbound's main menu and options screen
are follow-up work in its own repository.

## Consequences

- A game's UI can be made in the editor and drawn in either language, identically, with no
  change to the ABI and with screen readers hearing it as before.
- The layout code is in three places. The parity tests compare all three to the bit, as the
  easing curves, the maths and the strings already are.
- A layout reaches a module as embedded text until ABI 1.51 reads assets; until then a change in
  the designer needs the module rebuilt. *(2026-11-07: ABI 1.51 reads assets, so a module that
  loads its layout with `Ui::load` takes a change at run time; embedded text still works.)*
- The kit's widgets draw in the kit's colours, not faded by a node's opacity; text, rectangles
  and images fade.
