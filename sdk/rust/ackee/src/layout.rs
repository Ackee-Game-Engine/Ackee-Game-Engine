//! UI layouts (Phase 82): `*.ui.ron` files from the editor's UI designer, laid out each frame
//! and drawn as the widget kit's calls, so game UI stays immediate mode (ADR 0007).
//!
//! A layout is a tree of nodes, each placed in its parent by its anchors, pivot, position and
//! size, or by a stack, grid or scroll area; safe zones, size boxes, named styles and themes
//! say the rest. Values bind by name: the game sets them each frame ([`Ui::set`]), text reads
//! them as `{name}` (`{score:05}`, `{hp:.1}`), a node is shown while one is true (`visible`),
//! fades with one (`opacity`) or repeats its children a value's number of times (`repeat`), and
//! widgets read and write theirs (a toggle's bool, a slider's number). Buttons and changed
//! widgets fire their node's id ([`Ui::fired`]).
//!
//! ```no_run
//! # use ackee::prelude::*;
//! # use ackee::layout::Ui;
//! # fn hud(ctx: &mut Context<'_>, ui: &mut Ui, score: i32) {
//! ui.set("score", score);
//! ui.draw(ctx);
//! if ui.fired("pause") {
//!     // open the pause menu
//! }
//! # }
//! ```
//!
//! The C++ SDK has the same (`ackee/layout.hpp`), operation for operation, and the engine's
//! copy (`ackee_scene::ui_layout`) is the editor's: the three lay a layout out to the same bits
//! at every resolution and UI scale (the `layouts_lay_out_the_same` tests). With ABI 1.51 a
//! module reads its layout from the assets ([`Ui::load`]) and reloads it in place when the
//! editor's designer saves it ([`Ui::reload_if_changed`]); on an older host it holds the text
//! (`include_str!`) and parses it ([`Ui::parse`]). The engine draws the layouts it holds for
//! graphs with this very code over its own [`Canvas`] (ABI 1.51's `ui_layout_*` calls).
//!
//! [`Animator`] runs the layout's tweens and state transitions (82c) with [`crate::ease`]'s
//! curves, reached through [`TweenCurve`], and [`Screens`] is a stack of layouts (82d): input
//! goes to the top one, back closes it, a modal one dims those under it, and each can make an
//! input context active while it is open.

use std::collections::BTreeMap;
use std::fmt;

use crate::ease::Ease;
use crate::widgets::{Canvas, Theme, WidgetInput, Widgets};
use crate::{Align, Color, Context, Rect, Vec2};

/// A layout file that could not be read: where and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for LayoutError {}

/// A value the game binds by name.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    Bool(bool),
}

impl Value {
    /// A true bool, a number that is not zero, text that is not empty.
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

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Self::Number(v)
    }
}

impl From<f32> for Value {
    fn from(v: f32) -> Self {
        Self::Number(f64::from(v))
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Self::Number(f64::from(v))
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Self::Text(v.to_owned())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Self::Text(v)
    }
}

/// The values a layout reads, by name.
pub type Values = BTreeMap<String, Value>;

/// Where a node goes in its parent (see `ackee_scene::ui_layout::Slot`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Slot {
    pub anchor: [f32; 4],
    pub pivot: [f32; 2],
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub fill: f32,
}

/// What a node is.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Overlay,
    HStack {
        spacing: f32,
        reverse: bool,
    },
    VStack {
        spacing: f32,
        reverse: bool,
    },
    Grid {
        columns: u32,
        cell: [f32; 2],
        spacing: [f32; 2],
        reverse: bool,
    },
    Scroll {
        value: String,
        spacing: f32,
    },
    SafeZone,
    SizeBox {
        min: [f32; 2],
        max: [f32; 2],
        aspect: f32,
    },
    Spacer,
    Rect,
    Panel,
    Text {
        text: String,
        key: String,
    },
    Image {
        path: String,
    },
    Button {
        label: String,
    },
    Toggle {
        label: String,
        value: String,
    },
    Slider {
        label: String,
        value: String,
        text: String,
    },
    Cycle {
        label: String,
        value: String,
        options: Vec<String>,
    },
    List {
        items: Vec<String>,
        value: String,
    },
    Tabs {
        labels: Vec<String>,
        value: String,
    },
    TextField {
        label: String,
        value: String,
        max_chars: u32,
    },
}

/// One node, numbered depth first as the layout draws them.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub slot: Slot,
    pub style: String,
    pub visible: String,
    pub opacity: String,
    pub enabled: String,
    pub repeat: String,
    pub padding: [f32; 4],
    /// The children's numbers.
    pub children: Vec<usize>,
}

/// Where text sits in its node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// A style; each field left out comes from the base style, then the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Style {
    pub size: Option<f32>,
    pub color: Option<[f32; 4]>,
    pub fill: Option<[f32; 4]>,
    pub align: Option<TextAlign>,
    pub radius: Option<f32>,
}

/// A style with every field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedStyle {
    pub size: f32,
    pub color: [f32; 4],
    pub fill: [f32; 4],
    pub align: TextAlign,
    pub radius: f32,
}

impl Default for ResolvedStyle {
    fn default() -> Self {
        Self {
            size: 17.0,
            color: [1.0; 4],
            fill: [1.0; 4],
            align: TextAlign::Left,
            radius: 0.0,
        }
    }
}

/// A theme: styles over the base styles, and perhaps the kit's colours.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayoutTheme {
    pub kit: Option<Theme>,
    pub styles: BTreeMap<String, Style>,
}

/// A property a tween or a state moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Property {
    X,
    Y,
    Width,
    Height,
    Opacity,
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

    pub fn rest(self) -> f32 {
        match self {
            Self::Opacity | Self::Scale => 1.0,
            _ => 0.0,
        }
    }
}

/// One tweened property of an animation.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub node: String,
    pub property: Property,
    pub from: f32,
    pub to: f32,
    pub delay: f32,
    pub duration: f32,
    pub ease: Ease,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Animation {
    pub tracks: Vec<Track>,
    pub looping: bool,
}

/// A node's property in a state.
#[derive(Debug, Clone, PartialEq)]
pub struct StateValue {
    pub node: String,
    pub property: Property,
    pub value: f32,
}

/// How a layout behaves on [`Screens`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenOptions {
    pub input_context: String,
    pub modal: bool,
    pub back: bool,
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

/// A parsed layout file.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub kit: Option<Theme>,
    pub styles: BTreeMap<String, Style>,
    pub themes: BTreeMap<String, LayoutTheme>,
    pub animations: BTreeMap<String, Animation>,
    pub states: BTreeMap<String, Vec<StateValue>>,
    pub transition_duration: f32,
    pub transition_ease: Ease,
    pub screen: ScreenOptions,
    pub preview: Values,
    /// Every node, depth first; the root is the first.
    pub nodes: Vec<Node>,
}

/// The curve a tween eases by: behind this so Phase 81's authored curves can be one more kind
/// of it.
pub trait TweenCurve {
    fn sample(&self, t: f32) -> f32;
}

impl TweenCurve for Ease {
    fn sample(&self, t: f32) -> f32 {
        self.apply(t)
    }
}

