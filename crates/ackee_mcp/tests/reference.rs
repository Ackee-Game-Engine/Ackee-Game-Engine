//! The book's tool reference is generated from the description table, so it cannot say
//! something the server does not.

use ackee_mcp::desc::ToolDesc;

/// Line endings differ between a checkout on Windows and one elsewhere, so the comparison is
/// about the text, not the bytes.
fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim_end).collect()
}

#[test]
fn the_books_reference_is_what_the_table_would_write() {
    let path = ackee_mcp::book_reference_path();
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));
    let generated = ackee_mcp::book_reference();
    assert_eq!(
        lines(&on_disk),
        lines(&generated),
        "`{}` is out of date: run `cargo run -p ackee_mcp --example mcp_reference`",
        path.display()
    );
}

#[test]
fn the_reference_says_everything_a_client_is_told() {
    let text = ackee_mcp::book_reference();
    for tool in ackee_mcp::tools::all() {
        assert!(
            text.contains(&format!("### `{}`", tool.name)),
            "`{}` is in the reference",
            tool.name
        );
        assert!(
            text.contains(tool.summary),
            "`{}`'s summary is in the reference",
            tool.name
        );
        assert!(
            text.contains(&format!("Permission: `{}`", tool.permission.as_str())),
            "`{}`'s permission is in the reference",
            tool.name
        );
        for param in tool.params {
            assert!(
                text.contains(&format!("| `{}` |", param.name)),
                "`{}`'s `{}` is in the reference",
                tool.name,
                param.name
            );
        }
    }
}

/// A tool whose table is thin enough to be useless is caught here rather than by a confused
/// assistant.
#[test]
fn every_tool_says_enough_to_be_used() {
    for tool in ackee_mcp::tools::all() {
        let ToolDesc {
            name,
            title,
            summary,
            result,
            ..
        } = tool;
        assert!(!title.is_empty(), "`{name}` has a title");
        assert!(
            summary.len() > 20,
            "`{name}`'s summary says something: {summary:?}"
        );
        assert!(summary.ends_with('.'), "`{name}`'s summary is a sentence");
        assert!(
            result.len() > 10,
            "`{name}` says what it returns: {result:?}"
        );
        for param in tool.params {
            assert!(
                param.doc.len() > 2,
                "`{name}`'s `{}` says what it is",
                param.name
            );
        }
    }
}

#[test]
fn the_book_links_the_reference_from_its_summary() {
    let summary =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/book/src/SUMMARY.md");
    let text = std::fs::read_to_string(&summary).expect("the summary is there");
    assert!(text.contains("reference/mcp-tools.md"), "{text}");
    assert!(text.contains("assistants.md"), "{text}");
}
