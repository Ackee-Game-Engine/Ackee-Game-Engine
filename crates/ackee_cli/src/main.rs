//! The `ackee` command-line tool.
//!
//! ```text
//! ackee new <name> [--lang cpp|rust|graph] [--template <name>] [--dir <parent>]
//!           [--graphics <preset | name=value,...>]
//! ackee build [project-dir]
//! ackee run [project-dir] [--frames N] [--simulate]
//!           [--screenshot out.png [--headless-size WxH]
//!           [--frame-times WARMUP]] [--no-hot-reload]
//!           [--server | --listen addr:port | --connect host:port]
//! ackee edit [project-dir] [--scene level.ron] [--screenshot out.png] [--select Name]
//!            [--mcp [--allow <list>]] [--live-link]
//! ackee import <model.glb | file.character.ron> [--json]
//! ackee facecap <capture.csv> [--rate N] [--out file.facecap.ron]
//! ackee lipsync <audio.wav> [--rhubarb path] [--cues file.tsv] [--blend 0.06]
//!               [--out file.facecap.ron]
//! ackee bake [project-dir] [--scene level.ron] [--cpu | --gpu] [--reflections [--verify]]
//! ackee cook [project-dir] [--out game.ackpak]
//! ackee package [project-dir] [--out dir] [--static | --server] [--chunk] [--patch old-dir]
//!               [--steam [--steam-preview]] [--build-id ID] [--upload-symbols]
//! ackee package [project-dir] --server --target linux [--server-exe path]
//!               [--server-module lib.so] [--out dir] [--build-id ID]
//! ackee package [project-dir] --target macos [--sign identity [--entitlements file]]
//!               [--chunk] [--out dir] [--build-id ID]
//! ackee package [project-dir] --target ios [--simulator] [--out dir] [--build-id ID]
//! ackee package [project-dir] --target macos|ios --remote <mac> [...]
//! ackee token new-key <file>
//! ackee token issue --key <file> --subject N [--audience HEX] [--lifetime SECONDS]
//! ackee parity [name...] [--samples dir] [--out dir] [--device[=<name>] [--team ID]]
//! ackee perf [project-dir] (--replay r.ron | --sequence s.ron) [--baseline b.json]
//! ackee trace info|export|compare <file.ackt>...
//! ackee mcp [--stdio] [project-dir] [--scene level.ron] [--allow read,edit,code,build,run,live,network] [--module m]...
//! ackee mcp --attach [project-dir]
//! ackee projects list [--json] | add <project-dir> | remove <project-dir> | scan <dir>
//! ackee engines list [--json] | add [checkout-dir] [--bin dir] [--label text] | remove <id>
//!               | default [id]
//! ackee launcher [--page name]
//! ackee retarget [project-dir] [--engine checkout-dir]
//! ackee samples [--json]
//! ackee doctor [--json] [--skip id,id]
//! ackee --version [--json]
//! ```

mod about;
mod app_icons;
mod assets;
mod builder;
mod device_run;
mod doctor;
mod doctor_apple;
mod face;
mod icon;
mod ios_project;
mod launch;
mod mac_app;
mod mcp;
mod nav;
mod package;
mod parity;
mod paths;
mod pcg;
mod perf;
mod registry;
mod remote_build;
mod server_package;
mod shaders;
mod static_player;
mod steampipe;
mod strings;
mod templates;
mod terrain;
mod test_runner;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ackee_engine::import_report::ImportReport;
use ackee_engine::scene::character::{CHARACTER_SUFFIX, CharacterAsset};
use ackee_project::starter::Template;
use ackee_project::{Language, Project};

const USAGE: &str = "\
ackee — Ackee Engine command-line tool

