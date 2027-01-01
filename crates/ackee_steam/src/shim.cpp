// The Steamworks half of ackee_steam (Phase 44b and 44c, ADR 0082; DLC, ADR 0103; interface 4,
// Phase 69: restarting through Steam, leaderboard downloads, lobby search and auth tickets). Compiled by
// build.rs only when STEAMWORKS_SDK names Valve's SDK; src/lib.rs re-exports each function under
// the name include/ackee_steam.h documents. Every function runs on the game's main thread.
//
// Built against Steamworks SDK 1.65. On Windows steam_api64.dll is delay-loaded (build.rs), so
// this library loads without it and `ackee_steam_init` can say that it is missing rather than
// the game's loader failing with "module not found".

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#endif

#include "ackee_steam.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>
#include <vector>
#include <set>
#include <string>
#include <thread>

#include <steam/steam_api.h>
#include <steam/isteamdualsense.h>
#include <steam/isteaminput.h>
#include <steam/isteamnetworkingmessages.h>
#include <steam/isteamugc.h>

namespace {

size_t copy_out(const std::string& text, char* out, size_t len) {
    if (out != nullptr && len > 0) {
        const size_t n = text.size() < len - 1 ? text.size() : len - 1;
        std::memcpy(out, text.data(), n);
        out[n] = '\0';
    }
    return text.size();
}

// A Steam id from the 64 bits the engine carries. The cast names CSteamID's 64-bit constructor:
// on Linux `uint64_t` is `unsigned long` and Steam's `uint64` is `unsigned long long`, so a bare
// `CSteamID(a uint64_t)` fits its 32-bit constructors as well and does not compile.
CSteamID steam_id(uint64_t id) { return CSteamID(static_cast<uint64>(id)); }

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
    // Players this game has talked to over the relay in this run (Phase 61): a client that lost
    // its connection to Steam drops out of the lobby, and must still reach its host to take its
    // seat back; the seat itself is guarded by the session's rejoin token.
    std::set<uint64> peers;
    // The player's stats and achievements: Steam has them ready when it starts the game, but a
    // game started outside Steam (a developer's run) hears them a moment after init. What
    // gameplay unlocks or sets before then is kept and applied when they arrive.
    bool stats_ready = false;
    std::set<std::string> pending_achievements;
    std::map<std::string, double> pending_stats;

    STEAM_CALLBACK(Callbacks, on_overlay, GameOverlayActivated_t) { overlay = pParam->m_bActive != 0; }
    STEAM_CALLBACK(Callbacks, on_stats_received, UserStatsReceived_t) {
        if (pParam->m_nGameID != CGameID(SteamUtils()->GetAppID()).ToUint64() ||
            pParam->m_steamIDUser != SteamUser()->GetSteamID()) {
            return;
        }
        stats_ready = true;
        bool any = false;
        for (const std::string& id : pending_achievements) {
            any = SteamUserStats()->SetAchievement(id.c_str()) || any;
        }
        for (const auto& [name, value] : pending_stats) {
            any = set_stat(name.c_str(), value) || any;
        }
        pending_achievements.clear();
        pending_stats.clear();
        if (any) {
            SteamUserStats()->StoreStats();
        }
    }

    // Stats are tried as float, then as int.
    static bool set_stat(const char* name, double value) {
        return SteamUserStats()->SetStat(name, float(value)) || SteamUserStats()->SetStat(name, int32(value));
    }
    STEAM_CALLBACK(Callbacks, on_join_requested, GameLobbyJoinRequested_t) {
        invite = pParam->m_steamIDLobby.ConvertToUint64();
    }
    // A DLC bought (or re-enabled) while the game runs finished installing: queued, oldest
    // first, for ackee_steam_dlc_take_installed (interface 3).
    std::deque<AppId_t> dlc_installed;
    STEAM_CALLBACK(Callbacks, on_dlc_installed, DlcInstalled_t) { dlc_installed.push_back(pParam->m_nAppID); }
    STEAM_CALLBACK(Callbacks, on_session_request, SteamNetworkingMessagesSessionRequest_t) {
        // Lobby members and players already talked to in this run; anyone else's messages are
        // refused.
        const CSteamID from = pParam->m_identityRemote.GetSteamID();
        if (peers.count(from.ConvertToUint64()) != 0 || in_lobby(from)) {
            peers.insert(from.ConvertToUint64());
            SteamNetworkingMessages()->AcceptSessionWithUser(pParam->m_identityRemote);
        }
    }

