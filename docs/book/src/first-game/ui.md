# UI: the heads-up display

Every template draws its heads-up display by hand, every frame, in the component that keeps the
round: `Range` in the shooter, `Courtyard`, `Arena` and `Director` in the others. Make the
shooter:

```bash
target/debug/ackee new my_shooter --template fps --lang rust --dir ..
```

## Drawing by hand

The UI is measured in UI units: the screen is 720 tall and as wide as its shape makes it
([In-game UI](../ui.md)). `Range` puts the crosshair in the middle and the score in a panel at
the top left:

```rust
let screen = ctx.ui_screen_size();
let cx = screen.x * 0.5;
let cy = screen.y * 0.5;
ctx.ui_rect(Rect::new(cx - 10.0, cy - 1.0, 20.0, 2.0), white);
ctx.ui_rect(Rect::new(20.0, 20.0, 240.0, 56.0), Color::rgba(0.0, 0.0, 0.0, 0.45));
ctx.ui_text(Vec2::new(36.0, 30.0), 34.0, &text, Color::rgb(1.0, 0.85, 0.3), Align::Left);
```

Change a colour or a size, run, and see it. Things to try: make the crosshair red while a target
is under it (a ray from the eye, as `Player::fire` casts); show the shots fired and the hits as
an accuracy (`hits / shots`, from the globals).

## A layout from the UI Designer

A HUD as data is easier to change: a **layout** (`*.ui.ron`) is a tree of panels, text and
widgets, anchored to the screen's edges, that the editor's **UI Designer** edits and previews at
any resolution. The shooter's assets have its HUD as one already: `assets/fps/hud.ui.ron`. Open
it with **Window > UI Designer**: the crosshair, the score panel, the clock, the ammunition and
the banners, each a node whose text reads a value by name (`SCORE {score}`).

To draw the layout instead of the hand-written HUD, in Rust give `Range` the layout:

```rust
const HUD: &str = include_str!("../assets/fps/hud.ui.ron");
```

and a field for it, after the properties (`ui: Option<ackee::layout::Ui>`, with no
`#[property]`: it is not saved), with `ui: None` in `impl Default for Range`. Then replace
everything from `// The heads-up display` to the end of `on_tick` with:

```rust
let ui = self
    .ui
    .get_or_insert_with(|| ackee::layout::Ui::parse(HUD).expect("the HUD reads"));
ui.set("score", ctx.global("score") as i32);
ui.set("time", self.time_left.ceil() as i32);
ui.set("ammo", ctx.global("ammo") as i32);
ui.set("reloading", ctx.global("reloading") > 0.5);
ui.set("over", self.over);
ui.show(ctx);
```

In C++, `CMakeLists.txt` embeds the file (`ackee_embed_text(my_shooter FILE
assets/fps/hud.ui.ron NAME hud_layout)`), `src/range.cpp` includes `hud_layout.hpp`, and the
calls are the same (`ackee::layout::Ui::parse(hud_layout)`, `ui_->set(...)`, `ui_->show(*this)`).
The module carries the layout's text, so after changing it in the designer build the module
again (`ackee build`) and a running game picks it up. To skip the rebuild, read the file from the
assets instead: `ackee::layout::Ui::load(ctx, "fps/hud.ui.ron")` in Rust (`Ui::load(*this,
...)` in C++), and call `ui.reload_if_changed(ctx)` before drawing, so a save in the designer
shows in the running game.

In a graph the engine holds the layout: **Open Layout** (`fps/hud.ui.ron`) once, kept in a
variable, then each tick **Set Layout Number** or **Set Layout Bool** for each value and **Draw
Layout**, all under UI|Layouts. It draws exactly what the Rust and C++ versions draw. The
template itself still draws its HUD with the `UI` nodes (`UI Rect`, `UI Text`).

Menus are layouts too, with buttons and sliders and a stack of screens ([Layouts and the UI
designer](../ui.md#layouts-and-the-ui-designer)).