/// The curves' names, in number order (the graph editor's names).
const EASE_NAMES: [&str; 21] = [
    "Linear",
    "QuadIn",
    "QuadOut",
    "QuadInOut",
    "CubicIn",
    "CubicOut",
    "CubicInOut",
    "QuartIn",
    "QuartOut",
    "QuartInOut",
    "QuintIn",
    "QuintOut",
    "QuintInOut",
    "Smoothstep",
    "Smootherstep",
    "BackIn",
    "BackOut",
    "BackInOut",
    "BounceIn",
    "BounceOut",
    "BounceInOut",
];

/// A curve by name: linear for an empty name, `None` for an unknown one.
pub fn ease_named(name: &str) -> Option<Ease> {
    if name.is_empty() {
        return Some(Ease::Linear);
    }
    EASE_NAMES
        .iter()
        .position(|n| *n == name)
        .map(|i| Ease::ALL[i])
}

// ---------------------------------------------------------------------------------------------
// Reading RON: the subset `ron` writes and people type.

#[derive(Debug, Clone, PartialEq)]
enum Ron {
    /// A number as written, parsed where its type is known.
    Num(String),
    Str(String),
    Bool(bool),
    Ident(String),
    /// `Name(...)`: an enum variant, `Some`, or a named struct.
    Named(String, Box<Ron>),
    Tuple(Vec<Ron>),
    Struct(Vec<(String, Ron)>),
    List(Vec<Ron>),
    Map(Vec<(Ron, Ron)>),
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn line(&self) -> usize {
        1 + self.text[..self.at.min(self.text.len())]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
    }

    fn fail<T>(&self, message: impl Into<String>) -> Result<T, LayoutError> {
        Err(LayoutError {
            line: self.line(),
            message: message.into(),
        })
    }

    fn skip(&mut self) {
        loop {
            while self.at < self.text.len() && self.text[self.at].is_ascii_whitespace() {
                self.at += 1;
            }
            if self.text[self.at..].starts_with(b"//") {
                while self.at < self.text.len() && self.text[self.at] != b'\n' {
                    self.at += 1;
                }
            } else if self.text[self.at..].starts_with(b"/*") {
                match self.text[self.at + 2..].windows(2).position(|w| w == b"*/") {
                    Some(end) => self.at += end + 4,
                    None => self.at = self.text.len(),
                }
            } else if self.text[self.at..].starts_with(b"#![") {
                // An extension attribute: ignored.
                while self.at < self.text.len() && self.text[self.at] != b']' {
                    self.at += 1;
                }
                self.at = (self.at + 1).min(self.text.len());
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip();
        self.text.get(self.at).copied()
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), LayoutError> {
        if self.eat(byte) {
            Ok(())
        } else {
            self.fail(format!("expected `{}`", byte as char))
        }
    }

    fn ident(&mut self) -> String {
        let start = self.at;
        while self.at < self.text.len()
            && (self.text[self.at].is_ascii_alphanumeric() || self.text[self.at] == b'_')
        {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.text[start..self.at]).into_owned()
    }

    fn string(&mut self) -> Result<String, LayoutError> {
        self.at += 1;
        let mut out = Vec::new();
        loop {
            let Some(&byte) = self.text.get(self.at) else {
                return self.fail("a string that does not end");
            };
            self.at += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(&escaped) = self.text.get(self.at) else {
                        return self.fail("a string that does not end");
                    };
                    self.at += 1;
                    match escaped {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'0' => out.push(0),
                        b'u' => {
                            if self.text.get(self.at) != Some(&b'{') {
                                return self.fail("a `\\u` escape without `{`");
                            }
                            let start = self.at + 1;
                            let Some(end) = self.text[start..].iter().position(|&b| b == b'}')
                            else {
                                return self.fail("a `\\u` escape without `}`");
                            };
                            let hex = String::from_utf8_lossy(&self.text[start..start + end]);
                            let Some(c) =
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            else {
                                return self.fail(format!("`\\u{{{hex}}}` is not a character"));
                            };
                            let mut buffer = [0; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
                            self.at = start + end + 1;
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        String::from_utf8(out).or_else(|_| self.fail("a string that is not UTF-8"))
    }

    fn value(&mut self) -> Result<Ron, LayoutError> {
        let Some(byte) = self.peek() else {
            return self.fail("the file ends where a value should be");
        };
        match byte {
            b'"' => self.string().map(Ron::Str),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                while !self.eat(b']') {
                    items.push(self.value()?);
                    if !self.eat(b',') {
                        self.expect(b']')?;
                        break;
                    }
                }
                Ok(Ron::List(items))
            }
            b'{' => {
                self.at += 1;
                let mut entries = Vec::new();
                while !self.eat(b'}') {
                    let key = self.value()?;
                    self.expect(b':')?;
                    entries.push((key, self.value()?));
                    if !self.eat(b',') {
                        self.expect(b'}')?;
                        break;
                    }
                }
                Ok(Ron::Map(entries))
            }
            b'(' => self.parens(),
            b'-' | b'+' | b'.' | b'0'..=b'9' => {
                let start = self.at;
                self.at += 1;
                while self.at < self.text.len()
                    && matches!(
                        self.text[self.at],
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'-' | b'+' | b'_'
                    )
                {
                    self.at += 1;
                }
                let raw: String = String::from_utf8_lossy(&self.text[start..self.at])
                    .chars()
                    .filter(|&c| c != '_')
                    .collect();
                Ok(Ron::Num(raw))
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let name = self.ident();
                match name.as_str() {
                    "true" => return Ok(Ron::Bool(true)),
                    "false" => return Ok(Ron::Bool(false)),
                    _ => {}
                }
                if self.peek() == Some(b'(') {
                    let body = self.parens()?;
                    Ok(Ron::Named(name, Box::new(body)))
                } else {
                    Ok(Ron::Ident(name))
                }
            }
            other => self.fail(format!("`{}` cannot start a value", other as char)),
        }
    }

    /// `( ... )`: a struct when it starts `name:`, otherwise a tuple.
    fn parens(&mut self) -> Result<Ron, LayoutError> {
        self.expect(b'(')?;
        let save = self.at;
        self.skip();
        let name = self.ident();
        let is_struct = !name.is_empty() && self.peek() == Some(b':');
        self.at = save;
        if is_struct {
            let mut fields = Vec::new();
            while !self.eat(b')') {
                self.skip();
                let key = self.ident();
                if key.is_empty() {
                    return self.fail("expected a field's name");
                }
                self.expect(b':')?;
                fields.push((key, self.value()?));
                if !self.eat(b',') {
                    self.expect(b')')?;
                    break;
                }
            }
            Ok(Ron::Struct(fields))
        } else {
            let mut items = Vec::new();
            while !self.eat(b')') {
                items.push(self.value()?);
                if !self.eat(b',') {
                    self.expect(b')')?;
                    break;
                }
            }
            Ok(Ron::Tuple(items))
        }
    }
}

fn bad<T>(what: &str) -> Result<T, LayoutError> {
    Err(LayoutError {
        line: 0,
        message: what.to_owned(),
    })
}

fn fields(v: &Ron) -> Result<&[(String, Ron)], LayoutError> {
    match v {
        Ron::Struct(f) => Ok(f),
        Ron::Named(_, body) => fields(body),
        Ron::Tuple(items) if items.is_empty() => Ok(&[]),
        _ => bad("expected a struct"),
    }
}

/// `Some(x)` or `x` is there; `None` is not.
fn unwrap_some(v: &Ron) -> Option<&Ron> {
    match v {
        Ron::Ident(name) if name == "None" => None,
        Ron::Named(name, body) if name == "Some" => match body.as_ref() {
            Ron::Tuple(items) if items.len() == 1 => Some(&items[0]),
            other => Some(other),
        },
        other => Some(other),
    }
}

fn get<'a>(f: &'a [(String, Ron)], key: &str) -> Option<&'a Ron> {
    f.iter()
        .find(|(k, _)| k == key)
        .and_then(|(_, v)| unwrap_some(v))
}

fn to_f32(v: &Ron) -> Result<f32, LayoutError> {
    match v {
        Ron::Num(raw) => raw
            .parse::<f32>()
            .or_else(|_| bad(&format!("`{raw}` is not a number"))),
        _ => bad("expected a number"),
    }
}

fn to_f64(v: &Ron) -> Result<f64, LayoutError> {
    match v {
        Ron::Num(raw) => raw
            .parse::<f64>()
            .or_else(|_| bad(&format!("`{raw}` is not a number"))),
        _ => bad("expected a number"),
    }
}

fn to_u32(v: &Ron) -> Result<u32, LayoutError> {
    match v {
        Ron::Num(raw) => raw
            .parse::<u32>()
            .or_else(|_| bad(&format!("`{raw}` is not a whole number"))),
        _ => bad("expected a whole number"),
    }
}

fn to_bool(v: &Ron) -> Result<bool, LayoutError> {
    match v {
        Ron::Bool(b) => Ok(*b),
        _ => bad("expected true or false"),
    }
}

fn to_string(v: &Ron) -> Result<String, LayoutError> {
    match v {
        Ron::Str(s) => Ok(s.clone()),
        _ => bad("expected a string"),
    }
}

fn items(v: &Ron) -> Result<&[Ron], LayoutError> {
    match v {
        Ron::Tuple(items) | Ron::List(items) => Ok(items),
        _ => bad("expected a list"),
    }
}

fn to_array<const N: usize>(v: &Ron) -> Result<[f32; N], LayoutError> {
    let items = items(v)?;
    if items.len() != N {
        return bad(&format!("expected {N} numbers"));
    }
    let mut out = [0.0; N];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = to_f32(item)?;
    }
    Ok(out)
}

fn strings(v: &Ron) -> Result<Vec<String>, LayoutError> {
    items(v)?.iter().map(to_string).collect()
}

fn f32_or(f: &[(String, Ron)], key: &str, default: f32) -> Result<f32, LayoutError> {
    get(f, key).map_or(Ok(default), to_f32)
}

fn bool_or(f: &[(String, Ron)], key: &str, default: bool) -> Result<bool, LayoutError> {
    get(f, key).map_or(Ok(default), to_bool)
}

fn string_or(f: &[(String, Ron)], key: &str) -> Result<String, LayoutError> {
    get(f, key).map_or(Ok(String::new()), to_string)
}

fn array_or<const N: usize>(f: &[(String, Ron)], key: &str) -> Result<[f32; N], LayoutError> {
    get(f, key).map_or(Ok([0.0; N]), to_array)
}

fn required<'a>(f: &'a [(String, Ron)], key: &str) -> Result<&'a Ron, LayoutError> {
    get(f, key).map_or_else(|| bad(&format!("`{key}` is missing")), Ok)
}

