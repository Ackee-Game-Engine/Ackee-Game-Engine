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

/// `total += Index + bias` for Index 1 to 4; `bias` is only read.
const LOOP: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "total", type: "i32"),
        (name: "bias", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "flow.ForLoop", pins: {"First": 1.0, "Last": 4.0}),
                (id: 3, key: "self.set.total"),
                (id: 4, key: "math.Add.i32"),
                (id: 5, key: "self.get.total"),
                (id: 6, key: "math.Add.i32"),
                (id: 7, key: "self.get.bias"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "LoopBody"), to: (3, "exec")),
                (from: (5, "Value"), to: (4, "A")),
                (from: (6, "Result"), to: (4, "B")),
                (from: (2, "Index"), to: (6, "A")),
                (from: (7, "Value"), to: (6, "B")),
                (from: (4, "Result"), to: (3, "Value")),
            ],
        ),
    ],
)"#;

fn looping() -> (Program, vm::Instance, usize) {
    let output = support::compile(LOOP);
    let program = Program::new(
        output
            .graph
            .unwrap_or_else(|| panic!("{:#?}", support::messages(&support::compile(LOOP)))),
    );
    let instance = program.instantiate();
    let begin = program.event(&EventOp::BeginPlay).unwrap();
    (program, instance, begin)
}

#[test]
fn a_conditional_breakpoint_stops_only_on_the_matching_iteration() {
    let (program, mut instance, begin) = looping();
    instance.debugger_mut().set_breakpoint_with(
        event(),
        NodeId(3),
        vm::Breakpoint::when("Index == 3").unwrap(),
    );
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert!(instance.debugger().unwrap().is_paused());
    // Iterations 1 and 2 ran; the stop is before the third sets `total`.
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(3)));
    let watch = |instance: &vm::Instance, text: &str| vm::watch(&program, instance, None, text);
    assert_eq!(watch(&instance, "Index"), Ok(Value::I32(3)));
    assert_eq!(
        watch(&instance, "#2.Index * 10 + total"),
        Ok(Value::I32(33))
    );
    assert!(watch(&instance, "nothing").unwrap_err().contains("nothing"));
    assert_eq!(
        instance.debugger().unwrap().stop_reason(),
        Some(&vm::StopReason::Breakpoint)
    );
    assert_eq!(
        vm::resume(&program, &mut instance, &mut NoHost, StepMode::Continue).unwrap(),
        Resumed::Finished
    );
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(10)));
    let hits = instance
        .debugger()
        .unwrap()
        .breakpoint(&event(), NodeId(3))
        .unwrap()
        .hits;
    assert_eq!(hits, 1, "only the matching iteration counts");

    // Re-setting the same breakpoint keeps its hits; a condition that isn't a bool stops
    // the run and says why.
    instance.debugger_mut().set_breakpoint_with(
        event(),
        NodeId(3),
        vm::Breakpoint::when("Index == 3").unwrap(),
    );
    assert_eq!(
        instance
            .debugger()
            .unwrap()
            .breakpoint(&event(), NodeId(3))
            .unwrap()
            .hits,
        1
    );
    instance.debugger_mut().set_breakpoint_with(
        event(),
        NodeId(3),
        vm::Breakpoint::when("Index + 1").unwrap(),
    );
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    match instance.debugger().unwrap().stop_reason() {
        Some(vm::StopReason::ConditionError(error)) => assert!(error.contains("not a bool")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn hit_counts_pick_which_hits_stop() {
    let (program, mut instance, begin) = looping();
    instance.debugger_mut().set_breakpoint_with(
        event(),
        NodeId(3),
        vm::Breakpoint {
            hit_count: Some(vm::HitCount::MultipleOf(2)),
            ..Default::default()
        },
    );
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert_eq!(
        vm::watch(&program, &instance, None, "Index"),
        Ok(Value::I32(2))
    );
    vm::resume(&program, &mut instance, &mut NoHost, StepMode::Continue).unwrap();
    assert_eq!(
        vm::watch(&program, &instance, None, "Index"),
        Ok(Value::I32(4))
    );
    assert_eq!(
        vm::resume(&program, &mut instance, &mut NoHost, StepMode::Continue).unwrap(),
        Resumed::Finished
    );
}

#[test]
fn a_data_breakpoint_stops_on_the_write_not_the_read() {
    let (program, mut instance, begin) = looping();
    let bias = vm::variable_slot(&program, "bias").unwrap();
    let total = vm::variable_slot(&program, "total").unwrap();
    // `bias` is read every iteration and never written: nothing stops.
    instance.debugger_mut().set_data_breakpoint(bias, true);
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert!(!instance.debugger().unwrap().is_paused());
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(10)));

    // `total` is written every iteration: each write stops, just after it.
    instance.variables[total] = Value::I32(0);
    instance.debugger_mut().set_data_breakpoint(total, true);
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    assert_eq!(
        instance.debugger().unwrap().stop_reason(),
        Some(&vm::StopReason::Write {
            variable: "total".into(),
            old: Value::I32(0),
            new: Value::I32(1),
        })
    );
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(1)));
    assert_eq!(
        vm::paused_stack(&program, &instance).unwrap(),
        [at(event(), 3)]
    );
    let mut stops = 1;
    while vm::resume(&program, &mut instance, &mut NoHost, StepMode::Continue).unwrap()
        == Resumed::Paused
    {
        stops += 1;
    }
    assert_eq!(stops, 4);
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(10)));
}

