//! Epic Online Services through `ackee_eos`, a C shim loaded at run time (Phase 88e).
//!
//! As with Steam (ADR 0082), nothing of Epic's is in this repository: the shim is built against
//! the EOS SDK by whoever ships with it, and speaks the table in
//! `crates/ackee_platform_services/include/ackee_eos.h`, which [`EosApi`] mirrors. The shim is
//! looked for beside the executable (`ackee_eos.dll`, `libackee_eos.so`); one entry point,
//! `ackee_eos_interface(version)`, hands back the table, or null for a version it does not
//! speak. A missing shim, a refused version or a failed start leaves the game on the null
//! backend with the reason.
//!
//! [`EosServices`] is the [`PlatformServices`] backend: sign-in (Connect), achievements and
//! stats, presence, lobbies, the P2P relay as a [`DatagramRelay`], and voice rooms (RTC).
//! [`EosAntiCheatServer`] and [`EosAntiCheatClient`] are Easy Anti-Cheat's two halves through
//! the same shim, as the engine's [`crate::anti_cheat`] traits. [`fake`] is a table written
//! here, in Rust, that behaves as a shim would, for tests: no SDK, nothing downloaded.
#![expect(unsafe_code, reason = "the EOS shim is loaded and called through FFI")]

use std::ffi::{CString, c_char};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::anti_cheat::{AntiCheatAction, AntiCheatClient, AntiCheatServer};
use crate::{DatagramRelay, Lobby, PlatformServices};

/// The shim interface this engine speaks.
pub const INTERFACE: u32 = 1;

type Text = *const c_char;

/// The shim's table (`ackee_eos.h`). Every text is UTF-8 and NUL-terminated; every function
/// that fills a buffer returns the length the whole value needs (so a short buffer can be
/// tried again), and every `i32` result is 1 for success and 0 for failure unless it says
/// otherwise.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EosApi {
    /// The interface this table is: [`INTERFACE`].
    pub interface: u32,
    /// Starts the platform for a product: product, sandbox and deployment ids, client id and
    /// secret. 1 when it runs.
    pub start: unsafe extern "C" fn(Text, Text, Text, Text, Text) -> i32,
    pub shutdown: unsafe extern "C" fn(),
    /// Once a frame: runs EOS's callbacks.
    pub tick: unsafe extern "C" fn(),

    /// Signs in through Connect with a credential kind (0 device id, 1 Epic account, 2 Steam
    /// session ticket as hex, 3 an OpenID token) and its token.
    pub login: unsafe extern "C" fn(i32, Text) -> i32,
    /// 0 not signed in, 1 signing in, 2 signed in, -1 failed.
    pub login_state: unsafe extern "C" fn() -> i32,
    /// The product user id.
    pub user_id: unsafe extern "C" fn(*mut c_char, usize) -> usize,
    pub display_name: unsafe extern "C" fn(*mut c_char, usize) -> usize,

    pub achievement_unlock: unsafe extern "C" fn(Text) -> i32,
    /// 1 and `*unlocked` when the achievement is known.
    pub achievement_get: unsafe extern "C" fn(Text, *mut i32) -> i32,
    /// EOS stats are ingested: the amount is added (or kept as the latest, by the stat's own
    /// aggregation).
    pub stat_ingest: unsafe extern "C" fn(Text, i64) -> i32,
    pub stat_get: unsafe extern "C" fn(Text, *mut i64) -> i32,
    pub presence_set: unsafe extern "C" fn(Text, Text) -> i32,
    pub presence_clear: unsafe extern "C" fn(),

    /// Creates a lobby and waits for it: its handle (the shim maps EOS's text ids to
    /// numbers), 0 on failure.
    pub lobby_create: unsafe extern "C" fn(u32, i32) -> u64,
    pub lobby_join: unsafe extern "C" fn(u64) -> i32,
    pub lobby_leave: unsafe extern "C" fn(),
    /// The lobby this player is in, 0 for none.
    pub lobby_current: unsafe extern "C" fn() -> u64,
    pub lobby_member_count: unsafe extern "C" fn() -> u32,
    pub lobby_member_name: unsafe extern "C" fn(u32, *mut c_char, usize) -> usize,
    pub lobby_owner_name: unsafe extern "C" fn(*mut c_char, usize) -> usize,
    pub lobby_max_members: unsafe extern "C" fn() -> u32,
    pub lobby_attribute_set: unsafe extern "C" fn(Text, Text) -> i32,
    pub lobby_attribute_get: unsafe extern "C" fn(Text, *mut c_char, usize) -> usize,
    pub lobby_attribute_count: unsafe extern "C" fn() -> u32,
    pub lobby_attribute_key: unsafe extern "C" fn(u32, *mut c_char, usize) -> usize,

    /// This player's handle on the P2P relay.
    pub p2p_self_id: unsafe extern "C" fn() -> u64,
    /// Sends a packet to a peer's handle, reliably or not.
    pub p2p_send: unsafe extern "C" fn(u64, *const u8, usize, i32) -> i32,
    /// The next packet: its length (0 for none; more than `capacity` for one that did not
    /// fit, which is dropped), the sender in `*from`.
    pub p2p_receive: unsafe extern "C" fn(*mut u64, *mut u8, usize) -> usize,

    /// Joins the lobby's voice room (RTC), or leaves it.
    pub rtc_join: unsafe extern "C" fn() -> i32,
    pub rtc_leave: unsafe extern "C" fn(),
    pub rtc_set_muted: unsafe extern "C" fn(i32),
    /// Members talking now.
    pub rtc_talking_count: unsafe extern "C" fn() -> u32,

    /// Easy Anti-Cheat, client: begins and ends a protected session.
    pub ac_client_begin: unsafe extern "C" fn() -> i32,
    pub ac_client_end: unsafe extern "C" fn(),
    pub ac_client_receive: unsafe extern "C" fn(*const u8, usize),
    /// The next message for the server, as `p2p_receive` returns lengths.
    pub ac_client_poll_message: unsafe extern "C" fn(*mut u8, usize) -> usize,
    pub ac_client_poll_violation: unsafe extern "C" fn(*mut c_char, usize) -> usize,

    /// Easy Anti-Cheat, server: begins with the server's name.
    pub ac_server_begin: unsafe extern "C" fn(Text) -> i32,
    pub ac_server_end: unsafe extern "C" fn(),
    /// Registers a client by the engine's id with its product user id.
    pub ac_server_register: unsafe extern "C" fn(u64, Text) -> i32,
    pub ac_server_unregister: unsafe extern "C" fn(u64),
    pub ac_server_receive: unsafe extern "C" fn(u64, *const u8, usize),
    pub ac_server_poll_message: unsafe extern "C" fn(*mut u64, *mut u8, usize) -> usize,
    /// The next decision: 0 none, 1 kick (the client in `*client`, why in `reason`).
    pub ac_server_poll_action: unsafe extern "C" fn(*mut u64, *mut c_char, usize) -> i32,
}

