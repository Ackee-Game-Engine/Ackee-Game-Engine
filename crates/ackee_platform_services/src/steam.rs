//! Steamworks through `ackee_steam`, a C shim loaded at run time (ADR 0082).
//!
//! The shim (`crates/ackee_steam`) is built against Valve's Steamworks SDK where
//! `STEAMWORKS_SDK` names it, and as a stub that says so everywhere else; nothing of Valve's is
//! in this repository. It is looked for in the directory the game names (the player names its
//! own); a caller that names none has it looked for beside the executable, then (for test
//! binaries in `target/<profile>/deps`) in the profile directory.
//! Valve's own `steam_api64.dll` (`libsteam_api.so`) goes beside it, from the SDK, and Steam
//! must be running: any of that missing leaves the game on the null backend, with the reason.
//! The shim delay-loads Valve's library on Windows and looks for it beside itself first, so a
//! missing `steam_api64.dll` is reported as that rather than as the shim failing to load.
#![expect(
    unsafe_code,
    reason = "the Steam shim is loaded and called through FFI"
)]

use std::ffi::{CString, c_char};
use std::path::{Path, PathBuf};

use libloading::Library;

use crate::{
    AuthState, AuthTickets, Controller, ControllerInput, ControllerKind, LeaderboardEntry, Lobby,
    LobbyDistance, LobbyListing, LobbyQuery, LobbyValue, OverlayPage, PlatformServices, ScoreRange,
    TriggerFeel, WorkshopItem, WorkshopState, WorkshopStatus, WorkshopUpload,
};

/// The shim interface this engine speaks; a shim reporting another is not used. 2 since
/// 2026-10-10 (Phase 61): `cloud_delete`, `lobby_set_owner`, and Steamworks SDK 1.65; 3 since
/// Phase 44f: the DLC functions (ADR 0103); 4 since Phase 69: restarting through Steam,
/// leaderboard downloads, lobby search and auth tickets.
pub const INTERFACE: u32 = 4;