#[test]
fn profiling_adds_up_each_nodes_time() {
    let (program, mut instance, begin) = looping();
    instance.debugger_mut().set_profiling(true);
    vm::fire(&program, &mut instance, &mut NoHost, begin, &[]).unwrap();
    let times = instance.debugger().unwrap().node_times();
    assert_eq!(times[&(event(), NodeId(3))].runs, 4);
    assert_eq!(times[&(event(), NodeId(2))].runs, 1);
    assert!(times.values().all(|t| t.seconds >= 0.0));
    // Turning it off and on starts over.
    instance.debugger_mut().set_profiling(false);
    instance.debugger_mut().set_profiling(true);
    assert!(instance.debugger().unwrap().node_times().is_empty());
}

#[test]
fn a_graph_function_called_from_rust_stops_at_its_breakpoint() {
    use std::sync::{Arc, Mutex};
    let program = program();
    let mut instance = program.instantiate();
    let stops: Arc<Mutex<Vec<vm::SyncStop>>> = Arc::default();
    let seen = Arc::clone(&stops);
    let debugger = instance.debugger_mut();
    debugger.set_breakpoint(double(), NodeId(2), true);
    // The handler steps over from the breakpoint, then lets the run go on.
    debugger.set_break_handler(Some(vm::BreakHandler(Arc::new(move |stop| {
        let mut seen = seen.lock().unwrap();
        seen.push(stop.clone());
        if seen.len() == 1 {
            StepMode::Over
        } else {
            StepMode::Continue
        }
    }))));
    let outputs = vm::call(
        &program,
        &mut instance,
        &mut NoHost,
        "Double",
        &[Value::I32(5)],
    )
    .unwrap();
    assert_eq!(outputs, [Value::I32(10)]);
    let stops = stops.lock().unwrap();
    let places: Vec<_> = stops
        .iter()
        .map(|s| (s.section.clone(), s.node.0, s.reason.clone()))
        .collect();
    assert_eq!(
        places,
        [
            (double(), 2, vm::StopReason::Breakpoint),
            (double(), 4, vm::StopReason::Step),
        ]
    );
    assert_eq!(stops[0].depth, 1);
    assert!(
        stops[0]
            .pins
            .contains(&(NodeId(1), "x".into(), Value::I32(5))),
        "{:?}",
        stops[0].pins
    );
    assert_eq!(stops[0].variables.len(), 2);
    let debugger = instance.debugger().unwrap();
    assert_eq!((debugger.synced(), debugger.missed()), (2, 0));
}
