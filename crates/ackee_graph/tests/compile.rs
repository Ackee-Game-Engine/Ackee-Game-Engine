//! The compiler: code for events, functions, flow control, latent nodes and macros, and
//! the errors it reports.

mod support;

use ackee_graph::compile::{BodyKind, Instr, Origin, Reg, SlotType, implicit_conversion};
use ackee_graph::{EventOp, NodeId, Section};
use ackee_reflect::{PropertyValue, TypeDesc};
use support::{assert_disassembly, compile, messages};

/// An asset with the given variables, one event graph and functions (RON fragments).
fn asset(variables: &str, nodes: &str, links: &str, functions: &str) -> String {
    format!(
        r#"(
    version: 1,
    kind: Component,
    variables: [{variables}],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [{nodes}],
            links: [{links}],
        ),
    ],
    functions: [{functions}],
)"#
    )
}

#[test]
fn an_event_calls_a_native_with_a_constant() {
    let text = asset(
        "",
        r#"(id: 1, key: "event.BeginPlay"), (id: 2, key: "native.log", pins: {"message": "hello"})"#,
        r#"(from: (1, "then"), to: (2, "exec"))"#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  CallNative log ("hello") -> ()                   ; node 2
  1  Ret                                              ; node 2
"#,
    );
    let graph = compile(&text).graph.unwrap();
    assert_eq!(graph.events.len(), 1);
    assert_eq!(graph.events[0].op, EventOp::BeginPlay);
    assert_eq!(graph.events[0].entry.0, 0);
    assert_eq!(graph.events[0].node, NodeId(1));
    assert_eq!(graph.bodies[0].kind, BodyKind::EventGraph);
    assert_eq!(graph.constants, [PropertyValue::String("hello".into())]);
}

#[test]
fn pure_nodes_run_once_per_step_with_implicit_conversions() {
    let text = asset(
        r#"(name: "count", type: "i32", default: Some(2.0))"#,
        r#"
        (id: 1, key: "event.Tick"),
        (id: 2, key: "flow.Branch"),
        (id: 3, key: "math.Greater.f32"),
        (id: 4, key: "self.get.count"),
        (id: 5, key: "self.set.count"),
        (id: 6, key: "math.Multiply.i32"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (4, "Value"), to: (3, "A")),
        (from: (1, "DeltaSeconds"), to: (3, "B")),
        (from: (3, "Result"), to: (2, "Condition")),
        (from: (2, "True"), to: (5, "exec")),
        (from: (4, "Value"), to: (6, "A")),
        (from: (4, "Value"), to: (6, "B")),
        (from: (6, "Result"), to: (5, "Value")),
        "#,
        "",
    );
    // `count` is loaded once for the Branch and once (not twice) for the Set; the i32 is
    // widened for the f32 comparison.
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  LoadVar r1 <- count                              ; node 4
  1  Convert i32->f32 r2 <- r1                        ; node 3
  2  Greater.f32 r3 <- r2, r0                         ; node 3
  3  JumpIfNot r3 -> 5                                ; node 2
  4  Jump -> 6                                        ; node 2
  5  Ret                                              ; node 2
  6  LoadVar r1 <- count                              ; node 4
  7  Multiply.i32 r4 <- r1, r1                        ; node 6
  8  StoreVar count <- r4                             ; node 5
  9  Ret                                              ; node 5
"#,
    );
    let graph = compile(&text).graph.unwrap();
    assert_eq!(graph.events[0].params, [Reg(0)]);
    assert_eq!(graph.variables[0].name, "count");
    assert_eq!(graph.variables[0].default, PropertyValue::I32(2));
    assert_eq!(graph.bodies[0].registers[0], SlotType::Value(TypeDesc::F32));
}

