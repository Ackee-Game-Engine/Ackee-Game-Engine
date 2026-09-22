//! `ackee new` / `ackee build` end to end.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/ackee-test-scratch/cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ackee(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(args)
        .current_dir(cwd)
        // Share one target dir across generated Rust projects to avoid recompiling the SDK.
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .output()
        .expect("ackee runs")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn render_needs_somewhere_to_put_the_frames() {
    let dir = scratch("render_args");
    // The one argument `ackee render` cannot guess: a capture that wrote its frames somewhere
    // chosen for you would be a capture nobody could find.
    let output = ackee(&["render"], &dir);
    assert!(!output.status.success());
    assert!(
        text(&output).contains("--out"),
        "and it says so: {}",
        text(&output)
    );
    // It is in the usage text, where someone looking for it would look.
    let usage = ackee(&["--help"], &dir);
    assert!(usage.status.success());
    let usage = text(&usage);
    assert!(usage.contains("ackee render"), "{usage}");
    assert!(usage.contains("--samples"), "{usage}");
}

#[test]
fn rejects_invalid_names_and_languages() {
    let dir = scratch("invalid");
    let out = ackee(&["new", "my-game", "--lang", "rust"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("letters, digits"), "{}", text(&out));
    let out = ackee(&["new", "game", "--lang", "cobol"], &dir);
    assert!(!out.status.success() && text(&out).contains("unknown language"));
}

#[test]
fn build_rejects_rust_edition_2021_before_compiling() {
    let dir = scratch("edition");
    let out = ackee(&["new", "old_edition", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = dir.join("old_edition/Cargo.toml");
    let cargo_toml = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("edition = \"2024\"", "edition = \"2021\"");
    std::fs::write(&manifest, cargo_toml).unwrap();

    let out = ackee(&["build", "old_edition"], &dir);
    assert!(!out.status.success(), "edition 2021 must be rejected");
    let message = text(&out);
    assert!(message.contains("uses Rust edition 2021"), "{message}");
    assert!(
        message.contains("require edition 2024 or newer"),
        "{message}"
    );
    assert!(
        !message.contains("Compiling"),
        "rejected before compiling anything:\n{message}"
    );
}

#[test]
fn new_rust_project_builds_a_module() {
    let dir = scratch("rust");
    let out = ackee(&["new", "hello_rust", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    for file in [
        "ackee.toml",
        "Cargo.toml",
        "src/lib.rs",
        ".gitignore",
        ".mcp.json",
    ] {
        assert!(
            dir.join("hello_rust").join(file).is_file(),
            "missing {file}"
        );
    }
    let out = ackee(&["build", "hello_rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let built = stdout
        .lines()
        .find_map(|l| l.strip_prefix("built "))
        .expect("prints the module path");
    assert!(Path::new(built.trim()).is_file(), "{built}");
    assert!(built.contains("hello_rust"));
}

#[test]
fn new_graph_project_checks_packages_and_runs_its_graphs() {
    let dir = scratch("graph");
    let out = ackee(&["new", "hello_graph", "--lang", "graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("hello_graph");
    for file in [
        "ackee.toml",
        "graphs/Rotator.graph.ron",
        ".gitignore",
        ".mcp.json",
    ] {
        assert!(project.join(file).is_file(), "missing {file}");
    }

    // Building a graph project compiles its graphs.
    let out = ackee(&["build", "hello_graph"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("checked 1 graph module"),
        "{}",
        text(&out)
    );
    let graph = project.join("graphs/Rotator.graph.ron");
    let good = std::fs::read_to_string(&graph).unwrap();
    std::fs::write(
        &graph,
        good.replace("to: (4, \"rotation\")", "to: (4, \"nope\")"),
    )
    .unwrap();
    let out = ackee(&["build", "hello_graph"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("Rotator.graph.ron") && text(&out).contains("nope"),
        "{}",
        text(&out)
    );
    std::fs::write(&graph, good).unwrap();

    // A scene-based graph game packages without a module library.
    std::fs::write(
        project.join("level.ron"),
        "(entities: [(name: Some(\"Spinner\"), components: [(type: \"Rotator\")])])",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "{manifest}
[game]
scene = \"level.ron\"
"
        ),
    )
    .unwrap();
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["package", "hello_graph", "--out", "dist"])
            .args(extra)
            .current_dir(&dir)
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap()
    };
    let out = package(&["--static"]);
    assert!(!out.status.success());
    assert!(text(&out).contains("without --static"), "{}", text(&out));
    let out = package(&[]);
    assert!(out.status.success(), "{}", text(&out));
    let dist = dir.join("dist");
    assert!(dist.join("graphs/hello_graph/Rotator.graph.ron").is_file());
    let config = std::fs::read_to_string(dist.join("game.toml")).unwrap();
    assert!(config.contains("modules = []"), "{config}");

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    let exe = dist.join(format!("hello_graph{}", std::env::consts::EXE_SUFFIX));
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "5", "--save-dir"])
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(
        text(&run).contains("loaded hello_graph (Graph") && text(&run).contains("Rotator started"),
        "{}",
        text(&run)
    );
}

#[test]
fn new_cpp_project_builds_a_module() {
    if Command::new("cmake").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
            "cmake is required"
        );
        eprintln!("skipping: cmake not found");
        return;
    }
    let dir = scratch("cpp");
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(dir.join("hello_cpp/CMakeLists.txt").is_file());
    assert!(dir.join("hello_cpp/.mcp.json").is_file());
    let out = ackee(&["build", "hello_cpp"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let module = dir
        .join("hello_cpp/build/bin")
        .join(format!("hello_cpp{}", std::env::consts::DLL_SUFFIX));
    assert!(module.is_file(), "missing {}", module.display());

    // Creating over an existing project is refused.
    let out = ackee(&["new", "hello_cpp"], &dir);
    assert!(!out.status.success() && text(&out).contains("already exists"));
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The module paths `ackee build` printed, in the order it built them.
fn built_modules(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("built "))
        .map(|path| path.trim().to_owned())
        .collect()
}

/// The OrchestrateLang compiler, if it is installed (`ACKEE_ORCHESTRATE` or the `PATH`).
fn orchestrate_compiler() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ACKEE_ORCHESTRATE") {
        return Some(PathBuf::from(path));
    }
    let name = format!("orchestrate{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}

#[test]
fn orchestrate_projects_and_layers_build_into_modules() {
    if orchestrate_compiler().is_none() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ORCHESTRATE").is_none(),
            "the OrchestrateLang compiler is required"
        );
        eprintln!("skipping: the OrchestrateLang compiler `orchestrate` was not found");
        return;
    }
    let dir = scratch("orchestrate");

    // A project written in OrchestrateLang: its program is the project's module.
    let out = ackee(&["new", "hello_orch", "--lang", "orchestrate"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("hello_orch");
    for file in ["ackee.toml", "scripts/main.orch", ".gitignore"] {
        assert!(project.join(file).is_file(), "missing {file}");
    }
    let out = ackee(&["build", "hello_orch"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let built = built_modules(&out);
    assert_eq!(built.len(), 1, "{}", text(&out));
    assert!(
        Path::new(&built[0]).is_file() && built[0].contains("hello_orch"),
        "{built:?}"
    );
    // The entry is merged with the engine prelude beside it, and both are generated files.
    assert!(project.join("scripts/.main.ackee.orch").is_file());
    let merged = std::fs::read_to_string(project.join("scripts/.main.ackee.orch")).unwrap();
    assert!(merged.contains("host engine {"), "the prelude is appended");
    assert!(
        merged.starts_with("// hello_orch:"),
        "the program comes first, so its line numbers don't move"
    );

    // A layer on a Rust project: a second module, `<project>_orch`.
    let out = ackee(&["new", "hosted", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let hosted = dir.join("hosted");
    let manifest = std::fs::read_to_string(hosted.join("ackee.toml")).unwrap();
    std::fs::write(
        hosted.join("ackee.toml"),
        format!("{manifest}\n[orchestrate]\nentry = \"scripts/main.orch\"\n"),
    )
    .unwrap();
    std::fs::create_dir_all(hosted.join("scripts")).unwrap();
    std::fs::write(
        hosted.join("scripts/main.orch"),
        "on_tick(dt: float) {\n    engine.set_global(\"ticks\", engine.global(\"ticks\") + 1.0)\n}\n\norchestrator main() {}\n",
    )
    .unwrap();
    let out = ackee(&["build", "hosted"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let layered = built_modules(&out);
    assert_eq!(layered.len(), 2, "the module and its layer: {}", text(&out));
    assert!(layered[1].contains("hosted_orch"), "{layered:?}");
    assert!(Path::new(&layered[1]).is_file(), "{layered:?}");

    // OrchestrateLang modules can't be linked into a player yet.
    let out = ackee(&["package", "hosted", "--static"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("can't be linked into a player"),
        "{}",
        text(&out)
    );

    // The program runs, and survives a hot reload: the component is destroyed and recreated,
    // and its program starts again on the next tick (the old library stays loaded).
    let mut app = ackee_engine::App::new();
    let module = app.load_module(&built[0]).expect("the module loads");
    let entity = app.world_mut().spawn();
    app.world_mut()
        .resource_scope::<ackee_engine::script_host::ScriptHost, _>(|world, host| {
            host.add_script(world, entity, "hello_orch.Orchestrator")
                .expect("the Orchestrator is a component of the module");
            for _ in 0..3 {
                host.update(world, 1.0 / 60.0);
            }
            let report = host
                .reload_module(world, module)
                .expect("the module reloads");
            assert_eq!(report.instances_migrated, 1, "the Orchestrator comes back");
            for _ in 0..3 {
                host.update(world, 1.0 / 60.0);
            }
        });
}

/// Builds a Rust module named `name` whose source is `source` (a project with the engine's
/// development profile) and returns the library, for the benchmarks that need native
/// components to compare against.
fn native_probe_module_named(name: &str, source: &str) -> String {
    let dir = scratch(&format!("native-probe-{name}"));
    let out = ackee(&["new", name, "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join(name);
    std::fs::write(project.join("src/lib.rs"), source).unwrap();
    // The engine's development profile, as the in-workspace samples and OrchestrateLang
    // modules get, so this compares with the layers benchmark.
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        format!("{manifest}\n[profile.dev]\nopt-level = 1\n\n[profile.dev.package.\"*\"]\nopt-level = 3\n"),
    )
    .unwrap();
    let out = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(out.status.success(), "{}", text(&out));
    let modules = built_modules(&out);
    assert_eq!(modules.len(), 1, "{}", text(&out));
    modules.into_iter().next().unwrap()
}

fn native_probe_module(source: &str) -> String {
    native_probe_module_named("dispatch_probe", source)
}

/// A module of `count` empty components, for measuring what a registered type costs a frame
/// when nothing instantiates it.
fn many_types_source(name: &str, count: usize) -> String {
    let mut source = String::from("use ackee::prelude::*;\n\n");
    for i in 0..count {
        source.push_str(&format!(
            "#[derive(Component, Debug, Default)]\n\
             pub struct T{i};\n\
             impl Behaviour for T{i} {{\n\
             \x20   fn on_tick(&mut self, _ctx: &mut Context<'_>, _dt: f32) {{}}\n\
             }}\n\n"
        ));
    }
    let list = (0..count)
        .map(|i| format!("T{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    source.push_str(&format!("ackee::module!(\"{name}\", [{list}]);\n"));
    source
}

/// What a script type costs every frame while nothing instantiates it.
///
/// `dispatch` walks every registered type on every frame, so this is the part of the host's
/// per-frame cost that grows with the size of a project rather than with what is on screen.
/// Both worlds tick exactly one instance; the only difference is how many other types the
/// project has defined.
/// `cargo test -p ackee_cli --release --test cli benchmark_dispatch_unused_types -- --ignored --nocapture`
#[test]
#[ignore = "benchmark; run with --release --ignored --nocapture"]
fn benchmark_dispatch_unused_types() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    const WARMUP: usize = 2_000;
    const FRAMES: usize = 100_000;
    const SAMPLES: usize = 5;
    const MANY: usize = 64;

    let cases = [
        ("1 type, 1 instance", "probe_one", 1usize),
        ("64 types, 1 instance", "probe_many", MANY),
    ];
    let mut medians = Vec::new();
    for (name, module, count) in cases {
        let library = native_probe_module_named(module, &many_types_source(module, count));
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, &library).unwrap();
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(&mut world, entity, &format!("{module}.T0"))
            .unwrap();
        for _ in 0..WARMUP {
            host.update(&mut world, 1.0 / 60.0);
        }
        let mut samples: Vec<Duration> = Vec::new();
        for _ in 0..SAMPLES {
            let start = Instant::now();
            for _ in 0..FRAMES {
                host.update(&mut world, 1.0 / 60.0);
            }
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        let median = samples[SAMPLES / 2].as_secs_f64() * 1e9 / FRAMES as f64;
        eprintln!("BENCH dispatch {name}: median {median:.1} ns/frame");
        medians.push(median);
    }
    let extra = medians[1] - medians[0];
    eprintln!(
        "BENCH   {} unused registered types: {extra:+.1} ns/frame ({:.2} ns each)",
        MANY - 1,
        extra / (MANY - 1) as f64
    );
}

/// Where a native tick's time goes: the host's update with nothing to run, an empty instance,
/// then one engine call at a time. The differences are what the layers benchmark's C++ and
/// Rust columns are made of, and what every language pays per call.
/// `cargo test -p ackee_cli --release --test cli benchmark_native_dispatch_breakdown -- --ignored --nocapture`
#[test]
#[ignore = "benchmark; run with --release --ignored --nocapture"]
fn benchmark_native_dispatch_breakdown() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    const WARMUP: usize = 2_000;
    const FRAMES: usize = 100_000;
    const SAMPLES: usize = 5;
    const PROBES: &str = r#"
use ackee::prelude::*;

#[derive(Component, Debug, Default)]
pub struct Empty;
impl Behaviour for Empty {}

#[derive(Component, Debug, Default)]
pub struct Elapsed;
impl Behaviour for Elapsed {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        std::hint::black_box(ctx.elapsed());
    }
}

/// The cheapest engine call there is: it crosses the ABI and reads one field of the host,
/// touching no world and no entity. What it costs over `Empty` is the crossing itself.
#[derive(Component, Debug, Default)]
pub struct WorldId;
impl Behaviour for WorldId {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        std::hint::black_box(ctx.world_id());
    }
}

/// A call that crosses, reaches the world and finds one entity, but touches no component.
#[derive(Component, Debug, Default)]
pub struct IsAlive;
impl Behaviour for IsAlive {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        let me = ctx.entity();
        std::hint::black_box(ctx.is_alive(me));
    }
}

#[derive(Component, Debug, Default)]
pub struct ReadTransform;
impl Behaviour for ReadTransform {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        std::hint::black_box(ctx.transform());
    }
}

/// `rotate_y` on its own, touching no engine: `Quat::from_rotation_y` is a `sin` and a
/// `cos`, so the arithmetic has to be priced before any of it is blamed on the engine.
#[derive(Component, Debug, Default)]
pub struct RotateMath;
impl Behaviour for RotateMath {
    fn on_tick(&mut self, _ctx: &mut Context<'_>, dt: f32) {
        let mut transform = std::hint::black_box(Transform::default());
        transform.rotate_y(std::hint::black_box(dt));
        std::hint::black_box(transform);
    }
}

/// The write on its own: `transform_mut` reads before it writes, so the difference between
/// this and `ReadTransform` is what a write costs that a read does not.
#[derive(Component, Debug, Default)]
pub struct WriteOnly;
impl Behaviour for WriteOnly {
    fn on_tick(&mut self, ctx: &mut Context<'_>, _dt: f32) {
        ctx.set_transform(&Transform::default());
    }
}

#[derive(Component, Debug, Default)]
pub struct WriteTransform;
impl Behaviour for WriteTransform {
    fn on_tick(&mut self, ctx: &mut Context<'_>, dt: f32) {
        ctx.transform_mut().rotate_y(dt);
    }
}

ackee::module!(
    "dispatch_probe",
    [Empty, Elapsed, WorldId, IsAlive, RotateMath, ReadTransform, WriteOnly, WriteTransform]
);
"#;

    let modules = [native_probe_module(PROBES)];

    struct Case {
        name: &'static str,
        world: World,
        host: ScriptHost,
        samples: Vec<Duration>,
    }
    let mut cases: Vec<Case> = Vec::new();
    // Nothing loaded at all: what `update` costs before any type is registered. The
    // difference to "no instances" is what the probe module's types cost per frame while
    // none of them is instantiated, which is the part that grows with a project's size.
    {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        for _ in 0..WARMUP {
            host.update(&mut world, 1.0 / 60.0);
        }
        cases.push(Case {
            name: "no module loaded",
            world,
            host,
            samples: Vec::new(),
        });
    }
    for (name, component, instances) in [
        ("no instances", "Empty", 0),
        ("one empty tick", "Empty", 1),
        ("two empty ticks", "Empty", 2),
        ("world_id() -- the crossing", "WorldId", 1),
        ("is_alive() -- crossing + entity", "IsAlive", 1),
        ("elapsed()", "Elapsed", 1),
        ("rotate_y() math only", "RotateMath", 1),
        ("transform()", "ReadTransform", 1),
        ("set_transform()", "WriteOnly", 1),
        ("transform_mut().rotate_y()", "WriteTransform", 1),
    ] {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, &modules[0]).unwrap();
        for _ in 0..instances {
            let entity = world.spawn_bundle(Transform::default());
            host.add_script(&mut world, entity, &format!("dispatch_probe.{component}"))
                .unwrap();
        }
        for _ in 0..WARMUP {
            host.update(&mut world, 1.0 / 60.0);
        }
        cases.push(Case {
            name,
            world,
            host,
            samples: Vec::with_capacity(SAMPLES),
        });
    }

    for _ in 0..SAMPLES {
        for case in &mut cases {
            let started = Instant::now();
            for _ in 0..FRAMES {
                case.host.update(&mut case.world, 1.0 / 60.0);
            }
            case.samples.push(started.elapsed());
        }
    }

    eprintln!("BENCH {FRAMES} frames per sample, {SAMPLES} samples round robin, {WARMUP} warmup");
    let mut medians = Vec::new();
    for case in &mut cases {
        case.samples.sort_unstable();
        let per_frame = |d: Duration| d.as_nanos() as f64 / FRAMES as f64;
        eprintln!(
            "BENCH native {}: best {:.1} ns/frame, median {:.1}, worst {:.1}",
            case.name,
            per_frame(case.samples[0]),
            per_frame(case.samples[SAMPLES / 2]),
            per_frame(case.samples[SAMPLES - 1]),
        );
        medians.push(per_frame(case.samples[SAMPLES / 2]));
    }
    // By name, not by position, so adding a case cannot silently re-point a difference.
    let at = |name: &str| {
        let index = cases
            .iter()
            .position(|case| case.name == name)
            .unwrap_or_else(|| panic!("no case named {name}"));
        medians[index]
    };
    let empty = at("one empty tick");
    eprintln!("BENCH breakdown (medians):");
    eprintln!(
        "BENCH   update with no module loaded: {:.1} ns",
        at("no module loaded")
    );
    let types = PROBES.matches("impl Behaviour for").count() as f64;
    eprintln!(
        "BENCH   {types:.0} registered types, none instantiated: {:+.1} ns ({:.2} ns each)",
        at("no instances") - at("no module loaded"),
        (at("no instances") - at("no module loaded")) / types
    );
    eprintln!(
        "BENCH   one empty instance: {:+.1} ns",
        empty - at("no instances")
    );
    eprintln!(
        "BENCH   a second empty instance: {:+.1} ns",
        at("two empty ticks") - empty
    );
    // What each engine call costs over ticking the same instance with an empty body. The
    // first is the cheapest call there is, so it prices the crossing on its own: the C ABI
    // hop, the unwind guard and the host's checks, with no world and no entity touched.
    for name in [
        "world_id() -- the crossing",
        "is_alive() -- crossing + entity",
        "elapsed()",
        "rotate_y() math only",
        "transform()",
        "set_transform()",
        "transform_mut().rotate_y()",
    ] {
        eprintln!("BENCH   {name}: {:+.1} ns", at(name) - empty);
    }
    // What the guard costs beyond the parts it is made of: a read, a write and the
    // arithmetic in between.
    eprintln!(
        "BENCH   transform_mut() over its own read + write + math: {:+.1} ns",
        at("transform_mut().rotate_y()")
            - at("transform()")
            - (at("set_transform()") - empty)
            - (at("rotate_y() math only") - empty)
    );
}

/// Ticks one empty Rust component for `ACKEE_PROFILE_SECONDS` (default 20) so a sampling
/// profiler can be attached: `/usr/bin/sample <pid> 10` on macOS, `perf record -p` on Linux.
/// `cargo test -p ackee_cli --release --test cli profile_native_empty_tick -- --ignored --nocapture`
#[test]
#[ignore = "profiling aid; run with --release --ignored --nocapture and attach a profiler"]
fn profile_native_empty_tick() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    let seconds: u64 = std::env::var("ACKEE_PROFILE_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let dir = scratch("native-profile");
    let out = ackee(&["new", "empty_probe", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("empty_probe");
    std::fs::write(
        project.join("src/lib.rs"),
        "use ackee::prelude::*;\n\n#[derive(Component, Debug, Default)]\npub struct Empty;\n\
         impl Behaviour for Empty {}\n\nackee::module!(\"empty_probe\", [Empty]);\n",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("Cargo.toml")).unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        format!("{manifest}\n[profile.dev]\nopt-level = 1\n\n[profile.dev.package.\"*\"]\nopt-level = 3\n"),
    )
    .unwrap();
    let out = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(out.status.success(), "{}", text(&out));
    let modules = built_modules(&out);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &modules[0]).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "empty_probe.Empty")
        .unwrap();

    eprintln!(
        "PROFILE pid {} ticking an empty Rust component for {seconds}s -- attach now",
        std::process::id()
    );
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut updates = 0u64;
    while Instant::now() < deadline {
        for _ in 0..1000 {
            host.update(&mut world, 1.0 / 60.0);
        }
        updates += 1000;
    }
    eprintln!("PROFILE {updates} updates");
    host.unload_all(&mut world);
}

/// `ackee build` hands the compiler the engine's SDK crates as dependencies of the generated
/// crate, so a Rust foreign module can call the engine directly (OrchestrateLang 0.7's
/// `--dependency`), not only through the prelude's `host engine` functions.
#[test]
fn foreign_rust_modules_can_use_the_engines_sdk() {
    use ackee_engine::prelude::{ScriptHost, Transform, World};

    if orchestrate_compiler().is_none() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ORCHESTRATE").is_none(),
            "the OrchestrateLang compiler is required"
        );
        eprintln!("skipping: the OrchestrateLang compiler `orchestrate` was not found");
        return;
    }
    let dir = scratch("orch-foreign-sdk");
    let project = dir.join("sdk_probe");
    std::fs::create_dir_all(project.join("scripts/probe")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        "[project]\nname = \"sdk_probe\"\nlanguage = \"orchestrate\"\n\n[demo]\ncomponents = [\"Orchestrator\"]\n",
    )
    .unwrap();
    std::fs::write(
        project.join("scripts/main.orch"),
        "use module probe: \"./probe\"\n\n\
         on_tick(dt: float) {\n    \
             let me = engine.self_entity()\n    \
             let transform = engine.transform(me)\n    \
             transform.position.x = probe.stamp(dt)\n    \
             engine.set_transform(me, transform)\n\
         }\n",
    )
    .unwrap();
    std::fs::write(
        project.join("scripts/probe/module.orch"),
        "load_foreign \"rust\" \"./probe.rs\"\n",
    )
    .unwrap();
    std::fs::write(
        project.join("scripts/probe/probe.orch_ffi"),
        "stamp(dt: float) -> float\n",
    )
    .unwrap();
    std::fs::write(
        project.join("scripts/probe/probe.rs"),
        "//! Foreign Rust with the SDK: the engine's clock through `ackee_orchestrate::engine`,\n\
         //! and `ackee`'s math types.\n\
         pub fn stamp(dt: f64) -> f64 {\n    \
             let step = ackee::Vec3::new(dt as f32, 0.0, 0.0);\n    \
             1000.0 + ackee_orchestrate::engine::elapsed() + f64::from(step.x)\n\
         }\n",
    )
    .unwrap();
    let out = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(out.status.success(), "{}", text(&out));
    let modules = built_modules(&out);
    assert_eq!(modules.len(), 1, "{}", text(&out));
    let manifest =
        std::fs::read_to_string(project.join(".ackee/orchestrate/sdk_probe/scripts/Cargo.toml"))
            .unwrap();
    assert!(
        manifest.contains("\nackee = ") && manifest.contains("\nackee_orchestrate = "),
        "{manifest}"
    );

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &modules[0]).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "sdk_probe.Orchestrator")
        .unwrap();
    for _ in 0..3 {
        host.update(&mut world, 1.0 / 60.0);
    }
    let x = world.get::<Transform>(entity).unwrap().translation.x;
    // 1000 + three frames of elapsed time + one frame's dt, read from inside foreign Rust.
    assert!((1000.05..1000.1).contains(&x), "x = {x}");
}

/// The generated crate is a pure function of the program (OrchestrateLang 0.6.1), which is
/// what lets Cargo skip an unchanged rebuild: building twice yields the same bytes.
#[test]
fn an_unchanged_program_regenerates_byte_for_byte() {
    if orchestrate_compiler().is_none() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ORCHESTRATE").is_none(),
            "the OrchestrateLang compiler is required"
        );
        eprintln!("skipping: the OrchestrateLang compiler `orchestrate` was not found");
        return;
    }
    // A copy of the sample: other tests build `samples/spinner_orch` itself, and two builds of
    // one project at once would race on its generated crate.
    let dir = scratch("orch-regen");
    let project = dir.join("spinner_orch");
    for file in [
        "ackee.toml",
        "scripts/main.orch",
        "scripts/spin_math/module.orch",
        "scripts/spin_math/spin_math.orch_ffi",
        "scripts/spin_math/spin_math.rs",
    ] {
        let to = project.join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(repo().join("samples/spinner_orch").join(file), to).unwrap();
    }
    let generated = project.join(".ackee/orchestrate/spinner_orch/scripts");
    let snapshot =
        || ["src/lib.rs", "Cargo.toml"].map(|file| std::fs::read(generated.join(file)).unwrap());
    let out = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(out.status.success(), "{}", text(&out));
    let first = snapshot();
    let out = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        first == snapshot(),
        "the regenerated crate differs from the first build"
    );
}

