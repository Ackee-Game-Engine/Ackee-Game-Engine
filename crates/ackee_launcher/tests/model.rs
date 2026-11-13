//! The launcher's model against stand-in engines (Phase 93d to 93g): what a card says about a
//! project, which engine's `ackee` a button runs and with what, and what follows when the job
//! ends. No window, and no real engine: `examples/stand_in_ackee.rs` is every engine's `ackee`
//! here, and records how it was called.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ackee_launcher::model::{CardState, Loadable, Model, NewProject, Opened, SortBy};
use ackee_launcher_core::editor_lock::EditorLock;
use ackee_launcher_core::engines::{EngineState, program_name};
use ackee_launcher_core::job::{JobState, Waker};
use ackee_launcher_core::probe::Status;
use ackee_launcher_core::{Registry, stored_path};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_launcher_model_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ackee_project::normalize(&dir).unwrap()
}

/// The stand-in `ackee`, which cargo builds beside the tests as an example.
fn stand_in() -> PathBuf {
    let tests = std::env::current_exe().unwrap();
    let examples = tests
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("examples");
    let path = examples.join(program_name("stand_in_ackee"));
    assert!(path.is_file(), "{} is built with the tests", path.display());
    path
}

/// An engine that is a checkout's two marker files and a stand-in `ackee`.
struct FakeEngine {
    root: PathBuf,
    bin: PathBuf,
}

impl FakeEngine {
    fn new(dir: &Path, name: &str, built: bool) -> Self {
        let root = dir.join("engines").join(name);
        let bin = root.join("target/debug");
        std::fs::create_dir_all(root.join("sdk/rust/ackee")).unwrap();
        std::fs::create_dir_all(root.join("sdk/cpp")).unwrap();
        std::fs::write(root.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
        std::fs::write(root.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        if built {
            std::fs::copy(stand_in(), bin.join(program_name("ackee"))).unwrap();
        }
        Self { root, bin }
    }

    /// Every call made to this engine's `ackee`, each as its arguments.
    fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.bin.join("stand_in.log"))
            .unwrap_or_default()
            .lines()
            .map(|line| line.split('\t').map(str::to_owned).collect())
            .collect()
    }

    /// The calls that are not the launcher asking the engine about itself.
    fn work(&self) -> Vec<Vec<String>> {
        self.calls()
            .into_iter()
            .filter(|call| {
                matches!(call[0].as_str(), "edit" | "run" | "new" | "samples")
                    && !call.contains(&"--json".to_owned())
            })
            .collect()
    }
}

/// A Rust project that builds against the engine at `engine`.
fn rust_project(dir: &Path, name: &str, engine: &Path, saved_by: &str) -> String {
    let project = dir.join("games").join(name);
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"rust\"\ntitle = \"{}\"\nengine = \"{saved_by}\"\n",
            name.replace('_', " ")
        ),
    )
    .unwrap();
    std::fs::write(
        project.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\n\n[dependencies]\nackee = {{ path = \"{}/sdk/rust/ackee\" }}\n",
            stored_path(engine)
        ),
    )
    .unwrap();
    stored_path(&project)
}

struct World {
    model: Model,
    wakes: Arc<AtomicUsize>,
}

impl World {
    fn in_dir(dir: PathBuf, engines: &[&FakeEngine]) -> Self {
        let registry = Registry::at(dir.join("user"));
        registry
            .update_engines(|list| {
                for engine in engines {
                    list.add(&stored_path(&engine.root), &stored_path(&engine.bin), "");
                }
            })
            .unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker: Waker = {
            let wakes = wakes.clone();
            Arc::new(move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            })
        };
        let model = Model::load(registry, waker);
        Self { model, wakes }
    }

    /// Polls until `done`, as the window does each time it is woken.
    fn wait(&mut self, what: &str, done: impl Fn(&Model) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            self.model.poll();
            if done(&self.model) {
                return;
            }
            assert!(Instant::now() < deadline, "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_idle(&mut self) {
        self.wait("every job to end", |model| !model.busy());
        // One more turn, for what follows the last job's end.
        self.model.poll();
    }

    fn add(&mut self, path: &str) {
        self.model
            .registry()
            .update_projects(|list| list.add(path))
            .unwrap();
        self.model.reload();
    }
}