#[test]
fn wildcards_take_their_types_from_what_feeds_them() {
    let text = asset(
        r#"(name: "sounds", type: "array<asset>"), (name: "mode", type: "DoorMode")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.ForEach"),
        (id: 3, key: "self.get.sounds"),
        (id: 4, key: "native.log"),
        (id: 5, key: "flow.Branch"),
        (id: 6, key: "math.Equal.enum", pins: {"B": "Sliding"}),
        (id: 7, key: "self.get.mode"),
        (id: 8, key: "flow.Select", pins: {"Option_1": 0.5}),
        (id: 9, key: "native.play_sound"),
        "#,
        r#"
        (from: (1, "then"), to: (5, "exec")),
        (from: (7, "Value"), to: (6, "A")),
        (from: (6, "Result"), to: (5, "Condition")),
        (from: (5, "True"), to: (2, "exec")),
        (from: (3, "Value"), to: (2, "Array")),
        (from: (2, "LoopBody"), to: (9, "exec")),
        (from: (2, "Element"), to: (9, "path")),
        (from: (2, "Index"), to: (8, "Index")),
        (from: (8, "Result"), to: (9, "volume")),
        (from: (2, "Completed"), to: (4, "exec")),
        (from: (2, "Element"), to: (4, "message")),
        "#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  LoadVar r0 <- mode                               ; node 7
  1  Equal.enum r1 <- r0, 1                           ; node 6
  2  JumpIfNot r1 -> 4                                ; node 5
  3  Jump -> 5                                        ; node 5
  4  Ret                                              ; node 5
  5  LoadVar r2 <- sounds                             ; node 3
  6  ArrayLen r5 <- r2                                ; node 2
  7  Copy r3 <- 0                                     ; node 2
  8  Less.i32 r6 <- r3, r5                            ; node 2
  9  JumpIfNot r6 -> 14                               ; node 2
 10  ArrayGet r4 <- r2[r3]                            ; node 2
 11  CallLocal -> 17                                  ; node 2
 12  Add.i32 r3 <- r3, 1                              ; node 2
 13  Jump -> 8                                        ; node 2
 14  Convert asset->string r7 <- r4                   ; node 4
 15  CallNative log (r7) -> ()                        ; node 4
 16  Ret                                              ; node 4
 17  Select r8 <- [0, 0.5] at r3                      ; node 8
 18  CallNative play_sound (r4, r8) -> ()             ; node 9
 19  Ret                                              ; node 9
"#,
    );
}

#[test]
fn functions_take_parameters_use_locals_and_return_outputs() {
    let text = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.call.Clamp", pins: {"value": 12.0}),
        (id: 3, key: "native.log"),
        (id: 4, key: "string.From.i32"),
        "#,
        r#"
        (from: (1, "then"), to: (3, "exec")),
        (from: (2, "low"), to: (4, "Value")),
        (from: (4, "Result"), to: (3, "message")),
        "#,
        r#"(
            name: "Clamp",
            inputs: [
                (name: "value", type: "i32"),
            ],
            outputs: [
                (name: "low", type: "i32"),
                (name: "high", type: "bool"),
            ],
            flags: [pure],
            locals: [
                (name: "limit", type: "i32", default: Some(10.0)),
            ],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "math.Min.i32"),
                (id: 3, key: "local.get.limit"),
                (id: 4, key: "math.Greater.i32"),
                (id: 5, key: "function.Return"),
            ],
            links: [
                (from: (1, "then"), to: (5, "exec")),
                (from: (1, "value"), to: (2, "A")),
                (from: (3, "Value"), to: (2, "B")),
                (from: (1, "value"), to: (4, "A")),
                (from: (3, "Value"), to: (4, "B")),
                (from: (2, "Result"), to: (5, "low")),
                (from: (4, "Result"), to: (5, "high")),
            ],
        )"#,
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  Call Clamp (12) -> (r0, r1)                      ; node 2
  1  ToString.i32 r2 <- r0                            ; node 4
  2  CallNative log (r2) -> ()                        ; node 3
  3  Ret                                              ; node 3