impl std::fmt::Debug for EosApi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EosApi")
            .field("interface", &self.interface)
            .finish_non_exhaustive()
    }
}

/// The shim's file name on this platform.
pub fn library_name() -> String {
    format!(
        "{}ackee_eos{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// What a game gives EOS to start (its Developer Portal ids).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EosProduct {
    pub product_id: String,
    pub sandbox_id: String,
    pub deployment_id: String,
    pub client_id: String,
    pub client_secret: String,
}

/// A table, and the library it came from (kept loaded while the table is used).
pub struct EosShim {
    api: EosApi,
    _library: Option<libloading::Library>,
}

impl std::fmt::Debug for EosShim {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EosShim")
            .field("interface", &self.api.interface)
            .field("loaded", &self._library.is_some())
            .finish()
    }
}

impl EosShim {
    /// Loads the shim from `dir` (beside the executable when `None`).
    pub fn load(dir: Option<&Path>) -> Result<Self, String> {
        let path: PathBuf = match dir {
            Some(dir) => dir.join(library_name()),
            None => std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name(library_name()),
        };
        if !path.is_file() {
            return Err(format!("no {} beside the game", library_name()));
        }
        // SAFETY: loading the shim runs its initialisers, which the shim keeps to itself.
        let library = unsafe { libloading::Library::new(&path) }
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        // SAFETY: the symbol's type is the one `ackee_eos.h` declares.
        let table = unsafe {
            let entry: libloading::Symbol<'_, unsafe extern "C" fn(u32) -> *const EosApi> = library
                .get(b"ackee_eos_interface\0")
                .map_err(|e| format!("{} has no ackee_eos_interface: {e}", path.display()))?;
            entry(INTERFACE)
        };
        // SAFETY: a non-null table points at one the shim keeps for as long as it is loaded.
        let api = unsafe { table.as_ref() }.copied().ok_or_else(|| {
            format!(
                "{} does not speak shim interface {INTERFACE}",
                path.display()
            )
        })?;
        Self::check(&api)?;
        Ok(Self {
            api,
            _library: Some(library),
        })
    }

    /// A table already in the process (the [`fake`] one, or a shim linked in).
    pub fn from_table(api: EosApi) -> Result<Self, String> {
        Self::check(&api)?;
        Ok(Self {
            api,
            _library: None,
        })
    }

    fn check(api: &EosApi) -> Result<(), String> {
        match api.interface == INTERFACE {
            true => Ok(()),
            false => Err(format!(
                "the EOS shim speaks interface {}, this engine {INTERFACE}",
                api.interface
            )),
        }
    }

    pub fn api(&self) -> &EosApi {
        &self.api
    }
}

fn text(value: &str) -> CString {
    CString::new(value.replace('\0', "")).expect("no NUL left")
}

/// Reads a text the shim fills, growing the buffer once if it was short.
fn read_text(fill: impl Fn(*mut c_char, usize) -> usize) -> Option<String> {
    let mut buffer = vec![0u8; 256];
    let mut needed = fill(buffer.as_mut_ptr().cast(), buffer.len());
    if needed >= buffer.len() {
        buffer = vec![0u8; needed + 1];
        needed = fill(buffer.as_mut_ptr().cast(), buffer.len());
    }
    if needed == 0 || needed >= buffer.len() {
        return None;
    }
    String::from_utf8(buffer[..needed].to_vec()).ok()
}

/// Reads bytes the shim fills: `None` when there is nothing; a packet that did not fit is
/// skipped.
fn read_bytes(fill: impl FnMut(*mut u8, usize) -> usize) -> Option<Vec<u8>> {
    let mut fill = fill;
    let mut buffer = vec![0u8; 4096];
    loop {
        let length = fill(buffer.as_mut_ptr(), buffer.len());
        if length == 0 {
            return None;
        }
        if length <= buffer.len() {
            buffer.truncate(length);
            return Some(buffer);
        }
    }
}

