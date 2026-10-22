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

use ackee_platform_services::steam::{self, SteamServices};
use ackee_platform_services::{PlatformServices, ServicesConfig};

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
///    Spacewar starts, its achievements and stats answer, a stat set to the value it has is
///    stored, and a file goes to Steam Cloud, comes back and is deleted. Nothing is unlocked
///    and no leaderboard is made.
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
    let mut steam = SteamServices::load_from(SPACEWAR, &dir.join(steam::library_name()))
        .unwrap_or_else(|error| panic!("{error}"));
    steam.update();
    let user = steam.user_name();
    eprintln!("steam: started Spacewar as {user:?}");
    assert!(user.is_some_and(|name| !name.is_empty()));

    // Spacewar's own achievements and stats are known to Steam, so they answer; made-up ones
    // do not.
    let start = std::time::Instant::now();
    let mut won = steam.achievement("ACH_WIN_ONE_GAME");
    while won.is_none() && start.elapsed().as_secs() < 10 {
        steam.update();
        std::thread::sleep(std::time::Duration::from_millis(20));
        won = steam.achievement("ACH_WIN_ONE_GAME");
    }
    eprintln!(
        "steam: ACH_WIN_ONE_GAME unlocked = {won:?} after {:?}",
        start.elapsed()
    );
    assert!(won.is_some(), "Spacewar's achievement did not answer");
    assert_eq!(steam.achievement("ACKEE_NO_SUCH_ACHIEVEMENT"), None);
    let games = steam.stat("NumGames");
    eprintln!("steam: NumGames = {games:?}");
    let games = games.expect("Spacewar's stat answers");
    assert!(steam.set_stat("NumGames", games), "the stat was not taken");
    assert!(steam.store_stats(), "the stats were not stored");
    assert_eq!(steam.stat("ACKEE_NO_SUCH_STAT"), None);

    // Steam Cloud: a save goes up, is listed, comes back the same, and is deleted.
    let name = "saves/ackee_steam_check.txt";
    let data = b"ackee steam check".to_vec();
    assert!(steam.cloud_write(name, &data), "the cloud write failed");
    let files = steam.cloud_files();
    eprintln!("steam: cloud files {files:?}");
    assert!(files.iter().any(|f| f == name), "{files:?}");
    assert_eq!(steam.cloud_read(name), Some(data));
    assert!(steam.cloud_delete(name), "the cloud file was not deleted");
    assert!(steam.cloud_read(name).is_none());
    eprintln!("steam: cloud round trip and delete done");
    // Saves a live run of a game left in Spacewar's cloud (`ackee_live_*` slots), so they are
    // not fetched into the next game tried with Spacewar.
    for file in steam.cloud_files() {
        if file.starts_with("saves/ackee_live_") {
            eprintln!("steam: deleting {file}, left by a live run");
            assert!(steam.cloud_delete(&file));
        }
    }

    // The relay knows this player by their Steam id.
    let relay = steam.relay().expect("Steam has a relay");
    eprintln!("steam: relay id {}", relay.self_id());
    assert_ne!(relay.self_id(), 0);
    drop(relay);
    for _ in 0..10 {
        steam.update();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