/// The shim's file name on this platform.
pub fn library_name() -> String {
    format!(
        "{}ackee_steam{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Where the shim is looked for, in order: only in the directory the game names, if it names
/// one (the player names its own), so what a game loads never depends on what else is beside
/// the process that runs it.
fn candidates(dir: Option<&Path>) -> Vec<PathBuf> {
    let name = library_name();
    if let Some(dir) = dir {
        return vec![dir.join(&name)];
    }
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        out.push(exe_dir.join(&name));
        if exe_dir.ends_with("deps")
            && let Some(profile) = exe_dir.parent()
        {
            out.push(profile.join(&name));
        }
    }
    out
}

type Text = *const c_char;

/// The shim's entry points (`crates/ackee_steam/include/ackee_steam.h`).
struct Api {
    shutdown: unsafe extern "C" fn(),
    run_callbacks: unsafe extern "C" fn(),
    user_name: unsafe extern "C" fn(*mut c_char, usize) -> usize,
    achievement_set: unsafe extern "C" fn(Text) -> i32,
    achievement_get: unsafe extern "C" fn(Text, *mut i32) -> i32,
    achievement_clear: unsafe extern "C" fn(Text) -> i32,
    stat_set: unsafe extern "C" fn(Text, f64) -> i32,
    stat_get: unsafe extern "C" fn(Text, *mut f64) -> i32,
    stats_store: unsafe extern "C" fn() -> i32,
    leaderboard_submit: unsafe extern "C" fn(Text, i64) -> i32,
    presence_set: unsafe extern "C" fn(Text, Text) -> i32,
    presence_clear: unsafe extern "C" fn(),
    cloud_write: unsafe extern "C" fn(Text, *const u8, usize) -> i32,
    cloud_size: unsafe extern "C" fn(Text) -> i64,
    cloud_read: unsafe extern "C" fn(Text, *mut u8, usize) -> i32,
    cloud_count: unsafe extern "C" fn() -> u32,
    cloud_name: unsafe extern "C" fn(u32, *mut c_char, usize) -> usize,
    cloud_delete: unsafe extern "C" fn(Text) -> i32,
    overlay_active: unsafe extern "C" fn() -> i32,
    overlay_open: unsafe extern "C" fn(Text) -> i32,
    dlc_installed: unsafe extern "C" fn(u32) -> i32,
    store_open: unsafe extern "C" fn(u32, i32) -> i32,
    dlc_take_installed: unsafe extern "C" fn() -> u32,
    lobby_create: unsafe extern "C" fn(u32, i32) -> u64,
    lobby_join: unsafe extern "C" fn(u64) -> i32,
    lobby_leave: unsafe extern "C" fn(),
    lobby_current: unsafe extern "C" fn() -> u64,
    lobby_member_count: unsafe extern "C" fn() -> u32,
    lobby_member_name: unsafe extern "C" fn(u32, *mut c_char, usize) -> usize,
    lobby_owner_name: unsafe extern "C" fn(*mut c_char, usize) -> usize,
    lobby_max_members: unsafe extern "C" fn() -> u32,
    lobby_data_get: unsafe extern "C" fn(Text, *mut c_char, usize) -> usize,
    lobby_data_set: unsafe extern "C" fn(Text, Text) -> i32,
    lobby_set_owner: unsafe extern "C" fn(u64) -> i32,
    invite_overlay: unsafe extern "C" fn() -> i32,
    take_invite: unsafe extern "C" fn() -> u64,
    relay_send: unsafe extern "C" fn(u64, *const u8, usize, i32) -> i32,
    relay_receive: unsafe extern "C" fn(*mut u64, *mut u8, usize) -> usize,
    self_id: unsafe extern "C" fn() -> u64,
    lobby_owner_id: unsafe extern "C" fn() -> u64,
    // Interface 4 (Phase 69b and 69c).
    leaderboard_request: unsafe extern "C" fn(Text, i32, i32, i32) -> i32,
    leaderboard_count: unsafe extern "C" fn(Text) -> i32,
    leaderboard_entry:
        unsafe extern "C" fn(Text, u32, *mut i32, *mut i64, *mut c_char, usize) -> usize,
    lobby_filter_text: unsafe extern "C" fn(Text, Text, i32),
    lobby_filter_number: unsafe extern "C" fn(Text, i64, i32),
    lobby_filter_slots: unsafe extern "C" fn(u32),
    lobby_filter_distance: unsafe extern "C" fn(i32),
    lobby_filter_count: unsafe extern "C" fn(u32),
    lobby_search: unsafe extern "C" fn() -> i32,
    lobby_result: unsafe extern "C" fn(u32) -> u64,
    lobby_result_members: unsafe extern "C" fn(u64) -> u32,
    lobby_result_max: unsafe extern "C" fn(u64) -> u32,
    lobby_result_data_count: unsafe extern "C" fn(u64) -> u32,
    lobby_result_data:
        unsafe extern "C" fn(u64, u32, *mut c_char, usize, *mut c_char, usize) -> i32,
    auth_ticket: unsafe extern "C" fn(*mut u8, usize) -> usize,
    auth_begin: unsafe extern "C" fn(u64, *const u8, usize) -> i32,
    auth_poll: unsafe extern "C" fn(u64) -> i32,
    auth_end: unsafe extern "C" fn(u64),
}

/// The Workshop's entry points (ADR 0165): optional, since a shim built before them lacks them.
struct WorkshopApi {
    publish: unsafe extern "C" fn(u64, Text, Text, Text, Text, i32, Text) -> i32,
    status: unsafe extern "C" fn(*mut u64, *mut u64, *mut u64) -> i32,
    subscribe: unsafe extern "C" fn(u64, i32) -> i32,
    items: unsafe extern "C" fn(*mut u64, u32) -> u32,
    item_state: unsafe extern "C" fn(u64) -> u32,
    item_folder: unsafe extern "C" fn(u64, *mut c_char, usize) -> usize,
    open: unsafe extern "C" fn(u64) -> i32,
}

/// Steam Input's entry points (Phase 60b): optional, since a shim built before them lacks them.
struct InputApi {
    run_frame: unsafe extern "C" fn(),
    controllers: unsafe extern "C" fn(*mut u64, u32) -> u32,
    kind: unsafe extern "C" fn(u64) -> i32,
    action_set: unsafe extern "C" fn(u64, Text) -> i32,
    digital: unsafe extern "C" fn(u64, Text) -> i32,
    analog: unsafe extern "C" fn(u64, Text, *mut f32, *mut f32) -> i32,
    glyph: unsafe extern "C" fn(u64, Text, *mut c_char, usize) -> usize,
    on_deck: unsafe extern "C" fn() -> i32,
    motion: unsafe extern "C" fn(u64, *mut f32) -> i32,
    capabilities: unsafe extern "C" fn(u64) -> u32,
    rumble: unsafe extern "C" fn(u64, f32, f32),
    trigger: unsafe extern "C" fn(u64, i32, i32, f32, f32, f32, f32) -> i32,
    haptic: unsafe extern "C" fn(u64, i32, f32, f32) -> i32,
}

/// The loaded shim, shared by the services and their relay.
struct Shim {
    api: Api,
    input: Option<InputApi>,
    workshop: Option<WorkshopApi>,
    /// Kept loaded for as long as `api`'s pointers are used.
    _library: Library,
}

/// Steam, through the shim. See the module's documentation.
pub struct SteamServices {
    shim: std::sync::Arc<Shim>,
    /// Steam Input, when the shim has it and the game has it on.
    input: Option<SteamInput>,
    /// The lobby data keys set or read, so [`PlatformServices::lobby`] can list them.
    lobby_keys: std::collections::BTreeSet<String>,
}

impl std::fmt::Debug for SteamServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamServices").finish_non_exhaustive()
    }
}

fn c(text: &str) -> CString {
    CString::new(text.replace('\0', "")).expect("no NULs left")
}

/// Calls a shim function that writes a string into a buffer and returns its full length.
fn text(mut read: impl FnMut(*mut c_char, usize) -> usize) -> String {
    let mut buffer = vec![0u8; 256];
    let length = read(buffer.as_mut_ptr().cast(), buffer.len());
    if length >= buffer.len() {
        buffer = vec![0u8; length + 1];
        read(buffer.as_mut_ptr().cast(), buffer.len());
    }
    buffer.truncate(length.min(buffer.len()));
    String::from_utf8_lossy(&buffer).into_owned()
}

/// Whether a game should ask Steam to restart it (Phase 69b): a release build of a game with a
/// Steam app id, run with a window. Debug builds, headless runs and tests never are, so a
/// developer's run is not taken over by Steam.
pub fn should_check_restart(release: bool, headless: bool, app_id: Option<u32>) -> bool {
    release && !headless && app_id.is_some()
}