/// 93d's test: Open starts the right engine's `ackee` with the right folder.
#[test]
fn open_runs_the_projects_own_engine_on_the_projects_folder() {
    let dir = scratch("open");
    let first = FakeEngine::new(&dir, "first", true);
    let second = FakeEngine::new(&dir, "second", true);
    let mut world = World::in_dir(dir.clone(), &[&first, &second]);
    let on_first = rust_project(&dir, "on_first", &first.root, "0.1.0");
    let on_second = rust_project(&dir, "on_second", &second.root, "0.1.0");
    world.add(&on_first);
    world.add(&on_second);
    world.wait("both engines to answer", |model| {
        model.engines.iter().all(|row| row.info.ready().is_some())
    });
    assert!(
        world.wakes.load(Ordering::SeqCst) >= 2,
        "an answer wakes the window"
    );

    let card = world.model.card(&on_second).unwrap();
    assert_eq!(card.state, CardState::Ready);
    assert_eq!(card.engine.as_deref(), Some("second"));
    assert!(!card.open);

    let Opened::Started(job) = world.model.open_project(&on_second).unwrap() else {
        panic!("it was not open");
    };
    assert_eq!(world.model.card(&on_second).unwrap().job, Some(job));
    world.wait_idle();
    assert_eq!(second.work(), [vec!["edit".to_owned(), on_second.clone()]]);
    assert!(first.work().is_empty(), "the other engine was not asked");
    let tracked = world.model.job(job).unwrap();
    assert_eq!(tracked.job.state(), JobState::Finished { success: true });
    assert!(tracked.job.text().contains("built my_game"));
    assert_eq!(
        world.model.card(&on_second).unwrap().job,
        None,
        "the card is free again when the editor closes"
    );

    // Run goes to the same engine, with `run`.
    world.model.run_project(&on_first).unwrap();
    world.wait_idle();
    assert_eq!(first.work(), [vec!["run".to_owned(), on_first.clone()]]);

    // A project an editor already has open is brought forward, not opened twice.
    let lock = EditorLock::acquire(Path::new(&on_first)).unwrap().unwrap();
    assert!(world.model.refresh_open());
    assert!(world.model.card(&on_first).unwrap().open);
    assert_eq!(
        world.model.open_project(&on_first).unwrap(),
        Opened::Focused
    );
    assert!(Path::new(&on_first).join(".ackee/editor.focus").is_file());
    assert_eq!(first.work().len(), 1, "no second editor");
    drop(lock);
    assert!(world.model.refresh_open());
    assert!(!world.model.card(&on_first).unwrap().open);
    let _ = std::fs::remove_dir_all(dir);
}

