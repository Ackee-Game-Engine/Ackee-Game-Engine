//! UI layouts (Phase 82, ADR 0115): `*.ui.ron` files a designer edits and gameplay draws.
//!
//! A layout is a tree of [`Node`]s. Each node is placed in its parent by its [`Slot`] — anchors,
//! a pivot, a position and a size, as a Unity `RectTransform` — or by its parent: a horizontal
//! or vertical stack, a grid, a scroll area. Safe zones keep their children out of the screen's
//! unsafe edges, size boxes clamp a node's size, and named [`Style`]s, overridden by the active
//! [`Theme`], say how text and fills look. Values bind by name: a node is shown while a value is
//! true, fades with a value, repeats its children a value's number of times, and text reads
//! `{name}` from the values the game sets each frame.
//!
//! Game UI stays immediate mode (ADR 0007): both SDKs (`ackee::layout`, `ackee/layout.hpp`)
//! parse the file, lay it out each frame into rectangles with the same arithmetic as
//! [`lay_out`] here, and draw those as the widget kit's calls. This copy is the editor's and the
//! MCP tools': its designer previews with it and its tools edit the file through it. The three
//! are kept to the same bits by the layout parity tests (`ackee_script_host`'s
//! `layouts_lay_out_the_same`), which compare every rectangle over a set of resolutions and UI
//! scales.
//!
//! Tweens and state transitions (82c) animate a node's position, size, scale and opacity with
//! the engine's easing curves ([`ackee_core::ease`]); the curve is reached through
//! [`TweenCurve`], so Phase 81's authored curves can be one more kind of it.

use std::collections::BTreeMap;
use std::path::Path;

use ackee_core::ease::Ease;
use serde::{Deserialize, Serialize};

/// What a layout file's name ends with.
pub const LAYOUT_SUFFIX: &str = ".ui.ron";

/// A layout file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiLayout {
    /// The widget kit's colours and sizes; the kit's own (Breachline's) when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kit: Option<KitTheme>,
    /// Styles by name, which nodes name in [`Node::style`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub styles: BTreeMap<String, Style>,
    /// Themes by name: each overrides styles, field by field, and may replace the kit's theme.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub themes: BTreeMap<String, Theme>,
    /// Tweens by name (82c).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub animations: BTreeMap<String, Animation>,
    /// States by name (82c): what each node's animated properties are in it. Going to a state
    /// tweens from where they are by [`UiLayout::transition`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub states: BTreeMap<String, Vec<StateValue>>,
    #[serde(default, skip_serializing_if = "Transition::is_default")]
    pub transition: Transition,
    /// How the layout behaves as a screen on a stack (82d).
    #[serde(default, skip_serializing_if = "ScreenOptions::is_default")]
    pub screen: ScreenOptions,
    /// Values the designer previews with, and the parity tests lay out with.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub preview: BTreeMap<String, UiValue>,
    pub root: Node,
}

/// One element of a layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// What gameplay, animations, events and tools call it; may be empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Slot::is_default")]
    pub slot: Slot,
    /// A style's name; the defaults when empty or unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    /// A value's name: shown while it is true (`!name` while it is false). Always when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub visible: String,
    /// A value's name: its number multiplies the node's (and its children's) opacity.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub opacity: String,
    /// A value's name: a widget can be used while it is true. Always when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub enabled: String,
    /// A value's name: the children are laid out its number of times (none while it is unset).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repeat: String,
    /// Space inside the node's rectangle before its children: left, top, right, bottom.
    #[serde(default, skip_serializing_if = "is_zero4")]
    pub padding: [f32; 4],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Node>,
}

fn is_zero4(v: &[f32; 4]) -> bool {
    *v == [0.0; 4]
}

/// Where a node goes in its parent.
///
/// In an overlay (and any node that is not a stack, grid or scroll area) the node's anchors
/// are fractions of the parent's content rectangle, `(min x, min y, max x, max y)`. Where an
/// axis's two anchors meet, `size` is the node's size on it; where they differ the node
/// stretches between them and `size` is added. `pos` moves the pivot from where the anchors
/// put it, and the pivot is the node's own point (a fraction of its size) that lands there.
///
/// In a stack, `size` along the stack is the node's length, unless `fill` shares out what is
/// left; across it, the node stretches unless its `size` is set, when its min anchor places
/// it. `pos` nudges it. In a grid, the node is placed in its cell as in an overlay.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Slot {
    #[serde(skip_serializing_if = "is_zero4")]
    pub anchor: [f32; 4],
    #[serde(skip_serializing_if = "is_zero2")]
    pub pivot: [f32; 2],
    #[serde(skip_serializing_if = "is_zero2")]
    pub pos: [f32; 2],
    #[serde(skip_serializing_if = "is_zero2")]
    pub size: [f32; 2],
    #[serde(skip_serializing_if = "is_zero")]
    pub fill: f32,
}

