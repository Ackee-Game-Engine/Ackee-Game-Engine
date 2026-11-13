//! Pictures of the launcher's pages, drawn with no window (Phase 93d): one for each state a
//! project's card can be in, the empty list, the rows, and every page.
//!
//! A picture is checked for what holds on any machine: it is drawn (not one flat color), the
//! same bytes on a second run, and different from the picture of another state. Set
//! `ACKEE_TEST_OUTPUT` to a folder to keep the PNGs and look at them.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ackee_launcher::app::{LauncherApp, Page};
use ackee_launcher::model::Model;
use ackee_launcher_core::editor_lock::EditorLock;
use ackee_launcher_core::engines::program_name;
use ackee_launcher_core::{Registry, stored_path};
use ackee_ui_kit::Image;
use ackee_ui_kit::shell;

const SIZE: [u32; 2] = [1180, 740];

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ackee_launcher_shots_{name}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    ackee_project::normalize(&dir).unwrap()
}

/// Whether this machine can draw at all. Without a GPU or a software adapter the tests have
/// nothing to draw with, and say so, unless `ACKEE_REQUIRE_GPU` makes that a failure.
fn can_draw() -> bool {
    struct Nothing;
    impl shell::ShellApp for Nothing {
        fn ui(&mut self, _ui: &mut egui::Ui, _frame: &mut shell::ShellFrame) {}
    }
    match shell::render_offscreen([8, 8], 1.0, 1, |_| Nothing) {
        Ok(_) => true,
        Err(e) if e.starts_with("no suitable GPU adapter") => {
            assert!(
                std::env::var_os("ACKEE_REQUIRE_GPU").is_none(),
                "no adapter to draw the launcher with: {e}"
            );
            eprintln!("skipping: {e}");
            false
        }
        Err(e) => panic!("{e}"),
    }
}

fn stand_in() -> PathBuf {
    let tests = std::env::current_exe().unwrap();
    tests
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("examples")
        .join(program_name("stand_in_ackee"))
}

/// An engine checkout that is its two marker files, with a stand-in `ackee` when built.
fn engine(dir: &Path, name: &str, built: bool) -> PathBuf {
    let root = dir.join("engines").join(name);
    std::fs::create_dir_all(root.join("sdk/rust/ackee")).unwrap();
    std::fs::create_dir_all(root.join("sdk/cpp")).unwrap();
    std::fs::write(root.join("sdk/rust/ackee/Cargo.toml"), "").unwrap();
    std::fs::write(root.join("sdk/cpp/ackeeConfig.cmake"), "").unwrap();
    std::fs::create_dir_all(root.join("target/debug")).unwrap();
    if built {
        std::fs::copy(
            stand_in(),
            root.join("target/debug").join(program_name("ackee")),
        )
        .unwrap();
    }
    root
}

fn project(dir: &Path, name: &str, language: &str, engine: Option<&Path>) -> String {
    let project = dir.join("games").join(name);
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join("ackee.toml"),
        format!(
            "[project]\nname = \"{name}\"\nlanguage = \"{language}\"\ntitle = \"{}\"\n\
             engine = \"0.1.0\"\nspace = \"3d\"\n",
            name.replace('_', " ")
        ),
    )
    .unwrap();
    if let Some(engine) = engine {
        std::fs::write(
            project.join("Cargo.toml"),
            format!(
                "[dependencies]\nackee = {{ path = \"{}/sdk/rust/ackee\" }}\n",
                stored_path(engine)
            ),
        )
        .unwrap();
    }
    stored_path(&project)
}

/// The lists in `dir/user` with `engines` and `projects` on them.
fn registry(dir: &Path, engines: &[&Path], projects: &[&str]) -> Registry {
    let registry = Registry::at(dir.join("user"));
    registry
        .update_engines(|list| {
            for engine in engines {
                list.add(
                    &stored_path(engine),
                    &stored_path(&engine.join("target/debug")),
                    "",
                );
            }
        })
        .unwrap();
    registry
        .update_projects(|list| {
            for project in projects {
                // Never opened: a card then says the same thing whenever the test runs.
                list.add(project);
            }
        })
        .unwrap();
    registry
}