/// A struct's fields, by name.
type Fields = [(String, Ron)];

/// An enum's variant: its name and its fields.
fn variant(v: &Ron) -> Result<(&str, &Fields), LayoutError> {
    match v {
        Ron::Ident(name) => Ok((name, &[])),
        Ron::Named(name, body) => Ok((name, fields(body)?)),
        _ => bad("expected a kind"),
    }
}

fn map(v: Option<&Ron>) -> Result<Vec<(String, &Ron)>, LayoutError> {
    match v {
        None => Ok(Vec::new()),
        Some(Ron::Map(entries)) => entries
            .iter()
            .map(|(k, v)| Ok((to_string(k)?, v)))
            .collect(),
        Some(_) => bad("expected a map"),
    }
}

fn color(v: &Ron) -> Result<Color, LayoutError> {
    let [r, g, b, a] = to_array::<4>(v)?;
    Ok(Color::rgba(r, g, b, a))
}

fn kit_theme(v: &Ron) -> Result<Theme, LayoutError> {
    let f = fields(v)?;
    Ok(Theme {
        accent: color(required(f, "accent")?)?,
        text: color(required(f, "text")?)?,
        dim: color(required(f, "dim")?)?,
        panel: color(required(f, "panel")?)?,
        idle: color(required(f, "idle")?)?,
        lit: color(required(f, "lit")?)?,
        off: color(required(f, "off")?)?,
        well: color(required(f, "well")?)?,
        text_size: to_f32(required(f, "text_size")?)?,
        row: to_f32(required(f, "row")?)?,
    })
}

fn style(v: &Ron) -> Result<Style, LayoutError> {
    let f = fields(v)?;
    Ok(Style {
        size: get(f, "size").map(to_f32).transpose()?,
        color: get(f, "color").map(to_array::<4>).transpose()?,
        fill: get(f, "fill").map(to_array::<4>).transpose()?,
        align: get(f, "align")
            .map(|a| match variant(a)?.0 {
                "Left" => Ok(TextAlign::Left),
                "Center" => Ok(TextAlign::Center),
                "Right" => Ok(TextAlign::Right),
                other => bad(&format!("`{other}` is not an alignment")),
            })
            .transpose()?,
        radius: get(f, "radius").map(to_f32).transpose()?,
    })
}

fn styles(v: Option<&Ron>) -> Result<BTreeMap<String, Style>, LayoutError> {
    map(v)?
        .into_iter()
        .map(|(k, v)| Ok((k, style(v)?)))
        .collect()
}

fn property(v: &Ron) -> Result<Property, LayoutError> {
    Ok(match variant(v)?.0 {
        "X" => Property::X,
        "Y" => Property::Y,
        "Width" => Property::Width,
        "Height" => Property::Height,
        "Opacity" => Property::Opacity,
        "Scale" => Property::Scale,
        other => return bad(&format!("`{other}` is not a property")),
    })
}

fn ease(f: &[(String, Ron)]) -> Result<Ease, LayoutError> {
    let name = string_or(f, "ease")?;
    ease_named(&name).map_or_else(|| bad(&format!("`{name}` is not a curve")), Ok)
}