/// Epic Online Services as the game's store backend.
#[derive(Debug, Clone)]
pub struct EosServices {
    shim: Arc<EosShim>,
    reason: Option<String>,
}

impl EosServices {
    /// Starts EOS for `product` through `shim` and signs in with a device id (`login` names
    /// another credential: its kind and token, as [`EosApi::login`] takes them).
    pub fn start(
        shim: EosShim,
        product: &EosProduct,
        login: Option<(i32, &str)>,
    ) -> Result<Self, String> {
        let api = *shim.api();
        let ids = [
            text(&product.product_id),
            text(&product.sandbox_id),
            text(&product.deployment_id),
            text(&product.client_id),
            text(&product.client_secret),
        ];
        // SAFETY: every pointer is to a NUL-terminated string that outlives the call.
        let started = unsafe {
            (api.start)(
                ids[0].as_ptr(),
                ids[1].as_ptr(),
                ids[2].as_ptr(),
                ids[3].as_ptr(),
                ids[4].as_ptr(),
            )
        };
        if started != 1 {
            return Err("EOS did not start (check the product's ids)".into());
        }
        let (kind, token) = login.unwrap_or((0, ""));
        let token = text(token);
        // SAFETY: as above.
        if unsafe { (api.login)(kind, token.as_ptr()) } != 1 {
            // SAFETY: the platform started above.
            unsafe { (api.shutdown)() };
            return Err("EOS refused to start signing in".into());
        }
        Ok(Self {
            shim: Arc::new(shim),
            reason: None,
        })
    }

    fn api(&self) -> &EosApi {
        self.shim.api()
    }

    /// Whether Connect has signed the player in.
    pub fn signed_in(&self) -> bool {
        // SAFETY: a call into the shim's table, which takes no arguments.
        unsafe { (self.api().login_state)() == 2 }
    }

    /// The product user id, once signed in.
    pub fn user_id(&self) -> Option<String> {
        let api = *self.api();
        // SAFETY: the shim writes at most `capacity` bytes.
        read_text(|out, capacity| unsafe { (api.user_id)(out, capacity) })
    }

    /// Joins the lobby's voice room, or leaves it.
    pub fn set_voice(&mut self, on: bool) -> bool {
        // SAFETY: calls into the shim's table.
        unsafe {
            match on {
                true => (self.api().rtc_join)() == 1,
                false => {
                    (self.api().rtc_leave)();
                    true
                }
            }
        }
    }

    pub fn set_voice_muted(&mut self, muted: bool) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().rtc_set_muted)(i32::from(muted)) }
    }

    /// Members of the voice room talking now.
    pub fn voice_talking(&self) -> u32 {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().rtc_talking_count)() }
    }

    /// Easy Anti-Cheat's server half, through this shim.
    pub fn anti_cheat_server(&self, server_name: &str) -> Result<EosAntiCheatServer, String> {
        EosAntiCheatServer::begin(self.shim.clone(), server_name)
    }

    /// Easy Anti-Cheat's client half, through this shim.
    pub fn anti_cheat_client(&self) -> EosAntiCheatClient {
        EosAntiCheatClient {
            shim: self.shim.clone(),
            began: false,
        }
    }
}

impl Drop for EosServices {
    fn drop(&mut self) {
        // The last handle on the shim shuts the platform down.
        if Arc::strong_count(&self.shim) == 1 {
            // SAFETY: a call into the shim's table.
            unsafe { (self.api().shutdown)() };
        }
    }
}

