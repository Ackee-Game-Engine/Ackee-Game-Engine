//! Source control through the command line (Phase 84b): Git status of a temporary repository,
//! Git LFS locks and Perforce through fake programs that record their arguments and answer
//! from files, and the editor checking a file out before it writes it.
//!
//! Every repository here is made in the system's temporary folder, never inside this
//! checkout, and every lock goes to a fake: no test reaches a real server or this
//! repository's own remote.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_editor_core::source_control::git::Git;
use ackee_editor_core::source_control::perforce::Perforce;
use ackee_editor_core::source_control::{FileState, SourceControl, absolute};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::ecs::World;

/// A fresh folder in the temporary directory, outside any repository.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ackee-p84-source-control")
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    absolute(&dir)
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Ackee Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository with a lockable PNG, a scene and a sound, committed.
fn repository(name: &str) -> PathBuf {
    let dir = scratch(name);
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.join("assets/textures")).unwrap();
    std::fs::write(
        dir.join(".gitattributes"),
        "*.png lockable\n*.ron lockable\n",
    )
    .unwrap();
    std::fs::write(dir.join("assets/textures/rock.png"), b"png").unwrap();
    std::fs::write(dir.join("assets/textures/moss.png"), b"png").unwrap();
    std::fs::write(dir.join("assets/level.ron"), "(entities: [])\n").unwrap();
    std::fs::write(dir.join("assets/jump.wav"), b"wav").unwrap();
    std::fs::write(dir.join("assets/notes.txt"), "notes\n").unwrap();
    git(&dir, &["add", "."]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    dir
}

/// A fake program: writes each call's arguments to `args.log` beside it and answers from
/// `<prefix><key>.out` (standard output), failing with `<prefix><key>.fail` (standard error)
/// when that exists. `key` is the arguments `first`..`last` (1-based) run together.
/// `passthrough` hands every call whose first argument is not `only` to the real program.
fn fake(dir: &Path, name: &str, key: (usize, usize), passthrough: Option<(&str, &str)>) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let (first, last) = key;
    if cfg!(windows) {
        let key: String = (first..=last).map(|n| format!("%{n}")).collect();
        // `exit /b` with no number passes on the real program's exit code; inside a
        // parenthesised block `%errorlevel%` would be read before the program ran.
        let pass = match passthrough {
            Some((real, only)) => {
                format!("if \"%1\"==\"{only}\" goto fake\r\n{real} %*\r\nexit /b\r\n:fake\r\n")
            }
            None => String::new(),
        };
        let script = format!(
            "@echo off\r\n{pass}echo %*>>\"%~dp0args.log\"\r\n\
             if exist \"%~dp0{name}-{key}.out\" type \"%~dp0{name}-{key}.out\"\r\n\
             if exist \"%~dp0{name}-{key}.fail\" (\r\n  type \"%~dp0{name}-{key}.fail\" 1>&2\r\n  exit /b 1\r\n)\r\n\
             exit /b 0\r\n"
        );
        let path = dir.join(format!("{name}.cmd"));
        std::fs::write(&path, script).unwrap();
        path
    } else {
        let key: String = (first..=last).map(|n| format!("${n}")).collect();
        let pass = match passthrough {
            Some((real, only)) => {
                format!("if [ \"$1\" != \"{only}\" ]; then exec {real} \"$@\"; fi\n")
            }
            None => String::new(),
        };
        let script = format!(
            "#!/bin/sh\n{pass}here=$(dirname \"$0\")\necho \"$*\" >> \"$here/args.log\"\n\
             [ -f \"$here/{name}-{key}.out\" ] && cat \"$here/{name}-{key}.out\"\n\
             if [ -f \"$here/{name}-{key}.fail\" ]; then cat \"$here/{name}-{key}.fail\" >&2; exit 1; fi\n\
             exit 0\n"
        );
        let path = dir.join(name);
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }
}