    bool in_lobby(CSteamID who) const {
        if (lobby == 0) {
            return false;
        }
        const CSteamID room(lobby);
        const int count = SteamMatchmaking()->GetNumLobbyMembers(room);
        for (int i = 0; i < count; ++i) {
            if (SteamMatchmaking()->GetLobbyMemberByIndex(room, i) == who) {
                return true;
            }
        }
        return false;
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
        auto request = pending_downloads.find(name);
        if (request != pending_downloads.end()) {
            download(found->m_hSteamLeaderboard, name, request->second);
            pending_downloads.erase(request);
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

    // ----- Interface 4 (Phase 69b) -----------------------------------------------------------

    // Leaderboard rows as last downloaded, by board; a board asked for again is absent until its
    // new rows arrive.
    struct Row {
        int32 rank;
        int64_t score;
        std::string name;
    };
    std::map<std::string, std::vector<Row>> downloads;
    struct Request {
        ELeaderboardDataRequest kind;
        int start;
        int end;
    };
    std::map<std::string, Request> pending_downloads;

    // Looks a board up without making it: a download never creates a board.
    void find_board_only(const std::string& name) {
        const SteamAPICall_t call = SteamUserStats()->FindLeaderboard(name.c_str());
        board_calls[name].Set(call, this, &Callbacks::on_board_found);
    }

    void download(SteamLeaderboard_t board, const std::string& name, const Request& request) {
        const SteamAPICall_t call =
            SteamUserStats()->DownloadLeaderboardEntries(board, request.kind, request.start, request.end);
        download_calls[name].Set(call, this, &Callbacks::on_scores_downloaded);
    }

    void on_scores_downloaded(LeaderboardScoresDownloaded_t* done, bool failure) {
        if (failure) {
            return;
        }
        const std::string name = SteamUserStats()->GetLeaderboardName(done->m_hSteamLeaderboard);
        std::vector<Row> rows;
        for (int i = 0; i < done->m_cEntryCount; ++i) {
            LeaderboardEntry_t entry{};
            if (SteamUserStats()->GetDownloadedLeaderboardEntry(done->m_hSteamLeaderboardEntries, i, &entry, nullptr, 0)) {
                rows.push_back(Row{entry.m_nGlobalRank, entry.m_nScore,
                                   SteamFriends()->GetFriendPersonaName(entry.m_steamIDUser)});
            }
        }
        downloads[name] = std::move(rows);
    }

    // The last lobby search's answer.
    bool search_answered = false;
    int32_t search_found = -1;
    void on_lobby_list(LobbyMatchList_t* list, bool failure) {
        search_answered = true;
        search_found = failure ? -1 : int32_t(list->m_nLobbiesMatching);
    }
    CCallResult<Callbacks, LobbyMatchList_t> lobby_list;

    // Auth tickets (Phase 69c): this player's, once Steam has them ready, and the checks of other
    // players' tickets this game asked for (-1 while Steam has not answered).
    std::map<HAuthTicket, EResult> ticket_ready;
    std::vector<HAuthTicket> tickets;
    std::map<uint64, int32_t> auth_results;
    STEAM_CALLBACK(Callbacks, on_ticket_ready, GetAuthSessionTicketResponse_t) {
        ticket_ready[pParam->m_hAuthTicket] = pParam->m_eResult;
    }
    STEAM_CALLBACK(Callbacks, on_ticket_checked, ValidateAuthTicketResponse_t) {
        const uint64 user = pParam->m_SteamID.ConvertToUint64();
        if (auth_results.count(user) != 0) {
            auth_results[user] = int32_t(pParam->m_eAuthSessionResponse);
        }
    }

    // The Workshop (ADR 0165): one publishing at a time. A new item is made first and then filled.
    struct Publishing {
        int32_t state = 0;
        PublishedFileId_t item = 0;
        bool agreement = false;
        UGCUpdateHandle_t update = k_UGCUpdateHandleInvalid;
        std::string folder, title, description, tag, note;
        int32_t visibility = 0;
    };
    Publishing publishing;
    CCallResult<Callbacks, CreateItemResult_t> item_created;
    CCallResult<Callbacks, SubmitItemUpdateResult_t> item_submitted;
    void on_item_created(CreateItemResult_t* made, bool failure) {
        if (failure || made->m_eResult != k_EResultOK) {
            publishing.state = 3;
            return;
        }
        publishing.item = made->m_nPublishedFileId;
        publishing.agreement = made->m_bUserNeedsToAcceptWorkshopLegalAgreement;
        submit_item();
    }
    void submit_item() {
        ISteamUGC* ugc = SteamUGC();
        const UGCUpdateHandle_t update = ugc->StartItemUpdate(SteamUtils()->GetAppID(), publishing.item);
        publishing.update = update;
        bool set = ugc->SetItemTitle(update, publishing.title.c_str()) &&
                   ugc->SetItemDescription(update, publishing.description.c_str()) &&
                   ugc->SetItemContent(update, publishing.folder.c_str());
        const ERemoteStoragePublishedFileVisibility seen =
            publishing.visibility == 0   ? k_ERemoteStoragePublishedFileVisibilityPublic
            : publishing.visibility == 1 ? k_ERemoteStoragePublishedFileVisibilityFriendsOnly
                                         : k_ERemoteStoragePublishedFileVisibilityPrivate;
        set = set && ugc->SetItemVisibility(update, seen);
        if (!publishing.tag.empty()) {
            const char* tags[] = {publishing.tag.c_str()};
            SteamParamStringArray_t list;
            list.m_ppStrings = tags;
            list.m_nNumStrings = 1;
            set = set && ugc->SetItemTags(update, &list);
        }
        if (!set) {
            publishing.state = 3;
            return;
        }
        item_submitted.Set(ugc->SubmitItemUpdate(update, publishing.note.c_str()), this, &Callbacks::on_item_submitted);
    }
    void on_item_submitted(SubmitItemUpdateResult_t* done, bool failure) {
        publishing.update = k_UGCUpdateHandleInvalid;
        if (failure || done->m_eResult != k_EResultOK) {
            publishing.state = 3;
            return;
        }
        const bool agreement = publishing.agreement || done->m_bUserNeedsToAcceptWorkshopLegalAgreement;
        publishing.state = agreement ? 4 : 2;
    }

private:
    std::map<std::string, CCallResult<Callbacks, LeaderboardFindResult_t>> board_calls;
    std::map<std::string, CCallResult<Callbacks, LeaderboardScoresDownloaded_t>> download_calls;
};

Callbacks* g_callbacks = nullptr;

}  // namespace

extern "C" {

uint32_t ackee_steam_impl_interface(void) { return 4; }

}  // extern "C"

namespace {

#ifdef _WIN32
// Loads steam_api64.dll before the first call into it goes through the delay-load helper: from
// beside this library first (where `ackee package` puts both), then by the usual search. Once
// it is loaded, the helper finds it by name.
bool load_steam_api(std::string& why) {
    if (GetModuleHandleW(L"steam_api64.dll") != nullptr) {
        return true;
    }
    HMODULE self = nullptr;
    if (GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                           reinterpret_cast<LPCWSTR>(&load_steam_api), &self)) {
        std::wstring path(32768, L'\0');
        const DWORD n = GetModuleFileNameW(self, path.data(), DWORD(path.size()));
        path.resize(n);
        const size_t slash = path.find_last_of(L"\\/");
        if (slash != std::wstring::npos) {
            path = path.substr(0, slash + 1) + L"steam_api64.dll";
            if (LoadLibraryExW(path.c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH) != nullptr) {
                return true;
            }
        }
    }
    if (LoadLibraryW(L"steam_api64.dll") != nullptr) {
        return true;
    }
    why = "steam_api64.dll is not beside ackee_steam.dll (it comes from the Steamworks SDK's "
          "redistributable_bin/win64)";
    return false;
}
#endif

}  // namespace