USAGE:
    ackee new <name> [--lang cpp|rust|graph] [--dir <parent-dir>]
              [--template fps|third_person|top_down|survival]
              [--graphics performance|balanced|high | name=value,...]
        Create a gameplay module project (default language: cpp). --template starts from
        one of the starter games, with the starter pack in its assets; `ackee new
        --templates` lists them. --graphics writes the project's [graphics] switches, laid
        over every scene: a preset, pairs such as anti_aliasing=taa,reflections=off, or a
        preset and then pairs over it. Without it each scene draws as the template set it up.
    ackee build [project-dir]
        Build the project's module. Rust projects must use edition 2024 or newer.
    ackee run [project-dir] [--frames N] [--screenshot out.png] [--simulate]
              [--no-hot-reload] [--mute]
              [--release]                                    (a release module, no hot reload)
              [--pack]                     (cook what changed, then play from the pack)
              [--headless-size WxH] [--frame-times WARMUP]   (with --screenshot)
              [--replay input.ron] [--record input.ron] [--report report.json]
              [--profile trace.json] [--listen addr:port | --connect host:port]
              [--anim-trace run.animtrace]                   (the animation debugger's record)
              [--record-take take.sequence.ron [--take-targets A,B/C]]
                                                             (gameplay recorded into a sequence)
        Build, then run the project's scene (or demo cube) in the player. While it
        runs, `ackee build` in another terminal hot-reloads the change. --simulate runs
        it without a window or a GPU, which is what an automated run wants. --listen hosts
        the game (a listen server with a local player), --connect joins a server.
    ackee run [project-dir] --server [--listen addr:port] [--frames N] [--report report.json]
        Build, then run the project's scene in the dedicated server (no window), on the
        project's [net] port unless --listen says otherwise.
    ackee run [project-dir] --device[=<name or UDID>] [--live] [--team ID] [--frames N]
              [--push file]... [--pull file]... [-- game arguments]
        Run a development build on an iPhone, an iPad or the Simulator, through this Mac:
        package it, build it with Xcode, install it, launch it and stream its log here
        until the game ends or you stop the run. --device alone picks the one connected
        device, else the one booted simulator. A device build is signed by Xcode for
        --team, `[ios] team` or ACKEE_IOS_TEAM, with the account signed in to Xcode; a game
        with the `com.example.` bundle id gets a development one. --frames N ends it after
        N frames. --live keeps the game in step with the project: a scene, material, texture,
        model or graph saved here shows there in a second or two, with no new build.
        What follows `--` goes to the game (`-- --screenshot shot.png`); it runs
        in its app's Documents: --push puts a file there first (a replay to play), and
        --pull copies a file it wrote there back to dist/<name>-ios/pulled/ once it ends.
        ACKEE_LOG, ACKEE_RENDER_TIER, ACKEE_GRAPHICS and the engine's other switches set
        here reach the game.
    ackee devices [--json]
        The iPhones, iPads and simulators `ackee run --device` can reach from this Mac.
    ackee edit [project-dir] [--scene level.ron] [--mute] [--mcp [--allow list]]
               [--live-link]
               [--screenshot out.png [--size WxH] [--select Name] [--play frames]
                [--device N [--store]]]
        Build, then open the project in the Ackee Editor. The editor's Build button
        rebuilds and hot-reloads the gameplay module. With --mcp the editor also listens
        on a localhost socket (written to <project>/.ackee/mcp.json) that
        `ackee mcp --attach` bridges an assistant to. With --live-link it listens for
        Blender's Ackee add-on (written to <project>/.ackee/livelink.json) for this
        session, as the Live link preference does for every session.
    ackee render [project-dir] --out <dir> [--replay input.ron | --sequence s.sequence.ron]
                 [--frames N] [--size WxH] [--samples N] [--fps N] [--shot NAME]
                 [--exr half|float] [--passes depth,normals,motion,id] [--burn-in]
        Render a replay or a sequence offline, one PNG a frame, as fast or as slowly as it
        takes (a sequence's frames default to its length at 60 a second): no
        window, no frame budget, and none of the temporal filtering a game leans on.
        --samples accumulates that many jittered sub-frames into each frame, which is
        both the anti-aliasing and the motion blur -- a shutter open for the whole frame
        is several steps of it averaged together. One sample is the frame the player
        would have shown. Default: 1920x1080, 60 frames, 1 sample, into --out.
        A movie render (Phase 81c): --exr writes an OpenEXR a frame beside each PNG
        (the scene's linear light, the finished frame, and the --passes: depth in
        metres, world normals, motion in pixels and object ids, named in
        object_ids.json); --burn-in draws the title, shot, lens, frame and timecode
        into the PNGs; --fps sets the frame rate; --shot renders one shot of the
        sequence. The same sequence renders to the same bytes every time.
        Nothing here reads a clock, so two runs write the same files.
    ackee import <model.glb | character.character.ron> [--json]
    ackee import <model.fbx|.obj|.bvh|.gltf|.glb> --into <dir> [--name N] [--scale S]
                 [--up y|z] [--merge] [--regenerate-tangents] [--overwrite] [--json]
                 [--preset P] [--asset-root <dir>]
    ackee import --reimport <model> [--asset-root <dir>]
    ackee import --batch <dir> --into <dir> [--preset P] [--asset-root <dir>] [--overwrite]
                 [--json]
        With --into, bring a model in from another tool: read the source, write the plain
        glTF the engine loads into <dir> (a glTF with nothing to decode and settings that
        change nothing is copied with its buffers and images), and record the source and
        the settings in <model>.model.ron. --reimport does it again from what that file
        records. Both print the model's report. --preset starts from a named import preset
        (maya_fbx, max_fbx, blender_fbx, blender_gltf, houdini, zbrush, substance_gltf,
        substance_unreal, marmoset, cmu_bvh, or the project's own in import_presets/), and the
        other flags apply on top. A project's presets are looked for beside its ackee.toml
        and in the asset root, which is also what the settings' paths (levels of detail,
        collision meshes) are relative to: the startup scene's folder inside a project, and
        --into outside one, unless --asset-root names the folder the game's assets start from. --batch imports every model under <dir> into --into,
        keeping its folders, for a build machine: a file that fails does not stop the
        rest, and the command exits non-zero if any did.
        Without --into:
        Import a model and report on it without putting it in a scene: joints, primitives
        with their vertex and triangle counts, materials, variants, morph targets (and how
        many of the 52 ARKit shapes are among them), animations, textures, what it cooks
        to, and who owns it. Given a character file, every model the character names.
        A model that cannot be imported is an error; anything that merely wants looking at
        -- too many joints for the Downlevel tier, a texture over 4096, no line in
        LICENSES.md -- is a warning and still exits zero. --json prints the same reports.
    ackee facecap <capture.csv> [--rate N] [--out file.facecap.ron]
        Convert a facial capture CSV -- Live Link Face's, tools/face_capture/face_capture.py's from
        MediaPipe, or anything else with ARKit blendshape column names -- into a
        *.facecap.ron a character can play. --rate is the capture's frames per second
        where the file has no time column (default 60); the clip is stored at 60.
        Prints the frames, the duration, which of the 52 ARKit shapes move and whether
        head and eye rotation was captured. Default output: beside the CSV.
    ackee lipsync <audio.wav> [--rhubarb <path>] [--cues <file.tsv>] [--blend 0.06]
                  [--out file.facecap.ron]
        Turn speech into mouth shapes. Runs Rhubarb Lip Sync (`rhubarb -f tsv -q`) on the
        WAV and converts its cues into a *.facecap.ron. Rhubarb is MIT licensed and is
        neither bundled nor downloaded: it is looked for at --rhubarb, then in RHUBARB,
        then on PATH, and an error says where to get it. --cues converts a TSV somebody
        else produced and needs no executable. --blend is the cross-fade into each shape
        in seconds. The duration comes from the WAV header, or the last cue without one.
    ackee bake [project-dir] [--scene level.ron] [--cpu | --gpu] [--reflections [--verify]]
        Bake the light probe volumes of the startup scene (or --scene, relative to the
        project): trace the scene's light at every probe and write each volume's file.
        --cpu (the default) traces on the CPU, the same bytes on every machine; --gpu
        traces the same paths in a compute shader on the best GPU (Vulkan, Direct3D 12 or
        Metal), the same bytes run to run on that GPU and within a small tolerance of the
        CPU's. Prints the time taken and the probes baked a second.
        --reflections captures the scene's reflection probes that name a `captured` file
        instead: the scene drawn from each probe's centre into a cube on the GPU, which
        the Downlevel tier lights a camera inside the probe's box from. Each cube is
        prefiltered on the CPU (the default, whose bytes are written), or with --gpu on the
        GPU's tool jobs within a stated tolerance; --verify does both and holds them.
    ackee nav bake [project-dir] [--scene level.ron] [--gpu|--cpu] [--verify]
        Bake the navigation of the startup scene (or --scene, relative to the project) for
        every agent type its environment.navigation names, and write <scene>.nav beside it:
        the file the player loads while the scene still matches it. --gpu rasterizes and
        filters the tiles on the GPU, the same bytes as the CPU (the default); --verify
        bakes on both and fails on any byte of difference. Prints the bake's time.
    ackee nav info [project-dir] [--scene level.ron]
        What <scene>.nav holds (agent types, polygons, tiles, links) and whether it is still
        current for the scene as it is now.
    ackee terrain generate|build|import|export|scatter ...
        Procedural terrain (see `ackee terrain` for each action).
    ackee pcg nodes|check|run ...
        Point graphs: procedural content beyond terrain (see `ackee pcg` for each action).
    ackee strings extract [project-dir]
        Gather the string keys the project's code, graphs and scenes ask for (text_get) and
        add the ones its default locale lacks to strings/<locale>.ron, each with its key
        as its text, for translators.
    ackee strings export --locale <tag> [--format po|xliff] [--out <file>] [project-dir]
        Write a locale's strings for translators as gettext PO (the default) or XLIFF 2.0:
        every key of the default locale, its text as the source and the locale's where it
        has one. Default output: <project>/translations/<locale>.po (or .xlf)
    ackee strings import --file <file.po|file.xlf> [project-dir]
        Read a translator's PO or XLIFF file into strings/<locale>.ron, the locale its
        header names: each translation in it replaces the table's.
    ackee cook [project-dir] [--out game.ackpak] [--gpu | --cpu] [--verify] [--full]
               [--small-textures] [--if-changed]
        Cook the game's assets (everything in the startup scene's directory) into a
        content pack. Default output: <project>/dist/<name>.ackpak
        --small-textures is [cook] small_textures for this cook: BC4 and BC1 wherever
        they hold the texture.
        The cook is incremental: what each asset cooked to is kept in a derived-data cache
        (target/ackee-cook-cache/ddc, and [cook] shared_cache behind it) under a key of
        everything it read, so only what changed is cooked again; --full cooks everything.
        --if-changed does nothing when the pack is newer than every asset (but the saves),
        ackee.toml and the cook itself.
        References that cannot be followed fail it with the file and line, and the
        [assets] rules warn.
    ackee assets find|references|dependents|size|unused|validate|move|fix-redirects|
                 assign-ids [project-dir] ...
        The asset database: search the registry, what an asset uses and what uses it, the
        size map, unused assets, the validation rules, moving assets with redirects, fixing
        redirects and writing ids down (see `ackee assets`).
        --gpu and --cpu choose where texture work runs over ackee.toml's [tools] device;
        --verify runs the GPU and the CPU both, fails where they differ past a task's
        tolerance, and packs the CPU's result.
    ackee package [project-dir] [--out dir] [--static | --server] [--chunk] [--patch old-dir]
                  [--steam [--steam-preview]] [--build-id ID] [--upload-symbols]
        --steam writes SteamPipe's app and depot build scripts beside the package (needs
        [platform] steam_app_id; [steam] depot_id and branch); every package's game.toml is
        stamped with a build id crash reports carry. --upload-symbols sends the build's PDBs to
        [crash] symbols_url (symbols_org, symbols_project) with SENTRY_AUTH_TOKEN.
    ackee package [project-dir] --server --target linux [--server-exe path]
                  [--server-module lib.so] [--out dir] [--build-id ID]
        The dedicated server alone for Linux (Phase 88b): the server, the module, the pack,
        server.toml with a status endpoint, a Dockerfile, a systemd unit and an Agones fleet.
        The server and a Rust or C++ module come built for x86_64-unknown-linux-gnu (on Linux
        or in WSL); a graph game packages from anywhere. Default output:
        <project>/dist/<name>_server_linux/
    ackee package [project-dir] --target macos [--sign identity [--entitlements file]]
                  [--notarize keychain-profile] [--chunk] [--out dir] [--build-id ID]
    ackee package [project-dir] --target macos --mac-app-store [--sign identity]
                  [--installer-sign identity] [--provisioning-profile file] [--entitlements file]
        The game as a macOS application (Phase 100A3), built on a Mac: <Title>.app with its
        modules linked in, Info.plist from [macos] in ackee.toml, the [package] icon as .icns,
        and macOS 26 as its minimum. Signed ad hoc, or for the hardened runtime with --sign.
    ackee package [project-dir] --target ios [--simulator] [--out dir] [--build-id ID]
        The game as an Xcode project for iPhone and iPad (Phase 100A5), built on a Mac: the
        player and its modules as a static library for devices (or, with --simulator, for the
        Simulator), around which <name>.xcodeproj builds one universal app. Info.plist comes
        from [ios] and [permissions] in ackee.toml, the icons from [package] app_icon. Xcode
        signs it with [ios] team. Default output: <project>/dist/<name>-ios/
    ackee package [project-dir] --target macos|ios --remote <mac> [--simulator] [--out dir]
        The same, built on a Mac over SSH from any machine (Phase 100A6): the sources are
        copied to ~/ackee-remote on the Mac, built there with [ios] remote_jobs compile jobs (or
        one per 3 GB of the Mac's memory), and the .app, or for iOS the Simulator's .app or a
        device's .ipa, comes back with the build log. A device build needs [ios] team. `ssh
        <mac>` must log in with a key; `ackee doctor ios --remote <mac>` checks the Mac first.
    ackee token new-key <file>
    ackee token issue --key <file> --subject N [--audience HEX] [--lifetime SECONDS]
        Connect tokens (Phase 69c): a backend's key a server takes with --token-key, and a token
        signed with it for a player to join with --token.
                  [--gpu | --cpu] [--verify]
        Build the module in release mode, cook the assets and assemble a runnable game:
        the player (renamed after the project), the module, the pack and game.toml.
        With --static the module is linked into a player built for the game instead of
        shipped as a library (no hot reload; needed for the web and signed macOS builds).
        With --server the package also gets the dedicated server (<name>_server) and its
        server.toml, which listens on the project's [net] port.
        With --chunk the content is split into packs by ackee.toml's [[package.chunk]]
        rules. With --patch old-dir the package also gets patch/: a pack of only what
        changed since the package in old-dir, and the game.toml that mounts it over it.
        Default output: <project>/dist/<name>/
    ackee test [project-dir] [--filter text] [--jobs N]
        Build the module and run the tests it contains (#[ackee::test] in Rust, ACKEE_TEST
        in C++): each loads its scene headless in a process of its own, plays it (with its
        input recording, if it names one) and reports. One line a test; a failure names
        its frame and message, with the test's log.
    ackee perf [project-dir] (--replay input.ron | --sequence s.sequence.ron) [--frames N]
               [--warmup N] [--size WxH] [--out report.json] [--cvar name=value]...
               [--baseline base.json [--threshold PERCENT] [--floor-ms MS]] [--json]
    ackee perf --compare base.json run.json [--threshold PERCENT] [--floor-ms MS] [--json]
        Play a replay or a fly-through headless (1920x1080, 600 frames after 60 warm-up
        unless told) and write frame-time percentiles as ms and fps (mean, median, 95th,
        99th, worst) with every CPU scope's and GPU pass's time a frame, as JSON. With a
        baseline, anything slower by more than the threshold (10% and 0.1 ms unless told)
        is a regression, listed, and the exit status is 3.
    ackee trace info <file.ackt> [--top N]
    ackee trace export <file.ackt> [--out file.json]
    ackee trace compare <a.ackt> <b.ackt> [--top N]
        Read a trace (`--trace`, the console's trace.save, a hitch capture): describe it,
        write it as Chrome trace JSON for chrome://tracing or Perfetto, or list how every
        scope and GPU pass changed from one to the other.
    ackee shaders check [shader...] [--dir <shader-dir>] [--features A,B,...]
        Compile every engine shader (or the named ones) at every feature set the renderer
        builds it with, or at the features given, and validate it with naga. A mistake is
        reported at its file, line and column, in the module that holds it. --dir checks a
        shader directory (default: ACKEE_SHADER_DIR or the checkout's, else the built-in
        shaders). The exit status is non-zero when anything fails.
    ackee parity [sample...] [--samples samples] [--out target/parity]
        Run every sample in <samples>/parity.toml (or the named ones) in C++ and Rust
        with the same input and check that screenshots and reports are identical, for
        dynamic and (where the table says so) packaged builds.
    ackee parity [sample...] --device[=<name or UDID>] [--team ID]
        Run each sample's Rust and C++ projects on an iPhone, an iPad or the Simulator and
        here, with the same tier (the Simulator's is Downlevel), and check that the device's
        frame is within the tolerance of this machine's and its report the same. Results go
        to <out> as <name>_<language>_device and <name>_<language>_host, .png and .json.
    ackee mcp [--stdio] [project-dir] [--scene level.ron]
              [--allow read,edit,code,build,run,live,network] [--module built-module]...
        Serve the Model Context Protocol on stdin and stdout, so an assistant (Claude
        Code, Claude Desktop, Cursor) can work on the project: read and edit scenes and
        assets, write gameplay, build it, run replays and read logs. --allow replaces the
        permissions the server is given (the default is everything but `live`
        and `network`). --stdio says so explicitly, as batch scripts and the Python
        package (tools/python) start it.
    ackee mcp --attach [project-dir]
        The same, but against the editor already open on the project (`ackee edit --mcp`):
        this passes stdin and stdout to it, so the assistant drives the window someone is
        looking at.
    ackee projects list [--json] | add <project-dir> | remove <project-dir>
                   | scan <dir> [--depth N]
        The Ackee Launcher's list of projects, kept per user: `ackee new` and `ackee edit`
        add the project they touch. `remove` takes a project off the list and leaves its
        files alone; `scan` adds every project under a folder.
    ackee engines list [--json] | add [checkout-dir] [--bin <dir>] [--label <text>]
                  | remove <id> | default [id]
        The launcher's list of engines: source checkouts, each with the folder its programs
        were built in. `add` without a folder lists the engine this `ackee` is from.
    ackee launcher [--page projects|new|engines|samples|learn]
        Open the Ackee Launcher: the window that lists projects, makes new ones, knows the
        engines on this machine and opens the editor. It is `ackee_launcher`, beside `ackee`.
    ackee retarget [project-dir] [--engine <checkout-dir>]
        Point a project at this engine, or at the checkout --engine names: the SDK path in
        its Cargo.toml or CMakeLists.txt and `[project] engine` are rewritten, and nothing
        else. A file whose path cannot be recognised is left alone, with the line to change.
    ackee samples [--json]
        The samples this engine comes with, and the languages each is in.
    ackee doctor [--json] [--skip <id,id,...>]
        Check this machine for what the engine needs (Rust, the C++ build tools, CMake, the
        engine's own programs, the optional libraries, the GPU, disk space) and say how to
        fix what is missing. Nothing is installed. Non-zero when something needed is missing.
    ackee --version [--json]
        The engine's version. --json adds the scripting ABI, the commit and compiler it was
        built with, and where its programs are; `ackee new --templates --json` and `ackee
        samples --json` answer the same way. The Ackee Launcher reads these.";

/// What `ackee --version` prints: `ackee 0.1.0` for a build from a checkout, and for a build
/// from a release channel (scripts/release.py sets these when it compiles one) the channel's
/// version, the channel, the commit and the day, as `ackee 0.1.0-nightly.20261127 (nightly
/// 1a2b3c4d5e6f 2026-11-27)`.
///
/// The channel is what makes a build a release: `build.rs` records the commit of every build,
/// a checkout's too (for `--version --json`), so a commit alone adds nothing to the plain line
/// that an older launcher and scripts read.
fn version_line() -> String {
    let version = option_env!("ACKEE_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    let Some(channel) = option_env!("ACKEE_BUILD_CHANNEL") else {
        return format!("ackee {version}");
    };
    let build: Vec<&str> = [
        Some(channel),
        option_env!("ACKEE_BUILD_COMMIT"),
        option_env!("ACKEE_BUILD_DATE"),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("ackee {version} ({})", build.join(" "))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some((command, rest)) = args.split_first() else {
        println!("{USAGE}");
        return Ok(());
    };
    match command.as_str() {
        "new" => cmd_new(rest),
        "build" => cmd_build(rest),
        "run" => cmd_run(rest),
        "devices" => {
            let parsed = parse(rest, &["--json"], &[])?;
            device_run::cmd_devices(parsed.has("--json"))
        }
        "edit" => cmd_edit(rest),
        "render" => cmd_render(rest),
        "import" => cmd_import(rest),
        "facecap" => face::cmd_facecap(rest, USAGE),
        "lipsync" => face::cmd_lipsync(rest, USAGE),
        "bake" => cmd_bake(rest),
        "nav" => cmd_nav(rest),
        "terrain" => cmd_terrain(rest),
        "pcg" => cmd_pcg(rest),
        "cook" => cmd_cook(rest),
        "assets" => assets::cmd_assets(rest),
        "strings" => cmd_strings(rest),
        "package" => cmd_package(rest),
        "token" => cmd_token(rest),
        "parity" => cmd_parity(rest),
        "perf" => perf::cmd_perf(rest),
        "trace" => perf::cmd_trace(rest),
        "test" => cmd_test(rest),
        "shaders" => shaders::cmd_shaders(rest),
        "mcp" => cmd_mcp(rest),
        "projects" => registry::cmd_projects(rest),
        "engines" => registry::cmd_engines(rest),
        "retarget" => registry::cmd_retarget(rest),
        "launcher" => registry::cmd_launcher(rest),
        "samples" => about::cmd_samples(rest),
        "doctor" => doctor::cmd_doctor(rest),
        // An engine from before Phase 93 prints the plain line whatever follows, which is how
        // the launcher knows it is one.
        "--version" | "-V" if rest.iter().any(|arg| arg == "--json") => {
            about::print_engine_info();
            Ok(())
        }
        "--version" | "-V" => {
            println!("{}", version_line());
            Ok(())
        }
        "--help" | "-h" | "help" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
}

/// `ackee terrain <action> ...`.
fn cmd_terrain(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        println!("{}", terrain::USAGE);
        return Ok(());
    };
    let parsed = parse(
        rest,
        &["--water", "--gpu", "--cpu"],
        &[
            "--out",
            "--seed",
            "--world-size",
            "--height",
            "--region",
            "--size",
            "--range",
            "--splat",
            "--props",
            "--threshold",
            "--width",
            "--depth",
            "--min-length",
            "--obstacles",
            "--terrain",
            "--node",
        ],
    )?;
    terrain::cmd_terrain(action, &parsed.positional, &parsed.options)
}

/// `ackee pcg <action> ...`.
fn cmd_pcg(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        println!("{}", pcg::USAGE);
        return Ok(());
    };
    let parsed = parse(
        rest,
        &["--gpu", "--cpu", "--verify"],
        &["--area", "--seed", "--ground", "--out"],
    )?;
    pcg::cmd_pcg(action, &parsed.positional, &parsed.options)
}

/// Splits `args` into positional values and `--flag value` / `--switch` options.
pub(crate) struct Parsed {
    positional: Vec<String>,
    options: Vec<(String, Option<String>)>,
}

fn parse(args: &[String], switches: &[&str], valued: &[&str]) -> Result<Parsed, String> {
    let mut parsed = Parsed {
        positional: Vec::new(),
        options: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if switches.contains(&arg.as_str()) {
            parsed.options.push((arg.clone(), None));
        } else if valued.contains(&arg.as_str()) {
            let value = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
            parsed.options.push((arg.clone(), Some(value.clone())));
        } else if arg.starts_with("--") {
            return Err(format!("unknown option `{arg}`\n\n{USAGE}"));
        } else {
            parsed.positional.push(arg.clone());
        }
    }
    Ok(parsed)
}

impl Parsed {
    fn value(&self, name: &str) -> Option<&str> {
        self.options
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.as_deref())
    }

    /// Every value of an option given more than once, in order.
    fn values(&self, name: &str) -> Vec<String> {
        self.options
            .iter()
            .filter(|(n, _)| n == name)
            .filter_map(|(_, v)| v.clone())
            .collect()
    }

    fn has(&self, name: &str) -> bool {
        self.options.iter().any(|(n, _)| n == name)
    }

    fn project_dir(&self) -> Result<PathBuf, String> {
        match self.positional.as_slice() {
            [] => std::env::current_dir().map_err(|e| e.to_string()),
            [dir] => Ok(PathBuf::from(dir)),
            _ => Err(format!("expected at most one project directory\n\n{USAGE}")),
        }
    }
}

fn cmd_new(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--templates", "--json"],
        &["--lang", "--dir", "--template", "--graphics"],
    )?;
    // Read before anything is made, so a switch that is not one makes no project.
    let graphics = parsed
        .value("--graphics")
        .map(ackee_project::graphics::GraphicsSection::parse_arg)
        .transpose()?
        .unwrap_or_default();
    if parsed.has("--templates") {
        if parsed.has("--json") {
            about::print_templates_json();
        } else {
            print_templates();
        }
        return Ok(());
    }
    let [name] = parsed.positional.as_slice() else {
        return Err(format!("`ackee new` needs a project name\n\n{USAGE}"));
    };
    let language = match parsed.value("--lang").unwrap_or("cpp") {
        "cpp" | "c++" => Language::Cpp,
        "rust" | "rs" => Language::Rust,
        "graph" => Language::Graph,
        other => {
            return Err(format!(
                "unknown language `{other}` (expected `cpp`, `rust` or `graph`)"
            ));
        }
    };
    let parent = parsed
        .value("--dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    if let Some(template) = parsed.value("--template") {
        let template = Template::parse(template).ok_or_else(|| {
            format!(
                "unknown template `{template}` (expected {})",
                Template::ALL.map(|t| format!("`{}`", t.name())).join(", ")
            )
        })?;
        let created = ackee_project::starter::create(
            &parent,
            name,
            language,
            template,
            &paths::engine_root()?,
        )?;
        let dir = created.dir;
        write_graphics(&dir, &graphics)?;
        println!(
            "created {} {} project `{name}` in {} ({} files)",
            template.title().to_lowercase(),
            language.display_name(),
            dir.display(),
            created.files.len()
        );
        write_launch_configurations(&Project::load(&dir)?);
        registry::record(&dir);
        println!("next:  ackee run {}", dir.display());
        println!(
            "       then follow \"Your first game\" in the book (docs/book/src/{})",
            template.book_page()
        );
        return Ok(());
    }
    let dir = templates::create(&parent, name, language, &paths::engine_root()?)?;
    write_graphics(&dir, &graphics)?;
    println!(
        "created {} project `{name}` in {}",
        language.display_name(),
        dir.display()
    );
    write_launch_configurations(&Project::load(&dir)?);
    registry::record(&dir);
    println!("next:  ackee run {}", dir.display());
    Ok(())
}

