//! The UI designer (Phase 82b): a `*.ui.ron` layout open for editing, and how it is previewed.
//!
//! The designer lays the layout out with the engine's copy of the layout code
//! (`ackee_scene::ui_layout`), which lays it out to the same bits as both SDKs, so what it shows
//! at a resolution, aspect ratio and UI scale is what the game draws there. It previews in the
//! pseudo-locale (Phase 70f), every text accented and 40% longer, and says which texts no
//! longer fit; it previews gamepad navigation, the focus stepping through the widgets in the
//! order the widget kit visits them; and it scrubs an animation or shows a state.
//!
//! Every change goes through [`UiDesigner::edit`], which keeps an undo history. Dragging a node
//! moves its slot's position, dragging its corner its size, and dragging an anchor changes the
//! anchors without moving the node ([`ackee_scene::ui_layout::slot_for`]). The egui panel is
//! `ackee_editor`'s; this is the part that is tested.

use std::path::{Path, PathBuf};

use ackee_scene::strings::pseudo_localize;
use ackee_scene::ui::text_width;
use ackee_scene::ui_layout::{
    Animator, Frame, Kind, LAYOUT_SUFFIX, Node, Placed, Slot, UiLayout, UiValue, UiValues,
    content_rect, lay_out, place_anchored, slot_for,
};

/// The preview's window sizes: name, width and height in pixels.
pub const RESOLUTIONS: [(&str, u32, u32); 8] = [
    ("1280×720 (16:9)", 1280, 720),
    ("1920×1080 (16:9)", 1920, 1080),
    ("3840×2160 (16:9, 4K)", 3840, 2160),
    ("1280×800 (16:10, handheld)", 1280, 800),
    ("2560×1080 (21:9)", 2560, 1080),
    ("3440×1440 (21:9)", 3440, 1440),
    ("1024×768 (4:3)", 1024, 768),
    ("1080×2340 (phone, portrait)", 1080, 2340),
];

/// How the layout is previewed.
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// Which of [`RESOLUTIONS`].
    pub resolution: usize,
    /// Phase 59e's UI scale.
    pub ui_scale: f32,
    /// Text as the pseudo-locale shows it.
    pub pseudo_locale: bool,
    /// The safe area's inset from each edge, as a fraction of the screen (a TV's title-safe
    /// area is 5%).
    pub safe_area: f32,
    /// The theme in force; the base styles when empty.
    pub theme: String,
    /// An animation scrubbed to `seconds`, or none.
    pub animation: String,
    pub seconds: f32,
    /// A state shown, or none.
    pub state: String,
    /// Gamepad navigation: the focused widget's place in [`UiDesigner::focus_order`].
    pub focus: Option<usize>,
}

impl Default for Preview {
    fn default() -> Self {
        Self {
            resolution: 0,
            ui_scale: 1.0,
            pseudo_locale: false,
            safe_area: 0.0,
            theme: String::new(),
            animation: String::new(),
            seconds: 0.0,
            state: String::new(),
            focus: None,
        }
    }
}

/// A text that does not fit its node: which node, how wide it is, and how wide the node is.
#[derive(Debug, Clone, PartialEq)]
pub struct Overflow {
    pub path: Vec<usize>,
    pub text: String,
    pub width: f32,
    pub room: f32,
}

/// A layout being edited.
#[derive(Debug, Clone)]
pub struct UiDesigner {
    /// The file, relative to the asset directory.
    pub path: String,
    pub layout: UiLayout,
    /// The selected node's path.
    pub selected: Option<Vec<usize>>,
    pub preview: Preview,
    /// Changed since it was opened or saved.
    pub dirty: bool,
    undo: Vec<UiLayout>,
    redo: Vec<UiLayout>,
}

/// How far back undo goes.
const UNDO_DEPTH: usize = 200;

fn layout_path(asset_root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = relative.trim().replace('\\', "/");
    if !relative.ends_with(LAYOUT_SUFFIX) {
        return Err(format!("`{relative}` is not a {LAYOUT_SUFFIX} file"));
    }
    if relative.starts_with('/')
        || relative.split('/').any(|part| part == "..")
        || relative.contains(':')
    {
        return Err(format!("`{relative}` is not inside the asset directory"));
    }
    Ok(asset_root.join(relative))
}