fn kind(v: &Ron) -> Result<Kind, LayoutError> {
    let (name, f) = variant(v)?;
    Ok(match name {
        "Overlay" => Kind::Overlay,
        "HStack" => Kind::HStack {
            spacing: f32_or(f, "spacing", 0.0)?,
            reverse: bool_or(f, "reverse", false)?,
        },
        "VStack" => Kind::VStack {
            spacing: f32_or(f, "spacing", 0.0)?,
            reverse: bool_or(f, "reverse", false)?,
        },
        "Grid" => Kind::Grid {
            columns: to_u32(required(f, "columns")?)?,
            cell: to_array(required(f, "cell")?)?,
            spacing: array_or(f, "spacing")?,
            reverse: bool_or(f, "reverse", false)?,
        },
        "Scroll" => Kind::Scroll {
            value: to_string(required(f, "value")?)?,
            spacing: f32_or(f, "spacing", 0.0)?,
        },
        "SafeZone" => Kind::SafeZone,
        "SizeBox" => Kind::SizeBox {
            min: array_or(f, "min")?,
            max: array_or(f, "max")?,
            aspect: f32_or(f, "aspect", 0.0)?,
        },
        "Spacer" => Kind::Spacer,
        "Rect" => Kind::Rect,
        "Panel" => Kind::Panel,
        "Text" => Kind::Text {
            text: string_or(f, "text")?,
            key: string_or(f, "key")?,
        },
        "Image" => Kind::Image {
            path: to_string(required(f, "path")?)?,
        },
        "Button" => Kind::Button {
            label: to_string(required(f, "label")?)?,
        },
        "Toggle" => Kind::Toggle {
            label: to_string(required(f, "label")?)?,
            value: to_string(required(f, "value")?)?,
        },
        "Slider" => Kind::Slider {
            label: to_string(required(f, "label")?)?,
            value: to_string(required(f, "value")?)?,
            text: string_or(f, "text")?,
        },
        "Cycle" => Kind::Cycle {
            label: to_string(required(f, "label")?)?,
            value: to_string(required(f, "value")?)?,
            options: strings(required(f, "options")?)?,
        },
        "List" => Kind::List {
            items: strings(required(f, "items")?)?,
            value: to_string(required(f, "value")?)?,
        },
        "Tabs" => Kind::Tabs {
            labels: strings(required(f, "labels")?)?,
            value: to_string(required(f, "value")?)?,
        },
        "TextField" => Kind::TextField {
            label: to_string(required(f, "label")?)?,
            value: to_string(required(f, "value")?)?,
            max_chars: get(f, "max_chars").map_or(Ok(32), to_u32)?,
        },
        other => return bad(&format!("`{other}` is not a kind of node")),
    })
}

fn node(v: &Ron, nodes: &mut Vec<Node>) -> Result<usize, LayoutError> {
    let f = fields(v)?;
    let slot = match get(f, "slot") {
        Some(s) => {
            let s = fields(s)?;
            Slot {
                anchor: array_or(s, "anchor")?,
                pivot: array_or(s, "pivot")?,
                pos: array_or(s, "pos")?,
                size: array_or(s, "size")?,
                fill: f32_or(s, "fill", 0.0)?,
            }
        }
        None => Slot::default(),
    };
    let index = nodes.len();
    nodes.push(Node {
        id: string_or(f, "id")?,
        kind: kind(required(f, "kind")?)?,
        slot,
        style: string_or(f, "style")?,
        visible: string_or(f, "visible")?,
        opacity: string_or(f, "opacity")?,
        enabled: string_or(f, "enabled")?,
        repeat: string_or(f, "repeat")?,
        padding: array_or(f, "padding")?,
        children: Vec::new(),
    });
    if let Some(children) = get(f, "children") {
        let mut numbers = Vec::new();
        for child in items(children)? {
            numbers.push(node(child, nodes)?);
        }
        nodes[index].children = numbers;
    }
    Ok(index)
}

fn value(v: &Ron) -> Result<Value, LayoutError> {
    let (name, body) = match v {
        Ron::Named(name, body) => (name.as_str(), body.as_ref()),
        _ => return bad("expected Number(..), Text(..) or Bool(..)"),
    };
    let inner = match body {
        Ron::Tuple(items) if items.len() == 1 => &items[0],
        _ => return bad("expected one value"),
    };
    Ok(match name {
        "Number" => Value::Number(to_f64(inner)?),
        "Text" => Value::Text(to_string(inner)?),
        "Bool" => Value::Bool(to_bool(inner)?),
        other => return bad(&format!("`{other}` is not a kind of value")),
    })
}

impl Layout {
    /// Reads a layout file's text (what the editor's designer writes).
    pub fn parse(text: &str) -> Result<Self, LayoutError> {
        let mut reader = Reader {
            text: text.as_bytes(),
            at: 0,
        };
        let top = reader.value()?;
        if reader.peek().is_some() {
            return reader.fail("more after the layout");
        }
        Self::decode(&top).map_err(|mut e| {
            if e.line == 0 {
                e.line = 1;
            }
            e
        })
    }

    fn decode(top: &Ron) -> Result<Self, LayoutError> {
        let f = fields(top)?;
        let mut themes = BTreeMap::new();
        for (name, theme) in map(get(f, "themes"))? {
            let t = fields(theme)?;
            themes.insert(
                name,
                LayoutTheme {
                    kit: get(t, "kit").map(kit_theme).transpose()?,
                    styles: styles(get(t, "styles"))?,
                },
            );
        }
        let mut animations = BTreeMap::new();
        for (name, animation) in map(get(f, "animations"))? {
            let a = fields(animation)?;
            let mut tracks = Vec::new();
            for track in items(required(a, "tracks")?)? {
                let t = fields(track)?;
                tracks.push(Track {
                    node: to_string(required(t, "node")?)?,
                    property: property(required(t, "property")?)?,
                    from: to_f32(required(t, "from")?)?,
                    to: to_f32(required(t, "to")?)?,
                    delay: f32_or(t, "delay", 0.0)?,
                    duration: to_f32(required(t, "duration")?)?,
                    ease: ease(t)?,
                });
            }
            animations.insert(
                name,
                Animation {
                    tracks,
                    looping: bool_or(a, "looping", false)?,
                },
            );
        }
        let mut states = BTreeMap::new();
        for (name, values) in map(get(f, "states"))? {
            let mut list = Vec::new();
            for set in items(values)? {
                let s = fields(set)?;
                list.push(StateValue {
                    node: to_string(required(s, "node")?)?,
                    property: property(required(s, "property")?)?,
                    value: to_f32(required(s, "value")?)?,
                });
            }
            states.insert(name, list);
        }
        let (transition_duration, transition_ease) = match get(f, "transition") {
            Some(t) => {
                let t = fields(t)?;
                let ease = match get(t, "ease") {
                    Some(_) => ease(t)?,
                    None => Ease::CubicOut,
                };
                (f32_or(t, "duration", 0.25)?, ease)
            }
            None => (0.25, Ease::CubicOut),
        };
        let screen = match get(f, "screen") {
            Some(s) => {
                let s = fields(s)?;
                let defaults = ScreenOptions::default();
                ScreenOptions {
                    input_context: string_or(s, "input_context")?,
                    modal: bool_or(s, "modal", false)?,
                    back: bool_or(s, "back", true)?,
                    dim: get(s, "dim").map_or(Ok(defaults.dim), to_array)?,
                }
            }
            None => ScreenOptions::default(),
        };
        let mut preview = Values::new();
        for (name, v) in map(get(f, "preview"))? {
            preview.insert(name, value(v)?);
        }
        let mut nodes = Vec::new();
        node(required(f, "root")?, &mut nodes)?;
        Ok(Self {
            kit: get(f, "kit").map(kit_theme).transpose()?,
            styles: styles(get(f, "styles"))?,
            themes,
            animations,
            states,
            transition_duration,
            transition_ease,
            screen,
            preview,
            nodes,
        })
    }