/// `SteamAPI_RestartAppIfNecessary` through the shim, before Steam is started: `Ok(true)` when
/// the game was started outside Steam and Steam is starting it again, so this copy must quit;
/// `Ok(false)` to carry on (started by Steam, a `steam_appid.txt` beside it, or no Valve library
/// to ask). An error when there is no usable shim, which the game carries on without (it will
/// be on the null backend, saying why).
pub fn restart_if_necessary(app_id: u32, dir: Option<&Path>) -> Result<bool, String> {
    let candidates = candidates(dir);
    let path = candidates
        .iter()
        .find(|p| p.is_file())
        .ok_or_else(|| format!("no {} beside the game", library_name()))?;
    // SAFETY: loading the shim runs its initializers, which do nothing but set statics.
    let library = unsafe { Library::new(path) }
        .map_err(|e| format!("cannot load `{}`: {e}", path.display()))?;
    // SAFETY: the shim exports these with the types `ackee_steam.h` gives them.
    let interface: libloading::Symbol<unsafe extern "C" fn() -> u32> =
        unsafe { library.get(b"ackee_steam_interface\0") }.map_err(|e| e.to_string())?;
    // SAFETY: a plain call.
    if unsafe { interface() } != INTERFACE {
        return Err(format!(
            "`{}` does not speak shim interface {INTERFACE}",
            path.display()
        ));
    }
    // SAFETY: as above.
    let restart: libloading::Symbol<unsafe extern "C" fn(u32) -> i32> =
        unsafe { library.get(b"ackee_steam_restart_app_if_necessary\0") }
            .map_err(|e| e.to_string())?;
    // SAFETY: a plain call, before Steam is started.
    Ok(unsafe { restart(app_id) } == 1)
}

impl SteamServices {
    /// Loads the shim, checks it, and starts Steam for the game `app_id`. The reason when any
    /// of it fails.
    pub fn load(app_id: u32, dir: Option<&Path>) -> Result<Self, String> {
        let candidates = candidates(dir);
        let path = candidates
            .iter()
            .find(|p| p.is_file())
            .ok_or_else(|| format!("no {} beside the game", library_name()))?;
        Self::load_from(app_id, path)
    }