Function("Clamp")
  0  Copy r0 <- 10                                    ; node 1
  1  Copy r2 <- r0                                    ; node 3
  2  Min.i32 r3 <- r1, r2                             ; node 2
  3  Greater.i32 r4 <- r1, r2                         ; node 4
  4  Return (r3, r4)                                  ; node 5
"#,
    );
    let graph = compile(&text).graph.unwrap();
    let clamp = graph.function("Clamp").unwrap();
    assert_eq!(
        clamp.kind,
        BodyKind::Function {
            params: vec![Reg(1)],
            outputs: vec![
                SlotType::Value(TypeDesc::I32),
                SlotType::Value(TypeDesc::Bool)
            ],
            pure: true
        }
    );
    assert_eq!(graph.functions, [("Clamp".to_owned(), 1)]);
}

#[test]
fn flow_control_lowers_to_jumps_and_local_calls() {
    let text = asset(
        r#"(name: "hits", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.Sequence", settings: {"outputs": 3.0}),
        (id: 3, key: "flow.DoOnce"),
        (id: 4, key: "native.log", pins: {"message": "once"}),
        (id: 5, key: "flow.FlipFlop"),
        (id: 6, key: "native.log", pins: {"message": "a"}),
        (id: 7, key: "flow.SwitchInt", settings: {"cases": [1.0, 2.0]}),
        (id: 8, key: "self.get.hits"),
        (id: 9, key: "native.log", pins: {"message": "two"}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "then_0"), to: (3, "exec")),
        (from: (3, "Completed"), to: (4, "exec")),
        (from: (2, "then_1"), to: (5, "exec")),
        (from: (5, "A"), to: (6, "exec")),
        (from: (2, "then_2"), to: (7, "exec")),
        (from: (8, "Value"), to: (7, "Selection")),
        (from: (7, "2"), to: (9, "exec")),
        "#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  CallLocal -> 15                                  ; node 2
  1  CallLocal -> 9                                   ; node 2
  2  LoadVar r0 <- hits                               ; node 8
  3  Switch r0 [1 -> 4, 2 -> 5] else -> 6             ; node 7
  4  Ret                                              ; node 7
  5  Jump -> 7                                        ; node 7
  6  Ret                                              ; node 7
  7  CallNative log ("two") -> ()                     ; node 9
  8  Ret                                              ; node 9
  9  Not.bool r1 <- r1                                ; node 5
 10  JumpIfNot r1 -> 12                               ; node 5
 11  Jump -> 13                                       ; node 5
 12  Ret                                              ; node 5
 13  CallNative log ("a") -> ()                       ; node 6
 14  Ret                                              ; node 6
 15  JumpIf r3 -> 18                                  ; node 3
 16  Copy r2 <- false                                 ; node 3
 17  Copy r3 <- true                                  ; node 3
 18  JumpIfNot r2 -> 20                               ; node 3
 19  Ret                                              ; node 3
 20  Copy r2 <- true                                  ; node 3
 21  CallNative log ("once") -> ()                    ; node 4
 22  Ret                                              ; node 4
"#,
    );
}

