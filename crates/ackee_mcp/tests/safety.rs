//! What the server will not do: reach outside the project, run a command of its own, hand
//! back an answer without end, or act beyond what the project allows.

mod support;

use ackee_mcp::desc::{ParamType, Permission, ToolDesc};
use ackee_mcp::testing::Harness;
use serde_json::{Value, json};
use support::{failed, harness, ok, text};

/// Every tool the engine offers, in one list.
fn all_tools() -> Vec<&'static ToolDesc> {
    ackee_mcp::tools::project::TOOLS
        .iter()
        .chain(ackee_mcp::tools::assets::TOOLS)
        .chain(ackee_mcp::tools::scene::TOOLS)
        .chain(ackee_mcp::tools::terrain::TOOLS)
        .chain(ackee_mcp::tools::code::TOOLS)
        .chain(ackee_mcp::tools::graph::TOOLS)
        .chain(ackee_mcp::tools::run::TOOLS)
        .chain(ackee_mcp::tools::live::TOOLS)
        .collect()
}

#[test]
fn the_whole_table_is_sound_and_its_names_do_not_collide() {
    let tools = all_tools();
    assert_eq!(ackee_mcp::desc::check_table(&tools), Vec::<String>::new());
    assert!(tools.len() > 60, "{} tools", tools.len());
}

/// Nothing here runs a command the client chose: the engine's own tools shell out to `ackee`
/// and `cargo` with arguments the server builds, and no tool takes a command line.
#[test]
fn no_tool_takes_a_command_to_run() {
    fn names(ty: ParamType, into: &mut Vec<&'static str>) {
        match ty {
            ParamType::Object(fields) => {
                for field in fields {
                    into.push(field.name);
                    names(field.ty, into);
                }
            }
            ParamType::Array(element) => names(*element, into),
            _ => {}
        }
    }
    for tool in all_tools() {
        let mut declared: Vec<&'static str> = Vec::new();
        for param in tool.params {
            declared.push(param.name);
            names(param.ty, &mut declared);
        }
        for name in declared {
            assert!(
                !matches!(name, "command" | "shell" | "exec" | "argv" | "script"),
                "`{}` takes a `{name}`",
                tool.name
            );
        }
    }
}

/// Every tool needs one of the six permissions, and the ones that change something are never
/// `read`.
#[test]
fn a_tool_that_changes_something_is_never_read_only() {
    for tool in all_tools() {
        assert!(
            Permission::ALL.contains(&tool.permission),
            "`{}` has a permission that is not one of the six",
            tool.name
        );
        if tool.permission == Permission::Read {
            assert!(
                tool.read_only || tool.name.starts_with("logs."),
                "`{}` only needs `read` but is not read-only",
                tool.name
            );
        }
    }
}

#[test]
fn an_answer_over_the_budget_is_turned_away_with_a_reason() {
    let (_dir, _session, mut harness) = harness("budget");
    harness.server.set_budget(1024);
    // The demo's asset listing is comfortably over a kilobyte of JSON.
    let result = harness.call("assets.list", json!({ "recursive": true }));
    assert_eq!(result["isError"], true, "{result}");
    let message = text(&result);
    assert!(message.contains("over this server's"), "{message}");
    assert!(
        message.contains("`limit`"),
        "the way out is named: {message}"
    );

    // Asking for less fits.
    let result = harness.call("assets.list", json!({ "limit": 1 }));
    assert_eq!(result["isError"], false, "{result}");
}

#[test]
fn every_call_is_logged() {
    // The buffer the server's own logger fills. Another test binary may have installed a
    // subscriber first, in which case there is nothing here to read.
    let Some(logs) = ackee_engine::core::log::init_with_capture_to_stderr(256) else {
        eprintln!("skipping: a logger was already installed");
        return;
    };
    let (_dir, _session, mut harness) = harness("logged");
    logs.clear();
    harness.call("project.info", json!({}));
    harness.call("assets.list", json!({ "limit": 1 }));
    let lines = logs.lines().join("\n");
    assert!(lines.contains("project.info"), "{lines}");
    assert!(lines.contains("assets.list"), "{lines}");
}