impl PlatformServices for EosServices {
    fn backend(&self) -> &str {
        "eos"
    }
    fn user_name(&self) -> Option<String> {
        let api = *self.api();
        // SAFETY: the shim writes at most `capacity` bytes.
        read_text(|out, capacity| unsafe { (api.display_name)(out, capacity) })
    }
    fn update(&mut self) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().tick)() }
        // SAFETY: as above.
        if unsafe { (self.api().login_state)() } == -1 && self.reason.is_none() {
            self.reason = Some("EOS could not sign the player in".into());
        }
    }
    fn unavailable_reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    fn unlock_achievement(&mut self, id: &str) -> bool {
        let id = text(id);
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { (self.api().achievement_unlock)(id.as_ptr()) == 1 }
    }
    fn achievement(&self, id: &str) -> Option<bool> {
        let id = text(id);
        let mut unlocked = 0;
        // SAFETY: as above, and `unlocked` is a valid place to write.
        let known = unsafe { (self.api().achievement_get)(id.as_ptr(), &mut unlocked) };
        (known == 1).then_some(unlocked != 0)
    }
    fn clear_achievement(&mut self, _id: &str) -> bool {
        // EOS keeps unlocks; the Developer Portal resets them.
        false
    }
    fn set_stat(&mut self, name: &str, value: f64) -> bool {
        let name = text(name);
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { (self.api().stat_ingest)(name.as_ptr(), value.round() as i64) == 1 }
    }
    fn stat(&self, name: &str) -> Option<f64> {
        let name = text(name);
        let mut value = 0i64;
        // SAFETY: as above, and `value` is a valid place to write.
        let known = unsafe { (self.api().stat_get)(name.as_ptr(), &mut value) };
        (known == 1).then_some(value as f64)
    }
    fn store_stats(&mut self) -> bool {
        // Ingested stats go up as they are ingested.
        true
    }
    fn submit_score(&mut self, _board: &str, _score: i64) -> bool {
        // EOS leaderboards are fed by stats, set up on the Developer Portal.
        false
    }
    fn set_presence(&mut self, key: &str, value: &str) -> bool {
        let (key, value) = (text(key), text(value));
        // SAFETY: NUL-terminated strings that outlive the call.
        unsafe { (self.api().presence_set)(key.as_ptr(), value.as_ptr()) == 1 }
    }
    fn clear_presence(&mut self) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().presence_clear)() }
    }
    fn cloud_write(&mut self, _: &str, _: &[u8]) -> bool {
        false
    }
    fn cloud_read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn cloud_files(&self) -> Vec<String> {
        Vec::new()
    }
    fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        // SAFETY: a call into the shim's table.
        let id = unsafe { (self.api().lobby_create)(max_members, i32::from(public)) };
        (id != 0).then_some(id)
    }
    fn join_lobby(&mut self, id: u64) -> bool {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().lobby_join)(id) == 1 }
    }
    fn leave_lobby(&mut self) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.api().lobby_leave)() }
    }
    fn lobby(&self) -> Option<Lobby> {
        let api = *self.api();
        // SAFETY: calls into the shim's table; buffers as `read_text` gives them.
        unsafe {
            let id = (api.lobby_current)();
            if id == 0 {
                return None;
            }
            let members = (0..(api.lobby_member_count)())
                .filter_map(|i| read_text(|out, cap| (api.lobby_member_name)(i, out, cap)))
                .collect();
            let mut data = std::collections::BTreeMap::new();
            for i in 0..(api.lobby_attribute_count)() {
                if let Some(key) = read_text(|out, cap| (api.lobby_attribute_key)(i, out, cap)) {
                    let k = text(&key);
                    let value =
                        read_text(|out, cap| (api.lobby_attribute_get)(k.as_ptr(), out, cap))
                            .unwrap_or_default();
                    data.insert(key, value);
                }
            }
            Some(Lobby {
                id,
                owner: read_text(|out, cap| (api.lobby_owner_name)(out, cap)).unwrap_or_default(),
                members,
                max_members: (api.lobby_max_members)(),
                data,
            })
        }
    }
    fn set_lobby_data(&mut self, key: &str, value: &str) -> bool {
        let (key, value) = (text(key), text(value));
        // SAFETY: NUL-terminated strings that outlive the call.
        unsafe { (self.api().lobby_attribute_set)(key.as_ptr(), value.as_ptr()) == 1 }
    }
    fn relay(&self) -> Option<Box<dyn DatagramRelay>> {
        Some(Box::new(EosRelay {
            shim: self.shim.clone(),
        }))
    }
}

/// EOS's P2P relay as the datagram relay `ackee_net::Relay` runs over.
#[derive(Debug, Clone)]
pub struct EosRelay {
    shim: Arc<EosShim>,
}

impl DatagramRelay for EosRelay {
    fn self_id(&self) -> u64 {
        // SAFETY: a call into the shim's table.
        unsafe { (self.shim.api().p2p_self_id)() }
    }
    fn send(&mut self, to: u64, packet: &[u8]) {
        // SAFETY: `packet` is valid for its length during the call.
        unsafe { (self.shim.api().p2p_send)(to, packet.as_ptr(), packet.len(), 0) };
    }
    fn receive(&mut self) -> Option<(u64, Vec<u8>)> {
        let api = *self.shim.api();
        let mut from = 0u64;
        // SAFETY: the shim writes at most `capacity` bytes and the sender to `from`.
        let packet =
            read_bytes(|out, capacity| unsafe { (api.p2p_receive)(&mut from, out, capacity) })?;
        Some((from, packet))
    }
}

/// Easy Anti-Cheat's server half.
#[derive(Debug)]
pub struct EosAntiCheatServer {
    shim: Arc<EosShim>,
}

impl EosAntiCheatServer {
    fn begin(shim: Arc<EosShim>, server_name: &str) -> Result<Self, String> {
        let name = text(server_name);
        // SAFETY: a NUL-terminated string that outlives the call.
        match unsafe { (shim.api().ac_server_begin)(name.as_ptr()) } {
            1 => Ok(Self { shim }),
            _ => Err("Easy Anti-Cheat did not start on the server".into()),
        }
    }
}

impl Drop for EosAntiCheatServer {
    fn drop(&mut self) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.shim.api().ac_server_end)() }
    }
}

impl AntiCheatServer for EosAntiCheatServer {
    fn backend(&self) -> &str {
        "eac"
    }
    fn register(&mut self, client: u64, user: &str) {
        let user = text(user);
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { (self.shim.api().ac_server_register)(client, user.as_ptr()) };
    }
    fn unregister(&mut self, client: u64) {
        // SAFETY: a call into the shim's table.
        unsafe { (self.shim.api().ac_server_unregister)(client) }
    }
    fn receive(&mut self, client: u64, message: &[u8]) {
        // SAFETY: `message` is valid for its length during the call.
        unsafe { (self.shim.api().ac_server_receive)(client, message.as_ptr(), message.len()) }
    }
    fn take_message(&mut self) -> Option<(u64, Vec<u8>)> {
        let api = *self.shim.api();
        let mut to = 0u64;
        // SAFETY: the shim writes at most `capacity` bytes and the client to `to`.
        let message = read_bytes(|out, capacity| unsafe {
            (api.ac_server_poll_message)(&mut to, out, capacity)
        })?;
        Some((to, message))
    }
    fn take_action(&mut self) -> Option<AntiCheatAction> {
        let mut client = 0u64;
        let mut reason = vec![0u8; 512];
        // SAFETY: the shim writes at most `capacity` bytes and the client to `client`.
        let action = unsafe {
            (self.shim.api().ac_server_poll_action)(
                &mut client,
                reason.as_mut_ptr().cast(),
                reason.len(),
            )
        };
        if action != 1 {
            return None;
        }
        let end = reason.iter().position(|&b| b == 0).unwrap_or(reason.len());
        Some(AntiCheatAction::Kick {
            client,
            reason: String::from_utf8_lossy(&reason[..end]).into_owned(),
        })
    }
}