#[test]
fn loops_gates_and_latent_nodes() {
    let text = asset(
        r#"(name: "open", type: "bool")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.ForLoop", pins: {"Last": 3.0}),
        (id: 3, key: "flow.While", settings: {"max_iterations": 50.0}),
        (id: 4, key: "self.get.open"),
        (id: 5, key: "latent.Delay", pins: {"Duration": 0.5}),
        (id: 6, key: "flow.Gate", pins: {"StartClosed": true}),
        (id: 7, key: "native.log", pins: {"message": "through"}),
        (id: 8, key: "event.Tick"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "LoopBody"), to: (6, "Toggle")),
        (from: (2, "Completed"), to: (3, "exec")),
        (from: (4, "Value"), to: (3, "Condition")),
        (from: (3, "LoopBody"), to: (5, "exec")),
        (from: (8, "then"), to: (6, "Enter")),
        (from: (6, "Exit"), to: (7, "exec")),
        "#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  Copy r0 <- 0                                     ; node 2
  1  Greater.i32 r1 <- r0, 3                          ; node 2
  2  JumpIf r1 -> 6                                   ; node 2
  3  CallLocal -> 15                                  ; node 2
  4  Add.i32 r0 <- r0, 1                              ; node 2
  5  Jump -> 1                                        ; node 2
  6  Copy r2 <- 0                                     ; node 3
  7  LoadVar r3 <- open                               ; node 4
  8  JumpIfNot r3 -> 12                               ; node 3
  9  LoopGuard r2 max 50                              ; node 3
 10  CallLocal -> 13                                  ; node 3
 11  Jump -> 7                                        ; node 3
 12  Ret                                              ; node 3
 13  WaitSeconds 0.5                                  ; node 5
 14  Ret                                              ; node 5
 15  JumpIf r5 -> 18                                  ; node 6
 16  Not.bool r4 <- true                              ; node 6
 17  Copy r5 <- true                                  ; node 6
 18  Not.bool r4 <- r4                                ; node 6
 19  Ret                                              ; node 6
 20  JumpIf r5 -> 23                                  ; node 6
 21  Not.bool r4 <- true                              ; node 6
 22  Copy r5 <- true                                  ; node 6
 23  JumpIf r4 -> 25                                  ; node 6
 24  Ret                                              ; node 6
 25  CallNative log ("through") -> ()                 ; node 7
 26  Ret                                              ; node 7
"#,
    );
}

#[test]
fn tweens_blend_every_tick() {
    let text = asset(
        r#"(name: "color", type: "color")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "latent.Tween", pins: {"Duration": 2.0, "To": [1.0, 0.0, 0.0, 1.0]}),
        (id: 3, key: "self.get.color"),
        (id: 4, key: "self.set.color"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Value"), to: (2, "From")),
        (from: (2, "Update"), to: (4, "exec")),
        (from: (2, "Value"), to: (4, "Value")),
        "#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  LoadVar r0 <- color                              ; node 3
  1  Copy r1 <- r0                                    ; node 2
  2  Copy r2 <- (1, 0, 0, 1)                          ; node 2
  3  Max.f32 r3 <- 2, 0.000001                        ; node 2
  4  Copy r4 <- 0                                     ; node 2
  5  WaitTick                                         ; node 2
  6  WaitElapsed r5                                   ; node 2
  7  Add.f32 r4 <- r4, r5                             ; node 2
  8  Divide.f32 r6 <- r4, r3                          ; node 2
  9  Clamp.f32 r8 <- r6, 0, 1                         ; node 2
 10  Lerp.color r9 <- r1, r2, r8                      ; node 2
 11  CallLocal -> 15                                  ; node 2
 12  Less.f32 r7 <- r8, 1                             ; node 2
 13  JumpIf r7 -> 5                                   ; node 2
 14  Ret                                              ; node 2
 15  StoreVar color <- r9                             ; node 4
 16  Ret                                              ; node 4
"#,
    );
}

#[test]
fn macros_expand_in_place_with_their_values() {
    let text = r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.macro.Twice", pins: {"Text": "hi"}),
                (id: 3, key: "native.log", pins: {"message": "after"}),
            ],
            links: [
                (from: (1, "then"), to: (2, "In")),
                (from: (2, "Out"), to: (3, "exec")),
            ],
        ),
    ],
    macros: [
        (
            name: "Twice",
            inputs: [
                (name: "In", type: "exec"),
                (name: "Text", type: "string"),
            ],
            outputs: [
                (name: "Out", type: "exec"),
            ],
            nodes: [
                (id: 1, key: "macro.Entry"),
                (id: 2, key: "native.log"),
                (id: 3, key: "native.log"),
                (id: 4, key: "macro.Exit"),
            ],
            links: [
                (from: (1, "In"), to: (2, "exec")),
                (from: (1, "Text"), to: (2, "message")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (1, "Text"), to: (3, "message")),
                (from: (3, "then"), to: (4, "Out")),
            ],
        ),
    ],
)"#;
    assert_disassembly(
        text,
        r#"EventGraph("EventGraph")
  0  CallNative log ("hi") -> ()                      ; node 2 (2 inside)
  1  CallNative log ("hi") -> ()                      ; node 2 (3 inside)
  2  CallNative log ("after") -> ()                   ; node 3
  3  Ret                                              ; node 3
"#,
    );
    let graph = compile(text).graph.unwrap();
    assert_eq!(
        graph.bodies[0].origins[1],
        Origin {
            node: NodeId(2),
            inner: Some(NodeId(3))
        }
    );
    // Macros have no body of their own.
    assert_eq!(graph.bodies.len(), 1);

    let recursive = text
        .replace(
            "(id: 4, key: \"macro.Exit\"),\n            ],",
            "(id: 4, key: \"macro.Exit\"),\n                (id: 5, key: \"self.macro.Other\"),\n            ],",
        )
        .replace(
            "    macros: [\n",
            "    macros: [\n        (\n            name: \"Other\",\n            nodes: [(id: 1, key: \"self.macro.Twice\")],\n        ),\n",
        );
    let output = compile(&recursive);
    assert!(output.graph.is_none());
    assert!(
        messages(&output)
            .iter()
            .any(|m| m.contains("macro `Twice` expands itself")),
        "{:#?}",
        messages(&output)
    );
}

