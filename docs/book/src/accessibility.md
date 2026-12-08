# Strings, captions and accessibility

Phase 59 gave games what store accessibility reviews and translators ask for: string tables
with plural rules, captions, colour-vision filters, a UI scale, and settings for reduced motion
and hold-to-toggle. Everything a player chooses lives in their settings, so an options menu
sets it with the settings calls every game already has.

## String tables

A game's strings live in `strings/<locale>.ron` under its asset directory: one table per
locale, mapping a key to its text, or to its plural forms.

```ron
// strings/en.ron
{
    "menu.play": "Play",
    "hud.greet": "Hello, {name}!",
    "hud.coins": (one: "{count} coin", other: "{count} coins"),
}
```

```ron
// strings/pl.ron
{
    "menu.play": "Graj",
    "hud.coins": (one: "{count} moneta", few: "{count} monety", many: "{count} monet", other: "{count} monety"),
}
```

`{name}` is filled from the arguments, and `{{` and `}}` are braces. A plural entry needs
`other`; it may also give `zero`, `one`, `two`, `few` and `many`, chosen by the locale's CLDR
rules from the argument named `count`. The rules cover English, German, Dutch, Swedish,
Danish, Norwegian, Finnish, Estonian, Catalan, Galician, Italian, Spanish, French and Portuguese, Polish, Russian and Ukrainian,
Arabic, Hindi and Bengali. Every other language always takes `other`, which is right for
Japanese, Chinese and Korean; a game in another language with plurals needs its rule added.

```rust
// Rust
let play = ctx.text("menu.play", &[]);
let greeting = ctx.text("hud.greet", &[("name", &player_name)]);
let coins = ctx.text_count("hud.coins", coins as i64);
```

```cpp
// C++
const std::string play = text("menu.play");
const std::string greeting = text("hud.greet", {{"name", player_name}});
const std::string coins = text_count("hud.coins", coin_count);
```

A key is looked up in the run's locale (`pt-BR`), then its language (`pt`), then the project's
default locale (`en` when it has an English table). A key no table has answers with itself, so
a missing string shows on screen as its key rather than as nothing.

The locale is, in order:

1. `ACKEE_LOCALE`, for tests and parity runs;
2. `--locale pt-BR` on the command line, or Steam's `-language brazilian`;
3. the environment's (`LC_ALL`, `LC_MESSAGES`, `LANG`);
4. the project's default.

`locale()` says which it is.

`ackee strings extract [project-dir]` reads the project's code, graphs and scenes for the keys
they ask for (`text("…"`, `text_count("…"`, `text_get("…"` and a graph's `text_get` node) and
adds those the default locale lacks to its table, so a translator has every key in one file.
`ackee cook` warns about every table that lacks keys the default locale has.

## Numbers, dates, currencies and ordinals

A template formats its arguments the way the run's locale writes them (Phase 70f), from
ICU4X's CLDR data:

```ron
// strings/en.ron
{
    "hud.score": "Score: {points:number}",
    "hud.accuracy": "{hit:number:1}% on target",
    "shop.price": "{amount:currency:EUR}",
    "save.when": "Saved {when:date}",
    "race.place": (ordinal: true, one: "{count}st", two: "{count}nd", few: "{count}rd", other: "{count}th"),
}
```

`{points:number}` is `12,500` in English, `12.500` in German and `12 500` in French;
`{hit:number:1}` keeps one digit after the separator; `{amount:currency:EUR}` puts the euro
sign where the locale does, with the currency's own digits (`€4.50`, `4,50 €`, and no
decimals for the yen); `{when:date}` turns an ISO date (`2026-10-26`) into the locale's, with
`:short` and `:long` for the other lengths. Arguments are passed as they are today, as text:
`text("hud.score", [("points", "12500")])`. An argument that is not a number or a date goes in
as written.

A plural entry with `ordinal: true` chooses its form by the language's *ordinal* rules, which
are not its cardinal ones: English's `one` is 1st, 21st and 101st, `two` 2nd and 22nd, `few` 3rd,
and `other` everything else, 11th to 13th included. Pass the number as `count`.

## Translators: PO and XLIFF

`ackee strings export --locale ja` writes `translations/ja.po` (gettext PO, which Poedit,
Weblate and Crowdin read) with every key of the default locale: its text as the source, the
Japanese where the table has it, and the key as the entry's context. `--format xliff` writes
XLIFF 2.0 instead (`translations/ja.xlf`), for memoQ, Trados and Phrase. A plural entry becomes
a PO plural with a form for each of the language's CLDR categories and the header's
`Plural-Forms`, or an XLIFF unit for each category (`hud.coins#few`).

`ackee strings import --file translations/ja.po` reads the translator's file back into
`strings/ja.ron`, the locale its header names: each translation replaces the table's, entries
left empty or marked fuzzy are skipped, and the table's other keys stay. XLIFF 1.2 files import
too.

## Switching language while the game runs

The engine's `strings::set_locale(world, "ja")` switches a running game: the locale's table is
loaded if it was not, every string from the next lookup on is in it, and the fonts by locale
follow. A game's options menu calls `ctx.set_locale("ja")` (C++ `set_locale`, the graph node
**Set Locale** under Text|Strings; ABI 1.51), which answers false for an empty or unknown locale;
the editor's **Show ▸ Language** does it for the game being played.

