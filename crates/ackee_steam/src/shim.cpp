// The Steamworks half of ackee_steam (Phase 44b and 44c, ADR 0082; DLC, ADR 0098). Compiled by
// build.rs only when STEAMWORKS_SDK names Valve's SDK; src/lib.rs re-exports each function under
// the name include/ackee_steam.h documents. Every function runs on the game's main thread.

#include "ackee_steam.h"

#include <chrono>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <string>
#include <thread>

#include <steam/steam_api.h>
#include <steam/isteamdualsense.h>
#include <steam/isteaminput.h>
#include <steam/isteamnetworkingmessages.h>

#include <algorithm>
#include <cmath>

namespace {

size_t copy_out(const std::string& text, char* out, size_t len) {
    if (out != nullptr && len > 0) {
        const size_t n = text.size() < len - 1 ? text.size() : len - 1;
        std::memcpy(out, text.data(), n);
        out[n] = '\0';
    }
    return text.size();
}

// Runs Steam's callbacks until `done` or ten seconds pass: for the calls the engine makes as
// questions with answers (creating and joining a lobby), which a game makes from a menu.
template <typename F>
bool wait_for(F done) {
    const auto until = std::chrono::steady_clock::now() + std::chrono::seconds(10);
    while (!done()) {
        if (std::chrono::steady_clock::now() > until) {
            return false;
        }
        SteamAPI_RunCallbacks();
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    return true;
}

class Callbacks {
public:
    bool overlay = false;
    uint64 invite = 0;
    uint64 lobby = 0;
    bool lobby_answered = false;
    std::map<std::string, SteamLeaderboard_t> boards;
    std::map<std::string, int64_t> pending_scores;

    STEAM_CALLBACK(Callbacks, on_overlay, GameOverlayActivated_t) { overlay = pParam->m_bActive != 0; }
    STEAM_CALLBACK(Callbacks, on_join_requested, GameLobbyJoinRequested_t) {
        invite = pParam->m_steamIDLobby.ConvertToUint64();
    }
    // A DLC bought (or re-enabled) while the game runs finished installing: queued, oldest
    // first, for ackee_steam_dlc_take_installed.
    std::deque<AppId_t> dlc_installed;
    STEAM_CALLBACK(Callbacks, on_dlc_installed, DlcInstalled_t) { dlc_installed.push_back(pParam->m_nAppID); }
    STEAM_CALLBACK(Callbacks, on_session_request, SteamNetworkingMessagesSessionRequest_t) {
        // Lobby members only: anyone else's messages are refused.
        const CSteamID from = pParam->m_identityRemote.GetSteamID();
        if (lobby == 0) {
            return;
        }
        const CSteamID room(lobby);
        const int count = SteamMatchmaking()->GetNumLobbyMembers(room);
        for (int i = 0; i < count; ++i) {
            if (SteamMatchmaking()->GetLobbyMemberByIndex(room, i) == from) {
                SteamNetworkingMessages()->AcceptSessionWithUser(pParam->m_identityRemote);
                return;
            }
        }
    }

    void find_board(const std::string& name) {
        const SteamAPICall_t call = SteamUserStats()->FindOrCreateLeaderboard(
            name.c_str(), k_ELeaderboardSortMethodDescending, k_ELeaderboardDisplayTypeNumeric);
        // One call result a board, kept for the run: a board is looked for once.
        board_calls[name].Set(call, this, &Callbacks::on_board_found);
    }

    void on_board_found(LeaderboardFindResult_t* found, bool failure) {
        if (failure || !found->m_bLeaderboardFound) {
            return;
        }
        const std::string name = SteamUserStats()->GetLeaderboardName(found->m_hSteamLeaderboard);
        boards[name] = found->m_hSteamLeaderboard;
        auto score = pending_scores.find(name);
        if (score != pending_scores.end()) {
            upload(found->m_hSteamLeaderboard, score->second);
            pending_scores.erase(score);
        }
    }

    static void upload(SteamLeaderboard_t board, int64_t score) {
        const int32 value = score > INT32_MAX ? INT32_MAX : (score < INT32_MIN ? INT32_MIN : int32(score));
        SteamUserStats()->UploadLeaderboardScore(board, k_ELeaderboardUploadScoreMethodKeepBest, value, nullptr, 0);
    }

    void on_lobby_created(LobbyCreated_t* created, bool failure) {
        lobby_answered = true;
        lobby = (!failure && created->m_eResult == k_EResultOK) ? created->m_ulSteamIDLobby : 0;
    }

    void on_lobby_entered(LobbyEnter_t* entered, bool failure) {
        lobby_answered = true;
        lobby = (!failure && entered->m_EChatRoomEnterResponse == k_EChatRoomEnterResponseSuccess)
                    ? entered->m_ulSteamIDLobby
                    : 0;
    }

    CCallResult<Callbacks, LobbyCreated_t> lobby_created;
    CCallResult<Callbacks, LobbyEnter_t> lobby_entered;

private:
    std::map<std::string, CCallResult<Callbacks, LeaderboardFindResult_t>> board_calls;
};

Callbacks* g_callbacks = nullptr;

}  // namespace

extern "C" {

uint32_t ackee_steam_impl_interface(void) { return 2; }

int32_t ackee_steam_impl_init(uint32_t app_id, char* error, size_t error_len) {
    // A game started outside Steam (a developer's run, a test) names its app here rather than in
    // a steam_appid.txt beside the executable.
    const std::string id = std::to_string(app_id);
#ifdef _WIN32
    _putenv_s("SteamAppId", id.c_str());
#else
    setenv("SteamAppId", id.c_str(), 1);
#endif
    SteamErrMsg message{};
    if (SteamAPI_InitEx(&message) != k_ESteamAPIInitResult_OK) {
        copy_out(message[0] != '\0' ? std::string(message) : std::string("SteamAPI_InitEx failed"), error, error_len);
        return 0;
    }
    g_callbacks = new Callbacks();
    return 1;
}

void ackee_steam_impl_shutdown(void) {
    delete g_callbacks;
    g_callbacks = nullptr;
    SteamAPI_Shutdown();
}

void ackee_steam_impl_run_callbacks(void) { SteamAPI_RunCallbacks(); }

size_t ackee_steam_impl_user_name(char* out, size_t len) {
    return copy_out(SteamFriends()->GetPersonaName(), out, len);
}

int32_t ackee_steam_impl_achievement_set(const char* id) { return SteamUserStats()->SetAchievement(id) ? 1 : 0; }

int32_t ackee_steam_impl_achievement_get(const char* id, int32_t* unlocked) {
    bool achieved = false;
    if (!SteamUserStats()->GetAchievement(id, &achieved)) {
        return 0;
    }
    *unlocked = achieved ? 1 : 0;
    return 1;
}

int32_t ackee_steam_impl_achievement_clear(const char* id) { return SteamUserStats()->ClearAchievement(id) ? 1 : 0; }

int32_t ackee_steam_impl_stat_set(const char* name, double value) {
    if (SteamUserStats()->SetStat(name, float(value))) {
        return 1;
    }
    return SteamUserStats()->SetStat(name, int32(value)) ? 1 : 0;
}

int32_t ackee_steam_impl_stat_get(const char* name, double* value) {
    float f = 0.0f;
    if (SteamUserStats()->GetStat(name, &f)) {
        *value = f;
        return 1;
    }
    int32 i = 0;
    if (SteamUserStats()->GetStat(name, &i)) {
        *value = i;
        return 1;
    }
    return 0;
}

int32_t ackee_steam_impl_stats_store(void) { return SteamUserStats()->StoreStats() ? 1 : 0; }

int32_t ackee_steam_impl_leaderboard_submit(const char* board, int64_t score) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    const std::string name(board);
    auto found = g_callbacks->boards.find(name);
    if (found != g_callbacks->boards.end()) {
        Callbacks::upload(found->second, score);
        return 1;
    }
    const bool asking = g_callbacks->pending_scores.count(name) != 0;
    auto& pending = g_callbacks->pending_scores[name];
    pending = asking && pending > score ? pending : score;
    if (!asking) {
        g_callbacks->find_board(name);
    }
    return 1;
}

int32_t ackee_steam_impl_presence_set(const char* key, const char* value) {
    return SteamFriends()->SetRichPresence(key, value) ? 1 : 0;
}

void ackee_steam_impl_presence_clear(void) { SteamFriends()->ClearRichPresence(); }

int32_t ackee_steam_impl_cloud_write(const char* name, const uint8_t* data, size_t len) {
    if (len > size_t(INT32_MAX)) {
        return 0;
    }
    return SteamRemoteStorage()->FileWrite(name, data, int32(len)) ? 1 : 0;
}

int64_t ackee_steam_impl_cloud_size(const char* name) {
    if (!SteamRemoteStorage()->FileExists(name)) {
        return -1;
    }
    return SteamRemoteStorage()->GetFileSize(name);
}

int32_t ackee_steam_impl_cloud_read(const char* name, uint8_t* out, size_t len) {
    if (len > size_t(INT32_MAX)) {
        return 0;
    }
    return SteamRemoteStorage()->FileRead(name, out, int32(len)) == int32(len) ? 1 : 0;
}

uint32_t ackee_steam_impl_cloud_count(void) { return uint32_t(SteamRemoteStorage()->GetFileCount()); }

size_t ackee_steam_impl_cloud_name(uint32_t index, char* out, size_t len) {
    int32 size = 0;
    const char* name = SteamRemoteStorage()->GetFileNameAndSize(int(index), &size);
    return copy_out(name != nullptr ? name : "", out, len);
}

int32_t ackee_steam_impl_overlay_active(void) { return g_callbacks != nullptr && g_callbacks->overlay ? 1 : 0; }

int32_t ackee_steam_impl_overlay_open(const char* page) {
    if (!SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    SteamFriends()->ActivateGameOverlay(page);
    return 1;
}

int32_t ackee_steam_impl_dlc_installed(uint32_t app_id) { return SteamApps()->BIsDlcInstalled(AppId_t(app_id)) ? 1 : 0; }

int32_t ackee_steam_impl_store_open(uint32_t app_id, int32_t add_to_cart) {
    if (!SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    SteamFriends()->ActivateGameOverlayToStore(
        AppId_t(app_id), add_to_cart != 0 ? k_EOverlayToStoreFlag_AddToCartAndShow : k_EOverlayToStoreFlag_None);
    return 1;
}

uint32_t ackee_steam_impl_dlc_take_installed(void) {
    if (g_callbacks == nullptr || g_callbacks->dlc_installed.empty()) {
        return 0;
    }
    const AppId_t app_id = g_callbacks->dlc_installed.front();
    g_callbacks->dlc_installed.pop_front();
    return uint32_t(app_id);
}

uint64_t ackee_steam_impl_lobby_create(uint32_t max_members, int32_t is_public) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    g_callbacks->lobby_answered = false;
    const SteamAPICall_t call = SteamMatchmaking()->CreateLobby(
        is_public ? k_ELobbyTypePublic : k_ELobbyTypeFriendsOnly, int(max_members));
    g_callbacks->lobby_created.Set(call, g_callbacks, &Callbacks::on_lobby_created);
    if (!wait_for([] { return g_callbacks->lobby_answered; })) {
        return 0;
    }
    return g_callbacks->lobby;
}

int32_t ackee_steam_impl_lobby_join(uint64_t id) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    g_callbacks->lobby_answered = false;
    const SteamAPICall_t call = SteamMatchmaking()->JoinLobby(CSteamID(id));
    g_callbacks->lobby_entered.Set(call, g_callbacks, &Callbacks::on_lobby_entered);
    if (!wait_for([] { return g_callbacks->lobby_answered; })) {
        return 0;
    }
    return g_callbacks->lobby == id ? 1 : 0;
}

void ackee_steam_impl_lobby_leave(void) {
    if (g_callbacks != nullptr && g_callbacks->lobby != 0) {
        SteamMatchmaking()->LeaveLobby(CSteamID(g_callbacks->lobby));
        g_callbacks->lobby = 0;
    }
}

uint64_t ackee_steam_impl_lobby_current(void) { return g_callbacks != nullptr ? g_callbacks->lobby : 0; }

uint32_t ackee_steam_impl_lobby_member_count(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby == 0 ? 0 : uint32_t(SteamMatchmaking()->GetNumLobbyMembers(CSteamID(lobby)));
}

size_t ackee_steam_impl_lobby_member_name(uint32_t index, char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0) {
        return copy_out("", out, len);
    }
    const CSteamID member = SteamMatchmaking()->GetLobbyMemberByIndex(CSteamID(lobby), int(index));
    return copy_out(SteamFriends()->GetFriendPersonaName(member), out, len);
}

