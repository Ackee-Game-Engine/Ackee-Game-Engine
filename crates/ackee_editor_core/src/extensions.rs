//! Editor extensions (Phase 47e, ADR 0085): the libraries a project loads into the editor for
//! panels, inspectors, gizmos and menu items of its own (`ackee_editor_api`).
//!
//! An extension is loaded from a copy of its library, as a gameplay module is, so the build
//! can write the original while the editor runs; [`Editor::poll_extensions`] loads the new one
//! when the file changes and drops the extension when the file is gone. Drawing is recorded
//! here as [`Widget`]s, with no UI toolkit: the editor's window shows them and hands back what
//! was clicked or changed ([`Interaction`]), which the next draw reads, so the headless editor
//! drives an extension exactly as the window does.

#![expect(
    unsafe_code,
    reason = "editor extensions are libraries called through a C ABI"
)]

use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ackee_editor_api::*;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{ComponentDesc, PropertyLiteral};
use libloading::Library;

use crate::editor::Editor;
use crate::history::{self, Edit};

/// One widget an extension drew.
#[derive(Debug, Clone, PartialEq)]
pub enum Widget {
    Label(String),
    Button(String),
    Checkbox {
        text: String,
        value: bool,
    },
    Slider {
        text: String,
        value: f32,
        min: f32,
        max: f32,
    },
    Separator,
}

/// What a person did to a drawing's widgets, by their index in it, for the next draw.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Interaction {
    pub clicked: Vec<usize>,
    pub checked: Vec<(usize, bool)>,
    pub slid: Vec<(usize, f32)>,
}

/// A line a gizmo drew, in world space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GizmoLine {
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub rgba: u32,
}

type PanelFn = extern "C" fn(*mut AckeeEditorUi, *mut AckeeEditorHost);
type InspectorFn = extern "C" fn(*mut AckeeEditorUi, *mut AckeeEditorHost, u64);
type GizmoFn = extern "C" fn(*mut AckeeEditorHost, u64);
type MenuFn = extern "C" fn(*mut AckeeEditorHost);

struct Loaded {
    name: String,
    path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    panels: Vec<(String, PanelFn)>,
    inspectors: Vec<(String, InspectorFn)>,
    gizmos: Vec<(String, GizmoFn)>,
    menu_items: Vec<(String, MenuFn)>,
    /// Last: the functions above point into it.
    _library: Library,
}

/// The editor's loaded extensions.
#[derive(Default)]
pub struct Extensions {
    loaded: Vec<Loaded>,
    /// What was done to each drawing since it was last drawn, by its key.
    pending: HashMap<String, Interaction>,
    /// What extensions logged, for the console.
    log: Vec<String>,
    /// Where the undo group `history.begin_group` opened starts (Phase 84c).
    group: Option<u64>,
    /// The last action's result, for an extension whose buffer it did not fit.
    last_action: Option<String>,
}

impl Extensions {
    /// A line for the console's next [`Editor::take_extension_log`].
    pub(crate) fn report(&mut self, line: String) {
        self.log.push(line);
    }
}

impl std::fmt::Debug for Extensions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.loaded.iter().map(|l| l.name.as_str()).collect();
        f.debug_struct("Extensions")
            .field("loaded", &names)
            .finish_non_exhaustive()
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn shadow_copy(path: &Path) -> Result<PathBuf, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("ackee-editor-extensions");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!(
        "{}-{}-{}.{}",
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("extension"),
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed),
        path.extension().and_then(|s| s.to_str()).unwrap_or("lib")
    );
    let shadow = dir.join(name);
    std::fs::copy(path, &shadow).map_err(|e| format!("`{}`: {e}", path.display()))?;
    Ok(shadow)
}

/// # Safety
/// `text` is null or a terminated string.
unsafe fn string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: as the caller promises.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// # Safety
/// `items` points at `count` values, or `count` is 0.
unsafe fn slice<'a, T>(items: *const T, count: u32) -> &'a [T] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: as the caller promises.
    unsafe { std::slice::from_raw_parts(items, count as usize) }
}