fn calls(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("args.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().to_owned())
        .collect()
}

fn state_of(statuses: &[ackee_editor_core::source_control::FileStatus], path: &str) -> FileState {
    statuses
        .iter()
        .find(|status| status.path == path)
        .unwrap_or_else(|| panic!("`{path}` is in {statuses:#?}"))
        .state
}

#[test]
fn git_status_reads_a_temporary_repository() {
    let repo = repository("status");
    std::fs::write(
        repo.join("assets/level.ron"),
        "(entities: [(name: Some(\"A\"))])\n",
    )
    .unwrap();
    std::fs::write(repo.join("assets/new.png"), b"new").unwrap();
    std::fs::remove_file(repo.join("assets/jump.wav")).unwrap();
    git(&repo, &["mv", "assets/notes.txt", "assets/readme.txt"]);

    let git = Git::open(&repo.join("assets"), "git").expect("the repository opens");
    assert_eq!(git.cli.dir, repo, "the workspace is the repository's top");
    let provider = SourceControl::Git(git);
    let status = provider.status(&[repo.join("assets")]).unwrap();
    assert_eq!(state_of(&status, "assets/level.ron"), FileState::Modified);
    assert_eq!(state_of(&status, "assets/new.png"), FileState::Untracked);
    assert_eq!(state_of(&status, "assets/jump.wav"), FileState::Deleted);
    assert_eq!(state_of(&status, "assets/readme.txt"), FileState::Renamed);
    // Unchanged files are listed when they take a lock.
    let rock = status
        .iter()
        .find(|s| s.path == "assets/textures/rock.png")
        .expect("a lockable file is listed unchanged");
    assert_eq!(rock.state, FileState::Unchanged);
    assert!(rock.lockable && rock.lock.is_none());
    assert!(
        status
            .iter()
            .find(|s| s.path == "assets/level.ron")
            .unwrap()
            .lockable
    );
    // A file named directly is answered for, unchanged or not.
    let named = provider
        .status(&[repo.join("assets/textures/moss.png")])
        .unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].state, FileState::Unchanged);
    // A path outside the workspace is refused, not passed to git.
    let error = provider
        .status(&[std::env::temp_dir()])
        .expect_err("outside the workspace");
    assert!(error.contains("outside the workspace"), "{error}");
}

#[test]
fn git_lfs_locks_go_through_git_lfs_and_never_a_real_server() {
    let repo = repository("locks");
    let tools = scratch("locks-tools");
    let program = fake(&tools, "git", (2, 3), Some(("git", "lfs")));
    std::fs::write(tools.join("git-lock--json.out"), r#"{"id":"41","path":"assets/textures/rock.png","owner":{"name":"Ada"},"locked_at":"2026-10-27T00:00:00Z"}"#).unwrap();
    std::fs::write(tools.join("git-locks--verify.out"), r#"{"ours":[{"id":"41","path":"assets/textures/rock.png","owner":{"name":"Ada"}}],"theirs":[{"id":"42","path":"assets/level.ron","owner":{"name":"Bo"}}]}"#).unwrap();
    let provider = SourceControl::Git(Git::open(&repo, program.to_str().unwrap()).unwrap());

    let locks = provider
        .lock(&[repo.join("assets/textures/rock.png")])
        .unwrap();
    assert_eq!(locks[0].owner, "Ada");
    assert!(locks[0].mine);
    let all = provider.locks(&[]).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|lock| lock.owner == "Bo" && !lock.mine));
    let textures = provider.locks(&[repo.join("assets/textures")]).unwrap();
    assert_eq!(textures.len(), 1, "{textures:?}");

    // Checking out a file that takes no lock asks nothing of Git LFS.
    let before = calls(&tools).len();
    assert!(
        provider
            .check_out(&[repo.join("assets/notes.txt")])
            .unwrap()
            .is_empty()
    );
    assert_eq!(calls(&tools).len(), before);
    // A lockable one is locked; the local cache says this workspace holds none yet.
    let done = provider
        .check_out(&[repo.join("assets/textures/moss.png")])
        .unwrap();
    assert_eq!(done, ["locked `assets/textures/moss.png`"]);
    // Held already (the local cache says so): nothing to do.
    std::fs::write(
        tools.join("git-locks--local.out"),
        r#"[{"id":"43","path":"assets/textures/moss.png","owner":{"name":"Ada"}}]"#,
    )
    .unwrap();
    assert!(
        provider
            .check_out(&[repo.join("assets/textures/moss.png")])
            .unwrap()
            .is_empty()
    );
    // Someone else's lock is the server's refusal, passed on.
    std::fs::write(
        tools.join("git-lock--json.fail"),
        "Lock exists: assets/level.ron is locked by Bo",
    )
    .unwrap();
    let error = provider
        .check_out(&[repo.join("assets/level.ron")])
        .expect_err("Bo holds it");
    assert!(error.contains("locked by Bo"), "{error}");
    provider
        .unlock(&[repo.join("assets/textures/rock.png")], true)
        .unwrap();

    let calls = calls(&tools);
    assert!(
        calls.contains(&"lfs lock --json assets/textures/rock.png".to_owned()),
        "{calls:#?}"
    );
    assert!(
        calls.contains(&"lfs locks --verify --json".to_owned()),
        "{calls:#?}"
    );
    assert!(
        calls.contains(&"lfs lock --json assets/textures/moss.png".to_owned()),
        "{calls:#?}"
    );
    assert!(
        calls.contains(&"lfs unlock --json --force assets/textures/rock.png".to_owned()),
        "{calls:#?}"
    );
    assert!(
        calls.iter().all(|call| !call.contains("notes.txt")),
        "{calls:#?}"
    );
}