size_t ackee_steam_impl_lobby_owner_name(char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0) {
        return copy_out("", out, len);
    }
    return copy_out(SteamFriends()->GetFriendPersonaName(SteamMatchmaking()->GetLobbyOwner(CSteamID(lobby))), out, len);
}

uint32_t ackee_steam_impl_lobby_max_members(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby == 0 ? 0 : uint32_t(SteamMatchmaking()->GetLobbyMemberLimit(CSteamID(lobby)));
}

size_t ackee_steam_impl_lobby_data_get(const char* key, char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return copy_out(lobby == 0 ? "" : SteamMatchmaking()->GetLobbyData(CSteamID(lobby), key), out, len);
}

int32_t ackee_steam_impl_lobby_data_set(const char* key, const char* value) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby != 0 && SteamMatchmaking()->SetLobbyData(CSteamID(lobby), key, value) ? 1 : 0;
}

int32_t ackee_steam_impl_invite_overlay(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0 || !SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    SteamFriends()->ActivateGameOverlayInviteDialog(CSteamID(lobby));
    return 1;
}

uint64_t ackee_steam_impl_take_invite(void) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    const uint64 invite = g_callbacks->invite;
    g_callbacks->invite = 0;
    return invite;
}

int32_t ackee_steam_impl_relay_send(uint64_t to, const uint8_t* data, size_t len, int32_t reliable) {
    if (len > size_t(INT32_MAX)) {
        return 0;
    }
    SteamNetworkingIdentity identity;
    identity.SetSteamID64(to);
    const int flags = reliable ? k_nSteamNetworkingSend_Reliable : k_nSteamNetworkingSend_Unreliable;
    return SteamNetworkingMessages()->SendMessageToUser(identity, data, uint32(len), flags | k_nSteamNetworkingSend_AutoRestartBrokenSession, 0) == k_EResultOK ? 1 : 0;
}

