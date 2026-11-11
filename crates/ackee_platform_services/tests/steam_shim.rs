//! `ackee_steam` built against Valve's Steamworks SDK (Phase 44b), loaded as a game loads it.
//!
//! Each test needs the SDK: it is skipped, saying so, unless `STEAMWORKS_SDK` names it and the
//! target is one the shim builds for (64-bit Windows with MSVC, 64-bit Linux). The shim is built
//! into this test's own target directory with `cargo build -p ackee_steam`, then copied into a
//! directory of its own -- with Valve's library beside it or not -- as `ackee package` lays a game
//! out. Nothing here needs the Steam client: where it is running, the test that wants it not to
//! be says so and checks only what it can, and the one that talks to it runs only when asked
//! (`ACKEE_STEAM_LIVE=1`), with Valve's public test app, Spacewar (480).

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_platform_services::capture::{CapturingServices, ReplayServices, Transcript};
use ackee_platform_services::steam::{self, SteamServices};
use ackee_platform_services::{
    AuthState, LeaderboardEntry, LobbyComparison, LobbyDistance, LobbyQuery, OverlayPage,
    PlatformServices, ScoreRange, ServicesConfig,
};

/// Spacewar, the app Valve gives every Steamworks developer to test with.
const SPACEWAR: u32 = 480;

/// The SDK, when this machine has it and the shim builds for this target.
fn sdk() -> Option<PathBuf> {
    let supported = cfg!(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc"
    )) || cfg!(all(target_os = "linux", target_arch = "x86_64"));
    let sdk = std::env::var_os("STEAMWORKS_SDK")
        .filter(|sdk| !sdk.is_empty())
        .map(PathBuf::from);
    match sdk {
        Some(sdk) if supported && sdk.join("public/steam/steam_api.h").is_file() => Some(sdk),
        Some(sdk) if supported => panic!(
            "STEAMWORKS_SDK is `{}`, which has no public/steam/steam_api.h",
            sdk.display()
        ),
        _ => {
            eprintln!(
                "skipped: STEAMWORKS_SDK does not name the Steamworks SDK (or the shim does not \
                 build for this target), so there is no real ackee_steam to load"
            );
            None
        }
    }
}

/// Valve's redistributable library in the SDK.
fn valve_library(sdk: &Path) -> PathBuf {
    if cfg!(windows) {
        sdk.join("redistributable_bin/win64/steam_api64.dll")
    } else {
        sdk.join("redistributable_bin/linux64/libsteam_api.so")
    }
}

/// `target/<profile>`, from this test's executable in `target/<profile>/deps`.
fn profile_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let deps = exe.parent().unwrap();
    assert!(deps.ends_with("deps"), "{}", exe.display());
    deps.parent().unwrap().to_owned()
}

/// Builds the shim with the SDK into this test's target directory, and returns it.
fn build_shim() -> PathBuf {
    let profile = profile_dir();
    let target = profile.parent().unwrap();
    let name = profile.file_name().unwrap().to_string_lossy().into_owned();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "-p", "ackee_steam", "--profile"])
        .arg(if name == "debug" { "dev" } else { &name })
        .arg("--target-dir")
        .arg(target)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("cargo runs");
    assert!(status.success(), "cargo build -p ackee_steam failed");
    let shim = profile.join(steam::library_name());
    assert!(shim.is_file(), "no {}", shim.display());
    shim
}

/// A game's directory with the shim in it, and Valve's library too when `valve` is given.
fn game_dir(name: &str, shim: &Path, valve: Option<&Path>) -> PathBuf {
    let dir = profile_dir().join("steam-shim-tests").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(shim, dir.join(shim.file_name().unwrap())).unwrap();
    if let Some(valve) = valve {
        std::fs::copy(valve, dir.join(valve.file_name().unwrap())).unwrap();
    }
    dir
}

/// Whether the Steam client is running on this machine.
fn steam_running() -> bool {
    let output = if cfg!(windows) {
        Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq steam.exe", "/NH"])
            .output()
    } else {
        Command::new("pgrep").args(["-x", "steam"]).output()
    };
    output.is_ok_and(|out| {
        String::from_utf8_lossy(&out.stdout)
            .to_ascii_lowercase()
            .contains("steam")
    })
}

