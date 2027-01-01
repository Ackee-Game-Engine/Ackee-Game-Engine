//! A C shim over Valve's Steamworks (Phase 44b and 44c, DLC in interface 3, Phase 69 in
//! interface 4), loaded at run time by `ackee_platform_services::steam` (ADR 0082, ADR 0103).
//!
//! The work is in `src/shim.cpp`, which `build.rs` compiles against the Steamworks SDK when
//! `STEAMWORKS_SDK` names it. Its functions are called `ackee_steam_impl_*`; this file re-exports
//! each under the `ackee_steam_*` name `include/ackee_steam.h` documents, which puts them in the
//! library's export table.
//!
//! Built without the SDK -- in this repository's CI, or anywhere Valve's SDK is not installed --
//! every function is a stub: [`ackee_steam_interface`] returns 0, init fails with the reason,
//! and the rest answer "nothing", so a game falls back to the null backend rather than failing
//! to load.
#![expect(
    unsafe_code,
    reason = "the Steam shim is loaded and called through FFI"
)]

use std::ffi::c_char;

/// Writes a reason into a caller's buffer.
#[cfg(not(ackee_steam_sdk))]
fn write_reason(out: *mut c_char, len: usize, reason: &[u8]) {
    if !out.is_null() && len > 0 {
        let length = reason.len().min(len - 1);
        // SAFETY: the caller promises `out` points at `len` writable bytes; at most `len - 1`
        // bytes and the terminating NUL are written.
        unsafe {
            std::ptr::copy_nonoverlapping(reason.as_ptr(), out.cast::<u8>(), length);
            *out.add(length) = 0;
        }
    }
}

/// Declares each shim function once: the C++ import (with the SDK) and the exported wrapper
/// (always), whose body is the stub expression when the SDK is absent.
macro_rules! shim {
    ($(
        fn $name:ident => $imp:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? = $stub:expr;
    )*) => {
        #[cfg(ackee_steam_sdk)]
        unsafe extern "C" {
            $(fn $imp($($arg: $ty),*) $(-> $ret)?;)*
        }

        $(
            /// See `include/ackee_steam.h`.
            ///
            /// # Safety
            ///
            /// Pointers must be valid as `include/ackee_steam.h` describes: NUL-terminated
            /// strings, and buffers writable for the lengths given.
            #[unsafe(no_mangle)]
            #[allow(unused_variables, clippy::unused_unit)]
            pub unsafe extern "C" fn $name($($arg: $ty),*) $(-> $ret)? {
                #[cfg(ackee_steam_sdk)]
                // SAFETY: forwarded under the caller's contract.
                return unsafe { $imp($($arg),*) };
                #[cfg(not(ackee_steam_sdk))]
                return $stub;
            }
        )*
    };
}