    /// As [`SteamServices::load`], from the shim at `path` and nowhere else.
    pub fn load_from(app_id: u32, path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!("no {}", path.display()));
        }
        // SAFETY: loading the shim runs its initializers, which do nothing but set statics.
        let library = unsafe { Library::new(path) }
            .map_err(|e| format!("cannot load `{}`: {e}", path.display()))?;
        macro_rules! symbol {
            ($name:literal) => {
                // SAFETY: the shim exports these with the types `ackee_steam.h` gives them.
                *unsafe { library.get(concat!("ackee_steam_", $name, "\0").as_bytes()) }.map_err(
                    |e| format!("`{}` has no ackee_steam_{}: {e}", path.display(), $name),
                )?
            };
        }
        let interface: unsafe extern "C" fn() -> u32 = symbol!("interface");
        // SAFETY: a plain call.
        let found = unsafe { interface() };
        if found == 0 {
            return Err(format!(
                "`{}` was built without the Steamworks SDK (set STEAMWORKS_SDK and rebuild ackee_steam)",
                path.display()
            ));
        }
        if found != INTERFACE {
            return Err(format!(
                "`{}` speaks shim interface {found}, this engine {INTERFACE}",
                path.display()
            ));
        }
        // Every entry point is found before Steam is started, so a shim that lacks one never
        // leaves Steam running with nothing to shut it down.
        let init: unsafe extern "C" fn(u32, *mut c_char, usize) -> i32 = symbol!("init");
        let api = Api {
            shutdown: symbol!("shutdown"),
            run_callbacks: symbol!("run_callbacks"),
            user_name: symbol!("user_name"),
            achievement_set: symbol!("achievement_set"),
            achievement_get: symbol!("achievement_get"),
            achievement_clear: symbol!("achievement_clear"),
            stat_set: symbol!("stat_set"),
            stat_get: symbol!("stat_get"),
            stats_store: symbol!("stats_store"),
            leaderboard_submit: symbol!("leaderboard_submit"),
            presence_set: symbol!("presence_set"),
            presence_clear: symbol!("presence_clear"),
            cloud_write: symbol!("cloud_write"),
            cloud_size: symbol!("cloud_size"),
            cloud_read: symbol!("cloud_read"),
            cloud_count: symbol!("cloud_count"),
            cloud_name: symbol!("cloud_name"),
            cloud_delete: symbol!("cloud_delete"),
            overlay_active: symbol!("overlay_active"),
            overlay_open: symbol!("overlay_open"),
            dlc_installed: symbol!("dlc_installed"),
            store_open: symbol!("store_open"),
            dlc_take_installed: symbol!("dlc_take_installed"),
            lobby_create: symbol!("lobby_create"),
            lobby_join: symbol!("lobby_join"),
            lobby_leave: symbol!("lobby_leave"),
            lobby_current: symbol!("lobby_current"),
            lobby_member_count: symbol!("lobby_member_count"),
            lobby_member_name: symbol!("lobby_member_name"),
            lobby_owner_name: symbol!("lobby_owner_name"),
            lobby_max_members: symbol!("lobby_max_members"),
            lobby_data_get: symbol!("lobby_data_get"),
            lobby_data_set: symbol!("lobby_data_set"),
            lobby_set_owner: symbol!("lobby_set_owner"),
            invite_overlay: symbol!("invite_overlay"),
            take_invite: symbol!("take_invite"),
            relay_send: symbol!("relay_send"),
            relay_receive: symbol!("relay_receive"),
            self_id: symbol!("self_id"),
            lobby_owner_id: symbol!("lobby_owner_id"),
            leaderboard_request: symbol!("leaderboard_request"),
            leaderboard_count: symbol!("leaderboard_count"),
            leaderboard_entry: symbol!("leaderboard_entry"),
            lobby_filter_text: symbol!("lobby_filter_text"),
            lobby_filter_number: symbol!("lobby_filter_number"),
            lobby_filter_slots: symbol!("lobby_filter_slots"),
            lobby_filter_distance: symbol!("lobby_filter_distance"),
            lobby_filter_count: symbol!("lobby_filter_count"),
            lobby_search: symbol!("lobby_search"),
            lobby_result: symbol!("lobby_result"),
            lobby_result_members: symbol!("lobby_result_members"),
            lobby_result_max: symbol!("lobby_result_max"),
            lobby_result_data_count: symbol!("lobby_result_data_count"),
            lobby_result_data: symbol!("lobby_result_data"),
            auth_ticket: symbol!("auth_ticket"),
            auth_begin: symbol!("auth_begin"),
            auth_poll: symbol!("auth_poll"),
            auth_end: symbol!("auth_end"),
        };
        let mut error = vec![0u8; 512];
        // SAFETY: the buffer is writable for its length.
        if unsafe { init(app_id, error.as_mut_ptr().cast(), error.len()) } != 1 {
            let end = error.iter().position(|&b| b == 0).unwrap_or(error.len());
            return Err(format!(
                "Steam did not start: {}",
                String::from_utf8_lossy(&error[..end])
            ));
        }
        // Steam Input: a shim from before Phase 60 lacks it, and a game with Steam Input off
        // for it gets 0 from `input_init`; either way pads come through gilrs.
        macro_rules! optional {
            ($name:literal) => {
                // SAFETY: the shim exports these with the types `ackee_steam.h` gives them.
                unsafe { library.get(concat!("ackee_steam_", $name, "\0").as_bytes()) }
                    .ok()
                    .map(|symbol| *symbol)
            };
        }
        let input_init: Option<unsafe extern "C" fn() -> i32> = optional!("input_init");
        let input = (|| {
            Some(InputApi {
                run_frame: optional!("input_run_frame")?,
                controllers: optional!("input_controllers")?,
                kind: optional!("input_kind")?,
                action_set: optional!("input_action_set")?,
                digital: optional!("input_digital")?,
                analog: optional!("input_analog")?,
                glyph: optional!("input_glyph")?,
                on_deck: optional!("input_on_deck")?,
                motion: optional!("input_motion")?,
                capabilities: optional!("input_capabilities")?,
                rumble: optional!("input_rumble")?,
                trigger: optional!("input_trigger")?,
                haptic: optional!("input_haptic")?,
            })
        })()
        // SAFETY: a plain call, after Steam started.
        .filter(|_| input_init.is_some_and(|init| unsafe { init() } == 1));
        let has_input = input.is_some();
        let workshop = (|| {
            Some(WorkshopApi {
                publish: optional!("workshop_publish")?,
                status: optional!("workshop_status")?,
                subscribe: optional!("workshop_subscribe")?,
                items: optional!("workshop_items")?,
                item_state: optional!("workshop_item_state")?,
                item_folder: optional!("workshop_item_folder")?,
                open: optional!("workshop_open")?,
            })
        })();
        let shim = std::sync::Arc::new(Shim {
            api,
            input,
            workshop,
            _library: library,
        });
        Ok(Self {
            input: has_input.then(|| SteamInput {
                shim: shim.clone(),
                controllers: Vec::new(),
            }),
            shim,
            lobby_keys: Default::default(),
        })
    }
}

impl Drop for SteamServices {
    fn drop(&mut self) {
        // SAFETY: Steam was started by `load`.
        unsafe { (self.shim.api.shutdown)() };
    }
}

/// Steam Input through the shim (Phase 60b). See [`crate::controllers`].
pub struct SteamInput {
    shim: std::sync::Arc<Shim>,
    controllers: Vec<Controller>,
}

impl std::fmt::Debug for SteamInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamInput")
            .field("controllers", &self.controllers)
            .finish_non_exhaustive()
    }
}

impl SteamInput {
    fn api(&self) -> &InputApi {
        self.shim
            .input
            .as_ref()
            .expect("made only with Steam Input")
    }
}

fn kind(code: i32) -> ControllerKind {
    match code {
        1 => ControllerKind::Xbox,
        2 => ControllerKind::PlayStation,
        3 => ControllerKind::Switch,
        4 => ControllerKind::SteamController,
        5 => ControllerKind::SteamDeck,
        _ => ControllerKind::Other,
    }
}

