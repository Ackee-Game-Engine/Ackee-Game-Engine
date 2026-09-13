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

`ui_text(position, size, text, color, align)` draws one line. `size` is the line height in UI
units. `position` is the top of the line, at its left edge, center or right edge depending on
`align` (`Left`, `Center` or `Right`).

The font is [Hack](https://sourcefonts.github.io/hack/), a monospaced font, so every character
advances by the same width. `text_width(text, size)` (in both SDKs) measures a line in UI
units, which helps with layout.

## Order

Shapes draw in the order they are submitted, after the 3D or 2D scene and its post-processing.
Components update in module order, so a HUD component listed last draws on top.