/// Found by fuzzing: macros that each instance the next several times multiply, so twelve
/// levels of eight instances would be 8^12 nodes; and a node id of `u32::MAX` overflowed the
/// ids handed to expanded nodes.
#[test]
fn macros_that_multiply_are_refused_and_ids_wrap() {
    let level = |i: usize| {
        let (nodes, links) = if i == 11 {
            (
                "(id: 2, key: \"native.log\", pins: {\"message\": \"deep\"}),".to_owned(),
                "(from: (1, \"In\"), to: (2, \"exec\")), (from: (2, \"then\"), to: (99, \"Out\")),"
                    .to_owned(),
            )
        } else {
            let nodes: String = (2..10)
                .map(|id| format!("(id: {id}, key: \"self.macro.M{}\"),", i + 1))
                .collect();
            let mut links = "(from: (1, \"In\"), to: (2, \"In\")),".to_owned();
            for id in 2..9 {
                links.push_str(&format!(
                    "(from: ({id}, \"Out\"), to: ({}, \"In\")),",
                    id + 1
                ));
            }
            links.push_str("(from: (9, \"Out\"), to: (99, \"Out\")),");
            (nodes, links)
        };
        format!(
            "(name: \"M{i}\", inputs: [(name: \"In\", type: \"exec\")], outputs: [(name: \"Out\", \
             type: \"exec\")], nodes: [(id: 1, key: \"macro.Entry\"), {nodes} (id: 99, key: \
             \"macro.Exit\")], links: [{links}]),"
        )
    };
    let macros: String = (0..12).map(level).collect();
    let text = format!(
        r#"(
    version: 1,
    kind: Component,
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 4294967295, key: "self.macro.M{{start}}"),
            ],
            links: [
                (from: (1, "then"), to: (4294967295, "In")),
            ],
        ),
    ],
    macros: [{macros}],
)"#
    );
    let output = compile(&text.replace("{start}", "0"));
    assert!(output.graph.is_none());
    // Reported once, where the budget ran out.
    let too_big: Vec<_> = messages(&output)
        .into_iter()
        .filter(|m| {
            m.contains(&format!(
                "expand to more than {} nodes",
                ackee_graph::compile::MAX_EXPANSION
            ))
        })
        .collect();
    assert_eq!(too_big.len(), 1, "{:#?}", messages(&output));
    // Three levels (8^2 logs) fit, with fresh ids past the top one.
    let output = compile(&text.replace("{start}", "9"));
    let graph = output
        .graph
        .as_ref()
        .unwrap_or_else(|| panic!("{:#?}", messages(&output)));
    let logs = graph.bodies[0]
        .code
        .iter()
        .filter(|i| matches!(i, ackee_graph::compile::Instr::CallNative { .. }))
        .count();
    assert_eq!(logs, 64);
}