fn is_zero2(v: &[f32; 2]) -> bool {
    *v == [0.0; 2]
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

impl Slot {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Anchored at a point of the parent, `size` across and down.
    pub fn at(anchor: [f32; 2], pos: [f32; 2], size: [f32; 2]) -> Self {
        Self {
            anchor: [anchor[0], anchor[1], anchor[0], anchor[1]],
            pivot: anchor,
            pos,
            size,
            fill: 0.0,
        }
    }

    /// Stretched over the whole parent.
    pub fn stretch() -> Self {
        Self {
            anchor: [0.0, 0.0, 1.0, 1.0],
            ..Self::default()
        }
    }
}

/// What a node is: a container that places its children, or something drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    /// Children placed by their own anchors.
    Overlay,
    /// Children side by side, left to right (right to left with `reverse`).
    HStack {
        #[serde(default, skip_serializing_if = "is_zero")]
        spacing: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        reverse: bool,
    },
    /// Children one under another, top to bottom (bottom to top with `reverse`).
    VStack {
        #[serde(default, skip_serializing_if = "is_zero")]
        spacing: f32,
        #[serde(default, skip_serializing_if = "is_false")]
        reverse: bool,
    },
    /// Children in cells `cell` across and down, `columns` to a row, filled from the left (the
    /// right with `reverse`).
    Grid {
        columns: u32,
        cell: [f32; 2],
        #[serde(default, skip_serializing_if = "is_zero2")]
        spacing: [f32; 2],
        #[serde(default, skip_serializing_if = "is_false")]
        reverse: bool,
    },
    /// Children one under another, clipped, scrolled down by the number `value` names (the
    /// SDKs move it with the wheel).
    Scroll {
        value: String,
        #[serde(default, skip_serializing_if = "is_zero")]
        spacing: f32,
    },
    /// Children kept inside the screen's safe area.
    SafeZone,
    /// The node's size clamped between `min` and `max` (no limit at zero) and, with an
    /// `aspect`, fitted to that width over height; children placed as in an overlay.
    SizeBox {
        #[serde(default, skip_serializing_if = "is_zero2")]
        min: [f32; 2],
        #[serde(default, skip_serializing_if = "is_zero2")]
        max: [f32; 2],
        #[serde(default, skip_serializing_if = "is_zero")]
        aspect: f32,
    },
    /// Takes space in a stack and draws nothing.
    Spacer,
    /// A rectangle in the style's fill (rounded by its radius).
    Rect,
    /// The widget kit's panel.
    Panel,
    /// A line of text: `text` with `{name}` replaced by values, or the string table's `key`.
    Text {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        key: String,
    },
    /// An image file, relative to the asset directory, tinted by the style's colour.
    Image {
        path: String,
    },
    Button {
        label: String,
    },
    /// A toggle of the true-or-false value `value` names.
    Toggle {
        label: String,
        value: String,
    },
    /// A slider of the number `value` names, from 0 to 1; `text` is shown as its value.
    Slider {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
    },
    /// One of `options`, by the index `value` names.
    Cycle {
        label: String,
        value: String,
        options: Vec<String>,
    },
    /// A list of `items`, the selected one's index in `value`.
    List {
        items: Vec<String>,
        value: String,
    },
    /// Tabs, the selected one's index in `value`.
    Tabs {
        labels: Vec<String>,
        value: String,
    },
    /// A text field editing the text `value` names.
    TextField {
        label: String,
        value: String,
        #[serde(default = "default_max_chars")]
        max_chars: u32,
    },
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_max_chars() -> u32 {
    32
}

impl Kind {
    /// Its name in the file, as the designer's palette and the MCP tools name kinds.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Overlay => "Overlay",
            Self::HStack { .. } => "HStack",
            Self::VStack { .. } => "VStack",
            Self::Grid { .. } => "Grid",
            Self::Scroll { .. } => "Scroll",
            Self::SafeZone => "SafeZone",
            Self::SizeBox { .. } => "SizeBox",
            Self::Spacer => "Spacer",
            Self::Rect => "Rect",
            Self::Panel => "Panel",
            Self::Text { .. } => "Text",
            Self::Image { .. } => "Image",
            Self::Button { .. } => "Button",
            Self::Toggle { .. } => "Toggle",
            Self::Slider { .. } => "Slider",
            Self::Cycle { .. } => "Cycle",
            Self::List { .. } => "List",
            Self::Tabs { .. } => "Tabs",
            Self::TextField { .. } => "TextField",
        }
    }

    /// Every kind's name, containers first.
    pub const NAMES: [&'static str; 19] = [
        "Overlay",
        "HStack",
        "VStack",
        "Grid",
        "Scroll",
        "SafeZone",
        "SizeBox",
        "Spacer",
        "Rect",
        "Panel",
        "Text",
        "Image",
        "Button",
        "Toggle",
        "Slider",
        "Cycle",
        "List",
        "Tabs",
        "TextField",
    ];

    /// A kind by its name, with placeholder contents.
    pub fn new(name: &str) -> Option<Self> {
        Some(match name {
            "Overlay" => Self::Overlay,
            "HStack" => Self::HStack {
                spacing: 8.0,
                reverse: false,
            },
            "VStack" => Self::VStack {
                spacing: 8.0,
                reverse: false,
            },
            "Grid" => Self::Grid {
                columns: 3,
                cell: [96.0, 96.0],
                spacing: [8.0, 8.0],
                reverse: false,
            },
            "Scroll" => Self::Scroll {
                value: "scroll".into(),
                spacing: 8.0,
            },
            "SafeZone" => Self::SafeZone,
            "SizeBox" => Self::SizeBox {
                min: [0.0; 2],
                max: [0.0; 2],
                aspect: 0.0,
            },
            "Spacer" => Self::Spacer,
            "Rect" => Self::Rect,
            "Panel" => Self::Panel,
            "Text" => Self::Text {
                text: "Text".into(),
                key: String::new(),
            },
            "Image" => Self::Image {
                path: "textures/icon.png".into(),
            },
            "Button" => Self::Button {
                label: "Button".into(),
            },
            "Toggle" => Self::Toggle {
                label: "Toggle".into(),
                value: "toggle".into(),
            },
            "Slider" => Self::Slider {
                label: "Slider".into(),
                value: "slider".into(),
                text: String::new(),
            },
            "Cycle" => Self::Cycle {
                label: "Cycle".into(),
                value: "cycle".into(),
                options: vec!["One".into(), "Two".into()],
            },
            "List" => Self::List {
                items: vec!["One".into(), "Two".into(), "Three".into()],
                value: "list".into(),
            },
            "Tabs" => Self::Tabs {
                labels: vec!["One".into(), "Two".into()],
                value: "tab".into(),
            },
            "TextField" => Self::TextField {
                label: "Name".into(),
                value: "name".into(),
                max_chars: default_max_chars(),
            },
            _ => return None,
        })
    }

    /// A container lays its children out itself rather than leaving them to their anchors.
    pub fn places_children(&self) -> bool {
        matches!(
            self,
            Self::HStack { .. } | Self::VStack { .. } | Self::Grid { .. } | Self::Scroll { .. }
        )
    }

    /// The widget kit's focusable widgets, in the order gamepad navigation visits them.
    pub fn focusable(&self) -> bool {
        matches!(
            self,
            Self::Button { .. }
                | Self::Toggle { .. }
                | Self::Slider { .. }
                | Self::Cycle { .. }
                | Self::TextField { .. }
        )
    }

    /// The text the node shows, before values are filled in: what the pseudo-locale preview
    /// lengthens.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text { text, .. } => Some(text),
            Self::Button { label }
            | Self::Toggle { label, .. }
            | Self::Slider { label, .. }
            | Self::Cycle { label, .. }
            | Self::TextField { label, .. } => Some(label),
            _ => None,
        }
    }

    /// The text's field, to set it.
    pub fn text_mut(&mut self) -> Option<&mut String> {
        match self {
            Self::Text { text, .. } => Some(text),
            Self::Button { label }
            | Self::Toggle { label, .. }
            | Self::Slider { label, .. }
            | Self::Cycle { label, .. }
            | Self::TextField { label, .. } => Some(label),
            _ => None,
        }
    }
}

/// How text and fills look. Each field left out comes from the base style, then the defaults
/// ([`ResolvedStyle::default`]).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Style {
    /// Text size (line height) in UI units.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<f32>,
    /// Text's and an image's colour.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[f32; 4]>,
    /// A rectangle's fill.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<Align>,
    /// A rectangle's corner radius.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radius: Option<f32>,
}

/// Where text sits in its node: from its left edge, its middle or its right edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// A style with every field: what a node draws with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedStyle {
    pub size: f32,
    pub color: [f32; 4],
    pub fill: [f32; 4],
    pub align: Align,
    pub radius: f32,
}

impl Default for ResolvedStyle {
    fn default() -> Self {
        Self {
            size: 17.0,
            color: [1.0; 4],
            fill: [1.0; 4],
            align: Align::Left,
            radius: 0.0,
        }
    }
}

/// A theme: styles that replace the base styles' fields, and perhaps the kit's colours.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Theme {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kit: Option<KitTheme>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub styles: BTreeMap<String, Style>,
}

/// The widget kit's theme (`ackee::widgets::Theme`), as a file holds it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitTheme {
    pub accent: [f32; 4],
    pub text: [f32; 4],
    pub dim: [f32; 4],
    pub panel: [f32; 4],
    pub idle: [f32; 4],
    pub lit: [f32; 4],
    pub off: [f32; 4],
    pub well: [f32; 4],
    pub text_size: f32,
    pub row: f32,
}

impl Default for KitTheme {
    /// The kit's own (Breachline's).
    fn default() -> Self {
        Self {
            accent: [0.25, 0.85, 1.0, 1.0],
            text: [0.86, 0.9, 0.94, 1.0],
            dim: [0.45, 0.5, 0.56, 1.0],
            panel: [0.03, 0.045, 0.06, 0.9],
            idle: [0.1, 0.13, 0.16, 0.92],
            lit: [0.1, 0.32, 0.42, 0.96],
            off: [0.07, 0.08, 0.09, 0.8],
            well: [0.0, 0.0, 0.0, 0.6],
            text_size: 17.0,
            row: 36.0,
        }
    }
}

/// A value gameplay binds by name, or a preview holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum UiValue {
    Number(f64),
    Text(String),
    Bool(bool),
}

impl UiValue {
    /// True: a true bool, a number that is not zero, text that is not empty.
    pub fn truthy(&self) -> bool {
        match self {
            Self::Number(n) => *n != 0.0,
            Self::Text(t) => !t.is_empty(),
            Self::Bool(b) => *b,
        }
    }

    pub fn number(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Text(_) => 0.0,
            Self::Bool(b) => f64::from(u8::from(*b)),
        }
    }
}

/// The values a layout reads, by name.
pub type UiValues = BTreeMap<String, UiValue>;

