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

Wrapping is greedy: a piece of text goes on the line if the line with it still fits the width,
and otherwise starts the next one; a piece wider than the width has a line to itself, and the
space at a break is dropped. A width of zero does not wrap. Widths are measured in UI units at
the text's size, so the same text breaks at the same places at any window size, and what
`ui_measure_text` answers is what is drawn — in either language, because the engine does the
layout.

Where a line may break is the **Unicode Line Breaking Algorithm** (UAX #14, Phase 70a): after
spaces, as always, and also between Chinese and Japanese characters (never before a closing
bracket or a full stop, or before a small kana), after a hyphen or a dash, and never at a
no-break space (U+00A0, U+202F) or a word joiner (U+2060). Thai, Lao, Khmer and Myanmar put no
spaces between words, so their words are found with ICU4X's dictionaries and the lines break
between them. A line of words with spaces between them breaks exactly where it did before.

Characters a font lacks are drawn from the project's **fallback fonts**, in order, and then
Hack; the default font is Hack followed by the fallbacks. A game that shows Japanese or Chinese
names lists fonts that have them:

```toml
# ackee.toml
[ui]
fonts = ["fonts/NotoSansJP-Regular.otf", "fonts/NotoSansSC-Regular.otf"]
```

`ackee package` copies the list into the game's `game.toml`, and the fonts into its pack.

Japanese, Chinese and Korean share Han characters but draw many of them differently, so a
project names **fonts by locale** (Phase 70b). The run's locale puts its own fonts ahead of the
fallbacks, so 直 is drawn the Japanese way in a Japanese run and the Chinese way in a Chinese
one:

```toml
# ackee.toml
[ui.locale_fonts]
ja = ["fonts/NotoSansJP-Regular.otf"]
"zh-Hans" = ["fonts/NotoSansSC-Regular.otf"]
"zh-Hant" = ["fonts/NotoSansTC-Regular.otf"]
ko = ["fonts/NotoSansKR-Regular.otf"]
ar = ["fonts/NotoSansArabic-Regular.ttf"]
hi = ["fonts/NotoSansDevanagari-Regular.ttf"]
```

A locale's fonts are found by the locale itself (`pt-BR`), then for Chinese by its script
(`zh-TW`, `zh-HK` and `zh-MO` take `zh-Hant`'s, the rest `zh-Hans`'s), then by its language.
Switching language while the game runs moves the fonts with it. Right-to-left and complex
scripts are shaped (see [Strings, captions and accessibility](accessibility.md)); the engine's
tests draw Japanese, Simplified and Traditional Chinese, Korean, Arabic, Hindi (Devanagari),
Bengali and Thai with cut-down Noto fonts.

Glyphs are rasterized at the exact pixel size they are drawn and kept in an atlas of 1024 x 1024
pages. A frame that needs more than a page gets another; nothing is ever cleared while a frame
is drawing, so any number of glyphs at any number of sizes draw in one frame. An atlas that has
grown past eight pages starts again between frames.

## Styled text

`UiCommand::StyledText` (Phase 70c) is a text box with a `TextStyle`: letter spacing, a line
height (1.5 for lines half as far apart again), justification (every wrapped line but the last
of a paragraph stretched to the width, at its spaces or, in Chinese and Japanese, between its
characters), a most number of lines with an ellipsis where the text is cut short (or where one
word will not fit), an outline and a drop shadow. With the default style it draws exactly what
a text box draws. Engine-side Rust (the editor, tools, the engine's own overlays) draws it with
`UiCanvas::styled_text`. Gameplay draws it with `ctx.ui_text_styled(font, position, size,
max_width, text, color, align, &style)` and a `TextStyle` (C++ the same, ABI 1.51; graphs the
node **UI Text Styled** under UI|Text, every field of the style a pin). An older host draws a
plain text box instead.

With `distance_field` the glyphs come from a second atlas of **multi-channel signed distance
fields** instead of the coverage atlas: a field per glyph, 48 texels to the em with an 8-texel
range, made in pure Rust the first time the glyph is drawn, and drawn by a pipeline of its own
that finds the edge from the field at any scale. Text on a world canvas, a nameplate seen up
close or a title zoomed to fill the screen stays sharp, and the outline and a soft shadow are
the field read at a wider edge. The coverage atlas, which rasterizes each glyph at the exact
size it is drawn and is the sharper of the two at ordinary sizes, stays the default.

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

## More shapes

From ABI 1.40 (Phase 59) the UI has rounded rectangles, borders, linear and radial gradients,
nine-slice images and turned quads. They are clipped like everything else.

```rust
// Rust
let card = Rect::new(40.0, 40.0, 320.0, 120.0);
ctx.ui_linear_gradient(card, std::f32::consts::FRAC_PI_2, Color::rgb(0.1, 0.2, 0.3), Color::BLACK);
ctx.ui_border(card, 2.0, 12.0, Color::WHITE);
ctx.ui_nine_slice(
    Rect::new(40.0, 180.0, 320.0, 80.0),
    "ui/panel.png",
    Rect::new(0.25, 0.25, 0.25, 0.25), // the image's borders, as fractions of it
    Rect::new(12.0, 12.0, 12.0, 12.0), // drawn this wide, in UI units
    Color::WHITE,
);
ctx.ui_quad(Vec2::new(600.0, 100.0), Vec2::new(48.0, 48.0), spin, Color::WHITE, Some(("ui/star.png", Rect::new(0.0, 0.0, 1.0, 1.0))));
```

```cpp
// C++
const ackee::Rect card{40.0f, 40.0f, 320.0f, 120.0f};
ui_linear_gradient(card, std::numbers::pi_v<float> / 2.0f, ackee::Color::rgb(0.1f, 0.2f, 0.3f), ackee::Color::black());
ui_border(card, 2.0f, 12.0f, ackee::Color::white());
ui_nine_slice({40.0f, 180.0f, 320.0f, 80.0f}, "ui/panel.png", {0.25f, 0.25f, 0.25f, 0.25f}, {12.0f, 12.0f, 12.0f, 12.0f});
ui_quad({600.0f, 100.0f}, {48.0f, 48.0f}, spin, ackee::Color::white(), "ui/star.png");
```

A gradient's angle is in radians, 0 running left to right and a quarter turn top to bottom; a
radial gradient fills the ellipse inside its rectangle. A quad turns clockwise about its
centre. On an engine older than 1.40 the rounded rectangle and the gradients draw as plain
rectangles and the rest draw nothing.

## Triangles

From ABI 1.58 `ui_triangles` fills any number of triangles, every three points one, with a colour
at each point that blends across the triangle. It is for shapes the rectangles and quads cannot
make: a vehicle's armour drawn flat from its own projection, a radar sweep, a pie of a cooldown.
The points are UI units and the triangles are clipped and drawn on world canvases like every
other draw.

```rust
// Rust
let (red, amber) = (Color::rgb(0.9, 0.1, 0.1), Color::rgb(1.0, 0.7, 0.1));
ctx.ui_triangles(
    &[Vec2::new(100.0, 100.0), Vec2::new(220.0, 100.0), Vec2::new(100.0, 180.0)],
    &[red, amber, amber],
);
```

```cpp
// C++
const auto red = ackee::Color::rgb(0.9f, 0.1f, 0.1f);
const auto amber = ackee::Color::rgb(1.0f, 0.7f, 0.1f);
ui_triangles({{100.0f, 100.0f}, {220.0f, 100.0f}, {100.0f, 180.0f}}, {red, amber, amber});
```

The shorter of the two lists, down to a multiple of three, is how many points are drawn; the
rest are left out. Either winding fills. Edges are drawn hard, with no smoothing, so triangles
that share an edge meet without a gap or a seam. On an engine older than 1.58 nothing is drawn:
check `has_ui_triangles` to draw something else there.

## Rich text

`ui_rich_text` draws a line with inline spans:

| Markup | Span |
| --- | --- |
| `[color=#ff8800]…[/color]` (`#rrggbb` or `#rrggbbaa`) | its colour |
| `[b]…[/b]` | bold, through the draw's bold font |
| `[size=40]…[/size]` | its size in UI units |
| `[img=ui/coin.png]` | an image as tall as the text |
| `[icon=Jump]` | the button the action is bound to on the device the player last touched |
| `[[` | a literal `[` |

`[icon=Jump]` shows `ui/glyphs/<binding>.png` (`PadSouth.png`, `Space.png`) where the game has
it and the binding's name in brackets where it does not, so "Press [icon=Jump] to jump" follows
the player from keyboard to pad. A string without markup lays out exactly as `ui_text` does.

## Canvases in the world

An entity with a `world_canvas` section is a panel in the scene: a nameplate, a health bar, a
terminal's screen. `size` is its size in metres and `units` its size in UI units; with
`billboard` it turns to face the camera.

```ron
(name: Some("terminal"), transform: (translation: (0.0, 1.5, 0.0)),
 world_canvas: Some((size: (1.2, 0.8), units: (480.0, 320.0), billboard: false)))
```

Draws go to it between `ui_world_target(Some(entity))` and `ui_world_target(None)` (Rust's
`ui_on_world` and C++'s `ui_on_world` do both around a closure). Every callback starts on the
screen. `ui_world_hit(entity)` is where the mouse's ray from the active camera meets the canvas,
in its units, which is what a button on it needs.

A world canvas is drawn over the scene unless it says `depth_test: true`, when the scene hides
it where something stands in front of it: a terminal's screen behind a pillar, a nameplate
behind a wall. A health bar meant to be seen through walls leaves it off.

```ron
world_canvas: Some((size: (1.2, 0.8), units: (480.0, 320.0), billboard: false, depth_test: true))
```

`set_world_canvas_depth_test(canvas, on)` (ABI 1.49) switches a canvas's depth test at run
time: a nameplate drawn over walls while its owner is targeted, hidden behind them otherwise.

## The UI scale

The player's `accessibility.ui_scale` setting (0.5 to 2) makes a UI unit that many times
larger. `ui_screen_size()` shrinks to match and `mouse_position()` follows it, so a layout
made against the screen size grows with the setting without any code of its own. See
[Strings, captions and accessibility](accessibility.md).

## Widgets

Both SDKs carry Breachline's menu widgets: buttons, toggles, cyclers, sliders, lists, tabs,
text fields and rebinding rows (Rust's `ackee::widgets`, C++'s `ackee/widgets.hpp`). They are
immediate mode like the rest of the UI: begin a frame, then call one method per widget in
order. Each widget draws itself and says whether it was used.

```rust
// Rust
use ackee::widgets::Widgets;

let back = self.ui.begin(ctx, self.rebinding.is_some());
if self.ui.button(ctx, Rect::new(40.0, 100.0, 320.0, 36.0), "Continue", true) {
    self.resume(ctx);
}
if let Some(on) = self.ui.toggle(ctx, Rect::new(40.0, 140.0, 320.0, 36.0), "Captions", self.captions) {
    self.captions = on;
}
let volume = format!("{}%", (self.volume * 100.0).round());
if let Some(v) = self.ui.slider(ctx, Rect::new(40.0, 180.0, 320.0, 36.0), "Volume", self.volume, &volume) {
    self.volume = v;
}
```

```cpp
// C++
#include <ackee/widgets.hpp>

const bool back = ui.begin(*this, rebinding);
if (ui.button(*this, {40.0f, 100.0f, 320.0f, 36.0f}, "Continue", true)) {
    resume();
}
if (const auto on = ui.toggle(*this, {40.0f, 140.0f, 320.0f, 36.0f}, "Captions", captions)) {
    captions = *on;
}
```

Every focusable widget takes the next index. Up and Down (W and S, Tab, the d-pad) move the
focus, skipping disabled widgets. Enter, Space or the pad's south button uses the focused
widget; Left and Right step a cycler, a slider or a toggle; Q and E or the bumpers switch tabs;
Escape or the pad's east button is what `begin` returns. Moving the mouse over a widget focuses
it. While a text field has the focus, `begin` turns the IME on and letters are text. A
rebinding row says "Press a key..." while the game passes `capturing` to `begin` and calls
`rebind_action` each frame until it takes.

A focused text field edits as a desktop one does (Phase 70d): Left and Right move the caret,
a word at a time with Ctrl; Shift selects; Ctrl+A selects everything; Ctrl+C, Ctrl+X and Ctrl+V
copy, cut and paste through the kit's `clipboard`; Ctrl+Z and Ctrl+Y undo and redo inside the
field (a hundred edits deep); and typing replaces the selection. What an IME is composing is
drawn in place at the caret, underlined, with the IME's own caret in it, and `ime_area` is the
caret's rectangle, where the IME's candidate window goes. Since ABI 1.51 `Widgets::begin` does
all of it with the engine: it takes the system clipboard before a paste and hands a copy or cut
to it (`ctx.clipboard()`, `ctx.set_clipboard(text)`), reads Home, End and Delete
(`Key::Home`, `Key::End`, `Key::Delete`) and the IME's composition (`ctx.input_composition()`),
and puts the candidate window beside the caret on the frame the field draws it
(`ctx.set_ime_area(Some(rect))`). The C++ kit does the same through the same names. `begin_with`
does none of it: a replay or a scripted test keeps its own clipboard and input. The engine
records and replays the IME's composition with the rest of the input; what a paste reads from
the system clipboard is not recorded, so a replay of a run that pasted from outside the game
pastes what the machine holds then. Graphs have **Composition**, **Set IME Area**,
**Clipboard** and **Set Clipboard** under Input|Text.

`clicked` and `hovered` say a widget was used or the focus moved onto one, for the game to play
its own sounds. `Widgets::theme` holds the colours and sizes. `begin_with` takes a
`WidgetInput` from the caller, for a replay or a scripted test. The two kits draw the same
commands from the same input: a test runs every widget through the same script in both
languages and compares the draws, and another types, selects, copies, pastes, undoes and
composes Japanese through an IME in a text field the same way in Rust, C++20 and C++23.

## Layouts and the UI designer

A layout (`*.ui.ron`, Phase 82) is a menu or a HUD as data: a tree of nodes made in the
editor's **UI Designer** tab, laid out each frame and drawn as the widget kit's calls, so it is
still immediate mode underneath. Both SDKs read it (Rust's `ackee::layout`, C++'s
`ackee/layout.hpp`) and lay it out to the same bits at every resolution and UI scale.

Each node is placed in its parent by its **slot**: `anchor` (min x, min y, max x, max y, as
fractions of the parent), `pivot`, `pos` and `size`, as a Unity `RectTransform` is. Where an
axis's two anchors meet, `size` is the node's size; where they differ the node stretches between
them and `size` is added (`(0, 1, 1, 1)` with a size of `(-20, 40)` is a bar 40 tall across the
bottom, 10 in from each side). Containers place their children themselves:

| Kind | Children |
|---|---|
| `Overlay` | by their own anchors |
| `HStack`, `VStack` | side by side or one under another, `spacing` apart, `reverse` for right to left or bottom to top; a child's `size` along the stack is its length, or `fill` shares out what is left by weight; across the stack it stretches unless it has a size, when its min anchor places it |
| `Grid` | in cells of `cell`, `columns` to a row, `spacing` apart, `reverse` from the right |
| `Scroll` | one under another, clipped, scrolled by the number its `value` names (the wheel moves it) |
| `SafeZone` | inside the screen's safe area |
| `SizeBox` | as an overlay, the node's own size clamped to `min` and `max` and fitted to `aspect` |

Leaves are `Rect` (the style's fill, rounded by its radius), `Panel`, `Text` (`text`, or a string
table `key`), `Image`, `Spacer` and every kit widget: `Button`, `Toggle`, `Slider`, `Cycle`,
`List`, `Tabs` and `TextField`. `padding` insets a node's children. Styles are named under
`styles` (`size`, `color`, `fill`, `align`, `radius`), and a theme under `themes` overrides them
field by field and may replace the kit's colours (`kit`).

Values bind by name, and the game sets them each frame:

- text reads `{name}`, with `{score:05}` padding a number with zeros to five characters,
  `{name:8}` with spaces and `{hp:.1}` giving one decimal;
- `visible: "game_over"` shows a node while the value is true, `"!alive"` while it is false;
- `opacity: "fade"` fades a node and its children by the value;
- `repeat: "lives"` lays a node's children out the value's number of times;
- a widget reads and writes its `value` (a toggle's bool, a slider's number from 0 to 1, a
  cycle's, list's or tabs' index, a text field's text).

A button pressed, or a widget changed, fires its node's id.

```rust
// Rust
use ackee::layout::Ui;

const HUD: &str = include_str!("../../assets/ui/hud.ui.ron");

let ui = self.ui.get_or_insert_with(|| Ui::parse(HUD).expect("the HUD reads"));
ui.set("score", score);
ui.set("lives", lives);
ui.set("game_over", game_over);
ui.show(ctx); // a HUD: drawn without taking input
```

```cpp
// C++: CMakeLists.txt has ackee_embed_text(my_game FILE assets/ui/menu.ui.ron NAME menu_layout)
#include <ackee/ackee.hpp>
#include "menu_layout.hpp"

if (!ui_) ui_ = ackee::layout::Ui::parse(menu_layout);
ui_->set("volume", volume);
const bool back = ui_->draw(*this);
if (ui_->fired("play")) start();
```

A module can also read the layout from the assets (ABI 1.51), so a change made in the designer
shows without building the module again: `Ui::load(ctx, "ui/hud.ui.ron")` in Rust (a
`Result`), `ackee::layout::Ui::load(*this, "ui/hud.ui.ron")` in C++ (a `std::optional`), and
`ui.reload_if_changed(ctx)` each frame, which takes the file again when it has changed and keeps
the values, theme, animations and focus (a file that no longer parses is not taken). Embedded
text (`include_str!` in Rust, CMake's `ackee_embed_text`, which writes it into a header, in C++)
still works and needs no file at run time.

**Animation.** A layout's `animations` move a node's `X`, `Y`, `Width`, `Height`, `Opacity` or
`Scale` from a value to a value, after a `delay`, over a `duration`, by an easing curve
(`ease: "CubicOut"`, any of `ackee::ease`'s), and may loop: `ui.play("intro")` starts one and
`ui.update(dt)` moves them on. Its `states` set properties, and `ui.go_to("open")` tweens every
property any state sets to the new state's value (or back to rest) by the layout's `transition`.

**Screens.** `Screens` is a stack of layouts. Every screen draws, bottom first, but only the top
one takes the input; back (Escape, the pad's east button) closes it unless its layout's `screen`
says `back: false`; a `modal: true` screen dims the screens under it; and `input_context` names
an input context made active while the screen is open. What the buttons do is the game's:

```rust
if let Some(top) = screens.top() && top.ui.fired("options") {
    screens.push(ctx, "options", Ui::parse(OPTIONS)?);
}
screens.draw(ctx);
```

**Layouts in graphs.** A graph cannot hold an SDK object, so the engine holds its layouts
(ABI 1.51): **Open Layout** loads a `*.ui.ron` and gives a handle, **Set Layout Number**, **Set
Layout Text** and **Set Layout Bool** bind values, **Draw Layout** draws it and answers whether
back was pressed, and **Layout Fired** asks after a draw whether a widget fired, in the same
chain. **Set Layout Theme**, **Play Layout Animation**, **Go To Layout State**, **Push
Screen**, **Pop Screen**, **Top Screen** and **Draw Screens** do what `Ui` and `Screens` do;
they are under UI|Layouts. The engine draws them with the Rust SDK's own layout code and kit, so
a graph's layout draws exactly what a module's does, and reloads itself when its file changes.
Modules have the same calls (`ctx.open_layout`, `ctx.draw_layout`, `ctx.push_screen`, ...) but
rarely need them, since `Ui::load` is their own.

**The designer.** The UI Designer tab opens a layout under the asset directory (or makes one from
the `empty`, `menu` or `hud` template), shows the tree and a palette of kinds on the left, the
preview in the middle and the selected node's fields on the right. The preview is drawn with the
engine's copy of the layout code at a window size from 1024×768 to 3840×2160 (21:9, 16:10 and
a portrait phone among them) and a UI scale from 0.5 to 2, with a safe area, a theme, a state or
an animation scrubbed to a time; in the pseudo-locale every text is accented and 40% longer, and
a text that no longer fits its node is outlined in red and listed. The gamepad arrows step the
focus through the widgets in the order the kit visits them. A click selects a node; dragging it
moves it, its corner handle sizes it, and the blue markers on its parent drag its anchors without
moving it (as do the anchor presets). Arrows nudge the selection, Shift by ten. Save refuses a
layout with a problem: an id used twice, or a style, an animation's node or a curve that is not
there. The MCP server edits layouts the same way (`ui.*`).

## Order

Shapes draw in the order they are submitted, after the 3D or 2D scene and its post-processing.
Components update in module order, so a HUD component listed last draws on top.
