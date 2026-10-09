# ADR 0094: UI and accessibility: more draws in the immediate-mode UI, strings in tables, a widget kit in both SDKs

- **Status:** Accepted (Phase 59)
- **Date:** 2026-10-09

## Context

The immediate-mode UI (ADR 0007) drew rectangles, images and text. Both games built rounded
panels out of rectangles, and Breachline wrote its own menu widgets. Neither game could be
translated. Store accessibility reviews now ask for captions, colour-blind options and a UI
scale. Phase 59 asked for all of this without giving up immediate mode; the retained UI
rejected in the Bevy review stays rejected.

## Decision

### Draws are `UiCanvas` commands, as before

Rounded rectangles, borders, linear and radial gradients, nine-slices and turned quads are new
`UiCommand` variants. Rich text is one more. The renderer turns each into triangles on the CPU,
in the same pass and with the same clip as the old draws, so there is no new pipeline and no
new shader. Rounded corners and ellipses are polygons of short segments. Gradients are vertex colours: a
linear gradient gives each corner of its quad the colour of where that corner falls along the
direction, which is exact because the blend is linear across the quad; a radial gradient is a
fan from the centre.
Clipping is Sutherland–Hodgman against the clip rectangle, polygon by polygon.

### Rich text is markup in the string

Spans are BBCode-like tags, parsed in `ackee_scene::rich_text`. `[icon=Action]` is resolved
before drawing into an image of the binding on the device the player last used, with the
binding's name as the fallback, so a prompt follows the player from keyboard to pad.

### World canvases are canvases with a placement

A `WorldCanvas` component holds its own command list. `ui_world_target` sends a module's draws
there until it sets the screen back, and every callback starts on the screen. The renderer
builds the canvas's triangles with the same code as the screen's and transforms them by the
entity's placement, or by a billboard facing the camera. They draw over the scene: depth
testing waits for a game that needs it.

### Strings are RON tables per locale; plurals follow CLDR

`strings/<locale>.ron` maps keys to text or to plural forms. The plural rules for the languages
a game is likely to ship are written out in `plural_category`, about a hundred lines, rather
than pulling in an ICU binding. Lookups fall back from the locale to its language to the
project's default, and a missing key answers with itself. The cook reports untranslated keys,
and `ackee strings extract` gathers the keys code and graphs ask for.

### Accessibility is player settings

Captions, colour vision, the UI scale, reduced motion and hold-to-toggle are
`accessibility.*` player settings, so an options menu needs no new calls. The colour-vision
filter is a 3×3 matrix applied last in the post-processing shader, from Machado et al. 2009
with daltonize correction. Captions come from a `captions.ron` keyed by sound file, and from
gameplay.

### The widget kit is SDK code, written twice

Widgets are not engine calls. They are a Rust module and a C++ header over the draws, ported
line for line, with the same arithmetic in the same order. A test drives every widget through
the same scripted input in both languages and compares the logs and the draw lists. Keeping
them out of the ABI lets a game copy and change them.

## Consequences

- ABI 1.40 adds twelve calls: seven draws, `text_get`, `locale_get`, `caption_show`,
  `ui_world_target` and `ui_world_hit`.
- Text shaping is still per character. Arabic, Hebrew and the Indic scripts load and fill but
  lay out unshaped and left to right until rustybuzz and a bidirectional pass are added.
- There is no screen-reader output and no colour-vision preview in the editor.
- A change to one SDK's widgets must be made in the other, or the cross-language test fails.