/// A property a tween or a state moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Property {
    /// Added to the node's position.
    X,
    Y,
    /// Added to its size.
    Width,
    Height,
    /// Multiplies its opacity.
    Opacity,
    /// Scales it about its pivot.
    Scale,
}

impl Property {
    pub const ALL: [Property; 6] = [
        Self::X,
        Self::Y,
        Self::Width,
        Self::Height,
        Self::Opacity,
        Self::Scale,
    ];

    /// Its value when nothing animates it.
    pub fn rest(self) -> f32 {
        match self {
            Self::Opacity | Self::Scale => 1.0,
            _ => 0.0,
        }
    }
}

/// A set of tweens played together.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Animation {
    pub tracks: Vec<Track>,
    /// Starts again from the beginning when its last track ends.
    #[serde(default, skip_serializing_if = "is_false")]
    pub looping: bool,
}

impl Animation {
    /// When its last track ends, in seconds.
    pub fn length(&self) -> f32 {
        self.tracks.iter().fold(0.0, |end, track| {
            let finish = track.delay + track.duration;
            if finish > end { finish } else { end }
        })
    }
}

/// One property of one node, from a value to a value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Track {
    /// The node's id.
    pub node: String,
    pub property: Property,
    pub from: f32,
    pub to: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay: f32,
    pub duration: f32,
    /// The easing curve's name (`ackee_core::ease::Ease::name`); linear when empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ease: String,
}

/// A node's property in a state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateValue {
    pub node: String,
    pub property: Property,
    pub value: f32,
}

/// How a layout moves between states.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Transition {
    pub duration: f32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ease: String,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            duration: 0.25,
            ease: "CubicOut".into(),
        }
    }
}

impl Transition {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How a layout behaves on a stack of screens (82d).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScreenOptions {
    /// The input context (Phase 54d) made active while the screen is on the stack.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub input_context: String,
    /// A modal dialog: the screens under it are dimmed.
    #[serde(skip_serializing_if = "is_false")]
    pub modal: bool,
    /// Back (Escape, the pad's east button) closes it.
    pub back: bool,
    /// What dims the screens under a modal one.
    pub dim: [f32; 4],
}

impl Default for ScreenOptions {
    fn default() -> Self {
        Self {
            input_context: String::new(),
            modal: false,
            back: true,
            dim: [0.0, 0.0, 0.0, 0.6],
        }
    }
}

impl ScreenOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The curve a tween eases by: behind this so that Phase 81's authored curves (and 80d's curve
/// editor's) can be one more kind without the layouts changing.
pub trait TweenCurve {
    /// Eased progress for progress `t` in `[0, 1]`: 0 at 0, 1 at 1.
    fn sample(&self, t: f32) -> f32;
}

impl TweenCurve for Ease {
    fn sample(&self, t: f32) -> f32 {
        self.apply(t)
    }
}

/// An easing curve by its name; linear for an empty name, `None` for an unknown one.
pub fn ease_named(name: &str) -> Option<Ease> {
    if name.is_empty() {
        return Some(Ease::Linear);
    }
    Ease::ALL.into_iter().find(|ease| ease.name() == name)
}

impl UiLayout {
    /// Reads a layout file's text.
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("not a UI layout: {e}"))
    }

    /// Reads a layout file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The file's text.
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("a layout serializes")
    }

    /// Writes the file, checked first.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let problems = self.problems();
        if !problems.is_empty() {
            return Err(problems.join("; "));
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, self.to_ron()).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// A layout with nothing but an overlay over the screen.
    pub fn empty() -> Self {
        Self {
            kit: None,
            styles: BTreeMap::new(),
            themes: BTreeMap::new(),
            animations: BTreeMap::new(),
            states: BTreeMap::new(),
            transition: Transition::default(),
            screen: ScreenOptions::default(),
            preview: BTreeMap::new(),
            root: Node::new(Kind::Overlay, Slot::stretch()),
        }
    }

    /// A starting point by name: `empty`, `menu` (a panel with a title and three buttons in
    /// a column) or `hud` (a score at the top left in a safe zone).
    pub fn template(name: &str) -> Option<Self> {
        let mut layout = Self::empty();
        match name {
            "empty" => {}
            "menu" => {
                layout.styles.insert(
                    "title".into(),
                    Style {
                        size: Some(48.0),
                        align: Some(Align::Center),
                        ..Style::default()
                    },
                );
                let mut panel = Node::new(
                    Kind::Panel,
                    Slot {
                        anchor: [0.5, 0.5, 0.5, 0.5],
                        pivot: [0.5, 0.5],
                        pos: [0.0, 0.0],
                        size: [420.0, 360.0],
                        fill: 0.0,
                    },
                );
                panel.id = "panel".into();
                panel.padding = [24.0, 24.0, 24.0, 24.0];
                let mut column = Node::new(
                    Kind::VStack {
                        spacing: 12.0,
                        reverse: false,
                    },
                    Slot::stretch(),
                );
                column.id = "buttons".into();
                let mut title = Node::new(
                    Kind::Text {
                        text: "Title".into(),
                        key: String::new(),
                    },
                    Slot {
                        size: [0.0, 64.0],
                        ..Slot::default()
                    },
                );
                title.id = "title".into();
                title.style = "title".into();
                column.children.push(title);
                for (id, label) in [("play", "Play"), ("options", "Options"), ("quit", "Quit")] {
                    let mut button = Node::new(
                        Kind::Button {
                            label: label.into(),
                        },
                        Slot {
                            size: [0.0, 48.0],
                            ..Slot::default()
                        },
                    );
                    button.id = id.into();
                    column.children.push(button);
                }
                panel.children.push(column);
                layout.root.children.push(panel);
            }
            "hud" => {
                let mut safe = Node::new(Kind::SafeZone, Slot::stretch());
                safe.id = "safe".into();
                let mut score = Node::new(
                    Kind::Text {
                        text: "SCORE {score:05}".into(),
                        key: String::new(),
                    },
                    Slot::at([0.0, 0.0], [28.0, 20.0], [0.0, 0.0]),
                );
                score.id = "score".into();
                safe.children.push(score);
                layout.root.children.push(safe);
                layout
                    .preview
                    .insert("score".into(), UiValue::Number(120.0));
            }
            _ => return None,
        }
        Some(layout)
    }

    /// The template names [`UiLayout::template`] knows.
    pub const TEMPLATES: [&'static str; 3] = ["empty", "menu", "hud"];

    /// Every node, in the order they are numbered and drawn: depth first, a node before its
    /// children. Each with its path (child indices from the root).
    pub fn nodes(&self) -> Vec<(Vec<usize>, &Node)> {
        fn walk<'a>(node: &'a Node, path: &mut Vec<usize>, out: &mut Vec<(Vec<usize>, &'a Node)>) {
            out.push((path.clone(), node));
            for (i, child) in node.children.iter().enumerate() {
                path.push(i);
                walk(child, path, out);
                path.pop();
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut Vec::new(), &mut out);
        out
    }

    /// The node at a path.
    pub fn node(&self, path: &[usize]) -> Option<&Node> {
        path.iter()
            .try_fold(&self.root, |node, &i| node.children.get(i))
    }

    pub fn node_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        path.iter()
            .try_fold(&mut self.root, |node, &i| node.children.get_mut(i))
    }

    /// The path of the node with this id.
    pub fn find(&self, id: &str) -> Option<Vec<usize>> {
        if id.is_empty() {
            return None;
        }
        self.nodes()
            .into_iter()
            .find(|(_, node)| node.id == id)
            .map(|(path, _)| path)
    }

    /// The style a node draws with under a theme (empty for none): the theme's fields over
    /// the base style's over the defaults.
    pub fn style(&self, name: &str, theme: &str) -> ResolvedStyle {
        let mut out = ResolvedStyle::default();
        let mut apply = |style: &Style| {
            if let Some(v) = style.size {
                out.size = v;
            }
            if let Some(v) = style.color {
                out.color = v;
            }
            if let Some(v) = style.fill {
                out.fill = v;
            }
            if let Some(v) = style.align {
                out.align = v;
            }
            if let Some(v) = style.radius {
                out.radius = v;
            }
        };
        if let Some(style) = self.styles.get(name) {
            apply(style);
        }
        if let Some(style) = self.themes.get(theme).and_then(|t| t.styles.get(name)) {
            apply(style);
        }
        out
    }

    /// The kit's theme under a theme: the theme's, the layout's, or the kit's own.
    pub fn kit_theme(&self, theme: &str) -> KitTheme {
        self.themes
            .get(theme)
            .and_then(|t| t.kit)
            .or(self.kit)
            .unwrap_or_default()
    }

    /// What is wrong with the layout: ids used twice, styles, animation nodes and curves
    /// that are not there, grids without columns. Empty when it is sound.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let mut ids = BTreeMap::new();
        for (path, node) in self.nodes() {
            let at = if node.id.is_empty() {
                format!("the {} at {path:?}", node.kind.name())
            } else {
                format!("`{}`", node.id)
            };
            if !node.id.is_empty() && ids.insert(node.id.clone(), ()).is_some() {
                problems.push(format!("the id `{}` is used twice", node.id));
            }
            if !node.style.is_empty() && !self.styles.contains_key(&node.style) {
                let in_theme = self
                    .themes
                    .values()
                    .any(|t| t.styles.contains_key(&node.style));
                if !in_theme {
                    problems.push(format!(
                        "{at} names the style `{}`, which is not there",
                        node.style
                    ));
                }
            }
            if let Kind::Grid { columns: 0, .. } = node.kind {
                problems.push(format!("{at} is a grid with no columns"));
            }
            if let Kind::Cycle { options, .. } = &node.kind
                && options.is_empty()
            {
                problems.push(format!("{at} is a cycle with no options"));
            }
        }
        let known = |id: &str| ids.contains_key(id);
        for (name, animation) in &self.animations {
            for track in &animation.tracks {
                if !known(&track.node) {
                    problems.push(format!(
                        "the animation `{name}` moves `{}`, which is not there",
                        track.node
                    ));
                }
                if ease_named(&track.ease).is_none() {
                    problems.push(format!(
                        "the animation `{name}` eases by `{}`, which is not a curve",
                        track.ease
                    ));
                }
                if track.duration < 0.0 || track.delay < 0.0 {
                    problems.push(format!("the animation `{name}` has a negative time"));
                }
            }
        }
        for (name, values) in &self.states {
            for value in values {
                if !known(&value.node) {
                    problems.push(format!(
                        "the state `{name}` sets `{}`, which is not there",
                        value.node
                    ));
                }
            }
        }
        if ease_named(&self.transition.ease).is_none() {
            problems.push(format!(
                "the transition eases by `{}`, which is not a curve",
                self.transition.ease
            ));
        }
        problems
    }
}