/// Two OrchestrateLang projects built into one Cargo target directory (`CARGO_TARGET_DIR`,
/// which people set globally and this suite shares) must each get an artifact of their own
/// and run their own program. The generated crates used to share a name and a
/// workspace-relative path -- all Cargo names a path package's artifact from -- so both
/// projects wrote the same `libscripts-<hash>.rlib`, and a module built or relinked while the
/// other project's build had last written it linked the wrong program.
#[test]
fn orchestrate_projects_sharing_a_target_directory_keep_their_own_programs() {
    use ackee_engine::prelude::{ScriptHost, Transform, World};

    if orchestrate_compiler().is_none() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ORCHESTRATE").is_none(),
            "the OrchestrateLang compiler is required"
        );
        eprintln!("skipping: the OrchestrateLang compiler `orchestrate` was not found");
        return;
    }
    let dir = scratch("orch-shared-target");
    let mut built = Vec::new();
    for (name, x) in [("first_orch", 1.0), ("second_orch", 2.0)] {
        let project = dir.join(name);
        std::fs::create_dir_all(project.join("scripts")).unwrap();
        std::fs::write(
            project.join("ackee.toml"),
            format!("[project]\nname = \"{name}\"\nlanguage = \"orchestrate\"\n\n[demo]\ncomponents = [\"Orchestrator\"]\n"),
        )
        .unwrap();
        std::fs::write(
            project.join("scripts/main.orch"),
            format!(
                "on_tick(dt: float) {{\n    let me = engine.self_entity()\n    let transform = engine.transform(me)\n    \
                 transform.position.x = {x:?}\n    engine.set_transform(me, transform)\n}}\n"
            ),
        )
        .unwrap();
        let out = ackee(&["build", project.to_str().unwrap()], &repo());
        assert!(out.status.success(), "{}", text(&out));
        let mut modules = built_modules(&out);
        assert_eq!(modules.len(), 1, "{}", text(&out));
        built.push((name, x, modules.remove(0)));
    }
    // Each project's generated crate is its own artifact, not one file both write.
    let deps = repo().join("target/ackee-test-modules/cli/debug/deps");
    let artifacts: Vec<String> = std::fs::read_dir(&deps)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".rlib"))
        .collect();
    for name in ["first_orch", "second_orch"] {
        assert!(
            artifacts
                .iter()
                .any(|a| a.starts_with(&format!("lib{name}_scripts-"))),
            "no lib{name}_scripts-*.rlib among {artifacts:?}"
        );
    }
    // The second build ran with the first one's artifacts in the same target directory; both
    // modules must still run the program they were built from.
    for (name, x, module) in built.iter().rev() {
        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, module).unwrap();
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(&mut world, entity, &format!("{name}.Orchestrator"))
            .unwrap();
        host.update(&mut world, 1.0 / 60.0);
        let actual = world.get::<Transform>(entity).unwrap().translation.x;
        assert_eq!(actual, *x as f32, "`{name}` ran another project's program");
    }
}