/// Every layout under the asset directory, relative to it with forward slashes, sorted.
pub fn layouts_in(asset_root: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "saves" && !name.starts_with('.') {
                    walk(&path, root, out);
                }
            } else if name.ends_with(LAYOUT_SUFFIX)
                && let Ok(relative) = path.strip_prefix(root)
            {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(asset_root, asset_root, &mut out);
    out.sort();
    out
}

impl UiDesigner {
    /// Opens a layout under the asset directory.
    pub fn open(asset_root: &Path, relative: &str) -> Result<Self, String> {
        let layout = UiLayout::load(&layout_path(asset_root, relative)?)?;
        Ok(Self::with(relative, layout))
    }

    /// Starts a layout from a template ([`UiLayout::TEMPLATES`]); it is written by
    /// [`UiDesigner::save`]. Refuses a file that is already there.
    pub fn create(asset_root: &Path, relative: &str, template: &str) -> Result<Self, String> {
        let path = layout_path(asset_root, relative)?;
        if path.exists() {
            return Err(format!("`{relative}` is already there"));
        }
        let layout = UiLayout::template(template).ok_or_else(|| {
            format!(
                "`{template}` is not a template (there are {})",
                UiLayout::TEMPLATES.join(", ")
            )
        })?;
        let mut designer = Self::with(relative, layout);
        designer.dirty = true;
        Ok(designer)
    }

