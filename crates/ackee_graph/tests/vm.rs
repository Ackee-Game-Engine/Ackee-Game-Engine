//! Running compiled graphs: events, variables, flow control, functions, latent nodes, host
//! calls, and the errors that stop an event.

mod support;

use std::collections::BTreeMap;

use ackee_graph::vm::{self, Host, INSTRUCTION_BUDGET, Instance, Program, RuntimeErrorKind, Value};
use ackee_graph::{EventOp, Section};
use ackee_reflect::PropertyValue;
use glam::{Quat, Vec3};

/// Records what graphs ask of the engine.
#[derive(Default)]
struct Recorder {
    log: Vec<String>,
    fields: BTreeMap<(u64, String, String), Value>,
    calls: Vec<String>,
}

impl Host for Recorder {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        match name {
            "log" => {
                self.log.push(args[0].to_string());
                Ok(None)
            }
            "find_entity" => Ok(Some(Value::Entity(42))),
            "play_sound" => Err(format!("no sound `{}`", args[0])),
            other => Err(format!("unknown native `{other}`")),
        }
    }

    fn call_component(
        &mut self,
        target: u64,
        component: &str,
        function: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, String> {
        self.calls
            .push(format!("{target}:{component}.{function}({})", args[0]));
        Ok(vec![Value::Bool(args[0].as_str() == Some("1234"))])
    }

    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("no libraries".into())
    }

    fn get_field(&mut self, target: u64, component: &str, field: &str) -> Result<Value, String> {
        self.fields
            .get(&(target, component.into(), field.into()))
            .cloned()
            .ok_or_else(|| format!("entity {target} has no {component}.{field}"))
    }

    fn set_field(
        &mut self,
        target: u64,
        component: &str,
        field: &str,
        value: &Value,
    ) -> Result<(), String> {
        self.fields
            .insert((target, component.into(), field.into()), value.clone());
        Ok(())
    }
}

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

fn program(text: &str) -> Program {
    let output = support::compile(text);
    let graph = output
        .graph
        .unwrap_or_else(|| panic!("{:#?}", support::messages(&support::compile(text))));
    Program::new(graph)
}

fn fire(
    program: &Program,
    instance: &mut Instance,
    host: &mut Recorder,
    op: EventOp,
    args: &[Value],
) {
    let event = program
        .event(&op)
        .unwrap_or_else(|| panic!("no {op:?} event"));
    vm::fire(program, instance, host, event, args).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn events_update_variables_across_runs() {
    let text = asset(
        r#"(name: "count", type: "i32"), (name: "wrapped", type: "i32")"#,
        r#"
        (id: 1, key: "event.Tick"),
        (id: 2, key: "self.set.count"),
        (id: 3, key: "math.Add.i32", pins: {"B": 1.0}),
        (id: 4, key: "self.get.count"),
        (id: 5, key: "flow.Branch"),
        (id: 6, key: "math.GreaterEqual.i32", pins: {"B": 3.0}),
        (id: 7, key: "self.set.count", pins: {"Value": 0.0}),
        (id: 8, key: "self.set.wrapped"),
        (id: 9, key: "math.Add.i32", pins: {"B": 1.0}),
        (id: 10, key: "self.get.wrapped"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (4, "Value"), to: (3, "A")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (5, "exec")),
        (from: (2, "Value"), to: (6, "A")),
        (from: (6, "Result"), to: (5, "Condition")),
        (from: (5, "True"), to: (7, "exec")),
        (from: (7, "then"), to: (8, "exec")),
        (from: (10, "Value"), to: (9, "A")),
        (from: (9, "Result"), to: (8, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    for _ in 0..7 {
        fire(
            &program,
            &mut instance,
            &mut host,
            EventOp::Tick,
            &[Value::F32(0.016)],
        );
    }
    assert_eq!(instance.variable(&program, "count"), Some(&Value::I32(1)));
    assert_eq!(instance.variable(&program, "wrapped"), Some(&Value::I32(2)));

    instance
        .set_variable(&program, "count", &PropertyValue::I32(2))
        .unwrap();
    fire(
        &program,
        &mut instance,
        &mut host,
        EventOp::Tick,
        &[Value::F32(0.016)],
    );
    assert_eq!(instance.variable(&program, "count"), Some(&Value::I32(0)));
    assert_eq!(instance.variable(&program, "wrapped"), Some(&Value::I32(3)));
    assert!(
        instance
            .set_variable(&program, "count", &PropertyValue::Bool(true))
            .is_err()
    );
}

#[test]
fn loops_functions_and_conversions_compute_values() {
    let text = asset(
        r#"(name: "sum", type: "i32"), (name: "names", type: "array<asset>", default: Some(["a.wav", "b.wav"]))"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.ForLoop", pins: {"First": 1.0, "Last": 4.0}),
        (id: 3, key: "self.set.sum"),
        (id: 4, key: "math.Add.i32"),
        (id: 5, key: "self.get.sum"),
        (id: 6, key: "flow.ForEach"),
        (id: 7, key: "self.get.names"),
        (id: 8, key: "native.log"),
        (id: 9, key: "native.log"),
        (id: 10, key: "string.From.f32"),
        (id: 11, key: "self.call.Scaled"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "LoopBody"), to: (3, "exec")),
        (from: (5, "Value"), to: (4, "A")),
        (from: (2, "Index"), to: (4, "B")),
        (from: (4, "Result"), to: (3, "Value")),
        (from: (2, "Completed"), to: (6, "exec")),
        (from: (7, "Value"), to: (6, "Array")),
        (from: (6, "LoopBody"), to: (8, "exec")),
        (from: (6, "Element"), to: (8, "message")),
        (from: (6, "Completed"), to: (9, "exec")),
        (from: (5, "Value"), to: (11, "value")),
        (from: (11, "result"), to: (10, "Value")),
        (from: (10, "Result"), to: (9, "message")),
        "#,
        r#"(
            name: "Scaled",
            inputs: [
                (name: "value", type: "f32"),
            ],
            outputs: [
                (name: "result", type: "f32"),
            ],
            flags: [pure],
            locals: [
                (name: "factor", type: "f32", default: Some(1.5)),
            ],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "math.Multiply.f32"),
                (id: 3, key: "local.get.factor"),
                (id: 4, key: "function.Return"),
            ],
            links: [
                (from: (1, "then"), to: (4, "exec")),
                (from: (1, "value"), to: (2, "A")),
                (from: (3, "Value"), to: (2, "B")),
                (from: (2, "Result"), to: (4, "result")),
            ],
        )"#,
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    assert_eq!(instance.variable(&program, "sum"), Some(&Value::I32(10)));
    // The i32 sum is widened to f32 for the function, which scales it by its local.
    assert_eq!(host.log, ["a.wav", "b.wav", "15"]);

    // Functions can be called by the host too.
    let outputs = vm::call(
        &program,
        &mut instance,
        &mut host,
        "Scaled",
        &[Value::F32(2.0)],
    )
    .unwrap();
    assert_eq!(outputs, [Value::F32(3.0)]);
    assert!(vm::call(&program, &mut instance, &mut host, "Nope", &[]).is_err());
    assert!(vm::call(&program, &mut instance, &mut host, "Scaled", &[]).is_err());
}

#[test]
fn delays_suspend_events_until_their_time() {
    let text = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "native.log", pins: {"message": "start"}),
        (id: 3, key: "latent.Delay", pins: {"Duration": 1.0}),
        (id: 4, key: "native.log", pins: {"message": "later"}),
        (id: 5, key: "latent.NextTick"),
        (id: 6, key: "native.log", pins: {"message": "next tick"}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "then"), to: (3, "exec")),
        (from: (3, "then"), to: (4, "exec")),
        (from: (4, "then"), to: (5, "exec")),
        (from: (5, "then"), to: (6, "exec")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    assert_eq!(host.log, ["start"]);
    assert_eq!(instance.suspended(), 1);

    // A second run reaching the pending Delay ends there: no second "later".
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    assert_eq!(host.log, ["start", "start"]);
    assert_eq!(instance.suspended(), 1);

    assert!(vm::tick(&program, &mut instance, &mut host, 0.5).is_empty());
    assert_eq!(host.log.len(), 2);
    assert!(vm::tick(&program, &mut instance, &mut host, 0.5).is_empty());
    assert_eq!(host.log, ["start", "start", "later"]);
    // The NextTick waits for the tick after the one it suspended in.
    assert_eq!(instance.suspended(), 1);
    assert!(vm::tick(&program, &mut instance, &mut host, 0.016).is_empty());
    assert_eq!(host.log, ["start", "start", "later", "next tick"]);
    assert_eq!(instance.suspended(), 0);
    assert!((instance.time() - 1.016).abs() < 1e-6);
}