/// Ticks the graph spinner for `ACKEE_PROFILE_SECONDS` (default 20) so a sampling profiler
/// can be attached, as `profile_native_empty_tick` does for a native component.
/// `cargo test -p ackee_cli --release --test cli profile_graph_spinner_tick -- --ignored --nocapture`
#[test]
#[ignore = "profiling aid; run with --release --ignored --nocapture and attach a profiler"]
fn profile_graph_spinner_tick() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    let seconds: u64 = std::env::var("ACKEE_PROFILE_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_graph_module(
        &mut world,
        "spinner_graph",
        repo().join("samples/spinner_graph/graphs"),
    )
    .unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "spinner_graph.Spinner")
        .unwrap();
    eprintln!(
        "PROFILE pid {} ticking the graph spinner for {seconds}s -- attach now",
        std::process::id()
    );
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut updates = 0u64;
    while Instant::now() < deadline {
        for _ in 0..1000 {
            host.update(&mut world, 1.0 / 60.0);
        }
        updates += 1000;
    }
    eprintln!("PROFILE {updates} updates");
    host.unload_all(&mut world);
}

/// Compare actual transforms each frame as well as the screenshot check in `ackee parity`.
#[test]
fn spinner_orchestrate_matches_native_transforms() {
    use ackee_engine::prelude::{ScriptHost, Transform, World};

    if orchestrate_compiler().is_none() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_ORCHESTRATE").is_none(),
            "Orchestrate compiler required"
        );
        eprintln!("skipping spinner parity: Orchestrate compiler unavailable");
        return;
    }
    if Command::new("cmake").arg("--version").output().is_err() {
        assert!(
            std::env::var_os("ACKEE_REQUIRE_CPP").is_none(),
            "CMake required"
        );
        eprintln!("skipping spinner parity: CMake unavailable");
        return;
    }
    let mut world = World::new();
    let mut host = ScriptHost::new();
    let mut entities = Vec::new();
    for (language, component) in [
        ("cpp", "Spinner"),
        ("rust", "Spinner"),
        ("graph", "Spinner"),
        ("orch", "Orchestrator"),
    ] {
        let project = format!("samples/spinner_{language}");
        if language == "graph" {
            host.load_graph_module(
                &mut world,
                "spinner_graph",
                repo().join(&project).join("graphs"),
            )
            .unwrap();
        } else {
            let output = ackee(&["build", &project], &repo());
            assert!(output.status.success(), "{}", text(&output));
            let modules = built_modules(&output);
            assert_eq!(modules.len(), 1);
            host.load_module(&mut world, &modules[0]).unwrap();
        }
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(
            &mut world,
            entity,
            &format!("spinner_{language}.{component}"),
        )
        .unwrap();
        entities.push(entity);
    }
    let mut max_height = 0.0_f32;
    for frame in 0..600 {
        let dt = [1.0 / 60.0, 1.0 / 30.0, 1.0 / 144.0][frame % 3];
        host.update(&mut world, dt);
        let reference = world.get::<Transform>(entities[0]).unwrap();
        max_height = max_height.max(reference.translation.y.abs());
        for (index, &entity) in entities.iter().enumerate().skip(1) {
            let actual = world.get::<Transform>(entity).unwrap();
            // Allow native floating-point differences without masking missing updates.
            assert!(
                reference.translation.abs_diff_eq(actual.translation, 1e-6),
                "translation of entity {index} differs at frame {frame}: {reference:?} vs {actual:?}"
            );
            assert!(
                reference.rotation.abs_diff_eq(actual.rotation, 1e-5),
                "rotation of entity {index} differs at frame {frame}: {reference:?} vs {actual:?}"
            );
            assert_eq!(reference.scale, actual.scale);
        }
    }
    assert!(max_height > 0.24, "the sample must actually bob");
    assert!(
        !world
            .get::<Transform>(entities[0])
            .unwrap()
            .rotation
            .abs_diff_eq(Default::default(), 0.01),
        "the sample must actually rotate"
    );
    host.unload_all(&mut world);
}