size_t ackee_steam_impl_relay_receive(uint64_t* from, uint8_t* out, size_t len) {
    SteamNetworkingMessage_t* message = nullptr;
    if (SteamNetworkingMessages()->ReceiveMessagesOnChannel(0, &message, 1) != 1 || message == nullptr) {
        return 0;
    }
    const size_t size = size_t(message->m_cbSize);
    *from = message->m_identityPeer.GetSteamID64();
    std::memcpy(out, message->m_pData, size < len ? size : len);
    message->Release();
    return size;
}

uint64_t ackee_steam_impl_self_id(void) { return SteamUser()->GetSteamID().ConvertToUint64(); }

uint64_t ackee_steam_impl_lobby_owner_id(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby == 0 ? 0 : SteamMatchmaking()->GetLobbyOwner(CSteamID(lobby)).ConvertToUint64();
}

}  // extern "C"

// ----- Steam Input (Phase 60b and 60c) ------------------------------------------------------

namespace {

// Handles looked up once by name: Steam Input's are stable for the run.
std::map<std::string, InputActionSetHandle_t> g_sets;
std::map<std::string, InputDigitalActionHandle_t> g_digital;
std::map<std::string, InputAnalogActionHandle_t> g_analog;
// The set each controller was last given, for its glyphs.
std::map<InputHandle_t, InputActionSetHandle_t> g_active;

InputActionSetHandle_t set_handle(const char* name) {
    auto found = g_sets.find(name);
    if (found == g_sets.end()) {
        found = g_sets.emplace(name, SteamInput()->GetActionSetHandle(name)).first;
    }
    return found->second;
}

InputDigitalActionHandle_t digital_handle(const char* name) {
    auto found = g_digital.find(name);
    if (found == g_digital.end()) {
        found = g_digital.emplace(name, SteamInput()->GetDigitalActionHandle(name)).first;
    }
    return found->second;
}

InputAnalogActionHandle_t analog_handle(const char* name) {
    auto found = g_analog.find(name);
    if (found == g_analog.end()) {
        found = g_analog.emplace(name, SteamInput()->GetAnalogActionHandle(name)).first;
    }
    return found->second;
}

uint8 scaled(float value, int low, int high) {
    const float clamped = std::clamp(value, 0.0f, 1.0f);
    return static_cast<uint8>(low + std::lround(clamped * static_cast<float>(high - low)));
}

}  // namespace