extern "C" {

int32_t ackee_steam_impl_restart_app_if_necessary(uint32_t app_id) {
#ifdef _WIN32
    std::string missing;
    if (!load_steam_api(missing)) {
        // Without Valve's library there is no Steam to restart through; init says why.
        return 0;
    }
#endif
    return SteamAPI_RestartAppIfNecessary(app_id) ? 1 : 0;
}

int32_t ackee_steam_impl_init(uint32_t app_id, char* error, size_t error_len) {
    // A game started outside Steam (a developer's run, a test) names its app here rather than in
    // a steam_appid.txt beside the executable. Set before steam_api64.dll is loaded, whose own
    // C runtime reads the environment when it starts.
    const std::string id = std::to_string(app_id);
#ifdef _WIN32
    _putenv_s("SteamAppId", id.c_str());
    std::string missing;
    if (!load_steam_api(missing)) {
        copy_out(missing, error, error_len);
        return 0;
    }
#else
    setenv("SteamAppId", id.c_str(), 1);
#endif
    SteamErrMsg message{};
    const ESteamAPIInitResult result = SteamAPI_InitEx(&message);
    if (result != k_ESteamAPIInitResult_OK) {
        std::string why;
        switch (result) {
        case k_ESteamAPIInitResult_NoSteamClient:
            why = "Steam is not running";
            break;
        case k_ESteamAPIInitResult_VersionMismatch:
            why = "the Steam client is older than the Steamworks SDK ackee_steam was built with "
                  "(update Steam)";
            break;
        default:
            why = "Steam would not start app " + id;
            break;
        }
        if (message[0] != '\0') {
            why += " (Steamworks: " + std::string(message) + ")";
        }
        copy_out(why, error, error_len);
        return 0;
    }
    g_callbacks = new Callbacks();
    return 1;
}

void ackee_steam_impl_shutdown(void) {
    if (g_callbacks != nullptr) {
        // Tickets this player handed out stop working, and the checks of others end.
        for (const HAuthTicket ticket : g_callbacks->tickets) {
            SteamUser()->CancelAuthTicket(ticket);
        }
        for (const auto& [user, result] : g_callbacks->auth_results) {
            (void)result;
            SteamUser()->EndAuthSession(steam_id(user));
        }
    }
    delete g_callbacks;
    g_callbacks = nullptr;
    SteamAPI_Shutdown();
}

void ackee_steam_impl_run_callbacks(void) { SteamAPI_RunCallbacks(); }

size_t ackee_steam_impl_user_name(char* out, size_t len) {
    return copy_out(SteamFriends()->GetPersonaName(), out, len);
}

}  // extern "C"

