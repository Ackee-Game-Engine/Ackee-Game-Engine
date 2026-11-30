# Ackee Engine branding

<img src="ackee-engine-logo.svg" alt="Ackee Engine" width="400">

The mark is an **A** with one leg in Rust orange and one in C++ blue. The legs never touch;
what joins them is the seed of the ackee fruit the engine is named after, standing in for the
C ABI both languages talk through. The wordmark is set in [Azeret Mono](https://fonts.google.com/specimen/Azeret+Mono)
(SIL Open Font License), "Ackee" at weight 700 and "Engine" at weight 400.

## Which file to use

| Use | File |
| --- | --- |
| **Primary, on light backgrounds** | [`ackee-engine-logo.svg`](ackee-engine-logo.svg) |
| **Primary, on dark backgrounds** | [`ackee-engine-logo-dark.svg`](ackee-engine-logo-dark.svg) (stacked, on its own seed-black panel) |
| Secondary, warm accent | [`ackee-engine-logo-aril.svg`](ackee-engine-logo-aril.svg) (stacked, on aril yellow) |
| Mark alone, light background | [`ackee-engine-mark.svg`](ackee-engine-mark.svg) |
| Mark alone, dark background | [`ackee-engine-mark-dark.svg`](ackee-engine-mark-dark.svg) (lighter blue leg) |
| App, tab and file icons | [`ackee-engine-icon.svg`](ackee-engine-icon.svg), [`ackee-engine.ico`](ackee-engine.ico), and `png/ackee-engine-icon-*.png` (16 to 1024 px) |

Prefer the SVGs; the text in them is already outlined, so Azeret Mono does not need to be
installed. The PNGs in [`png/`](png) are for places that cannot show SVG. The `@2x` files are
for high-density screens.

Where these are used in this repository: the top of the [README](../../README.md) and of the
[book's introduction](../book/src/introduction.md) (light or dark, following the theme), the
book's favicon ([`docs/book/theme/`](../book/theme)), and the window and taskbar icon of the
Ackee Editor and the Ackee Launcher ([`crates/ackee_ui_kit/icons/`](../../crates/ackee_ui_kit/icons)).

## Colours

| | Hex | Where |
| --- | --- | --- |
| Rust leg | `#CE422B` | left leg |
| C++ leg | `#00599C` | right leg on light backgrounds |
| C++ leg, dark | `#3C8BD4` | right leg on dark backgrounds, so it stays visible |
| Aril | `#F2D48A` | ring around the seed |
| Seed | `#17130F` | seed, and the dark panel |
| Wordmark on light | `#1B1A17` / `#5E6158` | "Ackee" / "Engine" |
| Wordmark on seed black | `#F4EFE6` / `#A8A296` | "Ackee" / "Engine" |

## Using it well

- Keep clear space of at least half the mark's height on every side.
- Don't recolour the legs, swap the typeface, stretch the logo, or add effects to it.
- Below about 100 px wide, use the mark on its own instead of the full logo; the wordmark
  stops being readable.
- Games made with Ackee belong to the people who make them: don't put this logo on a shipped
  game without asking.

## Regenerating the files

[`export_logo.py`](export_logo.py) draws every file above from one description of the artwork,
so the SVGs and PNGs can't drift apart. It needs Python with
[fontTools](https://pypi.org/project/fonttools/), and the two static Azeret Mono weights, which
Google Fonts serves at the URLs in
`https://fonts.googleapis.com/css2?family=Azeret+Mono:wght@400;700` (request it without a
browser user agent to get `.ttf` rather than `.woff2`). Save them next to the script as
`AzeretMono-400.ttf` and `AzeretMono-700.ttf`, or point `ACKEE_FONTS` at the folder holding
them, then:

```bash
python docs/branding/export_logo.py
```