#[test]
fn custom_events_components_and_libraries_are_called() {
    let text = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.call.Ping", pins: {"times": 3.0}),
        (id: 3, key: "event.Custom", settings: {"name": "Ping", "params": [{"name": "times", "type": "i32"}]}),
        (id: 4, key: "call.Keypad.CheckCode", pins: {"Code": "1234"}),
        (id: 5, key: "set.Transform.translation", pins: {"Value": [0.0, 1.0, 0.0]}),
        (id: 6, key: "native.find_entity", pins: {"name": "Door"}),
        (id: 7, key: "on.Keypad.CodeAccepted"),
        (id: 8, key: "native.log"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "then"), to: (4, "exec")),
        (from: (4, "then"), to: (5, "exec")),
        (from: (6, "Result"), to: (5, "Target")),
        (from: (7, "then"), to: (8, "exec")),
        (from: (7, "Code"), to: (8, "message")),
        "#,
        "",
    );
    assert_disassembly(
        &text,
        r#"EventGraph("EventGraph")
  0  CallEvent Ping (3)                               ; node 2
  1  Ret                                              ; node 2
  2  CallComponent keypad_rust.Keypad.CheckCode on entity 0v0 ("1234") -> (r1) ; node 4
  3  CallNative find_entity ("Door") -> (r2)          ; node 6
  4  SetField Transform.translation of r2 <- (0, 1, 0) ; node 5
  5  Ret                                              ; node 5
  6  CallNative log (r3) -> ()                        ; node 8
  7  Ret                                              ; node 8
"#,
    );
    let graph = compile(&text).graph.unwrap();
    let ops: Vec<EventOp> = graph.events.iter().map(|e| e.op.clone()).collect();
    assert_eq!(
        ops,
        [
            EventOp::BeginPlay,
            EventOp::Custom("Ping".into()),
            EventOp::Component {
                component: "keypad_rust.Keypad".into(),
                event: "CodeAccepted".into()
            }
        ]
    );
}