/// Writes a new project's `[graphics]` (`ackee new --graphics`) into its `ackee.toml`. A
/// project asked for none is left exactly as its template made it.
fn write_graphics(
    dir: &Path,
    graphics: &ackee_project::graphics::GraphicsSection,
) -> Result<(), String> {
    if graphics.is_empty() {
        return Ok(());
    }
    let path = dir.join(ackee_project::MANIFEST_FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    std::fs::write(&path, graphics.write_into(&text)?)
        .map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

/// `ackee new --templates`: the starter templates, each with what it is.
fn print_templates() {
    for template in Template::ALL {
        println!("{:<14}{}", template.name(), template.title());
        println!("{:<14}{}", "", template.description());
    }
    println!("\nEach comes in C++ (--lang cpp), Rust (--lang rust) and graphs (--lang graph).");
}

/// Writes the project's debugger launch configurations where it has none (Phase 47f). A
/// failure only warns: the project works without them.
fn write_launch_configurations(project: &Project) {
    let bin_dir = match std::env::current_exe() {
        Ok(exe) => exe.parent().map(Path::to_path_buf).unwrap_or_default(),
        Err(_) => return,
    };
    match launch::write_missing(project, &bin_dir) {
        Ok(written) => {
            for path in written {
                println!("wrote {}", path.display());
            }
        }
        Err(e) => eprintln!("warning: launch configurations: {e}"),
    }
}

fn cmd_build(args: &[String]) -> Result<(), String> {
    let parsed = parse(args, &[], &[])?;
    let project = Project::load(&parsed.project_dir()?)?;
    match builder::build(&project)? {
        Some(module) => println!("built {}", module.display()),
        None => println!(
            "checked {} graph module(s) of {}",
            project.manifest.graphs.len(),
            project.dir.display()
        ),
    }
    Ok(())
}

fn cmd_run(args: &[String]) -> Result<(), String> {
    // `--device` alone, or `--device=<name or UDID>` (Phase 100A8): a run on an iPhone, an
    // iPad or the Simulator. The `=` keeps a device's name from being taken for the project.
    let mut device = None;
    let args: Vec<String> = args
        .iter()
        .filter(|arg| match arg.strip_prefix("--device") {
            Some("") => {
                device = Some(None);
                false
            }
            Some(named) if named.starts_with('=') => {
                device = Some(Some(named[1..].to_owned()));
                false
            }
            _ => true,
        })
        .cloned()
        .collect();
    if let Some(device) = device {
        return run_on_device(&args, device);
    }
    let args = args.as_slice();
    let parsed = parse(
        args,
        &[
            "--no-hot-reload",
            "--mute",
            "--server",
            "--release",
            "--simulate",
            "--insecure",
            "--pack",
        ],
        &[
            "--frames",
            "--screenshot",
            "--headless-size",
            "--frame-times",
            "--replay",
            "--record",
            "--report",
            "--profile",
            "--listen",
            "--connect",
            "--token",
            "--token-key",
            "--audience",
            "--anim-trace",
            "--record-take",
            "--take-targets",
        ],
    )?;
    if parsed.has("--server") && parsed.value("--connect").is_some() {
        return Err("--server and --connect can't be used together".into());
    }
    if parsed.value("--listen").is_some() && parsed.value("--connect").is_some() {
        return Err("--listen and --connect can't be used together".into());
    }
    let project = Project::load(&parsed.project_dir()?)?;
    // A release module for measurements and demos; a debug one for development, where hot
    // reload wants a fast build.
    let profile = match parsed.has("--release") {
        true => builder::Profile::Release,
        false => builder::Profile::Debug,
    };
    let module = builder::build_profile(&project, profile)?;
    if let Some(module) = &module {
        println!("built {}", module.display());
    }
    if parsed.has("--server") {
        return run_server(&project, module.as_deref(), &parsed);
    }
    // From the pack, as the packaged game reads its assets (ADR 0161): what changed is cooked
    // first, which is a few seconds when nothing did.
    let pack = match parsed.has("--pack") {
        true => {
            let out = package::default_dist(&project).join(package::pack_file_name(&project));
            if package::pack_is_current(&project, &out) {
                println!("{} is newer than every asset", out.display());
            } else {
                let started = std::time::Instant::now();
                let report = package::cook(&project, &out)?;
                println!(
                    "cooked {} in {:.1} s ({} cooked, {} from the cache)",
                    out.display(),
                    started.elapsed().as_secs_f64(),
                    report.cache.misses,
                    report.cache.hits
                );
            }
            Some(out)
        }
        false => None,
    };

    let player = paths::player_executable()?;
    let mut command = std::process::Command::new(&player);
    if let Some(module) = &module {
        command.arg("--module").arg(module);
    }
    graph_arguments(&mut command, &project);
    let window = &project.manifest.window;
    command.args(["--title", &project.window_title()]).args([
        "--window-size",
        &format!("{}x{}", window.width, window.height),
    ]);
    if !window.vsync {
        command.arg("--no-vsync");
    }
    // The picture settings the player would otherwise only take from a packaged game's
    // `game.toml`: HDR output, frame generation and dynamic resolution.
    if window.hdr.wanted() {
        command.arg("--hdr");
    }
    if window.frame_generation {
        command.arg("--frame-generation");
    }
    if !window.pipelined_rendering {
        command.arg("--no-pipelined-rendering");
    }
    if !window.low_latency.is_off() {
        command.args(["--low-latency", window.low_latency.name()]);
    }
    // `[render] pipeline` (ADR 0069), where the project asks for deferred.
    if !project.manifest.render.pipeline.is_forward() {
        command.args(["--render-pipeline", project.manifest.render.pipeline.name()]);
    }
    let dynamic = window.dynamic_resolution;
    if dynamic.enabled {
        command.args([
            "--dynamic-resolution",
            &format!("{},{},{}", dynamic.budget_ms, dynamic.min, dynamic.max),
        ]);
    }
    if !window.close_on_escape {
        command.arg("--keep-open-on-escape");
    }
    // The GPU backend the window renders with (Phase 28c), where the project names one.
    if !window.backend.is_auto() {
        command.args(["--backend", window.backend.name()]);
    }
    // How the window covers the screen, and the monitor it opens on (ABI 1.20).
    if !window.mode.is_windowed() {
        command.args(["--window-mode", window.mode.name()]);
    }
    if let Some(monitor) = window.monitor {
        command.args(["--monitor", &monitor.to_string()]);
    }
    // The startup splash (`[window.splash]`), its image found from the project's directory.
    if let Some(splash) = &window.splash {
        let mut splash = splash.clone();
        let found = |path: String| project.dir.join(path).display().to_string();
        splash.image = splash.image.map(found);
        splash.font = splash.font.map(found);
        command.args(["--splash", &splash.to_arg()]);
    }
    // The window's icon: the player has none of its own, where a package's executable has
    // `[package] icon` written into it.
    if let Some(icon) = &project.manifest.package.icon {
        command.arg("--window-icon").arg(project.dir.join(icon));
    }
    if project.manifest.physics.deterministic {
        command.arg("--require-deterministic");
    }
    // Where crash reports go (Phase 29c); sent only with the player's consent.
    if let Some(dsn) = &project.manifest.crash.dsn {
        command.args(["--crash-dsn", dsn]);
    }
    // Where opt-in telemetry goes (Phase 29d); sent only with the player's consent.
    if let Some(endpoint) = &project.manifest.telemetry.endpoint {
        command.args(["--telemetry-endpoint", endpoint]);
    }
    if project.manifest.privacy.prompt == ackee_project::PrivacyPrompt::Game {
        command.arg("--game-asks-consent");
    }
    // Always: the player takes more than layers and [net] from it ([audio], [ui], [debug],
    // [engine]), and a project with none of the old reasons would run without them.
    command.arg("--project").arg(project.manifest_path());
    // Who may join and what a client brings (Phase 69c).
    for option in [
        "--listen",
        "--connect",
        "--token",
        "--token-key",
        "--audience",
    ] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--insecure") {
        command.arg("--insecure");
    }
    match (&project.manifest.game, &pack) {
        (Some(game), None) => {
            command.arg("--scene").arg(project.dir.join(&game.scene));
            if let Some(input) = &game.input {
                command.arg("--input").arg(project.dir.join(input));
            }
        }
        // The pack holds the scene's directory, so the scene and input are named inside it,
        // and the saves stay where a loose run keeps them.
        (Some(game), Some(pack)) => {
            let scene = project.dir.join(&game.scene);
            let assets = scene.parent().map(Path::to_owned).unwrap_or_default();
            let inside = |file: &Path| file.strip_prefix(&assets).unwrap_or(file).to_owned();
            command.arg("--pack").arg(pack);
            command.arg("--scene").arg(inside(&scene));
            if let Some(input) = &game.input {
                command.arg("--input").arg(inside(&project.dir.join(input)));
            }
            command.arg("--save-dir").arg(assets.join("saves"));
        }
        (None, _) => {}
    }
    for component in project
        .manifest
        .game
        .is_none()
        .then_some(&project.manifest.demo.components)
        .into_iter()
        .flatten()
    {
        command
            .arg("--component")
            .arg(format!("{}.{component}", project.manifest.project.name));
    }
    if let Some(frames) = parsed.value("--frames") {
        command.args(["--frames", frames]);
    }
    if let Some(screenshot) = parsed.value("--screenshot") {
        command.args(["--screenshot", screenshot]);
    }
    for option in [
        "--headless-size",
        "--frame-times",
        "--replay",
        "--record",
        "--report",
        "--profile",
        "--anim-trace",
        "--record-take",
        "--take-targets",
    ] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--simulate") {
        command.arg("--simulate");
    }
    if parsed.has("--mute") {
        command.arg("--mute");
    }
    if parsed.has("--no-hot-reload") || parsed.has("--release") {
        command.arg("--no-hot-reload");
    } else if module.is_some() {
        println!(
            "hot reload is on: run `ackee build {}` after editing to update the game",
            project.dir.display()
        );
    } else {
        println!("hot reload is on: saved graph changes update the game");
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", player.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("player exited with {status}"))
    }
}