/// The SDK build as a game loads it, in one test because Valve's library, once loaded, stays
/// loaded for the process:
///
/// 1. Without Valve's library beside it, the shim still loads (the library is delay-loaded on
///    Windows) and says that is what is missing; the game runs on the null backend with that
///    as the reason.
/// 2. With it beside the shim and no Steam running, Steamworks answers that Steam is not
///    running, and the game runs on the null backend saying so. Where Steam is running this is
///    skipped, saying so: Steamworks would start.
/// 3. Only when asked (`ACKEE_STEAM_LIVE=1`), against a running, signed-in Steam client:
///    a child process with a `steam_appid.txt` is not restarted through Steam; Spacewar starts,
///    its achievements and stats answer, a stat set to the value it has is stored, a file goes to
///    Steam Cloud, comes back and is deleted, a leaderboard's rows come down for each range, a
///    public lobby is made, found again by a search on its data and left, this player's auth
///    ticket is checked by Steam, and the relay knows the player's Steam id -- all captured
///    (Phase 69a). Nothing is unlocked and no leaderboard is made.
#[test]
fn the_sdk_shim_loads_as_a_game_loads_it() {
    let Some(sdk) = sdk() else { return };
    let shim = build_shim();
    let valve = valve_library(&sdk);
    let valve_name = valve.file_name().unwrap().to_string_lossy().into_owned();

    // 1. No Valve library.
    let dir = game_dir("no_valve", &shim, None);
    let error = SteamServices::load_from(SPACEWAR, &dir.join(steam::library_name()))
        .expect_err("Steam cannot start without Valve's library");
    assert!(error.contains(&valve_name), "{error}");
    if cfg!(windows) {
        // Loaded and asked, not refused by the loader.
        assert!(error.starts_with("Steam did not start: "), "{error}");
    }
    let services = ackee_platform_services::load(&ServicesConfig {
        steam_app_id: Some(SPACEWAR),
        shim_dir: Some(dir),
    });
    assert_eq!(services.backend(), "null");
    assert!(
        format!("{services:?}").contains(&valve_name),
        "{services:?}"
    );
    drop(services);

    // 2. No Steam.
    let dir = game_dir("game", &shim, Some(&valve));
    let running = steam_running();
    if running {
        eprintln!(
            "skipped in part: the Steam client is running on this machine, so Steamworks would \
             start; the not-running answer is checked where it is not"
        );
    } else {
        let error = SteamServices::load_from(SPACEWAR, &dir.join(steam::library_name()))
            .expect_err("Steam is not running");
        assert!(
            error.starts_with("Steam did not start: Steam is not running"),
            "{error}"
        );
        let services = ackee_platform_services::load(&ServicesConfig {
            steam_app_id: Some(SPACEWAR),
            shim_dir: Some(dir.clone()),
        });
        assert_eq!(services.backend(), "null");
        assert!(
            format!("{services:?}").contains("Steam is not running"),
            "{services:?}"
        );
    }

    // 3. Steam, when asked.
    if std::env::var_os("ACKEE_STEAM_LIVE").is_none() {
        eprintln!("skipped in part: set ACKEE_STEAM_LIVE=1 to run against a running Steam client");
        return;
    }
    assert!(running, "ACKEE_STEAM_LIVE is set but Steam is not running");

    // Restarting through Steam (Phase 69b), in a process of its own because it must come before
    // Steam starts: with a `steam_appid.txt` beside it, a game started outside Steam carries on.
    restart_check(&dir);

    let steam = SteamServices::load_from(SPACEWAR, &dir.join(steam::library_name()))
        .unwrap_or_else(|error| panic!("{error}"));
    let mut capture = CapturingServices::new(Box::new(steam));
    let seen = spacewar_session(&mut capture, true);
    for line in &seen.log {
        eprintln!("steam: {line}");
    }
    // Spacewar's own achievement and stat answer; made-up ones do not.
    assert!(seen.won.is_some(), "Spacewar's achievement did not answer");
    assert!(seen.games.is_some(), "Spacewar's stat answers");
    assert!(seen.stat_stored, "the stat was not set and stored");
    assert!(seen.cloud_round_trip, "the Steam Cloud round trip failed");
    assert!(seen.user.as_deref().is_some_and(|name| !name.is_empty()));
    assert_ne!(
        seen.relay_id, 0,
        "the relay knows this player by their Steam id"
    );
    // Phase 69b: rows come down for each range, a lobby is found by its data, and this
    // player's own ticket checks out.
    assert!(seen.top.is_some(), "the top of Feet Traveled never arrived");
    assert!(seen.friends.is_some(), "the friends' rows never arrived");
    assert!(seen.lobby.is_some(), "no lobby was made");
    assert!(
        seen.found_own_lobby,
        "the search did not find the lobby by its data"
    );
    assert!(seen.ticket_len > 0, "Steam gave no auth ticket");

    let transcript = capture.transcript();
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("spacewar_session.jsonl");
    transcript.write(&path).unwrap();
    eprintln!("steam: the session's transcript is in {}", path.display());
    // The fixture CI replays, made from this run with the player's name, Steam id, friends and
    // ticket replaced, only when asked.
    if std::env::var_os("ACKEE_STEAM_CAPTURE_WRITE").is_some() {
        let redacted = redact(&transcript, &seen);
        let fixture = fixture_path();
        redacted.write(&fixture).unwrap();
        eprintln!("steam: wrote the replay fixture {}", fixture.display());
        // The fixture is a session of its own: it replays as the live run went.
        let mut replay = ReplayServices::new(&redacted);
        spacewar_session(&mut replay, false);
        assert_eq!(replay.mismatches(), Vec::<String>::new());
        assert_eq!(replay.transcript().to_text(), redacted.to_text());
    }
    drop(capture);
}