impl Node {
    pub fn new(kind: Kind, slot: Slot) -> Self {
        Self {
            id: String::new(),
            kind,
            slot,
            style: String::new(),
            visible: String::new(),
            opacity: String::new(),
            enabled: String::new(),
            repeat: String::new(),
            padding: [0.0; 4],
            children: Vec::new(),
        }
    }
}

/// What a layout is laid out for: the screen in UI units (Phase 59e's scale already applied)
/// and the safe area's insets from its edges, left, top, right and bottom.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Frame {
    pub screen: [f32; 2],
    pub safe: [f32; 4],
}

impl Frame {
    /// The screen of a window `width` by `height` pixels at a UI scale, as the engine works it
    /// out (`end_ui_frame`): 720 units tall at scale one.
    pub fn for_window(width: u32, height: u32, ui_scale: f32) -> Self {
        let scale = if ui_scale > 0.0 { ui_scale } else { 1.0 };
        let height_units = crate::ui::UI_HEIGHT / scale;
        Self {
            screen: [
                height_units * width as f32 / height.max(1) as f32,
                height_units,
            ],
            safe: [0.0; 4],
        }
    }
}

/// A node laid out: which node (its number in [`UiLayout::nodes`]), which copy of it a repeat
/// made, its rectangle (x, y, width, height), the clip it draws in and its opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub node: usize,
    pub copy: u32,
    pub rect: [f32; 4],
    pub clip: Option<[f32; 4]>,
    pub opacity: f32,
}

/// The animated properties in force, by node id: what [`Animator::overrides`] says.
pub type Overrides = BTreeMap<String, BTreeMap<Property, f32>>;

/// Lays a layout out: every node shown, in drawing order. The SDKs do exactly this, operation
/// for operation.
pub fn lay_out(
    layout: &UiLayout,
    frame: &Frame,
    values: &UiValues,
    overrides: &Overrides,
) -> Vec<Placed> {
    let mut out = Vec::new();
    let screen = [0.0, 0.0, frame.screen[0], frame.screen[1]];
    let mut laying = Laying {
        frame,
        values,
        overrides,
        out: &mut out,
    };
    if laying.shown(&layout.root) {
        let rect = place_anchored(&layout.root.slot, screen);
        laying.node(&layout.root, 0, 0, rect, None, 1.0);
    }
    out
}

/// A node's rectangle in an area by its anchors, pivot, position and size.
pub fn place_anchored(slot: &Slot, area: [f32; 4]) -> [f32; 4] {
    let ax0 = area[0] + area[2] * slot.anchor[0];
    let ay0 = area[1] + area[3] * slot.anchor[1];
    let ax1 = area[0] + area[2] * slot.anchor[2];
    let ay1 = area[1] + area[3] * slot.anchor[3];
    let span_x = ax1 - ax0;
    let span_y = ay1 - ay0;
    let w = span_x + slot.size[0];
    let h = span_y + slot.size[1];
    let x = ax0 + span_x * slot.pivot[0] + slot.pos[0] - w * slot.pivot[0];
    let y = ay0 + span_y * slot.pivot[1] + slot.pos[1] - h * slot.pivot[1];
    [x, y, w, h]
}

/// The slot that puts a node at `rect` in `area` with these anchors and its pivot: what
/// dragging an anchor does, so the node stays where it is.
pub fn slot_for(
    rect: [f32; 4],
    area: [f32; 4],
    anchor: [f32; 4],
    pivot: [f32; 2],
    fill: f32,
) -> Slot {
    let ax0 = area[0] + area[2] * anchor[0];
    let ay0 = area[1] + area[3] * anchor[1];
    let ax1 = area[0] + area[2] * anchor[2];
    let ay1 = area[1] + area[3] * anchor[3];
    let size = [rect[2] - (ax1 - ax0), rect[3] - (ay1 - ay0)];
    let pos = [
        rect[0] - ax0 - (ax1 - ax0) * pivot[0] + rect[2] * pivot[0],
        rect[1] - ay0 - (ay1 - ay0) * pivot[1] + rect[3] * pivot[1],
    ];
    Slot {
        anchor,
        pivot,
        pos,
        size,
        fill,
    }
}

/// The rectangle a node's children are placed in: its own, inside its padding and, for a safe
/// zone, inside the screen's safe area.
pub fn content_rect(node: &Node, rect: [f32; 4], frame: &Frame) -> [f32; 4] {
    let content = [
        rect[0] + node.padding[0],
        rect[1] + node.padding[1],
        rect[2] - node.padding[0] - node.padding[2],
        rect[3] - node.padding[1] - node.padding[3],
    ];
    if matches!(node.kind, Kind::SafeZone) {
        let safe = [
            frame.safe[0],
            frame.safe[1],
            frame.screen[0] - frame.safe[0] - frame.safe[2],
            frame.screen[1] - frame.safe[1] - frame.safe[3],
        ];
        return intersect(content, safe);
    }
    content
}

fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// How many times a repeat lays children out: the value's number, truncated, up to 1,000.
pub fn repeat_count(value: Option<&UiValue>) -> u32 {
    let n = value.map_or(0.0, UiValue::number);
    if n.is_nan() || n < 1.0 {
        0
    } else if n > 1000.0 {
        1000
    } else {
        n as u32
    }
}

