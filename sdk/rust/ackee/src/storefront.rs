//! Platform services, lobbies, the relay and tests (ABI 1.30, Phase 44).
//!
//! The store the game was started from -- Steam, or none -- through one set of calls. What
//! gameplay unlocks, sets and submits is recorded by the engine whatever the store said and
//! written into the game report, so a replay on any machine checks it. Lobbies gather players,
//! and a listen server hosts them over the store's relay, which reaches players behind NAT.
//!
//! A test component (`#[ackee::test]`) reports with [`Context::test_fail`], [`Context::check`]
//! and [`Context::test_pass`].
//!
//! DLC (ABI 1.50, Phase 44f): [`Context::dlc_owned`], [`Context::open_store`] and
//! [`Context::take_dlc_installed`]. Without a store (`ackee run`, tests) nothing is owned,
//! unless `ACKEE_FAKE_DLC=<id>,<id>` names it.
//!
//! On an engine older than 1.30 every call does nothing and answers `false` or `None`, and on
//! one older than 1.50 the DLC calls do.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

impl Context<'_> {
    /// Whether the host has the ABI 1.30 calls.
    pub fn has_storefront(&self) -> bool {
        self.api().abi_minor >= ACKEE_STOREFRONT_MINOR
    }

    /// Unlocks an achievement. Whether this run had not unlocked it before.
    pub fn unlock_achievement(&mut self, id: &str) -> bool {
        // SAFETY: `id` is valid for its length.
        self.has_storefront()
            && unsafe {
                (self.api().achievement_unlock)(self.raw.host, id.as_ptr().cast(), id.len())
            }
    }

    /// Whether an achievement is unlocked, in this run or by the store's account.
    pub fn achievement_unlocked(&self, id: &str) -> bool {
        // SAFETY: as above.
        self.has_storefront()
            && unsafe {
                (self.api().achievement_unlocked)(self.raw.host, id.as_ptr().cast(), id.len())
            }
    }

    /// Sets a stat. False for a value that is not finite.
    pub fn set_stat(&mut self, name: &str, value: f64) -> bool {
        // SAFETY: as above.
        self.has_storefront()
            && unsafe {
                (self.api().stat_set)(self.raw.host, name.as_ptr().cast(), name.len(), value)
            }
    }

    /// A stat: as this run set it, or as the store has it.
    pub fn stat(&self, name: &str) -> Option<f64> {
        if !self.has_storefront() {
            return None;
        }
        let mut value = 0.0;
        // SAFETY: as above, and a writable value.
        unsafe {
            (self.api().stat_get)(self.raw.host, name.as_ptr().cast(), name.len(), &mut value)
        }
        .then_some(value)
    }

    /// Submits a score to a leaderboard; the store keeps the player's best.
    pub fn submit_score(&mut self, board: &str, score: i64) {
        if self.has_storefront() {
            // SAFETY: as above.
            unsafe {
                (self.api().leaderboard_submit)(
                    self.raw.host,
                    board.as_ptr().cast(),
                    board.len(),
                    score,
                )
            };
        }
    }

    /// Sets what the player's friends see they are doing; an empty value clears the key.
    pub fn set_presence(&mut self, key: &str, value: &str) {
        if self.has_storefront() {
            // SAFETY: both strings are valid for their lengths.
            unsafe {
                (self.api().presence_set)(
                    self.raw.host,
                    key.as_ptr().cast(),
                    key.len(),
                    value.as_ptr().cast(),
                    value.len(),
                );
            }
        }
    }

    /// Whether the store's overlay is over the game: pause for it.
    pub fn overlay_active(&self) -> bool {
        // SAFETY: a plain call.
        self.has_storefront() && unsafe { (self.api().overlay_active)(self.raw.host) }
    }

    /// Creates a lobby with the player in it; `None` without lobbies.
    pub fn create_lobby(&mut self, max_members: u32, public: bool) -> Option<u64> {
        if !self.has_storefront() {
            return None;
        }
        // SAFETY: plain values.
        let id = unsafe { (self.api().lobby_create)(self.raw.host, max_members, public) };
        (id != 0).then_some(id)
    }

    /// Joins a lobby. Whether it could.
    pub fn join_lobby(&mut self, id: u64) -> bool {
        // SAFETY: plain values.
        self.has_storefront() && unsafe { (self.api().lobby_join)(self.raw.host, id) }
    }

    /// Leaves the lobby the player is in.
    pub fn leave_lobby(&mut self) {
        if self.has_storefront() {
            // SAFETY: a plain call.
            unsafe { (self.api().lobby_leave)(self.raw.host) };
        }
    }

    /// Opens the store's page for inviting friends to the lobby.
    pub fn invite_to_lobby(&mut self) -> bool {
        // SAFETY: a plain call.
        self.has_storefront() && unsafe { (self.api().lobby_invite)(self.raw.host) }
    }

    /// The lobby an invite the player accepted outside the game names, once.
    pub fn take_lobby_invite(&mut self) -> Option<u64> {
        if !self.has_storefront() {
            return None;
        }
        // SAFETY: a plain call.
        let id = unsafe { (self.api().lobby_take_invite)(self.raw.host) };
        (id != 0).then_some(id)
    }

    /// Hosts a listen server over the store's relay for the lobby this player owns, from the
    /// end of the frame. Whether it was asked for.
    pub fn host_over_relay(&mut self) -> bool {
        // SAFETY: a plain call.
        self.has_storefront() && unsafe { (self.api().net_host_relay)(self.raw.host) } == ACKEE_OK
    }

    /// Joins the lobby's host over the store's relay, from the end of the frame.
    pub fn join_over_relay(&mut self) -> bool {
        // SAFETY: a plain call.
        self.has_storefront() && unsafe { (self.api().net_join_relay)(self.raw.host) } == ACKEE_OK
    }

    /// Whether the host has the ABI 1.50 DLC calls.
    pub fn has_dlc(&self) -> bool {
        self.api().abi_minor >= ACKEE_DLC_MINOR
    }

    /// Whether the player owns and has installed DLC `app_id` (SteamApps::BIsDlcInstalled).
    /// False without platform services (`ackee run`, tests), unless `ACKEE_FAKE_DLC` names it.
    /// The question and its answer go into the game report.
    pub fn dlc_owned(&self, app_id: u32) -> bool {
        // SAFETY: a plain call.
        self.has_dlc() && unsafe { (self.api().dlc_owned)(self.raw.host, app_id) }
    }

    /// Opens the Steam overlay on DLC `app_id`'s store page (SteamFriends::
    /// ActivateGameOverlayToStore, with k_EOverlayToStoreFlag_None, or _AddToCartAndShow when
    /// `add_to_cart`). False when it could not (no Steam, overlay disabled), so the game can say
    /// "open the Steam store" instead. Under `ACKEE_FAKE_DLC` it opens nothing and says it did.
    pub fn open_store(&mut self, app_id: u32, add_to_cart: bool) -> bool {
        // SAFETY: a plain call.
        self.has_dlc() && unsafe { (self.api().store_open)(self.raw.host, app_id, add_to_cart) }
    }

    /// A DLC that finished installing since the last call (the DlcInstalled_t callback), so the
    /// game can unlock it without a restart. None when nothing new.
    pub fn take_dlc_installed(&mut self) -> Option<u32> {
        if !self.has_dlc() {
            return None;
        }
        // SAFETY: a plain call.
        let app_id = unsafe { (self.api().dlc_take_installed)(self.raw.host) };
        (app_id != 0).then_some(app_id)
    }

    /// Fails the test running now with `message`; the first failure is the test's.
    pub fn test_fail(&mut self, message: &str) {
        if self.has_storefront() {
            // SAFETY: as above.
            unsafe {
                (self.api().test_fail)(self.raw.host, message.as_ptr().cast(), message.len())
            };
        }
    }

    /// Fails the test with `message` unless `condition` holds. Returns `condition`.
    pub fn check(&mut self, condition: bool, message: &str) -> bool {
        if !condition {
            self.test_fail(message);
        }
        condition
    }

    /// Ends the test running now as passed.
    pub fn test_pass(&mut self) {
        if self.has_storefront() {
            // SAFETY: a plain call.
            unsafe { (self.api().test_pass)(self.raw.host) };
        }
    }
}