fn load(path: &Path) -> Result<Loaded, String> {
    let shadow = shadow_copy(path)?;
    // SAFETY: loading runs the library's initialisers; an extension is the project's own code,
    // trusted as its gameplay modules are.
    let library = unsafe { Library::new(&shadow) }
        .map_err(|e| format!("cannot load `{}`: {e}", path.display()))?;
    // SAFETY: the symbol has the entry point's type, as the ABI requires.
    let init: libloading::Symbol<'_, AckeeEditorExtensionInit> =
        unsafe { library.get(ENTRY_POINT.as_bytes()) }.map_err(|_| {
            format!(
                "`{}` is not an editor extension (no `{ENTRY_POINT}`)",
                path.display()
            )
        })?;
    // SAFETY: the entry point with the editor's table, which lives for the program.
    let desc = unsafe { init(&API) };
    // SAFETY: null, or the extension's description, which lives as long as the library.
    let desc = unsafe { desc.as_ref() }.ok_or_else(|| {
        format!(
            "`{}` refused the editor (built for another ABI version?)",
            path.display()
        )
    })?;
    if desc.version != ACKEE_EDITOR_API_VERSION {
        return Err(format!(
            "`{}` is built for editor ABI {}, this editor has {ACKEE_EDITOR_API_VERSION}",
            path.display(),
            desc.version
        ));
    }
    // SAFETY: the description's strings and arrays, as the ABI documents them.
    let loaded = unsafe {
        Loaded {
            name: string(desc.name),
            path: path.to_owned(),
            stamp: stamp(path),
            panels: slice(desc.panels, desc.panel_count)
                .iter()
                .map(|p| (string(p.title), p.draw))
                .collect(),
            inspectors: slice(desc.inspectors, desc.inspector_count)
                .iter()
                .map(|i| (string(i.component), i.draw))
                .collect(),
            gizmos: slice(desc.gizmos, desc.gizmo_count)
                .iter()
                .map(|g| (string(g.component), g.draw))
                .collect(),
            menu_items: slice(desc.menu_items, desc.menu_item_count)
                .iter()
                .map(|m| (string(m.path), m.run))
                .collect(),
            _library: library,
        }
    };
    Ok(loaded)
}

// ----- The table the editor hands extensions ----------------------------------------------

/// What a drawing records into.
struct Recorder {
    widgets: Vec<Widget>,
    input: Interaction,
}

/// What a call gets as its host: the editor, and what the call adds to it.
struct HostCall<'e> {
    editor: &'e mut Editor,
    lines: Vec<GizmoLine>,
    log: Vec<String>,
}

fn recorder<'a>(ui: *mut AckeeEditorUi) -> &'a mut Recorder {
    // SAFETY: every `AckeeEditorUi` the editor hands out is a `Recorder` alive for the call.
    unsafe { &mut *ui.cast::<Recorder>() }
}