struct Laying<'a> {
    frame: &'a Frame,
    values: &'a UiValues,
    overrides: &'a Overrides,
    out: &'a mut Vec<Placed>,
}

impl Laying<'_> {
    fn shown(&self, node: &Node) -> bool {
        if node.visible.is_empty() {
            return true;
        }
        let (name, wanted) = match node.visible.strip_prefix('!') {
            Some(name) => (name, false),
            None => (node.visible.as_str(), true),
        };
        self.values.get(name).is_some_and(UiValue::truthy) == wanted
    }

    fn node(
        &mut self,
        node: &Node,
        index: usize,
        copy: u32,
        rect: [f32; 4],
        clip: Option<[f32; 4]>,
        opacity: f32,
    ) {
        let mut rect = rect;
        if let Kind::SizeBox { min, max, aspect } = &node.kind {
            let mut w = rect[2];
            let mut h = rect[3];
            if w < min[0] {
                w = min[0];
            }
            if max[0] > 0.0 && w > max[0] {
                w = max[0];
            }
            if h < min[1] {
                h = min[1];
            }
            if max[1] > 0.0 && h > max[1] {
                h = max[1];
            }
            if *aspect > 0.0 {
                let wide = h * aspect;
                if wide < w {
                    w = wide;
                } else {
                    h = w / aspect;
                }
            }
            rect[0] += (rect[2] - w) * node.slot.pivot[0];
            rect[1] += (rect[3] - h) * node.slot.pivot[1];
            rect[2] = w;
            rect[3] = h;
        }
        let mut opacity = opacity;
        if !node.opacity.is_empty() {
            let own = self
                .values
                .get(&node.opacity)
                .map_or(1.0, |v| v.number() as f32);
            opacity *= own;
        }
        if let Some(props) = self.overrides.get(&node.id).filter(|_| !node.id.is_empty()) {
            for (property, value) in props {
                match property {
                    Property::X => rect[0] += value,
                    Property::Y => rect[1] += value,
                    Property::Width => rect[2] += value,
                    Property::Height => rect[3] += value,
                    Property::Opacity => opacity *= value,
                    Property::Scale => {
                        let w = rect[2] * value;
                        let h = rect[3] * value;
                        rect[0] += (rect[2] - w) * node.slot.pivot[0];
                        rect[1] += (rect[3] - h) * node.slot.pivot[1];
                        rect[2] = w;
                        rect[3] = h;
                    }
                }
            }
        }
        self.out.push(Placed {
            node: index,
            copy,
            rect,
            clip,
            opacity,
        });
        let content = content_rect(node, rect, self.frame);
        // The children shown, each with its number and the copy a repeat made of it.
        let copies = if node.repeat.is_empty() {
            1
        } else {
            repeat_count(self.values.get(&node.repeat))
        };
        let mut numbers = Vec::with_capacity(node.children.len());
        let mut next = index + 1;
        for child in &node.children {
            numbers.push(next);
            next += subtree(child);
        }
        let mut kids: Vec<(&Node, usize, u32)> = Vec::new();
        for c in 0..copies {
            for (child, number) in node.children.iter().zip(&numbers) {
                if self.shown(child) {
                    kids.push((
                        child,
                        *number,
                        if node.repeat.is_empty() { copy } else { c },
                    ));
                }
            }
        }
        match &node.kind {
            Kind::HStack { spacing, reverse } => {
                let rects = stack(&kids, content, 0, *spacing, *reverse);
                for ((child, number, c), r) in kids.iter().zip(rects) {
                    self.node(child, *number, *c, r, clip, opacity);
                }
            }
            Kind::VStack { spacing, reverse } => {
                let rects = stack(&kids, content, 1, *spacing, *reverse);
                for ((child, number, c), r) in kids.iter().zip(rects) {
                    self.node(child, *number, *c, r, clip, opacity);
                }
            }
            Kind::Grid {
                columns,
                cell,
                spacing,
                reverse,
            } => {
                let columns = (*columns).max(1) as usize;
                let pitch_x = cell[0] + spacing[0];
                let pitch_y = cell[1] + spacing[1];
                for (i, (child, number, c)) in kids.iter().enumerate() {
                    let col = (i % columns) as f32;
                    let row = (i / columns) as f32;
                    let x = if *reverse {
                        let right = content[0] + content[2];
                        let step = (col + 1.0) * pitch_x;
                        right - step
                    } else {
                        let step = col * pitch_x;
                        content[0] + step
                    };
                    let step_y = row * pitch_y;
                    let y = content[1] + step_y;
                    let r = place_anchored(&child.slot, [x, y, cell[0], cell[1]]);
                    self.node(child, *number, *c, r, clip, opacity);
                }
            }
            Kind::Scroll { value, spacing } => {
                let mut total = 0.0;
                for (child, _, _) in &kids {
                    total += child.slot.size[1];
                }
                if kids.len() > 1 {
                    total += spacing * (kids.len() - 1) as f32;
                }
                let most = (total - content[3]).max(0.0);
                let wanted = self.values.get(value).map_or(0.0, |v| v.number() as f32);
                let offset = if wanted > most {
                    most
                } else if wanted > 0.0 {
                    wanted
                } else {
                    0.0
                };
                let inner = match clip {
                    Some(clip) => intersect(clip, content),
                    None => content,
                };
                let mut cursor = content[1] - offset;
                for (child, number, c) in &kids {
                    let h = child.slot.size[1];
                    let (x, w) = across(child, content, 0);
                    let r = [x + child.slot.pos[0], cursor + child.slot.pos[1], w, h];
                    cursor = cursor + h + spacing;
                    self.node(child, *number, *c, r, Some(inner), opacity);
                }
            }
            _ => {
                for (child, number, c) in &kids {
                    let r = place_anchored(&child.slot, content);
                    self.node(child, *number, *c, r, clip, opacity);
                }
            }
        }
    }
}

/// How many nodes a node and its children are.
fn subtree(node: &Node) -> usize {
    1 + node.children.iter().map(subtree).sum::<usize>()
}

/// A stacked child across the stack: its own size placed by its min anchor, or stretched.
fn across(child: &Node, content: [f32; 4], axis: usize) -> (f32, f32) {
    let start = content[axis];
    let length = content[axis + 2];
    let size = child.slot.size[axis];
    if size > 0.0 {
        let room = length - size;
        let shift = room * child.slot.anchor[axis];
        (start + shift, size)
    } else {
        (start, length)
    }
}

/// The rectangles of a stack's children along `axis` (0 across, 1 down).
fn stack(
    kids: &[(&Node, usize, u32)],
    content: [f32; 4],
    axis: usize,
    spacing: f32,
    reverse: bool,
) -> Vec<[f32; 4]> {
    let cross = 1 - axis;
    let mut fixed = 0.0;
    let mut weights = 0.0;
    for (child, _, _) in kids {
        if child.slot.fill > 0.0 {
            weights += child.slot.fill;
        } else {
            fixed += child.slot.size[axis];
        }
    }
    if kids.len() > 1 {
        fixed += spacing * (kids.len() - 1) as f32;
    }
    let leftover = (content[axis + 2] - fixed).max(0.0);
    let mut cursor = if reverse {
        content[axis] + content[axis + 2]
    } else {
        content[axis]
    };
    let mut out = Vec::with_capacity(kids.len());
    for (child, _, _) in kids {
        let length = if child.slot.fill > 0.0 {
            let share = leftover * child.slot.fill;
            share / weights
        } else {
            child.slot.size[axis]
        };
        let (cross_at, cross_size) = across(child, content, cross);
        let start = if reverse {
            let start = cursor - length;
            cursor = start - spacing;
            start
        } else {
            let start = cursor;
            cursor = cursor + length + spacing;
            start
        };
        let mut r = [0.0; 4];
        r[axis] = start + child.slot.pos[axis];
        r[cross] = cross_at + child.slot.pos[cross];
        r[axis + 2] = length;
        r[cross + 2] = cross_size;
        out.push(r);
    }
    out
}