namespace {

// Whether the player's stats and achievements have arrived (see Callbacks::stats_ready).
bool stats_ready() {
    return g_callbacks == nullptr || g_callbacks->stats_ready || SteamUserStats()->GetNumAchievements() > 0;
}

}  // namespace

extern "C" {

int32_t ackee_steam_impl_achievement_set(const char* id) {
    if (SteamUserStats()->SetAchievement(id)) {
        return 1;
    }
    if (stats_ready()) {
        return 0;
    }
    g_callbacks->pending_achievements.insert(id);
    return 1;
}

int32_t ackee_steam_impl_achievement_get(const char* id, int32_t* unlocked) {
    bool achieved = false;
    if (!SteamUserStats()->GetAchievement(id, &achieved)) {
        if (g_callbacks != nullptr && g_callbacks->pending_achievements.count(id) != 0) {
            *unlocked = 1;
            return 1;
        }
        return 0;
    }
    *unlocked = achieved ? 1 : 0;
    return 1;
}

int32_t ackee_steam_impl_achievement_clear(const char* id) { return SteamUserStats()->ClearAchievement(id) ? 1 : 0; }

int32_t ackee_steam_impl_stat_set(const char* name, double value) {
    if (Callbacks::set_stat(name, value)) {
        return 1;
    }
    if (stats_ready()) {
        return 0;
    }
    g_callbacks->pending_stats[name] = value;
    return 1;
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

int32_t ackee_steam_impl_cloud_delete(const char* name) { return SteamRemoteStorage()->FileDelete(name) ? 1 : 0; }

int32_t ackee_steam_impl_overlay_active(void) { return g_callbacks != nullptr && g_callbacks->overlay ? 1 : 0; }

int32_t ackee_steam_impl_overlay_open(const char* page) {
    if (!SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    SteamFriends()->ActivateGameOverlay(page);
    return 1;
}

int32_t ackee_steam_impl_dlc_installed(uint32_t app_id) {
    return SteamApps()->BIsDlcInstalled(AppId_t(app_id)) ? 1 : 0;
}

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
    const SteamAPICall_t call = SteamMatchmaking()->JoinLobby(steam_id(id));
    g_callbacks->lobby_entered.Set(call, g_callbacks, &Callbacks::on_lobby_entered);
    if (!wait_for([] { return g_callbacks->lobby_answered; })) {
        return 0;
    }
    return g_callbacks->lobby == id ? 1 : 0;
}

void ackee_steam_impl_lobby_leave(void) {
    if (g_callbacks != nullptr && g_callbacks->lobby != 0) {
        SteamMatchmaking()->LeaveLobby(steam_id(g_callbacks->lobby));
        g_callbacks->lobby = 0;
    }
}

uint64_t ackee_steam_impl_lobby_current(void) { return g_callbacks != nullptr ? g_callbacks->lobby : 0; }

uint32_t ackee_steam_impl_lobby_member_count(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby == 0 ? 0 : uint32_t(SteamMatchmaking()->GetNumLobbyMembers(steam_id(lobby)));
}

size_t ackee_steam_impl_lobby_member_name(uint32_t index, char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0) {
        return copy_out("", out, len);
    }
    const CSteamID member = SteamMatchmaking()->GetLobbyMemberByIndex(steam_id(lobby), int(index));
    return copy_out(SteamFriends()->GetFriendPersonaName(member), out, len);
}

size_t ackee_steam_impl_lobby_owner_name(char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0) {
        return copy_out("", out, len);
    }
    return copy_out(SteamFriends()->GetFriendPersonaName(SteamMatchmaking()->GetLobbyOwner(steam_id(lobby))), out, len);
}