/// The Tween node's `Ease` pin: the value follows the curve, byte for byte the SDKs' (and
/// `ackee_core::ease`'s), while `Alpha` stays the share of the time.
#[test]
fn an_eased_tween_follows_its_curve() {
    let text = asset(
        r#"(name: "level", type: "f32"), (name: "share", type: "f32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "latent.Tween", pins: {"Duration": 1.0, "From": 0.0, "To": 10.0, "Ease": "QuadIn"}),
        (id: 3, key: "self.set.level"),
        (id: 4, key: "self.set.share"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "Update"), to: (3, "exec")),
        (from: (2, "Value"), to: (3, "Value")),
        (from: (3, "then"), to: (4, "exec")),
        (from: (2, "Alpha"), to: (4, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    vm::tick(&program, &mut instance, &mut host, 0.5);
    let eased = 0.0f32 + (10.0 - 0.0) * ackee_core::ease::Ease::QuadIn.apply(0.5);
    assert_eq!(
        instance.variable(&program, "level"),
        Some(&Value::F32(eased))
    );
    assert_eq!(instance.variable(&program, "level"), Some(&Value::F32(2.5)));
    assert_eq!(instance.variable(&program, "share"), Some(&Value::F32(0.5)));
}

#[test]
fn tweens_blend_on_every_tick_and_finish_exactly() {
    let text = asset(
        r#"(name: "tint", type: "color"), (name: "turn", type: "quat")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "latent.Tween", pins: {"Duration": 1.0, "From": [0.0, 0.0, 0.0, 0.0], "To": [1.0, 0.5, 0.0, 1.0]}),
        (id: 3, key: "self.set.tint"),
        (id: 4, key: "native.log", pins: {"message": "done"}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "Update"), to: (3, "exec")),
        (from: (2, "Value"), to: (3, "Value")),
        (from: (2, "Finished"), to: (4, "exec")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    // Nothing changes until the first tick; colors start opaque black.
    assert_eq!(
        instance.variable(&program, "tint"),
        Some(&Value::Color([0.0, 0.0, 0.0, 1.0]))
    );
    vm::tick(&program, &mut instance, &mut host, 0.25);
    assert_eq!(
        instance.variable(&program, "tint"),
        Some(&Value::Color([0.25, 0.125, 0.0, 0.25]))
    );
    for _ in 0..3 {
        vm::tick(&program, &mut instance, &mut host, 0.25);
    }
    assert_eq!(
        instance.variable(&program, "tint"),
        Some(&Value::Color([1.0, 0.5, 0.0, 1.0]))
    );
    assert_eq!(host.log, ["done"]);
    assert_eq!(instance.suspended(), 0);
}

#[test]
fn node_state_persists_between_events() {
    let text = asset(
        "",
        r#"
        (id: 1, key: "event.Tick"),
        (id: 2, key: "flow.Sequence", settings: {"outputs": 3.0}),
        (id: 3, key: "flow.DoOnce"),
        (id: 4, key: "native.log", pins: {"message": "once"}),
        (id: 5, key: "flow.FlipFlop"),
        (id: 6, key: "native.log", pins: {"message": "A"}),
        (id: 7, key: "native.log", pins: {"message": "B"}),
        (id: 8, key: "flow.Gate", pins: {"StartClosed": true}),
        (id: 9, key: "native.log", pins: {"message": "gate"}),
        (id: 10, key: "event.BeginPlay"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "then_0"), to: (3, "exec")),
        (from: (3, "Completed"), to: (4, "exec")),
        (from: (2, "then_1"), to: (5, "exec")),
        (from: (5, "A"), to: (6, "exec")),
        (from: (5, "B"), to: (7, "exec")),
        (from: (2, "then_2"), to: (8, "Enter")),
        (from: (8, "Exit"), to: (9, "exec")),
        (from: (10, "then"), to: (8, "Open")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    let tick = |instance: &mut Instance, host: &mut Recorder| {
        fire(&program, instance, host, EventOp::Tick, &[Value::F32(0.1)]);
    };
    tick(&mut instance, &mut host);
    tick(&mut instance, &mut host);
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    tick(&mut instance, &mut host);
    assert_eq!(host.log, ["once", "A", "B", "A", "gate"]);
}

#[test]
fn custom_events_components_fields_switches_and_macros_run() {
    let text = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "mode", type: "DoorMode", default: Some("Sliding")),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "self.call.Unlock", pins: {"code": "1234"}),
                (id: 3, key: "event.Custom", settings: {"name": "Unlock", "params": [{"name": "code", "type": "string"}]}),
                (id: 4, key: "call.Keypad.CheckCode"),
                (id: 5, key: "flow.Branch"),
                (id: 6, key: "set.Transform.translation", pins: {"Value": [0.0, 3.0, 0.0]}),
                (id: 7, key: "native.find_entity", pins: {"name": "Door"}),
                (id: 8, key: "flow.SwitchEnum.DoorMode"),
                (id: 9, key: "self.get.mode"),
                (id: 10, key: "self.macro.Twice", pins: {"Text": "sliding"}),
                (id: 11, key: "native.log"),
                (id: 12, key: "string.From.vec3"),
                (id: 13, key: "get.Transform.translation"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (3, "then"), to: (4, "exec")),
                (from: (3, "code"), to: (4, "Code")),
                (from: (4, "then"), to: (5, "exec")),
                (from: (4, "Result"), to: (5, "Condition")),
                (from: (5, "True"), to: (6, "exec")),
                (from: (7, "Result"), to: (6, "Target")),
                (from: (6, "then"), to: (8, "exec")),
                (from: (9, "Value"), to: (8, "Selection")),
                (from: (8, "Sliding"), to: (10, "In")),
                (from: (10, "Out"), to: (11, "exec")),
                (from: (7, "Result"), to: (13, "Target")),
                (from: (13, "Value"), to: (12, "Value")),
                (from: (12, "Result"), to: (11, "message")),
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
    let program = program(text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    assert_eq!(host.calls, ["0:keypad_rust.Keypad.CheckCode(1234)"]);
    assert_eq!(
        host.fields[&(42, "Transform".to_owned(), "translation".to_owned())],
        Value::Vec3([0.0, 3.0, 0.0])
    );
    assert_eq!(host.log, ["sliding", "sliding", "(0, 3, 0)"]);

    // The same event with a wrong code stops at the Branch; another mode skips the macro.
    let unlock = program.event(&EventOp::Custom("Unlock".into())).unwrap();
    host.log.clear();
    instance
        .set_variable(&program, "mode", &PropertyValue::Enum(0))
        .unwrap();
    vm::fire(
        &program,
        &mut instance,
        &mut host,
        unlock,
        &[Value::String("0000".into())],
    )
    .unwrap();
    vm::fire(
        &program,
        &mut instance,
        &mut host,
        unlock,
        &[Value::String("1234".into())],
    )
    .unwrap();
    assert!(host.log.is_empty());
    assert_eq!(host.calls.len(), 3);
    assert!(vm::fire(&program, &mut instance, &mut host, unlock, &[]).is_err());
}

#[test]
fn graph_math_matches_glam() {
    let text = asset(
        r#"(name: "out", type: "vec3"), (name: "angle", type: "f32", default: Some(0.7))"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.out"),
        (id: 3, key: "math.Rotate.quat", pins: {"Vector": [1.0, 2.0, 3.0]}),
        (id: 4, key: "math.FromAxisAngle.quat", pins: {"Axis": [0.3, 1.0, -0.2]}),
        (id: 5, key: "self.get.angle"),
        (id: 6, key: "math.Lerp.vec3", pins: {"B": [-4.0, 0.25, 8.0], "Alpha": 0.37}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (5, "Value"), to: (4, "Angle")),
        (from: (4, "Result"), to: (3, "Rotation")),
        (from: (3, "Result"), to: (6, "A")),
        (from: (6, "Result"), to: (2, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    fire(
        &program,
        &mut instance,
        &mut Recorder::default(),
        EventOp::BeginPlay,
        &[],
    );
    let rotation = Quat::from_axis_angle(Vec3::new(0.3, 1.0, -0.2).normalize(), 0.7);
    let expected = (rotation * Vec3::new(1.0, 2.0, 3.0)).lerp(Vec3::new(-4.0, 0.25, 8.0), 0.37);
    assert_eq!(
        instance.variable(&program, "out"),
        Some(&Value::Vec3(expected.to_array()))
    );
}

/// The operations the demo's graphs use to match the SDKs: vectors made from floats (a vec3
/// operation, not an f32 one), degrees to radians, rotations about an axis, and
/// `Transform::looking_at`.
#[test]
fn sdk_style_math_matches_the_sdks() {
    let text = asset(
        r#"(name: "angle", type: "f32", default: Some(0.7)), (name: "made", type: "vec3"), (name: "radians", type: "f32"), (name: "turn", type: "quat"), (name: "look", type: "quat")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.made"),
        (id: 3, key: "math.Make.vec3", pins: {"Y": 2.0}),
        (id: 4, key: "math.Sin.f32"),
        (id: 5, key: "self.get.angle"),
        (id: 6, key: "math.Negate.f32"),
        (id: 7, key: "math.Cos.f32"),
        (id: 8, key: "self.set.radians"),
        (id: 9, key: "math.ToRadians.f32", pins: {"Value": 120.0}),
        (id: 10, key: "self.set.turn"),
        (id: 11, key: "math.RotationY.quat"),
        (id: 12, key: "self.set.look"),
        (id: 13, key: "math.LookAt.quat", pins: {"Target": [4.0, 5.0, 6.0]}),
        (id: 14, key: "self.get.made"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (5, "Value"), to: (4, "Value")),
        (from: (4, "Result"), to: (3, "X")),
        (from: (5, "Value"), to: (7, "Value")),
        (from: (7, "Result"), to: (6, "Value")),
        (from: (6, "Result"), to: (3, "Z")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (8, "exec")),
        (from: (9, "Result"), to: (8, "Value")),
        (from: (8, "then"), to: (10, "exec")),
        (from: (5, "Value"), to: (11, "Angle")),
        (from: (11, "Result"), to: (10, "Value")),
        (from: (10, "then"), to: (12, "exec")),
        (from: (14, "Value"), to: (13, "Eye")),
        (from: (13, "Result"), to: (12, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    fire(
        &program,
        &mut instance,
        &mut Recorder::default(),
        EventOp::BeginPlay,
        &[],
    );
    let angle = 0.7_f32;
    let made = Vec3::new(angle.sin(), 2.0, -angle.cos());
    assert_eq!(
        instance.variable(&program, "made"),
        Some(&Value::Vec3(made.to_array()))
    );
    assert_eq!(
        instance.variable(&program, "radians"),
        Some(&Value::F32(120.0_f32.to_radians()))
    );
    assert_eq!(
        instance.variable(&program, "turn"),
        Some(&Value::Quat(Quat::from_rotation_y(angle).to_array()))
    );
    // `Transform::looking_to` in sdk/rust/ackee/src/transform.rs.
    let forward = (Vec3::new(4.0, 5.0, 6.0) - made).normalize_or(Vec3::NEG_Z);
    let right = Vec3::Y.cross(-forward).normalize_or(Vec3::X);
    let up = (-forward).cross(right);
    let look = Quat::from_mat3(&glam::Mat3::from_cols(right, up, -forward));
    assert_eq!(
        instance.variable(&program, "look"),
        Some(&Value::Quat(look.to_array()))
    );
}

#[test]
fn runtime_errors_stop_the_event_and_name_the_node() {
    let text = asset(
        r#"(name: "divisor", type: "i32"), (name: "reached", type: "bool")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.divisor", pins: {"Value": 5.0}),
        (id: 3, key: "self.set.reached", pins: {"Value": true}),
        (id: 4, key: "math.Divide.i32", pins: {"A": 10.0}),
        (id: 5, key: "self.get.divisor"),
        (id: 6, key: "event.Tick"),
        (id: 7, key: "flow.While", settings: {"max_iterations": 20.0}, pins: {"Condition": true}),
        (id: 8, key: "event.EndPlay"),
        (id: 9, key: "flow.While", settings: {"max_iterations": 4000000.0}, pins: {"Condition": true}),
        (id: 10, key: "native.play_sound"),
        (id: 11, key: "event.Custom", settings: {"name": "Deep"}),
        (id: 12, key: "self.call.Deep"),
        "#,
        r#"
        (from: (1, "then"), to: (3, "exec")),
        (from: (5, "Value"), to: (4, "B")),
        (from: (4, "Result"), to: (2, "Value")),
        (from: (6, "then"), to: (7, "exec")),
        (from: (8, "then"), to: (9, "exec")),
        (from: (9, "LoopBody"), to: (10, "exec")),
        (from: (11, "then"), to: (12, "exec")),
        "#,
        "",
    )
    .replace(
        r#"(from: (1, "then"), to: (3, "exec")),"#,
        r#"(from: (1, "then"), to: (2, "exec")),
        (from: (2, "then"), to: (3, "exec")),"#,
    )
    .replace(r#"(id: 2, key: "self.set.divisor", pins: {"Value": 5.0}),"#, r#"(id: 2, key: "self.set.divisor"),"#);
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    let event = |op| program.event(&op).unwrap();

    // `divisor` is 0: the division fails, and the event stops before `reached` is set.
    let error = vm::fire(
        &program,
        &mut instance,
        &mut host,
        event(EventOp::BeginPlay),
        &[],
    )
    .unwrap_err();
    assert_eq!(
        error.kind,
        RuntimeErrorKind::Math("division by zero".into())
    );
    assert_eq!(error.section, Section::EventGraph("EventGraph".into()));
    assert_eq!(
        error.to_string(),
        "event graph `EventGraph`, node 4: division by zero"
    );
    assert_eq!(
        instance.variable(&program, "reached"),
        Some(&Value::Bool(false))
    );

    // The instance is still fine: with a divisor, the event completes.
    instance
        .set_variable(&program, "divisor", &PropertyValue::I32(5))
        .unwrap();
    vm::fire(
        &program,
        &mut instance,
        &mut host,
        event(EventOp::BeginPlay),
        &[],
    )
    .unwrap();
    assert_eq!(instance.variable(&program, "divisor"), Some(&Value::I32(2)));
    assert_eq!(
        instance.variable(&program, "reached"),
        Some(&Value::Bool(true))
    );

    let error = vm::fire(
        &program,
        &mut instance,
        &mut host,
        event(EventOp::Tick),
        &[Value::F32(0.0)],
    )
    .unwrap_err();
    assert_eq!(error.kind, RuntimeErrorKind::LoopLimit(20));
    assert_eq!(
        error.to_string(),
        "event graph `EventGraph`, node 7: a While loop ran 20 times"
    );

    // A loop whose body fails reports the body's failure; one allowed to run millions of
    // times runs out of budget.
    let error = vm::fire(
        &program,
        &mut instance,
        &mut host,
        event(EventOp::EndPlay),
        &[],
    )
    .unwrap_err();
    assert_eq!(error.kind, RuntimeErrorKind::Host("no sound ``".into()));
    assert_eq!(error.origin.node.0, 10);

    let error = vm::fire(
        &program,
        &mut instance,
        &mut host,
        event(EventOp::Custom("Deep".into())),
        &[],
    )
    .unwrap_err();
    assert_eq!(error.kind, RuntimeErrorKind::CallDepth);

    let busy = asset(
        "",
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.While", settings: {"max_iterations": 4000000000.0}, pins: {"Condition": true}),
        "#,
        r#"(from: (1, "then"), to: (2, "exec"))"#,
        "",
    );
    let busy = program_of(&busy);
    let mut busy_instance = busy.instantiate();
    let error = vm::fire(&busy, &mut busy_instance, &mut host, 0, &[]).unwrap_err();
    assert_eq!(error.kind, RuntimeErrorKind::Budget);
    assert_eq!(
        error.to_string(),
        format!(
            "event graph `EventGraph`, node 2: ran {INSTRUCTION_BUDGET} instructions without finishing"
        )
    );
}

fn program_of(text: &str) -> Program {
    program(text)
}

/// A host with a latent engine function and one with several results (Phase 36): `countdown`
/// finishes after as many polls as its `n` (failing at once for 0) and gives `total` = 10 n;
/// `split` answers two outputs.
#[derive(Default)]
struct Latent {
    log: Vec<String>,
    starts: u32,
    polls: BTreeMap<u64, i32>,
}

impl Host for Latent {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        let fields = |values: Vec<(&str, Value)>| {
            Value::Struct(std::sync::Arc::new(
                values
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value))
                    .collect(),
            ))
        };
        match name {
            "log" => {
                self.log.push(args[0].to_string());
                Ok(None)
            }
            "countdown" => {
                self.starts += 1;
                Ok(Some(Value::U64(u64::from(self.starts))))
            }
            "countdown#poll" => {
                let (Value::U64(handle), Some(n)) = (&args[0], args[1].as_i32()) else {
                    return Err("bad poll arguments".into());
                };
                let polls = self.polls.entry(*handle).or_default();
                *polls += 1;
                let done = n <= 0 || *polls >= n;
                Ok(Some(fields(vec![
                    ("done", Value::Bool(done)),
                    ("ok", Value::Bool(n > 0)),
                    ("total", Value::I32(n * 10)),
                ])))
            }
            "split" => Ok(Some(fields(vec![
                ("a", Value::I32(1)),
                ("b", Value::I32(2)),
            ]))),
            other => Err(format!("unknown native `{other}`")),
        }
    }

    fn call_component(
        &mut self,
        _: u64,
        _: &str,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err("no components".into())
    }

    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("no libraries".into())
    }

    fn get_field(&mut self, _: u64, _: &str, _: &str) -> Result<Value, String> {
        Err("no fields".into())
    }

    fn set_field(&mut self, _: u64, _: &str, _: &str, _: &Value) -> Result<(), String> {
        Err("no fields".into())
    }
}

fn latent_program(text: &str) -> Program {
    use ackee_reflect::{FieldDesc, FunctionDesc, FunctionFlags, ParamDesc, StructDesc, TypeDesc};
    let outputs = |name: &str, fields: &[&str]| {
        TypeDesc::Struct(std::sync::Arc::new(StructDesc {
            name: format!("native.{name}.Outputs"),
            size: 0,
            align: 1,
            fields: fields
                .iter()
                .map(|f| FieldDesc::new(*f, TypeDesc::I32, 0))
                .collect(),
        }))
    };
    let mut registry = support::registry();
    registry.add_native_nodes(&[
        ackee_graph::NativeNode {
            function: FunctionDesc {
                name: "countdown".into(),
                flags: FunctionFlags::GRAPH_CALLABLE,
                params: vec![ParamDesc {
                    name: "n".into(),
                    ty: TypeDesc::I32,
                }],
                returns: Some(outputs("countdown", &["total"])),
            },
            category: "Test".into(),
            latent: true,
            assets: Vec::new(),
        },
        ackee_graph::NativeNode {
            function: FunctionDesc {
                name: "split".into(),
                flags: FunctionFlags::GRAPH_CALLABLE | FunctionFlags::PURE,
                params: Vec::new(),
                returns: Some(outputs("split", &["a", "b"])),
            },
            category: "Test".into(),
            latent: false,
            assets: Vec::new(),
        },
    ]);
    let output = support::parse(text).compile(&registry);
    let messages = support::messages(&output);
    let graph = output.graph.unwrap_or_else(|| panic!("{messages:#?}"));
    Program::new(graph)
}

#[test]
fn latent_engine_functions_wait_for_the_host_and_leave_by_completed_or_failed() {
    let text = asset(
        r#"(name: "total", type: "i32"), (name: "a", type: "i32"), (name: "b", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "native.countdown", pins: {"n": 2.0}),
        (id: 3, key: "self.set.total"),
        (id: 4, key: "native.log", pins: {"message": "completed"}),
        (id: 5, key: "native.log", pins: {"message": "failed"}),
        (id: 6, key: "event.EndPlay"),
        (id: 7, key: "native.countdown", pins: {"n": 0.0}),
        (id: 8, key: "event.Tick"),
        (id: 9, key: "native.split"),
        (id: 10, key: "self.set.a"),
        (id: 11, key: "self.set.b"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "Completed"), to: (3, "exec")),
        (from: (2, "total"), to: (3, "Value")),
        (from: (3, "then"), to: (4, "exec")),
        (from: (2, "Failed"), to: (5, "exec")),
        (from: (6, "then"), to: (7, "exec")),
        (from: (7, "Failed"), to: (5, "exec")),
        (from: (8, "then"), to: (10, "exec")),
        (from: (9, "a"), to: (10, "Value")),
        (from: (10, "then"), to: (11, "exec")),
        (from: (9, "b"), to: (11, "Value")),
        "#,
        "",
    );
    let program = latent_program(&text);
    let mut instance = program.instantiate();
    let mut host = Latent::default();
    let run = |instance: &mut Instance, host: &mut Latent, op: EventOp| {
        let args = if op == EventOp::Tick {
            vec![Value::F32(0.1)]
        } else {
            Vec::new()
        };
        let event = program.event(&op).unwrap();
        vm::fire(&program, instance, host, event, &args).unwrap_or_else(|e| panic!("{e}"));
    };

    run(&mut instance, &mut host, EventOp::BeginPlay);
    assert_eq!(host.starts, 1);
    assert_eq!(instance.suspended(), 1);
    // A second run reaching the waiting node ends there and starts nothing.
    run(&mut instance, &mut host, EventOp::BeginPlay);
    assert_eq!(host.starts, 1, "a waiting node isn't started again");
    assert!(vm::tick(&program, &mut instance, &mut host, 0.1).is_empty());
    assert!(host.log.is_empty(), "the first poll says it isn't done");
    assert!(vm::tick(&program, &mut instance, &mut host, 0.1).is_empty());
    assert_eq!(host.log, ["completed"]);
    assert_eq!(instance.variable(&program, "total"), Some(&Value::I32(20)));
    assert_eq!(instance.suspended(), 0);

    // Done waiting, it can start again.
    run(&mut instance, &mut host, EventOp::BeginPlay);
    assert_eq!(host.starts, 2);

    // A call that fails leaves by `Failed`.
    run(&mut instance, &mut host, EventOp::EndPlay);
    assert!(vm::tick(&program, &mut instance, &mut host, 0.1).is_empty());
    assert_eq!(host.log, ["completed", "failed"]);

    // Several results reach their own pins.
    run(&mut instance, &mut host, EventOp::Tick);
    assert_eq!(instance.variable(&program, "a"), Some(&Value::I32(1)));
    assert_eq!(instance.variable(&program, "b"), Some(&Value::I32(2)));
}

#[test]
fn latent_engine_functions_belong_in_event_graphs_only() {
    let text = asset(
        "",
        "",
        "",
        r#"(
            name: "wait",
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "native.countdown"),
            ],
            links: [(from: (1, "then"), to: (2, "exec"))],
        )"#,
    );
    let mut registry = support::registry();
    registry.add_native_nodes(&[ackee_graph::NativeNode {
        function: ackee_reflect::FunctionDesc {
            name: "countdown".into(),
            flags: ackee_reflect::FunctionFlags::GRAPH_CALLABLE,
            params: Vec::new(),
            returns: None,
        },
        category: "Test".into(),
        latent: true,
        assets: Vec::new(),
    }]);
    let output = support::parse(&text).compile(&registry);
    assert!(output.graph.is_none());
    assert!(
        support::messages(&output)
            .iter()
            .any(|m| m.contains("latent nodes belong in event graphs")),
        "{:#?}",
        support::messages(&output)
    );
}

/// Phase 37a: arrays built and grown as values, and loops that break or run backwards.
#[test]
fn arrays_grow_as_values_and_loops_break_or_run_backwards() {
    let text = asset(
        r#"(name: "items", type: "array<i32>"), (name: "sum", type: "i32"),
           (name: "count", type: "i32"), (name: "backwards", type: "string"),
           (name: "loops", type: "i32"), (name: "sorted", type: "array<i32>")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.items"),
        (id: 3, key: "array.Make", pins: {"Item0": 5.0, "Item1": 3.0}),
        (id: 4, key: "self.set.items"),
        (id: 5, key: "array.Add", pins: {"Item": 8.0}),
        (id: 6, key: "self.get.items"),
        (id: 7, key: "flow.ForEachWithBreak"),
        (id: 8, key: "self.set.sum"),
        (id: 9, key: "math.Add.i32"),
        (id: 10, key: "self.get.sum"),
        (id: 11, key: "flow.Branch"),
        (id: 12, key: "math.Equal.i32", pins: {"B": 3.0}),
        (id: 13, key: "self.set.count"),
        (id: 14, key: "array.Length"),
        (id: 15, key: "flow.ReverseForEach"),
        (id: 16, key: "self.set.backwards"),
        (id: 17, key: "string.Append"),
        (id: 18, key: "self.get.backwards"),
        (id: 19, key: "string.From.i32"),
        (id: 20, key: "flow.ForLoopWithBreak", pins: {"Last": 10.0}),
        (id: 21, key: "self.set.loops"),
        (id: 22, key: "flow.Branch"),
        (id: 23, key: "math.GreaterEqual.i32", pins: {"B": 4.0}),
        (id: 24, key: "self.set.sorted"),
        (id: 25, key: "array.Sort"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (4, "exec")),
        (from: (6, "Value"), to: (5, "Array")),
        (from: (5, "Result"), to: (4, "Value")),
        (from: (4, "then"), to: (7, "exec")),
        (from: (6, "Value"), to: (7, "Array")),
        (from: (7, "LoopBody"), to: (8, "exec")),
        (from: (10, "Value"), to: (9, "A")),
        (from: (7, "Element"), to: (9, "B")),
        (from: (9, "Result"), to: (8, "Value")),
        (from: (8, "then"), to: (11, "exec")),
        (from: (7, "Element"), to: (12, "A")),
        (from: (12, "Result"), to: (11, "Condition")),
        (from: (11, "True"), to: (7, "Break")),
        (from: (7, "Completed"), to: (13, "exec")),
        (from: (6, "Value"), to: (14, "Array")),
        (from: (14, "Result"), to: (13, "Value")),
        (from: (13, "then"), to: (15, "exec")),
        (from: (6, "Value"), to: (15, "Array")),
        (from: (15, "LoopBody"), to: (16, "exec")),
        (from: (18, "Value"), to: (17, "A")),
        (from: (15, "Element"), to: (19, "Value")),
        (from: (19, "Result"), to: (17, "B")),
        (from: (17, "Result"), to: (16, "Value")),
        (from: (15, "Completed"), to: (20, "exec")),
        (from: (20, "LoopBody"), to: (21, "exec")),
        (from: (20, "Index"), to: (21, "Value")),
        (from: (21, "then"), to: (22, "exec")),
        (from: (20, "Index"), to: (23, "A")),
        (from: (23, "Result"), to: (22, "Condition")),
        (from: (22, "True"), to: (20, "Break")),
        (from: (20, "Completed"), to: (24, "exec")),
        (from: (6, "Value"), to: (25, "Array")),
        (from: (25, "Result"), to: (24, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    let ints = |values: &[i32]| {
        Value::Array(std::sync::Arc::new(
            values.iter().map(|&v| Value::I32(v)).collect(),
        ))
    };
    assert_eq!(
        instance.variable(&program, "items"),
        Some(&ints(&[5, 3, 8]))
    );
    assert_eq!(
        instance.variable(&program, "sum"),
        Some(&Value::I32(8)),
        "the loop broke after the 3"
    );
    assert_eq!(instance.variable(&program, "count"), Some(&Value::I32(3)));
    assert_eq!(
        instance.variable(&program, "backwards"),
        Some(&Value::String("835".into()))
    );
    assert_eq!(
        instance.variable(&program, "loops"),
        Some(&Value::I32(4)),
        "the for loop broke at 4"
    );
    assert_eq!(
        instance.variable(&program, "sorted"),
        Some(&ints(&[3, 5, 8]))
    );
}

/// The fixture's registry with a `stats.Stats` struct, for the struct nodes.
fn registry_with_stats() -> ackee_graph::NodeRegistry {
    use ackee_reflect::{FieldDesc, StructDesc, TypeDesc};
    let mut registry = support::registry();
    registry.add_struct(
        "stats.Stats",
        std::sync::Arc::new(StructDesc {
            name: "Stats".into(),
            size: 8,
            align: 4,
            fields: vec![
                FieldDesc::new("Health", TypeDesc::I32, 0),
                FieldDesc::new("Name", TypeDesc::String, 4),
            ],
        }),
    );
    registry
}

#[test]
fn structs_are_made_split_and_changed_and_enums_name_their_values() {
    let text = asset(
        r#"(name: "stats", type: "Stats"), (name: "health", type: "i32"),
           (name: "name", type: "string"), (name: "modes", type: "string"),
           (name: "parsed", type: "DoorMode"), (name: "ok", type: "bool"),
           (name: "missing", type: "bool"), (name: "flag", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.stats"),
        (id: 3, key: "struct.Make.Stats", pins: {"Health": 5.0, "Name": "ada"}),
        (id: 4, key: "self.set.stats"),
        (id: 5, key: "struct.SetMembers.Stats", settings: {"members": ["Health"]}),
        (id: 6, key: "self.get.stats"),
        (id: 7, key: "math.Add.i32", pins: {"B": 10.0}),
        (id: 8, key: "self.set.health"),
        (id: 9, key: "self.set.name"),
        (id: 10, key: "struct.Break.Stats"),
        (id: 11, key: "flow.ForEachEnum.DoorMode"),
        (id: 12, key: "self.set.modes"),
        (id: 13, key: "string.Append"),
        (id: 14, key: "self.get.modes"),
        (id: 15, key: "enum.ToString.DoorMode"),
        (id: 16, key: "self.set.parsed"),
        (id: 17, key: "enum.FromString.DoorMode", pins: {"Text": "Sliding"}),
        (id: 18, key: "self.set.ok"),
        (id: 19, key: "self.set.missing"),
        (id: 20, key: "enum.FromString.DoorMode", pins: {"Text": "sliding"}),
        (id: 21, key: "self.set.flag"),
        (id: 22, key: "convert.bool.i32"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (4, "exec")),
        (from: (6, "Value"), to: (5, "Value")),
        (from: (6, "Value.Health"), to: (7, "A")),
        (from: (7, "Result"), to: (5, "Health")),
        (from: (5, "Result"), to: (4, "Value")),
        (from: (4, "then"), to: (8, "exec")),
        (from: (4, "Value.Health"), to: (8, "Value")),
        (from: (8, "then"), to: (9, "exec")),
        (from: (6, "Value"), to: (10, "Value")),
        (from: (10, "Name"), to: (9, "Value")),
        (from: (9, "then"), to: (11, "exec")),
        (from: (11, "LoopBody"), to: (12, "exec")),
        (from: (14, "Value"), to: (13, "A")),
        (from: (11, "Element"), to: (15, "Value")),
        (from: (15, "Result"), to: (13, "B")),
        (from: (13, "Result"), to: (12, "Value")),
        (from: (11, "Completed"), to: (16, "exec")),
        (from: (17, "Result"), to: (16, "Value")),
        (from: (16, "then"), to: (18, "exec")),
        (from: (17, "Success"), to: (18, "Value")),
        (from: (18, "then"), to: (19, "exec")),
        (from: (20, "Success"), to: (19, "Value")),
        (from: (19, "then"), to: (21, "exec")),
        (from: (17, "Success"), to: (22, "Value")),
        (from: (22, "Result"), to: (21, "Value")),
        "#,
        "",
    );
    let output = support::parse(&text).compile(&registry_with_stats());
    let messages = support::messages(&output);
    let graph = output.graph.unwrap_or_else(|| panic!("{messages:#?}"));
    let program = Program::new(graph);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    let var = |name: &str| instance.variable(&program, name).unwrap().clone();
    assert_eq!(var("health"), Value::I32(15));
    assert_eq!(var("name"), Value::String("ada".into()));
    assert_eq!(
        var("stats"),
        Value::Struct(std::sync::Arc::new(vec![
            ("Health".into(), Value::I32(15)),
            ("Name".into(), Value::String("ada".into())),
        ]))
    );
    assert_eq!(var("modes"), Value::String("SwingingSliding".into()));
    assert_eq!(var("parsed"), Value::Enum(1));
    assert_eq!(var("ok"), Value::Bool(true));
    assert_eq!(var("missing"), Value::Bool(false));
    assert_eq!(var("flag"), Value::I32(1));
}

#[test]
fn struct_nodes_refuse_fields_the_struct_has_not_got() {
    let text = asset(
        r#"(name: "stats", type: "Stats"), (name: "health", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.stats"),
        (id: 3, key: "struct.SetMembers.Stats", settings: {"members": ["Mana"]}),
        (id: 4, key: "self.set.health"),
        (id: 5, key: "self.get.stats"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (4, "exec")),
        (from: (5, "Value.Mana"), to: (4, "Value")),
        "#,
        "",
    );
    let output = support::parse(&text).compile(&registry_with_stats());
    let messages = support::messages(&output).join("\n");
    assert!(output.graph.is_none());
    assert!(
        messages.contains("`Stats` has no field `Mana`"),
        "{messages}"
    );
    assert!(messages.contains("has no pin `Value.Mana`"), "{messages}");
}

#[test]
fn random_nodes_draw_from_the_graph_s_own_stream() {
    let text = asset(
        r#"(name: "rng", type: "u64", default: Some(42)), (name: "roll", type: "i32"),
           (name: "rolls", type: "array<i32>"), (name: "eased", type: "f32"),
           (name: "bits", type: "i32"), (name: "label", type: "string")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "flow.ForLoop", pins: {"Last": 9.0}),
        (id: 3, key: "random.Int", settings: {"stream": "rng"}, pins: {"Min": 1.0, "Max": 6.0}),
        (id: 4, key: "self.set.rolls"),
        (id: 5, key: "array.Add"),
        (id: 6, key: "self.get.rolls"),
        (id: 7, key: "self.set.eased"),
        (id: 8, key: "math.MapRangeClamped.f32", pins: {"Value": 15.0, "InB": 10.0, "OutA": 100.0, "OutB": 200.0}),
        (id: 9, key: "self.set.bits"),
        (id: 10, key: "math.ShiftLeft.i32", pins: {"Value": 3.0, "Shift": 4.0}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "LoopBody"), to: (3, "exec")),
        (from: (3, "then"), to: (4, "exec")),
        (from: (6, "Value"), to: (5, "Array")),
        (from: (3, "Result"), to: (5, "Item")),
        (from: (5, "Result"), to: (4, "Value")),
        (from: (2, "Completed"), to: (7, "exec")),
        (from: (8, "Result"), to: (7, "Value")),
        (from: (7, "then"), to: (9, "exec")),
        (from: (10, "Result"), to: (9, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    // The same draws `ackee::mathf::Stream` makes from the same seed, in either SDK.
    let mut stream = ackee_core::mathf::Stream::new(42);
    let expected: Vec<Value> = (0..10)
        .map(|_| Value::I32(stream.int_in_range(1, 6)))
        .collect();
    let var = |name: &str| instance.variable(&program, name).unwrap().clone();
    assert_eq!(var("rolls"), Value::Array(std::sync::Arc::new(expected)));
    assert_eq!(var("rng"), Value::U64(stream.state), "the stream moved on");
    assert_eq!(var("eased"), Value::F32(200.0));
    assert_eq!(var("bits"), Value::I32(48));

    // A stream must be one of the graph's `u64` variables.
    for (settings, message) in [
        ("{}", "`stream` names"),
        (r#"{"stream": "nope"}"#, "no variable `nope`"),
        (r#"{"stream": "roll"}"#, "not a `u64`"),
    ] {
        let text = asset(
            r#"(name: "roll", type: "i32")"#,
            &format!(
                r#"(id: 1, key: "event.BeginPlay"), (id: 2, key: "random.Bool", settings: {settings})"#
            ),
            r#"(from: (1, "then"), to: (2, "exec"))"#,
            "",
        );
        let messages = support::messages(&support::compile(&text)).join("\n");
        assert!(messages.contains(message), "{messages}");
    }
}

#[test]
fn string_nodes_cut_join_format_and_parse() {
    let text = asset(
        r#"(name: "joined", type: "string"), (name: "line", type: "string"),
           (name: "number", type: "i32"), (name: "parsed", type: "bool"),
           (name: "bad", type: "bool")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.joined"),
        (id: 3, key: "string.Join", pins: {"Separator": " + "}),
        (id: 4, key: "string.Split", pins: {"Text": " a,b , c ", "Separator": ","}),
        (id: 5, key: "self.set.line"),
        (id: 6, key: "string.Format", settings: {"args": 3.0}, pins: {"Format": "{0} has {2} {1}s {{ok}}", "Arg0": "Ada", "Arg1": "key"}),
        (id: 7, key: "string.Upper", pins: {"Text": "three"}),
        (id: 8, key: "self.set.number"),
        (id: 9, key: "string.ParseInt"),
        (id: 10, key: "string.Trim", pins: {"Text": "  -42 \n"}),
        (id: 11, key: "self.set.parsed"),
        (id: 12, key: "self.set.bad"),
        (id: 13, key: "string.ParseFloat", pins: {"Text": "1e"}),
        (id: 14, key: "logic.Not"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (4, "Result"), to: (3, "Pieces")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (5, "exec")),
        (from: (7, "Result"), to: (6, "Arg2")),
        (from: (6, "Result"), to: (5, "Value")),
        (from: (5, "then"), to: (8, "exec")),
        (from: (10, "Result"), to: (9, "Text")),
        (from: (9, "Result"), to: (8, "Value")),
        (from: (8, "then"), to: (11, "exec")),
        (from: (9, "Success"), to: (11, "Value")),
        (from: (11, "then"), to: (12, "exec")),
        (from: (13, "Success"), to: (14, "Value")),
        (from: (14, "Result"), to: (12, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    let var = |name: &str| instance.variable(&program, name).unwrap().clone();
    assert_eq!(var("joined"), Value::String(" a + b  +  c ".into()));
    assert_eq!(var("line"), Value::String("Ada has THREE keys {ok}".into()));
    assert_eq!(var("number"), Value::I32(-42));
    assert_eq!(var("parsed"), Value::Bool(true));
    assert_eq!(var("bad"), Value::Bool(true));
}

#[test]
fn multigate_runs_each_output_once_and_resets() {
    let text = asset(
        r#"(name: "order", type: "string")"#,
        r#"
        (id: 1, key: "event.Tick"),
        (id: 2, key: "flow.MultiGate", settings: {"outputs": 3.0}, pins: {"StartIndex": 1.0}),
        (id: 3, key: "self.set.order"),
        (id: 4, key: "string.Append", pins: {"B": "0"}),
        (id: 5, key: "self.get.order"),
        (id: 6, key: "self.set.order"),
        (id: 7, key: "string.Append", pins: {"B": "1"}),
        (id: 8, key: "self.set.order"),
        (id: 9, key: "string.Append", pins: {"B": "2"}),
        (id: 10, key: "event.BeginPlay"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "Out_0"), to: (3, "exec")),
        (from: (5, "Value"), to: (4, "A")),
        (from: (4, "Result"), to: (3, "Value")),
        (from: (2, "Out_1"), to: (6, "exec")),
        (from: (5, "Value"), to: (7, "A")),
        (from: (7, "Result"), to: (6, "Value")),
        (from: (2, "Out_2"), to: (8, "exec")),
        (from: (5, "Value"), to: (9, "A")),
        (from: (9, "Result"), to: (8, "Value")),
        (from: (10, "then"), to: (2, "Reset")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    for _ in 0..4 {
        fire(
            &program,
            &mut instance,
            &mut host,
            EventOp::Tick,
            &[Value::F32(0.1)],
        );
    }
    let order = |instance: &Instance| instance.variable(&program, "order").unwrap().clone();
    assert_eq!(
        order(&instance),
        Value::String("120".into()),
        "shut after each ran once"
    );
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    fire(
        &program,
        &mut instance,
        &mut host,
        EventOp::Tick,
        &[Value::F32(0.1)],
    );
    assert_eq!(
        order(&instance),
        Value::String("1201".into()),
        "a reset starts at StartIndex"
    );
}

#[test]
fn a_retriggerable_delay_starts_over_and_wait_until_asks_each_fixed_tick() {
    let text = asset(
        r#"(name: "fired", type: "i32"), (name: "open", type: "bool"), (name: "passed", type: "bool")"#,
        r#"
        (id: 1, key: "event.Tick"),
        (id: 2, key: "latent.RetriggerableDelay", pins: {"Duration": 1.0}),
        (id: 3, key: "self.set.fired"),
        (id: 4, key: "math.Add.i32", pins: {"B": 1.0}),
        (id: 5, key: "self.get.fired"),
        (id: 6, key: "event.BeginPlay"),
        (id: 7, key: "latent.WaitUntil"),
        (id: 8, key: "self.get.open"),
        (id: 9, key: "self.set.passed", pins: {"Value": true}),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "then"), to: (3, "exec")),
        (from: (5, "Value"), to: (4, "A")),
        (from: (4, "Result"), to: (3, "Value")),
        (from: (6, "then"), to: (7, "exec")),
        (from: (8, "Value"), to: (7, "Condition")),
        (from: (7, "then"), to: (9, "exec")),
        "#,
        "",
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    let var = |instance: &Instance, name: &str| instance.variable(&program, name).unwrap().clone();

    // Each Tick event retriggers the delay before a second has passed since the last one.
    for _ in 0..3 {
        fire(
            &program,
            &mut instance,
            &mut host,
            EventOp::Tick,
            &[Value::F32(0.6)],
        );
        assert!(vm::tick(&program, &mut instance, &mut host, 0.6).is_empty());
    }
    assert_eq!(
        var(&instance, "fired"),
        Value::I32(0),
        "restarted each time"
    );
    assert!(vm::tick(&program, &mut instance, &mut host, 0.6).is_empty());
    assert_eq!(
        var(&instance, "fired"),
        Value::I32(1),
        "a second after the last trigger"
    );

    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    assert_eq!(var(&instance, "passed"), Value::Bool(false));
    instance
        .set_variable(&program, "open", &PropertyValue::Bool(true))
        .unwrap();
    assert!(vm::tick(&program, &mut instance, &mut host, 0.1).is_empty());
    assert_eq!(
        var(&instance, "passed"),
        Value::Bool(false),
        "frames don't ask"
    );
    assert!(vm::fixed_tick(&program, &mut instance, &mut host).is_empty());
    assert_eq!(
        var(&instance, "passed"),
        Value::Bool(true),
        "the fixed tick does"
    );
}

/// What the timer test's graph does, written by hand: a looping half-second timer whose
/// event counts, cleared by the event's third run.
struct HandTimer {
    left: f32,
    runs: i32,
    active: bool,
}

impl HandTimer {
    fn tick(&mut self, dt: f32) {
        if !self.active {
            return;
        }
        self.left -= dt;
        if self.left <= 0.0 {
            let left = self.left + 0.5;
            self.left = if left > 0.0 { left } else { 0.5 };
            self.runs += 1;
            if self.runs == 3 {
                self.active = false;
            }
        }
    }
}

#[test]
fn a_timer_that_fires_and_is_cleared_on_the_same_tick_matches_a_hand_written_one() {
    let text = asset(
        r#"(name: "handle", type: "i32"), (name: "runs", type: "i32"), (name: "left", type: "f32"),
           (name: "active", type: "bool")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "timer.Set", settings: {"event": "Ring"}, pins: {"Time": 0.5, "Looping": true}),
        (id: 3, key: "self.set.handle"),
        (id: 4, key: "event.Custom", settings: {"name": "Ring"}),
        (id: 5, key: "self.set.runs"),
        (id: 6, key: "math.Add.i32", pins: {"B": 1.0}),
        (id: 7, key: "self.get.runs"),
        (id: 8, key: "flow.Branch"),
        (id: 9, key: "math.Equal.i32", pins: {"B": 3.0}),
        (id: 10, key: "timer.Clear"),
        (id: 11, key: "self.get.handle"),
        (id: 12, key: "event.Tick"),
        (id: 13, key: "self.set.left"),
        (id: 14, key: "timer.Remaining"),
        (id: 15, key: "self.set.active"),
        (id: 16, key: "timer.IsActive"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (2, "then"), to: (3, "exec")),
        (from: (2, "Handle"), to: (3, "Value")),
        (from: (4, "then"), to: (5, "exec")),
        (from: (7, "Value"), to: (6, "A")),
        (from: (6, "Result"), to: (5, "Value")),
        (from: (5, "then"), to: (8, "exec")),
        (from: (5, "Value"), to: (9, "A")),
        (from: (9, "Result"), to: (8, "Condition")),
        (from: (8, "True"), to: (10, "exec")),
        (from: (11, "Value"), to: (10, "Handle")),
        (from: (12, "then"), to: (13, "exec")),
        (from: (11, "Value"), to: (14, "Handle")),
        (from: (14, "Result"), to: (13, "Value")),
        (from: (13, "then"), to: (15, "exec")),
        (from: (11, "Value"), to: (16, "Handle")),
        (from: (16, "Result"), to: (15, "Value")),
        "#,
        "",
    );
    let program = program(&text);
    assert!(
        program
            .graph()
            .variables
            .iter()
            .any(|v| v.name == "__timers"),
        "the compiler added the timer table"
    );
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    let mut hand = HandTimer {
        left: 0.5,
        runs: 0,
        active: true,
    };
    // Uneven frames, as a real game has; the host ticks timers before the Tick event.
    for (frame, dt) in [0.2f32, 0.35, 0.1, 0.4, 0.05, 0.6, 0.3, 0.3, 0.5, 0.2]
        .into_iter()
        .enumerate()
    {
        assert!(vm::tick(&program, &mut instance, &mut host, dt).is_empty());
        fire(
            &program,
            &mut instance,
            &mut host,
            EventOp::Tick,
            &[Value::F32(dt)],
        );
        hand.tick(dt);
        let var = |name: &str| instance.variable(&program, name).unwrap().clone();
        assert_eq!(var("runs"), Value::I32(hand.runs), "frame {frame}");
        assert_eq!(var("active"), Value::Bool(hand.active), "frame {frame}");
        let left = if hand.active {
            hand.left.max(0.0)
        } else {
            -1.0
        };
        assert_eq!(var("left"), Value::F32(left), "frame {frame}");
    }
    assert_eq!(hand.runs, 3);
}

#[test]
fn timer_nodes_need_an_event_without_parameters() {
    for (settings, message) in [
        ("{}", "`event` names"),
        (r#"{"event": "Nope"}"#, "no custom event `Nope`"),
        (r#"{"event": "Takes"}"#, "takes parameters"),
    ] {
        let text = asset(
            "",
            &format!(
                r#"(id: 1, key: "event.BeginPlay"), (id: 2, key: "timer.Set", settings: {settings}),
                   (id: 3, key: "event.Custom", settings: {{"name": "Takes", "params": [{{"name": "x", "type": "i32"}}]}})"#
            ),
            r#"(from: (1, "then"), to: (2, "exec"))"#,
            "",
        );
        let messages = support::messages(&support::compile(&text)).join("\n");
        assert!(messages.contains(message), "{messages}");
    }
}

#[test]
fn maps_and_sets_live_in_locals_and_transient_variables() {
    let text = asset(
        r#"(name: "stock", type: "map<string,i32>", flags: [transient]), (name: "apples", type: "i32"),
           (name: "found", type: "bool"), (name: "missing", type: "bool"), (name: "names", type: "array<string>"),
           (name: "unique", type: "i32")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.stock"),
        (id: 3, key: "map.Add", pins: {"Key": "pear", "Value": 2.0}),
        (id: 4, key: "map.Add", pins: {"Key": "apple", "Value": 5.0}),
        (id: 5, key: "self.get.stock"),
        (id: 6, key: "self.set.apples"),
        (id: 7, key: "map.Find", pins: {"Key": "apple"}),
        (id: 8, key: "self.set.found"),
        (id: 9, key: "self.set.missing"),
        (id: 10, key: "map.Find", pins: {"Key": "kiwi"}),
        (id: 11, key: "logic.Not"),
        (id: 12, key: "self.set.names"),
        (id: 13, key: "map.Keys"),
        (id: 14, key: "self.set.unique"),
        (id: 15, key: "self.call.CountUnique"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (5, "Value"), to: (4, "Map")),
        (from: (4, "Result"), to: (3, "Map")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (6, "exec")),
        (from: (5, "Value"), to: (7, "Map")),
        (from: (7, "Value"), to: (6, "Value")),
        (from: (6, "then"), to: (8, "exec")),
        (from: (7, "Found"), to: (8, "Value")),
        (from: (8, "then"), to: (9, "exec")),
        (from: (5, "Value"), to: (10, "Map")),
        (from: (10, "Found"), to: (11, "Value")),
        (from: (11, "Result"), to: (9, "Value")),
        (from: (9, "then"), to: (12, "exec")),
        (from: (5, "Value"), to: (13, "Map")),
        (from: (13, "Result"), to: (12, "Value")),
        (from: (12, "then"), to: (15, "exec")),
        (from: (15, "then"), to: (14, "exec")),
        (from: (15, "count"), to: (14, "Value")),
        "#,
        r#"(
            name: "CountUnique",
            outputs: [(name: "count", type: "i32")],
            locals: [(name: "seen", type: "set<i32>")],
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "local.set.seen"),
                (id: 3, key: "set.Add", pins: {"Key": 3.0}),
                (id: 4, key: "set.Add", pins: {"Key": 1.0}),
                (id: 5, key: "set.Add", pins: {"Key": 3.0}),
                (id: 6, key: "local.get.seen"),
                (id: 7, key: "function.Return"),
                (id: 8, key: "set.Length"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (6, "Value"), to: (5, "Set")),
                (from: (5, "Result"), to: (4, "Set")),
                (from: (4, "Result"), to: (3, "Set")),
                (from: (3, "Result"), to: (2, "Value")),
                (from: (2, "then"), to: (7, "exec")),
                (from: (6, "Value"), to: (8, "Set")),
                (from: (8, "Result"), to: (7, "count")),
            ],
        )"#,
    );
    let program = program(&text);
    let mut instance = program.instantiate();
    let mut host = Recorder::default();
    fire(&program, &mut instance, &mut host, EventOp::BeginPlay, &[]);
    let var = |name: &str| instance.variable(&program, name).unwrap().clone();
    assert_eq!(var("apples"), Value::I32(5));
    assert_eq!(var("found"), Value::Bool(true));
    assert_eq!(var("missing"), Value::Bool(true));
    assert_eq!(
        var("names"),
        Value::Array(std::sync::Arc::new(vec![
            Value::String("apple".into()),
            Value::String("pear".into())
        ])),
        "keys come in key order"
    );
    assert_eq!(var("unique"), Value::I32(2));
}

#[test]
fn maps_and_sets_stay_inside_the_graph() {
    for (variables, functions, message) in [
        (
            r#"(name: "m", type: "map<i32,f32>")"#,
            "",
            "a map or set variable is transient",
        ),
        (
            r#"(name: "m", type: "set<string>", flags: [transient, replicated])"#,
            "",
            "a map or set variable is transient",
        ),
        (
            r#"(name: "m", type: "map<f32,i32>", flags: [transient])"#,
            "",
            "a map or set key",
        ),
        (
            "",
            r#"(name: "F", inputs: [(name: "m", type: "set<i32>")], nodes: [(id: 1, key: "function.Entry")])"#,
            "`m` is a map or set",
        ),
    ] {
        let text = asset(
            variables,
            r#"(id: 1, key: "event.BeginPlay")"#,
            "",
            functions,
        );
        let messages = support::messages(&support::compile(&text)).join("\n");
        assert!(messages.contains(message), "{message}: {messages}");
    }
}

#[test]
fn types_assets_declare_structs_and_enums_for_other_graphs() {
    let types = support::parse(
        r#"(
    version: 1,
    kind: Types,
    structs: [
        (name: "Loot", fields: [(name: "Count", type: "i32"), (name: "Kind", type: "Rarity"), (name: "Name", type: "string")]),
    ],
    enums: [
        (name: "Rarity", values: [("Common", 0), ("Rare", 5)]),
    ],
)"#,
    );
    assert!(types.validate().is_empty(), "{:?}", types.validate());
    let mut registry = support::registry();
    registry.add_graph("loot.Shared", &types);
    assert!(types.compile(&registry).graph.is_some());
    let Some(ackee_reflect::TypeDesc::Struct(loot)) = registry.named_type("loot.Loot") else {
        panic!("the struct is registered under its module");
    };
    // Laid out as C lays it out: i32, enum (i32), then a string at 8.
    assert_eq!(
        loot.fields.iter().map(|f| f.offset).collect::<Vec<_>>(),
        [0, 4, 8]
    );

    let text = asset(
        r#"(name: "prize", type: "Loot"), (name: "rare", type: "string")"#,
        r#"
        (id: 1, key: "event.BeginPlay"),
        (id: 2, key: "self.set.prize"),
        (id: 3, key: "struct.Make.Loot", pins: {"Count": 2.0, "Kind": "Rare", "Name": "gem"}),
        (id: 4, key: "self.set.rare"),
        (id: 5, key: "enum.ToString.Rarity"),
        "#,
        r#"
        (from: (1, "then"), to: (2, "exec")),
        (from: (3, "Result"), to: (2, "Value")),
        (from: (2, "then"), to: (4, "exec")),
        (from: (2, "Value.Kind"), to: (5, "Value")),
        (from: (5, "Result"), to: (4, "Value")),
        "#,
        "",
    );
    let output = support::parse(&text).compile(&registry);
    let messages = support::messages(&output);
    let program = Program::new(output.graph.unwrap_or_else(|| panic!("{messages:#?}")));
    let mut instance = program.instantiate();
    fire(
        &program,
        &mut instance,
        &mut Recorder::default(),
        EventOp::BeginPlay,
        &[],
    );
    assert_eq!(
        instance.variable(&program, "rare"),
        Some(&Value::String("Rare".into()))
    );

    // A struct may only use what comes before it, and a types asset holds nothing else.
    let bad = support::parse(
        r#"(version: 1, kind: Types, structs: [(name: "A", fields: [(name: "b", type: "B")]), (name: "B", fields: [(name: "x", type: "i32")])])"#,
    );
    let mut registry = support::registry();
    registry.add_graph("bad.Bad", &bad);
    let messages = support::messages(&bad.compile(&registry)).join("\n");
    assert!(messages.contains("`A`"), "{messages}");
}