/// Text with `{name}` replaced by the value's text: `{name:05}` pads a number with zeros to
/// five characters, `{name:5}` with spaces, `{name:.1}` gives it one decimal. A whole number
/// shows without decimals and any other with up to two; `{{` is a brace. A name with no
/// value is left as it is written, so a preview shows what is missing. The SDKs format the
/// same way, digit for digit.
pub fn format_text(template: &str, values: &UiValues) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        if let Some(stripped) = after.strip_prefix('{') {
            out.push('{');
            rest = stripped;
            continue;
        }
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let inside = &after[..close];
        let (name, spec) = inside.split_once(':').unwrap_or((inside, ""));
        match values.get(name) {
            Some(value) => out.push_str(&format_value(value, spec)),
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// A value as `{name:spec}` shows it.
pub fn format_value(value: &UiValue, spec: &str) -> String {
    match value {
        UiValue::Text(text) => text.clone(),
        UiValue::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        UiValue::Number(n) => {
            let (zero, rest) = match spec.strip_prefix('0') {
                Some(rest) if !rest.is_empty() => (true, rest),
                _ => (false, spec),
            };
            let (width, precision) = match rest.split_once('.') {
                Some((w, p)) => (w, Some(p)),
                None => (rest, None),
            };
            let width = width.parse::<usize>().unwrap_or(0);
            let precision = precision.map(|p| p.parse::<usize>().unwrap_or(0).min(9));
            let text = format_number(*n, precision);
            pad(&text, width, zero)
        }
    }
}

/// A number's digits: with `precision` decimals, or a whole number as one and any other to
/// two decimals with the trailing zeros taken off.
fn format_number(n: f64, precision: Option<usize>) -> String {
    if !n.is_finite() {
        return "0".to_owned();
    }
    let whole = n.trunc() == n && n.abs() < 1e15;
    let (decimals, trim) = match precision {
        Some(p) => (p, false),
        None if whole => (0, false),
        None => (2, true),
    };
    let mut scale = 1.0_f64;
    let mut unit = 1_i64;
    for _ in 0..decimals {
        scale *= 10.0;
        unit *= 10;
    }
    let magnitude = n.abs() * scale;
    if magnitude >= 9e18 {
        return "0".to_owned();
    }
    let scaled = magnitude.round() as i64;
    let mut text = String::new();
    if n < 0.0 && scaled != 0 {
        text.push('-');
    }
    text.push_str(&(scaled / unit).to_string());
    if decimals > 0 {
        let mut fraction = (scaled % unit).to_string();
        while fraction.len() < decimals {
            fraction.insert(0, '0');
        }
        if trim {
            while fraction.ends_with('0') {
                fraction.pop();
            }
        }
        if !fraction.is_empty() {
            text.push('.');
            text.push_str(&fraction);
        }
    }
    text
}

fn pad(text: &str, width: usize, zero: bool) -> String {
    let length = text.chars().count();
    if length >= width {
        return text.to_owned();
    }
    let fill = width - length;
    if zero {
        let (sign, digits) = match text.strip_prefix('-') {
            Some(digits) => ("-", digits),
            None => ("", text),
        };
        format!("{sign}{}{digits}", "0".repeat(fill))
    } else {
        format!("{}{text}", " ".repeat(fill))
    }
}

/// One property being tweened.
#[derive(Debug, Clone, PartialEq)]
struct Channel {
    node: String,
    property: Property,
    from: f32,
    to: f32,
    delay: f32,
    duration: f32,
    ease: Ease,
    /// Seconds since it started.
    time: f32,
    /// Which animation started it, for [`Animator::stop`] and looping; empty for a state's.
    animation: String,
    looping: bool,
    length: f32,
}

impl Channel {
    fn value(&self) -> f32 {
        if self.time < self.delay {
            return self.from;
        }
        if self.duration <= 0.0 {
            return self.to;
        }
        let since = self.time - self.delay;
        let t = since / self.duration;
        let eased = self.ease.sample(t);
        let span = self.to - self.from;
        let step = span * eased;
        self.from + step
    }

    fn done(&self) -> bool {
        !self.looping && self.time >= self.delay + self.duration
    }
}

/// Tweens and state transitions in progress (82c): the same in the SDKs, step for step.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Animator {
    channels: Vec<Channel>,
    /// What each property was left at when its tween ended.
    held: BTreeMap<(String, Property), f32>,
    /// The state gone to last.
    pub state: String,
}

impl Animator {
    /// The value a property has now: tweening, held where a tween left it, or at rest.
    pub fn value(&self, node: &str, property: Property) -> f32 {
        if let Some(channel) = self
            .channels
            .iter()
            .rev()
            .find(|c| c.node == node && c.property == property)
        {
            return channel.value();
        }
        self.held
            .get(&(node.to_owned(), property))
            .copied()
            .unwrap_or_else(|| property.rest())
    }

    /// Starts an animation from its beginning; false when the layout has none of that name.
    pub fn play(&mut self, layout: &UiLayout, name: &str) -> bool {
        let Some(animation) = layout.animations.get(name) else {
            return false;
        };
        self.stop(name);
        let length = animation.length();
        for track in &animation.tracks {
            self.channels
                .retain(|c| !(c.node == track.node && c.property == track.property));
            self.channels.push(Channel {
                node: track.node.clone(),
                property: track.property,
                from: track.from,
                to: track.to,
                delay: track.delay,
                duration: track.duration,
                ease: ease_named(&track.ease).unwrap_or(Ease::Linear),
                time: 0.0,
                animation: name.to_owned(),
                looping: animation.looping,
                length,
            });
        }
        true
    }

    /// Stops an animation where it is.
    pub fn stop(&mut self, name: &str) {
        let mut kept = Vec::with_capacity(self.channels.len());
        for channel in std::mem::take(&mut self.channels) {
            if channel.animation == name {
                self.held
                    .insert((channel.node.clone(), channel.property), channel.value());
            } else {
                kept.push(channel);
            }
        }
        self.channels = kept;
    }

    /// Tweens to a state: every property a state sets, from where it is to the state's value,
    /// by the layout's transition; properties the state does not set go back to rest. False
    /// when there is no such state.
    pub fn go_to(&mut self, layout: &UiLayout, state: &str) -> bool {
        let Some(values) = layout.states.get(state) else {
            return false;
        };
        let ease = ease_named(&layout.transition.ease).unwrap_or(Ease::Linear);
        // Everything any state sets, so a property one state moved returns in another.
        let mut targets: Vec<(String, Property, f32)> = Vec::new();
        for set in layout.states.values().flatten() {
            if !targets
                .iter()
                .any(|(n, p, _)| *n == set.node && *p == set.property)
            {
                targets.push((set.node.clone(), set.property, set.property.rest()));
            }
        }
        for set in values {
            if let Some(target) = targets
                .iter_mut()
                .find(|(n, p, _)| *n == set.node && *p == set.property)
            {
                target.2 = set.value;
            }
        }
        for (node, property, to) in targets {
            let from = self.value(&node, property);
            self.channels
                .retain(|c| !(c.node == node && c.property == property));
            self.channels.push(Channel {
                node,
                property,
                from,
                to,
                delay: 0.0,
                duration: layout.transition.duration,
                ease,
                time: 0.0,
                animation: String::new(),
                looping: false,
                length: layout.transition.duration,
            });
        }
        self.state = state.to_owned();
        true
    }

    /// Moves every tween on by `dt` seconds; ended ones hold their last value.
    pub fn update(&mut self, dt: f32) {
        let mut kept = Vec::with_capacity(self.channels.len());
        for mut channel in std::mem::take(&mut self.channels) {
            channel.time += dt;
            if channel.looping && channel.length > 0.0 {
                while channel.time >= channel.length {
                    channel.time -= channel.length;
                }
            }
            if channel.done() {
                self.held
                    .insert((channel.node.clone(), channel.property), channel.to);
            } else {
                kept.push(channel);
            }
        }
        self.channels = kept;
    }

