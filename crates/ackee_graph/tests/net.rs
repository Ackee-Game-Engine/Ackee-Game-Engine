//! Networking in graphs: authority and control queries, RPC events and functions, and
//! RepNotify, through the registry, the compiler and the VM.

mod support;

use ackee_graph::vm::{self, Host, Value};
use ackee_graph::{
    ComponentDesc, EventOp, GraphAsset, GraphContext, Node, NodeId, NodeOp, NodeRegistry,
    PropertyLiteral, ResolveError, RpcKind, Section,
};
use ackee_reflect::{FunctionFlags, TypeDesc};

const ARENA: &str = r#"(
    version: 1,
    kind: Component,
    variables: [
        (name: "health", type: "i32", flags: [replicated], notify: Some("OnHealth")),
        (name: "score", type: "i32", flags: [replicated]),
        (name: "shots", type: "i32"),
    ],
    event_graphs: [
        (
            name: "EventGraph",
            nodes: [
                (id: 1, key: "event.BeginPlay"),
                (id: 2, key: "net.HasAuthority"),
                (id: 3, key: "native.log", pins: {"message": "authority"}),
                (id: 4, key: "native.log", pins: {"message": "remote"}),
                (id: 5, key: "self.call.Shoot", pins: {"power": 2.0}),
                (id: 6, key: "event.Custom", settings: {"name": "Shoot", "params": [{"name": "power", "type": "f32"}], "reliable": true, "rpc": "server"}),
                (id: 7, key: "self.set.score", pins: {"Value": 7.0}),
                (id: 8, key: "event.RepNotify", settings: {"variable": "health"}),
                (id: 9, key: "native.log", pins: {"message": "health arrived"}),
                (id: 10, key: "call.Blaster.Fire", pins: {"Direction": [0.0, 0.0, 1.0]}),
                (id: 11, key: "net.IsLocallyControlled"),
                (id: 12, key: "flow.Branch"),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
                (from: (2, "Authority"), to: (3, "exec")),
                (from: (2, "Remote"), to: (4, "exec")),
                (from: (3, "then"), to: (5, "exec")),
                (from: (4, "then"), to: (12, "exec")),
                (from: (6, "then"), to: (7, "exec")),
                (from: (8, "then"), to: (9, "exec")),
                (from: (11, "Result"), to: (12, "Condition")),
                (from: (12, "True"), to: (10, "exec")),
            ],
        ),
    ],
    functions: [
        (
            name: "OnHealth",
            nodes: [
                (id: 1, key: "function.Entry"),
                (id: 2, key: "native.log", pins: {"message": "notify"}),
            ],
            links: [
                (from: (1, "then"), to: (2, "exec")),
            ],
        ),
    ],
)"#;

fn registry() -> NodeRegistry {
    let mut registry = support::registry();
    registry.add_component(ComponentDesc {
        name: "arena_rust.Blaster".into(),
        functions: vec![support::function(
            "Fire",
            FunctionFlags::RPC_SERVER | FunctionFlags::RELIABLE,
            &[("Direction", TypeDesc::Vec3)],
            None,
        )],
        ..ComponentDesc::default()
    });
    registry
}

fn arena() -> GraphAsset {
    support::parse(ARENA)
}

fn resolve(
    key: &str,
    settings: &[(&str, PropertyLiteral)],
) -> Result<ackee_graph::NodeDef, ResolveError> {
    let asset = arena();
    let section = Section::EventGraph("EventGraph".into());
    let mut node = Node::new(NodeId(1), key, [0.0, 0.0]);
    node.settings = settings
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    registry().resolve(&node, &GraphContext::new(&asset, &section))
}

fn text(s: &str) -> PropertyLiteral {
    PropertyLiteral::Text(s.into())
}