/// Draws `page` of the launcher over the lists in `registry`, once every engine has answered.
fn draw(registry: &Registry, page: Page, prepare: impl Fn(&mut LauncherApp)) -> Image {
    shell::render_offscreen(SIZE, 1.0, 3, |_context| {
        let model = Model::load(registry.clone(), Arc::new(|| {}));
        let mut app = LauncherApp::with_model(model);
        app.page = page;
        prepare(&mut app);
        app.settle(Duration::from_secs(60));
        app
    })
    .expect("the launcher draws")
}

fn keep(name: &str, image: &Image) {
    if let Some(out) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        let dir = PathBuf::from(out).join("launcher");
        std::fs::create_dir_all(&dir).unwrap();
        image.save_png(dir.join(format!("{name}.png"))).unwrap();
    }
}

/// How many different colors a picture has: a page that drew has many.
fn colors(image: &Image) -> usize {
    let mut seen = std::collections::HashSet::new();
    for pixel in image.rgba.as_chunks::<4>().0 {
        seen.insert([pixel[0], pixel[1], pixel[2]]);
    }
    seen.len()
}

/// 93d's test: a screenshot for each state of a card and for the empty list.
#[test]
fn each_state_of_a_card_draws_and_draws_differently() {
    if !can_draw() {
        return;
    }
    let dir = scratch("cards");
    let built = engine(&dir, "built", true);
    let unbuilt = engine(&dir, "unbuilt", false);
    let unlisted = engine(&dir, "unlisted", true);

    let ready = project(&dir, "the_game", "rust", Some(&built));
    let not_built = project(&dir, "the_game_b", "rust", Some(&unbuilt));
    let not_listed = project(&dir, "the_game_c", "rust", Some(&unlisted));
    let engine_gone = project(&dir, "the_game_d", "rust", Some(&dir.join("engines/moved")));
    let gone = stored_path(&dir.join("games/the_game_e"));
    let broken = dir.join("games/the_game_f");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("ackee.toml"), "[project\n").unwrap();
    let broken = stored_path(&broken);
    let is_open = project(&dir, "the_game_g", "rust", Some(&built));
    let _editor = EditorLock::acquire(Path::new(&is_open)).unwrap().unwrap();

    let engines = [built.as_path(), unbuilt.as_path()];
    let mut pictures: Vec<(&str, Image)> = Vec::new();
    for (name, projects) in [
        ("empty", vec![]),
        ("ready", vec![ready.as_str()]),
        ("engine_not_built", vec![not_built.as_str()]),
        ("engine_not_listed", vec![not_listed.as_str()]),
        ("engine_gone", vec![engine_gone.as_str()]),
        ("missing", vec![gone.as_str()]),
        ("unreadable", vec![broken.as_str()]),
        ("open", vec![is_open.as_str()]),
    ] {
        let lists = registry(&dir.join(name), &engines, &projects);
        let image = draw(&lists, Page::Projects, |_| {});
        assert_eq!(image.size, SIZE);
        assert!(
            colors(&image) > 30,
            "{name}: only {} colors",
            colors(&image)
        );
        assert_eq!(
            image,
            draw(&lists, Page::Projects, |_| {}),
            "{name}: the same picture on a second run"
        );
        keep(&format!("card_{name}"), &image);
        pictures.push((name, image));
    }
    for (index, (name, image)) in pictures.iter().enumerate() {
        for (other_name, other) in &pictures[index + 1..] {
            assert!(
                image != other,
                "`{name}` and `{other_name}` are different states and draw the same"
            );
        }
    }

    // With no engines at all, the same ready project is a card that cannot open.
    let no_engines = registry(&dir.join("no_engines"), &[], &[ready.as_str()]);
    let image = draw(&no_engines, Page::Projects, |_| {});
    keep("card_no_engine", &image);
    let ready_picture = &pictures
        .iter()
        .find(|(name, _)| *name == "ready")
        .unwrap()
        .1;
    assert!(image != *ready_picture);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn every_page_draws_and_the_list_draws_as_rows_and_filtered() {
    if !can_draw() {
        return;
    }
    let dir = scratch("pages");
    let built = engine(&dir, "built", true);
    let names = ["alpha_quest", "beta_racer", "gamma_quest", "delta_dash"];
    let languages = ["rust", "cpp", "graph", "rust"];
    let projects: Vec<String> = names
        .iter()
        .zip(languages)
        .map(|(name, language)| project(&dir, name, language, Some(&built)))
        .collect();
    let paths: Vec<&str> = projects.iter().map(String::as_str).collect();
    let lists = registry(&dir, &[built.as_path()], &paths);
    lists
        .update_projects(|list| list.pin(&projects[2], true))
        .unwrap();

    let mut pages = Vec::new();
    for page in Page::ALL {
        let image = draw(&lists, page, |_| {});
        assert!(
            colors(&image) > 30,
            "{}: only {} colors",
            page.title(),
            colors(&image)
        );
        keep(
            &format!("page_{}", page.title().to_lowercase().replace(' ', "_")),
            &image,
        );
        pages.push(image);
    }
    for (index, image) in pages.iter().enumerate() {
        for other in &pages[index + 1..] {
            assert!(image != other, "two pages draw the same");
        }
    }

    // New Project with graphics chosen: the engine's switches are drawn under its presets.
    let plain = draw(&lists, Page::NewProject, |_| {});
    let chosen = draw(&lists, Page::NewProject, |app| {
        app.choose_graphics(vec![2, 1, 0]);
    });
    assert!(plain != chosen, "the chosen graphics are drawn");
    keep("page_new_project_graphics", &chosen);

    let grid = &pages[0];
    let rows = draw(&lists, Page::Projects, |app| app.show_rows(true));
    keep("projects_rows", &rows);
    assert!(rows != *grid, "rows are not the grid");
    let filtered = draw(&lists, Page::Projects, |app| app.search_projects("quest"));
    keep("projects_filtered", &filtered);
    assert!(filtered != *grid, "two of four cards are not four");
    let nothing = draw(&lists, Page::Projects, |app| app.search_projects("zzzz"));
    keep("projects_no_match", &nothing);
    assert!(nothing != filtered);

    // 93i: the window is drawn at 100% to 300% display scaling. More pixels for a finer
    // display: the same layout in the same points, so every size draws a whole page.
    for (scale, percent) in [(2.0_f32, 200), (3.0, 300)] {
        let size = [
            (SIZE[0] as f32 * scale) as u32,
            (SIZE[1] as f32 * scale) as u32,
        ];
        let fine = shell::render_offscreen(size, scale, 3, |_context| {
            let mut app = LauncherApp::with_model(Model::load(lists.clone(), Arc::new(|| {})));
            app.settle(Duration::from_secs(60));
            app
        })
        .unwrap();
        assert_eq!(fine.size, size);
        assert!(
            colors(&fine) > 30,
            "{percent}%: only {} colors",
            colors(&fine)
        );
        // The sidebar's edge is at the same point, so at `scale` times the pixel: left of it
        // is the window's color and right of it the page's.
        let row = fine.size[1] / 2;
        let edge = (196.0 * scale) as u32;
        assert!(
            fine.pixel(edge - 4, row) != fine.pixel(edge + 4, row),
            "{percent}%: the sidebar ends where it does at 100%"
        );
        keep(&format!("projects_at_{percent}_percent"), &fine);
    }
    let _ = std::fs::remove_dir_all(dir);
}
