/* ackee_steam: a C shim over Valve's Steamworks (Phase 44b, ADR 0082), interface 1.
 *
 * Loaded at run time by ackee_platform_services. Every function is called from the game's main
 * thread. Strings are NUL-terminated UTF-8. Functions that write a string into a buffer return
 * its full length in bytes, without the NUL, and write at most `len - 1` bytes and a NUL; a
 * caller whose buffer was too short calls again with a longer one. Functions returning int32_t
 * return 1 for success and 0 for failure.
 *
 * A build without the Steamworks SDK exports the same functions as stubs: ackee_steam_interface
 * returns 0 and ackee_steam_init fails with the reason. */
#ifndef ACKEE_STEAM_H
#define ACKEE_STEAM_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The interface this shim speaks: 1, or 0 for a stub built without the SDK. */
uint32_t ackee_steam_interface(void);
/* Starts Steam for the game `app_id`; on failure writes why into `error`. */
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

/* Rich presence. */
int32_t ackee_steam_presence_set(const char* key, const char* value);
void ackee_steam_presence_clear(void);

/* Steam Cloud. `cloud_size` is -1 for a file that is not there. */
int32_t ackee_steam_cloud_write(const char* name, const uint8_t* data, size_t len);
int64_t ackee_steam_cloud_size(const char* name);
int32_t ackee_steam_cloud_read(const char* name, uint8_t* out, size_t len);
uint32_t ackee_steam_cloud_count(void);
size_t ackee_steam_cloud_name(uint32_t index, char* out, size_t len);

/* The overlay. */
int32_t ackee_steam_overlay_active(void);
int32_t ackee_steam_overlay_open(const char* page);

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
int32_t ackee_steam_invite_overlay(void);
/* A lobby invite the player accepted in Steam since the last call; 0 for none. */
uint64_t ackee_steam_take_invite(void);

/* Steam Datagram Relay (Phase 44c): messages to and from lobby members by their Steam id.
 * `relay_receive` returns the message's length (0 for none), its sender in `from`. */
int32_t ackee_steam_relay_send(uint64_t to, const uint8_t* data, size_t len, int32_t reliable);
size_t ackee_steam_relay_receive(uint64_t* from, uint8_t* out, size_t len);
uint64_t ackee_steam_self_id(void);
uint64_t ackee_steam_lobby_owner_id(void);

#ifdef __cplusplus
}
#endif

#endif
