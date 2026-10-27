//! `ui.*` (Phase 82e): UI layouts (`*.ui.ron`) created, read and edited, through the same code
//! the editor's UI designer uses (`ackee_scene::ui_layout`), which lays a layout out to the same
//! bits as both SDKs. Every edit is checked before it is written: a node's fields go through the
//! file's own schema, and a layout with a problem (an id used twice, a style or an animation's
//! node that is not there) is refused with the problem named.

use ackee_editor_core::ui_designer::layouts_in;
use ackee_engine::scene::ui_layout::{Frame, Kind, LAYOUT_SUFFIX, Node, Style, UiLayout, lay_out};
use serde_json::{Map, Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::toolset::{ToolError, ToolOutput, ToolSet};

const PATH: Param = Param::required(
    "path",
    ParamType::Text,
    "The layout under the asset directory, e.g. ui/menu.ui.ron",
);

const ID: Param = Param::required("id", ParamType::Text, "The node's id");

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "ui.layouts",
        title: "List the UI layouts",
        summary: "Every *.ui.ron under the asset directory, with its node count and problems.",
        details: "Layouts are the files the editor's UI designer edits and both SDKs draw \
                  (`ackee::layout`, `ackee/layout.hpp`).",
        permission: Permission::Read,
        params: &[],
        result: "layouts: [{path, nodes, problems}]; a file that does not read has its error \
                 instead.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "ui.layout",
        title: "Read a UI layout",
        summary: "A layout's nodes as a tree, each with where it is laid out on a screen.",
        details: "Each node has its `id`, `kind` (its name and fields, as the file has them), \
                  `slot`, `style` and bindings, and `rect` (x, y, width, height in UI units) \
                  laid out for a `width` by `height` pixel window at `ui_scale` (1280 by 720 \
                  at 1 when left out) with the layout's preview values: what the game draws \
                  there. A node hidden by its values has no `rect`; one its parent repeats has \
                  the first copy's.",
        permission: Permission::Read,
        params: &[
            PATH,
            Param::optional("width", ParamType::COUNT, "Window width in pixels"),
            Param::optional("height", ParamType::COUNT, "Window height in pixels"),
            Param::optional("ui_scale", ParamType::Number, "The UI scale, 0.5 to 2"),
        ],
        result: "`root` (the tree), `screen` (its size in UI units), `styles`, `themes`, \
                 `animations`, `states` and `problems`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "ui.create",
        title: "Create a UI layout",
        summary: "Writes a new *.ui.ron from a template: empty, menu or hud.",
        details: "`menu` is a centred panel with a title and Play, Options and Quit buttons in \
                  a column; `hud` a score in a safe zone; `empty` an overlay over the screen. \
                  An existing file is left alone.",
        permission: Permission::Edit,
        params: &[
            PATH,
            Param::optional(
                "template",
                ParamType::Enum(&["empty", "menu", "hud"]),
                "What to start from (empty when left out)",
            ),
        ],
        result: "the new layout's `path` and its nodes' ids.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "ui.add_node",
        title: "Add a node to a UI layout",
        summary: "A widget, text, image or container added under a parent node.",
        details: "`kind` is a kind's name (Overlay, HStack, VStack, Grid, Scroll, SafeZone, \
                  SizeBox, Spacer, Rect, Panel, Text, Image, Button, Toggle, Slider, Cycle, \
                  List, Tabs, TextField) with placeholder contents, which `node` (the node's \
                  fields as the file has them, e.g. `{\"kind\": {\"Button\": {\"label\": \
                  \"Play\"}}, \"slot\": {\"size\": [0, 48]}}`) then replaces field by field. \
                  The parent is a node's id, the root when left out; `index` is the place \
                  among its children, the end when left out. The id is made unique when it is \
                  taken.",
        permission: Permission::Edit,
        params: &[
            PATH,
            Param::required("kind", ParamType::Text, "The kind's name, e.g. Button"),
            Param::optional("id", ParamType::Text, "The new node's id"),
            Param::optional(
                "parent",
                ParamType::Text,
                "The parent's id; the root when left out",
            ),
            Param::optional(
                "index",
                ParamType::COUNT,
                "Its place among the parent's children",
            ),
            Param::optional(
                "node",
                ParamType::Any,
                "Fields to set, as the file has them",
            ),
        ],
        result: "the node's `id`, its `path` and the layout's node count.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "ui.set_node",
        title: "Edit a node of a UI layout",
        summary: "Sets a node's fields: its kind, slot, style, bindings, padding or id.",
        details: "`node` holds the fields to change, as the file has them; `slot` is merged \
                  field by field (`{\"slot\": {\"pos\": [10, 20]}}` keeps its anchors), \
                  everything else is replaced. Children are left as they are.",
        permission: Permission::Edit,
        params: &[
            PATH,
            ID,
            Param::required("node", ParamType::Any, "The fields to set"),
        ],
        result: "the node as it now is.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "ui.move_node",
        title: "Move a node in a UI layout",
        summary: "Moves a node, with its children, under another parent or to another place.",
        details: "`parent` is the new parent's id (the root when left out) and `index` its \
                  place there (the end when left out). A node cannot go inside itself.",
        permission: Permission::Edit,
        params: &[
            PATH,
            ID,
            Param::optional("parent", ParamType::Text, "The new parent's id"),
            Param::optional("index", ParamType::COUNT, "Its place among the children"),
        ],
        result: "the node's new `path`.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "ui.remove_node",
        title: "Remove a node from a UI layout",
        summary: "Takes a node and its children out of a layout.",
        details: "Animations and states that move the node are refused afterwards as problems, \
                  so they have to go first.",
        permission: Permission::Edit,
        params: &[PATH, ID],
        result: "how many nodes were removed and how many the layout has.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "ui.set_style",
        title: "Set a style of a UI layout",
        summary: "Writes a named style, or a theme's override of it, or removes one.",
        details: "`style` holds the fields (`size`, `color` and `fill` as four numbers, \
                  `align` Left, Center or Right, `radius`); null removes the style. With \
                  `theme` the style is that theme's override, made with the theme if it is \
                  not there.",
        permission: Permission::Edit,
        params: &[
            PATH,
            Param::required("name", ParamType::Text, "The style's name"),
            Param::optional("theme", ParamType::Text, "A theme to set it in"),
            Param::optional(
                "style",
                ParamType::Any,
                "The style's fields; null removes it",
            ),
        ],
        result: "the style as the base and the theme now have it.",
        read_only: false,
        long_running: false,
    },
];

