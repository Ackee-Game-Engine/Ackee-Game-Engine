//! The debugger: a breakpoint pauses a run, steps move over, into and out of the graph's own
//! functions, pin values read from the paused frames, and runs that can't pause count the
//! stops they missed.

mod support;

use ackee_graph::vm::{self, NoHost, Program, Resumed, StackEntry, StepMode, Value};
use ackee_graph::{EventOp, NodeId, Section};

const GRAPH: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "a", type: "i32"),
        (name: "b", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.set.a", pins: {"Value": 1.0}),
                (id: 3, key: "self.call.Double"),
                (id: 4, key: "self.get.a"),
                (id: 5, key: "self.set.b"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "then"), to: (3, "exec")),
                (from: (4, "Value"), to: (3, "x")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (3, "y"), to: (5, "Value")),
            ],
        ),
    ],
    functions: [
        (
            name: "Double",
            inputs: [
                (name: "x", type: "i32"),
            ],
            outputs: [
                (name: "y", type: "i32"),
            ],
            locals: [
                (name: "tmp", type: "i32"),
            ],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "local.set.tmp"),
                (id: 3, key: "math.Multiply.i32", pins: {"B": 2.0}),
                (id: 4, key: "function.Return"),
                (id: 5, key: "local.get.tmp"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (1, "x"), to: (3, "A")),
                (from: (3, "Result"), to: (2, "Value")),
                (from: (2, "then"), to: (4, "exec")),
                (from: (5, "Value"), to: (4, "y")),
            ],
        ),
    ],
)"#;

fn program() -> Program {
    let output = support::compile(GRAPH);
    Program::new(
        output
            .graph
            .unwrap_or_else(|| panic!("{:#?}", support::messages(&support::compile(GRAPH)))),
    )
}

fn event() -> Section {
    Section::EventGraph("EventGraph".into())
}

fn double() -> Section {
    Section::Function("Double".into())
}

fn at(section: Section, node: u32) -> StackEntry {
    StackEntry {
        section,
        node: NodeId(node),
    }
}

#[test]
fn breakpoints_pause_and_steps_move_over_into_and_out() {
    let program = program();
    let mut instance = program.instantiate();
    let begin = program.event(&EventOp::BeginPlay).unwrap();
    instance
        .debugger_mut()
        .set_breakpoint(event(), NodeId(2), true);

    // The breakpoint stops the event before `a` is set; nothing else ran.
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert!(instance.debugger().unwrap().is_paused());
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(event(), 2)]
    );
    assert_eq!(instance.variable(&program, "a"), Some(&Value::I32(0)));

    let step = |instance: &mut vm::Instance, mode| {
        vm::resume(&program, instance, &mut NoHost, mode).unwrap()
    };
    // Over: the next node of the event, the call.
    assert_eq!(step(&mut instance, StepMode::Over), Resumed::Paused);
    assert_eq!(instance.variable(&program, "a"), Some(&Value::I32(1)));
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(event(), 3)]
    );
    // Into: the first node of the function, with the event below it on the stack.
    assert_eq!(step(&mut instance, StepMode::Into), Resumed::Paused);
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(double(), 2), at(event(), 3)]
    );
    // Over again: the Return, with the product computed on the way.
    assert_eq!(step(&mut instance, StepMode::Over), Resumed::Paused);
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(double(), 4), at(event(), 3)]
    );
    assert_eq!(
        vm::pin_value(&program, &instance, &double(), NodeId(3), "Result"),
        Some(Value::I32(2))
    );
    assert_eq!(
        vm::pin_value(&program, &instance, &double(), NodeId(3), "Nope"),
        None
    );
    // Out: back in the event, at the node after the call.
    assert_eq!(step(&mut instance, StepMode::Out), Resumed::Paused);
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(event(), 5)]
    );
    // The call's output is on its pin (event graph registers persist).
    assert_eq!(
        vm::pin_value(&program, &instance, &event(), NodeId(3), "y"),
        Some(Value::I32(2))
    );
    assert_eq!(step(&mut instance, StepMode::Continue), Resumed::Finished);
    assert_eq!(instance.variable(&program, "b"), Some(&Value::I32(2)));
    assert!(!instance.debugger().unwrap().is_paused());
    assert_eq!(step(&mut instance, StepMode::Continue), Resumed::NotPaused);

    // Every node that started is in the trace, in order.
    let trace: Vec<(Section, u32)> = instance
        .debugger()
        .unwrap()
        .trace()
        .map(|t| (t.section.clone(), t.node.0))
        .collect();
    assert_eq!(
        trace,
        [
            (event(), 2),
            (event(), 3),
            (double(), 2),
            (double(), 4),
            (event(), 5)
        ]
    );
}

#[test]
fn runs_that_cannot_pause_count_missed_stops() {
    let program = program();
    let mut instance = program.instantiate();
    let begin = program.event(&EventOp::BeginPlay).unwrap();
    let debugger = instance.debugger_mut();
    debugger.set_breakpoint(double(), NodeId(2), true);

    // The engine waits for a function's outputs: it runs through.
    let outputs = vm::call(
        &program,
        &mut instance,
        &mut NoHost,
        "Double",
        &[Value::I32(5)],
    )
    .unwrap();
    assert_eq!(outputs, [Value::I32(10)]);
    assert_eq!(instance.debugger().unwrap().missed(), 1);
    assert!(!instance.debugger().unwrap().is_paused());

    // An event pauses in the function; another event meanwhile runs to the end.
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert!(instance.debugger().unwrap().is_paused());
    instance.variables[1] = Value::I32(-1);
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert_eq!(instance.debugger().unwrap().missed(), 2);
    assert_eq!(instance.variable(&program, "b"), Some(&Value::I32(2)));
    instance.variables[1] = Value::I32(-1);

    // The paused event still finishes when resumed, and turning debugging off drops a pause.
    assert_eq!(
        vm::resume(&program, &mut instance, &mut NoHost, StepMode::Continue).unwrap(),
        Resumed::Finished
    );
    assert_eq!(instance.variable(&program, "b"), Some(&Value::I32(2)));
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert!(instance.debugger().unwrap().is_paused());
    instance.stop_debugging();
    assert!(instance.debugger().is_none());
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert_eq!(instance.variable(&program, "b"), Some(&Value::I32(2)));
}