    fn with(relative: &str, layout: UiLayout) -> Self {
        Self {
            path: relative.trim().replace('\\', "/"),
            layout,
            selected: None,
            preview: Preview::default(),
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Writes the layout, if it has no problems.
    pub fn save(&mut self, asset_root: &Path) -> Result<(), String> {
        self.layout.save(&layout_path(asset_root, &self.path)?)?;
        self.dirty = false;
        Ok(())
    }

    /// Makes a change, which undo can take back. Nothing is kept when nothing changed.
    pub fn edit(&mut self, change: impl FnOnce(&mut UiLayout)) {
        let before = self.layout.clone();
        change(&mut self.layout);
        if self.layout != before {
            self.undo.push(before);
            if self.undo.len() > UNDO_DEPTH {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.dirty = true;
            if let Some(path) = &self.selected
                && self.layout.node(path).is_none()
            {
                self.selected = None;
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(layout) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.layout, layout));
        self.dirty = true;
        self.selected = self
            .selected
            .take()
            .filter(|p| self.layout.node(p).is_some());
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(layout) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.layout, layout));
        self.dirty = true;
        self.selected = self
            .selected
            .take()
            .filter(|p| self.layout.node(p).is_some());
        true
    }

    /// The preview's screen in UI units, with its safe area.
    pub fn frame(&self) -> Frame {
        let (_, width, height) = RESOLUTIONS[self.preview.resolution.min(RESOLUTIONS.len() - 1)];
        let mut frame = Frame::for_window(width, height, self.preview.ui_scale);
        let inset = self.preview.safe_area.clamp(0.0, 0.25);
        frame.safe = [
            frame.screen[0] * inset,
            frame.screen[1] * inset,
            frame.screen[0] * inset,
            frame.screen[1] * inset,
        ];
        frame
    }

    /// The layout as the preview shows it: its texts in the pseudo-locale when that is on.
    pub fn shown_layout(&self) -> UiLayout {
        let mut layout = self.layout.clone();
        if self.preview.pseudo_locale {
            fn walk(node: &mut Node) {
                if let Some(text) = node.kind.text_mut() {
                    *text = pseudo_localize(text);
                }
                match &mut node.kind {
                    Kind::Cycle { options, .. } => {
                        for option in options {
                            *option = pseudo_localize(option);
                        }
                    }
                    Kind::List { items: labels, .. } | Kind::Tabs { labels, .. } => {
                        for label in labels {
                            *label = pseudo_localize(label);
                        }
                    }
                    _ => {}
                }
                node.children.iter_mut().for_each(walk);
            }
            walk(&mut layout.root);
        }
        layout
    }

    /// The values the preview lays out with: the layout's preview values, text ones in the
    /// pseudo-locale when that is on.
    pub fn values(&self) -> UiValues {
        let mut values = self.layout.preview.clone();
        if self.preview.pseudo_locale {
            for value in values.values_mut() {
                if let UiValue::Text(text) = value {
                    *text = pseudo_localize(text);
                }
            }
        }
        values
    }

    /// The animations as the preview has them: the state shown, then the animation scrubbed.
    pub fn animator(&self) -> Animator {
        let mut animator = Animator::default();
        if !self.preview.state.is_empty() && animator.go_to(&self.layout, &self.preview.state) {
            // Straight to the state, without its transition.
            animator.update(self.layout.transition.duration.max(0.0) + 1.0);
        }
        if !self.preview.animation.is_empty()
            && animator.play(&self.layout, &self.preview.animation)
        {
            let mut left = self.preview.seconds.max(0.0);
            while left > 0.0 {
                let step = left.min(1.0 / 60.0);
                animator.update(step);
                left -= step;
            }
        }
        animator
    }

    /// Every node shown, laid out as the preview has it.
    pub fn placed(&self) -> Vec<Placed> {
        lay_out(
            &self.shown_layout(),
            &self.frame(),
            &self.values(),
            &self.animator().overrides(),
        )
    }

    /// The path of each node by its number.
    pub fn paths(&self) -> Vec<Vec<usize>> {
        self.layout
            .nodes()
            .into_iter()
            .map(|(path, _)| path)
            .collect()
    }

    /// Where a node is in the preview (its first copy).
    pub fn rect_of(&self, path: &[usize]) -> Option<[f32; 4]> {
        let number = self.paths().iter().position(|p| p == path)?;
        self.placed()
            .into_iter()
            .find(|p| p.node == number)
            .map(|p| p.rect)
    }

    /// The rectangle a node's parent places it in: where its anchors are fractions of.
    pub fn parent_area(&self, path: &[usize]) -> Option<[f32; 4]> {
        let Some((_, parent)) = path.split_last() else {
            let frame = self.frame();
            return Some([0.0, 0.0, frame.screen[0], frame.screen[1]]);
        };
        let rect = self.rect_of(parent)?;
        Some(content_rect(self.layout.node(parent)?, rect, &self.frame()))
    }

    /// The node drawn last under a point, the root left out: what a click selects.
    pub fn pick(&self, point: [f32; 2]) -> Option<Vec<usize>> {
        let paths = self.paths();
        self.placed()
            .iter()
            .rev()
            .filter(|p| p.node != 0)
            .find(|p| {
                let [x, y, w, h] = p.rect;
                point[0] >= x && point[0] < x + w && point[1] >= y && point[1] < y + h
            })
            .map(|p| paths[p.node].clone())
    }

    /// Moves a node by `delta` UI units: its slot's position.
    pub fn move_by(&mut self, path: &[usize], delta: [f32; 2]) {
        self.edit(|layout| {
            if let Some(node) = layout.node_mut(path) {
                node.slot.pos[0] += delta[0];
                node.slot.pos[1] += delta[1];
            }
        });
    }

    /// Grows a node by `delta` UI units: its slot's size.
    pub fn resize_by(&mut self, path: &[usize], delta: [f32; 2]) {
        self.edit(|layout| {
            if let Some(node) = layout.node_mut(path) {
                node.slot.size[0] += delta[0];
                node.slot.size[1] += delta[1];
            }
        });
    }

    /// Whether a node is placed by its anchors: its parent is not a stack, grid or scroll
    /// area, which place their children themselves.
    pub fn anchored(&self, path: &[usize]) -> bool {
        match path.split_last() {
            None => true,
            Some((_, parent)) => self
                .layout
                .node(parent)
                .is_some_and(|p| !p.kind.places_children()),
        }
    }

    /// Changes a node's anchors (and pivot) and keeps it where it is on the preview's screen.
    /// False for a node its parent places, whose anchors only align it.
    pub fn set_anchors(&mut self, path: &[usize], anchor: [f32; 4], pivot: [f32; 2]) -> bool {
        if !self.anchored(path) {
            self.edit(|layout| {
                if let Some(node) = layout.node_mut(path) {
                    node.slot.anchor = anchor;
                    node.slot.pivot = pivot;
                }
            });
            return false;
        }
        let (Some(rect), Some(area)) = (self.rect_of(path), self.parent_area(path)) else {
            return false;
        };
        self.edit(|layout| {
            if let Some(node) = layout.node_mut(path) {
                let fill = node.slot.fill;
                let mut slot = slot_for(rect, area, anchor, pivot, fill);
                // Rounded to a hundredth of a unit, so a file does not fill with float noise.
                for v in slot.pos.iter_mut().chain(slot.size.iter_mut()) {
                    *v = (*v * 100.0).round() / 100.0;
                }
                node.slot = slot;
            }
        });
        true
    }

    /// Adds a node of a kind (by its name, [`Kind::NAMES`]) to the selected container, or to
    /// the selected node's parent, or to the root, and selects it.
    pub fn add(&mut self, kind: &str) -> Result<Vec<usize>, String> {
        let kind = Kind::new(kind).ok_or_else(|| format!("`{kind}` is not a kind of node"))?;
        let parent = match &self.selected {
            Some(path)
                if self
                    .layout
                    .node(path)
                    .is_some_and(|n| is_container(&n.kind)) =>
            {
                path.clone()
            }
            Some(path) if !path.is_empty() => path[..path.len() - 1].to_vec(),
            _ => Vec::new(),
        };
        let parent_kind = self
            .layout
            .node(&parent)
            .map(|n| n.kind.clone())
            .ok_or("no parent")?;
        let slot = default_slot(&kind, &parent_kind);
        let id = self.layout.unique_id(&kind.name().to_lowercase());
        let mut node = Node::new(kind, slot);
        node.id = id;
        let mut added = Vec::new();
        self.edit(|layout| {
            if let Ok(path) = layout.insert(&parent, None, node) {
                added = path;
            }
        });
        self.selected = Some(added.clone());
        Ok(added)
    }

    /// Takes the selected node out.
    pub fn remove_selected(&mut self) -> bool {
        let Some(path) = self.selected.clone().filter(|p| !p.is_empty()) else {
            return false;
        };
        self.edit(|layout| {
            let _ = layout.remove(&path);
        });
        self.selected = None;
        true
    }

    /// Moves the selected node one place earlier or later among its siblings.
    pub fn reorder_selected(&mut self, later: bool) -> bool {
        let Some(path) = self.selected.clone().filter(|p| !p.is_empty()) else {
            return false;
        };
        let (last, parent) = path.split_last().expect("not the root");
        let count = self.layout.node(parent).map_or(0, |n| n.children.len());
        let to = if later {
            last + 1
        } else {
            last.wrapping_sub(1)
        };
        if to >= count {
            return false;
        }
        self.edit(|layout| {
            if let Some(node) = layout.node_mut(parent) {
                node.children.swap(*last, to);
            }
        });
        let mut moved = parent.to_vec();
        moved.push(to);
        self.selected = Some(moved);
        true
    }

    /// The focusable widgets shown, in the order the widget kit's focus visits them (the order
    /// they are drawn): their paths.
    pub fn focus_order(&self) -> Vec<Vec<usize>> {
        let paths = self.paths();
        let nodes = self.layout.nodes();
        self.placed()
            .iter()
            .filter(|p| nodes[p.node].1.kind.focusable())
            .map(|p| paths[p.node].clone())
            .collect()
    }

    /// Steps the previewed focus as a pad's d-pad does, wrapping; it starts on the first.
    pub fn step_focus(&mut self, forward: bool) {
        let count = self.focus_order().len();
        if count == 0 {
            self.preview.focus = None;
            return;
        }
        self.preview.focus = Some(match self.preview.focus {
            None => 0,
            Some(at) if forward => (at + 1) % count,
            Some(at) => (at + count - 1) % count,
        });
    }

    /// The previewed focus's node.
    pub fn focused(&self) -> Option<Vec<usize>> {
        let order = self.focus_order();
        self.preview.focus.and_then(|at| order.get(at).cloned())
    }

    /// Texts wider than their node, as the preview lays them out (the pseudo-locale's 40% is
    /// what this is for). Text with no width of its own, and labels, are measured against what
    /// the widget leaves them.
    pub fn overflows(&self) -> Vec<Overflow> {
        let layout = self.shown_layout();
        let values = self.values();
        let paths = self.paths();
        let nodes = layout.nodes();
        let mut out = Vec::new();
        for p in self.placed() {
            let node = nodes[p.node].1;
            let style = layout.style(&node.style, &self.preview.theme);
            let kit = layout.kit_theme(&self.preview.theme);
            let (text, size, room) = match &node.kind {
                Kind::Text { text, .. } if p.rect[2] > 0.0 => (text.clone(), style.size, p.rect[2]),
                // Labels sit from 14 in to the row's middle, where the value starts.
                Kind::Toggle { label, .. }
                | Kind::Slider { label, .. }
                | Kind::Cycle { label, .. }
                | Kind::TextField { label, .. } => {
                    (label.clone(), kit.text_size, p.rect[2] * 0.5 - 14.0)
                }
                Kind::Button { label } => (label.clone(), (p.rect[3] * 0.5).min(20.0), p.rect[2]),
                _ => continue,
            };
            let shown = ackee_scene::ui_layout::format_text(&text, &values);
            let width = text_width(&shown, size);
            if width > room {
                out.push(Overflow {
                    path: paths[p.node].clone(),
                    text: shown,
                    width,
                    room,
                });
            }
        }
        out
    }
}

/// Whether new nodes go inside a node of this kind.
pub fn is_container(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Overlay
            | Kind::HStack { .. }
            | Kind::VStack { .. }
            | Kind::Grid { .. }
            | Kind::Scroll { .. }
            | Kind::SafeZone
            | Kind::SizeBox { .. }
            | Kind::Panel
    )
}

