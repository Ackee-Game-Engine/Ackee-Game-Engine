/* ackee_steam: a C shim over Valve's Steamworks (Phase 44b, ADR 0082), interface 5, built against
 * Steamworks SDK 1.65.
 *
 * Loaded at run time by ackee_platform_services. Every function is called from the game's main
 * thread. Strings are NUL-terminated UTF-8. Functions that write a string into a buffer return
 * its full length in bytes, without the NUL, and write at most `len - 1` bytes and a NUL; a
 * caller whose buffer was too short calls again with a longer one. Functions returning int32_t
 * return 1 for success and 0 for failure.
 *
 * A build without the Steamworks SDK exports the same functions as stubs: ackee_steam_interface
 * returns 0 and ackee_steam_init fails with the reason.
 *
 * Interface 2 (Phase 61, 2026-10-10) added ackee_steam_cloud_delete and ackee_steam_lobby_set_owner;
 * steam_api64.dll is delay-loaded on Windows, so init reports it missing; and the relay accepts
 * sessions from players talked to earlier in the run as well as from lobby members.
 *
 * Interface 3 (Phase 44f, ADR 0103) added the DLC functions. An engine refuses a shim that
 * speaks another interface than its own, with the reason in the log, rather than calling what
 * is not there.
 *
 * Interface 4 (Phase 69, ADR 0082's third amendment) added restarting through Steam, leaderboard
 * downloads, lobby search and auth tickets.
 *
 * Interface 5 (ADR 0155) added tickets for the game's own web server (web_ticket_*). */
#ifndef ACKEE_STEAM_H
#define ACKEE_STEAM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The interface this shim speaks: 5, or 0 for a stub built without the SDK. */
uint32_t ackee_steam_interface(void);
/* Interface 4: before init, in a release build: SteamAPI_RestartAppIfNecessary. 1 when the game was
 * started outside Steam and Steam is starting it again, so this copy must quit; 0 to carry on
 * (started by Steam, a steam_appid.txt beside it, or no Valve library to ask). */
int32_t ackee_steam_restart_app_if_necessary(uint32_t app_id);
/* Starts Steam for the game `app_id`; on failure writes why into `error`: "Steam is not running",
 * "steam_api64.dll is not beside ackee_steam.dll", ..., with Steamworks' own message after it. */
int32_t ackee_steam_init(uint32_t app_id, char* error, size_t error_len);
void ackee_steam_shutdown(void);
/* Once a frame: Steam's callbacks. */
void ackee_steam_run_callbacks(void);
size_t ackee_steam_user_name(char* out, size_t len);

/* Achievements and stats (stats are tried as float, then as int). */
int32_t ackee_steam_achievement_set(const char* id);
int32_t ackee_steam_achievement_get(const char* id, int32_t* unlocked);
int32_t ackee_steam_achievement_clear(const char* id);
int32_t ackee_steam_stat_set(const char* name, double value);
int32_t ackee_steam_stat_get(const char* name, double* value);
int32_t ackee_steam_stats_store(void);

/* Leaderboards: finds (or creates) the board and uploads the score, kept where it is the best. */
int32_t ackee_steam_leaderboard_submit(const char* board, int64_t score);
/* Interface 4: asks for rows of a board that exists (never makes one). `range`: 0 ranks `start`
 * to `end` from 1, 1 around the player (`start` rows above as a negative number, `end` below),
 * 2 the player and their friends. `leaderboard_count` is -1 until the rows arrive, then their
 * number; `leaderboard_entry` writes a row's rank and score and returns its player's name. */
int32_t ackee_steam_leaderboard_request(const char* board, int32_t range, int32_t start, int32_t end);
int32_t ackee_steam_leaderboard_count(const char* board);
size_t ackee_steam_leaderboard_entry(const char* board, uint32_t index, int32_t* rank, int64_t* score, char* name,
                                     size_t len);

/* Rich presence. */
int32_t ackee_steam_presence_set(const char* key, const char* value);
void ackee_steam_presence_clear(void);

