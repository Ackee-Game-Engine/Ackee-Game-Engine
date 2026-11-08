# ADR 0104: Text for every language: UAX #14 with dictionaries, fonts by locale, distance fields as a style, editing in the widget kits, ICU4X for formatting

- **Status:** Accepted (Phase 70)
- **Date:** 2026-10-26

## Context

Phase 59d shaped and reordered the lines that need it (ADR 0094's amendment), but text still
wrapped only at an ASCII space, so a Chinese or Japanese paragraph never wrapped and a Thai one
could not. Han characters were drawn from whichever fallback font came first, so a Japanese
game drew Chinese shapes. Text drawn large, on a world canvas or zoomed went soft, since the
atlas rasterizes at the drawn size. The widget kits' text field appended and erased at the end
and nothing else, and a translator had only RON tables, plural rules for a dozen languages and
no way to format a number, a date or a price. Phase 70 asked for all of this, and for every
existing image to stay as it is.

## Decision

### Line breaking is UAX #14, with dictionaries for the scripts that need them, and one tailoring

`unicode-linebreak` (Apache-2.0) gives the break opportunities of the Unicode Line Breaking
Algorithm. Runs of class SA (Thai, Lao, Khmer, Myanmar), which UAX #14 leaves to a dictionary,
are broken by ICU4X's `icu_segmenter` with its compiled dictionaries (Unicode-3.0, pure Rust,
about 1.8 MB of data). One tailoring keeps existing text where it was: after every space is a
place to break, as it was before, where UAX #14 alone would keep `!`, `?`, `/`, `;` and closing
brackets with the word before them even after a space, and breaks a run of spaces only at its
end. Lines are filled greedily by summing widths from the line's start in the order the old
layout did, so a line of words breaks where it always did, to the bit, and text with no width
is not broken at all. `unicode-linebreak` 0.1.5 differs from the Unicode 15.0 test data in 59 of
its 7,654 tests, all in three corners (East Asian wide opening brackets in LB30, LB30b's
unassigned pictographs, and the data's tailoring of numbers), and the test checks that every
difference is one of them.

Using ICU4X's `LineSegmenter` for everything was the alternative: it implements the newer UAX #14
with tailorings. It was not taken because the roadmap and the tests are written against the
reference algorithm, and `unicode-linebreak` is small and exact for it; ICU4X stays for what only
it has, the dictionaries.

### Fonts are chosen by locale ahead of the fallbacks

`[ui.locale_fonts]` names fonts per locale or language. A character is drawn from the first
font of its chain that has it: the font asked for, then the run's locale's fonts, then the
project's fallbacks, then Hack. The locale's fonts are found by the locale, then for Chinese by
script (`zh-TW`, `zh-HK` and `zh-MO` take `zh-Hant`, the rest `zh-Hans`), then by language. With
none named the chain is what it was. Separate regional fonts were chosen over one Pan-CJK font
with `locl` features: a game ships only the regions it supports, and the coverage and shaping
code needs no language tag.

### Distance fields are a style; the coverage atlas stays the default

A multi-channel signed distance field per glyph (Chlumsky 2015) is generated in pure Rust in
`ackee_render::msdf`, written for the engine: edges from the outline, coloured at corners as
msdfgen's simple colouring does, per-channel pseudo-distances to the flattened edges, the sign
from the outline's orientation and the winding number, msdfgen's simplest error correction, and
the true distance in alpha. The crates that port msdfgen (`fdsm`) bring `nalgebra` and `image`,
and the bindings bring C++. Fields are made on demand at run time, 48 texels to the em with an
8-texel range, into a second atlas, and drawn by a second pipeline (`fs_ui_field`) whose edge is
a pixel wide at any scale from the texture coordinates' derivatives. Outlines and soft shadows
read the true distance at a wider edge, since away from the edge the channels' median is not a
distance and grows stray arcs.

Text chooses the field through `TextStyle::distance_field` on a new `UiCommand::StyledText`,
which also carries letter spacing, line height, justification, a line limit with an ellipsis,
an outline and a shadow. `TextBox` is unchanged, so every existing draw and image is too; a new
variant was chosen over a style field on `TextBox` because the widget kits' tests hash the draws'
`Debug` text. The coverage atlas, sharper at ordinary sizes, stays the default.

### Editing lives in the widget kits; the ABI gets what it must cross

Caret movement, selection, the kit's clipboard, undo and redo, and drawing an IME's composition
in place are SDK code (`TextEdit` in Rust, its line-for-line port in C++), as ADR 0094 put the
widgets, tested by a scripted session that must log and draw the same in Rust, C++20 and C++23.
Caret positions are measured by the host (`ui_measure_text`), so they are right for any font.
What has to cross the ABI is listed for the next step and not added here (the build agents add
no calls): the IME's composition and its candidate window's place, the system clipboard, Home,
End and Delete, styled text and switching language. The engine side of each is built: the
window's `Ime::Preedit` becomes `Input::composition`, recorded and replayed (recording format
6); `TextCapture` carries the candidate window's place and the runner applies it;
`strings::set_locale` switches a running game. *(2026-11-07: added in ABI 1.51, [ADR 0125](0125-abi-1-51.md):
`input_composition`, `input_ime_area`, `clipboard_get`, `clipboard_set`, `ui_text_styled` and
`locale_set`, and the keys `ACKEE_KEY_HOME`, `_END` and `_DELETE`; the system clipboard is
`ackee_platform::Clipboard` through `arboard`. What a paste reads from it is not recorded.)*