#[test]
fn networking_nodes_resolve() {
    assert_eq!(
        resolve("net.HasAuthority", &[]).unwrap().signature(),
        "net.HasAuthority(exec, Target: entity) -> (Authority, Remote)"
    );
    assert_eq!(
        resolve("net.IsLocallyControlled", &[]).unwrap().signature(),
        "net.IsLocallyControlled(Target: entity) -> (Result: bool)"
    );
    assert_eq!(
        resolve("net.IsServer", &[]).unwrap().signature(),
        "net.IsServer() -> (Result: bool)"
    );
    assert_eq!(
        resolve("self.call.Shoot", &[]).unwrap().op,
        NodeOp::CallRpc {
            component: None,
            function: "Shoot".into()
        }
    );
    let fire = resolve("call.Blaster.Fire", &[]).unwrap();
    assert_eq!(
        fire.signature(),
        "call.Blaster.Fire(exec, Target: entity, Direction: vec3) -> (then)"
    );
    assert_eq!(
        fire.op,
        NodeOp::CallRpc {
            component: Some("arena_rust.Blaster".into()),
            function: "Fire".into()
        }
    );
    assert_eq!(
        resolve("event.RepNotify", &[("variable", text("health"))])
            .unwrap()
            .op,
        NodeOp::Event(EventOp::RepNotify("health".into()))
    );
    assert_eq!(
        resolve("event.RepNotify", &[("variable", text("shots"))]),
        Err(ResolveError::Invalid("`shots` is not replicated".into()))
    );
    assert_eq!(
        resolve("event.RepNotify", &[("variable", text("nope"))]),
        Err(ResolveError::Invalid(
            "no variable `nope` to notify about".into()
        ))
    );
    for bad in [
        vec![("name", text("E")), ("rpc", text("sometimes"))],
        vec![("name", text("E")), ("rpc", PropertyLiteral::Bool(true))],
        vec![
            ("name", text("E")),
            ("reliable", PropertyLiteral::Bool(true)),
        ],
    ] {
        assert!(matches!(
            resolve("event.Custom", &bad),
            Err(ResolveError::Invalid(_))
        ));
    }
    let events = ackee_graph::custom_events(&arena());
    assert_eq!(events[0].rpc, Some(RpcKind::Server));
    assert!(events[0].reliable);

    // RepNotify is offered for replicated variables only.
    let asset = arena();
    let section = Section::EventGraph("EventGraph".into());
    let catalog = registry().catalog(&GraphContext::new(&asset, &section));
    let notifies: Vec<_> = catalog
        .iter()
        .filter(|e| e.key == "event.RepNotify")
        .map(|e| e.settings["variable"].clone())
        .collect();
    assert_eq!(notifies, [text("health"), text("score")]);
}

#[test]
fn authority_and_rpcs_compile_to_host_requests() {
    let output = arena().compile(&registry());
    let graph = output
        .graph
        .unwrap_or_else(|| panic!("{:#?}", support::messages(&arena().compile(&registry()))));
    assert_eq!(
        graph.disassemble(&graph.bodies[0]),
        r#"  0  Net HasAuthority r0 of entity 0v0                ; node 2
  1  JumpIfNot r0 -> 3                                ; node 2
  2  Jump -> 10                                       ; node 2
  3  CallNative log ("remote") -> ()                  ; node 4
  4  Net IsLocallyControlled r1 of entity 0v0         ; node 11
  5  JumpIfNot r1 -> 7                                ; node 12
  6  Jump -> 8                                        ; node 12
  7  Ret                                              ; node 12
  8  CallRpc arena_rust.Blaster.Fire on entity 0v0 ((0, 0, 1)) ; node 10
  9  Ret                                              ; node 10
 10  CallNative log ("authority") -> ()               ; node 3
 11  CallRpc self.Shoot on entity 0v0 (2) else CallEvent ; node 5
 12  Ret                                              ; node 5
 13  StoreVar score <- 7                              ; node 7
 14  Ret                                              ; node 7
 15  CallNative log ("health arrived") -> ()          ; node 9
 16  Ret                                              ; node 9
"#
    );
    let ops: Vec<_> = graph.events.iter().map(|e| e.op.clone()).collect();
    assert_eq!(
        ops,
        [
            EventOp::BeginPlay,
            EventOp::Custom("Shoot".into()),
            EventOp::RepNotify("health".into())
        ]
    );
    assert_eq!(graph.variables[0].notify.as_deref(), Some("OnHealth"));
}

/// A host playing a networking role.
#[derive(Default)]
struct Net {
    authority: bool,
    controlled: bool,
    run_here: bool,
    log: Vec<String>,
    rpcs: Vec<String>,
}

impl Host for Net {
    fn call_native(&mut self, _: u32, _: &str, args: &[&Value]) -> Result<Option<Value>, String> {
        self.log.push(args[0].to_string());
        Ok(None)
    }
    fn call_component(
        &mut self,
        _: u64,
        _: &str,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err("not in this test".into())
    }
    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("not in this test".into())
    }
    fn get_field(&mut self, _: u64, _: &str, _: &str) -> Result<Value, String> {
        Err("not in this test".into())
    }
    fn set_field(&mut self, _: u64, _: &str, _: &str, _: &Value) -> Result<(), String> {
        Err("not in this test".into())
    }
    fn has_authority(&mut self, _: u64) -> bool {
        self.authority
    }
    fn is_locally_controlled(&mut self, _: u64) -> bool {
        self.controlled
    }
    fn call_rpc(
        &mut self,
        target: u64,
        component: Option<&str>,
        function: &str,
        args: &[Value],
    ) -> Result<bool, String> {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        self.rpcs.push(format!(
            "{target}:{}.{function}({})",
            component.unwrap_or("self"),
            args.join(", ")
        ));
        Ok(self.run_here)
    }
}