/// The captured Spacewar session CI replays (Phase 69a).
fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/spacewar_session.jsonl")
}

/// What a Spacewar session saw.
#[derive(Debug, Default)]
struct Seen {
    log: Vec<String>,
    user: Option<String>,
    won: Option<bool>,
    games: Option<f64>,
    stat_stored: bool,
    cloud_round_trip: bool,
    top: Option<Vec<LeaderboardEntry>>,
    around: Option<Vec<LeaderboardEntry>>,
    friends: Option<Vec<LeaderboardEntry>>,
    lobby: Option<u64>,
    found_own_lobby: bool,
    ticket_len: usize,
    ticket_state: Option<AuthState>,
    relay_id: u64,
    self_id: u64,
    ticket: Vec<u8>,
}

/// Lets Steam answer: a frame's callbacks, and on a live run a moment's wait. A replay asks the
/// same, without the wait.
fn wait(steam: &mut dyn PlatformServices, live: bool) {
    steam.update();
    if live {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Polls `ask` until it answers, at most 500 frames (ten seconds live).
fn until<T>(
    steam: &mut dyn PlatformServices,
    live: bool,
    mut ask: impl FnMut(&mut dyn PlatformServices) -> Option<T>,
) -> Option<T> {
    for _ in 0..500 {
        if let Some(answer) = ask(steam) {
            return Some(answer);
        }
        wait(steam, live);
    }
    None
}

/// One machine's whole Spacewar session (Phase 69a): achievements, stats, cloud saves,
/// leaderboard downloads, a lobby made and found by search, this player's auth ticket checked,
/// the overlay, DLC and the relay. The same calls run live against Steam and against the
/// replay of that run, so the replay must give back the same transcript.
fn spacewar_session(steam: &mut dyn PlatformServices, live: bool) -> Seen {
    let mut seen = Seen::default();
    wait(steam, live);
    seen.user = steam.user_name();

    // Spacewar's achievements and stats are known to Steam; made-up ones are not. Unlocks and
    // stats arrive a moment after a game started outside Steam starts.
    seen.won = until(steam, live, |s| s.achievement("ACH_WIN_ONE_GAME"));
    seen.log
        .push(format!("ACH_WIN_ONE_GAME unlocked = {:?}", seen.won));
    let missing = steam.achievement("ACKEE_NO_SUCH_ACHIEVEMENT");
    seen.log.push(format!("a made-up achievement: {missing:?}"));
    seen.games = steam.stat("NumGames");
    if let Some(games) = seen.games {
        seen.stat_stored = steam.set_stat("NumGames", games) && steam.store_stats();
    }
    seen.log.push(format!(
        "NumGames = {:?}, stored again: {}",
        seen.games, seen.stat_stored
    ));

    // Steam Cloud: a file goes up, is listed, comes back the same and is deleted.
    let name = "saves/ackee_capture_check.txt";
    let data = b"ackee 69a capture".to_vec();
    let written = steam.cloud_write(name, &data);
    let listed = steam.cloud_files().iter().any(|f| f == name);
    let back = steam.cloud_read(name);
    let deleted = steam.cloud_delete(name);
    seen.cloud_round_trip = written && listed && back.as_ref() == Some(&data) && deleted;
    seen.log.push(format!(
        "cloud: written {written}, listed {listed}, read back {}, deleted {deleted}",
        back.as_ref() == Some(&data)
    ));

    // Leaderboard downloads (69b): Spacewar's own board, never made by a download.
    let board = "Feet Traveled";
    for (range, slot) in [
        (ScoreRange::Top { first: 1, last: 5 }, 0),
        (
            ScoreRange::AroundPlayer {
                before: 2,
                after: 2,
            },
            1,
        ),
        (ScoreRange::Friends, 2),
    ] {
        let asked = steam.request_scores(board, range);
        let rows = if asked {
            until(steam, live, |s| s.scores(board))
        } else {
            None
        };
        seen.log.push(format!(
            "{board} {range:?}: asked {asked}, {} rows",
            rows.as_ref().map_or(-1, |r| r.len() as i64)
        ));
        match slot {
            0 => seen.top = rows,
            1 => seen.around = rows,
            _ => seen.friends = rows,
        }
    }

    // A lobby, found again by search on its data (69b).
    seen.lobby = steam.create_lobby(4, true);
    if let Some(id) = seen.lobby {
        let set = steam.set_lobby_data("ackee_check", "69a");
        let query = LobbyQuery {
            max_results: Some(20),
            distance: Some(LobbyDistance::Worldwide),
            ..LobbyQuery::default()
        }
        .text("ackee_check", LobbyComparison::Equal, "69a");
        for _ in 0..5 {
            let found = steam.search_lobbies(&query).unwrap_or_default();
            seen.found_own_lobby = found.iter().any(|l| {
                l.id == id && l.data.get("ackee_check").map(String::as_str) == Some("69a")
            });
            seen.log.push(format!(
                "lobby search: data set {set}, {} found, ours among them: {}",
                found.len(),
                seen.found_own_lobby
            ));
            if seen.found_own_lobby {
                break;
            }
            for _ in 0..25 {
                wait(steam, live);
            }
        }
        let numbers = LobbyQuery::default().number("ackee_check", LobbyComparison::Greater, 1_000);
        let none = steam.search_lobbies(&numbers).unwrap_or_default();
        seen.log.push(format!(
            "a number filter the lobby fails finds it: {}",
            none.iter().any(|l| l.id == id)
        ));
        steam.leave_lobby();
    }

    // This player's auth ticket, checked by Steam as a host would (69c).
    if let Some((id, ticket)) = steam.auth_ticket() {
        seen.self_id = id;
        seen.ticket_len = ticket.len();
        seen.ticket = ticket.clone();
        if let Some(mut checker) = steam.ticket_checker() {
            let begun = checker.begin(id, &ticket);
            seen.log.push(format!(
                "ticket of {} bytes, check begun: {begun:?}",
                ticket.len()
            ));
            if begun.is_ok() {
                for _ in 0..500 {
                    let state = checker.poll(id);
                    if state != AuthState::Pending {
                        seen.ticket_state = Some(state);
                        break;
                    }
                    wait(steam, live);
                }
            }
            seen.log
                .push(format!("ticket check: {:?}", seen.ticket_state));
            checker.end(id);
        }
    }

    // The overlay needs a window to draw in, which a test has not got; DLC Spacewar lacks.
    let overlay = steam.open_overlay(OverlayPage::Achievements);
    seen.log.push(format!(
        "overlay active {}, opened {overlay}",
        steam.overlay_active()
    ));
    seen.log.push(format!("owns DLC 1: {}", steam.dlc_owned(1)));

    // The relay knows this player by their Steam id.
    if let Some(relay) = steam.relay() {
        seen.relay_id = relay.self_id();
    }
    for _ in 0..10 {
        wait(steam, live);
    }
    seen
}

/// The transcript with the player's name, Steam id, ticket and everyone else's names replaced,
/// as it is kept in the repository.
fn redact(transcript: &Transcript, seen: &Seen) -> Transcript {
    const PLACEHOLDER_ID: u64 = 76_561_197_960_265_729;
    let mut names: Vec<String> = seen.user.iter().cloned().collect();
    for rows in [&seen.top, &seen.around, &seen.friends]
        .into_iter()
        .flatten()
    {
        names.extend(rows.iter().map(|row| row.user.clone()));
    }
    for entry in &transcript.entries {
        if entry.call == "lobby" {
            names.extend(entry.answer["owner"].as_str().map(str::to_owned));
            if let Some(members) = entry.answer["members"].as_array() {
                names.extend(members.iter().filter_map(|m| m.as_str().map(str::to_owned)));
            }
        }
    }
    names.retain(|n| !n.is_empty());
    names.sort();
    names.dedup();
    // Longest first, so a name inside another is not replaced in it first.
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    let placeholders: Vec<String> = (1..=names.len()).map(|i| format!("player {i}")).collect();
    let ticket_hex: String = seen.ticket.iter().map(|b| format!("{b:02x}")).collect();
    let zeros = "0".repeat(ticket_hex.len());
    let mut pairs: Vec<(&str, &str)> = names
        .iter()
        .map(String::as_str)
        .zip(placeholders.iter().map(String::as_str))
        .collect();
    if !ticket_hex.is_empty() {
        pairs.insert(0, (ticket_hex.as_str(), zeros.as_str()));
    }
    transcript.redacted(
        &pairs,
        &[
            (seen.self_id, PLACEHOLDER_ID),
            (seen.relay_id, PLACEHOLDER_ID),
        ],
    )
}

/// The Spacewar session captured against Steam on one machine replays here, with no Steam, byte
/// for byte (Phase 69a). The fixture was captured with `ACKEE_STEAM_LIVE=1
/// ACKEE_STEAM_CAPTURE_WRITE=1` and the player's name, Steam id and ticket replaced.
#[test]
fn the_captured_spacewar_session_replays_byte_for_byte() {
    let transcript = Transcript::read(&fixture_path()).expect("the captured session");
    let mut replay = ReplayServices::new(&transcript);
    assert_eq!(replay.backend(), "steam");
    let seen = spacewar_session(&mut replay, false);
    assert_eq!(replay.mismatches(), Vec::<String>::new());
    assert_eq!(replay.unplayed(), 0, "every captured call was asked");
    assert_eq!(
        replay.transcript().to_text(),
        std::fs::read_to_string(fixture_path())
            .unwrap()
            .replace("\r\n", "\n"),
        "byte for byte"
    );
    // What Steam answered then, without Steam now.
    assert!(seen.won.is_some() && seen.games.is_some() && seen.cloud_round_trip);
    assert!(seen.top.is_some() && seen.lobby.is_some() && seen.found_own_lobby);
    assert!(seen.ticket_len > 0);
    assert_eq!(
        seen.user.as_deref(),
        Some("player 1"),
        "the name was replaced"
    );
}

/// `SteamAPI_RestartAppIfNecessary` in a child test process whose working directory holds a
/// `steam_appid.txt`, as a developer's build is run: it must say carry on.
fn restart_check(dir: &Path) {
    std::fs::write(dir.join("steam_appid.txt"), SPACEWAR.to_string()).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "restart_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("ACKEE_STEAM_RESTART_CHILD", dir)
        .current_dir(dir)
        .output()
        .expect("the child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    eprintln!("steam: restart child: {}", stderr.trim());
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stderr.contains("restart: false"), "{stderr}");
}

/// The child half of [`restart_check`]; does nothing unless started by it.
#[test]
fn restart_child() {
    let Some(dir) = std::env::var_os("ACKEE_STEAM_RESTART_CHILD") else {
        return;
    };
    let dir = PathBuf::from(dir);
    assert!(
        Path::new("steam_appid.txt").is_file(),
        "the working directory holds steam_appid.txt"
    );
    let restart = steam::restart_if_necessary(SPACEWAR, Some(&dir)).expect("the shim answers");
    eprintln!("restart: {restart}");
    assert!(
        !restart,
        "a game with steam_appid.txt beside it is not restarted"
    );
}

#[test]
fn a_restart_is_asked_for_only_by_a_release_build_with_a_window_and_an_app_id() {
    assert!(steam::should_check_restart(true, false, Some(SPACEWAR)));
    assert!(
        !steam::should_check_restart(false, false, Some(SPACEWAR)),
        "a debug build"
    );
    assert!(
        !steam::should_check_restart(true, true, Some(SPACEWAR)),
        "a headless run"
    );
    assert!(!steam::should_check_restart(true, false, None), "no app id");
    // No shim: the game carries on, saying why.
    let error = steam::restart_if_necessary(
        SPACEWAR,
        Some(&std::env::temp_dir().join("ackee-no-steam-here")),
    )
    .expect_err("no shim");
    assert!(error.contains("ackee_steam"), "{error}");
}
