//! A registry describing a small engine and module, shared by the compiler tests.

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use ackee_graph::{CompileOutput, ComponentDesc, GraphAsset, NodeRegistry};
use ackee_reflect::{
    EnumDesc, EventDesc, FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, TypeDesc,
};
use ackee_scene::reflected::EngineComponents;

pub fn function(
    name: &str,
    flags: FunctionFlags,
    params: &[(&str, TypeDesc)],
    returns: Option<TypeDesc>,
) -> FunctionDesc {
    FunctionDesc {
        name: name.into(),
        flags: flags | FunctionFlags::GRAPH_CALLABLE,
        params: params
            .iter()
            .map(|(n, ty)| ParamDesc {
                name: (*n).into(),
                ty: ty.clone(),
            })
            .collect(),
        returns,
    }
}

pub fn door_mode() -> Arc<EnumDesc> {
    Arc::new(EnumDesc {
        name: "DoorMode".into(),
        values: vec![("Swinging".into(), 0), ("Sliding".into(), 1)],
    })
}

pub fn registry() -> NodeRegistry {
    let mut registry = NodeRegistry::with_builtins();
    registry.add_natives(&[
        function(
            "log",
            FunctionFlags::default(),
            &[("message", TypeDesc::String)],
            None,
        ),
        function(
            "find_entity",
            FunctionFlags::PURE,
            &[("name", TypeDesc::String)],
            Some(TypeDesc::Entity),
        ),
        function(
            "play_sound",
            FunctionFlags::default(),
            &[("path", TypeDesc::Asset), ("volume", TypeDesc::F32)],
            None,
        ),
    ]);
    registry.add_engine_components(&EngineComponents::with_scene_components());
    registry.add_enum("doors.DoorMode", door_mode());
    registry.add_component(ComponentDesc {
        name: "keypad_rust.Keypad".into(),
        fields: vec![FieldDesc::new("code", TypeDesc::String, 0)],
        read_only: Vec::new(),
        functions: vec![function(
            "CheckCode",
            FunctionFlags::default(),
            &[("Code", TypeDesc::String)],
            Some(TypeDesc::Bool),
        )],
        events: vec![EventDesc {
            name: "CodeAccepted".into(),
            params: vec![ParamDesc {
                name: "Code".into(),
                ty: TypeDesc::String,
            }],
        }],
    });
    registry
}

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