impl ControllerInput for SteamInput {
    fn update(&mut self) {
        let api = self.api();
        let mut handles = [0u64; 16];
        // SAFETY: plain calls; the buffer holds 16 handles.
        let count = unsafe {
            (api.run_frame)();
            (api.controllers)(handles.as_mut_ptr(), handles.len() as u32)
        } as usize;
        self.controllers = handles[..count.min(handles.len())]
            .iter()
            .map(|&handle| Controller {
                handle,
                // SAFETY: a plain call.
                kind: kind(unsafe { (api.kind)(handle) }),
            })
            .collect();
    }

    fn controllers(&self) -> Vec<Controller> {
        self.controllers.clone()
    }

    fn activate_action_set(&mut self, controller: u64, set: &str) -> bool {
        let set = c(set);
        // SAFETY: the name is NUL-terminated.
        unsafe { (self.api().action_set)(controller, set.as_ptr()) == 1 }
    }

    fn digital(&self, controller: u64, action: &str) -> bool {
        let action = c(action);
        // SAFETY: the name is NUL-terminated.
        unsafe { (self.api().digital)(controller, action.as_ptr()) == 1 }
    }

    fn analog(&self, controller: u64, action: &str) -> [f32; 2] {
        let action = c(action);
        let (mut x, mut y) = (0.0, 0.0);
        // SAFETY: the name is NUL-terminated and the outputs writable.
        unsafe { (self.api().analog)(controller, action.as_ptr(), &mut x, &mut y) };
        [x, y]
    }

    fn glyph(&self, controller: u64, action: &str) -> Option<String> {
        let action = c(action);
        let path = text(|out, len| {
            // SAFETY: the name is NUL-terminated and the buffer writable for `len`.
            unsafe { (self.api().glyph)(controller, action.as_ptr(), out, len) }
        });
        (!path.is_empty()).then_some(path)
    }

    fn on_deck(&self) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.api().on_deck)() == 1 }
    }

    fn motion(&self, controller: u64) -> Option<([f32; 3], [f32; 3])> {
        let mut out = [0.0f32; 6];
        // SAFETY: the buffer holds six floats.
        (unsafe { (self.api().motion)(controller, out.as_mut_ptr()) } == 1)
            .then(|| ([out[0], out[1], out[2]], [out[3], out[4], out[5]]))
    }

    fn capabilities(&self, controller: u64) -> u32 {
        // SAFETY: a plain call.
        unsafe { (self.api().capabilities)(controller) }
    }

    fn rumble(&mut self, controller: u64, strong: f32, weak: f32) {
        // SAFETY: a plain call.
        unsafe { (self.api().rumble)(controller, strong, weak) };
    }

    fn trigger_effect(&mut self, controller: u64, right: bool, feel: TriggerFeel) {
        let (mode, start, end, strength, frequency) = match feel {
            TriggerFeel::Off => (0, 0.0, 0.0, 0.0, 0.0),
            TriggerFeel::Feedback { start, strength } => (1, start, 0.0, strength, 0.0),
            TriggerFeel::Weapon {
                start,
                end,
                strength,
            } => (2, start, end, strength, 0.0),
            TriggerFeel::Vibration {
                start,
                strength,
                frequency,
            } => (3, start, 0.0, strength, frequency),
        };
        // SAFETY: a plain call.
        unsafe {
            (self.api().trigger)(
                controller,
                i32::from(right),
                mode,
                start,
                end,
                strength,
                frequency,
            )
        };
    }

    fn haptic_pulse(&mut self, controller: u64, right: bool, strength: f32, seconds: f32) {
        // SAFETY: a plain call.
        unsafe { (self.api().haptic)(controller, i32::from(right), strength, seconds) };
    }
}

// SAFETY: the shim's functions are called from the main thread only (the trait's contract);
// the pointers themselves are plain addresses into a library this value keeps loaded.
unsafe impl Send for Shim {}
// SAFETY: as above.
unsafe impl Sync for Shim {}

/// Steam Datagram Relay through the shim: datagrams to and from players by Steam id (Phase 44c).
pub struct SteamRelay {
    shim: std::sync::Arc<Shim>,
}

impl std::fmt::Debug for SteamRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamRelay").finish_non_exhaustive()
    }
}

impl crate::DatagramRelay for SteamRelay {
    fn self_id(&self) -> u64 {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.self_id)() }
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        // Unreliable: the transport above resends what must arrive.
        // SAFETY: the packet is readable for its length.
        unsafe { (self.shim.api.relay_send)(to, packet.as_ptr(), packet.len(), 0) };
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        let mut from = 0;
        let mut buffer = vec![0u8; 2048];
        // SAFETY: a writable buffer and sender.
        let length =
            unsafe { (self.shim.api.relay_receive)(&mut from, buffer.as_mut_ptr(), buffer.len()) };
        // Nothing, or longer than any packet the transport makes: not one of ours.
        if length == 0 || length > buffer.len() {
            return None;
        }
        buffer.truncate(length);
        Some((from, buffer))
    }
}

impl PlatformServices for SteamServices {
    fn controller_input(&mut self) -> Option<&mut dyn ControllerInput> {
        self.input.as_mut().map(|i| i as &mut dyn ControllerInput)
    }