    /// The number of the node with this id.
    pub fn find(&self, id: &str) -> Option<usize> {
        if id.is_empty() {
            return None;
        }
        self.nodes.iter().position(|n| n.id == id)
    }

    /// A style under a theme: the theme's fields over the base style's over the defaults.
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
    pub fn kit_theme(&self, theme: &str) -> Theme {
        self.themes
            .get(theme)
            .and_then(|t| t.kit)
            .or(self.kit)
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------------------------
// Laying out: the engine's `lay_out`, operation for operation.

/// What a layout is laid out for: the screen in UI units and the safe area's insets.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Frame {
    pub screen: [f32; 2],
    pub safe: [f32; 4],
}

/// A node laid out: its number, the copy a repeat made, its rectangle, clip and opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub node: usize,
    pub copy: u32,
    pub rect: [f32; 4],
    pub clip: Option<[f32; 4]>,
    pub opacity: f32,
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

fn intersect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

fn repeat_count(value: Option<&Value>) -> u32 {
    let n = value.map_or(0.0, Value::number);
    if n.is_nan() || n < 1.0 {
        0
    } else if n > 1000.0 {
        1000
    } else {
        n as u32
    }
}

fn across(slot: &Slot, content: [f32; 4], axis: usize) -> (f32, f32) {
    let start = content[axis];
    let length = content[axis + 2];
    let size = slot.size[axis];
    if size > 0.0 {
        let room = length - size;
        let shift = room * slot.anchor[axis];
        (start + shift, size)
    } else {
        (start, length)
    }
}

fn stack(
    slots: &[Slot],
    content: [f32; 4],
    axis: usize,
    spacing: f32,
    reverse: bool,
) -> Vec<[f32; 4]> {
    let cross = 1 - axis;
    let mut fixed = 0.0;
    let mut weights = 0.0;
    for slot in slots {
        if slot.fill > 0.0 {
            weights += slot.fill;
        } else {
            fixed += slot.size[axis];
        }
    }
    if slots.len() > 1 {
        fixed += spacing * (slots.len() - 1) as f32;
    }
    let leftover = (content[axis + 2] - fixed).max(0.0);
    let mut cursor = if reverse {
        content[axis] + content[axis + 2]
    } else {
        content[axis]
    };
    let mut out = Vec::with_capacity(slots.len());
    for slot in slots {
        let length = if slot.fill > 0.0 {
            let share = leftover * slot.fill;
            share / weights
        } else {
            slot.size[axis]
        };
        let (cross_at, cross_size) = across(slot, content, cross);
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
        r[axis] = start + slot.pos[axis];
        r[cross] = cross_at + slot.pos[cross];
        r[axis + 2] = length;
        r[cross + 2] = cross_size;
        out.push(r);
    }
    out
}

struct Laying<'a> {
    layout: &'a Layout,
    frame: &'a Frame,
    values: &'a Values,
    animator: &'a Animator,
    out: Vec<Placed>,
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
        self.values.get(name).is_some_and(Value::truthy) == wanted
    }

    fn node(
        &mut self,
        index: usize,
        copy: u32,
        rect: [f32; 4],
        clip: Option<[f32; 4]>,
        opacity: f32,
    ) {
        let node = &self.layout.nodes[index];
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
        if !node.id.is_empty() {
            for property in Property::ALL {
                let value = self.animator.value(&node.id, property);
                if value == property.rest() {
                    continue;
                }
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
        let mut content = [
            rect[0] + node.padding[0],
            rect[1] + node.padding[1],
            rect[2] - node.padding[0] - node.padding[2],
            rect[3] - node.padding[1] - node.padding[3],
        ];
        if matches!(node.kind, Kind::SafeZone) {
            let safe = [
                self.frame.safe[0],
                self.frame.safe[1],
                self.frame.screen[0] - self.frame.safe[0] - self.frame.safe[2],
                self.frame.screen[1] - self.frame.safe[1] - self.frame.safe[3],
            ];
            content = intersect(content, safe);
        }
        let copies = if node.repeat.is_empty() {
            1
        } else {
            repeat_count(self.values.get(&node.repeat))
        };
        let mut kids: Vec<(usize, u32)> = Vec::new();
        for c in 0..copies {
            for &child in &node.children {
                if self.shown(&self.layout.nodes[child]) {
                    kids.push((child, if node.repeat.is_empty() { copy } else { c }));
                }
            }
        }
        let slots: Vec<Slot> = kids
            .iter()
            .map(|&(child, _)| self.layout.nodes[child].slot)
            .collect();
        match node.kind.clone() {
            Kind::HStack { spacing, reverse } => {
                let rects = stack(&slots, content, 0, spacing, reverse);
                for (&(child, c), r) in kids.iter().zip(rects) {
                    self.node(child, c, r, clip, opacity);
                }
            }
            Kind::VStack { spacing, reverse } => {
                let rects = stack(&slots, content, 1, spacing, reverse);
                for (&(child, c), r) in kids.iter().zip(rects) {
                    self.node(child, c, r, clip, opacity);
                }
            }
            Kind::Grid {
                columns,
                cell,
                spacing,
                reverse,
            } => {
                let columns = columns.max(1) as usize;
                let pitch_x = cell[0] + spacing[0];
                let pitch_y = cell[1] + spacing[1];
                for (i, (&(child, c), slot)) in kids.iter().zip(&slots).enumerate() {
                    let col = (i % columns) as f32;
                    let row = (i / columns) as f32;
                    let x = if reverse {
                        let right = content[0] + content[2];
                        let step = (col + 1.0) * pitch_x;
                        right - step
                    } else {
                        let step = col * pitch_x;
                        content[0] + step
                    };
                    let step_y = row * pitch_y;
                    let y = content[1] + step_y;
                    let r = place_anchored(slot, [x, y, cell[0], cell[1]]);
                    self.node(child, c, r, clip, opacity);
                }
            }
            Kind::Scroll { value, spacing } => {
                let mut total = 0.0;
                for slot in &slots {
                    total += slot.size[1];
                }
                if slots.len() > 1 {
                    total += spacing * (slots.len() - 1) as f32;
                }
                let most = (total - content[3]).max(0.0);
                let wanted = self.values.get(&value).map_or(0.0, |v| v.number() as f32);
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
                for (&(child, c), slot) in kids.iter().zip(&slots) {
                    let h = slot.size[1];
                    let (x, w) = across(slot, content, 0);
                    let r = [x + slot.pos[0], cursor + slot.pos[1], w, h];
                    cursor = cursor + h + spacing;
                    self.node(child, c, r, Some(inner), opacity);
                }
            }
            _ => {
                for (&(child, c), slot) in kids.iter().zip(&slots) {
                    let r = place_anchored(slot, content);
                    self.node(child, c, r, clip, opacity);
                }
            }
        }
    }
}

/// Lays a layout out: every node shown, in drawing order.
pub fn lay_out(
    layout: &Layout,
    frame: &Frame,
    values: &Values,
    animator: &Animator,
) -> Vec<Placed> {
    let mut laying = Laying {
        layout,
        frame,
        values,
        animator,
        out: Vec::new(),
    };
    if let Some(root) = layout.nodes.first()
        && laying.shown(root)
    {
        let rect = place_anchored(&root.slot, [0.0, 0.0, frame.screen[0], frame.screen[1]]);
        laying.node(0, 0, rect, None, 1.0);
    }
    laying.out
}

// ---------------------------------------------------------------------------------------------
// Text.

/// Text with `{name}` replaced by values: `{n:05}` pads with zeros, `{n:5}` with spaces,
/// `{n:.1}` gives one decimal; a whole number shows without decimals and any other with up to
/// two; `{{` is a brace; a name without a value stays as written.
pub fn format_text(template: &str, values: &Values) -> String {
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
pub fn format_value(value: &Value, spec: &str) -> String {
    match value {
        Value::Text(text) => text.clone(),
        Value::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
        Value::Number(n) => {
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
            pad(&format_number(*n, precision), width, zero)
        }
    }
}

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

// ---------------------------------------------------------------------------------------------
// Animation (82c).

#[derive(Debug, Clone, PartialEq)]
struct Channel {
    node: String,
    property: Property,
    from: f32,
    to: f32,
    delay: f32,
    duration: f32,
    ease: Ease,
    time: f32,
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

/// A layout's tweens and state transitions in progress.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Animator {
    channels: Vec<Channel>,
    held: BTreeMap<(String, Property), f32>,
    /// The state gone to last.
    pub state: String,
}

impl Animator {
    /// A property's value now: tweening, held where a tween left it, or at rest.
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

    /// Starts an animation from its beginning; false when there is none of that name.
    pub fn play(&mut self, layout: &Layout, name: &str) -> bool {
        let Some(animation) = layout.animations.get(name) else {
            return false;
        };
        self.stop(name);
        let length = animation.tracks.iter().fold(0.0, |end, track| {
            let finish = track.delay + track.duration;
            if finish > end { finish } else { end }
        });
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
                ease: track.ease,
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

    /// Tweens to a state by the layout's transition; false when there is no such state.
    pub fn go_to(&mut self, layout: &Layout, state: &str) -> bool {
        let Some(values) = layout.states.get(state) else {
            return false;
        };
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
                duration: layout.transition_duration,
                ease: layout.transition_ease,
                time: 0.0,
                animation: String::new(),
                looping: false,
                length: layout.transition_duration,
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
}

// ---------------------------------------------------------------------------------------------
// Drawing.

/// A layout with its values, theme, animations and widget state: what a game keeps between
/// frames and draws once a frame.
#[derive(Debug)]
pub struct Ui {
    pub layout: Layout,
    pub values: Values,
    /// The theme in force; the base styles for an empty or unknown name.
    pub theme: String,
    pub animator: Animator,
    pub widgets: Widgets,
    /// The safe area's insets in UI units: left, top, right, bottom.
    pub safe: [f32; 4],
    /// The asset the layout was loaded from ([`Ui::load`]), empty for one parsed from text.
    pub path: String,
    /// The asset's generation when it was read (ABI 1.51's `asset_generation`), 0 for none.
    pub generation: u64,
    fired: Vec<String>,
    /// Each list's top row, by node.
    firsts: BTreeMap<usize, usize>,
}

impl Ui {
    pub fn new(layout: Layout) -> Self {
        let mut widgets = Widgets::default();
        widgets.theme = layout.kit_theme("");
        Self {
            layout,
            values: Values::new(),
            theme: String::new(),
            animator: Animator::default(),
            widgets,
            safe: [0.0; 4],
            path: String::new(),
            generation: 0,
            fired: Vec::new(),
            firsts: BTreeMap::new(),
        }
    }

    /// Reads a layout's text.
    pub fn parse(text: &str) -> Result<Self, LayoutError> {
        Layout::parse(text).map(Self::new)
    }

    /// Reads the layout at `path` in the assets (ABI 1.51's [`Context::read_asset_text`]),
    /// remembering where it came from for [`Ui::reload_if_changed`]. An error at line 0 for a
    /// file that is not there or not UTF-8, and on an older host.
    pub fn load(ctx: &Context<'_>, path: &str) -> Result<Self, LayoutError> {
        let generation = ctx.asset_generation(path).unwrap_or(0);
        Self::load_with(path, generation, ctx.read_asset_text(path))
    }

    /// As [`Ui::load`], for a host that read the asset itself: its `generation` and its `text`
    /// (`None` when it did not read).
    pub fn load_with(
        path: &str,
        generation: u64,
        text: Option<String>,
    ) -> Result<Self, LayoutError> {
        let Some(text) = text else {
            return Err(LayoutError {
                line: 0,
                message: format!("`{path}` is not in the assets, or is not UTF-8 text"),
            });
        };
        let mut ui = Self::parse(&text)?;
        ui.path = path.to_owned();
        ui.generation = generation;
        Ok(ui)
    }

    /// Reads the layout's file again when it has changed since it was read (its asset's
    /// generation moved: the editor's designer saved it), keeping the values, the theme, the
    /// animations and the widgets' focus. True when it reloaded; false when nothing changed, for
    /// a layout not loaded from the assets, and on an older host. A file that no longer reads
    /// as a layout is not taken (the layout drawn stays) until it changes again.
    pub fn reload_if_changed(&mut self, ctx: &Context<'_>) -> bool {
        if self.path.is_empty() {
            return false;
        }
        let generation = ctx.asset_generation(&self.path).unwrap_or(0);
        let path = self.path.clone();
        self.reload_with(generation, || ctx.read_asset_text(&path))
    }

    /// As [`Ui::reload_if_changed`], for a host: the asset's `generation` now, and how to read
    /// its text.
    pub fn reload_with(&mut self, generation: u64, read: impl FnOnce() -> Option<String>) -> bool {
        if generation == 0 || generation == self.generation {
            return false;
        }
        self.generation = generation;
        let Some(Ok(layout)) = read().map(|text| Layout::parse(&text)) else {
            return false;
        };
        self.layout = layout;
        self.widgets.theme = self.layout.kit_theme(&self.theme);
        self.firsts.clear();
        true
    }

    /// Sets a value the layout reads.
    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        self.values.insert(name.to_owned(), value.into());
    }

    pub fn number(&self, name: &str) -> f64 {
        self.values.get(name).map_or(0.0, Value::number)
    }

    pub fn flag(&self, name: &str) -> bool {
        self.values.get(name).is_some_and(Value::truthy)
    }

    pub fn text(&self, name: &str) -> &str {
        match self.values.get(name) {
            Some(Value::Text(t)) => t,
            _ => "",
        }
    }

    /// Starts an animation; false when the layout has none of that name.
    pub fn play(&mut self, name: &str) -> bool {
        self.animator.play(&self.layout, name)
    }

    /// Tweens to a state; false when the layout has none of that name.
    pub fn go_to(&mut self, state: &str) -> bool {
        self.animator.go_to(&self.layout, state)
    }

    /// Moves the animations on.
    pub fn update(&mut self, dt: f32) {
        self.animator.update(dt);
    }

    /// Where every node is on a screen of this size.
    pub fn lay_out(&self, screen: Vec2) -> Vec<Placed> {
        let frame = Frame {
            screen: [screen.x, screen.y],
            safe: self.safe,
        };
        lay_out(&self.layout, &frame, &self.values, &self.animator)
    }

    /// Whether the node with this id was used this frame: a button pressed, a widget changed.
    pub fn fired(&self, id: &str) -> bool {
        self.fired.iter().any(|f| f == id)
    }

    /// Every id fired this frame, in drawing order.
    pub fn events(&self) -> &[String] {
        &self.fired
    }

    /// Lays the layout out on the screen and draws it with the engine's input. Returns whether
    /// the player asked to go back.
    pub fn draw(&mut self, ctx: &mut impl Canvas) -> bool {
        let typing = self.widgets.typing();
        ctx.set_text_capture(typing);
        let input = WidgetInput::read_from(ctx, typing);
        self.draw_with(ctx, input)
    }

    /// Lays the layout out and draws it without taking input: a HUD, which has no widget to use.
    pub fn show(&mut self, ctx: &mut impl Canvas) {
        self.draw_with(ctx, WidgetInput::default());
    }

    /// As [`Ui::draw`], with this input.
    pub fn draw_with(&mut self, ctx: &mut impl Canvas, input: WidgetInput) -> bool {
        let screen = ctx.ui_screen_size();
        let placed = self.lay_out(screen);
        self.widgets.theme = self.layout.kit_theme(&self.theme);
        self.fired.clear();
        let mouse = input.mouse;
        let wheel = input.wheel;
        let back = self.widgets.begin_with(input, false);
        let mut clip: Option<[f32; 4]> = None;
        for p in placed {
            if p.clip != clip {
                clip = p.clip;
                ctx.ui_set_clip(clip.map(|c| Rect::new(c[0], c[1], c[2], c[3])));
            }
            if self.draw_node(ctx, &p, mouse, wheel) {
                // A list clips itself and stops clipping after.
                clip = None;
            }
        }
        if clip.is_some() {
            ctx.ui_set_clip(None);
        }
        back
    }

    fn color(c: [f32; 4], opacity: f32) -> Color {
        Color::rgba(c[0], c[1], c[2], c[3] * opacity)
    }

    /// Draws one node; true when it changed the clip.
    fn draw_node(
        &mut self,
        ctx: &mut impl Canvas,
        p: &Placed,
        mouse: Option<Vec2>,
        wheel: f32,
    ) -> bool {
        let node = &self.layout.nodes[p.node];
        let rect = Rect::new(p.rect[0], p.rect[1], p.rect[2], p.rect[3]);
        let style = self.layout.style(&node.style, &self.theme);
        let enabled =
            node.enabled.is_empty() || self.values.get(&node.enabled).is_some_and(Value::truthy);
        let id = node.id.clone();
        let mut fire = false;
        let mut clipped = false;
        match node.kind.clone() {
            Kind::Rect => {
                let fill = Self::color(style.fill, p.opacity);
                if style.radius > 0.0 {
                    ctx.ui_rounded_rect(rect, style.radius, fill);
                } else {
                    ctx.ui_rect(rect, fill);
                }
            }
            Kind::Panel => self.widgets.panel(ctx, rect),
            Kind::Text { text, key } => {
                let shown = if key.is_empty() {
                    format_text(&text, &self.values)
                } else {
                    ctx.text(&key, &[])
                };
                let (x, align) = match style.align {
                    TextAlign::Left => (rect.x, Align::Left),
                    TextAlign::Center => {
                        let half = rect.width * 0.5;
                        (rect.x + half, Align::Center)
                    }
                    TextAlign::Right => (rect.x + rect.width, Align::Right),
                };
                ctx.ui_text(
                    Vec2::new(x, rect.y),
                    style.size,
                    &shown,
                    Self::color(style.color, p.opacity),
                    align,
                );
            }
            Kind::Image { path } => {
                ctx.ui_image(rect, &path, Self::color(style.color, p.opacity));
            }
            Kind::Scroll { value, .. } => {
                let inside = mouse.is_some_and(|m| {
                    m.x >= rect.x
                        && m.x < rect.x + rect.width
                        && m.y >= rect.y
                        && m.y < rect.y + rect.height
                });
                if inside && wheel != 0.0 {
                    let now = self.number(&value) - f64::from(wheel) * 40.0;
                    self.set(&value, if now > 0.0 { now } else { 0.0 });
                }
            }
            Kind::Button { label } => {
                let label = format_text(&label, &self.values);
                fire = self.widgets.button(ctx, rect, &label, enabled);
            }
            Kind::Toggle { label, value } => {
                let label = format_text(&label, &self.values);
                let on = self.flag(&value);
                if let Some(now) = self.widgets.toggle(ctx, rect, &label, on) {
                    self.set(&value, now);
                    fire = true;
                }
            }
            Kind::Slider { label, value, text } => {
                let label = format_text(&label, &self.values);
                let shown = format_text(&text, &self.values);
                let at = self.number(&value) as f32;
                if let Some(now) = self.widgets.slider(ctx, rect, &label, at, &shown) {
                    self.set(&value, now);
                    fire = true;
                }
            }
            Kind::Cycle {
                label,
                value,
                options,
            } => {
                let label = format_text(&label, &self.values);
                let count = options.len().max(1) as i64;
                let at = (self.number(&value) as i64).rem_euclid(count);
                let shown = options.get(at as usize).cloned().unwrap_or_default();
                let step = self.widgets.cycle(ctx, rect, &label, &shown, enabled);
                if step != 0 {
                    let now = (at + i64::from(step)).rem_euclid(count);
                    self.set(&value, now as f64);
                    fire = true;
                }
            }
            Kind::List { items, value } => {
                let rows: Vec<&str> = items.iter().map(String::as_str).collect();
                let selected = self.number(&value).max(0.0) as usize;
                let first = self.firsts.entry(p.node).or_default();
                if let Some(now) = self.widgets.list(ctx, rect, &rows, selected, first) {
                    self.set(&value, now as f64);
                    fire = true;
                }
                clipped = true;
            }
            Kind::Tabs { labels, value } => {
                let tabs: Vec<&str> = labels.iter().map(String::as_str).collect();
                let selected = self.number(&value).max(0.0) as usize;
                if let Some(now) = self.widgets.tabs(ctx, rect, &tabs, selected) {
                    self.set(&value, now as f64);
                    fire = true;
                }
            }
            Kind::TextField {
                label,
                value,
                max_chars,
            } => {
                let label = format_text(&label, &self.values);
                let mut text = self.text(&value).to_owned();
                if self
                    .widgets
                    .text_field(ctx, rect, &label, &mut text, max_chars as usize)
                {
                    self.set(&value, text);
                    fire = true;
                }
            }
            Kind::Overlay
            | Kind::HStack { .. }
            | Kind::VStack { .. }
            | Kind::Grid { .. }
            | Kind::SafeZone
            | Kind::SizeBox { .. }
            | Kind::Spacer => {}
        }
        if fire && !id.is_empty() {
            self.fired.push(id);
        }
        clipped
    }
}

// ---------------------------------------------------------------------------------------------
// Screens (82d).

/// A layout on a stack of screens.
#[derive(Debug)]
pub struct Screen {
    pub name: String,
    pub ui: Ui,
}

/// A stack of screens: the top one takes the input, back closes it (unless its layout says
/// otherwise), a modal one dims the screens under it, and each makes its layout's input
/// context (Phase 54d) active while it is open.
#[derive(Debug, Default)]
pub struct Screens {
    stack: Vec<Screen>,
}

impl Screens {
    /// Opens a screen on top, making its input context active.
    pub fn push(&mut self, ctx: &mut impl Canvas, name: &str, ui: Ui) {
        let context = ui.layout.screen.input_context.clone();
        if !context.is_empty() {
            ctx.push_input_context(&context);
        }
        self.stack.push(Screen {
            name: name.to_owned(),
            ui,
        });
    }

    /// Closes the top screen, making its input context inactive.
    pub fn pop(&mut self, ctx: &mut impl Canvas) -> Option<Screen> {
        let screen = self.stack.pop()?;
        let context = &screen.ui.layout.screen.input_context;
        if !context.is_empty() {
            ctx.pop_input_context(context);
        }
        Some(screen)
    }

    pub fn top(&self) -> Option<&Screen> {
        self.stack.last()
    }

    pub fn top_mut(&mut self) -> Option<&mut Screen> {
        self.stack.last_mut()
    }

    /// The open screen of this name.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Screen> {
        self.stack.iter_mut().find(|s| s.name == name)
    }

    pub fn len(&self) -> usize {
        self.stack.len()
    }

    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// The screens' names, bottom first.
    pub fn names(&self) -> Vec<&str> {
        self.stack.iter().map(|s| s.name.as_str()).collect()
    }

    /// Draws every screen, bottom first, with the engine's input for the top one. Returns the
    /// name of a screen back closed.
    pub fn draw(&mut self, ctx: &mut impl Canvas) -> Option<String> {
        let typing = self.top().is_some_and(|s| s.ui.widgets.typing());
        ctx.set_text_capture(typing);
        let input = WidgetInput::read_from(ctx, typing);
        self.draw_with(ctx, input)
    }

    /// As [`Screens::draw`], with this input for the top screen.
    pub fn draw_with(&mut self, ctx: &mut impl Canvas, input: WidgetInput) -> Option<String> {
        let back = draw_stack(ctx, self.stack.iter_mut().map(|s| &mut s.ui), input);
        if back {
            return self.pop(ctx).map(|s| s.name);
        }
        None
    }
}

/// Draws a stack of screens' layouts, bottom first, as [`Screens::draw_with`] does: `input` for
/// the top one only, a modal top screen dimming those under it. Returns whether back should
/// close the top screen (it was pressed and its layout allows it); closing it is the caller's.
/// The engine draws the stack it holds for graphs with this (ABI 1.51's `ui_screens_draw`).
pub fn draw_stack<'u>(
    ctx: &mut impl Canvas,
    uis: impl ExactSizeIterator<Item = &'u mut Ui>,
    input: WidgetInput,
) -> bool {
    let count = uis.len();
    let mut input = Some(input);
    let mut back = false;
    for (i, ui) in uis.enumerate() {
        let top = i + 1 == count;
        if top && ui.layout.screen.modal {
            let size = ctx.ui_screen_size();
            let dim = ui.layout.screen.dim;
            ctx.ui_rect(
                Rect::new(0.0, 0.0, size.x, size.y),
                Color::rgba(dim[0], dim[1], dim[2], dim[3]),
            );
        }
        let given = if top {
            input.take().unwrap_or_default()
        } else {
            WidgetInput::default()
        };
        let pressed = ui.draw_with(ctx, given);
        if top {
            back = pressed && ui.layout.screen.back;
        }
    }
    back
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: &str = r#"
// A comment, and a struct name, as people write them.
UiLayout(
    styles: { "title": (size: Some(48.0), align: Some(Center)) },
    animations: {
        "in": (tracks: [(node: "panel", property: X, from: -400.0, to: 0.0, duration: 1.0, ease: "QuadOut")]),
    },
    preview: { "score": Number(120.0), "name": Text("Ada \"A\" \u{e9}") },
    root: (
        kind: Overlay,
        slot: (anchor: (0.0, 0.0, 1.0, 1.0)),
        children: [
            (
                id: "panel",
                kind: VStack(spacing: 12.0),
                slot: (anchor: (0.5, 0.5, 0.5, 0.5), pivot: (0.5, 0.5), size: (420.0, 360.0)),
                padding: (24.0, 24.0, 24.0, 24.0),
                children: [
                    (id: "title", kind: Text(text: "SCORE {score:05}"), slot: (size: (0.0, 64.0)), style: "title"),
                    (id: "play", kind: Button(label: "Play"), slot: (size: (0.0, 48.0))),
                ],
            ),
        ],
    ),
)
"#;

    #[test]
    fn a_layout_reads_and_lays_out() {
        let layout = Layout::parse(MENU).unwrap();
        assert_eq!(layout.nodes.len(), 4);
        assert_eq!(layout.find("play"), Some(3));
        assert_eq!(
            layout.preview.get("name"),
            Some(&Value::Text("Ada \"A\" \u{e9}".into()))
        );
        assert_eq!(layout.style("title", "").size, 48.0);
        assert_eq!(layout.style("title", "").align, TextAlign::Center);
        let frame = Frame {
            screen: [1280.0, 720.0],
            safe: [0.0; 4],
        };
        let placed = lay_out(&layout, &frame, &layout.preview, &Animator::default());
        assert_eq!(placed[1].rect, [430.0, 180.0, 420.0, 360.0]);
        assert_eq!(placed[2].rect, [454.0, 204.0, 372.0, 64.0]);
        assert_eq!(placed[3].rect, [454.0, 280.0, 372.0, 48.0]);
        assert_eq!(
            format_text("SCORE {score:05}", &layout.preview),
            "SCORE 00120"
        );
        let mut animator = Animator::default();
        assert!(animator.play(&layout, "in"));
        animator.update(0.5);
        let moved = lay_out(&layout, &frame, &layout.preview, &animator);
        assert_eq!(moved[1].rect[0], 430.0 - 100.0);
    }

    #[test]
    fn errors_say_where() {
        let error =
            Layout::parse("(root: (kind: Overlay,\n children: [ (kind: Nope) ]))").unwrap_err();
        assert!(error.message.contains("`Nope`"), "{error}");
        let error =
            Layout::parse("(root: (kind: Overlay,\n  slot: (anchor: (0.0, 1.0)\n").unwrap_err();
        assert!(error.line >= 2, "{error}");
    }
}