/// 93d's test: a failing build shows its error lines and leaves the launcher usable.
#[test]
fn a_failed_build_keeps_its_errors_and_the_launcher_goes_on() {
    let dir = scratch("failed");
    let engine = FakeEngine::new(&dir, "engine", true);
    let mut world = World::in_dir(dir.clone(), &[&engine]);
    let project = rust_project(&dir, "my_game", &engine.root, "0.1.0");
    world.add(&project);

    std::fs::write(engine.bin.join("fail"), "").unwrap();
    let Opened::Started(job) = world.model.open_project(&project).unwrap() else {
        panic!("it was not open");
    };
    world.wait_idle();
    let tracked = world.model.job(job).unwrap();
    assert_eq!(tracked.job.state(), JobState::Finished { success: false });
    let lines = tracked.job.lines_from(0);
    let errors: Vec<&str> = lines
        .iter()
        .filter(|line| line.error)
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(errors.len(), 2, "{lines:?}");
    assert!(
        errors[0].contains("cannot find value `speed`"),
        "{errors:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| !line.error && line.text.contains("Compiling")),
        "what came before the error is kept too"
    );
    assert_eq!(world.model.card(&project).unwrap().job, None);
    assert_eq!(world.model.latest_job().unwrap().id, job);

    // Fixed, it opens; and the old output can be put away.
    std::fs::remove_file(engine.bin.join("fail")).unwrap();
    world.model.open_project(&project).unwrap();
    world.wait_idle();
    assert_eq!(engine.work().len(), 2);
    assert_eq!(world.model.jobs.len(), 2);
    world.model.clear_finished_jobs();
    assert!(world.model.jobs.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// The states a card can be in (93d), each from what is on disk.
#[test]
fn a_card_says_what_stands_between_a_project_and_opening_it() {
    let dir = scratch("cards");
    let built = FakeEngine::new(&dir, "built", true);
    let unbuilt = FakeEngine::new(&dir, "unbuilt", false);
    let unlisted = FakeEngine::new(&dir, "unlisted", true);
    std::fs::write(built.bin.join("version"), "0.2.0").unwrap();
    let mut world = World::in_dir(dir.clone(), &[&built, &unbuilt]);

    let ready = rust_project(&dir, "ready", &built.root, "0.2.0");
    let from_the_future = rust_project(&dir, "from_the_future", &built.root, "0.9.0");
    let not_built = rust_project(&dir, "not_built", &unbuilt.root, "0.1.0");
    let not_listed = rust_project(&dir, "not_listed", &unlisted.root, "0.1.0");
    let engine_gone = rust_project(
        &dir,
        "engine_gone",
        &dir.join("engines/moved_away"),
        "0.1.0",
    );
    let gone = stored_path(&dir.join("games/gone"));
    let broken = dir.join("games/broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("ackee.toml"), "[project\n").unwrap();
    let broken = stored_path(&broken);
    let graph = dir.join("games/graph_game");
    std::fs::create_dir_all(&graph).unwrap();
    std::fs::write(
        graph.join("ackee.toml"),
        "[project]\nname = \"graph_game\"\nlanguage = \"graph\"\n",
    )
    .unwrap();
    let graph = stored_path(&graph);
    for path in [
        &ready,
        &from_the_future,
        &not_built,
        &not_listed,
        &engine_gone,
        &gone,
        &broken,
        &graph,
    ] {
        world.add(path);
    }
    world.wait("the built engine to answer", |model| {
        model.engine("built").unwrap().info.ready().is_some()
    });

    let state = |world: &World, path: &str| world.model.card(path).unwrap().state.clone();
    assert_eq!(state(&world, &ready), CardState::Ready);
    assert_eq!(
        state(&world, &not_built),
        CardState::EngineNotBuilt {
            engine: "unbuilt".into()
        }
    );
    assert_eq!(
        state(&world, &not_listed),
        CardState::EngineUnregistered {
            root: stored_path(&unlisted.root)
        }
    );
    assert_eq!(
        state(&world, &engine_gone),
        CardState::EngineMissing {
            root: stored_path(&dir.join("engines/moved_away"))
        }
    );
    assert_eq!(state(&world, &gone), CardState::Missing);
    assert!(matches!(state(&world, &broken), CardState::Unreadable(_)));
    assert_eq!(
        state(&world, &graph),
        CardState::Ready,
        "a graph project names no engine: the default opens it"
    );
    assert_eq!(
        world.model.card(&graph).unwrap().engine.as_deref(),
        Some("built")
    );

    // A project saved by a newer engine than would open it is said to be, before it opens.
    let card = world.model.card(&from_the_future).unwrap().clone();
    assert_eq!(
        world.model.newer_than_its_engine(&card),
        Some(("0.9.0".into(), "0.2.0".into()))
    );
    let card = world.model.card(&ready).unwrap().clone();
    assert_eq!(world.model.newer_than_its_engine(&card), None);

    // None of the ones that cannot open starts anything, and each says why.
    for (path, why) in [
        (&not_built, "not built"),
        (&not_listed, "not on the Engines page"),
        (&engine_gone, "is gone"),
        (&gone, "not there any more"),
        (&broken, "invalid"),
    ] {
        let error = world.model.open_project(path).unwrap_err();
        assert!(error.contains(why), "{path}: {error}");
    }
    assert!(world.model.jobs.is_empty());

    // The fixes the page offers. Listing the engine a project names:
    let id = world
        .model
        .add_engine(&unlisted.root, None, "")
        .expect("it is a checkout");
    assert_eq!(state(&world, &not_listed), CardState::Ready);
    assert_eq!(
        world.model.card(&not_listed).unwrap().engine.as_deref(),
        Some(id.as_str())
    );
    // Pointing a project whose engine is gone at one that is here:
    world.model.retarget_project(&engine_gone, "built");
    assert_eq!(state(&world, &engine_gone), CardState::Ready);
    let notice = world.model.notice.clone().unwrap();
    assert!(
        !notice.error && notice.text.contains("Cargo.toml"),
        "{notice:?}"
    );
    assert!(
        std::fs::read_to_string(Path::new(&engine_gone).join("ackee.toml"))
            .unwrap()
            .contains("engine = \"0.2.0\""),
        "and it notes the engine it is now on"
    );
    // Removing a project that is gone:
    world.model.remove_project(&gone);
    assert!(world.model.card(&gone).is_none());

    // With no engines at all, a graph project has nothing to open it.
    for id in ["built", "unbuilt", "unlisted"] {
        world.model.remove_engine(id);
    }
    assert_eq!(state(&world, &graph), CardState::NoEngine);
    assert!(
        world
            .model
            .open_project(&graph)
            .unwrap_err()
            .contains("no engines yet")
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// 93e: New Project makes the project through the chosen engine's `ackee new`, gives it its
/// title, remembers where and in what language, and opens it if asked.
#[test]
fn a_new_project_is_made_by_the_engine_titled_and_opened() {
    let dir = scratch("new");
    let engine = FakeEngine::new(&dir, "engine", true);
    let mut world = World::in_dir(dir.clone(), &[&engine]);
    let parent = dir.join("my games");

    world.model.want_templates("engine");
    world.wait("the templates", |model| {
        model
            .templates
            .get("engine")
            .is_some_and(|list| list.ready().is_some())
    });
    let templates = world.model.templates["engine"].ready().unwrap().clone();
    assert_eq!(templates.templates.len(), 2);
    assert_eq!(
        templates.templates[0].name, "",
        "the blank project is first"
    );

    let new = NewProject {
        engine: "engine".into(),
        template: "fps".into(),
        language: "rust".into(),
        name: "space_duel".into(),
        title: "Space Duel!".into(),
        parent: parent.clone(),
        open_after: true,
        graphics: String::new(),
    };
    assert_eq!(new.problem(), None);
    world.model.create_project(new.clone()).unwrap();
    world.wait_idle();
    world.wait_idle();

    let parent_text = parent.to_string_lossy().into_owned();
    assert_eq!(
        engine.work(),
        [
            vec![
                "new",
                "space_duel",
                "--lang",
                "rust",
                "--dir",
                &parent_text,
                "--template",
                "fps"
            ]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
            vec!["edit".to_owned(), stored_path(&parent.join("space_duel"))],
        ],
        "made, then opened"
    );
    let card = world
        .model
        .card(&stored_path(&parent.join("space_duel")))
        .unwrap();
    assert_eq!(card.info.title, "Space Duel!");
    assert_eq!(card.info.name, "space_duel");
    assert_eq!(card.state, CardState::Ready);
    assert_eq!(world.model.settings.language.as_deref(), Some("rust"));
    assert_eq!(
        world.model.projects_dir(),
        PathBuf::from(stored_path(&parent))
    );

    // What is refused before any engine is asked: a bad name, with `ackee new`'s own words,
    // and a folder that is there.
    let bad = NewProject {
        name: "space-duel".into(),
        ..new.clone()
    };
    assert!(bad.problem().unwrap().contains("letters, digits and `_`"));
    assert!(world.model.create_project(bad).is_err());
    assert!(new.problem().unwrap().contains("already exists"));
    assert!(world.model.create_project(new.clone()).is_err());
    assert_eq!(engine.work().len(), 2, "nothing was run for either");

    // The blank project takes no --template, and a title the same as the name changes nothing.
    let bad_free = new.clone();
    let blank = NewProject {
        template: String::new(),
        name: "plain".into(),
        title: "plain".into(),
        open_after: false,
        language: "cpp".into(),
        ..new
    };
    world.model.create_project(blank).unwrap();
    world.wait_idle();
    let call = engine.work().pop().unwrap();
    assert_eq!(call[..4], ["new", "plain", "--lang", "cpp"]);
    assert!(!call.contains(&"--template".to_owned()));
    assert!(
        !call.contains(&"--graphics".to_owned()),
        "asked for no graphics, the engine is asked for none"
    );
    assert_eq!(engine.work().len(), 3, "not opened: it was not asked");

    // The graphics chosen go to the engine as it takes them.
    let lit = NewProject {
        template: String::new(),
        name: "lit".into(),
        title: "lit".into(),
        open_after: false,
        graphics: "balanced".into(),
        ..bad_free.clone()
    };
    world.model.create_project(lit).unwrap();
    world.wait_idle();
    let call = engine.work().pop().unwrap();
    assert_eq!(call[call.len() - 2..], ["--graphics", "balanced"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// 93f and 93g: what the engines page and the samples page ask of an engine.
#[test]
fn engines_are_asked_listed_and_changed() {
    let dir = scratch("engines");
    let engine = FakeEngine::new(&dir, "engine", true);
    let other = FakeEngine::new(&dir, "other", false);
    let mut world = World::in_dir(dir.clone(), &[&engine]);

    let row = world.model.engine("engine").unwrap();
    assert_eq!(row.state, EngineState::Ready);
    assert!(row.is_default);
    assert!(row.info.is_loading(), "asked as soon as it is listed");
    world.wait("the engine to answer", |model| {
        model.engine("engine").unwrap().info.ready().is_some()
    });
    let info = world
        .model
        .engine("engine")
        .unwrap()
        .info
        .ready()
        .unwrap()
        .clone();
    assert_eq!(info.version, "0.1.0");
    assert_eq!((info.abi.major, info.abi.minor), (1, 51));
    assert_eq!(
        world.model.engine("engine").unwrap().version(),
        Some("0.1.0")
    );

    // The doctor's report is read whether or not it passed.
    world.model.run_doctor("engine");
    assert!(world.model.doctor["engine"].is_loading());
    world.wait("the doctor", |model| {
        model.doctor["engine"].ready().is_some()
    });
    let report = world.model.doctor["engine"].ready().unwrap();
    assert!(!report.ok);
    assert_eq!(report.find("cmake").unwrap().status, Status::Missing);

    world.model.want_samples("engine");
    world.wait("the samples", |model| {
        model.samples["engine"].ready().is_some()
    });
    assert_eq!(
        world.model.samples["engine"].ready().unwrap().samples[0].name,
        "blaster"
    );

    // A folder that is not a checkout is refused; one that is and is not built is listed so.
    assert_eq!(world.model.add_engine(&dir.join("games"), None, ""), None);
    assert!(world.model.notice.as_ref().unwrap().error);
    let id = world
        .model
        .add_engine(&other.root, None, "Other One")
        .unwrap();
    assert_eq!(id, "other-one");
    let row = world.model.engine(&id).unwrap();
    assert_eq!(row.state, EngineState::NotBuilt);
    assert_eq!(row.info, Loadable::NotAsked, "there is nothing to ask yet");
    assert!(!row.is_default);
    assert!(world.model.build_engine("nowhere", false).is_err());

    // 93f's test: a build that does not succeed leaves the engine's entry as it was. This
    // checkout has no `Cargo.toml`, so cargo fails at once; asked for as release, the entry
    // would have moved to `target/release` had it built.
    let before = world.model.engine(&id).unwrap().entry.clone();
    assert!(before.bin.ends_with("target/debug"), "{}", before.bin);
    let build = world.model.build_engine(&id, true).unwrap();
    world.wait_idle();
    let tracked = world.model.job(build).unwrap();
    assert_eq!(tracked.job.state(), JobState::Finished { success: false });
    assert!(
        tracked.job.text().contains("Cargo.toml"),
        "cargo's own complaint is kept: {}",
        tracked.job.text()
    );
    assert_eq!(world.model.engine(&id).unwrap().entry, before);
    assert_eq!(
        world.model.engine(&id).unwrap().state,
        EngineState::NotBuilt
    );
    assert!(world.model.notice.as_ref().unwrap().error);
    world.model.run_doctor(&id);
    assert!(
        matches!(&world.model.doctor[&id], Loadable::Failed(why) if why.contains("not built")),
        "{:?}",
        world.model.doctor[&id]
    );

    world.model.set_default_engine(&id);
    assert!(world.model.engine(&id).unwrap().is_default);
    assert_eq!(world.model.default_engine().unwrap().entry.id, id);
    world.model.remove_engine(&id);
    assert!(world.model.engine(&id).is_none());
    assert!(world.model.engine("engine").unwrap().is_default);

    // Samples: play and open go to the engine with the sample's folder, and a copy is made
    // by the engine and lands on the Projects page.
    world
        .model
        .play_sample("engine", "samples/blaster_rust", "Ackee Blaster")
        .unwrap();
    world.wait_idle();
    world
        .model
        .open_sample("engine", "samples/blaster_rust", "Ackee Blaster")
        .unwrap();
    world.wait_idle();
    world
        .model
        .copy_sample(
            "engine",
            "blaster",
            "rust",
            &dir.join("games"),
            "my_blaster",
        )
        .unwrap();
    world.wait_idle();
    let work = engine.work();
    assert_eq!(work[0], ["run", "samples/blaster_rust"]);
    assert_eq!(work[1], ["edit", "samples/blaster_rust"]);
    assert_eq!(work[2][..3], ["samples", "copy", "blaster"]);
    let copied = stored_path(&dir.join("games/my_blaster/blaster_rust"));
    assert!(world.model.card(&copied).is_some(), "the copy is listed");
    assert!(
        world
            .model
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("Projects page")
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn projects_are_found_listed_filtered_and_pinned() {
    let dir = scratch("list");
    let engine = FakeEngine::new(&dir, "engine", true);
    let mut world = World::in_dir(dir.clone(), &[&engine]);
    let alpha = rust_project(&dir, "alpha_quest", &engine.root, "0.1.0");
    let beta = rust_project(&dir, "beta_racer", &engine.root, "0.1.0");
    let gamma = rust_project(&dir, "gamma_quest", &engine.root, "0.1.0");

    world.model.scan_folder(&dir.join("games"), 3);
    assert_eq!(world.model.projects.len(), 3);
    assert!(
        world
            .model
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("3 project(s) found, 3 new")
    );
    assert!(
        world.model.add_project(Path::new(&alpha)),
        "already there is not an error"
    );
    assert!(
        !world.model.add_project(&dir.join("engines")),
        "not a project"
    );
    assert!(world.model.notice.as_ref().unwrap().error);
    world.model.scan_folder(&dir.join("nowhere"), 3);
    assert!(world.model.notice.as_ref().unwrap().error);

    world
        .model
        .registry()
        .update_projects(|list| {
            list.record(&beta, 300);
            list.record(&alpha, 200);
            list.record(&gamma, 100);
        })
        .unwrap();
    world.model.reload();
    let titles = |world: &World, query: &str, sort: SortBy| -> Vec<String> {
        world
            .model
            .visible(query, sort)
            .into_iter()
            .map(|index| world.model.projects[index].info.title.clone())
            .collect()
    };
    assert_eq!(
        titles(&world, "", SortBy::Recent),
        ["beta racer", "alpha quest", "gamma quest"]
    );
    assert_eq!(
        titles(&world, "", SortBy::Title),
        ["alpha quest", "beta racer", "gamma quest"]
    );
    assert_eq!(
        titles(&world, "QUEST", SortBy::Recent),
        ["alpha quest", "gamma quest"]
    );
    assert_eq!(
        titles(&world, "quest gamma", SortBy::Recent),
        ["gamma quest"]
    );
    assert_eq!(
        titles(&world, "games", SortBy::Recent).len(),
        3,
        "the folder is searched too"
    );
    assert!(titles(&world, "nothing like it", SortBy::Recent).is_empty());

    world.model.pin_project(&gamma, true);
    assert_eq!(
        titles(&world, "", SortBy::Recent),
        ["gamma quest", "beta racer", "alpha quest"]
    );
    assert_eq!(
        titles(&world, "", SortBy::Title),
        ["gamma quest", "alpha quest", "beta racer"],
        "pinned stay first however the rest are sorted"
    );
    world.model.pin_project(&gamma, false);
    world.model.remove_project(&beta);
    assert_eq!(
        titles(&world, "", SortBy::Recent),
        ["alpha quest", "gamma quest"]
    );
    assert!(
        Path::new(&beta).join("ackee.toml").is_file(),
        "its files are untouched"
    );
    let _ = std::fs::remove_dir_all(dir);
}
