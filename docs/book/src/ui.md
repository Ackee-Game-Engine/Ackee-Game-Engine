# In-game UI

Draw text, rectangles and images over the game from any component's `on_tick`. The UI is
immediate mode: whatever you draw this frame is shown this frame, with no widgets to create or
remove.

```rust
// Rust
let screen = ctx.ui_screen_size();
ctx.ui_rect(Rect::new(20.0, 16.0, 260.0, 56.0), Color::rgba(0.0, 0.0, 0.0, 0.5));
ctx.ui_text(Vec2::new(28.0, 20.0), 36.0, &format!("SCORE {score:05}"), Color::WHITE, Align::Left);
ctx.ui_image(Rect::new(screen.x - 64.0, 22.0, 36.0, 36.0), "textures/ship_icon.png", Color::WHITE);
```

```cpp
// C++
const ackee::Vec2 screen = ui_screen_size();
ui_rect({20.0f, 16.0f, 260.0f, 56.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.5f));
ui_text({28.0f, 20.0f}, 36.0f, std::format("SCORE {:05}", score), ackee::Color::white(), ackee::Align::Left);
ui_image({screen.x - 64.0f, 22.0f, 36.0f, 36.0f}, "textures/ship_icon.png");
```

## Units

UI coordinates are **UI units**. (0, 0) is the top-left corner, and the screen is always 720
units tall; the width follows the aspect ratio (1280 at 16:9). A HUD laid out once therefore
looks the same at any resolution. `ui_screen_size()` returns the current size, and
`mouse_position()` uses the same units.

## Text

`ui_text(position, size, text, color, align)` draws text in the default font. `size` is the line
height in UI units. `position` is the top of the first line, at its left edge, center or right
edge depending on `align` (`Left`, `Center` or `Right`); a `\n` starts the next line, `size`
below, aligned on its own.

The default font is [Hack](https://sourcefonts.github.io/hack/), a monospaced font, so every
character advances by the same width and `text_width(text, size)` (in both SDKs) measures a line
of it exactly. It is compiled into the engine, and text never depends on the fonts installed on
the player's machine.

## Fonts, wrapping and measuring

A game's own fonts come from its asset directory or its pack (ABI 1.22). `ui_font(path)` loads a
TrueType or OpenType file and returns a `Font` (the same one for the same path, and the default
if the file cannot be read); `ui_text_box` draws text in it, kerned, broken at `\n` and wrapped
at a width, and `ui_measure_text` says how big the same text is, wrapped the same way:

```rust
// Rust
let body = ctx.ui_font("fonts/Inter-Regular.ttf");
let size = ctx.ui_measure_text(body, 20.0, &description, 360.0);
ctx.ui_rect(Rect::new(40.0, 100.0, size.x + 24.0, size.y + 24.0), Color::rgba(0.0, 0.0, 0.0, 0.6));
ctx.ui_text_box(body, Vec2::new(52.0, 112.0), 20.0, 360.0, &description, Color::WHITE, Align::Left);
```

```cpp
// C++
const ackee::Font body = ui_font("fonts/Inter-Regular.ttf");
const ackee::Vec2 size = ui_measure_text(body, 20.0f, description, 360.0f);
ui_rect({40.0f, 100.0f, size.x + 24.0f, size.y + 24.0f}, ackee::Color::rgba(0.0f, 0.0f, 0.0f, 0.6f));
ui_text_box(body, {52.0f, 112.0f}, 20.0f, 360.0f, description);
```

Wrapping is greedy: a word goes on the line if the line with it still fits the width, and
otherwise starts the next one; a word wider than the width has a line to itself, and the space
at a break is dropped. A width of zero does not wrap. Widths are measured in UI units at the
text's size, so the same text breaks at the same places at any window size, and what
`ui_measure_text` answers is what is drawn — in either language, because the engine does the
layout.

Characters a font lacks are drawn from the project's **fallback fonts**, in order, and then
Hack; the default font is Hack followed by the fallbacks. A game that shows Japanese or Chinese
names lists fonts that have them:

```toml
# ackee.toml
[ui]
fonts = ["fonts/NotoSansJP-Regular.otf", "fonts/NotoSansSC-Regular.otf"]
```

`ackee package` copies the list into the game's `game.toml`, and the fonts into its pack. Right
to left and complex scripts (Arabic, Hindi) are not shaped yet: their characters draw one by one.

Glyphs are rasterized at the exact pixel size they are drawn and kept in an atlas of 1024 x 1024
pages. A frame that needs more than a page gets another; nothing is ever cleared while a frame
is drawing, so any number of glyphs at any number of sizes draw in one frame. An atlas that has
grown past eight pages starts again between frames.

## Clipping

`ui_set_clip(rect)` clips everything drawn after it this frame — rectangles, text and images —
to a rectangle in UI units, until `ui_set_clip(None)` (`std::nullopt` in C++) or the end of the
frame. It is what a scrolling list needs: draw the rows at their scrolled positions and let the
clip cut off what is outside the box.

```rust
ctx.ui_set_clip(Some(Rect::new(40.0, 120.0, 400.0, 300.0)));
for (i, row) in rows.iter().enumerate() {
    let y = 120.0 + i as f32 * 28.0 - scroll;
    ctx.ui_text_box(Font::DEFAULT, Vec2::new(48.0, y), 22.0, 0.0, row, Color::WHITE, Align::Left);
}
ctx.ui_set_clip(None);
```

On an engine older than 1.22, `ui_text_box` draws in Hack without wrapping, `ui_measure_text`
answers the monospace width and nothing is clipped.

## Order

Shapes draw in the order they are submitted, after the 3D or 2D scene and its post-processing.
Components update in module order, so a HUD component listed last draws on top.