/// `--graph name=dir` for each of the project's graph modules.
fn graph_arguments(command: &mut std::process::Command, project: &Project) {
    for (name, dir) in project.graph_modules() {
        command
            .arg("--graph")
            .arg(format!("{name}={}", dir.display()));
    }
}

/// `ackee run --server`: the project's scene in the dedicated server.
fn run_server(
    project: &Project,
    module: Option<&std::path::Path>,
    parsed: &Parsed,
) -> Result<(), String> {
    let Some(game) = &project.manifest.game else {
        return Err(format!(
            "`{}` has no [game] scene; only scene-based games run on a server",
            project.manifest_path().display()
        ));
    };
    let server = paths::server_executable()?;
    let mut command = std::process::Command::new(&server);
    if let Some(module) = module {
        command.arg("--module").arg(module);
    }
    graph_arguments(&mut command, project);
    command
        .arg("--scene")
        .arg(project.dir.join(&game.scene))
        .arg("--project")
        .arg(project.manifest_path());
    if let Some(input) = &game.input {
        command.arg("--input").arg(project.dir.join(input));
    }
    for option in [
        "--listen",
        "--frames",
        "--report",
        "--token-key",
        "--audience",
    ] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--insecure") {
        command.arg("--insecure");
    }
    for option in [
        "--screenshot",
        "--replay",
        "--record",
        "--profile",
        "--mute",
    ] {
        if parsed.value(option).is_some() || parsed.has(option) {
            return Err(format!("{option} doesn't apply to --server"));
        }
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", server.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("server exited with {status}"))
    }
}

fn cmd_mcp(args: &[String]) -> Result<(), String> {
    // `--stdio` says what the plain command already does (serve on stdin and stdout), so a
    // batch script's command line reads as what it is (Phase 84a).
    let parsed = parse(
        args,
        &["--attach", "--stdio"],
        &["--scene", "--allow", "--module"],
    )?;
    let dir = parsed.project_dir()?;
    if parsed.has("--attach") && parsed.has("--stdio") {
        return Err("--attach relays to a running editor; --stdio serves headless".into());
    }
    if parsed.has("--attach") {
        for option in ["--scene", "--allow", "--module"] {
            if parsed.value(option).is_some() {
                return Err(format!(
                    "{option} belongs to the editor or player, not --attach"
                ));
            }
        }
        return mcp::attach(&dir);
    }
    // `--module` (repeatable) loads a built gameplay module into the headless session, so its
    // components are reflected: `scene.add_component` gets their properties and
    // `scene.set_property` can write them. Pass a copy when builds may replace the file.
    let modules: Vec<PathBuf> = parsed
        .options
        .iter()
        .filter(|(name, _)| name == "--module")
        .filter_map(|(_, value)| value.as_deref().map(PathBuf::from))
        .collect();
    mcp::run(
        &dir,
        parsed.value("--scene"),
        parsed.value("--allow"),
        modules,
    )
}

/// `ackee render`: the player, headless, keeping every frame.
fn cmd_render(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--release", "--burn-in"],
        &[
            "--out",
            "--replay",
            "--sequence",
            "--frames",
            "--size",
            "--samples",
            "--exr",
            "--passes",
            "--fps",
            "--shot",
        ],
    )?;
    if parsed.value("--replay").is_some() && parsed.value("--sequence").is_some() {
        return Err("ackee render takes a replay or a sequence, not both".to_owned());
    }
    if parsed.value("--shot").is_some() && parsed.value("--sequence").is_none() {
        return Err("--shot names a shot of a --sequence".to_owned());
    }
    // The movie render's options (Phase 81c), checked before anything is built.
    if let Some(exr) = parsed.value("--exr")
        && ackee_engine::movie::ExrPrecision::named(exr).is_none()
    {
        return Err(format!("--exr is half or float, not `{exr}`"));
    }
    if let Some(passes) = parsed.value("--passes") {
        ackee_engine::movie::parse_passes(passes)?;
    }
    let fps: f32 = match parsed.value("--fps") {
        Some(value) => value
            .parse()
            .ok()
            .filter(|fps: &f32| fps.is_finite() && *fps > 0.0)
            .ok_or_else(|| format!("--fps wants a rate, not `{value}`"))?,
        None => 60.0,
    };
    let out = parsed
        .value("--out")
        .ok_or("ackee render needs --out <dir> to write the frames into")?;
    let project = Project::load(&parsed.project_dir()?)?;
    // Release by default: a capture is a measurement or a deliverable, and neither wants a
    // debug module. Hot reload means nothing here -- nothing is going to edit it mid-render.
    let module = builder::build_profile(&project, builder::Profile::Release)?;
    let player = paths::player_executable()?;
    let mut command = std::process::Command::new(&player);
    if let Some(module) = &module {
        command.arg("--module").arg(module);
    }
    graph_arguments(&mut command, &project);
    command.arg("--no-hot-reload").arg("--mute");
    command.arg("--project").arg(project.manifest_path());
    if let Some(game) = &project.manifest.game {
        command.arg("--scene").arg(project.dir.join(&game.scene));
        if let Some(input) = &game.input {
            command.arg("--input").arg(project.dir.join(input));
        }
    }
    for component in project
        .manifest
        .game
        .is_none()
        .then_some(&project.manifest.demo.components)
        .into_iter()
        .flatten()
    {
        command
            .arg("--component")
            .arg(format!("{}.{component}", project.manifest.project.name));
    }
    command.args(["--capture", out]);
    command.args([
        "--headless-size",
        parsed.value("--size").unwrap_or("1920x1080"),
    ]);
    // A sequence plays to its end unless --frames says otherwise: its length at the rate (60
    // a second unless --fps says), and the frame that shows its last key. A shot is its own
    // stretch: the frames before it are drawn and not kept.
    let mut first_frame = 0u64;
    let mut title = project.manifest.project.name.clone();
    let sequence_frames = match (parsed.value("--sequence"), &project.manifest.game) {
        (Some(path), Some(game)) => {
            let assets = project
                .dir
                .join(&game.scene)
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_else(|| project.dir.clone());
            let desc = ackee_engine::scene::format::SequenceDesc::load(&assets.join(path))?;
            let desc = desc.flatten(&mut |p| {
                ackee_engine::scene::format::SequenceDesc::load(&assets.join(p))
            })?;
            title = std::path::Path::new(path)
                .file_name()
                .map(|n| {
                    n.to_string_lossy()
                        .trim_end_matches(".sequence.ron")
                        .to_owned()
                })
                .unwrap_or(title);
            match parsed.value("--shot") {
                Some(name) => {
                    let shot = desc.shots.iter().find(|s| s.name == name).ok_or_else(|| {
                        let names: Vec<&str> = desc.shots.iter().map(|s| s.name.as_str()).collect();
                        format!("no shot `{name}`; the sequence has: {}", names.join(", "))
                    })?;
                    // Frame `i` shows the sequence at `(i + 1) / fps`: the shot is the frames
                    // from the one reaching its start up to the one before its end.
                    let at = |t: f32| (f64::from(t) * f64::from(fps) - 1e-3).ceil().max(0.0) as u64;
                    first_frame = at(shot.start).saturating_sub(1);
                    title = format!("{title} {name}");
                    Some(
                        (at(shot.end).saturating_sub(1))
                            .max(first_frame + 1)
                            .to_string(),
                    )
                }
                None => Some(((desc.duration() * fps).ceil() as u32 + 1).to_string()),
            }
        }
        (Some(_), None) => return Err("a sequence needs a project with a [game] scene".into()),
        _ => None,
    };
    let frames = parsed
        .value("--frames")
        .map(str::to_owned)
        .or(sequence_frames)
        .unwrap_or_else(|| "60".to_owned());
    command.args(["--frames", &frames]);
    command.args([
        "--capture-samples",
        parsed.value("--samples").unwrap_or("1"),
    ]);
    if let Some(replay) = parsed.value("--replay") {
        command.args(["--replay", replay]);
    }
    if let Some(sequence) = parsed.value("--sequence") {
        command.args(["--sequence", sequence]);
    }
    if let Some(exr) = parsed.value("--exr") {
        command.args(["--capture-exr", exr]);
    }
    if let Some(passes) = parsed.value("--passes") {
        command.args(["--capture-passes", passes]);
    }
    if parsed.has("--burn-in") {
        command.args(["--capture-burn-in", &title]);
    }
    if parsed.value("--fps").is_some() {
        command.args(["--capture-fps", &fps.to_string()]);
    }
    if first_frame > 0 {
        command.args(["--capture-from", &first_frame.to_string()]);
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", player.display()))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("player exited with {status}")),
    }
}

/// `ackee import`: what is in a model, before it is in a scene.
///
/// Importing is where a character is refused or accepted, and it is worth being able to ask
/// that question of a file on its own -- a model downloaded from a free library, an export
/// from Blender -- rather than by putting it in a scene and seeing what the log says. An
/// import error (a skeleton over the joint limit, a file that will not parse) is this
/// command's error, with the importer's own message; everything else is a warning, and the
/// command succeeds, because a model with too many joints for one GPU tier is still a model.
fn cmd_import(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &[
            "--json",
            "--merge",
            "--regenerate-tangents",
            "--overwrite",
            "--reimport",
            "--batch",
        ],
        &[
            "--into",
            "--name",
            "--scale",
            "--up",
            "--preset",
            "--asset-root",
        ],
    )?;
    let [file] = parsed.positional.as_slice() else {
        return Err(format!(
            "`ackee import` needs one model or character file\n\n{USAGE}"
        ));
    };
    let file = PathBuf::from(file);
    if parsed.has("--batch") {
        return cmd_import_batch(&parsed, &file);
    }
    if parsed.has("--reimport") || parsed.value("--into").is_some() {
        return cmd_import_into(&parsed, &file);
    }
    let reports = import_reports(&file)?;
    if parsed.has("--json") {
        let json = serde_json::to_string_pretty(&reports).map_err(|e| e.to_string())?;
        println!("{json}");
        return Ok(());
    }
    for report in &reports {
        println!("{}", report.to_text());
    }
    let warnings: usize = reports.iter().map(|report| report.warnings.len()).sum();
    match warnings {
        0 => println!("imported {} model(s): nothing to report", reports.len()),
        n => println!("imported {} model(s) with {n} warning(s)", reports.len()),
    }
    Ok(())
}