/// A Perforce workspace in a temporary folder, with a fake `p4` whose `info` names it.
fn perforce(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let workspace = scratch(name);
    std::fs::create_dir_all(workspace.join("assets/textures")).unwrap();
    std::fs::write(workspace.join("assets/textures/rock.png"), b"png").unwrap();
    std::fs::write(workspace.join("assets/level.ron"), "()\n").unwrap();
    std::fs::write(workspace.join("assets/new.wav"), b"wav").unwrap();
    let tools = scratch(&format!("{name}-tools"));
    let program = fake(&tools, "p4", (2, 2), None);
    std::fs::write(
        tools.join("p4-info.out"),
        format!(
            "... userName ada\n... clientName ada-ws\n... clientRoot {}\n",
            workspace.display()
        ),
    )
    .unwrap();
    (workspace, tools, program)
}

fn fstat(workspace: &Path, records: &[(&str, &[(&str, &str)])]) -> String {
    let mut out = String::new();
    for (path, fields) in records {
        out.push_str(&format!("... depotFile //depot/{path}\n"));
        out.push_str(&format!(
            "... clientFile {}\n",
            workspace.join(path).display()
        ));
        for (key, value) in *fields {
            out.push_str(&format!("... {key} {value}\n"));
        }
        out.push('\n');
    }
    out
}