fn host<'a, 'e>(host: *mut AckeeEditorHost) -> &'a mut HostCall<'e> {
    // SAFETY: every `AckeeEditorHost` the editor hands out is a `HostCall` alive for the call.
    unsafe { &mut *host.cast::<HostCall<'e>>() }
}

fn text(text: *const c_char) -> String {
    // SAFETY: the ABI's strings are terminated.
    unsafe { string(text) }
}

extern "C" fn ui_label(ui: *mut AckeeEditorUi, s: *const c_char) {
    recorder(ui).widgets.push(Widget::Label(text(s)));
}

extern "C" fn ui_button(ui: *mut AckeeEditorUi, s: *const c_char) -> bool {
    let recorder = recorder(ui);
    let index = recorder.widgets.len();
    recorder.widgets.push(Widget::Button(text(s)));
    recorder.input.clicked.contains(&index)
}

extern "C" fn ui_checkbox(ui: *mut AckeeEditorUi, s: *const c_char, value: *mut bool) -> bool {
    let recorder = recorder(ui);
    let index = recorder.widgets.len();
    // SAFETY: the extension's value, valid for the call.
    let Some(value) = (unsafe { value.as_mut() }) else {
        return false;
    };
    let changed = recorder
        .input
        .checked
        .iter()
        .find(|(i, _)| *i == index)
        .map(|(_, v)| *v);
    if let Some(new) = changed {
        *value = new;
    }
    recorder.widgets.push(Widget::Checkbox {
        text: text(s),
        value: *value,
    });
    changed.is_some()
}

extern "C" fn ui_slider(
    ui: *mut AckeeEditorUi,
    s: *const c_char,
    value: *mut f32,
    min: f32,
    max: f32,
) -> bool {
    let recorder = recorder(ui);
    let index = recorder.widgets.len();
    // SAFETY: the extension's value, valid for the call.
    let Some(value) = (unsafe { value.as_mut() }) else {
        return false;
    };
    let changed = recorder
        .input
        .slid
        .iter()
        .find(|(i, _)| *i == index)
        .map(|(_, v)| *v);
    if let Some(new) = changed {
        *value = new.clamp(min.min(max), max.max(min));
    }
    recorder.widgets.push(Widget::Slider {
        text: text(s),
        value: *value,
        min,
        max,
    });
    changed.is_some()
}

extern "C" fn ui_separator(ui: *mut AckeeEditorUi) {
    recorder(ui).widgets.push(Widget::Separator);
}

extern "C" fn host_selected(h: *mut AckeeEditorHost) -> u64 {
    host(h).editor.selection().map_or(0, Entity::to_bits)
}

fn write_out(value: &str, out: *mut c_char, capacity: u32) -> u32 {
    if !out.is_null() && capacity > 0 {
        let n = value.len().min(capacity as usize - 1);
        // SAFETY: `out` holds `capacity` bytes, as the ABI requires.
        unsafe {
            std::ptr::copy_nonoverlapping(value.as_ptr(), out.cast::<u8>(), n);
            *out.add(n) = 0;
        }
    }
    value.len() as u32
}

extern "C" fn host_entity_name(
    h: *mut AckeeEditorHost,
    entity: u64,
    out: *mut c_char,
    capacity: u32,
) -> u32 {
    let name = host(h)
        .editor
        .description(Entity::from_bits(entity))
        .and_then(|d| d.name);
    name.map_or(0, |name| write_out(&name, out, capacity))
}

extern "C" fn host_get_property(
    h: *mut AckeeEditorHost,
    entity: u64,
    component: *const c_char,
    property: *const c_char,
    out: *mut c_char,
    capacity: u32,
) -> u32 {
    let (component, property) = (text(component), text(property));
    let value = host(h)
        .editor
        .description(Entity::from_bits(entity))
        .and_then(|d| d.components.into_iter().find(|c| c.type_name == component))
        .and_then(|c| c.properties.get(&property).cloned())
        .and_then(|literal| ron::to_string(&literal).ok());
    value.map_or(0, |value| write_out(&value, out, capacity))
}

extern "C" fn host_set_property(
    h: *mut AckeeEditorHost,
    entity: u64,
    component: *const c_char,
    property: *const c_char,
    value: *const c_char,
) -> bool {
    let (component, property, value) = (text(component), text(property), text(value));
    host(h)
        .editor
        .set_extension_property(Entity::from_bits(entity), &component, &property, &value)
        .is_ok()
}

extern "C" fn host_position(h: *mut AckeeEditorHost, entity: u64, out: *mut f32) -> bool {
    let world = host(h).editor.world();
    let entity = Entity::from_bits(entity);
    // Where the hierarchy has been propagated, the world position; otherwise (a root, or an
    // editor that has not drawn yet) the entity's own.
    let p = match world.get::<ackee_engine::scene::GlobalTransform>(entity) {
        Some(global) => global.0.translation,
        None => match world.get::<ackee_engine::scene::Transform>(entity) {
            Some(transform) => transform.translation,
            None => return false,
        },
    };
    if out.is_null() {
        return false;
    }
    // SAFETY: `out` holds three floats, as the ABI requires.
    unsafe { std::ptr::copy_nonoverlapping([p.x, p.y, p.z].as_ptr(), out, 3) };
    true
}

extern "C" fn host_gizmo_line(
    h: *mut AckeeEditorHost,
    from: *const f32,
    to: *const f32,
    rgba: u32,
) {
    let read = |p: *const f32| {
        // SAFETY: three floats, as the ABI requires.
        (!p.is_null()).then(|| unsafe { [*p, *p.add(1), *p.add(2)] })
    };
    if let (Some(from), Some(to)) = (read(from), read(to)) {
        host(h).lines.push(GizmoLine { from, to, rgba });
    }
}

extern "C" fn host_log(h: *mut AckeeEditorHost, s: *const c_char) {
    host(h).log.push(text(s));
}

extern "C" fn host_run_action(
    h: *mut AckeeEditorHost,
    action: *const c_char,
    args_json: *const c_char,
    out: *mut c_char,
    out_len: u32,
) -> i32 {
    let editor = &mut *host(h).editor;
    let result = if action.is_null() {
        // The last result again, for a buffer it did not fit.
        editor
            .extensions
            .last_action
            .clone()
            .unwrap_or_else(|| serde_json::json!({ "error": "no action has been run" }).to_string())
    } else {
        let args = text(args_json);
        match serde_json::from_str::<serde_json::Value>(if args.trim().is_empty() {
            "null"
        } else {
            &args
        }) {
            Ok(args) => {
                let mut group = editor.extensions.group.take();
                let result =
                    crate::extension_actions::run_action(editor, &mut group, &text(action), &args);
                editor.extensions.group = group;
                result.to_string()
            }
            Err(error) => {
                serde_json::json!({ "error": format!("the arguments are not JSON: {error}") })
                    .to_string()
            }
        }
    };
    let needed = result.len() + 1;
    editor.extensions.last_action = Some(result);
    if out.is_null() || needed > out_len as usize {
        return -i32::try_from(needed).unwrap_or(i32::MAX);
    }
    let result = editor.extensions.last_action.as_deref().unwrap_or_default();
    write_out(result, out, out_len) as i32
}

static API: AckeeEditorApi = AckeeEditorApi {
    version: ACKEE_EDITOR_API_VERSION,
    size: std::mem::size_of::<AckeeEditorApi>() as u32,
    label: ui_label,
    button: ui_button,
    checkbox: ui_checkbox,
    slider: ui_slider,
    separator: ui_separator,
    selected: host_selected,
    entity_name: host_entity_name,
    get_property: host_get_property,
    set_property: host_set_property,
    position: host_position,
    gizmo_line: host_gizmo_line,
    log: host_log,
    run_action: Some(host_run_action),
};

// ----- The editor's side ------------------------------------------------------------------

/// A drawing's key: what its pending interaction is filed under.
fn panel_key(title: &str) -> String {
    format!("panel:{title}")
}

fn inspector_key(component: &str, entity: Entity) -> String {
    format!("inspector:{component}:{}", entity.to_bits())
}

impl Editor {
    /// Loads an editor extension; its name.
    pub fn load_extension(&mut self, path: &Path) -> Result<String, String> {
        if let Some(loaded) = self.extensions.loaded.iter().find(|l| l.path == path) {
            return Ok(loaded.name.clone());
        }
        let loaded = load(path)?;
        let name = loaded.name.clone();
        self.extensions.loaded.push(loaded);
        Ok(name)
    }

    /// Drops an extension and what it registered.
    pub fn unload_extension(&mut self, path: &Path) -> bool {
        let before = self.extensions.loaded.len();
        self.extensions.loaded.retain(|l| l.path != path);
        before != self.extensions.loaded.len()
    }

    /// The loaded extensions' names.
    pub fn extensions(&self) -> Vec<String> {
        self.extensions
            .loaded
            .iter()
            .map(|l| l.name.clone())
            .collect()
    }

    /// Reloads extensions whose library changed and drops those whose library is gone, as
    /// gameplay modules are: once a frame. What happened, one line each.
    pub fn poll_extensions(&mut self) -> Vec<String> {
        let mut report = Vec::new();
        let mut index = 0;
        while index < self.extensions.loaded.len() {
            let path = self.extensions.loaded[index].path.clone();
            let now = stamp(&path);
            if now.is_none() {
                let gone = self.extensions.loaded.remove(index);
                report.push(format!(
                    "extension {} removed ({} is gone)",
                    gone.name,
                    path.display()
                ));
                continue;
            }
            if now != self.extensions.loaded[index].stamp {
                match load(&path) {
                    Ok(fresh) => {
                        report.push(format!("extension {} reloaded", fresh.name));
                        self.extensions.loaded[index] = fresh;
                    }
                    Err(error) => {
                        // Kept as it was; tried again when the file changes again.
                        self.extensions.loaded[index].stamp = now;
                        report.push(format!("extension reload failed: {error}"));
                    }
                }
            }
            index += 1;
        }
        report
    }

    /// The extensions' panels, by title.
    pub fn extension_panels(&self) -> Vec<String> {
        self.extensions
            .loaded
            .iter()
            .flat_map(|l| l.panels.iter().map(|(title, _)| title.clone()))
            .collect()
    }

    /// The extensions' menu items, by path under Tools.
    pub fn extension_menu_items(&self) -> Vec<String> {
        self.extensions
            .loaded
            .iter()
            .flat_map(|l| l.menu_items.iter().map(|(path, _)| path.clone()))
            .collect()
    }

    /// Files what a person did to a drawing ([`Editor::extension_panel`]'s key is
    /// `panel:<title>`; [`Editor::extension_inspectors`] gives each inspector's).
    pub fn interact_extension(&mut self, key: &str, interaction: Interaction) {
        self.extensions.pending.insert(key.to_owned(), interaction);
    }

    /// Calls `f` with the extensions taken out, so their calls can reach the editor.
    fn with_extensions<R>(
        &mut self,
        f: impl FnOnce(&Extensions, &mut HostCall<'_>) -> R,
    ) -> (R, Vec<GizmoLine>) {
        let extensions = std::mem::take(&mut self.extensions);
        let mut call = HostCall {
            editor: self,
            lines: Vec::new(),
            log: Vec::new(),
        };
        let result = f(&extensions, &mut call);
        let HostCall { lines, log, .. } = call;
        let pending = std::mem::take(&mut self.extensions.pending);
        self.extensions = extensions;
        // Interactions filed during the call (none should be) are kept.
        self.extensions.pending.extend(pending);
        self.extensions.log.extend(log);
        (result, lines)
    }

    /// Draws a panel: its widgets, with what was done to them since it was last drawn
    /// applied. `None` for a title no extension has.
    pub fn extension_panel(&mut self, title: &str) -> Option<Vec<Widget>> {
        let input = self
            .extensions
            .pending
            .remove(&panel_key(title))
            .unwrap_or_default();
        let (widgets, _) = self.with_extensions(|extensions, call| {
            let draw = extensions
                .loaded
                .iter()
                .find_map(|l| l.panels.iter().find(|(t, _)| t == title).map(|(_, f)| *f))?;
            let mut recorder = Recorder {
                widgets: Vec::new(),
                input,
            };
            draw((&raw mut recorder).cast(), std::ptr::from_mut(call).cast());
            Some(recorder.widgets)
        });
        widgets
    }

    /// The inspectors extensions have for the entity's components: each with its key (for
    /// [`Editor::interact_extension`]), its component and its widgets.
    pub fn extension_inspectors(&mut self, entity: Entity) -> Vec<(String, String, Vec<Widget>)> {
        let Some(desc) = self.description(entity) else {
            return Vec::new();
        };
        let components: Vec<String> = desc
            .components
            .iter()
            .map(|c| c.type_name.clone())
            .collect();
        let mut inputs: HashMap<String, Interaction> = components
            .iter()
            .filter_map(|c| {
                let key = inspector_key(c, entity);
                self.extensions.pending.remove(&key).map(|i| (key, i))
            })
            .collect();
        let (drawn, _) = self.with_extensions(|extensions, call| {
            let mut drawn = Vec::new();
            for component in &components {
                for loaded in &extensions.loaded {
                    for (_, draw) in loaded.inspectors.iter().filter(|(c, _)| c == component) {
                        let key = inspector_key(component, entity);
                        let input = inputs.remove(&key).unwrap_or_default();
                        let mut recorder = Recorder {
                            widgets: Vec::new(),
                            input,
                        };
                        draw(
                            (&raw mut recorder).cast(),
                            std::ptr::from_mut(&mut *call).cast(),
                            entity.to_bits(),
                        );
                        drawn.push((key, component.clone(), recorder.widgets));
                    }
                }
            }
            drawn
        });
        drawn
    }

    /// The lines the extensions' gizmos draw for the selected entities this frame.
    pub fn extension_gizmos(&mut self) -> Vec<GizmoLine> {
        let selected: Vec<(Entity, Vec<String>)> = self
            .selected()
            .into_iter()
            .filter_map(|e| {
                let desc = self.description(e)?;
                Some((
                    e,
                    desc.components.into_iter().map(|c| c.type_name).collect(),
                ))
            })
            .collect();
        let ((), lines) = self.with_extensions(|extensions, call| {
            for (entity, components) in &selected {
                for loaded in &extensions.loaded {
                    for (_, draw) in loaded.gizmos.iter().filter(|(c, _)| components.contains(c)) {
                        draw(std::ptr::from_mut(&mut *call).cast(), entity.to_bits());
                    }
                }
            }
        });
        lines
    }

    /// Runs a menu item by its path. Whether an extension has it.
    pub fn run_extension_menu_item(&mut self, path: &str) -> bool {
        let (ran, _) = self.with_extensions(|extensions, call| {
            let run = extensions.loaded.iter().find_map(|l| {
                l.menu_items
                    .iter()
                    .find(|(p, _)| p == path)
                    .map(|(_, f)| *f)
            });
            if let Some(run) = run {
                run(std::ptr::from_mut(call).cast());
            }
            run.is_some()
        });
        ran
    }

    /// What extensions logged since this was last called.
    pub fn take_extension_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.extensions.log)
    }

    /// Sets a component property from a RON literal, as one undo step: on the instance where
    /// the component is its own, or as a copy of the prefab's otherwise.
    pub(crate) fn set_extension_property(
        &mut self,
        entity: Entity,
        component: &str,
        property: &str,
        value: &str,
    ) -> Result<(), String> {
        let literal: PropertyLiteral =
            ron::from_str(value).map_err(|e| format!("`{value}`: {e}"))?;
        let path = self.authored_path(entity)?;
        let resolved = self.description(entity).ok_or("no such entity")?;
        let authored = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let mut after = authored.clone();
        let target = match after
            .components
            .iter()
            .position(|c| c.type_name == component)
        {
            Some(index) => index,
            None => {
                let inherited: ComponentDesc = resolved
                    .components
                    .into_iter()
                    .find(|c| c.type_name == component)
                    .ok_or_else(|| format!("the entity has no `{component}`"))?;
                after.components.push(inherited);
                after.components.len() - 1
            }
        };
        after.components[target]
            .properties
            .insert(property.to_owned(), literal);
        self.perform(
            Edit::Entity {
                path,
                before: authored,
                after,
            },
            "Extension Edit",
            None,
        )
    }
}