impl Context<'_> {
    /// Whether the engine says why the store is off (ABI 1.49).
    pub fn has_services_reason(&self) -> bool {
        self.api().abi_minor >= ACKEE_SERVICES_REASON_MINOR
    }

    /// Why the store's services (Steam, or any other) are off, for a menu to show; `None` when
    /// they are on, and on an older engine.
    pub fn platform_services_reason(&self) -> Option<String> {
        if !self.has_services_reason() {
            return None;
        }
        let reason = read_text(|buffer| {
            // SAFETY: `buffer` is writable for its length.
            unsafe {
                (self.api().platform_services_reason)(
                    self.raw.host,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            }
        });
        (!reason.is_empty()).then_some(reason)
    }

    /// Whether the engine deletes save slots (ABI 1.49).
    pub fn has_save_delete(&self) -> bool {
        self.api().abi_minor >= ACKEE_SAVE_DELETE_MINOR
    }

    /// Deletes a save slot, its backup and its copy in the store's cloud storage, at once.
    /// Whether there was anything to delete; false on an older engine.
    pub fn delete_save(&mut self, slot: &str) -> bool {
        // SAFETY: `slot` is valid for its length.
        self.has_save_delete()
            && unsafe { (self.api().save_delete)(self.raw.host, slot.as_ptr().cast(), slot.len()) }
    }
}