/// The settings `ackee import` imports with: the `--preset` named, or the defaults, with the
/// flags given on top. Presets are looked up in the project that `into` belongs to, in the
/// asset root (`--asset-root`, or `into` itself), then among the engine's own.
///
/// The asset root is asked for rather than guessed because a sample's asset folder is shared
/// by two projects and inside neither: the villa's models go into `samples/villa_assets/models`
/// and its presets live in `samples/villa_assets/import_presets`, where both projects' scenes
/// can see them.
fn import_settings(parsed: &Parsed, into: &Path) -> Result<ackee_import::ImportSettings, String> {
    use ackee_import::{ImportSettings, TangentImport, UpAxis};
    let asset_root = parsed
        .value("--asset-root")
        .map_or_else(|| into.to_owned(), PathBuf::from);
    let mut settings = match parsed.value("--preset") {
        None => ImportSettings::default(),
        Some(key) => {
            let project = project_root(&into.join("x"));
            let found = ackee_import::presets::find(key, project.as_deref(), Some(&asset_root))
                .ok_or_else(|| {
                    let (all, _) =
                        ackee_import::presets::list(project.as_deref(), Some(&asset_root));
                    let keys: Vec<String> = all.into_iter().map(|p| p.key).collect();
                    format!("no import preset `{key}`; there are: {}", keys.join(", "))
                })?;
            found.preset.import_settings(&found.key)
        }
    };
    if let Some(scale) = parsed.value("--scale") {
        settings.scale = scale
            .parse()
            .ok()
            .filter(|s: &f32| s.is_finite() && *s > 0.0)
            .ok_or_else(|| format!("--scale needs a positive number, not `{scale}`"))?;
    }
    match parsed.value("--up") {
        None => {}
        Some("y" | "Y") => settings.up_axis = UpAxis::Y,
        Some("z" | "Z") => settings.up_axis = UpAxis::Z,
        Some(other) => return Err(format!("--up is y or z, not `{other}`")),
    }
    if parsed.has("--merge") {
        settings.merge_meshes = true;
    }
    if parsed.has("--regenerate-tangents") {
        settings.tangents = TangentImport::Regenerate;
    }
    Ok(settings)
}

/// `ackee import --batch <dir> --into <dir>`: every model under a folder, for a build
/// machine. The folders below the source keep their shape under `--into`, a file that fails
/// does not stop the rest, and the command exits non-zero when any did.
fn cmd_import_batch(parsed: &Parsed, dir: &Path) -> Result<(), String> {
    let into = PathBuf::from(
        parsed
            .value("--into")
            .ok_or("`ackee import --batch` needs --into <dir>")?,
    );
    let settings = import_settings(parsed, &into)?;
    let mut sources = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let entries = std::fs::read_dir(&folder)
            .map_err(|e| format!("cannot read `{}`: {e}", folder.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if ackee_import::is_importable(&path) {
                sources.push(path);
            }
        }
    }
    // Sorted, so two runs import in the same order and print the same report.
    sources.sort();
    let slashes = |path: &Path| path.display().to_string().replace('\\', "/");
    let mut results = Vec::new();
    let mut failed = 0;
    for source in &sources {
        let relative = source.strip_prefix(dir).unwrap_or(source);
        let target = into.join(relative.parent().unwrap_or(Path::new("")));
        let mut request = ackee_import::ImportRequest::new(source, target);
        request.asset_root = parsed.value("--asset-root").map(PathBuf::from);
        request.settings = settings.clone();
        request.overwrite = parsed.has("--overwrite");
        let result = match ackee_import::import(&request) {
            Ok(imported) => serde_json::json!({
                "source": slashes(source),
                "model": slashes(&imported.model_path),
                "copied": imported.copied,
                "warnings": imported.warnings,
            }),
            Err(error) => {
                failed += 1;
                serde_json::json!({ "source": slashes(source), "error": error.to_string() })
            }
        };
        results.push(result);
    }
    if parsed.has("--json") {
        let json = serde_json::to_string_pretty(&results).map_err(|e| e.to_string())?;
        println!("{json}");
    } else {
        for result in &results {
            match result.get("error") {
                Some(error) => println!("FAILED {}: {}", result["source"], error),
                None => println!("{} -> {}", result["source"], result["model"]),
            }
        }
        println!(
            "imported {} of {} model(s)",
            sources.len() - failed,
            sources.len()
        );
    }
    if failed > 0 {
        return Err(format!("{failed} model(s) failed to import"));
    }
    Ok(())
}

/// `ackee import --into` and `--reimport`: bring a model in from another tool.
fn cmd_import_into(parsed: &Parsed, file: &Path) -> Result<(), String> {
    use ackee_import::ImportRequest;
    let asset_root = parsed.value("--asset-root").map(PathBuf::from);
    let imported = if parsed.has("--reimport") {
        ackee_import::reimport_with_root(file, asset_root).map_err(|e| e.to_string())?
    } else {
        let into = PathBuf::from(parsed.value("--into").expect("checked by the caller"));
        let mut request = ImportRequest::new(file, &into);
        request.asset_root = asset_root;
        request.settings = import_settings(parsed, &into)?;
        request.name = parsed.value("--name").map(str::to_owned);
        request.overwrite = parsed.has("--overwrite");
        ackee_import::import(&request).map_err(|e| e.to_string())?
    };
    let root = project_root(&imported.model_path);
    let mut report = ImportReport::of(&imported.model_path, root.as_deref())?;
    report
        .warnings
        .splice(0..0, imported.warnings.iter().cloned());
    if parsed.has("--json") {
        let json = serde_json::to_string_pretty(&[&report]).map_err(|e| e.to_string())?;
        println!("{json}");
        return Ok(());
    }
    println!("{}", report.to_text());
    let how = if imported.copied { "copied" } else { "written" };
    println!(
        "{how} {} and {}",
        imported.model_path.display(),
        imported.settings_path.display()
    );
    Ok(())
}

/// The reports for what `ackee import` was pointed at: one model, or every model a character
/// names (its own, its levels of detail and the libraries whose clips it plays).
fn import_reports(file: &Path) -> Result<Vec<ImportReport>, String> {
    let root = project_root(file);
    if !file.to_string_lossy().ends_with(CHARACTER_SUFFIX) {
        return Ok(vec![ImportReport::of(file, root.as_deref())?]);
    }
    let character = CharacterAsset::load(file).map_err(|e| e.to_string())?;
    let asset_root = asset_root_for(file, root.as_deref());
    let mut reports = Vec::new();
    for model in character.models() {
        let path = match asset_root.join(model) {
            path if path.is_file() => path,
            // A character kept beside its models rather than under the game's asset root.
            _ => file.parent().unwrap_or(Path::new(".")).join(model),
        };
        let mut report = ImportReport::of(&path, root.as_deref())?;
        report.character = Some(file.display().to_string().replace('\\', "/"));
        reports.push(report);
    }
    Ok(reports)
}