    fn backend(&self) -> &str {
        "steam"
    }
    fn user_name(&self) -> Option<String> {
        // SAFETY: `text` passes a buffer writable for its length.
        Some(text(|out, len| unsafe {
            (self.shim.api.user_name)(out, len)
        }))
    }
    fn update(&mut self) {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.run_callbacks)() };
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        // SAFETY: a NUL-terminated string valid for the call.
        unsafe { (self.shim.api.achievement_set)(c(id).as_ptr()) == 1 }
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        let mut unlocked = 0;
        // SAFETY: as above, and a writable flag.
        (unsafe { (self.shim.api.achievement_get)(c(id).as_ptr(), &mut unlocked) } == 1)
            .then_some(unlocked != 0)
    }
    fn clear_achievement(&mut self, id: &str) -> bool {
        // SAFETY: as above.
        unsafe { (self.shim.api.achievement_clear)(c(id).as_ptr()) == 1 }
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        // SAFETY: as above.
        value.is_finite() && unsafe { (self.shim.api.stat_set)(c(name).as_ptr(), value) == 1 }
    }
    fn stat(&self, name: &str) -> Option<f64> {
        let mut value = 0.0;
        // SAFETY: as above.
        (unsafe { (self.shim.api.stat_get)(c(name).as_ptr(), &mut value) } == 1).then_some(value)
    }
    fn store_stats(&mut self) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.stats_store)() == 1 }
    }
    fn submit_score(&mut self, board: &str, score: i64) -> bool {
        // SAFETY: as above.
        unsafe { (self.shim.api.leaderboard_submit)(c(board).as_ptr(), score) == 1 }
    }
    fn scores(&self, board: &str) -> Option<Vec<LeaderboardEntry>> {
        let name = c(board);
        // SAFETY: a NUL-terminated name.
        let count = unsafe { (self.shim.api.leaderboard_count)(name.as_ptr()) };
        let count = u32::try_from(count).ok()?;
        Some(
            (0..count)
                .map(|index| {
                    let (mut rank, mut score) = (0i32, 0i64);
                    let user = text(|out, len| {
                        // SAFETY: the name is NUL-terminated, the outputs writable, the buffer
                        // writable for `len`.
                        unsafe {
                            (self.shim.api.leaderboard_entry)(
                                name.as_ptr(),
                                index,
                                &mut rank,
                                &mut score,
                                out,
                                len,
                            )
                        }
                    });
                    LeaderboardEntry {
                        rank: u32::try_from(rank).unwrap_or(0),
                        user,
                        score,
                    }
                })
                .collect(),
        )
    }
    fn request_scores(&mut self, board: &str, range: ScoreRange) -> bool {
        let clamp = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let (kind, start, end) = match range {
            ScoreRange::Top { first, last } => (0, clamp(first.max(1)), clamp(last)),
            ScoreRange::AroundPlayer { before, after } => (1, -clamp(before), clamp(after)),
            ScoreRange::Friends => (2, 0, 0),
        };
        // SAFETY: a NUL-terminated name.
        unsafe { (self.shim.api.leaderboard_request)(c(board).as_ptr(), kind, start, end) == 1 }
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        // SAFETY: as above.
        unsafe { (self.shim.api.presence_set)(c(key).as_ptr(), c(value).as_ptr()) == 1 }
    }
    fn clear_presence(&mut self) {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.presence_clear)() };
    }
    fn cloud_write(&mut self, name: &str, data: &[u8]) -> bool {
        // SAFETY: the data is readable for its length.
        unsafe { (self.shim.api.cloud_write)(c(name).as_ptr(), data.as_ptr(), data.len()) == 1 }
    }
    fn cloud_read(&self, name: &str) -> Option<Vec<u8>> {
        let name = c(name);
        // SAFETY: as above.
        let size = usize::try_from(unsafe { (self.shim.api.cloud_size)(name.as_ptr()) }).ok()?;
        let mut data = vec![0u8; size];
        // SAFETY: the buffer is writable for its length.
        (unsafe { (self.shim.api.cloud_read)(name.as_ptr(), data.as_mut_ptr(), size) } == 1)
            .then_some(data)
    }
    fn cloud_delete(&mut self, name: &str) -> bool {
        // SAFETY: as above.
        unsafe { (self.shim.api.cloud_delete)(c(name).as_ptr()) == 1 }
    }
    fn cloud_files(&self) -> Vec<String> {
        // SAFETY: a plain call.
        let count = unsafe { (self.shim.api.cloud_count)() };
        (0..count)
            // SAFETY: `text` passes a buffer writable for its length.
            .map(|i| text(|out, len| unsafe { (self.shim.api.cloud_name)(i, out, len) }))
            .collect()
    }
    fn overlay_active(&self) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.overlay_active)() == 1 }
    }
    fn open_overlay(&mut self, page: OverlayPage) -> bool {
        // SAFETY: as above.
        unsafe { (self.shim.api.overlay_open)(c(page.steam_name()).as_ptr()) == 1 }
    }
    fn dlc_owned(&self, app_id: u32) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.dlc_installed)(app_id) == 1 }
    }
    fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.store_open)(app_id, i32::from(add_to_cart)) == 1 }
    }
    fn take_dlc_installed(&mut self) -> Option<u32> {
        // SAFETY: a plain call.
        let app_id = unsafe { (self.shim.api.dlc_take_installed)() };
        (app_id != 0).then_some(app_id)
    }
    fn workshop_publish(&mut self, upload: &WorkshopUpload) -> bool {
        let (Some(api), Some(folder)) = (&self.shim.workshop, upload.folder.to_str()) else {
            return false;
        };
        let tag = upload.tags.first().map_or("", String::as_str);
        // SAFETY: NUL-terminated strings, which the shim copies.
        let begun = unsafe {
            (api.publish)(
                upload.item,
                c(folder).as_ptr(),
                c(&upload.title).as_ptr(),
                c(&upload.description).as_ptr(),
                c(tag).as_ptr(),
                i32::try_from(upload.visibility).unwrap_or(2),
                c(&upload.note).as_ptr(),
            )
        };
        begun == 1
    }
    fn workshop_status(&self) -> Option<WorkshopStatus> {
        let api = self.shim.workshop.as_ref()?;
        let (mut item, mut bytes_sent, mut bytes) = (0, 0, 0);
        // SAFETY: each pointer is writable for a number.
        let state = unsafe { (api.status)(&mut item, &mut bytes_sent, &mut bytes) };
        Some(WorkshopStatus {
            state: match state {
                0 => WorkshopState::Idle,
                1 => WorkshopState::Working,
                2 => WorkshopState::Done,
                4 => WorkshopState::NeedsAgreement,
                _ => WorkshopState::Failed,
            },
            item,
            bytes_sent,
            bytes,
        })
    }
    fn workshop_subscribe(&mut self, item: u64, on: bool) -> bool {
        // SAFETY: a plain call.
        (self.shim.workshop.as_ref())
            .is_some_and(|api| unsafe { (api.subscribe)(item, i32::from(on)) } == 1)
    }
    fn workshop_items(&self) -> Vec<WorkshopItem> {
        let Some(api) = &self.shim.workshop else {
            return Vec::new();
        };
        // SAFETY: nothing is written at a capacity of 0.
        let count = unsafe { (api.items)(std::ptr::null_mut(), 0) };
        let mut items = vec![0u64; count as usize];
        // SAFETY: `items` is writable for `count` numbers.
        let found = unsafe { (api.items)(items.as_mut_ptr(), count) };
        items.truncate(found as usize);
        (items.into_iter())
            .map(|item| {
                // SAFETY: a plain call.
                let state = unsafe { (api.item_state)(item) };
                // SAFETY: `text` passes a buffer writable for its length.
                let folder = text(|out, len| unsafe { (api.item_folder)(item, out, len) });
                WorkshopItem {
                    item,
                    installed: state & 1 != 0,
                    fetching: state & 2 != 0,
                    folder: (!folder.is_empty()).then(|| PathBuf::from(folder)),
                }
            })
            .collect()
    }
    fn open_workshop(&mut self, item: u64) -> bool {
        // SAFETY: a plain call.
        (self.shim.workshop.as_ref()).is_some_and(|api| unsafe { (api.open)(item) } == 1)
    }
    fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        // SAFETY: a plain call; the shim waits for Steam's answer.
        let id = unsafe { (self.shim.api.lobby_create)(max_members, i32::from(public)) };
        (id != 0).then_some(id)
    }
    fn join_lobby(&mut self, id: u64) -> bool {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.lobby_join)(id) == 1 }
    }
    fn leave_lobby(&mut self) {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.lobby_leave)() };
    }
    fn lobby(&self) -> Option<Lobby> {
        // SAFETY: plain calls into writable buffers.
        unsafe {
            let id = (self.shim.api.lobby_current)();
            if id == 0 {
                return None;
            }
            let members = (0..(self.shim.api.lobby_member_count)())
                .map(|i| text(|out, len| (self.shim.api.lobby_member_name)(i, out, len)))
                .collect();
            let data = self
                .lobby_keys
                .iter()
                .map(|key| {
                    let k = c(key);
                    (
                        key.clone(),
                        text(|out, len| (self.shim.api.lobby_data_get)(k.as_ptr(), out, len)),
                    )
                })
                .collect();
            Some(Lobby {
                id,
                owner: text(|out, len| (self.shim.api.lobby_owner_name)(out, len)),
                members,
                max_members: (self.shim.api.lobby_max_members)(),
                data,
            })
        }
    }
    fn set_lobby_data(&mut self, key: &str, value: &str) -> bool {
        self.lobby_keys.insert(key.to_owned());
        // SAFETY: as above.
        unsafe { (self.shim.api.lobby_data_set)(c(key).as_ptr(), c(value).as_ptr()) == 1 }
    }
    fn hand_lobby_to(&mut self, relay_id: u64) -> bool {
        // A player's relay id is their Steam id.
        // SAFETY: a plain call.
        unsafe { (self.shim.api.lobby_set_owner)(relay_id) == 1 }
    }
    fn invite(&mut self, _friend: Option<&str>) -> bool {
        // Steam picks the friend in its overlay.
        // SAFETY: a plain call.
        unsafe { (self.shim.api.invite_overlay)() == 1 }
    }
    fn take_invite(&mut self) -> Option<u64> {
        // SAFETY: a plain call.
        let id = unsafe { (self.shim.api.take_invite)() };
        (id != 0).then_some(id)
    }
    fn relay(&self) -> Option<Box<dyn crate::DatagramRelay>> {
        Some(Box::new(SteamRelay {
            shim: std::sync::Arc::clone(&self.shim),
        }))
    }
    fn lobby_host_relay_id(&self) -> Option<u64> {
        // SAFETY: a plain call.
        let id = unsafe { (self.shim.api.lobby_owner_id)() };
        (id != 0).then_some(id)
    }
    fn search_lobbies(&mut self, query: &LobbyQuery) -> Option<Vec<LobbyListing>> {
        let api = &self.shim.api;
        // SAFETY: NUL-terminated strings for the filters, which apply to the search that follows.
        unsafe {
            for filter in &query.filters {
                let key = c(&filter.key);
                match &filter.value {
                    LobbyValue::Text(value) => (api.lobby_filter_text)(
                        key.as_ptr(),
                        c(value).as_ptr(),
                        filter.comparison.steam_code(),
                    ),
                    LobbyValue::Number(value) => (api.lobby_filter_number)(
                        key.as_ptr(),
                        *value,
                        filter.comparison.steam_code(),
                    ),
                }
            }
            if let Some(slots) = query.open_slots {
                (api.lobby_filter_slots)(slots);
            }
            if let Some(distance) = query.distance {
                (api.lobby_filter_distance)(match distance {
                    LobbyDistance::Close => 0,
                    LobbyDistance::Default => 1,
                    LobbyDistance::Far => 2,
                    LobbyDistance::Worldwide => 3,
                });
            }
            if let Some(count) = query.max_results {
                (api.lobby_filter_count)(count);
            }
        }
        // SAFETY: a plain call; the shim waits for Steam's answer.
        let found = u32::try_from(unsafe { (api.lobby_search)() }).ok()?;
        Some(
            (0..found)
                .map(|index| {
                    // SAFETY: plain calls into buffers writable for their lengths.
                    unsafe {
                        let id = (api.lobby_result)(index);
                        let data = (0..(api.lobby_result_data_count)(id))
                            .filter_map(|i| {
                                let mut key = vec![0u8; 256];
                                let mut value = vec![0u8; 8192];
                                ((api.lobby_result_data)(
                                    id,
                                    i,
                                    key.as_mut_ptr().cast(),
                                    key.len(),
                                    value.as_mut_ptr().cast(),
                                    value.len(),
                                ) == 1)
                                    .then(|| (until_nul(&key), until_nul(&value)))
                            })
                            .collect();
                        LobbyListing {
                            id,
                            members: (api.lobby_result_members)(id),
                            max_members: (api.lobby_result_max)(id),
                            data,
                        }
                    }
                })
                .collect(),
        )
    }
    fn auth_ticket(&mut self) -> Option<(u64, Vec<u8>)> {
        let mut ticket = vec![0u8; 1024];
        // SAFETY: the buffer is writable for its length; the shim waits for Steam.
        let length = unsafe { (self.shim.api.auth_ticket)(ticket.as_mut_ptr(), ticket.len()) };
        if length == 0 || length > ticket.len() {
            return None;
        }
        ticket.truncate(length);
        // SAFETY: a plain call.
        Some((unsafe { (self.shim.api.self_id)() }, ticket))
    }
    fn ticket_checker(&self) -> Option<Box<dyn AuthTickets>> {
        Some(Box::new(SteamTickets {
            shim: std::sync::Arc::clone(&self.shim),
        }))
    }
}

