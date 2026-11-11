//! The editor extension ABI (Phase 47e, ADR 0085).
//!
//! An editor extension is a library the editor loads beside the project's gameplay modules,
//! and only in the editor: a packaged game never sees it. It registers
//!
//! - **panels**, docked like the editor's own;
//! - **inspectors** for its component types, at the top of the Inspector for an entity with one;
//! - **gizmos**, lines drawn in the viewport for a selected entity with a component;
//! - **menu items**, under the Tools menu.
//!
//! It is a C ABI of its own, versioned apart from the gameplay ABI (`ackee_script_api`), which
//! it does not change: an extension's entry point is [`ENTRY_POINT`], which takes the editor's
//! [`AckeeEditorApi`] and returns an [`AckeeEditorExtensionDesc`]. The editor reloads it when
//! the library changes on disk, as it does a gameplay module, and drops what it registered when
//! the library is gone.
//!
//! Drawing is immediate-mode, through the table: a panel's function is called every frame the
//! panel shows, with a [`AckeeEditorUi`] to add widgets to. A button returns whether it was
//! clicked since the last frame, a checkbox or slider whether its value changed (and writes
//! it). Scene changes go through [`AckeeEditorApi::set_property`], one undo step each, so an
//! extension's edits undo with the editor's. MCP stays the automation path; this is for tools
//! a person uses.
//!
//! In Rust, [`editor_extension!`] writes the entry point and [`Ui`] and [`Host`] wrap the table.
//!
//! The table grows at its end, its `size` saying how far, while [`ACKEE_EDITOR_API_VERSION`]
//! stays 1: an extension built against a smaller table keeps working in a newer editor, and one
//! built against a larger table loads in an older editor and finds the entries it lacks empty
//! ([`Host::run_action`] answers that the editor is too old). Phase 84c added
//! [`AckeeEditorApi::run_action`].
#![expect(
    unsafe_code,
    reason = "a C ABI: raw pointers cross the library boundary"
)]

use std::ffi::{CStr, CString, c_char};

/// The JSON [`Host::run_action`] takes and gives, for extensions to build it with.
pub use serde_json;

/// The ABI's version: an extension built for another is refused.
pub const ACKEE_EDITOR_API_VERSION: u32 = 1;

/// The symbol every extension exports.
pub const ENTRY_POINT: &str = "ackee_editor_extension_init";

/// Widgets are added to this, inside a panel or inspector draw.
#[repr(C)]
#[derive(Debug)]
pub struct AckeeEditorUi {
    _private: [u8; 0],
}

/// The editor, for reading and editing the open scene.
#[repr(C)]
#[derive(Debug)]
pub struct AckeeEditorHost {
    _private: [u8; 0],
}