/// Where a new node of `kind` goes in a parent of `parent`'s kind: a row in a stack, a box in
/// the middle of an overlay.
pub fn default_slot(kind: &Kind, parent: &Kind) -> Slot {
    let (w, h) = match kind {
        Kind::Text { .. } => (240.0, 24.0),
        Kind::Button { .. }
        | Kind::Toggle { .. }
        | Kind::Slider { .. }
        | Kind::Cycle { .. }
        | Kind::TextField { .. } => (320.0, 36.0),
        Kind::List { .. } => (320.0, 144.0),
        Kind::Tabs { .. } => (320.0, 30.0),
        Kind::Image { .. } => (64.0, 64.0),
        Kind::Spacer => (16.0, 16.0),
        _ => (320.0, 200.0),
    };
    match parent {
        Kind::HStack { .. } => Slot {
            size: [w, 0.0],
            ..Slot::default()
        },
        Kind::VStack { .. } | Kind::Scroll { .. } => Slot {
            size: [0.0, h],
            ..Slot::default()
        },
        Kind::Grid { .. } => Slot::stretch(),
        _ => Slot::at([0.5, 0.5], [0.0, 0.0], [w, h]),
    }
}

/// The anchor presets the designer offers: name, anchors and pivot.
pub const ANCHOR_PRESETS: [(&str, [f32; 4], [f32; 2]); 13] = [
    ("Top left", [0.0, 0.0, 0.0, 0.0], [0.0, 0.0]),
    ("Top", [0.5, 0.0, 0.5, 0.0], [0.5, 0.0]),
    ("Top right", [1.0, 0.0, 1.0, 0.0], [1.0, 0.0]),
    ("Left", [0.0, 0.5, 0.0, 0.5], [0.0, 0.5]),
    ("Centre", [0.5, 0.5, 0.5, 0.5], [0.5, 0.5]),
    ("Right", [1.0, 0.5, 1.0, 0.5], [1.0, 0.5]),
    ("Bottom left", [0.0, 1.0, 0.0, 1.0], [0.0, 1.0]),
    ("Bottom", [0.5, 1.0, 0.5, 1.0], [0.5, 1.0]),
    ("Bottom right", [1.0, 1.0, 1.0, 1.0], [1.0, 1.0]),
    ("Stretch across the top", [0.0, 0.0, 1.0, 0.0], [0.5, 0.0]),
    (
        "Stretch across the bottom",
        [0.0, 1.0, 1.0, 1.0],
        [0.5, 1.0],
    ),
    ("Stretch down the left", [0.0, 0.0, 0.0, 1.0], [0.0, 0.5]),
    ("Stretch over everything", [0.0, 0.0, 1.0, 1.0], [0.5, 0.5]),
];

/// Where a node would be with a slot, in an area: what a drag shows before it is let go.
pub fn placed_with(slot: &Slot, area: [f32; 4]) -> [f32; 4] {
    place_anchored(slot, area)
}