/// The project a file belongs to: the nearest directory above it with an `ackee.toml`.
fn project_root(file: &Path) -> Option<PathBuf> {
    let mut dir = file.canonicalize().ok()?;
    dir.pop();
    loop {
        if dir.join("ackee.toml").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Where a character file's paths are relative to: the directory of the project's startup
/// scene, or the character's own directory outside a project.
fn asset_root_for(file: &Path, root: Option<&Path>) -> PathBuf {
    root.and_then(|root| Project::load(root).ok())
        .and_then(|project| project.scene_path())
        .and_then(|scene| scene.parent().map(Path::to_owned))
        .unwrap_or_else(|| file.parent().unwrap_or(Path::new(".")).to_owned())
}

fn cmd_bake(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--cpu", "--gpu", "--reflections", "--verify"],
        &["--scene"],
    )?;
    if parsed.has("--cpu") && parsed.has("--gpu") {
        return Err("`ackee bake` takes one of --cpu and --gpu".to_owned());
    }
    if parsed.has("--reflections") {
        return bake_reflections(&parsed);
    }
    if parsed.has("--verify") {
        return Err(
            "--verify is for --reflections: a light bake on the GPU is held to the \
                    CPU by `cargo test -p ackee_bake`"
                .to_owned(),
        );
    }
    let device = match parsed.has("--gpu") {
        true => ackee_bake::BakeDevice::Gpu,
        false => ackee_bake::BakeDevice::Cpu,
    };
    let dir = parsed.project_dir()?;
    let scene = match parsed.value("--scene") {
        Some(scene) => dir.join(scene),
        None => {
            let project = Project::load(&dir)?;
            project.scene_path().ok_or_else(|| {
                format!(
                    "`{}` has no [game] scene; pass --scene",
                    project.manifest_path().display()
                )
            })?
        }
    };
    let started = std::time::Instant::now();
    // A GPU asked for and not there is an error, not a quiet CPU bake: whoever typed --gpu
    // wants to know.
    let mut baker = ackee_bake::Baker::new(device)
        .map_err(|e| format!("{e}\n(leave out --gpu to bake on the CPU)"))?;
    let opened = started.elapsed();
    let baked = baker.bake_scene_file(&scene)?;
    if baked.is_empty() {
        return Err(format!(
            "`{}` has no light probe volumes; give an entity `light_probes`",
            scene.display()
        ));
    }
    for volume in &baked {
        let [x, y, z] = volume.data.counts;
        // A keyframed volume is baked once per hour of the day, so the hour is what tells two
        // lines of this list apart.
        let at = volume
            .hour
            .map(|hour| format!(" at {}", ackee_bake::format_hour(hour)))
            .unwrap_or_default();
        println!(
            "baked {}{at}: {x}x{y}x{z} probes -> {}",
            volume.name.as_deref().unwrap_or("light probes"),
            volume.path.display()
        );
    }
    let probes: usize = baked.iter().map(|volume| volume.data.probes.len()).sum();
    let traced = baker.traced().as_secs_f64();
    let opening = match baker.device() {
        ackee_bake::BakeDevice::Gpu => format!(
            ", {:.0} ms opening the GPU and building its shaders",
            opened.as_secs_f64() * 1000.0
        ),
        ackee_bake::BakeDevice::Cpu => String::new(),
    };
    println!(
        "baked {probes} probes on the {} in {:.0} ms: {:.0} ms tracing ({} probes/s){opening}",
        baker.description(),
        started.elapsed().as_secs_f64() * 1000.0,
        traced * 1000.0,
        ackee_bake::format_rate(probes as f64 / traced.max(1e-9)),
    );
    Ok(())
}

/// `ackee bake --reflections`: the scene's reflection probes that name a `captured` file,
/// drawn from their centres into cubes on the GPU (Phase 50f).
fn bake_reflections(parsed: &Parsed) -> Result<(), String> {
    let dir = parsed.project_dir()?;
    let scene = match parsed.value("--scene") {
        Some(scene) => dir.join(scene),
        None => {
            let project = Project::load(&dir)?;
            project.scene_path().ok_or_else(|| {
                format!(
                    "`{}` has no [game] scene; pass --scene",
                    project.manifest_path().display()
                )
            })?
        }
    };
    // The cubes are drawn by the renderer either way; --gpu prefilters them on the GPU's tool
    // jobs (Phase 57f) and --verify holds that to the CPU's.
    let device = match (parsed.has("--gpu"), parsed.has("--cpu")) {
        (true, _) => ackee_gpu_jobs::ToolDevice::Gpu,
        (_, true) => ackee_gpu_jobs::ToolDevice::Cpu,
        _ => ackee_gpu_jobs::ToolDevice::Auto,
    };
    let started = std::time::Instant::now();
    let captured = ackee_engine::reflection_capture::capture_scene_file_on(
        &scene,
        device,
        parsed.has("--verify"),
    )?;
    if captured.is_empty() {
        return Err(format!(
            "`{}` has no reflection probes that name a `captured` file",
            scene.display()
        ));
    }
    for probe in &captured {
        println!(
            "captured the probe at {} -> {}",
            probe.position,
            probe.path.display()
        );
    }
    println!(
        "captured {} reflection probes in {:.0} ms",
        captured.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn cmd_nav(args: &[String]) -> Result<(), String> {
    let Some((action, rest)) = args.split_first() else {
        return Err(format!(
            "`ackee nav` needs `bake` or `info`

{USAGE}"
        ));
    };
    let parsed = parse(rest, &["--gpu", "--cpu", "--verify"], &["--scene"])?;
    if parsed.has("--gpu") && parsed.has("--cpu") {
        return Err("--gpu and --cpu ask for different devices; pass one".into());
    }
    let device = match (parsed.has("--gpu"), parsed.has("--cpu")) {
        (true, _) => ackee_gpu_jobs::ToolDevice::Gpu,
        (_, true) => ackee_gpu_jobs::ToolDevice::Cpu,
        _ => ackee_gpu_jobs::ToolDevice::Auto,
    };
    let dir = parsed.project_dir()?;
    let scene = match parsed.value("--scene") {
        Some(scene) => dir.join(scene),
        None => {
            let project = Project::load(&dir)?;
            project.scene_path().ok_or_else(|| {
                format!(
                    "`{}` has no [game] scene; pass --scene",
                    project.manifest_path().display()
                )
            })?
        }
    };
    nav::cmd_nav(scene, action, device, parsed.has("--verify"))
}

/// `--gpu`, `--cpu` and `--verify` over the project's `[tools]` (Phase 57).
fn apply_tool_flags(parsed: &Parsed, project: &mut Project) -> Result<(), String> {
    if parsed.has("--gpu") && parsed.has("--cpu") {
        return Err("--gpu and --cpu ask for different devices; pass one".into());
    }
    if parsed.has("--gpu") {
        project.manifest.tools.device = ackee_project::ToolDeviceSetting::Gpu;
    }
    if parsed.has("--cpu") {
        project.manifest.tools.device = ackee_project::ToolDeviceSetting::Cpu;
    }
    if parsed.has("--verify") {
        project.manifest.tools.verify = true;
    }
    Ok(())
}

fn cmd_strings(args: &[String]) -> Result<(), String> {
    let (action, rest) = args
        .split_first()
        .ok_or("usage: ackee strings extract|export|import [project-dir]")?;
    match action.as_str() {
        "extract" => {}
        "export" => {
            let parsed = parse(rest, &[], &["--locale", "--format", "--out"])?;
            let project = Project::load(&parsed.project_dir()?)?;
            let locale = parsed
                .value("--locale")
                .ok_or("usage: ackee strings export --locale <tag> [--format po|xliff]")?;
            let format = strings::Exchange::parse(parsed.value("--format").unwrap_or("po"))?;
            let out = parsed.value("--out").map(PathBuf::from);
            let (path, untranslated) = strings::export(&project, locale, format, out)?;
            println!(
                "wrote {} ({untranslated} key{} to translate)",
                path.display(),
                if untranslated == 1 { "" } else { "s" }
            );
            return Ok(());
        }
        "import" => {
            let parsed = parse(rest, &[], &["--file"])?;
            let project = Project::load(&parsed.project_dir()?)?;
            let file = parsed
                .value("--file")
                .ok_or("usage: ackee strings import --file <translations.po|.xlf>")?;
            let (path, count) = strings::import(&project, Path::new(file))?;
            println!(
                "{count} translation{} into {}",
                if count == 1 { "" } else { "s" },
                path.display()
            );
            return Ok(());
        }
        _ => {
            return Err(format!(
                "`ackee strings {action}` is not a command; try extract, export or import"
            ));
        }
    }
    let parsed = parse(rest, &[], &[])?;
    let project = Project::load(&parsed.project_dir()?)?;
    let (path, added) = strings::extract(&project)?;
    match added.len() {
        0 => println!("{} has every key the project asks for", path.display()),
        n => println!(
            "added {n} key{} to {}: {}",
            if n == 1 { "" } else { "s" },
            path.display(),
            added.join(", ")
        ),
    }
    Ok(())
}

fn cmd_cook(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &[
            "--gpu",
            "--cpu",
            "--verify",
            "--full",
            "--small-textures",
            "--if-changed",
        ],
        &["--out"],
    )?;
    let mut project = Project::load(&parsed.project_dir()?)?;
    apply_tool_flags(&parsed, &mut project)?;
    if parsed.has("--full") {
        project.manifest.cook.incremental = false;
    }
    // `[cook] small_textures` for this cook (Phase 75a): BC4 and BC1 where they hold.
    if parsed.has("--small-textures") {
        project.manifest.cook.small_textures = true;
    }
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(package::pack_file_name(&project)),
    };
    if parsed.has("--if-changed") && package::pack_is_current(&project, &out) {
        println!(
            "{} is newer than every asset; nothing to cook",
            out.display()
        );
        return Ok(());
    }
    let started = std::time::Instant::now();
    let report = package::cook(&project, &out)?;
    println!("cooked {}", package::summary(&report, &out));
    let seconds = started.elapsed().as_secs_f64();
    if project.manifest.cook.incremental {
        let cache = report.cache;
        println!(
            "cache: {} cooked, {} from the cache{} in {seconds:.2} s",
            cache.misses,
            cache.hits,
            match cache.shared_hits {
                0 => String::new(),
                n => format!(" ({n} from the shared cache)"),
            }
        );
    } else {
        println!("cooked everything in {seconds:.2} s");
    }
    for warning in &report.warnings {
        println!("warning: {warning}");
    }
    Ok(())
}

fn cmd_package(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &[
            "--static",
            "--server",
            "--chunk",
            "--gpu",
            "--cpu",
            "--verify",
            "--steam",
            "--steam-preview",
            "--upload-symbols",
            "--simulator",
            "--mac-app-store",
        ],
        &[
            "--out",
            "--patch",
            "--build-id",
            "--target",
            "--server-exe",
            "--server-module",
            "--sign",
            "--entitlements",
            "--remote",
            "--notarize",
            "--installer-sign",
            "--provisioning-profile",
        ],
    )?;
    if parsed.value("--remote").is_some()
        && !matches!(parsed.value("--target"), Some("macos" | "ios"))
    {
        return Err("--remote is for --target macos or --target ios".into());
    }
    let mac_only = [
        "--sign",
        "--entitlements",
        "--notarize",
        "--installer-sign",
        "--provisioning-profile",
        "--mac-app-store",
    ];
    if parsed.value("--target") != Some("macos")
        && let Some(flag) = mac_only.iter().find(|flag| parsed.has(flag))
    {
        return Err(format!("{flag} is for --target macos"));
    }
    if parsed.value("--target") != Some("ios") && parsed.has("--simulator") {
        return Err("--simulator is for --target ios".into());
    }
    if let Some(target) = parsed.value("--target") {
        return package_for_target(&parsed, target);
    }
    if parsed.has("--steam-preview") && !parsed.has("--steam") {
        return Err("--steam-preview is for --steam".into());
    }
    if parsed.has("--static") && parsed.has("--server") {
        return Err(
            "--server ships the module as a library for the server to load; it can't be combined with --static"
                .into(),
        );
    }
    let mut project = Project::load(&parsed.project_dir()?)?;
    apply_tool_flags(&parsed, &mut project)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(&project.manifest.project.name),
    };
    let player = if parsed.has("--static") {
        // Built for the game, with deterministic physics when the project asks for it.
        package::Player::Static
    } else {
        let player = paths::player_executable()?;
        if project.manifest.physics.deterministic {
            require_deterministic_player(&player)?;
        }
        package::Player::Stock(player)
    };
    if parsed.has("--steam") && project.manifest.platform.steam_app_id.is_none() {
        return Err(
            "--steam needs the game's Steam app id: `[platform] steam_app_id` in ackee.toml".into(),
        );
    }
    // The symbol service is checked before the build, so a missing token fails in a second.
    let symbol_server = parsed
        .has("--upload-symbols")
        .then(|| symbol_server(&project))
        .transpose()?;
    let build_id = parsed
        .value("--build-id")
        .map_or_else(|| steampipe::new_build_id(&project), str::to_owned);
    let layering = package::Layering {
        chunk: parsed.has("--chunk"),
        patch: parsed.value("--patch").map(PathBuf::from),
        build_id: Some(build_id.clone()),
    };
    let packaged = package::package_layered(&project, &player, &out, &layering)?;
    println!("packaged {} (build {build_id})", packaged.dir.display());
    println!("  {}", package::summary(&packaged.report, &packaged.pack));
    for chunk in &packaged.chunks {
        println!("  chunk {}", chunk.display());
    }
    if let Some(patch) = &packaged.patch {
        println!(
            "  patch {}: {} files new or changed, {} removed; ship {} with this build's \
             executable and module over the old install",
            patch.pack.display(),
            patch.changed,
            patch.removed,
            patch.dir.display()
        );
    }
    println!("run it:  {}", packaged.executable.display());
    if let Some(icon) = &packaged.icon {
        println!("  with the icon {}", icon.display());
    }
    if let Some(symbols) = &packaged.symbols {
        println!(
            "  debug symbols kept in {} (not shipped; upload them for crash reports)",
            symbols.display()
        );
    }
    // Say which way the reflections will go, while there is still a chance to change it: a
    // game that quietly took the screen-space path on every player's machine is the failure
    // this line exists to prevent.
    if !packaged.dxc.is_empty() {
        println!("  with the D3D12 shader compiler (dxcompiler.dll, dxil.dll)");
    } else if cfg!(windows) && package::wants_reflections(&project) {
        println!(
            "note: no dxcompiler.dll/dxil.dll beside this `ackee`, so the game will not trace \
             rays on D3D12 and its reflections will use the screen-space path. \
             `scripts/fetch-dxc.ps1` puts them there."
        );
    }
    // The Agility SDK is optional equipment: worth a line when it travels, since it ships
    // Microsoft's runtime and licence with the game, and nothing when it does not.
    if !packaged.agility.is_empty() {
        println!(r"  with the Agility SDK's D3D12 runtime (D3D12\D3D12Core.dll)");
    }
    // DLSS is a choice the game makes at run time, and FSR stands in wherever it is missing, so
    // its absence is not worth a note; its presence is worth a line, since it ships NVIDIA's
    // files and their licence with the game.
    if !packaged.dlss.is_empty() {
        println!("  with DLSS ({})", package::dlss_summary(&packaged.dlss));
        if project.manifest.project.dlss_project_id.is_none() {
            println!(
                "note: `ackee.toml` has no `[project] dlss_project_id`, so this game gives \
                 NVIDIA's driver the id every such Ackee game shares. Give it its own:\n  \
                 dlss_project_id = \"{}\"",
                ackee_project::new_dlss_project_id()
            );
        }
        if !package::has_dlss_notices(&packaged.dlss) {
            println!(
                "note: no {} beside this `ackee`, so the game lacks the third-party notices \
                 NVIDIA's DLSS programming guide (section 4.2.3) asks its public documentation \
                 to include. Rerun `scripts/fetch-dlss.ps1` to extract them from the SDK.",
                package::DLSS_NOTICES
            );
        }
    }
    // Steam is the game's choice (`[platform] steam_app_id`): worth a line when its files
    // travel, and a note when the game asked for it and they could not.
    if !packaged.steam.is_empty() {
        println!("  with Steam ({})", package::steam_summary(&packaged.steam));
    } else if let Some(reason) = &packaged.steam_missing {
        println!(
            "note: `ackee.toml` names a Steam app id, but {reason}; the game is packaged without Steam and will run on the null backend"
        );
    }
    if parsed.has("--server") {
        let server = package::add_server(&project, &packaged, &paths::server_executable()?)?;
        println!("server:  {}", server.display());
    }
    // SteamPipe's scripts (Phase 69d), written after everything that goes into the depot.
    if parsed.has("--steam") {
        let scripts = steampipe::write_scripts(
            &project,
            &packaged.dir,
            &build_id,
            parsed.has("--steam-preview"),
        )?;
        println!(
            "steam:   {} (app {}, depot {}{}{})",
            scripts.app_script.display(),
            scripts.app_id,
            scripts.depot_id,
            scripts
                .branch
                .as_deref()
                .map_or_else(String::new, |b| format!(", set live on `{b}`")),
            if parsed.has("--steam-preview") {
                ", preview: nothing is uploaded"
            } else {
                ""
            }
        );
        println!(
            "  depot {} in {}",
            scripts.depot_script.display(),
            scripts.dir.display()
        );
        println!(
            "  upload: steamcmd +login <builder account> +run_app_build \"{}\" +quit",
            scripts.app_script.display()
        );
    }
    if let Some(server) = &symbol_server {
        let Some(dir) = &packaged.symbols else {
            return Err(
                "--upload-symbols: this build left no PDBs to upload (a release build with debug info keeps them)"
                    .into(),
            );
        };
        let pdbs: Vec<PathBuf> = ackee_engine::report::symbols::pdbs_in(dir)?
            .into_keys()
            .collect();
        let uploaded = ackee_engine::report::symbols::upload(server, &pdbs)?;
        for (file, id) in &uploaded.files {
            println!("  symbols {} ({id}) uploaded", file.display());
        }
    }
    if cfg!(debug_assertions) && matches!(player, package::Player::Stock(_)) {
        println!(
            "note: this is a debug build of the player; for shipping, build it with \
             `cargo build --release -p ackee_cli -p ackee_player` and package with that `ackee`"
        );
    }
    Ok(())
}

