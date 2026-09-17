//! A scripted client through the handshake, every method, malformed input and cancellation.
//!
//! The client is `ackee_mcp::testing::Harness`, which hands messages to a [`Server`] in this
//! thread and collects what it writes, so the whole protocol is tested without a process or a
//! pipe. The tools it calls are `DemoTools`, which exercises every parameter type the
//! description table can express.

use ackee_core::log::LogBuffer;
use ackee_mcp::desc::{Permission, check_table};
use ackee_mcp::jsonrpc::{
    INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, NOT_INITIALIZED, PARSE_ERROR,
};
use ackee_mcp::logging::{LogLevel, LogPump};
use ackee_mcp::testing::{DEMO_TOOLS, DemoTools, Harness};
use ackee_mcp::{PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS, Server, reference};
use serde_json::{Value, json};

/// The error code of an answer, or `None` when it succeeded.
fn error_code(answer: &Value) -> Option<i64> {
    answer.pointer("/error/code").and_then(Value::as_i64)
}

fn text_of(result: &Value) -> String {
    result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

// ----- The handshake -----------------------------------------------------------------------

#[test]
fn initialize_agrees_a_version_and_names_the_server() {
    let mut harness = Harness::new();
    let result = harness.result(
        "initialize",
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        }),
    );
    assert_eq!(result["protocolVersion"], PROTOCOL_VERSION);
    assert_eq!(result["serverInfo"]["name"], "ackee");
    assert!(result["capabilities"]["tools"].is_object());
    assert!(result["capabilities"]["resources"].is_object());
    assert!(result["capabilities"]["prompts"].is_object());
    assert!(result["capabilities"]["logging"].is_object());
    assert_eq!(result["instructions"], "A demo server.");
}

#[test]
fn every_supported_version_is_echoed_and_an_unknown_one_falls_back() {
    for version in SUPPORTED_PROTOCOL_VERSIONS {
        let mut harness = Harness::new();
        let result = harness.result(
            "initialize",
            json!({ "protocolVersion": version, "capabilities": {} }),
        );
        assert_eq!(result["protocolVersion"], *version);
    }
    let mut harness = Harness::new();
    let result = harness.result(
        "initialize",
        json!({ "protocolVersion": "1999-01-01", "capabilities": {} }),
    );
    assert_eq!(result["protocolVersion"], PROTOCOL_VERSION);
}

#[test]
fn initialize_needs_a_version() {
    let mut harness = Harness::new();
    let answer = harness.request("initialize", json!({ "capabilities": {} }));
    assert_eq!(error_code(&answer), Some(INVALID_PARAMS));
}

#[test]
fn nothing_but_initialize_and_ping_is_answered_before_the_handshake() {
    let mut harness = Harness::new();
    assert!(harness.result("ping", json!({})).is_object());
    for method in ["tools/list", "resources/list", "prompts/list"] {
        let answer = harness.request(method, json!({}));
        assert_eq!(error_code(&answer), Some(NOT_INITIALIZED), "{method}");
    }
    harness.initialize();
    assert!(harness.result("tools/list", json!({}))["tools"].is_array());
}

#[test]
fn ping_is_answered_with_an_empty_result() {
    let mut harness = Harness::new();
    harness.initialize();
    assert_eq!(harness.result("ping", json!({})), json!({}));
}

// ----- Tools -------------------------------------------------------------------------------