uint32_t ackee_steam_impl_lobby_max_members(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby == 0 ? 0 : uint32_t(SteamMatchmaking()->GetLobbyMemberLimit(steam_id(lobby)));
}

size_t ackee_steam_impl_lobby_data_get(const char* key, char* out, size_t len) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return copy_out(lobby == 0 ? "" : SteamMatchmaking()->GetLobbyData(steam_id(lobby), key), out, len);
}

int32_t ackee_steam_impl_lobby_data_set(const char* key, const char* value) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby != 0 && SteamMatchmaking()->SetLobbyData(steam_id(lobby), key, value) ? 1 : 0;
}

int32_t ackee_steam_impl_lobby_set_owner(uint64_t member) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    return lobby != 0 && SteamMatchmaking()->SetLobbyOwner(steam_id(lobby), steam_id(member)) ? 1 : 0;
}

int32_t ackee_steam_impl_invite_overlay(void) {
    const uint64_t lobby = ackee_steam_impl_lobby_current();
    if (lobby == 0 || !SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    SteamFriends()->ActivateGameOverlayInviteDialog(steam_id(lobby));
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
    if (g_callbacks != nullptr) {
        g_callbacks->peers.insert(to);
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
    return lobby == 0 ? 0 : SteamMatchmaking()->GetLobbyOwner(steam_id(lobby)).ConvertToUint64();
}

}  // extern "C"

// ----- Interface 4 (Phase 69b and 69c) ---------------------------------------------------

namespace {

ELeaderboardDataRequest request_kind(int32_t range) {
    switch (range) {
    case 1:
        return k_ELeaderboardDataRequestGlobalAroundUser;
    case 2:
        return k_ELeaderboardDataRequestFriends;
    default:
        return k_ELeaderboardDataRequestGlobal;
    }
}

const std::vector<Callbacks::Row>* downloaded(const char* board) {
    if (g_callbacks == nullptr) {
        return nullptr;
    }
    const auto found = g_callbacks->downloads.find(board);
    return found == g_callbacks->downloads.end() ? nullptr : &found->second;
}

ELobbyComparison comparison(int32_t code) {
    switch (code) {
    case -2:
        return k_ELobbyComparisonEqualToOrLessThan;
    case -1:
        return k_ELobbyComparisonLessThan;
    case 1:
        return k_ELobbyComparisonGreaterThan;
    case 2:
        return k_ELobbyComparisonEqualToOrGreaterThan;
    case 3:
        return k_ELobbyComparisonNotEqual;
    default:
        return k_ELobbyComparisonEqual;
    }
}

}  // namespace

extern "C" {

int32_t ackee_steam_impl_leaderboard_request(const char* board, int32_t range, int32_t start, int32_t end) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    const std::string name(board);
    const Callbacks::Request request{request_kind(range), int(start), int(end)};
    g_callbacks->downloads.erase(name);
    auto found = g_callbacks->boards.find(name);
    if (found != g_callbacks->boards.end()) {
        g_callbacks->download(found->second, name, request);
        return 1;
    }
    const bool asking = g_callbacks->pending_downloads.count(name) != 0;
    g_callbacks->pending_downloads[name] = request;
    if (!asking) {
        g_callbacks->find_board_only(name);
    }
    return 1;
}

int32_t ackee_steam_impl_leaderboard_count(const char* board) {
    const auto* rows = downloaded(board);
    return rows == nullptr ? -1 : int32_t(rows->size());
}

size_t ackee_steam_impl_leaderboard_entry(const char* board, uint32_t index, int32_t* rank, int64_t* score, char* name,
                                          size_t len) {
    const auto* rows = downloaded(board);
    if (rows == nullptr || index >= rows->size()) {
        return copy_out("", name, len);
    }
    const Callbacks::Row& row = (*rows)[index];
    *rank = row.rank;
    *score = row.score;
    return copy_out(row.name, name, len);
}

void ackee_steam_impl_lobby_filter_text(const char* key, const char* value, int32_t comparison_code) {
    SteamMatchmaking()->AddRequestLobbyListStringFilter(key, value, comparison(comparison_code));
}

void ackee_steam_impl_lobby_filter_number(const char* key, int64_t value, int32_t comparison_code) {
    const int clamped = value > INT32_MAX ? INT32_MAX : (value < INT32_MIN ? INT32_MIN : int(value));
    SteamMatchmaking()->AddRequestLobbyListNumericalFilter(key, clamped, comparison(comparison_code));
}

void ackee_steam_impl_lobby_filter_slots(uint32_t slots) {
    SteamMatchmaking()->AddRequestLobbyListFilterSlotsAvailable(int(slots));
}

void ackee_steam_impl_lobby_filter_distance(int32_t distance) {
    const ELobbyDistanceFilter filter = distance <= 0   ? k_ELobbyDistanceFilterClose
                                        : distance == 1 ? k_ELobbyDistanceFilterDefault
                                        : distance == 2 ? k_ELobbyDistanceFilterFar
                                                        : k_ELobbyDistanceFilterWorldwide;
    SteamMatchmaking()->AddRequestLobbyListDistanceFilter(filter);
}

void ackee_steam_impl_lobby_filter_count(uint32_t count) {
    SteamMatchmaking()->AddRequestLobbyListResultCountFilter(int(count));
}

int32_t ackee_steam_impl_lobby_search(void) {
    if (g_callbacks == nullptr) {
        return -1;
    }
    g_callbacks->search_answered = false;
    g_callbacks->search_found = -1;
    const SteamAPICall_t call = SteamMatchmaking()->RequestLobbyList();
    g_callbacks->lobby_list.Set(call, g_callbacks, &Callbacks::on_lobby_list);
    if (!wait_for([] { return g_callbacks->search_answered; })) {
        return -1;
    }
    return g_callbacks->search_found;
}

uint64_t ackee_steam_impl_lobby_result(uint32_t index) {
    return SteamMatchmaking()->GetLobbyByIndex(int(index)).ConvertToUint64();
}

uint32_t ackee_steam_impl_lobby_result_members(uint64_t lobby) {
    return uint32_t(SteamMatchmaking()->GetNumLobbyMembers(steam_id(lobby)));
}

uint32_t ackee_steam_impl_lobby_result_max(uint64_t lobby) {
    return uint32_t(SteamMatchmaking()->GetLobbyMemberLimit(steam_id(lobby)));
}

uint32_t ackee_steam_impl_lobby_result_data_count(uint64_t lobby) {
    const int count = SteamMatchmaking()->GetLobbyDataCount(steam_id(lobby));
    return count < 0 ? 0 : uint32_t(count);
}

int32_t ackee_steam_impl_lobby_result_data(uint64_t lobby, uint32_t index, char* key, size_t key_len, char* value,
                                           size_t value_len) {
    // Steam's own limits on a key and a value.
    char k[k_nMaxLobbyKeyLength] = {};
    char v[k_cubChatMetadataMax] = {};
    if (!SteamMatchmaking()->GetLobbyDataByIndex(steam_id(lobby), int(index), k, int(sizeof k), v, int(sizeof v))) {
        return 0;
    }
    copy_out(k, key, key_len);
    copy_out(v, value, value_len);
    return 1;
}

size_t ackee_steam_impl_auth_ticket(uint8_t* out, size_t len) {
    if (g_callbacks == nullptr || len > size_t(INT32_MAX)) {
        return 0;
    }
    uint32 size = 0;
    const HAuthTicket ticket = SteamUser()->GetAuthSessionTicket(out, int(len), &size, nullptr);
    if (ticket == k_HAuthTicketInvalid) {
        return 0;
    }
    g_callbacks->tickets.push_back(ticket);
    // A ticket is good once Steam says it is ready.
    if (!wait_for([ticket] { return g_callbacks->ticket_ready.count(ticket) != 0; }) ||
        g_callbacks->ticket_ready[ticket] != k_EResultOK) {
        return 0;
    }
    return size_t(size);
}

int32_t ackee_steam_impl_auth_begin(uint64_t user, const uint8_t* ticket, size_t len) {
    if (g_callbacks == nullptr || len > size_t(INT32_MAX)) {
        return int32_t(k_EBeginAuthSessionResultInvalidTicket);
    }
    const EBeginAuthSessionResult result = SteamUser()->BeginAuthSession(ticket, int(len), steam_id(user));
    if (result == k_EBeginAuthSessionResultOK) {
        g_callbacks->auth_results[user] = -1;
    }
    return int32_t(result);
}

int32_t ackee_steam_impl_auth_poll(uint64_t user) {
    if (g_callbacks == nullptr) {
        return int32_t(k_EAuthSessionResponseAuthTicketInvalid);
    }
    const auto found = g_callbacks->auth_results.find(user);
    return found == g_callbacks->auth_results.end() ? int32_t(k_EAuthSessionResponseAuthTicketInvalid)
                                                    : found->second;
}

void ackee_steam_impl_auth_end(uint64_t user) {
    if (g_callbacks != nullptr && g_callbacks->auth_results.erase(user) != 0) {
        SteamUser()->EndAuthSession(steam_id(user));
    }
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

uint32_t ackee_steam_impl_input_capabilities(uint64_t controller);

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

// SDK 1.65 replaced IsSteamRunningOnSteamDeck with IsRunningOnSteamHardware.
int32_t ackee_steam_impl_input_on_deck(void) {
    return SteamUtils()->IsRunningOnSteamHardware() == k_ESteamHardwareTypeSteamDeck ? 1 : 0;
}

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

// ----- The Workshop (ADR 0165) ------------------------------------------------------------------

int32_t ackee_steam_impl_workshop_publish(uint64_t item, const char* folder, const char* title, const char* description,
                                          const char* tag, int32_t visibility, const char* note) {
    if (g_callbacks == nullptr || SteamUGC() == nullptr || g_callbacks->publishing.state == 1) {
        return 0;
    }
    Callbacks::Publishing next;
    next.state = 1;
    next.item = PublishedFileId_t(item);
    next.folder = folder;
    next.title = title;
    next.description = description;
    next.tag = tag;
    next.note = note;
    next.visibility = visibility;
    g_callbacks->publishing = next;
    if (item != 0) {
        g_callbacks->submit_item();
    } else {
        g_callbacks->item_created.Set(
            SteamUGC()->CreateItem(SteamUtils()->GetAppID(), k_EWorkshopFileTypeCommunity), g_callbacks,
            &Callbacks::on_item_created);
    }
    return g_callbacks->publishing.state == 1 ? 1 : 0;
}

int32_t ackee_steam_impl_workshop_status(uint64_t* item, uint64_t* sent, uint64_t* total) {
    if (g_callbacks == nullptr) {
        return 0;
    }
    const Callbacks::Publishing& publishing = g_callbacks->publishing;
    uint64 done = 0, all = 0;
    if (publishing.update != k_UGCUpdateHandleInvalid) {
        SteamUGC()->GetItemUpdateProgress(publishing.update, &done, &all);
    }
    *item = publishing.item;
    *sent = done;
    *total = all;
    return publishing.state;
}

int32_t ackee_steam_impl_workshop_subscribe(uint64_t item, int32_t on) {
    if (SteamUGC() == nullptr) {
        return 0;
    }
    const SteamAPICall_t call = on != 0 ? SteamUGC()->SubscribeItem(PublishedFileId_t(item))
                                        : SteamUGC()->UnsubscribeItem(PublishedFileId_t(item));
    return call != k_uAPICallInvalid ? 1 : 0;
}

uint32_t ackee_steam_impl_workshop_items(uint64_t* out, uint32_t capacity) {
    if (SteamUGC() == nullptr) {
        return 0;
    }
    std::vector<PublishedFileId_t> items(SteamUGC()->GetNumSubscribedItems());
    items.resize(SteamUGC()->GetSubscribedItems(items.data(), uint32(items.size())));
    for (size_t i = 0; i < items.size() && i < capacity; ++i) {
        out[i] = items[i];
    }
    return uint32_t(items.size());
}

uint32_t ackee_steam_impl_workshop_item_state(uint64_t item) {
    const uint32 state = SteamUGC() != nullptr ? SteamUGC()->GetItemState(PublishedFileId_t(item)) : 0;
    const uint32 fetching = k_EItemStateNeedsUpdate | k_EItemStateDownloading | k_EItemStateDownloadPending;
    return ((state & k_EItemStateInstalled) != 0 ? 1u : 0u) | ((state & fetching) != 0 ? 2u : 0u);
}

size_t ackee_steam_impl_workshop_item_folder(uint64_t item, char* out, size_t len) {
    char folder[4096] = {};
    uint64 size = 0;
    uint32 changed = 0;
    if (SteamUGC() == nullptr ||
        !SteamUGC()->GetItemInstallInfo(PublishedFileId_t(item), &size, folder, sizeof(folder), &changed)) {
        return copy_out("", out, len);
    }
    return copy_out(folder, out, len);
}

int32_t ackee_steam_impl_workshop_open(uint64_t item) {
    if (!SteamUtils()->IsOverlayEnabled()) {
        return 0;
    }
    const std::string page =
        item != 0 ? "https://steamcommunity.com/sharedfiles/filedetails/?id=" + std::to_string(item)
                  : "https://steamcommunity.com/app/" + std::to_string(SteamUtils()->GetAppID()) + "/workshop/";
    SteamFriends()->ActivateGameOverlayToWebPage(page.c_str());
    return 1;
}

}  // extern "C"