/// The text up to the first NUL of a buffer the shim wrote.
fn until_nul(buffer: &[u8]) -> String {
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

/// Steam's check of other players' auth tickets (`BeginAuthSession`), for a host (Phase 69c).
pub struct SteamTickets {
    shim: std::sync::Arc<Shim>,
}

impl std::fmt::Debug for SteamTickets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SteamTickets").finish_non_exhaustive()
    }
}

/// Steam's `EBeginAuthSessionResult`, in words.
fn begin_failure(code: i32) -> String {
    match code {
        1 => "the ticket is invalid".into(),
        2 => "a ticket for this player is already being checked".into(),
        3 => "the ticket is from an incompatible interface version".into(),
        4 => "the ticket is not for this game".into(),
        5 => "the ticket has expired".into(),
        other => format!("Steam would not check the ticket ({other})"),
    }
}

/// Steam's `EAuthSessionResponse`, in words.
fn response_failure(code: i32) -> String {
    match code {
        1 => "the player is not connected to Steam".into(),
        2 => "the player's licence is missing or expired".into(),
        3 => "the player is VAC-banned from this game".into(),
        4 => "the player logged in elsewhere".into(),
        5 => "VAC could not check the player".into(),
        6 => "the ticket was cancelled".into(),
        7 => "the ticket was already used".into(),
        8 => "the ticket is invalid".into(),
        9 => "the player is publisher-banned from this game".into(),
        10 => "the ticket was for another identity".into(),
        other => format!("Steam turned the ticket down ({other})"),
    }
}

impl AuthTickets for SteamTickets {
    fn begin(&mut self, user: u64, ticket: &[u8]) -> Result<(), String> {
        // SAFETY: the ticket is readable for its length.
        match unsafe { (self.shim.api.auth_begin)(user, ticket.as_ptr(), ticket.len()) } {
            0 => Ok(()),
            code => Err(begin_failure(code)),
        }
    }
    fn poll(&mut self, user: u64) -> AuthState {
        // SAFETY: a plain call.
        match unsafe { (self.shim.api.auth_poll)(user) } {
            -1 => AuthState::Pending,
            0 => AuthState::Valid,
            code => AuthState::Invalid(response_failure(code)),
        }
    }
    fn end(&mut self, user: u64) {
        // SAFETY: a plain call.
        unsafe { (self.shim.api.auth_end)(user) };
    }
}