#[test]
fn tools_list_carries_the_table_and_its_schema() {
    let mut harness = Harness::new();
    harness.initialize();
    let result = harness.result("tools/list", json!({}));
    let tools = result["tools"].as_array().expect("an array of tools");
    assert_eq!(tools.len(), DEMO_TOOLS.len());
    assert!(result.get("nextCursor").is_none());

    let echo = tools
        .iter()
        .find(|tool| tool["name"] == "demo.echo")
        .expect("demo.echo");
    assert_eq!(echo["title"], "Echo");
    assert!(
        echo["description"]
            .as_str()
            .expect("a description")
            .contains("Returns the text")
    );
    let schema = &echo["inputSchema"];
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["required"], json!(["text"]));
    assert_eq!(schema["properties"]["text"]["type"], "string");
    assert_eq!(schema["properties"]["times"]["type"], "integer");
    assert_eq!(schema["properties"]["times"]["minimum"], 0);
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(echo["annotations"]["readOnlyHint"], true);

    // Nested and list types reach the schema whole.
    let describe = tools
        .iter()
        .find(|tool| tool["name"] == "demo.describe")
        .expect("demo.describe");
    let shape = &describe["inputSchema"]["properties"]["shape"];
    assert_eq!(shape["type"], "object");
    assert_eq!(
        shape["properties"]["kind"]["enum"],
        json!(["box", "sphere"])
    );
    assert_eq!(shape["required"], json!(["kind"]));
    assert_eq!(
        describe["inputSchema"]["properties"]["tags"]["items"]["type"],
        "string"
    );
}

#[test]
fn a_tool_runs_and_answers() {
    let mut harness = Harness::new();
    harness.initialize();
    let result = harness.call("demo.echo", json!({ "text": "hi", "times": 3 }));
    assert_eq!(result["isError"], false);
    assert_eq!(text_of(&result), "hihihi");

    let result = harness.call("demo.echo", json!({ "text": "hi", "shout": true }));
    assert_eq!(text_of(&result), "HI");
}

#[test]
fn structured_content_comes_back_with_a_text_rendering() {
    let mut harness = Harness::new();
    harness.initialize();
    let result = harness.call(
        "demo.describe",
        json!({
            "shape": { "kind": "sphere", "size": 2.5 },
            "tags": ["round", "smooth"],
            "at": "props/ball.ron",
            "extra": { "note": 1 },
        }),
    );
    let structured = &result["structuredContent"];
    assert_eq!(structured["shape"]["kind"], "sphere");
    assert_eq!(structured["tags"], json!(["round", "smooth"]));
    assert_eq!(structured["at"], "props/ball.ron");
    assert_eq!(structured["extra"]["note"], 1);
    // The same answer is in the text block, for clients that read only that.
    assert!(text_of(&result).contains("sphere"));
}

#[test]
fn an_image_result_carries_base64_png() {
    let mut harness = Harness::new();
    harness.initialize();
    let result = harness.call("demo.image", json!({}));
    let image = &result["content"][1];
    assert_eq!(image["type"], "image");
    assert_eq!(image["mimeType"], "image/png");
    let data = image["data"].as_str().expect("base64");
    let bytes = ackee_mcp::base64::decode(data).expect("valid base64");
    assert_eq!(&bytes[1..4], b"PNG");
}

#[test]
fn a_failed_tool_is_a_result_with_is_error_not_a_protocol_error() {
    let mut harness = Harness::new();
    harness.initialize();
    let answer = harness.request(
        "tools/call",
        json!({ "name": "demo.fail", "arguments": { "why": "no" } }),
    );
    assert_eq!(error_code(&answer), None, "a failed tool is not an error");
    let result = &answer["result"];
    assert_eq!(result["isError"], true);
    assert_eq!(text_of(result), "no");
    assert_eq!(result["structuredContent"]["tool"], "demo.fail");
}