/// `ackee package --server --target linux` (Phase 88b): the dedicated server alone, for Linux
/// hosts and containers.
fn package_for_target(parsed: &Parsed, target: &str) -> Result<(), String> {
    if let Some(host) = parsed.value("--remote") {
        return package_remotely(parsed, target, host);
    }
    if target == "macos" {
        return package_for_macos(parsed);
    }
    if target == "ios" {
        return package_for_ios(parsed);
    }
    if target != "linux" {
        return Err(format!(
            "--target takes `linux`, `macos` or `ios` (the host's own packages need no --target), got `{target}`"
        ));
    }
    if !parsed.has("--server") {
        return Err("--target linux packages the dedicated server: add --server".into());
    }
    for flag in [
        "--static",
        "--steam",
        "--chunk",
        "--patch",
        "--upload-symbols",
    ] {
        if parsed.has(flag) || parsed.value(flag).is_some() {
            return Err(format!(
                "{flag} is for a game's own package, not --target linux"
            ));
        }
    }
    let mut project = Project::load(&parsed.project_dir()?)?;
    apply_tool_flags(parsed, &mut project)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => server_package::default_out(&project),
    };
    let build_id = parsed
        .value("--build-id")
        .map_or_else(|| steampipe::new_build_id(&project), str::to_owned);
    let built = server_package::package_linux_server(
        &project,
        &out,
        &server_package::LinuxInputs {
            server: parsed.value("--server-exe").map(PathBuf::from),
            module: parsed.value("--server-module").map(PathBuf::from),
            build_id: Some(build_id.clone()),
        },
    )?;
    println!(
        "packaged the Linux server {} (build {build_id})",
        built.dir.display()
    );
    println!("  server  {}", built.executable.display());
    if let Some(module) = &built.module {
        println!("  module  {}", module.display());
    }
    println!("  content {}", built.pack.display());
    println!(
        "  image   {}: docker build -t {}-server:{build_id} {}",
        built.dockerfile.display(),
        project.manifest.project.name,
        built.dir.display()
    );
    println!("  systemd {}", built.unit.display());
    println!("  agones  {}", built.fleet.display());
    if built.needs_alsa {
        println!(
            "note: this server links ALSA (built with audio devices), so its image installs \
             libasound2; a server built with `--no-default-features` needs none"
        );
    }
    Ok(())
}

/// Where `--upload-symbols` sends a build's PDBs: the project's `[crash] symbols_url`,
/// `symbols_org` and `symbols_project`, with the token in `SENTRY_AUTH_TOKEN` (never a file).
fn symbol_server(project: &Project) -> Result<ackee_engine::report::symbols::SymbolServer, String> {
    let crash = &project.manifest.crash;
    let (Some(url), Some(org), Some(name)) = (
        crash.symbols_url.clone(),
        crash.symbols_org.clone(),
        crash.symbols_project.clone(),
    ) else {
        return Err(
            "--upload-symbols needs `[crash] symbols_url`, `symbols_org` and `symbols_project` in ackee.toml"
                .into(),
        );
    };
    let token = std::env::var("SENTRY_AUTH_TOKEN")
        .ok()
        .filter(|t| !t.trim().is_empty())
        .ok_or("--upload-symbols needs the service's auth token in SENTRY_AUTH_TOKEN")?;
    Ok(ackee_engine::report::symbols::SymbolServer {
        url,
        org,
        project: name,
        token,
    })
}

/// `ackee token` (Phase 69c): a backend's connect-token key, and tokens signed with it.
fn cmd_token(args: &[String]) -> Result<(), String> {
    use ackee_engine::net::TokenKey;
    match args.first().map(String::as_str) {
        Some("new-key") => {
            let path = args
                .get(1)
                .ok_or("usage: ackee token new-key <file>")?;
            let path = Path::new(path);
            if path.exists() {
                return Err(format!(
                    "`{}` is there already; a key is never written over",
                    path.display()
                ));
            }
            let key = TokenKey::generate();
            key.write_file(path)?;
            println!("wrote {} (key id {:08x})", path.display(), key.id());
            Ok(())
        }
        Some("issue") => {
            let mut key = None;
            let mut subject = None;
            let mut audience = 0u64;
            let mut lifetime = 60u64;
            let mut it = args[1..].iter();
            while let Some(arg) = it.next() {
                let mut value = || it.next().ok_or_else(|| format!("{arg} needs a value"));
                match arg.as_str() {
                    "--key" => key = Some(TokenKey::read_file(Path::new(value()?))?),
                    "--subject" => {
                        subject = Some(
                            value()?
                                .parse::<u64>()
                                .map_err(|_| "--subject needs a number")?,
                        );
                    }
                    "--audience" => {
                        let text = value()?;
                        audience = u64::from_str_radix(text.trim_start_matches("0x"), 16)
                            .map_err(|_| format!("--audience expects hexadecimal, got `{text}`"))?;
                    }
                    "--lifetime" => {
                        lifetime = value()?
                            .parse()
                            .map_err(|_| "--lifetime needs seconds")?;
                    }
                    other => return Err(format!("unknown argument `{other}`")),
                }
            }
            let key = key.ok_or("ackee token issue needs --key <file>")?;
            let subject = subject.ok_or("ackee token issue needs --subject N")?;
            let lifetime = std::time::Duration::from_secs(lifetime);
            if lifetime > ackee_engine::net::auth::MAX_LIFETIME {
                return Err("--lifetime is at most a day; servers refuse longer tokens".into());
            }
            let token = key.issue(
                audience,
                subject,
                ackee_engine::net::auth::unix_seconds(),
                lifetime,
            );
            println!("{}", token.to_text());
            Ok(())
        }
        _ => Err("usage: ackee token new-key <file> | ackee token issue --key <file> --subject N [--audience HEX] [--lifetime SECONDS]".into()),
    }
}

/// `ackee test`: the project's own tests (Phase 44d).
fn cmd_test(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &[],
        &["--filter", "--jobs", "--one", "--save-dir", "--module"],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    // A child the parent started: one test, here, with the module the parent built.
    if let Some(name) = parsed.value("--one") {
        let save_dir = parsed
            .value("--save-dir")
            .map(PathBuf::from)
            .ok_or("--one needs --save-dir")?;
        let module = parsed.value("--module").map(PathBuf::from);
        test_runner::run_one(&project, module, name, &save_dir)?;
        return Ok(());
    }
    let jobs = match parsed.value("--jobs") {
        Some(jobs) => jobs
            .parse::<usize>()
            .ok()
            .filter(|&j| j > 0)
            .ok_or_else(|| format!("--jobs takes a positive number, not `{jobs}`"))?,
        None => std::thread::available_parallelism().map_or(2, |n| n.get().min(8)),
    };
    let outcomes = test_runner::run_all(&project, parsed.value("--filter"), jobs)?;
    if outcomes.is_empty() {
        println!("no tests");
        return Ok(());
    }
    let mut failed = 0;
    for outcome in &outcomes {
        match &outcome.result {
            Ok(result) => {
                println!("{}", result.summary());
                if !result.passed() {
                    failed += 1;
                }
            }
            Err(error) => {
                println!("ERROR {error}");
                failed += 1;
            }
        }
        if !outcome.result.as_ref().is_ok_and(|r| r.passed()) && !outcome.output.trim().is_empty() {
            for line in outcome
                .output
                .lines()
                .filter(|l| !l.starts_with("ACKEE_TEST "))
            {
                println!("    {line}");
            }
        }
    }
    println!("{} passed, {failed} failed", outcomes.len() - failed);
    match failed {
        0 => Ok(()),
        _ => Err(format!("{failed} test(s) failed")),
    }
}

/// Fails unless `player` was built with deterministic physics.
/// `ackee package --target macos|ios --remote <mac>` (Phase 100A6): the same package, built on
/// a Mac over SSH and brought back.
fn package_remotely(parsed: &Parsed, target: &str, host: &str) -> Result<(), String> {
    let project = Project::load(&parsed.project_dir()?)?;
    let target = match target {
        "macos" => remote_build::AppleTarget::Macos,
        _ => remote_build::AppleTarget::Ios {
            simulator: parsed.has("--simulator"),
        },
    };
    let name = project.manifest.project.name.clone();
    let suffix = match target {
        remote_build::AppleTarget::Macos => "macos",
        remote_build::AppleTarget::Ios { .. } => "ios",
    };
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(format!("{name}-{suffix}")),
    };
    let mut forward = Vec::new();
    for flag in remote_build::FORWARDED_SWITCHES {
        if parsed.has(flag) {
            forward.push(flag.to_owned());
        }
    }
    for flag in remote_build::FORWARDED_VALUES {
        if let Some(value) = parsed.value(flag) {
            forward.extend([flag.to_owned(), value.to_owned()]);
        }
    }
    let engine = paths::engine_root()?;
    let dir =
        paths::normalize(&project.dir).map_err(|e| format!("`{}`: {e}", project.dir.display()))?;
    remote_build::build(&remote_build::RemoteBuild {
        host: host.to_owned(),
        target,
        engine,
        project: dir,
        name,
        out,
        jobs: project.manifest.ios.remote_jobs,
        team: project.manifest.ios.team.clone(),
        forward,
    })
}

/// `ackee package --target macos` (Phase 100A3): the game built with its modules linked in,
/// packaged as on every desktop, and wrapped in a signed `.app`.
fn package_for_macos(parsed: &Parsed) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err(
            "--target macos builds on a Mac: Apple's linker and codesign run only there \
             (from another machine, build through a Mac over SSH with --remote <mac>)"
                .into(),
        );
    }
    for flag in [
        "--server",
        "--steam",
        "--steam-preview",
        "--patch",
        "--upload-symbols",
    ] {
        if parsed.has(flag) || parsed.value(flag).is_some() {
            return Err(format!("{flag} is not supported with --target macos yet"));
        }
    }
    // The Mac App Store (Phase 100A24) signs and checks a store build itself; notarization is
    // for one given out with a Developer ID, the default.
    let store = parsed.has("--mac-app-store");
    let notary_profile = parsed.value("--notarize");
    if store && notary_profile.is_some() {
        return Err(
            "a Mac App Store build is not notarized (the store signs what it ships): \
             --notarize is for a Developer ID build"
                .into(),
        );
    }
    if notary_profile.is_some() && parsed.value("--sign").is_none() {
        return Err("--notarize needs the app signed with your Developer ID: \
             --sign \"Developer ID Application: <name> (<team>)\""
            .into());
    }
    if !store
        && let Some(flag) = ["--installer-sign", "--provisioning-profile"]
            .iter()
            .find(|flag| parsed.has(flag))
    {
        return Err(format!(
            "{flag} is for a Mac App Store build (--mac-app-store)"
        ));
    }
    let mut project = Project::load(&parsed.project_dir()?)?;
    apply_tool_flags(parsed, &mut project)?;
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(format!(
            "{}-{}",
            project.manifest.project.name,
            if store { "mac-app-store" } else { "macos" }
        )),
    };
    // A store build's entitlements turn the App Sandbox on: the game's own file must, and
    // without one it gets the sandbox alone.
    let given_entitlements = parsed.value("--entitlements").map(PathBuf::from);
    if store && let Some(file) = &given_entitlements {
        let text = std::fs::read_to_string(file)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
        if !mac_app::sandboxed(&text) {
            return Err(format!(
                "{} does not turn on the App Sandbox ({} = true), which the Mac App Store \
                 requires",
                file.display(),
                mac_app::SANDBOX_ENTITLEMENT
            ));
        }
    }
    let build_id = parsed
        .value("--build-id")
        .map_or_else(|| steampipe::new_build_id(&project), str::to_owned);
    let staging = out.join(".package");
    let layering = package::Layering {
        chunk: parsed.has("--chunk"),
        patch: None,
        build_id: Some(build_id.clone()),
    };
    // Shipped builds link their modules in (Phase 6): nothing for library validation to refuse.
    let packaged =
        package::package_layered(&project, &package::Player::Static, &staging, &layering)?;
    let app = mac_app::wrap(&project, &packaged.dir, &packaged.executable, &out)?;
    let _ = std::fs::remove_dir_all(&staging);
    let entitlements = match (store, given_entitlements) {
        (true, None) => {
            let file = out.join("store.entitlements");
            std::fs::write(&file, mac_app::store_entitlements())
                .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
            Some(file)
        }
        (_, given) => given,
    };
    if store && let Some(profile) = parsed.value("--provisioning-profile") {
        mac_app::embed_profile(&app, Path::new(profile))?;
    }
    let signing = mac_app::Signing {
        identity: parsed.value("--sign").map(str::to_owned),
        entitlements,
    };
    mac_app::sign(&app, &signing)?;
    println!("packaged {} (build {build_id})", app.display());
    println!("  {}", package::summary(&packaged.report, &packaged.pack));
    match (&signing.identity, store, notary_profile) {
        (Some(identity), false, None) => println!(
            "  signed by {identity} for the hardened runtime; --notarize <keychain profile> \
             has Apple notarize it (see the book's macOS chapter)"
        ),
        (Some(identity), _, _) => println!("  signed by {identity}"),
        (None, _, _) => {
            println!("  signed ad hoc: it runs on this Mac; --sign <identity> to ship it")
        }
    }
    if store {
        let pkg = app.with_extension("pkg");
        let installer = parsed.value("--installer-sign");
        mac_app::productbuild(&app, installer, &pkg)?;
        println!(
            "  sandboxed for the Mac App Store; its installer is {}",
            pkg.display()
        );
        if installer.is_none() || signing.identity.is_none() {
            println!(
                "  note: the store takes it signed: --sign \"Apple Distribution: ...\" and \
                 --installer-sign \"3rd Party Mac Developer Installer: ...\" (unsigned, it \
                 installs on this Mac only)"
            );
        }
        if parsed.value("--provisioning-profile").is_none() {
            println!(
                "  note: the store needs the app's provisioning profile: \
                 --provisioning-profile <file>.provisionprofile"
            );
        }
    }
    if let Some(profile) = notary_profile {
        println!("  notarizing with Apple (this waits for Apple's answer)...");
        let id = mac_app::notarize(&app, profile)?;
        println!("  notarized (submission {id}), stapled, and Gatekeeper opens it");
    }
    let info = mac_app::BundleInfo::of(&project, "", None);
    if info.has_placeholder_id() {
        println!(
            "  note: the bundle id is {}; set `[macos] bundle_id` in ackee.toml before shipping",
            info.bundle_id
        );
    }
    println!("run it:  open \"{}\"", app.display());
    Ok(())
}