    /// Whether an animation (or, for an empty name, anything) is still moving.
    pub fn playing(&self, name: &str) -> bool {
        self.channels
            .iter()
            .any(|c| name.is_empty() || c.animation == name)
    }

    /// What the layout is laid out with: every property not at rest, by node.
    pub fn overrides(&self) -> Overrides {
        let mut out = Overrides::new();
        let mut keys: Vec<(String, Property)> = self.held.keys().cloned().collect();
        for channel in &self.channels {
            keys.push((channel.node.clone(), channel.property));
        }
        for (node, property) in keys {
            let value = self.value(&node, property);
            if value != property.rest() {
                out.entry(node).or_default().insert(property, value);
            }
        }
        out
    }
}

impl UiLayout {
    /// An id no node has: `base`, or `base2`, `base3` and so on.
    pub fn unique_id(&self, base: &str) -> String {
        let base = if base.is_empty() { "node" } else { base };
        let taken = |id: &str| self.nodes().iter().any(|(_, n)| n.id == id);
        if !taken(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}{n}"))
            .find(|id| !taken(id))
            .expect("some number is free")
    }

    /// Puts a node under `parent` at `index` (the end for `None` or past it). Its path.
    pub fn insert(
        &mut self,
        parent: &[usize],
        index: Option<usize>,
        node: Node,
    ) -> Result<Vec<usize>, String> {
        let into = self
            .node_mut(parent)
            .ok_or_else(|| format!("no node at {parent:?}"))?;
        let at = index
            .unwrap_or(into.children.len())
            .min(into.children.len());
        into.children.insert(at, node);
        let mut path = parent.to_vec();
        path.push(at);
        Ok(path)
    }

    /// Takes a node and its children out. The root stays.
    pub fn remove(&mut self, path: &[usize]) -> Result<Node, String> {
        let Some((&last, parent)) = path.split_last() else {
            return Err("the root cannot be removed".into());
        };
        let from = self
            .node_mut(parent)
            .ok_or_else(|| format!("no node at {path:?}"))?;
        if last >= from.children.len() {
            return Err(format!("no node at {path:?}"));
        }
        Ok(from.children.remove(last))
    }