/// The editor's table.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorApi {
    pub version: u32,
    /// Its size in bytes, so later versions can grow it.
    pub size: u32,
    pub label: extern "C" fn(ui: *mut AckeeEditorUi, text: *const c_char),
    /// Whether it was clicked since the last frame.
    pub button: extern "C" fn(ui: *mut AckeeEditorUi, text: *const c_char) -> bool,
    /// Writes the new value and returns true when it was changed.
    pub checkbox:
        extern "C" fn(ui: *mut AckeeEditorUi, text: *const c_char, value: *mut bool) -> bool,
    pub slider: extern "C" fn(
        ui: *mut AckeeEditorUi,
        text: *const c_char,
        value: *mut f32,
        min: f32,
        max: f32,
    ) -> bool,
    pub separator: extern "C" fn(ui: *mut AckeeEditorUi),
    /// The selected entity's bits, 0 for none.
    pub selected: extern "C" fn(host: *mut AckeeEditorHost) -> u64,
    /// The entity's name into `out` (terminated, cut at `capacity`); its full length in bytes.
    pub entity_name: extern "C" fn(
        host: *mut AckeeEditorHost,
        entity: u64,
        out: *mut c_char,
        capacity: u32,
    ) -> u32,
    /// A component property of the entity as the scene writes it (a RON literal: `2.5`,
    /// `true`, `"text"`, `[1, 0, 0]`), into `out`; its full length, or 0 when the entity has
    /// no such component or property.
    pub get_property: extern "C" fn(
        host: *mut AckeeEditorHost,
        entity: u64,
        component: *const c_char,
        property: *const c_char,
        out: *mut c_char,
        capacity: u32,
    ) -> u32,
    /// Sets a component property from a RON literal, as one undo step. Whether it could.
    pub set_property: extern "C" fn(
        host: *mut AckeeEditorHost,
        entity: u64,
        component: *const c_char,
        property: *const c_char,
        value: *const c_char,
    ) -> bool,
    /// The entity's world position into `out` (three floats). Whether it has one.
    pub position: extern "C" fn(host: *mut AckeeEditorHost, entity: u64, out: *mut f32) -> bool,
    /// A line in the viewport this frame, in world space, in `0xRRGGBBAA`.
    pub gizmo_line:
        extern "C" fn(host: *mut AckeeEditorHost, from: *const f32, to: *const f32, rgba: u32),
    /// A line in the editor's console.
    pub log: extern "C" fn(host: *mut AckeeEditorHost, text: *const c_char),

    // ----- Phase 84c: the table's `size` grew; null in an older editor's. -----
    /// Runs one of the editor's actions with the MCP tool of the same name's arguments, as a
    /// JSON object (null or empty for none): `batch.rename`, `batch.resize`, `batch.reimport`,
    /// `vcs.status`, `vcs.locks`, `vcs.lock`, `vcs.unlock`, `vcs.checkout`,
    /// `history.begin_group` or `history.end_group`. Writes the
    /// JSON result, or `{"error": why}`, into `out` (terminated) and returns its length; when
    /// `out_len` is too small, writes nothing and returns minus the size needed, terminator
    /// included, and a call with a null `action` then writes that result again without running
    /// anything.
    pub run_action: Option<
        extern "C" fn(
            host: *mut AckeeEditorHost,
            action: *const c_char,
            args_json: *const c_char,
            out: *mut c_char,
            out_len: u32,
        ) -> i32,
    >,
}