#[test]
fn the_project_says_what_an_assistant_may_do() {
    let dir = support::project("allow");
    // The default, when the file says nothing.
    let project = ackee_project::Project::load(&dir).expect("the project loads");
    assert_eq!(
        project.manifest.mcp.allow_list(),
        "read,edit,code,build,run"
    );
    assert_eq!(
        ackee_mcp::desc::parse_allowed(&project.manifest.mcp.allow_list()).unwrap(),
        Permission::DEFAULT.to_vec()
    );

    // A project that only wants an assistant to look.
    let manifest = std::fs::read_to_string(dir.join("ackee.toml")).unwrap();
    std::fs::write(
        dir.join("ackee.toml"),
        format!("{manifest}\n[mcp]\nallow = [\"read\"]\n"),
    )
    .unwrap();
    let project = ackee_project::Project::load(&dir).expect("the project loads");
    assert_eq!(
        ackee_mcp::desc::parse_allowed(&project.manifest.mcp.allow_list()).unwrap(),
        vec![Permission::Read]
    );

    // A word that is not a permission is refused, naming the ones that are.
    let error = ackee_mcp::desc::parse_allowed("read,fly").expect_err("fly");
    assert!(error.contains("`fly` is not a permission"), "{error}");
    assert!(error.contains("live"), "{error}");
}

#[test]
fn a_read_only_server_offers_nothing_that_changes_anything() {
    let (_dir, session) = support::session("read_only_all");
    let mut harness = Harness::sets(
        |server| ackee_mcp::tools::add_all(server, session.clone(), None),
        vec![Permission::Read],
    );
    harness.initialize();
    let listed = harness.result("tools/list", json!({}));
    for tool in listed["tools"].as_array().expect("tools") {
        let name = tool["name"].as_str().expect("a name");
        assert_eq!(
            tool["_meta"]["ackee/permission"], "read",
            "`{name}` is offered to a read-only server"
        );
    }
    // And the ones it does not offer are refused with the permission they need.
    for tool in ["scene.create", "code.write", "game.run", "editor.play"] {
        let result = harness.call(tool, json!({}));
        assert_eq!(result["isError"], true, "{tool}");
        assert!(text(&result).contains("permission"), "{tool}");
    }
}

/// Every path a client can send is relative and stays inside the project or its asset root,
/// whichever area takes it.
#[test]
fn no_area_reaches_outside_the_project() {
    let (_dir, _session, mut harness) = harness("sandbox_all");
    let escapes = ["../secret", "/etc/passwd", "C:/Windows/system.ini"];
    /// A tool and the arguments that put a path into it.
    type Call<'a> = (&'a str, &'a dyn Fn(&str) -> Value);
    let calls: &[Call<'_>] = &[
        ("assets.read", &|path| json!({ "path": path })),
        ("assets.list", &|path| json!({ "path": path })),
        ("code.read", &|path| json!({ "path": path })),
        ("scene.open", &|path| json!({ "path": path })),
        ("graph.create", &|path| json!({ "path": path })),
        (
            "input.write_recording",
            &|path| json!({ "path": path, "events": [] }),
        ),
    ];
    for (tool, arguments) in calls {
        for escape in escapes {
            let message = failed(&harness.call(tool, arguments(escape)));
            assert!(
                message.contains("stay inside it") || message.contains("outside"),
                "{tool} with `{escape}`: {message}"
            );
        }
    }
}

/// The resources a client can read are the ones the areas declare; anything else is refused.
#[test]
fn only_the_declared_resources_can_be_read() {
    let (_dir, _session, mut harness) = harness("resources");
    let listed = harness.result("resources/list", json!({}));
    let uris: Vec<&str> = listed["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|entry| entry["uri"].as_str())
        .collect();
    for expected in [
        "ackee://project/manifest",
        "ackee://scene/current",
        "ackee://reflection/components",
        "ackee://reflection/natives",
        "ackee://logs",
    ] {
        assert!(uris.contains(&expected), "{expected} in {uris:?}");
    }
    for refused in [
        "file:///etc/passwd",
        "ackee://nope",
        "ackee://assets/../../secret",
    ] {
        let answer = harness.request("resources/read", json!({ "uri": refused }));
        assert!(answer.get("error").is_some(), "{refused}: {answer}");
    }
}

#[test]
fn the_books_reference_covers_every_tool() {
    let tools = all_tools();
    let text = ackee_mcp::reference(&tools);
    for tool in &tools {
        assert!(
            text.contains(&format!("### `{}`", tool.name)),
            "`{}` is in the reference",
            tool.name
        );
    }
    // One heading per area, in the order the areas were registered.
    for area in [
        "project", "assets", "scene", "terrain", "code", "graph", "game", "editor",
    ] {
        assert!(
            text.contains(&format!("## `{area}`")),
            "`{area}` has a heading"
        );
    }
}

#[test]
fn the_tools_list_pages_rather_than_growing_without_end() {
    let (_dir, _session, mut harness) = harness("paging");
    let listed = harness.result("tools/list", json!({}));
    let count = listed["tools"].as_array().expect("tools").len();
    assert!(count > 0);
    // Whatever the page size, a cursor past the end is refused rather than answered.
    let answer = harness.request("tools/list", json!({ "cursor": "99999" }));
    assert!(answer.get("error").is_some(), "{answer}");
    let _ = ok(&harness.call("project.info", json!({})));
}
