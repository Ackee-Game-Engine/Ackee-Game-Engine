/* ackee_eos.h -- the table a shim for Epic Online Services gives the engine (Phase 88e).
 *
 * The engine loads `ackee_eos.dll` (`libackee_eos.so`) from beside the game and calls
 * `ackee_eos_interface(ACKEE_EOS_INTERFACE)`. A shim built against the EOS SDK returns a table
 * it keeps for as long as it is loaded, or NULL for an interface it does not speak. Nothing
 * of Epic's is in the engine's repository: whoever ships with EOS builds the shim against the
 * SDK under Epic's terms. The Rust side is `ackee_platform_services::eos::EosApi`, field for
 * field; `eos::fake` is a table in Rust that behaves as a shim would, for tests.
 *
 * Conventions: every text is UTF-8 and NUL-terminated. A function that fills a buffer returns
 * the length the whole value needs (0 for none), writing it only when it fits with its NUL; a
 * function that fills bytes writes them only when they fit and returns the length either way,
 * dropping a message that did not fit. `int32_t` results are 1 for success, 0 for failure,
 * unless a comment says otherwise. Asynchronous EOS calls complete inside `tick`, except
 * `lobby_create`, which waits for its lobby. EOS's text ids (product users, lobbies, P2P
 * peers) are mapped to non-zero 64-bit handles by the shim.
 */
#ifndef ACKEE_EOS_H
#define ACKEE_EOS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define ACKEE_EOS_INTERFACE 1u

/* Connect credential kinds for `login`. */
#define ACKEE_EOS_LOGIN_DEVICE_ID 0
#define ACKEE_EOS_LOGIN_EPIC 1
#define ACKEE_EOS_LOGIN_STEAM_TICKET 2
#define ACKEE_EOS_LOGIN_OPENID 3

typedef struct AckeeEosApi {
    uint32_t interface; /* ACKEE_EOS_INTERFACE */

    /* Platform: product, sandbox, deployment, client id, client secret. */
    int32_t (*start)(const char *, const char *, const char *, const char *, const char *);
    void (*shutdown)(void);
    void (*tick)(void);

    /* Sign-in (Connect). login_state: 0 none, 1 signing in, 2 signed in, -1 failed. */
    int32_t (*login)(int32_t kind, const char *token);
    int32_t (*login_state)(void);
    size_t (*user_id)(char *out, size_t capacity);
    size_t (*display_name)(char *out, size_t capacity);

    /* Achievements, stats (ingested), presence. */
    int32_t (*achievement_unlock)(const char *id);
    int32_t (*achievement_get)(const char *id, int32_t *unlocked);
    int32_t (*stat_ingest)(const char *name, int64_t amount);
    int32_t (*stat_get)(const char *name, int64_t *value);
    int32_t (*presence_set)(const char *key, const char *value);
    void (*presence_clear)(void);

    /* Lobbies: handles, 0 for none. */
    uint64_t (*lobby_create)(uint32_t max_members, int32_t is_public);
    int32_t (*lobby_join)(uint64_t lobby);
    void (*lobby_leave)(void);
    uint64_t (*lobby_current)(void);
    uint32_t (*lobby_member_count)(void);
    size_t (*lobby_member_name)(uint32_t index, char *out, size_t capacity);
    size_t (*lobby_owner_name)(char *out, size_t capacity);
    uint32_t (*lobby_max_members)(void);
    int32_t (*lobby_attribute_set)(const char *key, const char *value);
    size_t (*lobby_attribute_get)(const char *key, char *out, size_t capacity);
    uint32_t (*lobby_attribute_count)(void);
    size_t (*lobby_attribute_key)(uint32_t index, char *out, size_t capacity);

    /* The P2P relay, which the engine's relay transport runs over. */
    uint64_t (*p2p_self_id)(void);
    int32_t (*p2p_send)(uint64_t to, const uint8_t *data, size_t length, int32_t reliable);
    size_t (*p2p_receive)(uint64_t *from, uint8_t *out, size_t capacity);

    /* Voice: the current lobby's RTC room. */
    int32_t (*rtc_join)(void);
    void (*rtc_leave)(void);
    void (*rtc_set_muted)(int32_t muted);
    uint32_t (*rtc_talking_count)(void);

    /* Easy Anti-Cheat, client. */
    int32_t (*ac_client_begin)(void);
    void (*ac_client_end)(void);
    void (*ac_client_receive)(const uint8_t *data, size_t length);
    size_t (*ac_client_poll_message)(uint8_t *out, size_t capacity);
    size_t (*ac_client_poll_violation)(char *out, size_t capacity);

    /* Easy Anti-Cheat, server. Clients are the engine's ids; poll_action: 0 none, 1 kick. */
    int32_t (*ac_server_begin)(const char *server_name);
    void (*ac_server_end)(void);
    int32_t (*ac_server_register)(uint64_t client, const char *product_user_id);
    void (*ac_server_unregister)(uint64_t client);
    void (*ac_server_receive)(uint64_t client, const uint8_t *data, size_t length);
    size_t (*ac_server_poll_message)(uint64_t *client, uint8_t *out, size_t capacity);
    int32_t (*ac_server_poll_action)(uint64_t *client, char *reason, size_t capacity);
} AckeeEosApi;

/* The shim's one export. */
const AckeeEosApi *ackee_eos_interface(uint32_t interface);

#ifdef __cplusplus
}
#endif

#endif /* ACKEE_EOS_H */