/// Easy Anti-Cheat's client half.
#[derive(Debug)]
pub struct EosAntiCheatClient {
    shim: Arc<EosShim>,
    began: bool,
}

impl AntiCheatClient for EosAntiCheatClient {
    fn backend(&self) -> &str {
        "eac"
    }
    fn begin(&mut self) {
        // SAFETY: a call into the shim's table.
        self.began = unsafe { (self.shim.api().ac_client_begin)() } == 1;
    }
    fn end(&mut self) {
        if std::mem::take(&mut self.began) {
            // SAFETY: a call into the shim's table.
            unsafe { (self.shim.api().ac_client_end)() }
        }
    }
    fn receive(&mut self, message: &[u8]) {
        // SAFETY: `message` is valid for its length during the call.
        unsafe { (self.shim.api().ac_client_receive)(message.as_ptr(), message.len()) }
    }
    fn take_message(&mut self) -> Option<Vec<u8>> {
        let api = *self.shim.api();
        // SAFETY: the shim writes at most `capacity` bytes.
        read_bytes(|out, capacity| unsafe { (api.ac_client_poll_message)(out, capacity) })
    }
    fn take_violation(&mut self) -> Option<String> {
        let api = *self.shim.api();
        // SAFETY: the shim writes at most `capacity` bytes.
        read_text(|out, capacity| unsafe { (api.ac_client_poll_violation)(out, capacity) })
    }
}

impl Drop for EosAntiCheatClient {
    fn drop(&mut self) {
        self.end();
    }
}

/// A shim table written in Rust that behaves as `ackee_eos` would against EOS, with
/// everything held in memory: for tests, and for running a game's EOS paths with no SDK. Its
/// anti-cheat is [`crate::anti_cheat::TestAntiCheat`]'s challenge and answer, with the client
/// clean unless [`fake::set_client_clean`] says otherwise. One state for the process: tests that
/// use it take [`fake::lock`] first.
pub mod fake {
    use std::collections::{BTreeMap, BTreeSet, VecDeque};
    use std::ffi::{CStr, c_char};
    use std::sync::{Mutex, MutexGuard};

    use super::{EosApi, INTERFACE, Text};

    #[derive(Debug, Default)]
    struct State {
        started: bool,
        login: i32,
        achievements: BTreeSet<String>,
        stats: BTreeMap<String, i64>,
        presence: BTreeMap<String, String>,
        lobby: u64,
        next_lobby: u64,
        max_members: u32,
        attributes: BTreeMap<String, String>,
        packets: VecDeque<(u64, Vec<u8>)>,
        voice: bool,
        muted: bool,
        client_began: bool,
        client_clean: bool,
        to_server: VecDeque<Vec<u8>>,
        server_began: bool,
        registered: BTreeSet<u64>,
        to_clients: VecDeque<(u64, Vec<u8>)>,
        actions: VecDeque<(u64, String)>,
        to_client: VecDeque<Vec<u8>>,
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);
    static TESTS: Mutex<()> = Mutex::new(());