#[test]
fn perforce_is_driven_through_a_fake_p4() {
    let (workspace, tools, program) = perforce("p4");
    let p4 = Perforce::open(&workspace.join("assets"), program.to_str().unwrap()).unwrap();
    assert_eq!(p4.cli.dir, workspace);
    assert_eq!((p4.user.as_str(), p4.client.as_str()), ("ada", "ada-ws"));
    let provider = SourceControl::Perforce(p4);
    std::fs::write(
        tools.join("p4-fstat.out"),
        fstat(
            &workspace,
            &[
                (
                    "assets/textures/rock.png",
                    &[
                        ("headType", "binary+l"),
                        ("headRev", "2"),
                        ("haveRev", "2"),
                        ("otherLock", ""),
                        ("otherLock0", "bo@bo-ws"),
                    ],
                ),
                (
                    "assets/level.ron",
                    &[("headType", "text"), ("headRev", "5"), ("haveRev", "4")],
                ),
            ],
        ),
    )
    .unwrap();
    let status = provider.status(&[workspace.join("assets")]).unwrap();
    assert_eq!(state_of(&status, "assets/level.ron"), FileState::OutOfDate);
    assert_eq!(state_of(&status, "assets/new.wav"), FileState::Untracked);
    let rock = status
        .iter()
        .find(|s| s.path == "assets/textures/rock.png")
        .unwrap();
    assert!(rock.lockable);
    assert!(rock.locked_by_other(), "{rock:?}");
    assert_eq!(rock.lock.as_ref().unwrap().owner, "bo@bo-ws");

    // Bo's lock stops a check-out.
    let error = provider
        .check_out(&[workspace.join("assets/textures/rock.png")])
        .expect_err("locked by Bo");
    assert!(error.contains("bo@bo-ws"), "{error}");
    // A depot file not yet open is opened for edit; a new file is marked for add.
    let done = provider
        .check_out(&[workspace.join("assets/level.ron")])
        .unwrap();
    assert_eq!(done, ["opened `assets/level.ron` for edit"]);
    std::fs::write(
        tools.join("p4-fstat.fail"),
        "assets/new.wav - no such file(s).\n",
    )
    .unwrap();
    std::fs::write(tools.join("p4-fstat.out"), "").unwrap();
    let done = provider
        .check_out(&[workspace.join("assets/new.wav")])
        .unwrap();
    assert_eq!(done, ["marked `assets/new.wav` for add"]);
    // Opened already: nothing to do.
    std::fs::remove_file(tools.join("p4-fstat.fail")).unwrap();
    std::fs::write(
        tools.join("p4-fstat.out"),
        fstat(
            &workspace,
            &[(
                "assets/level.ron",
                &[("action", "edit"), ("headRev", "5"), ("haveRev", "5")],
            )],
        ),
    )
    .unwrap();
    assert!(
        provider
            .check_out(&[workspace.join("assets/level.ron")])
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state_of(
            &provider
                .status(&[workspace.join("assets/level.ron")])
                .unwrap(),
            "assets/level.ron"
        ),
        FileState::CheckedOut
    );
    // A lock on a file already open is only the lock.
    let lock = provider
        .lock(&[workspace.join("assets/level.ron")])
        .unwrap();
    assert_eq!(lock[0].owner, "ada@ada-ws");
    provider
        .unlock(&[workspace.join("assets/level.ron")], true)
        .unwrap();

    let calls = calls(&tools);
    let expected = [
        "-ztag info",
        "-ztag edit assets/level.ron",
        "-ztag add assets/new.wav",
        "-ztag lock assets/level.ron",
        "-ztag unlock -f assets/level.ron",
    ];
    for call in expected {
        assert!(calls.contains(&call.to_owned()), "`{call}` in {calls:#?}");
    }
    assert!(
        calls.contains(&"-ztag fstat assets/...".to_owned()),
        "a folder is asked for with `/...`: {calls:#?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| call.contains("edit assets/textures/rock.png")),
        "a file Bo holds is never opened: {calls:#?}"
    );
}

/// A project in a temporary repository whose `ackee.toml` turns on checking out on edit
/// through the fake `git`.
fn project_in_repository(name: &str) -> (PathBuf, PathBuf) {
    let repo = repository(name);
    let tools = scratch(&format!("{name}-tools"));
    let program = fake(&tools, "git", (2, 3), Some(("git", "lfs")));
    std::fs::write(
        tools.join("git-lock--json.out"),
        r#"{"id":"9","path":"assets/level.ron","owner":{"name":"Ada"}}"#,
    )
    .unwrap();
    std::fs::write(
        repo.join("ackee.toml"),
        format!(
            "[project]\nname = \"checkout\"\nlanguage = \"rust\"\n\n[game]\nscene = \"assets/level.ron\"\n\n\
             [source_control]\nprovider = \"git\"\ncheckout_on_edit = true\ngit = '{}'\n",
            program.display()
        ),
    )
    .unwrap();
    (repo, tools)
}

fn probe() -> ackee_engine::scene::format::EntityDesc {
    ackee_engine::scene::format::EntityDesc {
        name: Some("Probe".into()),
        ..Default::default()
    }
}