### Formatting is ICU4X, through the templates the tables already have

`{name:number}`, `{name:number:2}`, `{name:currency:EUR}` and `{name:date}` in a template format
the argument with ICU4X 2.3's decimal, currency (`icu_experimental` 0.6, the 2.3 line's) and date
formatters, and `ordinal: true` on a plural entry chooses by ICU4X's ordinal rules. Doing it in
the templates means a module needs no new call to format: the arguments are text already. The
hand-written cardinal rules of ADR 0094 stay, so existing plurals choose as they did; the PO
export takes each language's categories from ICU4X. The crates are pinned to the 2.3 line, which
the build already used, and to versions at least two weeks old.

### Translators get PO and XLIFF; the editor gets a pseudo-locale

`ackee strings export` and `import` convert a locale's table to gettext PO (keys as `msgctxt`,
plurals as `msgstr[n]` in CLDR order with a matching `Plural-Forms`) and XLIFF 2.0 (a unit per
key, a unit per plural category), and back. XLIFF is read with `quick-xml` (MIT), already in the
build. The pseudo-locale `qps-ploc` answers with the default text accented, bracketed and 40%
longer; the editor's **Show ▸ Language** plays the game in it or in any of the project's locales.

## Consequences

- New dependencies, all pure Rust and permissive: `unicode-linebreak` (Apache-2.0),
  `icu_segmenter`, `icu_decimal`, `icu_datetime`, `icu_plurals`, `icu_experimental` and
  `fixed_decimal` (Unicode-3.0), and `quick-xml` (MIT) directly. ICU4X's compiled data adds a few
  megabytes to a game's binary, most of it the line-breaking dictionaries and the date patterns.
- A wrapped line can now break after a hyphen, between ideographs and between Thai words; text
  that wrapped only between spaced words wraps as before, and no existing reference image
  changed.
- The widget kits' scripted run draws its caret at the host's measured width instead of
  Hack's fixed advance: its draws hash changed in both languages alike.
- A text field's caret moves by Unicode scalar and in logical order; grapheme clusters and
  visual movement in right-to-left text are left for later.
- The test fonts are Noto subsets (SIL OFL 1.1), cut to the characters the tests draw by a
  script kept beside them, with their licences.