#[test]
fn type_mismatches_and_undecided_wildcards_are_errors() {
    let text = asset(
        r#"(name: "alive", type: "bool"), (name: "name", type: "string")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "native.play_sound"),
        (id: 3, key: "self.get.alive"),
        (id: 4, key: "self.get.name"),
        (id: 5, key: "flow.Select"),
        (id: 6, key: "native.log"),
        (id: 7, key: "flow.ForEach"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Value"), to: (2, "volume")),
        (from: (4, "Value"), to: (2, "path")),
        (from: (2, "then"), to: (6, "exec")),
        (from: (5, "Result"), to: (6, "message")),
        (from: (6, "then"), to: (7, "exec")),
        (from: (3, "Value"), to: (7, "Array")),
        "#,
        "",
    );
    let output = compile(&text);
    assert!(output.graph.is_none());
    assert_eq!(
        messages(&output),
        [
            "error: event graph `EventGraph`, node 7, pin `Array`: expects an array, not `bool`",
            "error: event graph `EventGraph`, node 2, pin `volume`: a `bool` can't connect to a `f32` input",
            "error: event graph `EventGraph`, node 2, pin `path`: a `string` can't connect to a `asset` input",
        ]
    );
    // Selecting strings for the log decides the Select's type from what it feeds.
    let fed = text
        .replace(r#"(from: (3, "Value"), to: (2, "volume")),"#, "")
        .replace(r#"(from: (4, "Value"), to: (2, "path")),"#, "")
        .replace(r#"(from: (3, "Value"), to: (7, "Array")),"#, "")
        .replace(r#"(from: (6, "then"), to: (7, "exec")),"#, "");
    let output = compile(&fed);
    assert!(output.errors().next().is_none(), "{:#?}", messages(&output));

    // A Select fed only its index: nothing says what it selects.
    let undecided = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.Select"),
        (id: 3, key: "native.log"),
        (id: 4, key: "math.Add.i32"),
        "#,
        r#"
        (from: (1, "then"), to: (3, "exec")),
        (from: (4, "Result"), to: (2, "Index")),
        "#,
        "",
    );
    let output = compile(&undecided);
    assert_eq!(
        messages(&output),
        [
            "error: event graph `EventGraph`, node 2, pin `Option_0`: nothing connected says what type `Option_0` is"
        ]
    );
}

#[test]
fn pure_cycles_are_errors() {
    let text = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "native.log"),
        (id: 3, key: "string.Append"),
        (id: 4, key: "string.Append"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Result"), to: (2, "message")),
        (from: (4, "Result"), to: (3, "A")),
        (from: (3, "Result"), to: (4, "B")),
        "#,
        "",
    );
    let output = compile(&text);
    assert!(output.graph.is_none());
    assert_eq!(
        messages(&output),
        [
            "error: event graph `EventGraph`, node 3: pure nodes feed each other in a cycle: 3 -> 4 -> 3",
        ]
    );
}

#[test]
fn missing_execution_links_are_reported() {
    let text = asset(
        r#"(name: "score", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "native.log"),
        (id: 3, key: "self.set.score", pins: {"Value": 5.0}),
        (id: 4, key: "string.From.i32"),
        (id: 5, key: "native.log", pins: {"message": "stray"}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Value"), to: (4, "Value")),
        (from: (4, "Result"), to: (2, "message")),
        "#,
        r#"(name: "Empty")"#,
    );
    let output = compile(&text);
    assert!(output.graph.is_none());
    assert_eq!(
        messages(&output),
        [
            "error: event graph `EventGraph`, node 3: `Set score` never runs, but node 4 reads its output into `Value`",
            "warning: event graph `EventGraph`, node 5: `log` never runs: no execution wire reaches it",
            "warning: function `Empty`: the function has no entry node, so calling it does nothing",
        ]
    );

    // Values from unknown nodes are errors; execution into them just ends the chain.
    let unknown = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "future.Thing"),
        (id: 3, key: "native.log"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "Text"), to: (3, "message")),
        "#,
        "",
    );
    let output = compile(&unknown);
    assert_eq!(
        messages(&output),
        [
            "warning: event graph `EventGraph`, node 2: unknown node `future.Thing`; it is kept but does nothing",
            "error: event graph `EventGraph`, node 3, pin `message`: the value comes from node 2, which is unknown",
        ]
    );
}

#[test]
fn implicit_conversions_widen_only() {
    use TypeDesc as T;
    for (from, to) in [
        (T::I32, T::F32),
        (T::I32, T::F64),
        (T::I32, T::I64),
        (T::U32, T::U64),
        (T::F32, T::F64),
        (T::Asset, T::String),
        (T::Enum(support::door_mode()), T::I32),
    ] {
        assert!(implicit_conversion(&from, &to), "{from} -> {to}");
    }
    for (from, to) in [
        (T::F32, T::I32),
        (T::I64, T::I32),
        (T::String, T::Asset),
        (T::Bool, T::I32),
        (T::Vec3, T::Vec4),
        (T::I32, T::Enum(support::door_mode())),
    ] {
        assert!(!implicit_conversion(&from, &to), "{from} -> {to}");
    }
}

#[test]
fn every_instruction_points_at_a_node_of_its_body() {
    let door = ackee_graph::GraphAsset::load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/door.graph.ron"),
    )
    .unwrap();
    let output = door.compile(&support::registry());
    assert!(output.errors().next().is_none(), "{:#?}", messages(&output));
    let graph = output.graph.unwrap();
    for body in &graph.bodies {
        assert_eq!(body.code.len(), body.origins.len());
        let section_nodes: Vec<NodeId> = door
            .bodies()
            .into_iter()
            .find(|(s, _)| *s == body.section)
            .map(|(_, b)| b.nodes().iter().map(|n| n.id).collect())
            .unwrap();
        for origin in &body.origins {
            // A body without an entry node is a lone Ret from no node.
            assert!(
                section_nodes.contains(&origin.node) || origin.node == NodeId(0),
                "{origin:?} in {:?}",
                body.section
            );
        }
        for instr in &body.code {
            if let Instr::Jump { target } | Instr::CallLocal { target } = instr {
                assert!((target.0 as usize) < body.code.len());
            }
        }
    }
    assert!(
        graph
            .body(&Section::EventGraph("EventGraph".into()))
            .is_some()
    );
}