/// Manual steady-state scripting benchmark for the three gameplay languages.
///
/// It intentionally asserts nothing about speed: absolute timing depends on the machine, its
/// load and the build profile. What it does do is measure the three languages *fairly*.
///
/// Every language is built and warmed first, then the samples are taken round robin, one
/// sample of each language per round. Taking all of one language's samples together makes the
/// comparison a hostage to whatever else the machine was doing during that minute; round robin
/// spreads any drift across all three. The minimum is reported beside the median because under
/// contention the minimum is the better estimate of the uncontended cost -- a sample can be
/// slowed by other processes but never speeded up by them. The spread between them is printed
/// so a contaminated run is obvious instead of quietly becoming a "result".
#[test]
#[ignore = "manual performance measurement"]
fn benchmark_spinner_scripting_layers() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    const WARMUP: usize = 2_000;
    const FRAMES: usize = 100_000;
    const SAMPLES: usize = 5;

    struct Layer {
        language: &'static str,
        world: World,
        host: ScriptHost,
        entity: ackee_engine::ecs::Entity,
        samples: Vec<Duration>,
    }

    let mut layers: Vec<Layer> = Vec::new();
    // Same spinner with I/O enabled: isolates the driver cost from profile optimization.
    let io_project = scratch("spinner-bench-io");
    std::fs::write(io_project.join("ackee.toml"), format!(
        "[project]\nname = \"spinner_orch_io\"\nlanguage = \"orchestrate\"\n[orchestrate]\nentry = {:?}\nio_driver = true\n",
        repo().join("samples/spinner_orch/scripts/main.orch").to_string_lossy().replace('\\', "/")
    )).unwrap();
    for (language, component) in [
        ("cpp", "Spinner"),
        ("rust", "Spinner"),
        ("graph", "Spinner"),
        ("orch", "Orchestrator"),
        ("orch_io", "Orchestrator"),
    ] {
        let project = if language == "orch_io" {
            io_project.to_string_lossy().into_owned()
        } else {
            format!("samples/spinner_{language}")
        };
        let mut world = World::new();
        let mut host = ScriptHost::new();
        if language == "graph" {
            // Graph projects have no built module: the host compiles the graphs itself.
            host.load_graph_module(
                &mut world,
                "spinner_graph",
                repo().join(&project).join("graphs"),
            )
            .unwrap();
        } else {
            let output = ackee(&["build", &project], &repo());
            assert!(output.status.success(), "{}", text(&output));
            let modules = built_modules(&output);
            assert_eq!(modules.len(), 1);
            host.load_module(&mut world, &modules[0]).unwrap();
        }
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(
            &mut world,
            entity,
            &format!("spinner_{language}.{component}"),
        )
        .unwrap();
        for _ in 0..WARMUP {
            host.update(&mut world, 1.0 / 60.0);
        }
        layers.push(Layer {
            language,
            world,
            host,
            entity,
            samples: Vec::with_capacity(SAMPLES),
        });
    }

    for _ in 0..SAMPLES {
        for layer in &mut layers {
            let started = Instant::now();
            for _ in 0..FRAMES {
                layer.host.update(&mut layer.world, 1.0 / 60.0);
            }
            layer.samples.push(started.elapsed());
            std::hint::black_box(layer.world.get::<Transform>(layer.entity).unwrap());
        }
    }

    eprintln!("BENCH {FRAMES} frames per sample, {SAMPLES} samples round robin, {WARMUP} warmup");
    for layer in &mut layers {
        layer.samples.sort_unstable();
        let per_frame = |d: Duration| d.as_nanos() as f64 / FRAMES as f64;
        let best = per_frame(layer.samples[0]);
        let median = per_frame(layer.samples[SAMPLES / 2]);
        let worst = per_frame(layer.samples[SAMPLES - 1]);
        eprintln!(
            "BENCH spinner_{}: best {best:.1} ns/frame, median {median:.1}, worst {worst:.1} \
             (spread {:.1}x -- above ~1.3x the machine was busy and these numbers are not \
             steady state)",
            layer.language,
            worst / best.max(f64::MIN_POSITIVE),
        );
        layer.host.unload_all(&mut layer.world);
    }
}