/* Steam Cloud. `cloud_size` is -1 for a file that is not there. */
int32_t ackee_steam_cloud_write(const char* name, const uint8_t* data, size_t len);
int64_t ackee_steam_cloud_size(const char* name);
int32_t ackee_steam_cloud_read(const char* name, uint8_t* out, size_t len);
uint32_t ackee_steam_cloud_count(void);
size_t ackee_steam_cloud_name(uint32_t index, char* out, size_t len);
int32_t ackee_steam_cloud_delete(const char* name);

/* The overlay. */
int32_t ackee_steam_overlay_active(void);
int32_t ackee_steam_overlay_open(const char* page);

/* DLC (interface 3). `dlc_installed` is SteamApps' BIsDlcInstalled: owned and installed.
 * `store_open` opens the overlay on the DLC's store page (put in the cart and the cart shown
 * when `add_to_cart`), and returns 0 where the overlay is off. `dlc_take_installed` is a DLC
 * whose DlcInstalled_t callback came since the last call, oldest first; 0 for none. */
int32_t ackee_steam_dlc_installed(uint32_t app_id);
int32_t ackee_steam_store_open(uint32_t app_id, int32_t add_to_cart);
uint32_t ackee_steam_dlc_take_installed(void);

/* Lobbies (Phase 44c). `lobby_create` and `lobby_join` wait for Steam's answer; 0 is no lobby. */
uint64_t ackee_steam_lobby_create(uint32_t max_members, int32_t is_public);
int32_t ackee_steam_lobby_join(uint64_t id);
void ackee_steam_lobby_leave(void);
uint64_t ackee_steam_lobby_current(void);
uint32_t ackee_steam_lobby_member_count(void);
size_t ackee_steam_lobby_member_name(uint32_t index, char* out, size_t len);
size_t ackee_steam_lobby_owner_name(char* out, size_t len);
uint32_t ackee_steam_lobby_max_members(void);
size_t ackee_steam_lobby_data_get(const char* key, char* out, size_t len);
int32_t ackee_steam_lobby_data_set(const char* key, const char* value);
/* Hands the lobby to another member, by Steam id; only its owner can (Phase 61). */
int32_t ackee_steam_lobby_set_owner(uint64_t member);
int32_t ackee_steam_invite_overlay(void);
/* A lobby invite the player accepted in Steam since the last call; 0 for none. */
uint64_t ackee_steam_take_invite(void);

/* Steam Datagram Relay (Phase 44c): messages to and from lobby members by their Steam id.
 * `relay_receive` returns the message's length (0 for none), its sender in `from`. */
int32_t ackee_steam_relay_send(uint64_t to, const uint8_t* data, size_t len, int32_t reliable);
size_t ackee_steam_relay_receive(uint64_t* from, uint8_t* out, size_t len);
uint64_t ackee_steam_self_id(void);
uint64_t ackee_steam_lobby_owner_id(void);

/* Lobby search (interface 4). Filters apply to the next search only. Comparisons are Steam's
 * ELobbyComparison (-2 <=, -1 <, 0 ==, 1 >, 2 >=, 3 !=); distance 0 close, 1 default, 2 far,
 * 3 worldwide. `lobby_search` waits for Steam's answer, as creating a lobby does, and returns how
 * many lobbies matched, -1 when Steam did not answer; the results are read by index until the
 * next search. */
void ackee_steam_lobby_filter_text(const char* key, const char* value, int32_t comparison);
void ackee_steam_lobby_filter_number(const char* key, int64_t value, int32_t comparison);
void ackee_steam_lobby_filter_slots(uint32_t slots);
void ackee_steam_lobby_filter_distance(int32_t distance);
void ackee_steam_lobby_filter_count(uint32_t count);
int32_t ackee_steam_lobby_search(void);
uint64_t ackee_steam_lobby_result(uint32_t index);
uint32_t ackee_steam_lobby_result_members(uint64_t lobby);
uint32_t ackee_steam_lobby_result_max(uint64_t lobby);
uint32_t ackee_steam_lobby_result_data_count(uint64_t lobby);
int32_t ackee_steam_lobby_result_data(uint64_t lobby, uint32_t index, char* key, size_t key_len, char* value,
                                      size_t value_len);