/// The `ui.*` tools.
#[derive(Debug)]
pub struct UiTools {
    session: Shared,
}

impl UiTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for UiTools {
    fn area(&self) -> &'static str {
        "ui"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let session = self.session.borrow();
        match desc.name {
            "ui.layouts" => layouts(&session),
            "ui.layout" => layout(&session, args),
            "ui.create" => create(&session, args),
            "ui.add_node" => add_node(&session, args),
            "ui.set_node" => set_node(&session, args),
            "ui.move_node" => move_node(&session, args),
            "ui.remove_node" => remove_node(&session, args),
            "ui.set_style" => set_style(&session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

/// A layout's path under the asset root, refused outside it.
fn layout_path(session: &Session, args: &Args) -> Result<std::path::PathBuf, ToolError> {
    let path = args.text("path")?.trim().replace('\\', "/");
    if !path.ends_with(LAYOUT_SUFFIX) {
        return Err(ToolError::new(format!(
            "`{path}` is not a {LAYOUT_SUFFIX} file"
        )));
    }
    crate::paths::resolve(session.asset_root(), &path)
}

fn load(path: &std::path::Path) -> Result<UiLayout, ToolError> {
    UiLayout::load(path).map_err(ToolError::new)
}

fn save(layout: &UiLayout, path: &std::path::Path) -> Result<(), ToolError> {
    layout
        .save(path)
        .map_err(|e| ToolError::new(format!("not written: {e}")))
}

fn node_path(layout: &UiLayout, id: &str) -> Result<Vec<usize>, ToolError> {
    layout
        .find(id)
        .ok_or_else(|| ToolError::new(format!("the layout has no node `{id}`")))
}

fn parent_path(layout: &UiLayout, parent: Option<&str>) -> Result<Vec<usize>, ToolError> {
    match parent.filter(|p| !p.is_empty()) {
        None => Ok(Vec::new()),
        Some(id) => node_path(layout, id),
    }
}

fn layouts(session: &Session) -> Result<ToolOutput, ToolError> {
    let root = session.asset_root();
    let found: Vec<Value> = layouts_in(root)
        .into_iter()
        .map(|path| match UiLayout::load(&root.join(&path)) {
            Ok(layout) => json!({
                "path": path,
                "nodes": layout.nodes().len(),
                "problems": layout.problems(),
            }),
            Err(error) => json!({ "path": path, "error": error }),
        })
        .collect();
    Ok(ToolOutput::json(json!({ "layouts": found })))
}

fn round(v: f32) -> Value {
    json!((f64::from(v) * 100.0).round() / 100.0)
}

/// A node and its children as JSON, with where each is laid out.
fn node_json(
    node: &Node,
    path: &mut Vec<usize>,
    number: &mut usize,
    rects: &[Option<[f32; 4]>],
) -> Value {
    let mut out = match serde_json::to_value(node) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    out.remove("children");
    out.insert("path".into(), json!(path));
    if let Some(Some(rect)) = rects.get(*number) {
        out.insert(
            "rect".into(),
            json!(rect.iter().map(|v| round(*v)).collect::<Vec<_>>()),
        );
    }
    *number += 1;
    let children: Vec<Value> = node
        .children
        .iter()
        .enumerate()
        .map(|(i, child)| {
            path.push(i);
            let value = node_json(child, path, number, rects);
            path.pop();
            value
        })
        .collect();
    if !children.is_empty() {
        out.insert("children".into(), Value::Array(children));
    }
    Value::Object(out)
}

fn layout(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let layout = load(&layout_path(session, args)?)?;
    let width = args.opt_int("width")?.unwrap_or(1280).clamp(1, 16384) as u32;
    let height = args.opt_int("height")?.unwrap_or(720).clamp(1, 16384) as u32;
    let scale = args.opt_number("ui_scale")?.unwrap_or(1.0).clamp(0.5, 2.0) as f32;
    let frame = Frame::for_window(width, height, scale);
    let count = layout.nodes().len();
    let mut rects = vec![None; count];
    for placed in lay_out(&layout, &frame, &layout.preview, &Default::default()) {
        if rects[placed.node].is_none() {
            rects[placed.node] = Some(placed.rect);
        }
    }
    let root = node_json(&layout.root, &mut Vec::new(), &mut 0, &rects);
    Ok(ToolOutput::json(json!({
        "root": root,
        "screen": [round(frame.screen[0]), round(frame.screen[1])],
        "styles": serde_json::to_value(&layout.styles).unwrap_or_default(),
        "themes": layout.themes.keys().collect::<Vec<_>>(),
        "animations": layout.animations.keys().collect::<Vec<_>>(),
        "states": layout.states.keys().collect::<Vec<_>>(),
        "problems": layout.problems(),
    })))
}

fn create(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let template = args.opt_text("template")?.unwrap_or("empty");
    if path.exists() {
        return Err(ToolError::new(format!(
            "`{}` is already there",
            crate::paths::relative(session.asset_root(), &path)
        )));
    }
    let layout = UiLayout::template(template)
        .ok_or_else(|| ToolError::new(format!("`{template}` is not a template")))?;
    save(&layout, &path)?;
    let ids: Vec<&str> = layout
        .nodes()
        .into_iter()
        .map(|(_, n)| n.id.as_str())
        .filter(|id| !id.is_empty())
        .collect();
    Ok(ToolOutput::json(json!({
        "path": crate::paths::relative(session.asset_root(), &path),
        "ids": ids,
    })))
}

/// `node` with `fields` set over it, as the file's schema reads them: `slot` merged field by
/// field, everything else replaced; the children stay.
fn with_fields(node: &Node, fields: &Value) -> Result<Node, ToolError> {
    let Value::Object(fields) = fields else {
        return Err(ToolError::new(
            "`node` must be an object of the node's fields",
        ));
    };
    let Ok(Value::Object(mut current)) = serde_json::to_value(node) else {
        return Err(ToolError::new("the node does not convert"));
    };
    for (key, value) in fields {
        match key.as_str() {
            "children" => return Err(ToolError::new("children are added with `ui.add_node`")),
            "slot" => {
                let Value::Object(slot) = value else {
                    return Err(ToolError::new("`slot` must be an object"));
                };
                let entry = current
                    .entry("slot")
                    .or_insert_with(|| Value::Object(Map::new()));
                if let Value::Object(into) = entry {
                    for (k, v) in slot {
                        into.insert(k.clone(), v.clone());
                    }
                }
            }
            _ => {
                current.insert(key.clone(), value.clone());
            }
        }
    }
    let mut edited: Node = serde_json::from_value(Value::Object(current))
        .map_err(|e| ToolError::new(format!("not a node: {e}")))?;
    edited.children = node.children.clone();
    Ok(edited)
}

fn add_node(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let mut layout = load(&path)?;
    let kind_name = args.text("kind")?;
    let kind = Kind::new(kind_name).ok_or_else(|| {
        ToolError::new(format!(
            "`{kind_name}` is not a kind of node; they are {}",
            Kind::NAMES.join(", ")
        ))
    })?;
    let parent = parent_path(&layout, args.opt_text("parent")?)?;
    let parent_kind = layout
        .node(&parent)
        .map(|n| n.kind.clone())
        .ok_or_else(|| ToolError::new("no parent"))?;
    let slot = ackee_editor_core::ui_designer::default_slot(&kind, &parent_kind);
    let mut node = Node::new(kind, slot);
    if let Some(fields) = args.value("node")? {
        node = with_fields(&node, fields)?;
    }
    let wanted = args
        .opt_text("id")?
        .map(str::to_owned)
        .unwrap_or_else(|| node.kind.name().to_lowercase());
    node.id = layout.unique_id(&wanted);
    let index = args.opt_int("index")?.map(|i| i.max(0) as usize);
    let at = layout
        .insert(&parent, index, node)
        .map_err(ToolError::new)?;
    save(&layout, &path)?;
    Ok(ToolOutput::json(json!({
        "id": layout.node(&at).map(|n| n.id.clone()),
        "path": at,
        "nodes": layout.nodes().len(),
    })))
}

fn set_node(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let mut layout = load(&path)?;
    let at = node_path(&layout, args.text("id")?)?;
    let fields = args
        .value("node")?
        .ok_or_else(|| ToolError::new("`node` is required"))?;
    let current = layout.node(&at).expect("found above").clone();
    let edited = with_fields(&current, fields)?;
    *layout.node_mut(&at).expect("found above") = edited.clone();
    save(&layout, &path)?;
    let mut shown = serde_json::to_value(&edited).unwrap_or_default();
    if let Value::Object(map) = &mut shown {
        map.remove("children");
    }
    Ok(ToolOutput::json(json!({ "node": shown, "path": at })))
}

fn move_node(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let mut layout = load(&path)?;
    let at = node_path(&layout, args.text("id")?)?;
    let parent = parent_path(&layout, args.opt_text("parent")?)?;
    let index = args.opt_int("index")?.map(|i| i.max(0) as usize);
    let moved = layout
        .move_node(&at, &parent, index)
        .map_err(ToolError::new)?;
    save(&layout, &path)?;
    Ok(ToolOutput::json(json!({ "path": moved })))
}

fn remove_node(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let mut layout = load(&path)?;
    let at = node_path(&layout, args.text("id")?)?;
    let removed = layout.remove(&at).map_err(ToolError::new)?;
    let mut count = 0;
    let mut stack = vec![&removed];
    while let Some(node) = stack.pop() {
        count += 1;
        stack.extend(&node.children);
    }
    save(&layout, &path)?;
    Ok(ToolOutput::json(
        json!({ "removed": count, "nodes": layout.nodes().len() }),
    ))
}

fn set_style(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let path = layout_path(session, args)?;
    let mut layout = load(&path)?;
    let name = args.text("name")?.trim().to_owned();
    if name.is_empty() {
        return Err(ToolError::new("`name` is empty"));
    }
    let theme = args
        .opt_text("theme")?
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let style: Option<Style> = match args.value("style")? {
        None => None,
        Some(value) => Some(
            serde_json::from_value(value.clone())
                .map_err(|e| ToolError::new(format!("not a style: {e}")))?,
        ),
    };
    match (theme, style) {
        (Some(theme), Some(style)) => {
            layout
                .themes
                .entry(theme.to_owned())
                .or_default()
                .styles
                .insert(name.clone(), style);
        }
        (Some(theme), None) => {
            if let Some(t) = layout.themes.get_mut(theme) {
                t.styles.remove(&name);
            }
        }
        (None, Some(style)) => {
            layout.styles.insert(name.clone(), style);
        }
        (None, None) => {
            layout.styles.remove(&name);
        }
    }
    save(&layout, &path)?;
    Ok(ToolOutput::json(json!({
        "name": name,
        "base": layout.styles.get(&name).map(|s| serde_json::to_value(s).unwrap_or_default()),
        "theme": theme.and_then(|t| layout.themes.get(t)).and_then(|t| t.styles.get(&name)).map(|s| serde_json::to_value(s).unwrap_or_default()),
    })))
}