fn open(dir: &Path) -> Editor {
    Editor::new(
        World::new(),
        EditorOptions {
            project: Some(dir.to_owned()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|error| panic!("{error}"))
}

#[test]
fn the_editor_locks_a_lockable_file_before_it_writes_it() {
    let (repo, tools) = project_in_repository("checkout");
    let mut editor = open(&repo);
    assert!(editor.checkout_on_edit());
    editor.create(probe(), "Create").expect("an entity");
    editor.save().expect("saved, after the lock");
    let log = calls(&tools);
    assert!(
        log.contains(&"lfs lock --json assets/level.ron".to_owned()),
        "{log:#?}"
    );

    // Someone else holds it: the save is refused and the file is left as it was.
    std::fs::write(tools.join("git-lock--json.fail"), "Lock exists: held by Bo").unwrap();
    let mut editor = open(&repo);
    let before = std::fs::read_to_string(repo.join("assets/level.ron")).unwrap();
    editor.create(probe(), "Create").unwrap();
    let error = editor.save().expect_err("Bo holds the scene");
    assert!(error.contains("held by Bo"), "{error}");
    assert_eq!(
        std::fs::read_to_string(repo.join("assets/level.ron")).unwrap(),
        before
    );

    // With checking out off, nothing is asked of Git LFS.
    let count = calls(&tools).len();
    editor.set_checkout_on_edit(false);
    editor.save().expect("saved without a lock");
    assert_eq!(calls(&tools).len(), count);
}

/// Waits up to 30 s for `ready` to say yes, polling every 20 ms.
fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !ready() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "{what} never happened"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn an_extension_locks_unlocks_lists_locks_and_pages_the_status() {
    use ackee_editor_core::extension_actions::run_action;
    use serde_json::json;

    let (repo, tools) = project_in_repository("extension-locks");
    std::fs::write(
        tools.join("git-locks--verify.out"),
        r#"{"ours":[{"id":"9","path":"assets/level.ron","owner":{"name":"Ada"}}],"theirs":[{"id":"7","path":"assets/textures/moss.png","owner":{"name":"Bo"}}]}"#,
    )
    .unwrap();
    let mut editor = open(&repo);
    let mut group = None;
    let run = |editor: &mut Editor, action: &str, args: serde_json::Value| {
        let answer = run_action(editor, &mut None, action, &args);
        assert!(answer.get("error").is_none(), "{action}: {answer}");
        answer
    };

    // Everyone's locks, from the server, with paths as the extension names files.
    let locks = run(&mut editor, "vcs.locks", json!({}));
    assert_eq!(
        locks["locks"],
        json!([
            { "path": "level.ron", "owner": "Ada", "mine": true, "id": "9" },
            { "path": "textures/moss.png", "owner": "Bo", "mine": false, "id": "7" },
        ]),
        "{locks}"
    );
    let locked = run(&mut editor, "vcs.lock", json!({ "paths": ["level.ron"] }));
    assert_eq!(locked["locks"][0]["path"], "level.ron", "{locked}");
    assert_eq!(locked["locks"][0]["mine"], true, "{locked}");
    let unlocked = run(
        &mut editor,
        "vcs.unlock",
        json!({ "paths": ["textures/moss.png"], "force": true }),
    );
    assert_eq!(unlocked["unlocked"], json!(["textures/moss.png"]));
    let calls = calls(&tools);
    assert!(
        calls.contains(&"lfs lock --json assets/level.ron".to_owned()),
        "{calls:#?}"
    );
    assert!(
        calls.contains(&"lfs unlock --json --force assets/textures/moss.png".to_owned()),
        "{calls:#?}"
    );

    // Locking and unlocking name their files, and stay inside the asset folder.
    for action in ["vcs.lock", "vcs.unlock"] {
        let refused = run_action(&mut editor, &mut group, action, &json!({}));
        assert!(
            refused["error"]
                .as_str()
                .is_some_and(|why| why.contains("name the files")),
            "{refused}"
        );
        let refused = run_action(
            &mut editor,
            &mut group,
            action,
            &json!({ "paths": ["../ackee.toml"] }),
        );
        assert!(
            refused["error"]
                .as_str()
                .is_some_and(|why| why.contains("goes up a directory")),
            "{refused}"
        );
    }

    // The status a page at a time: lockable files are listed unchanged, so there are several.
    let whole = run(&mut editor, "vcs.status", json!({}));
    let total = whole["total"].as_u64().unwrap() as usize;
    assert!(total >= 3, "{whole}");
    assert!(whole.get("nextOffset").is_none(), "{whole}");
    let mut seen = Vec::new();
    let mut offset = 0;
    loop {
        let page = run(
            &mut editor,
            "vcs.status",
            json!({ "offset": offset, "limit": 2 }),
        );
        assert_eq!(page["total"], total);
        let files = page["files"].as_array().unwrap();
        assert!(files.len() <= 2, "{page}");
        seen.extend(files.iter().map(|file| file["path"].clone()));
        match page.get("nextOffset") {
            Some(next) => offset = next.as_u64().unwrap() as usize,
            None => break,
        }
    }
    let every: Vec<serde_json::Value> = whole["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].clone())
        .collect();
    assert_eq!(
        seen, every,
        "the pages together are the whole list, in order"
    );
    let past = run(&mut editor, "vcs.status", json!({ "offset": 1000 }));
    assert_eq!(past["files"], json!([]));
    let refused = run_action(
        &mut editor,
        &mut group,
        "vcs.status",
        &json!({ "limit": 0 }),
    );
    assert!(refused.get("error").is_some(), "{refused}");
}

#[test]
fn a_lock_runs_on_a_worker_thread_and_the_tabs_status_reads_again() {
    use ackee_editor_core::source_control::TaskKind;

    let (repo, tools) = project_in_repository("worker-lock");
    std::fs::write(
        tools.join("git-locks--verify.out"),
        r#"{"ours":[],"theirs":[{"id":"7","path":"assets/textures/moss.png","owner":{"name":"Bo"}}]}"#,
    )
    .unwrap();
    let mut editor = open(&repo);

    // The tab's status is the whole asset folder, apart from the content browser's.
    wait_for("the tab's status", || {
        editor.source_overview(false).has_read()
    });
    let overview = editor.source_overview(false);
    assert!(overview.error.is_none(), "{:?}", overview.error);
    assert!(
        overview.files.contains_key("assets/textures/rock.png"),
        "{:?}",
        overview.files.keys()
    );
    // The server is asked only when something asks.
    assert!(editor.server_locks(false).read_at.is_none());
    assert!(!calls(&tools).iter().any(|call| call.contains("--verify")));
    editor.server_locks(true);
    wait_for("the server's locks", || {
        editor.server_locks(false).read_at.is_some()
    });
    let locks = editor.server_locks(false);
    assert_eq!(locks.locks.len(), 1);
    assert_eq!(locks.locks[0].owner, "Bo");

    // A lock goes to a thread; a second task waits for the first.
    editor
        .start_source_task(TaskKind::Lock, vec![repo.join("assets/level.ron")])
        .unwrap();
    assert!(editor.source_task_running());
    let busy = editor
        .start_source_task(TaskKind::CheckOut, vec![repo.join("assets/level.ron")])
        .expect_err("one task at a time");
    assert!(busy.contains("still running"), "{busy}");
    let mut outcome = None;
    wait_for("the lock", || {
        outcome = editor.poll_source_task();
        outcome.is_some()
    });
    let outcome = outcome.unwrap();
    assert_eq!(outcome.kind, TaskKind::Lock);
    assert_eq!(outcome.files, 1);
    assert_eq!(outcome.result, Ok(vec!["assets/level.ron".to_owned()]));
    assert!(!editor.source_task_running());
    assert!(
        calls(&tools).contains(&"lfs lock --json assets/level.ron".to_owned()),
        "{:#?}",
        calls(&tools)
    );

    // A refusal comes back as the task's result, not a panic or a hang.
    std::fs::write(tools.join("git-lock--json.fail"), "Lock exists: held by Bo").unwrap();
    editor
        .start_source_task(TaskKind::Lock, vec![repo.join("assets/textures/moss.png")])
        .unwrap();
    let mut outcome = None;
    wait_for("the refused lock", || {
        outcome = editor.poll_source_task();
        outcome.is_some()
    });
    let error = outcome.unwrap().result.expect_err("Bo holds it");
    assert!(error.contains("held by Bo"), "{error}");
    let none = editor
        .start_source_task(TaskKind::Lock, Vec::new())
        .expect_err("no files");
    assert!(none.contains("no files"), "{none}");
}

#[test]
fn the_content_browsers_status_is_read_on_a_thread_and_found_by_path() {
    let (repo, _tools) = project_in_repository("browser");
    std::fs::write(repo.join("assets/textures/rock.png"), b"changed").unwrap();
    let mut editor = open(&repo);
    let folder = repo.join("assets/textures");
    let started = std::time::Instant::now();
    loop {
        let cache = editor.source_status(std::slice::from_ref(&folder), false);
        if let Some(status) = cache.of(&folder.join("rock.png")) {
            assert_eq!(status.state, FileState::Modified);
            assert!(status.lockable);
            break;
        }
        assert!(cache.error.is_none(), "{:?}", cache.error);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "the status never arrived"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(
        editor.source_control().map(SourceControl::kind),
        Some(ackee_editor_core::source_control::Kind::Git)
    );
}