shim! {
    fn ackee_steam_interface => ackee_steam_impl_interface() -> u32 = 0;
    fn ackee_steam_init => ackee_steam_impl_init(app_id: u32, error: *mut c_char, error_len: usize) -> i32 = {
        write_reason(
            error,
            error_len,
            b"ackee_steam was built without the Steamworks SDK \
              (set STEAMWORKS_SDK to the SDK's directory and rebuild ackee_steam)",
        );
        0
    };
    fn ackee_steam_restart_app_if_necessary => ackee_steam_impl_restart_app_if_necessary(app_id: u32) -> i32 = 0;
    fn ackee_steam_shutdown => ackee_steam_impl_shutdown() = ();
    fn ackee_steam_run_callbacks => ackee_steam_impl_run_callbacks() = ();
    fn ackee_steam_user_name => ackee_steam_impl_user_name(out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_achievement_set => ackee_steam_impl_achievement_set(id: *const c_char) -> i32 = 0;
    fn ackee_steam_achievement_get => ackee_steam_impl_achievement_get(id: *const c_char, unlocked: *mut i32) -> i32 = 0;
    fn ackee_steam_achievement_clear => ackee_steam_impl_achievement_clear(id: *const c_char) -> i32 = 0;
    fn ackee_steam_stat_set => ackee_steam_impl_stat_set(name: *const c_char, value: f64) -> i32 = 0;
    fn ackee_steam_stat_get => ackee_steam_impl_stat_get(name: *const c_char, value: *mut f64) -> i32 = 0;
    fn ackee_steam_stats_store => ackee_steam_impl_stats_store() -> i32 = 0;
    fn ackee_steam_leaderboard_submit => ackee_steam_impl_leaderboard_submit(board: *const c_char, score: i64) -> i32 = 0;
    fn ackee_steam_leaderboard_request => ackee_steam_impl_leaderboard_request(board: *const c_char, range: i32, start: i32, end: i32) -> i32 = 0;
    fn ackee_steam_leaderboard_count => ackee_steam_impl_leaderboard_count(board: *const c_char) -> i32 = -1;
    fn ackee_steam_leaderboard_entry => ackee_steam_impl_leaderboard_entry(board: *const c_char, index: u32, rank: *mut i32, score: *mut i64, name: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_presence_set => ackee_steam_impl_presence_set(key: *const c_char, value: *const c_char) -> i32 = 0;
    fn ackee_steam_presence_clear => ackee_steam_impl_presence_clear() = ();
    fn ackee_steam_cloud_write => ackee_steam_impl_cloud_write(name: *const c_char, data: *const u8, len: usize) -> i32 = 0;
    fn ackee_steam_cloud_size => ackee_steam_impl_cloud_size(name: *const c_char) -> i64 = -1;
    fn ackee_steam_cloud_read => ackee_steam_impl_cloud_read(name: *const c_char, out: *mut u8, len: usize) -> i32 = 0;
    fn ackee_steam_cloud_count => ackee_steam_impl_cloud_count() -> u32 = 0;
    fn ackee_steam_cloud_name => ackee_steam_impl_cloud_name(index: u32, out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_cloud_delete => ackee_steam_impl_cloud_delete(name: *const c_char) -> i32 = 0;
    fn ackee_steam_overlay_active => ackee_steam_impl_overlay_active() -> i32 = 0;
    fn ackee_steam_overlay_open => ackee_steam_impl_overlay_open(page: *const c_char) -> i32 = 0;
    fn ackee_steam_dlc_installed => ackee_steam_impl_dlc_installed(app_id: u32) -> i32 = 0;
    fn ackee_steam_store_open => ackee_steam_impl_store_open(app_id: u32, add_to_cart: i32) -> i32 = 0;
    fn ackee_steam_dlc_take_installed => ackee_steam_impl_dlc_take_installed() -> u32 = 0;
    fn ackee_steam_lobby_create => ackee_steam_impl_lobby_create(max_members: u32, is_public: i32) -> u64 = 0;
    fn ackee_steam_lobby_join => ackee_steam_impl_lobby_join(id: u64) -> i32 = 0;
    fn ackee_steam_lobby_leave => ackee_steam_impl_lobby_leave() = ();
    fn ackee_steam_lobby_current => ackee_steam_impl_lobby_current() -> u64 = 0;
    fn ackee_steam_lobby_member_count => ackee_steam_impl_lobby_member_count() -> u32 = 0;
    fn ackee_steam_lobby_member_name => ackee_steam_impl_lobby_member_name(index: u32, out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_lobby_owner_name => ackee_steam_impl_lobby_owner_name(out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_lobby_max_members => ackee_steam_impl_lobby_max_members() -> u32 = 0;
    fn ackee_steam_lobby_data_get => ackee_steam_impl_lobby_data_get(key: *const c_char, out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_lobby_data_set => ackee_steam_impl_lobby_data_set(key: *const c_char, value: *const c_char) -> i32 = 0;
    fn ackee_steam_lobby_set_owner => ackee_steam_impl_lobby_set_owner(member: u64) -> i32 = 0;
    fn ackee_steam_invite_overlay => ackee_steam_impl_invite_overlay() -> i32 = 0;
    fn ackee_steam_take_invite => ackee_steam_impl_take_invite() -> u64 = 0;
    fn ackee_steam_relay_send => ackee_steam_impl_relay_send(to: u64, data: *const u8, len: usize, reliable: i32) -> i32 = 0;
    fn ackee_steam_relay_receive => ackee_steam_impl_relay_receive(from: *mut u64, out: *mut u8, len: usize) -> usize = 0;
    fn ackee_steam_self_id => ackee_steam_impl_self_id() -> u64 = 0;
    fn ackee_steam_lobby_owner_id => ackee_steam_impl_lobby_owner_id() -> u64 = 0;
    fn ackee_steam_lobby_filter_text => ackee_steam_impl_lobby_filter_text(key: *const c_char, value: *const c_char, comparison: i32) = ();
    fn ackee_steam_lobby_filter_number => ackee_steam_impl_lobby_filter_number(key: *const c_char, value: i64, comparison: i32) = ();
    fn ackee_steam_lobby_filter_slots => ackee_steam_impl_lobby_filter_slots(slots: u32) = ();
    fn ackee_steam_lobby_filter_distance => ackee_steam_impl_lobby_filter_distance(distance: i32) = ();
    fn ackee_steam_lobby_filter_count => ackee_steam_impl_lobby_filter_count(count: u32) = ();
    fn ackee_steam_lobby_search => ackee_steam_impl_lobby_search() -> i32 = -1;
    fn ackee_steam_lobby_result => ackee_steam_impl_lobby_result(index: u32) -> u64 = 0;
    fn ackee_steam_lobby_result_members => ackee_steam_impl_lobby_result_members(lobby: u64) -> u32 = 0;
    fn ackee_steam_lobby_result_max => ackee_steam_impl_lobby_result_max(lobby: u64) -> u32 = 0;
    fn ackee_steam_lobby_result_data_count => ackee_steam_impl_lobby_result_data_count(lobby: u64) -> u32 = 0;
    fn ackee_steam_lobby_result_data => ackee_steam_impl_lobby_result_data(lobby: u64, index: u32, key: *mut c_char, key_len: usize, value: *mut c_char, value_len: usize) -> i32 = 0;
    fn ackee_steam_auth_ticket => ackee_steam_impl_auth_ticket(out: *mut u8, len: usize) -> usize = 0;
    fn ackee_steam_auth_begin => ackee_steam_impl_auth_begin(user: u64, ticket: *const u8, len: usize) -> i32 = 5;
    fn ackee_steam_auth_poll => ackee_steam_impl_auth_poll(user: u64) -> i32 = 5;
    fn ackee_steam_auth_end => ackee_steam_impl_auth_end(user: u64) = ();
    fn ackee_steam_input_init => ackee_steam_impl_input_init() -> i32 = 0;
    fn ackee_steam_input_run_frame => ackee_steam_impl_input_run_frame() = ();
    fn ackee_steam_input_controllers => ackee_steam_impl_input_controllers(out: *mut u64, capacity: u32) -> u32 = 0;
    fn ackee_steam_input_kind => ackee_steam_impl_input_kind(controller: u64) -> i32 = 0;
    fn ackee_steam_input_action_set => ackee_steam_impl_input_action_set(controller: u64, set: *const c_char) -> i32 = 0;
    fn ackee_steam_input_digital => ackee_steam_impl_input_digital(controller: u64, action: *const c_char) -> i32 = 0;
    fn ackee_steam_input_analog => ackee_steam_impl_input_analog(controller: u64, action: *const c_char, x: *mut f32, y: *mut f32) -> i32 = 0;
    fn ackee_steam_input_glyph => ackee_steam_impl_input_glyph(controller: u64, action: *const c_char, out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_input_on_deck => ackee_steam_impl_input_on_deck() -> i32 = 0;
    fn ackee_steam_input_motion => ackee_steam_impl_input_motion(controller: u64, out6: *mut f32) -> i32 = 0;
    fn ackee_steam_input_capabilities => ackee_steam_impl_input_capabilities(controller: u64) -> u32 = 0;
    fn ackee_steam_input_rumble => ackee_steam_impl_input_rumble(controller: u64, strong: f32, weak: f32) = ();
    fn ackee_steam_input_trigger => ackee_steam_impl_input_trigger(controller: u64, right: i32, mode: i32, start: f32, end: f32, strength: f32, frequency: f32) -> i32 = 0;
    fn ackee_steam_workshop_publish => ackee_steam_impl_workshop_publish(item: u64, folder: *const c_char, title: *const c_char, description: *const c_char, tag: *const c_char, visibility: i32, note: *const c_char) -> i32 = 0;
    fn ackee_steam_workshop_status => ackee_steam_impl_workshop_status(item: *mut u64, sent: *mut u64, total: *mut u64) -> i32 = 0;
    fn ackee_steam_workshop_subscribe => ackee_steam_impl_workshop_subscribe(item: u64, on: i32) -> i32 = 0;
    fn ackee_steam_workshop_items => ackee_steam_impl_workshop_items(out: *mut u64, capacity: u32) -> u32 = 0;
    fn ackee_steam_workshop_item_state => ackee_steam_impl_workshop_item_state(item: u64) -> u32 = 0;
    fn ackee_steam_workshop_item_folder => ackee_steam_impl_workshop_item_folder(item: u64, out: *mut c_char, len: usize) -> usize = 0;
    fn ackee_steam_workshop_open => ackee_steam_impl_workshop_open(item: u64) -> i32 = 0;
    fn ackee_steam_input_haptic => ackee_steam_impl_input_haptic(controller: u64, right: i32, strength: f32, seconds: f32) -> i32 = 0;
}

#[cfg(all(test, not(ackee_steam_sdk)))]
mod tests {
    use super::*;

    #[test]
    fn the_stub_says_it_has_no_steam() {
        // SAFETY: plain calls with a writable buffer.
        unsafe {
            assert_eq!(ackee_steam_interface(), 0);
            let mut error = [0u8; 256];
            assert_eq!(
                ackee_steam_init(480, error.as_mut_ptr().cast(), error.len()),
                0
            );
            let end = error.iter().position(|&b| b == 0).unwrap();
            let reason = std::str::from_utf8(&error[..end]).unwrap();
            assert!(reason.contains("STEAMWORKS_SDK"), "{reason}");
            assert_eq!(ackee_steam_cloud_size(c"x".as_ptr()), -1);
            assert_eq!(ackee_steam_dlc_installed(480), 0);
            assert_eq!(ackee_steam_store_open(480, 1), 0);
            assert_eq!(ackee_steam_dlc_take_installed(), 0);
            // Interface 4: nothing to restart through, no rows, no lobbies, no tickets.
            assert_eq!(ackee_steam_restart_app_if_necessary(480), 0);
            assert_eq!(ackee_steam_leaderboard_count(c"x".as_ptr()), -1);
            assert_eq!(ackee_steam_lobby_search(), -1);
            let mut ticket = [0u8; 16];
            assert_eq!(
                ackee_steam_auth_ticket(ticket.as_mut_ptr(), ticket.len()),
                0
            );
            assert_ne!(ackee_steam_auth_begin(1, ticket.as_ptr(), 0), 0);
        }
    }
}