/// Manual breakdown of what an Orchestrate update costs, by building the same program with
/// more and more of the work in it and taking the differences.
///
/// The spinner measures the whole stack at once, which cannot say whether the time goes to the
/// generated scheduler (a channel send, an acknowledgement and a task wake-up per tick), to the
/// engine host calls, or to the program's own arithmetic. These four programs separate them:
/// an empty tick is the scheduler alone, and each step after it adds one kind of work.
#[test]
#[ignore = "manual performance measurement"]
fn benchmark_orchestrate_overhead_breakdown() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    const WARMUP: usize = 2_000;
    const FRAMES: usize = 20_000;
    const SAMPLES: usize = 5;

    // Each case is a whole project, so the programs differ only in their tick body.
    let cases: [(&str, &str); 4] = [
        ("empty", "on_tick(dt: float) {\n}\n"),
        (
            "one_call",
            "on_tick(dt: float) {\n    let t = engine.elapsed()\n}\n",
        ),
        (
            "five_calls",
            "on_tick(dt: float) {\n    \
             let me = engine.self_entity()\n    \
             let t = engine.elapsed()\n    \
             let p = engine.position(me)\n    \
             let ok = engine.set_position(me, p)\n    \
             let ok2 = engine.rotate_y(me, 0.0)\n}\n",
        ),
        (
            "five_calls_and_math",
            "on_tick(dt: float) {\n    \
             let me = engine.self_entity()\n    \
             let t = engine.elapsed()\n    \
             let p = engine.position(me)\n    \
             let ok = engine.set_position(me, p)\n    \
             let ok2 = engine.rotate_y(me, t * dt * 0.5)\n}\n",
        ),
    ];

    let dir = scratch("orch-breakdown");
    let mut results: Vec<(&str, f64)> = Vec::new();
    for (name, tick) in cases {
        let module = format!("orch_bench_{name}");
        let project = dir.join(&module);
        std::fs::create_dir_all(project.join("scripts")).unwrap();
        std::fs::write(
            project.join("ackee.toml"),
            format!(
                "[project]\nname = \"{module}\"\nlanguage = \"orchestrate\"\n\n\
                 [demo]\ncomponents = [\"Orchestrator\"]\n[orchestrate]\nio_driver = false\n"
            ),
        )
        .unwrap();
        std::fs::write(project.join("scripts/main.orch"), tick).unwrap();

        let output = ackee(&["build", project.to_str().unwrap()], &repo());
        assert!(output.status.success(), "{}", text(&output));
        let modules = built_modules(&output);
        assert_eq!(modules.len(), 1, "{}", text(&output));

        let mut world = World::new();
        let mut host = ScriptHost::new();
        host.load_module(&mut world, &modules[0]).unwrap();
        let entity = world.spawn_bundle(Transform::default());
        host.add_script(&mut world, entity, &format!("{module}.Orchestrator"))
            .unwrap();
        for _ in 0..WARMUP {
            host.update(&mut world, 1.0 / 60.0);
        }
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let started = Instant::now();
            for _ in 0..FRAMES {
                host.update(&mut world, 1.0 / 60.0);
            }
            samples.push(started.elapsed());
            std::hint::black_box(world.get::<Transform>(entity).unwrap());
        }
        samples.sort_unstable();
        let per_frame = |d: Duration| d.as_nanos() as f64 / FRAMES as f64;
        let best = per_frame(samples[0]);
        eprintln!(
            "BENCH orchestrate {name}: best {best:.1} ns/frame, median {:.1}, worst {:.1}",
            per_frame(samples[SAMPLES / 2]),
            per_frame(samples[SAMPLES - 1]),
        );
        results.push((name, best));
        host.unload_all(&mut world);
    }

    eprintln!("BENCH breakdown (best of each, differences):");
    let empty = results[0].1;
    eprintln!("BENCH   empty ScriptHost + adapter + generated lifecycle: {empty:.1} ns");
    for window in results.windows(2) {
        let (from, to) = (&window[0], &window[1]);
        eprintln!("BENCH   {} -> {}: {:+.1} ns", from.0, to.0, to.1 - from.1);
    }

    // The same host ticking an empty native component: what the generated lifecycle costs
    // over the engine's own dispatch, which is the number the compiler's side can act on.
    let native = native_probe_module(
        "use ackee::prelude::*;\n\n#[derive(Component, Debug, Default)]\npub struct Empty;\n\
         impl Behaviour for Empty {}\n\nackee::module!(\"dispatch_probe\", [Empty]);\n",
    );
    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &native).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, "dispatch_probe.Empty")
        .unwrap();
    for _ in 0..WARMUP {
        host.update(&mut world, 1.0 / 60.0);
    }
    let mut samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let started = Instant::now();
        for _ in 0..FRAMES {
            host.update(&mut world, 1.0 / 60.0);
        }
        samples.push(started.elapsed());
    }
    samples.sort_unstable();
    let native_empty = samples[0].as_nanos() as f64 / FRAMES as f64;
    let one_call = results[1].1;
    eprintln!("BENCH for the compiler (upstream targets):");
    eprintln!("BENCH   native empty tick, same host: {native_empty:.1} ns");
    eprintln!(
        "BENCH   generated lifecycle over native (tick_sync entry/exit): {:+.1} ns",
        empty - native_empty
    );
    eprintln!(
        "BENCH   one `engine.*` call's glue (elapsed(), a ~1 ns crossing): {:+.1} ns",
        one_call - empty
    );
    host.unload_all(&mut world);
}

/// Runs an Orchestrate program with an empty tick in a long loop, so a sampling profiler can
/// be attached to it (`sample <pid>` on macOS, `perf` on Linux) and say where an update's time
/// actually goes. Prints its own pid and runs for `ACKEE_PROFILE_SECONDS` (default 20).
#[test]
#[ignore = "manual profiling aid"]
fn profile_orchestrate_empty_tick() {
    use std::time::{Duration, Instant};

    use ackee_engine::prelude::{ScriptHost, Transform, World};

    let seconds: u64 = std::env::var("ACKEE_PROFILE_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);

    let dir = scratch("orch-profile");
    let module = "orch_profile_empty";
    let project = dir.join(module);
    std::fs::create_dir_all(project.join("scripts")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "[project]\nname = \"{module}\"\nlanguage = \"orchestrate\"\n\n\
             [demo]\ncomponents = [\"Orchestrator\"]\n"
        ),
    )
    .unwrap();
    std::fs::write(
        project.join("scripts/main.orch"),
        "on_tick(dt: float) {\n}\n",
    )
    .unwrap();
    let output = ackee(&["build", project.to_str().unwrap()], &repo());
    assert!(output.status.success(), "{}", text(&output));
    let modules = built_modules(&output);

    let mut world = World::new();
    let mut host = ScriptHost::new();
    host.load_module(&mut world, &modules[0]).unwrap();
    let entity = world.spawn_bundle(Transform::default());
    host.add_script(&mut world, entity, &format!("{module}.Orchestrator"))
        .unwrap();

    eprintln!(
        "PROFILE pid {} ticking an empty Orchestrate program for {seconds}s -- attach now",
        std::process::id()
    );
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut updates = 0u64;
    while Instant::now() < deadline {
        for _ in 0..1000 {
            host.update(&mut world, 1.0 / 60.0);
        }
        updates += 1000;
    }
    eprintln!("PROFILE {updates} updates");
    host.unload_all(&mut world);
}

