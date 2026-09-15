//! A registry describing a small engine and module, shared by the compiler tests.

#![allow(dead_code)]

use std::path::Path;

use ackee_graph::{CompileOutput, GraphAsset};

#[allow(unused_imports)]
pub use ackee_graph::fuzzing::{door_mode, function, registry};

pub fn parse(text: &str) -> GraphAsset {
    GraphAsset::parse(text, Path::new("test.graph.ron")).unwrap_or_else(|e| panic!("{e}"))
}

pub fn compile(text: &str) -> CompileOutput {
    parse(text).compile(&registry())
}

pub fn messages(output: &CompileOutput) -> Vec<String> {
    output.diagnostics.iter().map(ToString::to_string).collect()
}

/// Compiles, requiring success, and returns the disassembly of every body.
pub fn disassemble(text: &str) -> String {
    let output = compile(text);
    let graph = output
        .graph
        .as_ref()
        .unwrap_or_else(|| panic!("compile failed: {:#?}", messages(&output)));
    let mut out = String::new();
    for body in &graph.bodies {
        out.push_str(&format!("{:?}\n", body.section));
        out.push_str(&graph.disassemble(body));
    }
    out
}

/// Compiles and compares the disassembly, printing it whole when it differs.
pub fn assert_disassembly(text: &str, expected: &str) {
    let actual = disassemble(text);
    if actual != expected {
        panic!(
            "the code differs; it is now:
{actual}"
        );
    }
}