/* Auth tickets (interface 4, Phase 69c). `auth_ticket` writes this player's session ticket into
 * `out` once Steam has it ready (waiting, as creating a lobby does) and returns its length, 0 for
 * none; tickets are cancelled at shutdown. `auth_begin` starts checking another player's ticket
 * and returns Steam's EBeginAuthSessionResult (0 started); `auth_poll` is -1 while Steam has not
 * answered, 0 when the ticket is the player's, else Steam's EAuthSessionResponse; `auth_end`
 * ends the check when the player goes. */
size_t ackee_steam_auth_ticket(uint8_t* out, size_t len);
int32_t ackee_steam_auth_begin(uint64_t user, const uint8_t* ticket, size_t len);
int32_t ackee_steam_auth_poll(uint64_t user);
void ackee_steam_auth_end(uint64_t user);

/* Tickets for a web server (interface 5, ADR 0155): ISteamUser::GetAuthTicketForWebApi, which a
 * game's own server checks with the Steam Web API's ISteamUserAuth/AuthenticateUserTicket under
 * the same `identity`. `web_ticket_request` asks Steam for one and returns its handle at once,
 * 0 when Steam would not; the ticket arrives in GetTicketForWebApiResponse_t while the engine runs
 * the callbacks. `web_ticket_poll` is -1 until it has, 0 once the ticket is there (its length in
 * `size`, as much of it as fits in `out`), else Steam's EResult for the failure. `web_ticket_forget`
 * drops what the shim kept of it; tickets are cancelled at shutdown. */
uint32_t ackee_steam_web_ticket_request(const char* identity);
int32_t ackee_steam_web_ticket_poll(uint32_t ticket, uint8_t* out, size_t len, size_t* size);
void ackee_steam_web_ticket_forget(uint32_t ticket);

/* Steam Input (Phase 60b and 60c). Optional: a shim built before them lacks them, and the engine
 * reads pads through gilrs. `input_init` starts Steam Input and returns 0 where it is off for the
 * game. Actions and action sets are named as in the game's Steam Input configuration, which uses
 * the input map's names. `input_kind`: 0 other, 1 Xbox, 2 PlayStation, 3 Switch, 4 Steam
 * Controller, 5 Steam Deck. `input_motion` writes the gyro in radians a second and then the
 * accelerometer in metres a second squared. `input_capabilities`: motion 1, adaptive triggers 2,
 * HD haptics 4. `input_trigger` modes: 0 off, 1 feedback, 2 weapon, 3 vibration, positions and
 * strengths 0 to 1. */
int32_t ackee_steam_input_init(void);
void ackee_steam_input_run_frame(void);
uint32_t ackee_steam_input_controllers(uint64_t* out, uint32_t capacity);
int32_t ackee_steam_input_kind(uint64_t controller);
int32_t ackee_steam_input_action_set(uint64_t controller, const char* set);
int32_t ackee_steam_input_digital(uint64_t controller, const char* action);
int32_t ackee_steam_input_analog(uint64_t controller, const char* action, float* x, float* y);
size_t ackee_steam_input_glyph(uint64_t controller, const char* action, char* out, size_t len);
int32_t ackee_steam_input_on_deck(void);
int32_t ackee_steam_input_motion(uint64_t controller, float* out6);
uint32_t ackee_steam_input_capabilities(uint64_t controller);
void ackee_steam_input_rumble(uint64_t controller, float strong, float weak);
int32_t ackee_steam_input_trigger(uint64_t controller, int32_t right, int32_t mode, float start, float end,
                                  float strength, float frequency);
int32_t ackee_steam_input_haptic(uint64_t controller, int32_t right, float strength, float seconds);

#ifdef __cplusplus
}
#endif

#endif