#[test]
fn a_call_that_does_not_match_the_table_is_refused() {
    let mut harness = Harness::new();
    harness.initialize();
    let cases: &[(Value, &str)] = &[
        (json!({ "name": "demo.nope" }), "unknown tool"),
        (json!({ "arguments": {} }), "no name"),
        (
            json!({ "name": "demo.echo", "arguments": { } }),
            "a required argument is missing",
        ),
        (
            json!({ "name": "demo.echo", "arguments": { "text": 7 } }),
            "the wrong type",
        ),
        (
            json!({ "name": "demo.echo", "arguments": { "text": "a", "nope": 1 } }),
            "an argument the table does not declare",
        ),
        (
            json!({ "name": "demo.echo", "arguments": { "text": "a", "times": -1 } }),
            "below the minimum",
        ),
        (
            json!({ "name": "demo.describe", "arguments": { "shape": { "kind": "cone" } } }),
            "outside the enum",
        ),
        (
            json!({ "name": "demo.describe", "arguments": { "shape": { "kind": "box" }, "tags": [1] } }),
            "the wrong type inside an array",
        ),
        (
            json!({ "name": "demo.echo", "arguments": [] }),
            "arguments that are not an object",
        ),
    ];
    for (params, what) in cases {
        let answer = harness.request("tools/call", params.clone());
        assert_eq!(error_code(&answer), Some(INVALID_PARAMS), "{what}");
    }
    // The server still works afterwards.
    assert_eq!(
        text_of(&harness.call("demo.echo", json!({ "text": "ok" }))),
        "ok"
    );
}