extern "C" {

int32_t ackee_steam_impl_input_init(void) { return SteamInput() != nullptr && SteamInput()->Init(false) ? 1 : 0; }

void ackee_steam_impl_input_run_frame(void) { SteamInput()->RunFrame(); }

uint32_t ackee_steam_impl_input_controllers(uint64_t* out, uint32_t capacity) {
    InputHandle_t handles[STEAM_INPUT_MAX_COUNT];
    const int count = SteamInput()->GetConnectedControllers(handles);
    uint32_t n = 0;
    for (int i = 0; i < count && n < capacity; ++i) {
        out[n++] = handles[i];
    }
    return n;
}

int32_t ackee_steam_impl_input_kind(uint64_t controller) {
    switch (SteamInput()->GetInputTypeForHandle(controller)) {
    case k_ESteamInputType_XBox360Controller:
    case k_ESteamInputType_XBoxOneController:
        return 1;
    case k_ESteamInputType_PS3Controller:
    case k_ESteamInputType_PS4Controller:
    case k_ESteamInputType_PS5Controller:
        return 2;
    case k_ESteamInputType_SwitchProController:
    case k_ESteamInputType_SwitchJoyConPair:
    case k_ESteamInputType_SwitchJoyConSingle:
        return 3;
    case k_ESteamInputType_SteamController:
        return 4;
    case k_ESteamInputType_SteamDeckController:
        return 5;
    default:
        return 0;
    }
}

int32_t ackee_steam_impl_input_action_set(uint64_t controller, const char* set) {
    const InputActionSetHandle_t handle = set_handle(set);
    if (handle == 0) {
        return 0;
    }
    SteamInput()->ActivateActionSet(controller, handle);
    g_active[controller] = handle;
    return 1;
}

int32_t ackee_steam_impl_input_digital(uint64_t controller, const char* action) {
    const InputDigitalActionHandle_t handle = digital_handle(action);
    if (handle == 0) {
        return 0;
    }
    const InputDigitalActionData_t data = SteamInput()->GetDigitalActionData(controller, handle);
    return data.bActive && data.bState ? 1 : 0;
}

int32_t ackee_steam_impl_input_analog(uint64_t controller, const char* action, float* x, float* y) {
    const InputAnalogActionHandle_t handle = analog_handle(action);
    if (handle == 0) {
        return 0;
    }
    const InputAnalogActionData_t data = SteamInput()->GetAnalogActionData(controller, handle);
    if (!data.bActive) {
        return 0;
    }
    *x = data.x;
    *y = data.y;
    return 1;
}

size_t ackee_steam_impl_input_glyph(uint64_t controller, const char* action, char* out, size_t len) {
    const auto active = g_active.find(controller);
    const InputActionSetHandle_t set = active == g_active.end() ? 0 : active->second;
    EInputActionOrigin origins[STEAM_INPUT_MAX_ORIGINS];
    int count = 0;
    if (const InputDigitalActionHandle_t digital = digital_handle(action); digital != 0) {
        count = SteamInput()->GetDigitalActionOrigins(controller, set, digital, origins);
    }
    if (count == 0) {
        if (const InputAnalogActionHandle_t analog = analog_handle(action); analog != 0) {
            count = SteamInput()->GetAnalogActionOrigins(controller, set, analog, origins);
        }
    }
    if (count == 0) {
        return 0;
    }
    const char* path = SteamInput()->GetGlyphPNGForActionOrigin(origins[0], k_ESteamInputGlyphSize_Medium, 0);
    return path == nullptr ? 0 : copy_out(path, out, len);
}

int32_t ackee_steam_impl_input_on_deck(void) {
#ifdef ACKEE_STEAM_HARDWARE_TYPE
    // SDK 1.65 replaced IsSteamRunningOnSteamDeck with the kind of Steam hardware.
    return SteamUtils()->IsRunningOnSteamHardware() == k_ESteamHardwareTypeSteamDeck ? 1 : 0;
#else
    return SteamUtils()->IsSteamRunningOnSteamDeck() ? 1 : 0;
#endif
}

uint32_t ackee_steam_impl_input_capabilities(uint64_t controller);

int32_t ackee_steam_impl_input_motion(uint64_t controller, float* out6) {
    if ((ackee_steam_impl_input_capabilities(controller) & 1) == 0) {
        return 0;
    }
    const InputMotionData_t motion = SteamInput()->GetMotionData(controller);
    // Steam reports a full short's range: 2000 degrees a second for the gyro, 2 g for the
    // accelerometer.
    constexpr float kGyro = 2000.0f / 32767.0f * 3.14159265f / 180.0f;
    constexpr float kAccel = 2.0f * 9.80665f / 32767.0f;
    out6[0] = motion.rotVelX * kGyro;
    out6[1] = motion.rotVelY * kGyro;
    out6[2] = motion.rotVelZ * kGyro;
    out6[3] = motion.posAccelX * kAccel;
    out6[4] = motion.posAccelY * kAccel;
    out6[5] = motion.posAccelZ * kAccel;
    return 1;
}

uint32_t ackee_steam_impl_input_capabilities(uint64_t controller) {
    switch (SteamInput()->GetInputTypeForHandle(controller)) {
    case k_ESteamInputType_PS5Controller:
        return 1 | 2 | 4;
    case k_ESteamInputType_PS4Controller:
        return 1;
    case k_ESteamInputType_SwitchProController:
    case k_ESteamInputType_SteamController:
    case k_ESteamInputType_SteamDeckController:
        return 1 | 4;
    default:
        return 0;
    }
}

void ackee_steam_impl_input_rumble(uint64_t controller, float strong, float weak) {
    const auto speed = [](float v) { return static_cast<unsigned short>(std::clamp(v, 0.0f, 1.0f) * 65535.0f); };
    SteamInput()->TriggerVibration(controller, speed(strong), speed(weak));
}

int32_t ackee_steam_impl_input_trigger(uint64_t controller, int32_t right, int32_t mode, float start, float end,
                                       float strength, float frequency) {
    if ((ackee_steam_impl_input_capabilities(controller) & 2) == 0) {
        return 0;
    }
    ScePadTriggerEffectParam param{};
    param.triggerMask = right != 0 ? SCE_PAD_TRIGGER_EFFECT_TRIGGER_MASK_R2 : SCE_PAD_TRIGGER_EFFECT_TRIGGER_MASK_L2;
    ScePadTriggerEffectCommand& command = param.command[right != 0 ? SCE_PAD_TRIGGER_EFFECT_PARAM_INDEX_FOR_R2
                                                                   : SCE_PAD_TRIGGER_EFFECT_PARAM_INDEX_FOR_L2];
    switch (mode) {
    case 1:
        command.mode = SCE_PAD_TRIGGER_EFFECT_MODE_FEEDBACK;
        command.commandData.feedbackParam.position = scaled(start, 0, 9);
        command.commandData.feedbackParam.strength = scaled(strength, 1, 8);
        break;
    case 2: {
        command.mode = SCE_PAD_TRIGGER_EFFECT_MODE_WEAPON;
        const uint8 from = scaled(start, 2, 7);
        command.commandData.weaponParam.startPosition = from;
        command.commandData.weaponParam.endPosition = std::max<uint8>(from + 1, scaled(end, 3, 8));
        command.commandData.weaponParam.strength = scaled(strength, 0, 8);
        break;
    }
    case 3:
        command.mode = SCE_PAD_TRIGGER_EFFECT_MODE_VIBRATION;
        command.commandData.vibrationParam.position = scaled(start, 0, 9);
        command.commandData.vibrationParam.amplitude = scaled(strength, 0, 8);
        command.commandData.vibrationParam.frequency = static_cast<uint8>(std::clamp(frequency, 0.0f, 255.0f));
        break;
    default:
        command.mode = SCE_PAD_TRIGGER_EFFECT_MODE_OFF;
        break;
    }
    SteamInput()->SetDualSenseTriggerEffect(controller, &param);
    return 1;
}

int32_t ackee_steam_impl_input_haptic(uint64_t controller, int32_t right, float strength, float seconds) {
    (void)seconds;  // Steam's simple haptic event has a fixed, short length.
    if ((ackee_steam_impl_input_capabilities(controller) & 4) == 0) {
        return 0;
    }
    const uint8 intensity = static_cast<uint8>(std::clamp(strength, 0.0f, 1.0f) * 255.0f);
    SteamInput()->TriggerSimpleHapticEvent(controller,
                                           right != 0 ? k_EControllerHapticLocation_Right
                                                      : k_EControllerHapticLocation_Left,
                                           intensity, 0, 0, 0);
    return 1;
}

}  // extern "C"
