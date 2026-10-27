//! The Python package's typed wrappers (Phase 84a) are generated from the description table,
//! so a script cannot call a tool the way the server does not take it.

/// Line endings differ between a checkout on Windows and one elsewhere, so the comparison is
/// about the text, not the bytes.
fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim_end).collect()
}

#[test]
fn the_python_wrappers_are_what_the_table_would_write() {
    let path = ackee_mcp::python::bindings_path();
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read `{}`: {error}", path.display()));
    let generated = ackee_mcp::python::engine_bindings();
    assert_eq!(
        lines(&on_disk),
        lines(&generated),
        "`{}` is out of date: run `cargo run -p ackee_mcp --example mcp_python`",
        path.display()
    );
}

#[test]
fn every_tool_has_a_method_and_every_argument_a_name() {
    let text = ackee_mcp::python::engine_bindings();
    for tool in ackee_mcp::tools::all() {
        let (area, verb) = tool.name.split_once('.').expect("area.verb");
        assert!(
            text.contains(&format!("    {}: {{", serde_json::json!(tool.name))),
            "`{}` is in TOOLS",
            tool.name
        );
        assert!(
            text.contains(&format!("    def {}(", ackee_mcp::python::identifier(verb))),
            "`{}` has a method",
            tool.name
        );
        assert!(
            text.contains(&format!("self.{} = ", ackee_mcp::python::identifier(area))),
            "`{area}` is an area of Tools"
        );
        for param in tool.params {
            assert!(
                text.contains(&format!(
                    "({}, {})",
                    serde_json::json!(param.name),
                    ackee_mcp::python::identifier(param.name)
                )),
                "`{}`'s `{}` is sent under its own name",
                tool.name,
                param.name
            );
        }
    }
}