#[test]
fn a_tool_needing_a_permission_the_server_lacks_is_neither_listed_nor_run() {
    let mut harness = Harness::with(Box::new(DemoTools::default()), vec![Permission::Read]);
    harness.initialize();
    let listed: Vec<String> = harness.result("tools/list", json!({}))["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(listed.contains(&"demo.echo".to_string()));
    assert!(!listed.contains(&"demo.write".to_string()));
    assert!(!listed.contains(&"demo.slow".to_string()));

    let result = harness.call("demo.write", json!({ "note": "hello" }));
    assert_eq!(result["isError"], true);
    assert!(text_of(&result).contains("`edit` permission"));
}

#[test]
fn a_listing_pages_from_a_cursor() {
    let mut harness = Harness::new();
    harness.initialize();
    let all = harness.result("tools/list", json!({}))["tools"]
        .as_array()
        .expect("tools")
        .len();
    let rest = harness.result("tools/list", json!({ "cursor": "2" }));
    assert_eq!(rest["tools"].as_array().expect("tools").len(), all - 2);
    for cursor in [json!("99"), json!("not a number"), json!(2)] {
        let answer = harness.request("tools/list", json!({ "cursor": cursor }));
        assert_eq!(error_code(&answer), Some(INVALID_PARAMS), "{cursor}");
    }
}

// ----- Resources and prompts -----------------------------------------------------------------

#[test]
fn resources_are_listed_read_and_templated() {
    let mut harness = Harness::new();
    harness.initialize();
    harness.call("demo.write", json!({ "note": "first" }));

    let listed = harness.result("resources/list", json!({}));
    let uris: Vec<&str> = listed["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .filter_map(|entry| entry["uri"].as_str())
        .collect();
    assert!(uris.contains(&"ackee://demo/notes"));
    assert!(uris.contains(&"ackee://demo/note/0"));

    let read = harness.result("resources/read", json!({ "uri": "ackee://demo/notes" }));
    assert_eq!(read["contents"][0]["text"], "first");
    assert_eq!(read["contents"][0]["mimeType"], "text/plain");

    let templated = harness.result(
        "resources/read",
        json!({ "uri": "ackee://demo/echo/hello" }),
    );
    assert_eq!(templated["contents"][0]["text"], "hello");

    let templates = harness.result("resources/templates/list", json!({}));
    assert_eq!(
        templates["resourceTemplates"][0]["uriTemplate"],
        "ackee://demo/echo/{text}"
    );

    for params in [json!({}), json!({ "uri": "ackee://nope" })] {
        let answer = harness.request("resources/read", params);
        assert_eq!(error_code(&answer), Some(INVALID_PARAMS));
    }
}

#[test]
fn prompts_are_listed_and_built() {
    let mut harness = Harness::new();
    harness.initialize();
    let listed = harness.result("prompts/list", json!({}));
    assert_eq!(listed["prompts"][0]["name"], "demo.greet");
    assert_eq!(listed["prompts"][0]["arguments"][0]["name"], "who");
    assert_eq!(listed["prompts"][0]["arguments"][0]["required"], true);

    let got = harness.result(
        "prompts/get",
        json!({ "name": "demo.greet", "arguments": { "who": "Ada" } }),
    );
    assert_eq!(got["messages"][0]["role"], "user");
    assert_eq!(got["messages"][0]["content"]["text"], "Say hello to Ada.");

    for params in [
        json!({ "name": "demo.nope" }),
        json!({ "name": "demo.greet", "arguments": {} }),
        json!({ "name": "demo.greet", "arguments": { "who": 1 } }),
    ] {
        let answer = harness.request("prompts/get", params);
        assert_eq!(error_code(&answer), Some(INVALID_PARAMS));
    }
}

// ----- Progress, cancellation and logging ------------------------------------------------------

#[test]
fn a_long_tool_streams_progress_only_when_it_is_asked_for() {
    let mut harness = Harness::new();
    harness.initialize();

    let quiet = harness.send(
        "tools/call",
        json!({ "name": "demo.slow", "arguments": { "steps": 3 } }),
    );
    assert_eq!(quiet.len(), 1, "no progress without a token");

    let messages = harness.send(
        "tools/call",
        json!({
            "name": "demo.slow",
            "arguments": { "steps": 3 },
            "_meta": { "progressToken": "tok" },
        }),
    );
    let progress: Vec<&Value> = messages
        .iter()
        .filter(|message| message["method"] == "notifications/progress")
        .collect();
    assert_eq!(progress.len(), 3);
    assert_eq!(progress[0]["params"]["progressToken"], "tok");
    assert_eq!(progress[0]["params"]["progress"], 1.0);
    assert_eq!(progress[2]["params"]["total"], 3.0);
    assert_eq!(
        messages.last().expect("an answer")["result"]["structuredContent"]["counted"],
        3
    );
}

#[test]
fn a_cancelled_call_stops_and_is_left_unanswered() {
    let mut harness = Harness::new();
    harness.initialize();
    // The reader records the id the moment the notification arrives, which is what lets a
    // call in flight see it.
    harness.cancel(harness.next_id());
    let messages = harness.send(
        "tools/call",
        json!({ "name": "demo.slow", "arguments": { "steps": 1000 } }),
    );
    assert!(
        messages.iter().all(|message| message.get("id").is_none()),
        "a cancelled call must not be answered: {messages:?}"
    );
    // The id is forgotten, so the next call is not cancelled too.
    assert_eq!(
        text_of(&harness.call("demo.echo", json!({ "text": "still here" }))),
        "still here"
    );
}

#[test]
fn log_lines_reach_the_client_once_a_level_is_set() {
    let buffer = LogBuffer::new(64);
    let mut harness = Harness::new();
    harness
        .server
        .set_log_pump(LogPump::new(Some(buffer.clone())));
    harness.initialize();

    // Nothing is sent before the client asks for it.
    buffer.push("2026-09-16T00:00:00Z  INFO ackee: before");
    let quiet = harness.send("ping", json!({}));
    assert_eq!(quiet.len(), 1);

    harness.result("logging/setLevel", json!({ "level": "warning" }));
    buffer.push("2026-09-16T00:00:01Z  INFO ackee: chatter");
    buffer.push("2026-09-16T00:00:02Z  WARN ackee: listen");
    let messages = harness.send("ping", json!({}));
    let logs: Vec<&Value> = messages
        .iter()
        .filter(|message| message["method"] == "notifications/message")
        .collect();
    assert_eq!(logs.len(), 1, "only lines at or above the level: {logs:?}");
    assert_eq!(logs[0]["params"]["level"], "warning");
    assert!(
        logs[0]["params"]["data"]
            .as_str()
            .expect("a line")
            .contains("listen")
    );

    let answer = harness.request("logging/setLevel", json!({ "level": "loud" }));
    assert_eq!(error_code(&answer), Some(INVALID_PARAMS));
    assert_eq!(harness.server.log_level(), Some(LogLevel::Warning));
}

// ----- Malformed input ---------------------------------------------------------------------

#[test]
fn malformed_messages_are_answered_with_errors_and_never_crash() {
    let mut harness = Harness::new();
    harness.initialize();
    let cases: &[(&str, i64)] = &[
        ("{", PARSE_ERROR),
        ("not json", PARSE_ERROR),
        ("[]", INVALID_REQUEST),
        (
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
            INVALID_REQUEST,
        ),
        ("7", INVALID_REQUEST),
        (r#""text""#, INVALID_REQUEST),
        (r#"{"id":1,"method":"ping"}"#, INVALID_REQUEST),
        (
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            INVALID_REQUEST,
        ),
        (
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            INVALID_REQUEST,
        ),
        (
            r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
            INVALID_REQUEST,
        ),
        (r#"{"jsonrpc":"2.0","id":1,"method":7}"#, INVALID_REQUEST),
        (r#"{"jsonrpc":"2.0","id":1}"#, INVALID_REQUEST),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[]}"#,
            INVALID_PARAMS,
        ),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#,
            METHOD_NOT_FOUND,
        ),
    ];
    for (line, code) in cases {
        let messages = harness.line(line);
        assert_eq!(messages.len(), 1, "{line}");
        assert_eq!(error_code(&messages[0]), Some(*code), "{line}");
    }
    // An error keeps the id when the message carried a usable one, and is null otherwise.
    let answered = harness.line(r#"{"jsonrpc":"2.0","id":"abc","method":"nope"}"#);
    assert_eq!(answered[0]["id"], "abc");
    assert_eq!(harness.line("{")[0]["id"], Value::Null);

    // A notification that cannot be read is dropped, and an answer to a request the server
    // never sent is ignored.
    assert!(
        harness
            .line(r#"{"jsonrpc":"2.0","method":"nope"}"#)
            .is_empty()
    );
    assert!(
        harness
            .line(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#)
            .is_empty()
    );

    assert_eq!(
        text_of(&harness.call("demo.echo", json!({ "text": "fine" }))),
        "fine"
    );
}

// ----- The table itself --------------------------------------------------------------------

#[test]
fn the_description_table_is_sound() {
    let tools: Vec<_> = DEMO_TOOLS.iter().collect();
    assert_eq!(check_table(&tools), Vec::<String>::new());
}

#[test]
fn every_declared_argument_is_read_by_its_handler() {
    // A parameter in the table that no handler ever looks at is the drift the table exists to
    // prevent, so the demo tools are called with every argument and asked what they read.
    let mut harness = Harness::new();
    harness.initialize();
    harness.call(
        "demo.echo",
        json!({ "text": "a", "times": 1, "shout": false }),
    );
    harness.call(
        "demo.describe",
        json!({ "shape": { "kind": "box", "size": 1.0 }, "tags": [], "at": "a", "extra": 1 }),
    );
    harness.call("demo.slow", json!({ "steps": 1 }));
    harness.call("demo.fail", json!({ "why": "x" }));
    harness.call("demo.image", json!({}));
    harness.call("demo.write", json!({ "note": "n" }));
    assert_eq!(harness.server.unread_arguments(), Vec::<String>::new());
}

#[test]
fn the_books_reference_is_generated_from_the_table() {
    let tools: Vec<_> = DEMO_TOOLS.iter().collect();
    let text = reference(&tools);
    assert!(text.contains("## `demo`"));
    assert!(text.contains("### `demo.echo`"));
    assert!(text.contains("| `text` | string | required |"));
    assert!(text.contains("Permission: `edit`"));
    assert!(text.contains("Streams progress and can be cancelled"));
}

#[test]
fn a_server_with_no_tools_still_speaks_the_protocol() {
    let recorder = ackee_mcp::testing::Recorder::default();
    let cancellations = std::sync::Arc::new(ackee_mcp::Cancellations::default());
    let outbox = ackee_mcp::Outbox::new(Box::new(recorder.clone()));
    let server = Server::new(Default::default(), outbox, cancellations);
    assert!(server.tools().is_empty());
}