/// The size of the table's first version (Phase 47e), before [`AckeeEditorApi::run_action`]: an
/// editor's table is at least this big.
pub const ACKEE_EDITOR_API_FIRST_SIZE: u32 =
    std::mem::offset_of!(AckeeEditorApi, run_action) as u32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorPanel {
    pub title: *const c_char,
    pub draw: extern "C" fn(ui: *mut AckeeEditorUi, host: *mut AckeeEditorHost),
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorInspector {
    /// The component type it draws, as scenes name it (`module.Type`).
    pub component: *const c_char,
    pub draw: extern "C" fn(ui: *mut AckeeEditorUi, host: *mut AckeeEditorHost, entity: u64),
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorGizmo {
    pub component: *const c_char,
    /// Called for each selected entity with the component.
    pub draw: extern "C" fn(host: *mut AckeeEditorHost, entity: u64),
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorMenuItem {
    /// Where it goes under Tools, `/` between levels: `Level/Scatter rocks`.
    pub path: *const c_char,
    pub run: extern "C" fn(host: *mut AckeeEditorHost),
}

/// What an extension registers. Its arrays and strings live as long as the library.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct AckeeEditorExtensionDesc {
    pub version: u32,
    pub name: *const c_char,
    pub panels: *const AckeeEditorPanel,
    pub panel_count: u32,
    pub inspectors: *const AckeeEditorInspector,
    pub inspector_count: u32,
    pub gizmos: *const AckeeEditorGizmo,
    pub gizmo_count: u32,
    pub menu_items: *const AckeeEditorMenuItem,
    pub menu_item_count: u32,
}

/// The entry point's type.
pub type AckeeEditorExtensionInit =
    unsafe extern "C" fn(api: *const AckeeEditorApi) -> *const AckeeEditorExtensionDesc;

// ----- The Rust side ---------------------------------------------------------------------

static API: std::sync::OnceLock<AckeeEditorApi> = std::sync::OnceLock::new();

/// Keeps the editor's table for [`Ui`] and [`Host`]; [`editor_extension!`] calls it. False for
/// another version and for a table smaller than the first version's.
///
/// # Safety
/// `api` is the table the editor passed to the entry point: null, or `size` readable bytes
/// that begin with its `version` and `size`.
pub unsafe fn set_api(api: *const AckeeEditorApi) -> bool {
    // SAFETY: the editor's table, valid for the call. Its version and size are read first;
    // then as much of it as its size says (an older editor's is shorter) is copied over a
    // zeroed table, whose entries past the first version's are nullable, so the ones an older
    // editor lacks stay null. The first version's entries are all inside the copy.
    let table = unsafe {
        let Some(&[version, size]) = api.cast::<[u32; 2]>().as_ref() else {
            return false;
        };
        if version != ACKEE_EDITOR_API_VERSION || size < ACKEE_EDITOR_API_FIRST_SIZE {
            return false;
        }
        let mut table = std::mem::MaybeUninit::<AckeeEditorApi>::zeroed();
        let length = (size as usize).min(size_of::<AckeeEditorApi>());
        std::ptr::copy_nonoverlapping(api.cast::<u8>(), table.as_mut_ptr().cast::<u8>(), length);
        table.assume_init()
    };
    // A reload is a fresh copy of the library, with its own static.
    let _ = API.set(table);
    true
}

fn api() -> &'static AckeeEditorApi {
    API.get().expect("the editor called the entry point first")
}

fn text(s: &str) -> CString {
    CString::new(s.replace('\0', "")).expect("no interior nul")
}

/// Widgets, in a panel or inspector.
#[derive(Debug)]
pub struct Ui(*mut AckeeEditorUi);

impl Ui {
    /// # Safety
    /// `ui` is the pointer the editor passed to the draw function, used only during it.
    pub unsafe fn from_raw(ui: *mut AckeeEditorUi) -> Self {
        Self(ui)
    }

    pub fn label(&mut self, s: &str) {
        (api().label)(self.0, text(s).as_ptr());
    }

    pub fn button(&mut self, s: &str) -> bool {
        (api().button)(self.0, text(s).as_ptr())
    }

    pub fn checkbox(&mut self, s: &str, value: &mut bool) -> bool {
        (api().checkbox)(self.0, text(s).as_ptr(), value)
    }

    pub fn slider(&mut self, s: &str, value: &mut f32, min: f32, max: f32) -> bool {
        (api().slider)(self.0, text(s).as_ptr(), value, min, max)
    }

    pub fn separator(&mut self) {
        (api().separator)(self.0);
    }
}

/// The editor.
#[derive(Debug)]
pub struct Host(*mut AckeeEditorHost);

fn read_string(call: impl Fn(*mut c_char, u32) -> u32) -> Option<String> {
    let mut buffer = vec![0u8; 256];
    let mut length = call(buffer.as_mut_ptr().cast(), buffer.len() as u32);
    if length as usize >= buffer.len() {
        buffer = vec![0u8; length as usize + 1];
        length = call(buffer.as_mut_ptr().cast(), buffer.len() as u32);
    }
    (length > 0).then(|| {
        CStr::from_bytes_until_nul(&buffer)
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
}

impl Host {
    /// # Safety
    /// `host` is the pointer the editor passed, used only during the call it was passed to.
    pub unsafe fn from_raw(host: *mut AckeeEditorHost) -> Self {
        Self(host)
    }

    pub fn selected(&self) -> Option<u64> {
        let bits = (api().selected)(self.0);
        (bits != 0).then_some(bits)
    }

    pub fn entity_name(&self, entity: u64) -> Option<String> {
        read_string(|out, capacity| (api().entity_name)(self.0, entity, out, capacity))
    }

    pub fn property(&self, entity: u64, component: &str, property: &str) -> Option<String> {
        let (component, property) = (text(component), text(property));
        read_string(|out, capacity| {
            (api().get_property)(
                self.0,
                entity,
                component.as_ptr(),
                property.as_ptr(),
                out,
                capacity,
            )
        })
    }

    pub fn set_property(
        &mut self,
        entity: u64,
        component: &str,
        property: &str,
        value: &str,
    ) -> bool {
        (api().set_property)(
            self.0,
            entity,
            text(component).as_ptr(),
            text(property).as_ptr(),
            text(value).as_ptr(),
        )
    }

    pub fn position(&self, entity: u64) -> Option<[f32; 3]> {
        let mut out = [0.0; 3];
        (api().position)(self.0, entity, out.as_mut_ptr()).then_some(out)
    }

    pub fn line(&mut self, from: [f32; 3], to: [f32; 3], rgba: u32) {
        (api().gizmo_line)(self.0, from.as_ptr(), to.as_ptr(), rgba);
    }

    pub fn log(&mut self, s: &str) {
        (api().log)(self.0, text(s).as_ptr());
    }

    /// Runs one of the editor's actions (Phase 84c) with the MCP tool of the same name's
    /// arguments: `batch.rename`, `batch.resize`, `batch.reimport`, `vcs.status`,
    /// `vcs.locks`, `vcs.lock`, `vcs.unlock`, `vcs.checkout`, `history.begin_group`,
    /// `history.end_group`. The result as the tool gives
    /// it, or why it was refused (also when the editor is older than the call).
    pub fn run_action(
        &mut self,
        action: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let Some(run) = api().run_action else {
            return Err("this editor is older than `run_action` (Phase 84c)".into());
        };
        let (action, args) = (text(action), text(&args.to_string()));
        let mut buffer = vec![0u8; 1024];
        let mut length = run(
            self.0,
            action.as_ptr(),
            args.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
        );
        if length < 0 {
            // The result did not fit: read it again, without running the action twice.
            buffer = vec![0u8; length.unsigned_abs() as usize];
            length = run(
                self.0,
                std::ptr::null(),
                std::ptr::null(),
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
            );
        }
        let result = usize::try_from(length)
            .ok()
            .and_then(|length| buffer.get(..length))
            .ok_or("the editor's answer did not fit")?;
        let value: serde_json::Value = serde_json::from_slice(result)
            .map_err(|error| format!("the editor's answer is not JSON: {error}"))?;
        match value.get("error").and_then(serde_json::Value::as_str) {
            Some(why) => Err(why.to_owned()),
            None => Ok(value),
        }
    }
}

// SAFETY: the tables an extension hands the editor hold pointers to its static strings and
// arrays, never written, so they can sit in statics.
unsafe impl Sync for AckeeEditorPanel {}
// SAFETY: as above.
unsafe impl Sync for AckeeEditorInspector {}
// SAFETY: as above.
unsafe impl Sync for AckeeEditorGizmo {}
// SAFETY: as above.
unsafe impl Sync for AckeeEditorMenuItem {}
// SAFETY: as above.
unsafe impl Sync for AckeeEditorExtensionDesc {}

/// Writes an extension's entry point. Each list is `"name" => function`, the functions
/// taking `(&mut Ui, &mut Host)` for a panel, `(&mut Ui, &mut Host, entity)` for an inspector,
/// `(&mut Host, entity)` for a gizmo and `(&mut Host)` for a menu item.
///
/// ```ignore
/// ackee_editor_api::editor_extension! {
///     name: "level_tools",
///     panels: ["Spawner" => spawner_panel],
///     inspectors: ["tools.Spawner" => spawner_inspector],
///     gizmos: ["tools.Spawner" => spawner_gizmo],
///     menu_items: ["Level/Reset spawners" => reset],
/// }
/// ```
#[macro_export]
macro_rules! editor_extension {
    (
        name: $name:literal,
        panels: [$($panel_title:literal => $panel:path),* $(,)?],
        inspectors: [$($inspector_component:literal => $inspector:path),* $(,)?],
        gizmos: [$($gizmo_component:literal => $gizmo:path),* $(,)?],
        menu_items: [$($item_path:literal => $item:path),* $(,)?] $(,)?
    ) => {
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn ackee_editor_extension_init(
            api: *const $crate::AckeeEditorApi,
        ) -> *const $crate::AckeeEditorExtensionDesc {
            // SAFETY: the editor's table, passed to this entry point.
            if !unsafe { $crate::set_api(api) } {
                return std::ptr::null();
            }
            static PANELS: &[$crate::AckeeEditorPanel] = &[$(
                $crate::AckeeEditorPanel {
                    title: concat!($panel_title, "\0").as_ptr().cast(),
                    draw: {
                        extern "C" fn draw(ui: *mut $crate::AckeeEditorUi, host: *mut $crate::AckeeEditorHost) {
                            // SAFETY: the editor's pointers, for this call.
                            let (mut ui, mut host) = unsafe { ($crate::Ui::from_raw(ui), $crate::Host::from_raw(host)) };
                            $panel(&mut ui, &mut host);
                        }
                        draw
                    },
                }
            ),*];
            static INSPECTORS: &[$crate::AckeeEditorInspector] = &[$(
                $crate::AckeeEditorInspector {
                    component: concat!($inspector_component, "\0").as_ptr().cast(),
                    draw: {
                        extern "C" fn draw(ui: *mut $crate::AckeeEditorUi, host: *mut $crate::AckeeEditorHost, entity: u64) {
                            // SAFETY: the editor's pointers, for this call.
                            let (mut ui, mut host) = unsafe { ($crate::Ui::from_raw(ui), $crate::Host::from_raw(host)) };
                            $inspector(&mut ui, &mut host, entity);
                        }
                        draw
                    },
                }
            ),*];
            static GIZMOS: &[$crate::AckeeEditorGizmo] = &[$(
                $crate::AckeeEditorGizmo {
                    component: concat!($gizmo_component, "\0").as_ptr().cast(),
                    draw: {
                        extern "C" fn draw(host: *mut $crate::AckeeEditorHost, entity: u64) {
                            // SAFETY: the editor's pointer, for this call.
                            let mut host = unsafe { $crate::Host::from_raw(host) };
                            $gizmo(&mut host, entity);
                        }
                        draw
                    },
                }
            ),*];
            static MENU_ITEMS: &[$crate::AckeeEditorMenuItem] = &[$(
                $crate::AckeeEditorMenuItem {
                    path: concat!($item_path, "\0").as_ptr().cast(),
                    run: {
                        extern "C" fn run(host: *mut $crate::AckeeEditorHost) {
                            // SAFETY: the editor's pointer, for this call.
                            let mut host = unsafe { $crate::Host::from_raw(host) };
                            $item(&mut host);
                        }
                        run
                    },
                }
            ),*];
            static DESC: $crate::AckeeEditorExtensionDesc = $crate::AckeeEditorExtensionDesc {
                version: $crate::ACKEE_EDITOR_API_VERSION,
                name: concat!($name, "\0").as_ptr().cast(),
                panels: PANELS.as_ptr(),
                panel_count: PANELS.len() as u32,
                inspectors: INSPECTORS.as_ptr(),
                inspector_count: INSPECTORS.len() as u32,
                gizmos: GIZMOS.as_ptr(),
                gizmo_count: GIZMOS.len() as u32,
                menu_items: MENU_ITEMS.as_ptr(),
                menu_item_count: MENU_ITEMS.len() as u32,
            };
            &DESC
        }
    };
}