    /// Moves a node (and its children) under another parent at `index`. Its new path.
    pub fn move_node(
        &mut self,
        path: &[usize],
        parent: &[usize],
        index: Option<usize>,
    ) -> Result<Vec<usize>, String> {
        if parent.starts_with(path) {
            return Err("a node cannot go inside itself".into());
        }
        self.node(parent)
            .ok_or_else(|| format!("no node at {parent:?}"))?;
        let node = self.remove(path)?;
        // Taking the node out shifts its later siblings, and the parent's path may run through
        // one of them.
        let mut parent = parent.to_vec();
        let depth = path.len() - 1;
        if parent.len() > depth && parent[..depth] == path[..depth] && parent[depth] > path[depth] {
            parent[depth] -= 1;
        }
        self.insert(&parent, index, node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(n: f64) -> UiValue {
        UiValue::Number(n)
    }

    #[test]
    fn anchors_place_stretch_and_pivot() {
        let area = [0.0, 0.0, 1280.0, 720.0];
        assert_eq!(place_anchored(&Slot::stretch(), area), area);
        // A 200-by-50 box centred on the screen.
        let centred = Slot::at([0.5, 0.5], [0.0, 0.0], [200.0, 50.0]);
        assert_eq!(place_anchored(&centred, area), [540.0, 335.0, 200.0, 50.0]);
        // 28 in from the top right.
        let corner = Slot::at([1.0, 0.0], [-28.0, 22.0], [36.0, 36.0]);
        assert_eq!(place_anchored(&corner, area), [1216.0, 22.0, 36.0, 36.0]);
        // Stretched across with 10 off each side.
        let bar = Slot {
            anchor: [0.0, 1.0, 1.0, 1.0],
            pivot: [0.5, 1.0],
            pos: [0.0, 0.0],
            size: [-20.0, 40.0],
            fill: 0.0,
        };
        assert_eq!(place_anchored(&bar, area), [10.0, 680.0, 1260.0, 40.0]);
    }

    #[test]
    fn dragging_an_anchor_keeps_the_node_where_it_is() {
        let area = [100.0, 50.0, 800.0, 600.0];
        let slot = Slot::at([0.0, 0.0], [30.0, 40.0], [120.0, 60.0]);
        let rect = place_anchored(&slot, area);
        for anchor in [
            [1.0, 1.0, 1.0, 1.0],
            [0.25, 0.0, 0.75, 1.0],
            [0.5, 0.5, 0.5, 0.5],
        ] {
            let moved = slot_for(rect, area, anchor, [0.5, 0.5], 0.0);
            let again = place_anchored(&moved, area);
            for (a, b) in again.iter().zip(rect) {
                assert!(
                    (a - b).abs() < 1e-3,
                    "{anchor:?}: {again:?} against {rect:?}"
                );
            }
        }
    }

    fn column(kids: Vec<Node>, spacing: f32, reverse: bool) -> UiLayout {
        let mut layout = UiLayout::empty();
        let mut stack = Node::new(Kind::VStack { spacing, reverse }, Slot::stretch());
        stack.padding = [10.0, 20.0, 10.0, 20.0];
        stack.children = kids;
        layout.root.children.push(stack);
        layout
    }

    fn sized(h: f32, fill: f32) -> Node {
        Node::new(
            Kind::Rect,
            Slot {
                size: [0.0, h],
                fill,
                ..Slot::default()
            },
        )
    }

    #[test]
    fn stacks_share_what_is_left_by_weight() {
        let layout = column(
            vec![sized(100.0, 0.0), sized(0.0, 1.0), sized(0.0, 3.0)],
            10.0,
            false,
        );
        let frame = Frame {
            screen: [400.0, 540.0],
            safe: [0.0; 4],
        };
        let placed = lay_out(&layout, &frame, &UiValues::new(), &Overrides::new());
        let rects: Vec<_> = placed.iter().map(|p| p.rect).collect();
        // 500 tall inside the padding, 100 fixed and 20 between: 380 shared 1 to 3.
        assert_eq!(rects[2], [10.0, 20.0, 380.0, 100.0]);
        assert_eq!(rects[3], [10.0, 130.0, 380.0, 95.0]);
        assert_eq!(rects[4], [10.0, 235.0, 380.0, 285.0]);
        let reversed = column(vec![sized(100.0, 0.0), sized(50.0, 0.0)], 10.0, true);
        let placed = lay_out(&reversed, &frame, &UiValues::new(), &Overrides::new());
        assert_eq!(placed[2].rect, [10.0, 420.0, 380.0, 100.0]);
        assert_eq!(placed[3].rect, [10.0, 360.0, 380.0, 50.0]);
    }

    #[test]
    fn values_show_hide_fade_and_repeat() {
        let mut layout = UiLayout::empty();
        let mut grid = Node::new(
            Kind::Grid {
                columns: 2,
                cell: [40.0, 30.0],
                spacing: [4.0, 2.0],
                reverse: false,
            },
            Slot::stretch(),
        );
        grid.repeat = "lives".into();
        grid.opacity = "fade".into();
        grid.children.push(Node::new(
            Kind::Rect,
            Slot::at([0.0, 0.0], [0.0, 0.0], [20.0, 20.0]),
        ));
        let mut hidden = Node::new(Kind::Rect, Slot::stretch());
        hidden.visible = "!alive".into();
        layout.root.children.extend([grid, hidden]);
        let mut values = UiValues::new();
        values.insert("lives".into(), number(3.0));
        values.insert("fade".into(), number(0.5));
        values.insert("alive".into(), UiValue::Bool(true));
        let frame = Frame {
            screen: [200.0, 100.0],
            safe: [0.0; 4],
        };
        let placed = lay_out(&layout, &frame, &values, &Overrides::new());
        let cells: Vec<_> = placed
            .iter()
            .filter(|p| p.node == 2)
            .map(|p| (p.copy, p.rect, p.opacity))
            .collect();
        assert_eq!(
            cells,
            [
                (0, [0.0, 0.0, 20.0, 20.0], 0.5),
                (1, [44.0, 0.0, 20.0, 20.0], 0.5),
                (2, [0.0, 32.0, 20.0, 20.0], 0.5)
            ]
        );
        assert!(placed.iter().all(|p| p.node != 3), "hidden while alive");
        values.insert("alive".into(), UiValue::Bool(false));
        let placed = lay_out(&layout, &frame, &values, &Overrides::new());
        assert!(placed.iter().any(|p| p.node == 3));
    }

    #[test]
    fn safe_zones_scroll_areas_and_size_boxes() {
        let mut layout = UiLayout::empty();
        let mut safe = Node::new(Kind::SafeZone, Slot::stretch());
        let mut boxed = Node::new(
            Kind::SizeBox {
                min: [0.0, 0.0],
                max: [300.0, 0.0],
                aspect: 2.0,
            },
            Slot::stretch(),
        );
        let mut scroll = Node::new(
            Kind::Scroll {
                value: "down".into(),
                spacing: 0.0,
            },
            Slot::stretch(),
        );
        for _ in 0..5 {
            scroll.children.push(sized(40.0, 0.0));
        }
        boxed.children.push(scroll);
        safe.children.push(boxed);
        layout.root.children.push(safe);
        let frame = Frame {
            screen: [1000.0, 500.0],
            safe: [50.0, 25.0, 50.0, 25.0],
        };
        let mut values = UiValues::new();
        values.insert("down".into(), number(1000.0));
        let placed = lay_out(&layout, &frame, &values, &Overrides::new());
        // The safe zone's 900 by 450, the box at most 300 wide and twice as wide as tall.
        assert_eq!(placed[2].rect, [50.0, 25.0, 300.0, 150.0]);
        // Five rows of 40 in 150: scrolled to the bottom, 50 up, and clipped to the box.
        assert_eq!(placed[4].rect, [50.0, -25.0, 300.0, 40.0]);
        assert_eq!(placed[4].clip, Some([50.0, 25.0, 300.0, 150.0]));
    }

    #[test]
    fn text_takes_values_with_widths_and_decimals() {
        let mut values = UiValues::new();
        values.insert("score".into(), number(120.0));
        values.insert("low".into(), number(-5.0));
        values.insert("hp".into(), number(0.456));
        values.insert("name".into(), UiValue::Text("Ada".into()));
        let f = |t| format_text(t, &values);
        assert_eq!(f("SCORE {score:05}"), "SCORE 00120");
        assert_eq!(f("{low:04}|{low:4}|{score}"), "-005|  -5|120");
        assert_eq!(f("{hp}|{hp:.1}|{hp:.0}|{score:.2}"), "0.46|0.5|0|120.00");
        assert_eq!(f("{{{name}} {missing}"), "{Ada} {missing}");
        assert_eq!(f("unclosed {name"), "unclosed {name");
    }

    #[test]
    fn tweens_ease_hold_and_states_return_to_rest() {
        let mut layout = UiLayout::template("menu").unwrap();
        layout.animations.insert(
            "in".into(),
            Animation {
                tracks: vec![Track {
                    node: "panel".into(),
                    property: Property::X,
                    from: -400.0,
                    to: 0.0,
                    delay: 0.5,
                    duration: 1.0,
                    ease: "QuadOut".into(),
                }],
                looping: false,
            },
        );
        layout.states.insert(
            "hidden".into(),
            vec![StateValue {
                node: "panel".into(),
                property: Property::Opacity,
                value: 0.0,
            }],
        );
        layout.states.insert("shown".into(), Vec::new());
        assert!(layout.problems().is_empty(), "{:?}", layout.problems());
        let mut animator = Animator::default();
        assert!(animator.play(&layout, "in"));
        animator.update(0.25);
        assert_eq!(animator.value("panel", Property::X), -400.0, "in its delay");
        animator.update(0.75);
        // Half way through a quadratic ease out: 0.75 of the way.
        assert_eq!(animator.value("panel", Property::X), -100.0);
        animator.update(1.0);
        assert!(!animator.playing("in"));
        assert_eq!(animator.overrides(), Overrides::new(), "ended at rest");
        assert!(animator.go_to(&layout, "hidden"));
        animator.update(1.0);
        assert_eq!(animator.value("panel", Property::Opacity), 0.0);
        assert!(animator.go_to(&layout, "shown"));
        animator.update(0.125);
        let half = animator.value("panel", Property::Opacity);
        assert!(half > 0.5 && half < 1.0, "{half}");
        animator.update(1.0);
        assert_eq!(animator.value("panel", Property::Opacity), 1.0);
    }

    #[test]
    fn nodes_are_added_moved_and_removed_by_path() {
        let mut layout = UiLayout::template("menu").unwrap();
        assert_eq!(layout.find("play"), Some(vec![0, 0, 1]));
        assert_eq!(layout.unique_id("play"), "play2");
        let path = layout
            .insert(&[], Some(0), Node::new(Kind::Spacer, Slot::default()))
            .unwrap();
        assert_eq!(path, [0]);
        assert_eq!(layout.find("play"), Some(vec![1, 0, 1]));
        // Out of the column to the root's end, past the panel it came from.
        let moved = layout.move_node(&[1, 0, 1], &[], None).unwrap();
        assert_eq!(moved, [2]);
        assert_eq!(layout.node(&moved).unwrap().id, "play");
        assert!(
            layout.move_node(&[1], &[1, 0], None).is_err(),
            "not inside itself"
        );
        assert_eq!(layout.remove(&[2]).unwrap().id, "play");
        assert!(layout.find("play").is_none());
        assert!(layout.remove(&[]).is_err());
    }

    /// What laying a layout out costs, for `docs/perf.md`: run with `--release --ignored`.
    #[test]
    #[ignore = "a measurement, in release"]
    fn what_laying_out_costs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for file in [
            "crates/ackee_script_host/tests/layouts/parity.ui.ron",
            "samples/blaster_assets/ui/hud.ui.ron",
        ] {
            let layout = UiLayout::load(&root.join(file)).unwrap();
            let frame = Frame::for_window(1920, 1080, 1.0);
            let mut animator = Animator::default();
            for name in layout.animations.keys() {
                animator.play(&layout, name);
            }
            animator.update(0.2);
            let overrides = animator.overrides();
            let runs = 20_000;
            let start = std::time::Instant::now();
            let mut placed = 0;
            for _ in 0..runs {
                placed += lay_out(&layout, &frame, &layout.preview, &overrides).len();
            }
            let each = start.elapsed().as_secs_f64() / f64::from(runs);
            println!(
                "{file}: {} nodes placed in {:.4} ms ({:.0} layouts a 60 fps frame's 16.7 ms)",
                placed / runs as usize,
                each * 1000.0,
                (1.0 / 60.0) / each
            );
        }
    }

    #[test]
    fn templates_round_trip_and_problems_are_named() {
        for name in UiLayout::TEMPLATES {
            let layout = UiLayout::template(name).unwrap();
            assert!(
                layout.problems().is_empty(),
                "{name}: {:?}",
                layout.problems()
            );
            let text = layout.to_ron();
            assert_eq!(UiLayout::parse(&text).unwrap(), layout, "{name}:\n{text}");
        }
        let mut layout = UiLayout::template("menu").unwrap();
        layout.root.children[0].id = "title".into();
        layout.root.children[0].style = "nope".into();
        let problems = layout.problems();
        assert!(
            problems.iter().any(|p| p.contains("`title` is used twice")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("style `nope`")),
            "{problems:?}"
        );
    }
}