## The pseudo-locale

The pseudo-locale, `qps-ploc` (Windows' name for it), answers every key with the default text
accented, in brackets and 40% longer: `Start` is `[Šţáŕţ]`, and `Press {key} to jump` keeps its
placeholder. Text a layout cuts short loses its closing bracket, text 40% longer than English
(about what German and Finnish need) shows where it overflows, and text that never went through
a string table stands out unaccented. Run with `--locale qps-ploc`, or choose **Pseudo (accented,
40% longer)** in the editor's **Show ▸ Language** while playing.

## Captions

`captions.ron` beside the scene names the line each sound says. Whenever the sound plays, its
caption shows for the time given:

```ron
{
    "audio/ada_greeting.ogg": (speaker: Some("Ada"), text: "dialogue.ada.greeting", seconds: 2.5),
    "audio/door_creak.ogg": (text: "[door creaks]", seconds: 1.5),
}
```

`text` is a string key or the line itself. Gameplay shows its own with `show_caption(speaker,
text, seconds)`. Captions are drawn at the bottom of the screen, newest last, in the player's
size and on a box of the player's opacity. A game report lists every caption shown, captions
on or off.

A [sequence](sequences.md) has a caption track of its own, for lines that are not one sound
each, or that a cutscene times itself:

```ron
captions: [
    (time: 0.5, speaker: Some("Ada"), text: "dialogue.ada.bridge", seconds: 2.0),
    (time: 3.0, text: "[thunder]", seconds: 1.0),
],
```

The Sequencer adds one at the playhead (speaker, line or key, seconds) and shows the track as a
row of its own.

## Right-to-left and complex scripts

A line in Hebrew or Arabic, in an Indic script, Thai, or with combining marks is put in visual
order by the Unicode Bidirectional Algorithm and shaped by rustybuzz (HarfBuzz's shaper in Rust),
in the font that draws it: Arabic letters join, ligatures form, Devanagari and Bengali make
their conjuncts and put their vowel signs where they go, marks stack, and numbers in a
right-to-left line keep their own order. Each line takes its direction from its first strong
letter. The font must have the script's glyphs; the engine's default font (Hack) has Latin,
Greek and Cyrillic, so a game in another script loads a font of its own (`ui_font`, [In-game UI](ui.md)). Every
other line is laid out exactly as before.

## Screen readers

A running game gives a screen reader (Narrator, NVDA, VoiceOver) what it shows as text: each
line, text box and rich text on the screen's canvas in the order they were drawn, with a rich
text's button icons read as their names, and the captions showing as a live region, spoken as
they change. Nothing is built while no screen reader is listening.

Widgets are read for what they are. `ui_accessible(role, label, focused)` (ABI 1.49) tells the
engine about a widget drawn this frame -- a button, toggle, slider, list item, tab, text field,
cycler or plain label (`ACKEE_ROLE_*`, `AccessRole` in both SDKs) -- and the widget kits make the
call for every widget they draw, with its value in the label (`Volume: 80%`, `Invert Y: on`). Each
becomes a node of its role after the screen's text, and the focused one has the screen reader's
focus, so the player hears the widget and its kind as the focus moves.

The editor's panels are read too: egui builds the tree for them.

## Previewing colour vision in the editor

**Show ▸ Colour Vision** in the viewport shows the scene and its UI as a player with
protanopia, deuteranopia or tritanopia sees them, at full strength, through the same filter the
`accessibility.color_vision` setting uses. It changes nothing in the scene or the project.

## Player settings

| Setting | Meaning |
| --- | --- |
| `accessibility.captions` | 1 (the default) shows captions, 0 hides them |
| `accessibility.caption_size` | caption text size in UI units (default 28) |
| `accessibility.caption_background` | the caption box's opacity, 0 to 1 (default 0.6) |
| `accessibility.color_vision` | 0 normal, 1 protanopia, 2 deuteranopia, 3 tritanopia |
| `accessibility.color_vision_simulate` | 1 shows what the deficiency sees instead of correcting for it |
| `accessibility.color_vision_strength` | 0 to 1 (default 1) |
| `accessibility.ui_scale` | every canvas's scale (default 1, from 0.5 to 2) |
| `accessibility.reduce_motion` | 1 asks the game for less motion |
| `accessibility.hold_to_toggle` | 1 asks the game to turn holds into toggles |

The colour-vision filter is the last step of post-processing. It corrects with the daltonize
method, built on Machado, Oliveira and Fernandes's 2009 simulation matrices at full severity:
what the player cannot tell apart is moved to where they can. With `simulate` it shows the
simulation itself, so a designer can see the game as a player with the deficiency would. The
UI scale is described in [In-game UI](ui.md#the-ui-scale).

The engine does nothing with `reduce_motion` and `hold_to_toggle` by itself. They are there for
the game to read (`setting("accessibility.reduce_motion")`) where it shakes the camera, flashes
the screen or asks the player to hold a button.

## Not yet

- A text field's caret moves by Unicode scalar, not by grapheme cluster, and in logical order:
  in right-to-left text it moves the other way to what the eye expects.
- What a paste reads from the system clipboard is not in an input recording, so a replay of a
  run that pasted from outside the game pastes what the machine holds then.