    /// Serializes the tests that use the fake, and resets it.
    pub fn lock() -> MutexGuard<'static, ()> {
        let guard = TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *state_lock() = Some(State {
            client_clean: true,
            next_lobby: 0xE05_0000,
            ..State::default()
        });
        guard
    }

    fn state_lock() -> MutexGuard<'static, Option<State>> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
        let mut guard = state_lock();
        f(guard.get_or_insert_with(|| State {
            client_clean: true,
            ..State::default()
        }))
    }

    /// Whether the fake's anti-cheat client finds this machine clean.
    pub fn set_client_clean(clean: bool) {
        with(|s| s.client_clean = clean);
    }

    /// Delivers a packet to this player on the fake relay, as if `from` sent it.
    pub fn deliver(from: u64, packet: &[u8]) {
        with(|s| s.packets.push_back((from, packet.to_vec())));
    }

    /// Whether the voice room is joined and muted.
    pub fn voice() -> (bool, bool) {
        with(|s| (s.voice, s.muted))
    }

    /// Carries the fake anti-cheat's messages between its client and server halves, as the
    /// game's session would, for a client registered as `client`.
    pub fn exchange(client: u64) {
        with(|s| {
            while let Some(message) = s.to_server.pop_front() {
                server_hears(s, client, &message);
            }
            let (mine, others): (Vec<_>, Vec<_>) =
                s.to_clients.drain(..).partition(|(to, _)| *to == client);
            s.to_clients.extend(others);
            for (_, message) in mine {
                client_hears(s, &message);
            }
        });
    }

    fn server_hears(s: &mut State, client: u64, message: &[u8]) {
        if !s.registered.contains(&client) {
            return;
        }
        match message {
            [b'!', 1] => {}
            _ => s
                .actions
                .push_back((client, "Easy Anti-Cheat: client integrity violated".into())),
        }
    }

    fn client_hears(s: &mut State, message: &[u8]) {
        if s.client_began && message == b"?" {
            s.to_server.push_back(vec![b'!', u8::from(s.client_clean)]);
        }
    }

    unsafe fn string(text: Text) -> String {
        if text.is_null() {
            return String::new();
        }
        // SAFETY: the engine passes NUL-terminated strings.
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    }

    unsafe fn fill(value: &str, out: *mut c_char, capacity: usize) -> usize {
        let bytes = value.as_bytes();
        if bytes.len() < capacity {
            // SAFETY: `out` has `capacity` bytes, and the value and its NUL fit.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast(), bytes.len());
                *out.add(bytes.len()) = 0;
            }
        }
        bytes.len()
    }

    unsafe fn fill_bytes(value: &[u8], out: *mut u8, capacity: usize) -> usize {
        if value.len() <= capacity {
            // SAFETY: `out` has `capacity` bytes.
            unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len()) };
        }
        value.len()
    }

    unsafe extern "C" fn start(_: Text, _: Text, _: Text, _: Text, _: Text) -> i32 {
        with(|s| s.started = true);
        1
    }
    unsafe extern "C" fn shutdown() {
        with(|s| s.started = false);
    }
    unsafe extern "C" fn tick() {
        with(|s| {
            if s.login == 1 {
                s.login = 2;
            }
        });
    }
    unsafe extern "C" fn login(kind: i32, _: Text) -> i32 {
        with(|s| s.login = if (0..=3).contains(&kind) { 1 } else { -1 });
        1
    }
    unsafe extern "C" fn login_state() -> i32 {
        with(|s| s.login)
    }
    unsafe extern "C" fn user_id(out: *mut c_char, capacity: usize) -> usize {
        // SAFETY: as `fill` says.
        with(|s| match s.login {
            // SAFETY: as `fill` says.
            2 => unsafe { fill("0002f00dcafe", out, capacity) },
            _ => 0,
        })
    }
    unsafe extern "C" fn display_name(out: *mut c_char, capacity: usize) -> usize {
        // SAFETY: as `fill` says.
        unsafe { fill("Fake Player", out, capacity) }
    }
    unsafe extern "C" fn achievement_unlock(id: Text) -> i32 {
        // SAFETY: a NUL-terminated string.
        let id = unsafe { string(id) };
        with(|s| s.achievements.insert(id));
        1
    }
    unsafe extern "C" fn achievement_get(id: Text, unlocked: *mut i32) -> i32 {
        // SAFETY: a NUL-terminated string and a place to write.
        let id = unsafe { string(id) };
        let got = with(|s| s.achievements.contains(&id));
        // SAFETY: the engine passes a place to write.
        unsafe { *unlocked = i32::from(got) };
        1
    }
    unsafe extern "C" fn stat_ingest(name: Text, amount: i64) -> i32 {
        // SAFETY: a NUL-terminated string.
        let name = unsafe { string(name) };
        with(|s| *s.stats.entry(name).or_insert(0) = amount);
        1
    }
    unsafe extern "C" fn stat_get(name: Text, value: *mut i64) -> i32 {
        // SAFETY: a NUL-terminated string and a place to write.
        let name = unsafe { string(name) };
        match with(|s| s.stats.get(&name).copied()) {
            Some(v) => {
                // SAFETY: the engine passes a place to write.
                unsafe { *value = v };
                1
            }
            None => 0,
        }
    }
    unsafe extern "C" fn presence_set(key: Text, value: Text) -> i32 {
        // SAFETY: NUL-terminated strings.
        let (key, value) = unsafe { (string(key), string(value)) };
        with(|s| s.presence.insert(key, value));
        1
    }
    unsafe extern "C" fn presence_clear() {
        with(|s| s.presence.clear());
    }
    unsafe extern "C" fn lobby_create(max: u32, _public: i32) -> u64 {
        with(|s| {
            s.next_lobby += 1;
            s.lobby = s.next_lobby;
            s.max_members = max;
            s.attributes.clear();
            s.lobby
        })
    }
    unsafe extern "C" fn lobby_join(id: u64) -> i32 {
        with(|s| {
            s.lobby = id;
            s.max_members = s.max_members.max(4);
        });
        1
    }
    unsafe extern "C" fn lobby_leave() {
        with(|s| s.lobby = 0);
    }
    unsafe extern "C" fn lobby_current() -> u64 {
        with(|s| s.lobby)
    }
    unsafe extern "C" fn lobby_member_count() -> u32 {
        with(|s| u32::from(s.lobby != 0))
    }
    unsafe extern "C" fn lobby_member_name(_: u32, out: *mut c_char, capacity: usize) -> usize {
        // SAFETY: as `fill` says.
        unsafe { fill("Fake Player", out, capacity) }
    }
    unsafe extern "C" fn lobby_owner_name(out: *mut c_char, capacity: usize) -> usize {
        // SAFETY: as `fill` says.
        unsafe { fill("Fake Player", out, capacity) }
    }
    unsafe extern "C" fn lobby_max_members() -> u32 {
        with(|s| s.max_members)
    }
    unsafe extern "C" fn lobby_attribute_set(key: Text, value: Text) -> i32 {
        // SAFETY: NUL-terminated strings.
        let (key, value) = unsafe { (string(key), string(value)) };
        with(|s| match s.lobby {
            0 => 0,
            _ => {
                s.attributes.insert(key, value);
                1
            }
        })
    }
    unsafe extern "C" fn lobby_attribute_get(
        key: Text,
        out: *mut c_char,
        capacity: usize,
    ) -> usize {
        // SAFETY: a NUL-terminated string, and as `fill` says.
        let key = unsafe { string(key) };
        let value = with(|s| s.attributes.get(&key).cloned()).unwrap_or_default();
        // SAFETY: `out` has `capacity` bytes, as `fill` needs.
        unsafe { fill(&value, out, capacity) }
    }
    unsafe extern "C" fn lobby_attribute_count() -> u32 {
        with(|s| s.attributes.len() as u32)
    }
    unsafe extern "C" fn lobby_attribute_key(
        index: u32,
        out: *mut c_char,
        capacity: usize,
    ) -> usize {
        let key = with(|s| s.attributes.keys().nth(index as usize).cloned()).unwrap_or_default();
        // SAFETY: as `fill` says.
        unsafe { fill(&key, out, capacity) }
    }
    unsafe extern "C" fn p2p_self_id() -> u64 {
        0x0E05_0001
    }
    unsafe extern "C" fn p2p_send(to: u64, data: *const u8, length: usize, _: i32) -> i32 {
        // SAFETY: `data` is valid for `length` bytes. The fake loops packets to itself.
        let packet = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
        with(|s| s.packets.push_back((to, packet)));
        1
    }
    unsafe extern "C" fn p2p_receive(from: *mut u64, out: *mut u8, capacity: usize) -> usize {
        let Some((sender, packet)) = with(|s| s.packets.pop_front()) else {
            return 0;
        };
        // SAFETY: places to write, as `fill_bytes` says.
        unsafe {
            *from = sender;
            fill_bytes(&packet, out, capacity)
        }
    }
    unsafe extern "C" fn rtc_join() -> i32 {
        with(|s| match s.lobby {
            0 => 0,
            _ => {
                s.voice = true;
                1
            }
        })
    }
    unsafe extern "C" fn rtc_leave() {
        with(|s| s.voice = false);
    }
    unsafe extern "C" fn rtc_set_muted(muted: i32) {
        with(|s| s.muted = muted != 0);
    }
    unsafe extern "C" fn rtc_talking_count() -> u32 {
        with(|s| u32::from(s.voice && !s.muted))
    }
    unsafe extern "C" fn ac_client_begin() -> i32 {
        with(|s| s.client_began = true);
        1
    }
    unsafe extern "C" fn ac_client_end() {
        with(|s| s.client_began = false);
    }
    unsafe extern "C" fn ac_client_receive(data: *const u8, length: usize) {
        // SAFETY: `data` is valid for `length` bytes.
        let message = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
        with(|s| s.to_client.push_back(message));
        with(|s| {
            while let Some(m) = s.to_client.pop_front() {
                client_hears(s, &m);
            }
        });
    }
    unsafe extern "C" fn ac_client_poll_message(out: *mut u8, capacity: usize) -> usize {
        let Some(message) = with(|s| s.to_server.pop_front()) else {
            return 0;
        };
        // SAFETY: as `fill_bytes` says.
        unsafe { fill_bytes(&message, out, capacity) }
    }
    unsafe extern "C" fn ac_client_poll_violation(out: *mut c_char, capacity: usize) -> usize {
        match with(|s| s.client_began && !s.client_clean) {
            // SAFETY: as `fill` says.
            true => unsafe { fill("Easy Anti-Cheat found this game modified", out, capacity) },
            false => 0,
        }
    }
    unsafe extern "C" fn ac_server_begin(_: Text) -> i32 {
        with(|s| s.server_began = true);
        1
    }
    unsafe extern "C" fn ac_server_end() {
        with(|s| {
            s.server_began = false;
            s.registered.clear();
        });
    }
    unsafe extern "C" fn ac_server_register(client: u64, _: Text) -> i32 {
        with(|s| {
            s.registered.insert(client);
            s.to_clients.push_back((client, b"?".to_vec()));
        });
        1
    }
    unsafe extern "C" fn ac_server_unregister(client: u64) {
        with(|s| s.registered.remove(&client));
    }
    unsafe extern "C" fn ac_server_receive(client: u64, data: *const u8, length: usize) {
        // SAFETY: `data` is valid for `length` bytes.
        let message = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
        with(|s| server_hears(s, client, &message));
    }
    unsafe extern "C" fn ac_server_poll_message(
        to: *mut u64,
        out: *mut u8,
        capacity: usize,
    ) -> usize {
        let Some((client, message)) = with(|s| s.to_clients.pop_front()) else {
            return 0;
        };
        // SAFETY: places to write, as `fill_bytes` says.
        unsafe {
            *to = client;
            fill_bytes(&message, out, capacity)
        }
    }
    unsafe extern "C" fn ac_server_poll_action(
        client: *mut u64,
        reason: *mut c_char,
        capacity: usize,
    ) -> i32 {
        let Some((who, why)) = with(|s| s.actions.pop_front()) else {
            return 0;
        };
        // SAFETY: places to write, as `fill` says.
        unsafe {
            *client = who;
            fill(&why, reason, capacity);
        }
        1
    }

    /// The fake's table.
    pub fn table() -> EosApi {
        EosApi {
            interface: INTERFACE,
            start,
            shutdown,
            tick,
            login,
            login_state,
            user_id,
            display_name,
            achievement_unlock,
            achievement_get,
            stat_ingest,
            stat_get,
            presence_set,
            presence_clear,
            lobby_create,
            lobby_join,
            lobby_leave,
            lobby_current,
            lobby_member_count,
            lobby_member_name,
            lobby_owner_name,
            lobby_max_members,
            lobby_attribute_set,
            lobby_attribute_get,
            lobby_attribute_count,
            lobby_attribute_key,
            p2p_self_id,
            p2p_send,
            p2p_receive,
            rtc_join,
            rtc_leave,
            rtc_set_muted,
            rtc_talking_count,
            ac_client_begin,
            ac_client_end,
            ac_client_receive,
            ac_client_poll_message,
            ac_client_poll_violation,
            ac_server_begin,
            ac_server_end,
            ac_server_register,
            ac_server_unregister,
            ac_server_receive,
            ac_server_poll_message,
            ac_server_poll_action,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn services() -> EosServices {
        let shim = EosShim::from_table(fake::table()).unwrap();
        EosServices::start(shim, &EosProduct::default(), None).unwrap()
    }

    #[test]
    fn signs_in_keeps_achievements_stats_and_presence() {
        let _fake = fake::lock();
        let mut eos = services();
        assert!(!eos.signed_in());
        assert_eq!(eos.user_id(), None);
        eos.update();
        assert!(eos.signed_in());
        assert_eq!(eos.user_id().as_deref(), Some("0002f00dcafe"));
        assert_eq!(eos.user_name().as_deref(), Some("Fake Player"));
        assert_eq!(eos.backend(), "eos");
        assert!(eos.unlock_achievement("FIRST_WIN"));
        assert_eq!(eos.achievement("FIRST_WIN"), Some(true));
        assert_eq!(eos.achievement("NEVER"), Some(false));
        assert!(eos.set_stat("kills", 12.0));
        assert_eq!(eos.stat("kills"), Some(12.0));
        assert_eq!(eos.stat("deaths"), None);
        assert!(eos.set_presence("status", "In a match"));
        // Unsupported: said, not pretended.
        assert!(!eos.cloud_write("save", b"x"));
        assert!(!eos.submit_score("board", 1));
    }

    #[test]
    fn lobbies_relay_and_voice_go_through_the_shim() {
        let _fake = fake::lock();
        let mut eos = services();
        assert!(eos.lobby().is_none());
        assert!(!eos.set_voice(true), "no voice room outside a lobby");
        let id = eos.create_lobby(8, true).expect("a lobby");
        assert!(eos.set_lobby_data("host", "relay:1234"));
        let lobby = eos.lobby().unwrap();
        assert_eq!((lobby.id, lobby.max_members), (id, 8));
        assert_eq!(
            lobby.data.get("host").map(String::as_str),
            Some("relay:1234")
        );
        assert_eq!(lobby.members, ["Fake Player"]);
        assert!(eos.set_voice(true));
        eos.set_voice_muted(true);
        assert_eq!(fake::voice(), (true, true));
        assert_eq!(eos.voice_talking(), 0);

        let mut relay = eos.relay().unwrap();
        assert_eq!(relay.self_id(), 0x0E05_0001);
        fake::deliver(77, &[1, 2, 3]);
        assert_eq!(relay.receive(), Some((77, vec![1, 2, 3])));
        let big = vec![9u8; 6000];
        fake::deliver(78, &big);
        assert_eq!(
            relay.receive(),
            None,
            "a packet past the buffer is dropped, not cut"
        );
        eos.leave_lobby();
        assert!(eos.lobby().is_none());
    }

    #[test]
    fn easy_anti_cheat_kicks_a_modified_client_through_the_shim() {
        let _fake = fake::lock();
        let eos = services();
        let mut server = eos.anti_cheat_server("arena-1").unwrap();
        let mut client = eos.anti_cheat_client();
        client.begin();
        // The engine carries messages between the halves (here, one machine plays both).
        let carry = |server: &mut EosAntiCheatServer, client: &mut EosAntiCheatClient| {
            while let Some((to, message)) = server.take_message() {
                assert_eq!(to, 5);
                client.receive(&message);
            }
            while let Some(message) = client.take_message() {
                server.receive(5, &message);
            }
        };
        server.register(5, "0002f00dcafe");
        carry(&mut server, &mut client);
        assert_eq!(server.take_action(), None, "a clean client stays");
        assert_eq!(client.take_violation(), None);

        fake::set_client_clean(false);
        server.unregister(5);
        server.register(5, "0002f00dcafe");
        carry(&mut server, &mut client);
        assert!(matches!(
            server.take_action(),
            Some(AntiCheatAction::Kick { client: 5, reason }) if reason.contains("integrity")
        ));
        assert!(client.take_violation().is_some());
    }

    #[test]
    fn a_shim_of_another_interface_is_refused() {
        let mut table = fake::table();
        table.interface = 99;
        assert!(EosShim::from_table(table).unwrap_err().contains("99"));
        assert!(
            EosShim::load(Some(Path::new("no/such/dir")))
                .unwrap_err()
                .contains("ackee_eos")
        );
    }
}