/// Standalone behaviour: everything a plain host doesn't override.
struct Standalone(Vec<String>);

impl Host for Standalone {
    fn call_native(&mut self, _: u32, _: &str, args: &[&Value]) -> Result<Option<Value>, String> {
        self.0.push(args[0].to_string());
        Ok(None)
    }
    fn call_component(
        &mut self,
        _: u64,
        _: &str,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err("not in this test".into())
    }
    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("not in this test".into())
    }
    fn get_field(&mut self, _: u64, _: &str, _: &str) -> Result<Value, String> {
        Err("not in this test".into())
    }
    fn set_field(&mut self, _: u64, _: &str, _: &str, _: &Value) -> Result<(), String> {
        Err("not in this test".into())
    }
}

#[test]
fn the_host_decides_authority_control_and_where_rpcs_run() {
    let program = vm::Program::new(arena().compile(&registry()).graph.unwrap());
    let begin = program.event(&EventOp::BeginPlay).unwrap();
    let score = |instance: &vm::Instance| instance.variable(&program, "score").cloned();

    // Standalone: authority, and the RPC event runs right here.
    let mut instance = program.instantiate();
    let mut standalone = Standalone(Vec::new());
    vm::fire(&program, &mut instance, &mut standalone, begin, &[]).unwrap();
    assert_eq!(standalone.0, ["authority"]);
    assert_eq!(score(&instance), Some(Value::I32(7)));

    // A server that sends the RPC elsewhere: it isn't run here.
    let mut instance = program.instantiate();
    let mut server = Net {
        authority: true,
        ..Net::default()
    };
    vm::fire(&program, &mut instance, &mut server, begin, &[]).unwrap();
    assert_eq!(server.log, ["authority"]);
    assert_eq!(server.rpcs, ["0:self.Shoot(2)"]);
    assert_eq!(score(&instance), Some(Value::I32(0)));

    // A client controlling the entity sends the component's server RPC.
    let mut instance = program.instantiate();
    let mut client = Net {
        controlled: true,
        ..Net::default()
    };
    vm::fire(&program, &mut instance, &mut client, begin, &[]).unwrap();
    assert_eq!(client.log, ["remote"]);
    assert_eq!(client.rpcs, ["0:arena_rust.Blaster.Fire((0, 0, 1))"]);

    // A client that doesn't control it sends nothing.
    let mut watcher = Net::default();
    vm::fire(
        &program,
        &mut program.instantiate(),
        &mut watcher,
        begin,
        &[],
    )
    .unwrap();
    assert!(watcher.rpcs.is_empty());

    // The host running an incoming RPC fires the event directly.
    let shoot = program.event(&EventOp::Custom("Shoot".into())).unwrap();
    let mut instance = program.instantiate();
    vm::fire(
        &program,
        &mut instance,
        &mut Net::default(),
        shoot,
        &[Value::F32(1.0)],
    )
    .unwrap();
    assert_eq!(score(&instance), Some(Value::I32(7)));
}

#[test]
fn replicated_values_run_notify_functions_and_rep_notify_events() {
    let program = vm::Program::new(arena().compile(&registry()).graph.unwrap());
    let mut instance = program.instantiate();
    let mut host = Net::default();
    vm::notify_replicated(&program, &mut instance, &mut host, "health").unwrap();
    assert_eq!(host.log, ["notify", "health arrived"]);
    host.log.clear();
    vm::notify_replicated(&program, &mut instance, &mut host, "score").unwrap();
    vm::notify_replicated(&program, &mut instance, &mut host, "nope").unwrap();
    assert!(host.log.is_empty());
}

#[test]
fn rpc_arguments_and_duplicate_notifications_are_checked() {
    let broken = ARENA
        .replace(
            r#""params": [{"name": "power", "type": "f32"}]"#,
            r#""params": [{"name": "power", "type": "array<f32>"}]"#,
        )
        .replace(
            r#"(id: 12, key: "flow.Branch"),"#,
            r#"(id: 12, key: "flow.Branch"),
                (id: 13, key: "event.RepNotify", settings: {"variable": "health"}),"#,
        )
        .replace(
            r#"(id: 5, key: "self.call.Shoot", pins: {"power": 2.0}),"#,
            r#"(id: 5, key: "self.call.Shoot"),"#,
        );
    let output = support::parse(&broken).compile(&registry());
    assert!(output.graph.is_none());
    assert_eq!(
        support::messages(&output),
        [
            "error: event graph `EventGraph`, node 13: RepNotify of `health` is already handled (event graph `EventGraph`, node 8)",
            "error: asset: the RPC event `Shoot` can't send `power`: RPC arguments can't be array<f32>",
        ]
    );
}