#[test]
fn cook_packs_a_games_assets() {
    let dir = scratch("cook");
    let pack_path = dir.join("blaster.ackpak");
    let out = ackee(
        &[
            "cook",
            "samples/blaster_rust",
            "--out",
            pack_path.to_str().unwrap(),
        ],
        &repo(),
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("5 textures, 4 sounds"),
        "{}",
        text(&out)
    );
    let pack = ackee_engine::vfs::Pack::open(&pack_path).unwrap();
    for name in [
        "level.ron",
        "input.ron",
        "prefabs/laser.ron",
        "textures/ship.png",
        "sounds/laser.wav",
    ] {
        assert!(pack.contains(name), "missing {name}");
    }
    assert!(!pack.entries().any(|e| e.name.starts_with("saves/")));

    // Only scene-based games can be cooked.
    let out = ackee(&["new", "no_scene", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let out = ackee(&["cook", "no_scene"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("no [game] scene"), "{}", text(&out));
}

#[test]
fn bake_fills_light_probe_volumes() {
    let dir = scratch("bake");
    std::fs::write(
        dir.join("level.ron"),
        r#"(entities: [
    (directional_light: Some((intensity: 2.0)), transform: (rotation: (-50.0, 0.0, 0.0))),
    (mesh: Some(Plane(uv_repeat: 1.0)), transform: (scale: (20.0, 1.0, 20.0))),
    (name: Some("Yard"), transform: (translation: (0.0, 1.5, 0.0)), light_probes: Some((size: (8.0, 2.0, 8.0), spacing: 4.0, samples: 32, file: "baked/yard.probes"))),
])"#,
    )
    .unwrap();
    let out = ackee(&["bake", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("baked Yard: 3x2x3 probes"),
        "{}",
        text(&out)
    );
    let volume = ackee_engine::asset::load_light_probes(dir.join("baked/yard.probes")).unwrap();
    assert_eq!(volume.counts, [3, 2, 3]);
    assert!(
        volume
            .probes
            .iter()
            .all(|p| p.irradiance([0.0, -1.0, 0.0].into()).x > 0.0),
        "the sunlit floor lights the probes from below"
    );
    // Baking again writes the same bytes.
    let first = std::fs::read(dir.join("baked/yard.probes")).unwrap();
    let out = ackee(&["bake", ".", "--scene", "level.ron"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(std::fs::read(dir.join("baked/yard.probes")).unwrap(), first);

    std::fs::write(dir.join("empty.ron"), "(entities: [])").unwrap();
    let out = ackee(&["bake", ".", "--scene", "empty.ron"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("no light probe volumes"),
        "{}",
        text(&out)
    );
}

/// A packaged game carries the D3D12 shader compiler when this installation has one, because
/// without it a card that can trace rays reports that it cannot, and the game quietly ships
/// with screen-space reflections instead. Both libraries or neither: `dxcompiler.dll` compiles
/// the shader and `dxil.dll` signs it, and D3D12 refuses an unsigned shader anywhere Developer
/// Mode is off — which is every machine a game ships to.
#[test]
#[cfg(windows)]
fn packages_carry_the_d3d12_shader_compiler() {
    let dir = scratch("package-dxc");
    let out_dir = dir.join("blaster");
    let dxc_dir = dir.join("dxc");
    std::fs::create_dir_all(&dxc_dir).unwrap();

    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli-dxc"),
            )
            .env("ACKEE_PLAYER", &player)
            .env("ACKEE_DXC_DIR", &dxc_dir)
            .output()
            .unwrap()
    };

    // An installation without them packages a game without them, and says nothing is wrong:
    // the game runs, and its reflections take the screen-space path on D3D12.
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in ["dxcompiler.dll", "dxil.dll"] {
        assert!(!out_dir.join(file).exists(), "{file} came from nowhere",);
    }

    // Half an installation is no installation: signing needs `dxil.dll`, so one on its own
    // would ship a game that compiles a shader D3D12 then refuses.
    std::fs::write(dxc_dir.join("dxcompiler.dll"), b"stub").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        !out_dir.join("dxcompiler.dll").exists(),
        "a compiler with nothing to sign with was packaged anyway"
    );

    // With both, and the notice whose display the SDK licence asks for, all three travel.
    std::fs::write(dxc_dir.join("dxil.dll"), b"stub").unwrap();
    std::fs::write(dxc_dir.join("DXC-LICENSE.txt"), b"terms").unwrap();
    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    for file in ["dxcompiler.dll", "dxil.dll", "DXC-LICENSE.txt"] {
        assert!(out_dir.join(file).is_file(), "missing {file}");
    }
    assert!(
        text(&out).contains("D3D12 shader compiler"),
        "the package said nothing about it: {}",
        text(&out)
    );
}

#[test]
fn package_assembles_a_runnable_game() {
    let dir = scratch("package");
    let out_dir = dir.join("blaster");

    // Cargo only builds the player for `cargo test` when something else needs it; stand in for
    // it with the `ackee` binary when it's missing (the packaged run below is then skipped).
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .parent()
        .unwrap()
        .to_owned();
    let real_player = bin_dir.join(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let package = || {
        Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "package",
                "samples/blaster_rust",
                "--out",
                out_dir.to_str().unwrap(),
            ])
            .current_dir(repo())
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli"),
            )
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap()
    };

    // Packaging refuses to overwrite a directory that isn't a previous package.
    std::fs::create_dir_all(&out_dir).unwrap();
    std::fs::write(out_dir.join("important.txt"), "keep me").unwrap();
    let out = package();
    assert!(
        !out.status.success() && text(&out).contains("not empty"),
        "{}",
        text(&out)
    );
    std::fs::remove_file(out_dir.join("important.txt")).unwrap();

    let out = package();
    assert!(out.status.success(), "{}", text(&out));
    // Packaging again replaces the previous package.
    let out = package();
    assert!(out.status.success(), "{}", text(&out));

    let exe = out_dir.join(format!("blaster_rust{}", std::env::consts::EXE_SUFFIX));
    let module = out_dir.join(format!(
        "{}blaster_rust{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    for file in [&exe, &module, &out_dir.join("blaster_rust.ackpak")] {
        assert!(file.is_file(), "missing {}", file.display());
    }
    let config = std::fs::read_to_string(out_dir.join("game.toml")).unwrap();
    assert!(config.contains("scene = \"level.ron\""), "{config}");
    assert!(
        config.contains("title = \"Ackee Blaster (Rust)\""),
        "{config}"
    );

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    // The packaged game starts from game.toml alone and plays the recorded session.
    let report = dir.join("report.json");
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "900", "--replay"])
        .arg(repo().join("samples/blaster_assets/replays/play.ron"))
        .arg("--report")
        .arg(&report)
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(
        text(&run).contains("blaster_rust.ackpak (15 files)"),
        "{}",
        text(&run)
    );
    let report = std::fs::read_to_string(report).unwrap();
    assert!(report.contains("\"score\": 110"), "{report}");

    // With --server the package also carries the dedicated server, which starts from its
    // server.toml alone.
    let refused = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["package", "samples/blaster_rust", "--static", "--server"])
        .current_dir(repo())
        .output()
        .unwrap();
    assert!(
        !refused.status.success() && text(&refused).contains("--static"),
        "{}",
        text(&refused)
    );
    let real_server = bin_dir.join(format!("ackee_server{}", std::env::consts::EXE_SUFFIX));
    if !real_server.is_file() {
        eprintln!("skipping the packaged server: build ackee_server to include it");
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args([
            "package",
            "samples/blaster_rust",
            "--out",
            out_dir.to_str().unwrap(),
            "--server",
        ])
        .current_dir(repo())
        .env(
            "CARGO_TARGET_DIR",
            repo().join("target/ackee-test-modules/cli"),
        )
        .env("ACKEE_PLAYER", &player)
        .env("ACKEE_SERVER", &real_server)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    let server = out_dir.join(format!(
        "blaster_rust_server{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(server.is_file(), "{}", text(&out));
    let config = std::fs::read_to_string(out_dir.join("server.toml")).unwrap();
    assert!(
        config.contains("[server]") && config.contains("listen = \"0.0.0.0:7777\""),
        "{config}"
    );
    let run = Command::new(&server)
        .args(["--frames", "30", "--listen", "127.0.0.1:0"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let output = text(&run);
    assert!(run.status.success(), "{output}");
    assert!(
        output.contains("loaded blaster_rust")
            && output.contains("listening on 127.0.0.1:")
            && output.contains("stopped after 30 frames"),
        "{output}"
    );
}

#[test]
fn packages_carry_graph_modules() {
    let dir = scratch("package_graphs");
    let out_dir = dir.join("graph_interop");
    let real_player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let player = if real_player.is_file() {
        real_player.clone()
    } else {
        PathBuf::from(env!("CARGO_BIN_EXE_ackee"))
    };
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args([
            "package",
            "samples/graph_interop_rust",
            "--out",
            out_dir.to_str().unwrap(),
        ])
        .current_dir(repo())
        .env(
            "CARGO_TARGET_DIR",
            repo().join("target/ackee-test-modules/cli"),
        )
        .env("ACKEE_PLAYER", &player)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));

    // The graphs ship as loose files beside the pack, not inside it.
    for graph in ["Door", "Easing"] {
        let path = out_dir.join(format!("graphs/vault/{graph}.graph.ron"));
        assert!(path.is_file(), "missing {}", path.display());
    }
    let pack = ackee_engine::vfs::Pack::open(out_dir.join("graph_interop_rust.ackpak")).unwrap();
    assert!(pack.contains("level.ron"));
    assert!(!pack.entries().any(|e| e.name.ends_with(".graph.ron")));
    let config = std::fs::read_to_string(out_dir.join("game.toml")).unwrap();
    assert!(
        config.contains(
            "[[game.graphs]]
name = \"vault\"
dir = \"graphs/vault\""
        ),
        "{config}"
    );

    if !real_player.is_file() {
        eprintln!("skipping the packaged run: build ackee_player to include it");
        return;
    }
    // The packaged game loads the graphs from game.toml and the door opens on the third try.
    let exe = out_dir.join(format!(
        "graph_interop_rust{}",
        std::env::consts::EXE_SUFFIX
    ));
    let report = dir.join("report.json");
    let run = Command::new(&exe)
        .args(["--simulate", "--frames", "240", "--replay"])
        .arg(repo().join("samples/graph_interop_assets/replays/play.ron"))
        .arg("--report")
        .arg(&report)
        .arg("--save-dir")
        .arg(dir.join("saves"))
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
    assert!(text(&run).contains("loaded vault (Graph"), "{}", text(&run));
    let report = std::fs::read_to_string(report).unwrap();
    assert!(report.contains("\"door_opened_on_try\": 3,"), "{report}");
    assert!(report.contains("\"door_progress\": 1,"), "{report}");
}

#[test]
fn deterministic_projects_need_a_deterministic_player() {
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !player.is_file() {
        eprintln!("skipping: build ackee_player first");
        return;
    }
    let features = Command::new(&player)
        .arg("--build-features")
        .output()
        .unwrap();
    assert!(features.status.success(), "{}", text(&features));
    if String::from_utf8_lossy(&features.stdout).contains("deterministic") {
        eprintln!("skipping: this player is deterministic");
        return;
    }

    let dir = scratch("deterministic");
    let out = ackee(&["new", "lockstep", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let manifest = dir.join("lockstep/ackee.toml");
    let text_before = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        format!("{text_before}\n[physics]\ndeterministic = true\n"),
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["package", "lockstep"])
        .current_dir(&dir)
        .env("ACKEE_PLAYER", &player)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("--features deterministic"),
        "{}",
        text(&out)
    );

    let out = Command::new(&player)
        .args(["--require-deterministic", "--module", "missing.dll"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(
        text(&out).contains("deterministic physics"),
        "{}",
        text(&out)
    );
}

#[test]
fn parity_rejects_unknown_samples_and_bad_tables() {
    let out = ackee(
        &[
            "parity",
            "no_such_sample",
            "--out",
            "target/parity-cli-test",
        ],
        &repo(),
    );
    assert!(!out.status.success());
    assert!(
        text(&out).contains("no parity sample named"),
        "{}",
        text(&out)
    );

    let dir = scratch("parity_table");
    std::fs::write(
        dir.join("parity.toml"),
        "[[sample]]\nname = \"x\"\nframes = 1\nsimulate_frames = 5\n",
    )
    .unwrap();
    let out = ackee(&["parity", "--samples", dir.to_str().unwrap()], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("needs a replay"), "{}", text(&out));
}

#[test]
fn run_gives_the_player_the_projects_collision_layers() {
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    if !player.is_file() {
        eprintln!("skipping: build ackee_player first");
        return;
    }
    let dir = scratch("layers");
    let out = ackee(&["new", "layered", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("layered");
    let manifest = std::fs::read_to_string(project.join("ackee.toml"))
        .unwrap()
        .replace("[demo]\ncomponents = [\"Rotator\"]\n", "");
    std::fs::write(
        project.join("level.ron"),
        r#"(entities: [
    (name: Some("Floor"), transform: (translation: (0.0, -0.5, 0.0)), collider: Some((shape: Cuboid(half_extents: (10.0, 0.5, 10.0))))),
    (name: Some("Crate"), transform: (translation: (-2.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some(())),
    (name: Some("Ghost"), transform: (translation: (2.0, 2.0, 0.0)), rigid_body: Some(()), collider: Some((layer: "ghost"))),
])"#,
    )
    .unwrap();
    let run = |layers: &str| {
        std::fs::write(
            project.join("ackee.toml"),
            format!("{manifest}\n[game]\nscene = \"level.ron\"\n\n[physics.layers]\n{layers}"),
        )
        .unwrap();
        let report = dir.join("report.json");
        let _ = std::fs::remove_file(&report);
        let out = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args([
                "run",
                "layered",
                "--mute",
                "--no-hot-reload",
                "--frames",
                "90",
            ])
            .args(["--screenshot", "shot.png", "--report"])
            .arg(&report)
            .current_dir(&dir)
            .env(
                "CARGO_TARGET_DIR",
                repo().join("target/ackee-test-modules/cli"),
            )
            .env("ACKEE_PLAYER", &player)
            .output()
            .unwrap();
        (out, std::fs::read_to_string(report).unwrap_or_default())
    };

    let (out, report) = run("names = [\"ghost\"]\nignore = [[\"ghost\", \"default\"]]\n");
    assert!(out.status.success(), "{}", text(&out));
    let height = |name: &str| -> f32 {
        let line = report
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("\"{name}\"")))
            .unwrap_or_else(|| panic!("{name} in {report}"));
        let values: Vec<f32> = line[line.find('[').unwrap() + 1..line.find(']').unwrap()]
            .split(',')
            .map(|v| v.trim().parse().unwrap())
            .collect();
        values[1]
    };
    assert!((height("Crate") - 0.5).abs() < 0.05, "{report}");
    assert!(
        height("Ghost") < -2.0,
        "the ghost falls through the floor: {report}"
    );

    let (out, _) = run("names = [\"ghost\", \"ghost\"]\n");
    assert!(!out.status.success());
    assert!(text(&out).contains("[physics.layers]"), "{}", text(&out));
}

/// Speaks the protocol to `ackee mcp` over a pipe: the handshake, a listing, an unknown
/// method and a clean end when stdin closes.
#[test]
fn mcp_serves_the_protocol_over_stdio() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp");
    let out = ackee(&["new", "assistant_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("assistant_demo");

    let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["mcp", project.to_str().unwrap(), "--allow", "read"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ackee mcp starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    fn send(stdin: &mut std::process::ChildStdin, line: &str) {
        writeln!(stdin, "{line}").expect("the server is reading");
        stdin.flush().expect("the server is reading");
    }
    let mut answer = |stdin: &mut std::process::ChildStdin, line: &str| {
        send(stdin, line);
        let mut reply = String::new();
        stdout.read_line(&mut reply).expect("the server answers");
        reply
    };

    let initialized = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    assert!(
        initialized.contains(r#""protocolVersion":"2025-06-18""#),
        "{initialized}"
    );
    assert!(initialized.contains("assistant_demo"), "{initialized}");
    assert!(initialized.contains(r#""name":"ackee""#), "{initialized}");

    send(
        &mut stdin,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    );
    let listed = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    );
    assert!(listed.contains(r#""name":"project.info""#), "{listed}");
    // `--allow read` was given, so nothing that writes is offered.
    assert!(!listed.contains("assets.write"), "{listed}");

    let called = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"project.info","arguments":{}}}"#,
    );
    assert!(called.contains("assistant_demo"), "{called}");

    let unknown = answer(&mut stdin, r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#);
    assert!(unknown.contains("-32601"), "{unknown}");
    let malformed = answer(&mut stdin, "{");
    assert!(malformed.contains("-32700"), "{malformed}");

    // Closing stdin ends the server.
    drop(stdin);
    let status = child.wait().expect("ackee mcp stops");
    assert!(status.success());
}

#[test]
fn mcp_refuses_a_permission_it_does_not_know_and_a_directory_that_is_not_a_project() {
    let dir = scratch("mcp_bad");
    let out = ackee(&["new", "picky", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));

    let out = ackee(&["mcp", "picky", "--allow", "read,fly"], &dir);
    assert!(!out.status.success());
    assert!(
        text(&out).contains("`fly` is not a permission"),
        "{}",
        text(&out)
    );

    let out = ackee(&["mcp", "nowhere"], &dir);
    assert!(!out.status.success());
}

/// A whole session through `ackee mcp`: scaffold a component, build it, and read the
/// diagnostics. This is the only test that runs a real build through the server, because it
/// is the only place where the `ackee` tool is beside the running server.
#[test]
fn mcp_scaffolds_a_component_and_builds_it() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp_build");
    let out = ackee(&["new", "pickup_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("pickup_demo");
    // A scene-based game, so `game.run` has a scene to report on: the player writes a
    // report for one of those, not for the demo cube.
    std::fs::write(
        project.join("level.ron"),
        "(entities: [(name: Some(\"Spinner\"), mesh: Some(Cube), components: [(type: \"Rotator\")])])",
    )
    .unwrap();
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "{manifest}
[game]
scene = \"level.ron\"
"
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
        .args(["mcp", project.to_str().unwrap()])
        .env(
            "CARGO_TARGET_DIR",
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ackee-test-modules/cli"),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("ackee mcp starts");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut answer = |stdin: &mut std::process::ChildStdin, line: &str| {
        writeln!(stdin, "{line}").expect("the server is reading");
        stdin.flush().expect("the server is reading");
        loop {
            let mut reply = String::new();
            stdout.read_line(&mut reply).expect("the server answers");
            // Progress notifications come first; the answer is the one with an id.
            if reply.contains("\"id\"") {
                return reply;
            }
            assert!(!reply.is_empty(), "the server stopped");
        }
    };

    answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
    );
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
    )
    .unwrap();

    let scaffolded = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code.scaffold_component","arguments":{"name":"Pickup","doc":"Gives points.","properties":[{"name":"points","type":"i32","default":5}],"functions":[{"name":"collect","returns":"bool"}],"events":[{"name":"collected","params":[{"name":"points","type":"i32"}]}]}}}"#,
    );
    assert!(scaffolded.contains("src/pickup.rs"), "{scaffolded}");
    assert!(project.join("src/pickup.rs").exists());

    let built = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code.build","arguments":{},"_meta":{"progressToken":"build"}}}"#,
    );
    assert!(
        built.contains(r#""ok":true"#),
        "the scaffolded component compiles: {built}"
    );
    assert!(built.contains(r#""errors":0"#), "{built}");

    // With the module built, the game runs headless and reports what happened. The run
    // needs the player beside the tool, which a plain `cargo test` may not have built.
    let player = Path::new(env!("CARGO_BIN_EXE_ackee"))
        .with_file_name(format!("ackee_player{}", std::env::consts::EXE_SUFFIX));
    let ran = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"game.run","arguments":{"frames":5,"output":true}}}"#,
    );
    if player.is_file() {
        assert!(ran.contains(r#""ok":true"#), "{ran}");
        assert!(ran.contains(r#""frames":5"#), "{ran}");
        assert!(
            ran.contains(r#""positions""#),
            "the report came back: {ran}"
        );
        assert!(
            ran.contains("Spinner"),
            "the scene's entity is in it: {ran}"
        );
    } else {
        eprintln!("skipping the headless run: build ackee_player to include it");
        assert!(ran.contains(r#""ok":false"#), "{ran}");
    }

    // A component that does not compile comes back with the file and line.
    std::fs::write(
        project.join("src/pickup.rs"),
        "//! Broken.\n\nuse ackee::prelude::*;\n\npub fn broken() -> i32 { \"text\" }\n",
    )
    .unwrap();
    let broken = answer(
        &mut stdin,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code.build","arguments":{}}}"#,
    );
    assert!(broken.contains(r#""ok":false"#), "{broken}");
    // The server reports the file the way every other tool does: relative to the project,
    // with forward slashes, whatever the compiler printed.
    assert!(broken.contains(r#""file":"src/pickup.rs""#), "{broken}");
    assert!(broken.contains(r#""severity":"error""#), "{broken}");
    assert!(broken.contains(r#""line":"#), "{broken}");

    drop(stdin);
    let status = child.wait().expect("ackee mcp stops");
    assert!(status.success());
}

/// The `.mcp.json` `ackee new` writes is the one an assistant picks up.
#[test]
fn new_projects_carry_an_mcp_config() {
    let dir = scratch("mcp_config");
    let out = ackee(&["new", "configured", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let config = std::fs::read_to_string(dir.join("configured/.mcp.json")).unwrap();
    let value: serde_json::Value = serde_json::from_str(&config).expect("it is JSON");
    assert_eq!(value["mcpServers"]["ackee"]["command"], "ackee");
    assert_eq!(
        value["mcpServers"]["ackee"]["args"],
        serde_json::json!(["mcp", "."])
    );
    // The socket a live editor writes is not checked in.
    let ignored = std::fs::read_to_string(dir.join("configured/.gitignore")).unwrap();
    assert!(ignored.contains("/.ackee/"), "{ignored}");
}

/// `[mcp] allow` in `ackee.toml` decides what a server offers, and `--allow` replaces it.
#[test]
fn mcp_takes_its_permissions_from_the_project() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    let dir = scratch("mcp_allow");
    let out = ackee(&["new", "picky_demo", "--lang", "rust"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let project = dir.join("picky_demo");
    let manifest = std::fs::read_to_string(project.join("ackee.toml")).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!("{manifest}\n[mcp]\nallow = [\"read\"]\n"),
    )
    .unwrap();

    let listed = |extra: &[&str]| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ackee"))
            .args(["mcp", project.to_str().unwrap()])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("ackee mcp starts");
        let mut stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
        for line in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ] {
            writeln!(stdin, "{line}").unwrap();
        }
        stdin.flush().unwrap();
        let reply = loop {
            let mut line = String::new();
            stdout.read_line(&mut line).expect("an answer");
            assert!(!line.is_empty(), "the server stopped");
            if line.contains("\"id\":2") {
                break line;
            }
        };
        drop(stdin);
        let _ = child.wait();
        reply
    };

    // The project says `read`, so nothing that writes is offered.
    let read_only = listed(&[]);
    assert!(read_only.contains("project.info"), "{read_only}");
    assert!(!read_only.contains("assets.write"), "{read_only}");
    assert!(!read_only.contains("code.build"), "{read_only}");

    // `--allow` replaces what the project said.
    let wider = listed(&["--allow", "read,edit"]);
    assert!(wider.contains("assets.write"), "{wider}");
    assert!(!wider.contains("code.build"), "{wider}");
    // `live` is never on by default, and has to be asked for.
    assert!(!wider.contains("editor.play"), "{wider}");
    let live = listed(&["--allow", "read,live"]);
    assert!(live.contains("editor.play"), "{live}");
}

/// `ackee import` on the generated figure: everything a character is made of, counted, and a
/// missing credit said out loud without failing the command.
#[test]
fn import_reports_what_a_character_is_made_of() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};

    let dir = scratch("import");
    let model = dir.join("human.glb");
    std::fs::write(
        &model,
        test_human_glb(TestHumanOptions {
            joints: 150,
            segments: 4,
        }),
    )
    .unwrap();

    let out = ackee(&["import", "human.glb"], &dir);
    let report = text(&out);
    assert!(out.status.success(), "warnings are not failures: {report}");
    assert!(report.contains("joints:     150 of 256"), "{report}");
    assert!(report.contains("primitives: 6"), "{report}");
    assert!(
        report.contains("Skin, Eyes, Teeth, Hair, Cloth"),
        "the five materials: {report}"
    );
    assert!(report.contains("Casual, Formal"), "the variants: {report}");
    assert!(report.contains("8 influences"), "{report}");
    assert!(
        report.contains("52 targets, 52/52 ARKit shapes"),
        "{report}"
    );
    assert!(
        report.contains("morph weight channels"),
        "Talk keys morph weights: {report}"
    );
    // Nothing credits it, and the rule says every shipped asset is credited.
    assert!(report.contains("LICENSES.md"), "{report}");
    assert!(report.contains("warning:"), "{report}");

    // The same thing as JSON, for the editor and for scripts.
    let out = ackee(&["import", "human.glb", "--json"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("valid JSON");
    let report = &json[0];
    assert_eq!(report["joints"], 150);
    assert_eq!(report["primitives"].as_array().unwrap().len(), 6);
    assert_eq!(report["materials"].as_array().unwrap().len(), 5);
    assert_eq!(report["morphs"]["arkit"], 52);
    assert!(report["quantized_bytes"].as_u64().unwrap() < report["cooked_bytes"].as_u64().unwrap());

    // A LICENSES.md that names the file settles it.
    std::fs::write(dir.join("LICENSES.md"), "- human.glb: generated, CC0\n").unwrap();
    let out = ackee(&["import", "human.glb"], &dir);
    let report = text(&out);
    assert!(report.contains("credited:   yes"), "{report}");
    assert!(
        !report.contains("warning:"),
        "nothing left to report: {report}"
    );
}

/// A skeleton over the limit is an import error, and the message says how many joints it has.
#[test]
fn import_fails_on_a_skeleton_over_the_joint_limit() {
    use ackee_engine::asset::test_human::{TestHumanOptions, test_human_glb};

    let dir = scratch("import_joints");
    std::fs::write(
        dir.join("crowd.glb"),
        test_human_glb(TestHumanOptions {
            joints: 300,
            segments: 3,
        }),
    )
    .unwrap();
    let out = ackee(&["import", "crowd.glb"], &dir);
    assert!(!out.status.success(), "{}", text(&out));
    let message = text(&out);
    assert!(message.contains("300 joints"), "{message}");
    assert!(message.contains("256"), "{message}");

    // And it needs something to import.
    let out = ackee(&["import"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("needs one model"), "{}", text(&out));
}

#[test]
fn facecap_turns_a_capture_csv_into_a_performance() {
    let dir = scratch("facecap");
    // A tiny capture: a jaw that opens over four frames, and a head that turns.
    let csv = "Timecode,BlendShapeCount,jawOpen,mouthSmile_L,HeadYaw,HeadPitch,HeadRoll\n\
               00:00:00:00.000,2,0.0,0.0,0.0,0.0,0.0\n\
               00:00:00:01.000,2,0.5,0.0,0.1,0.0,0.0\n\
               00:00:00:02.000,2,1.0,0.0,0.2,0.0,0.0\n\
               00:00:00:03.000,2,0.0,0.0,0.0,0.0,0.0\n";
    std::fs::write(dir.join("take.csv"), csv).unwrap();
    let out = ackee(&["facecap", "take.csv"], &dir);
    assert!(out.status.success(), "{}", text(&out));
    let said = text(&out);
    assert!(
        said.contains("jawOpen"),
        "it names the shapes that move: {said}"
    );
    assert!(
        !said.contains("mouthSmileLeft"),
        "and not the ones that stay at zero: {said}"
    );
    assert!(
        said.contains("head and eye rotation: present"),
        "the head turned: {said}"
    );

    // Beside the CSV, and it is a performance that loads again.
    let written = dir.join("take.facecap.ron");
    assert!(written.is_file(), "{said}");
    let text_of = std::fs::read_to_string(&written).unwrap();
    let performance = ackee_anim::face::FacePerformance::parse(&text_of, &written)
        .unwrap_or_else(|e| panic!("{e}"));
    let jaw = ackee_engine::asset::face::arkit_index("jawOpen").unwrap();
    let peak = performance
        .frames
        .iter()
        .map(|frame| frame.weights[jaw])
        .fold(0.0f32, f32::max);
    assert!(peak > 0.9, "the jaw opened: {peak}");

    // A file with no ARKit column at all is an error that says so, not an empty clip.
    std::fs::write(dir.join("wrong.csv"), "time,x\n0,1\n").unwrap();
    let out = ackee(&["facecap", "wrong.csv"], &dir);
    assert!(!out.status.success());
    assert!(text(&out).contains("ARKit"), "{}", text(&out));
}

#[test]
fn lipsync_converts_rhubarb_cues_and_says_where_to_get_rhubarb() {
    let dir = scratch("lipsync");
    // Rhubarb's own output format: seconds, a tab, a mouth shape.
    let cues = "0.00\tX\n0.10\tB\n0.25\tF\n0.40\tX\n";
    std::fs::write(dir.join("line.tsv"), cues).unwrap();
    // A half-second of silence, so the duration comes from the header rather than the cues.
    std::fs::write(dir.join("line.wav"), wav_of_silence(8000, 4000)).unwrap();

    let out = ackee(
        &[
            "lipsync",
            "line.wav",
            "--cues",
            "line.tsv",
            "--out",
            "line.facecap.ron",
        ],
        &dir,
    );
    assert!(out.status.success(), "{}", text(&out));
    let said = text(&out);
    assert!(said.contains("4 mouth cue(s)"), "{said}");
    assert!(
        said.contains("0.50s"),
        "the WAV header, not the last cue: {said}"
    );
    let written = dir.join("line.facecap.ron");
    let performance = ackee_anim::face::FacePerformance::parse(
        &std::fs::read_to_string(&written).unwrap(),
        &written,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        (performance.duration() - 0.5).abs() < 0.05,
        "{}",
        performance.duration()
    );
    let jaw = ackee_engine::asset::face::arkit_index("jawOpen").unwrap();
    assert!(
        performance
            .frames
            .iter()
            .any(|frame| frame.weights[jaw] > 0.0),
        "the F shape opens the jaw a little",
    );

    // Without cues and without Rhubarb, the error is the one that tells you what to install.
    let out = ackee(
        &["lipsync", "line.wav", "--rhubarb", "nowhere/rhubarb"],
        &dir,
    );
    assert!(!out.status.success());
    let said = text(&out);
    assert!(said.contains("MIT"), "{said}");
    assert!(said.contains("rhubarb-lip-sync"), "{said}");
    assert!(
        said.contains("--cues"),
        "and how to work without it: {said}"
    );

    // Both commands are in the usage text.
    let usage = text(&ackee(&["--help"], &dir));
    assert!(usage.contains("ackee facecap"), "{usage}");
    assert!(usage.contains("ackee lipsync"), "{usage}");
}

/// A 16-bit mono RIFF/WAVE of `samples` silent frames at `rate`.
fn wav_of_silence(rate: u32, samples: u32) -> Vec<u8> {
    let block_align = 2u32;
    let byte_rate = rate * block_align;
    let data_len = samples * block_align;
    let mut out = Vec::new();
    out.extend(b"RIFF");
    out.extend((36 + data_len).to_le_bytes());
    out.extend(b"WAVE");
    out.extend(b"fmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend(byte_rate.to_le_bytes());
    out.extend((block_align as u16).to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(data_len.to_le_bytes());
    out.extend(std::iter::repeat_n(0u8, data_len as usize));
    out
}