#[test]
fn a_macro_that_waits_is_refused_in_a_function() {
    let text = r#"(
    version: 1,
    kind: Component,
    functions: [
        (
            name: "F",
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "self.macro.Pause"),
            ],
            links: [
                (from: (1, "then"), to: (2, "In")),
            ],
        ),
    ],
    macros: [
        (
            name: "Pause",
            inputs: [
                (name: "In", type: "exec"),
            ],
            nodes: [
                (id: 1, key: "macro.Entry"),
                (id: 2, key: "latent.Delay"),
            ],
            links: [
                (from: (1, "In"), to: (2, "exec")),
            ],
        ),
    ],
)"#;
    let output = compile(text);
    assert!(output.graph.is_none());
    assert_eq!(
        messages(&output),
        [
            "error: function `F`, node 2: the macro waits (node 2 inside it), but functions run to completion"
        ]
    );
}

/// Phase 38e: a pure node whose inputs are all constants is computed when the graph is
/// compiled. Its output register starts at the result and no instruction computes it, while
/// the same node fed by a variable is computed as it runs.
#[test]
fn a_pure_node_of_constants_is_computed_when_compiled() {
    let text = asset(
        r#"(name: "folded", type: "f32"), (name: "computed", type: "f32"), (name: "base", type: "f32", default: Some(2.0))"#,
        r#"(id: 1, key: "event.BeginPlay"),
           (id: 2, key: "self.set.folded"),
           (id: 3, key: "math.Add.f32", pins: {"A": 2.0, "B": 3.0}),
           (id: 4, key: "self.set.computed"),
           (id: 5, key: "math.Add.f32", pins: {"B": 3.0}),
           (id: 6, key: "self.get.base")"#,
        r#"(from: (1, "then"), to: (2, "exec")),
           (from: (3, "Result"), to: (2, "Value")),
           (from: (2, "then"), to: (4, "exec")),
           (from: (6, "Value"), to: (5, "A")),
           (from: (5, "Result"), to: (4, "Value"))"#,
        "",
    );
    let graph = compile(&text).graph.unwrap();
    let body = &graph.bodies[0];
    let maths: Vec<_> = body
        .code
        .iter()
        .zip(&body.origins)
        .filter(|(instr, _)| matches!(instr, Instr::Math { .. }))
        .map(|(_, origin)| origin.node)
        .collect();
    assert_eq!(maths, [NodeId(5)], "only the node fed by a variable runs");
    // The folded node's register starts at 2 + 3.
    assert_eq!(body.initial.len(), 1, "{:?}", body.initial);
    let (_, constant) = body.initial[0];
    assert_eq!(
        graph.constants[constant.0 as usize],
        PropertyValue::F32(5.0)
    );
}