/// `ackee package --target ios` (Phase 100A5): the cooked game, the player for one SDK as a
/// static library, and the Xcode project around them.
fn package_for_ios(parsed: &Parsed) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err(
            "--target ios builds on a Mac: Xcode and Apple's linker run only there \
             (from another machine, build through a Mac over SSH with --remote <mac>)"
                .into(),
        );
    }
    for flag in [
        "--server",
        "--static",
        "--steam",
        "--steam-preview",
        "--patch",
        "--chunk",
        "--upload-symbols",
    ] {
        if parsed.has(flag) || parsed.value(flag).is_some() {
            return Err(format!("{flag} is not supported with --target ios"));
        }
    }
    let mut project = Project::load(&parsed.project_dir()?)?;
    apply_tool_flags(parsed, &mut project)?;
    if project.manifest.project.language == ackee_project::Language::Graph {
        return Err(
            "a graph game has no module to link into an iOS build yet; iOS loads no libraries \
             at run time"
                .into(),
        );
    }
    let app = ios_project::IosApp::of(&project)?;
    let name = project.manifest.project.name.clone();
    let out = match parsed.value("--out") {
        Some(out) => PathBuf::from(out),
        None => package::default_dist(&project).join(format!("{name}-ios")),
    };
    let build_id = parsed
        .value("--build-id")
        .map_or_else(|| steampipe::new_build_id(&project), str::to_owned);
    let sdk = if parsed.has("--simulator") {
        static_player::IosSdk::Simulator
    } else {
        static_player::IosSdk::Device
    };
    let cooked = write_ios_package(&project, app.clone(), sdk, &out, &build_id)?;

    let project_file = out.join(format!("{name}.xcodeproj"));
    println!("packaged {} (build {build_id})", project_file.display());
    println!("  {cooked}");
    println!(
        "  the player for {} is in lib/{}; package again {} for the other",
        sdk.rust_target(),
        sdk.xcode_name(),
        match sdk {
            static_player::IosSdk::Device => "with --simulator",
            static_player::IosSdk::Simulator => "without --simulator",
        }
    );
    if app.has_placeholder_id() {
        println!(
            "  note: the bundle id is {}; set `[ios] bundle_id` in ackee.toml before shipping",
            app.bundle_id
        );
    }
    if app.team.is_none() && sdk == static_player::IosSdk::Device {
        println!("  note: no [ios] team: Xcode asks for one the first time it builds for a device");
    }
    match sdk {
        static_player::IosSdk::Simulator => println!(
            "build it:  xcodebuild -project \"{}\" -target {name} -sdk iphonesimulator",
            project_file.display()
        ),
        static_player::IosSdk::Device => {
            println!("open it:   open \"{}\"", project_file.display())
        }
    }
    Ok(())
}

/// The cooked game, the player for `sdk` as a static library and the Xcode project around
/// them, written to `out`: `ackee package --target ios`, and the build `ackee run --device`
/// installs (Phase 100A8). Returns what the cook says it wrote.
pub(crate) fn write_ios_package(
    project: &Project,
    mut app: ios_project::IosApp,
    sdk: static_player::IosSdk,
    out: &std::path::Path,
    build_id: &str,
) -> Result<String, String> {
    let name = &project.manifest.project.name;
    // The game first: broken assets fail before the long build.
    let game = out.join("Game");
    let cooked = package::package_ios_game(project, &game, build_id)?;

    let (library, link) = static_player::build_ios(project, sdk, &app.minimum)?;
    let lib_dir = out.join("lib").join(sdk.xcode_name());
    std::fs::create_dir_all(&lib_dir)
        .map_err(|e| format!("cannot create `{}`: {e}", lib_dir.display()))?;
    std::fs::copy(&library, lib_dir.join(format!("lib{name}_player.a")))
        .map_err(|e| format!("cannot copy `{}`: {e}", library.display()))?;
    std::fs::write(lib_dir.join("link.txt"), link.join(" "))
        .map_err(|e| format!("cannot write link.txt: {e}"))?;
    // The other SDK's flags, from its last build, so building it later changes nothing here.
    let saved = |sdk: static_player::IosSdk| -> Vec<String> {
        std::fs::read_to_string(out.join("lib").join(sdk.xcode_name()).join("link.txt"))
            .map(|text| text.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default()
    };
    app.device_link = saved(static_player::IosSdk::Device);
    app.simulator_link = saved(static_player::IosSdk::Simulator);
    ios_project::write(project, &app, out)?;
    Ok(cooked)
}

/// `ackee run --device`: what a desktop run takes that a device run does too, `--frames`, and
/// the team that signs a device build.
fn run_on_device(args: &[String], device: Option<String>) -> Result<(), String> {
    // Everything after `--` is the game's: `-- --screenshot shot.png --play 300`.
    let (args, rest) = match args.iter().position(|arg| arg == "--") {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &[][..]),
    };
    let parsed = parse(
        args,
        &["--live"],
        &["--frames", "--team", "--pull", "--push"],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    let mut game_args = Vec::new();
    if let Some(frames) = parsed.value("--frames") {
        frames
            .parse::<u64>()
            .map_err(|_| format!("--frames takes a number of frames, not `{frames}`"))?;
        game_args.extend(["--frames".to_owned(), frames.to_owned()]);
    }
    game_args.extend(rest.iter().cloned());
    device_run::run(
        &project,
        &device_run::RunOptions {
            device: device.filter(|name| !name.is_empty()),
            team: parsed.value("--team").map(str::to_owned),
            game_args,
            pull: parsed.values("--pull"),
            live: parsed.has("--live"),
            push: parsed
                .values("--push")
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        },
    )
}

fn require_deterministic_player(player: &std::path::Path) -> Result<(), String> {
    let output = std::process::Command::new(player)
        .arg("--build-features")
        .output()
        .map_err(|e| format!("cannot run `{}`: {e}", player.display()))?;
    let features = String::from_utf8_lossy(&output.stdout);
    if features.split_whitespace().any(|f| f == "deterministic") {
        return Ok(());
    }
    Err(format!(
        "this project sets `[physics] deterministic = true`, but `{}` was built without \
         deterministic physics; build it with `cargo build --release -p ackee_player \
         --features deterministic`",
        player.display()
    ))
}

fn cmd_parity(args: &[String]) -> Result<(), String> {
    // `--device` alone, or `--device=<name or UDID>` (Phase 100A2): frames drawn on an iPhone,
    // an iPad or the Simulator against this machine's.
    let mut device = None;
    let args: Vec<String> = args
        .iter()
        .filter(|arg| match arg.strip_prefix("--device") {
            Some("") => {
                device = Some(None);
                false
            }
            Some(named) if named.starts_with('=') => {
                device = Some(Some(named[1..].to_owned()));
                false
            }
            _ => true,
        })
        .cloned()
        .collect();
    let parsed = parse(&args, &[], &["--samples", "--out", "--pipeline", "--team"])?;
    // `--pipeline deferred` (or `ACKEE_RENDER_PIPELINE`) runs every sample in that pipeline
    // (ADR 0069); its frames are compared C++ against Rust like forward's.
    let pipeline = parsed
        .value("--pipeline")
        .map(str::to_owned)
        .or_else(|| std::env::var(ackee_engine::render::deferred::PIPELINE_ENV).ok());
    if let Some(name) = &pipeline
        && ackee_engine::render::RenderPipeline::named(name).is_none()
    {
        return Err(format!(
            "--pipeline is `forward` or `deferred`, not `{name}`"
        ));
    }
    let options = parity::Options {
        samples: PathBuf::from(parsed.value("--samples").unwrap_or("samples")),
        out: PathBuf::from(parsed.value("--out").unwrap_or("target/parity")),
        only: parsed.positional.clone(),
        pipeline,
        device: device.map(|device| parity::DeviceParity {
            device: device.filter(|name| !name.is_empty()),
            team: parsed.value("--team").map(str::to_owned),
        }),
    };
    for line in parity::run(&options)? {
        println!("{line}");
    }
    println!("parity: all samples match");
    Ok(())
}

fn cmd_edit(args: &[String]) -> Result<(), String> {
    let parsed = parse(
        args,
        &["--mute", "--mcp", "--live-link", "--store"],
        &[
            "--scene",
            "--screenshot",
            "--size",
            "--select",
            "--play",
            "--frames",
            "--graph",
            "--allow",
            "--device",
        ],
    )?;
    let project = Project::load(&parsed.project_dir()?)?;
    // A project an editor already has open is brought forward, as the launcher does, rather
    // than opened a second time. A screenshot is a tool's run and opens no window.
    if parsed.value("--screenshot").is_none()
        && ackee_launcher_core::editor_lock::editor_is_open(&project.dir)
    {
        ackee_launcher_core::editor_lock::request_focus(&project.dir)?;
        println!(
            "{} is already open in an editor: brought that window forward",
            project.dir.display()
        );
        return Ok(());
    }
    write_launch_configurations(&project);
    // A screenshot is a tool's run, not the developer opening the project.
    if parsed.value("--screenshot").is_none() {
        registry::record(&project.dir);
    }
    let module = builder::build(&project)?;

    let editor = paths::sibling_executable("ackee_editor")?;
    let mut command = std::process::Command::new(&editor);
    command.arg("--project").arg(&project.dir);
    if let Some(module) = &module {
        println!("built {}", module.display());
        command.arg("--module").arg(module);
    }
    for option in [
        "--scene",
        "--screenshot",
        "--size",
        "--select",
        "--play",
        "--frames",
        "--graph",
        "--allow",
        "--device",
    ] {
        if let Some(value) = parsed.value(option) {
            command.args([option, value]);
        }
    }
    if parsed.has("--mcp") {
        // Checked here so a bad list is refused before the window opens.
        if let Some(list) = parsed.value("--allow") {
            mcp::parse_allow(list)?;
        }
        command.arg("--mcp");
    }
    if parsed.has("--live-link") {
        command.arg("--live-link");
    }
    if parsed.has("--store") {
        command.arg("--store");
    }
    if parsed.has("--mute") {
        command.arg("--mute");
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start {}: {e}", editor.display()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("editor exited with {status}"))
    }
}
