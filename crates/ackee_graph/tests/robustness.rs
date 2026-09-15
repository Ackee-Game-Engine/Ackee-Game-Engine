//! The loader, compiler and VM never panic, whatever they're given: random graphs built from the
//! registry's catalog (with random links, pin values and settings), and random edits of a
//! graph file. Seeded, so a failure reproduces; `ACKEE_GRAPH_FUZZ_ITERATIONS` runs longer.

mod support;

use std::collections::BTreeMap;
use std::path::Path;

use ackee_graph::vm::{self, Value};
use ackee_graph::{
    EventGraph, Function, GraphAsset, GraphBody, GraphContext, GraphKind, Link, Local, Macro, Node,
    NodeId, Param, PinDir, PinKind, PinRef, PinType, PropertyLiteral, Section, TypeExpr, Variable,
};

/// xorshift64*: small, deterministic, good enough to pick things.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

fn iterations(default: usize) -> usize {
    std::env::var("ACKEE_GRAPH_FUZZ_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn literal(rng: &mut Rng, depth: usize) -> PropertyLiteral {
    match rng.below(if depth > 1 { 4 } else { 6 }) {
        0 => PropertyLiteral::Bool(rng.chance(50)),
        1 => PropertyLiteral::Number(*rng.pick(&[
            0.0,
            1.0,
            -1.0,
            2.5,
            1e30,
            -7.0,
            f64::from(u32::MAX),
        ])),
        2 => PropertyLiteral::Text(rng.pick(&["", "Sliding", "hi", "Jump", "x y"]).to_string()),
        3 => PropertyLiteral::Vector((0..rng.below(5)).map(|i| i as f64).collect()),
        4 => PropertyLiteral::List((0..rng.below(4)).map(|_| literal(rng, depth + 1)).collect()),
        _ => PropertyLiteral::Map(
            (0..rng.below(3))
                .map(|_| {
                    (
                        rng.pick(&["name", "type", "x"]).to_string(),
                        literal(rng, depth + 1),
                    )
                })
                .collect(),
        ),
    }
}

/// Fills a body with random catalog nodes and links between their pins. Sensible bodies
/// only link outputs to inputs of the same sort and type, once per input, and keep nodes
/// where they may be, so some of them compile.
fn populate(
    rng: &mut Rng,
    asset: &GraphAsset,
    section: &Section,
    sensible: bool,
) -> (Vec<Node>, Vec<Link>) {
    let registry = support::registry();
    let ctx = GraphContext::new(asset, section);
    let catalog: Vec<_> = registry
        .catalog(&ctx)
        .into_iter()
        .filter(|e| {
            !sensible
                || match section {
                    Section::EventGraph(_) => true,
                    _ => !["event.", "on.", "latent."]
                        .iter()
                        .any(|p| e.key.starts_with(p)),
                }
        })
        .collect();
    let mut nodes: Vec<Node> = Vec::new();
    let mut defs = Vec::new();
    let mut events = std::collections::BTreeSet::new();
    for i in 0..rng.below(12) + 1 {
        let entry = rng.pick(&catalog);
        if sensible && entry.key.starts_with("event.") && !events.insert(entry.key.clone()) {
            continue;
        }
        let id = NodeId(i as u32 + 1 + rng.below(2) as u32 * 100);
        let mut node = Node::new(id, entry.key.clone(), [0.0, 0.0]);
        node.settings = entry.settings.clone();
        if !sensible && rng.chance(10) {
            node.settings.insert(
                rng.pick(&["outputs", "cases", "name", "params"])
                    .to_string(),
                literal(rng, 0),
            );
        }
        if !sensible && rng.chance(5) {
            node.key = rng
                .pick(&["future.Thing", "self.get.nope", "flow.SwitchEnum.Nope"])
                .to_string();
        }
        if let Ok(def) = registry.resolve(&node, &ctx) {
            if !sensible {
                for pin in &def.pins {
                    if rng.chance(15) {
                        node.pins.insert(pin.name.clone(), literal(rng, 0));
                    }
                }
            }
            defs.push((id, def));
        }
        nodes.push(node);
    }
    let mut links = Vec::new();
    if sensible {
        let mut taken = std::collections::BTreeSet::new();
        for _ in 0..nodes.len() * 3 {
            if defs.len() < 2 {
                break;
            }
            let (a, da) = rng.pick(&defs);
            let (b, db) = rng.pick(&defs);
            let outs: Vec<_> = da.pins.iter().filter(|p| p.dir == PinDir::Out).collect();
            let ins: Vec<_> = db.pins.iter().filter(|p| p.dir == PinDir::In).collect();
            if outs.is_empty() || ins.is_empty() {
                continue;
            }
            let out = *rng.pick(&outs);
            let inp = *rng.pick(&ins);
            let compatible = match (&out.kind, &inp.kind) {
                (PinKind::Exec, PinKind::Exec) => true,
                (PinKind::Value(x), PinKind::Value(y)) => x == y,
                (PinKind::Wildcard(_), PinKind::Value(_) | PinKind::Wildcard(_))
                | (PinKind::Value(_), PinKind::Wildcard(_)) => true,
                _ => false,
            };
            let key = if out.kind.is_exec() {
                (*a, out.name.clone(), true)
            } else {
                (*b, inp.name.clone(), false)
            };
            if compatible && taken.insert(key) {
                links.push(Link::new(
                    PinRef::new(*a, out.name.clone()),
                    PinRef::new(*b, inp.name.clone()),
                ));
            }
        }
    } else {
        let mut pins: Vec<(NodeId, String)> = defs
            .iter()
            .flat_map(|(id, def)| def.pins.iter().map(move |p| (*id, p.name.clone())))
            .collect();
        pins.extend(nodes.iter().map(|n| (n.id, "Nope".to_owned())));
        for _ in 0..rng.below(nodes.len() * 3 + 1) {
            let (a, pa) = rng.pick(&pins).clone();
            let (b, pb) = rng.pick(&pins).clone();
            links.push(Link::new(PinRef::new(a, pa), PinRef::new(b, pb)));
        }
    }
    (nodes, links)
}

fn random_asset(rng: &mut Rng) -> GraphAsset {
    let sensible = rng.chance(50);
    let mut asset = GraphAsset::new(if sensible {
        GraphKind::Component
    } else {
        *rng.pick(&[
            GraphKind::Component,
            GraphKind::FunctionLibrary,
            GraphKind::MacroLibrary,
        ])
    });
    let all_types = [
        "i32",
        "f32",
        "bool",
        "string",
        "array<asset>",
        "DoorMode",
        "vec3",
        "quat",
        "Nope",
    ];
    let types = if sensible {
        &all_types[..8]
    } else {
        &all_types[..]
    };
    for (i, ty) in types.iter().enumerate() {
        if rng.chance(60) {
            let mut variable = Variable::new(format!("v{i}"), TypeExpr::parse(ty).unwrap());
            if !sensible && rng.chance(30) {
                variable.default = Some(literal(rng, 0));
            }
            asset.variables.push(variable);
        }
    }
    asset.functions.push(Function {
        name: "F".into(),
        inputs: vec![Param::new(
            "a",
            TypeExpr::parse(rng.pick::<&str>(types)).unwrap(),
        )],
        outputs: vec![Param::new(
            "b",
            TypeExpr::parse(rng.pick::<&str>(types)).unwrap(),
        )],
        locals: vec![Local {
            name: "l".into(),
            ty: TypeExpr::parse(rng.pick::<&str>(types)).unwrap(),
            default: (!sensible && rng.chance(30)).then(|| literal(rng, 0)),
        }],
        flags: if !sensible && rng.chance(30) {
            vec![ackee_graph::FunctionFlag::Pure]
        } else {
            Vec::new()
        },
        ..Function::default()
    });
    asset.macros.push(Macro {
        name: "M".into(),
        inputs: vec![
            Param::new("In", PinType::Exec),
            Param::new("W", PinType::Wildcard),
        ],
        outputs: vec![
            Param::new("Out", PinType::Exec),
            Param::new("R", PinType::Wildcard),
        ],
        ..Macro::default()
    });
    asset.event_graphs.push(EventGraph {
        name: "EventGraph".into(),
        ..EventGraph::default()
    });
    for (index, section) in [
        Section::EventGraph("EventGraph".into()),
        Section::Function("F".into()),
        Section::Macro("M".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let (nodes, links) = populate(rng, &asset, &section, sensible);
        let body: &mut dyn GraphBody = match index {
            0 => &mut asset.event_graphs[0],
            1 => &mut asset.functions[0],
            _ => &mut asset.macros[0],
        };
        *body.nodes_mut() = nodes;
        *body.links_mut() = links;
    }
    asset
}

/// A host that answers every request with a plausible value.
struct Obliging;

impl vm::Host for Obliging {
    fn call_native(&mut self, _: &str, _: &[Value]) -> Result<Option<Value>, String> {
        Ok(Some(Value::Entity(0)))
    }
    fn call_component(
        &mut self,
        _: u64,
        _: &str,
        _: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Ok(vec![Value::Bool(true)])
    }
    fn call_library(&mut self, _: &str, _: &str, _: &[Value]) -> Result<Vec<Value>, String> {
        Err("no libraries".into())
    }
    fn get_field(&mut self, _: u64, _: &str, _: &str) -> Result<Value, String> {
        Ok(Value::Vec3([0.0; 3]))
    }
    fn set_field(&mut self, _: u64, _: &str, _: &str, _: &Value) -> Result<(), String> {
        Ok(())
    }
}

/// Fires every event with zero arguments, calls every function, and ticks a few times.
/// Runtime errors are fine; panics are not.
fn run_everything(graph: ackee_graph::CompiledGraph) {
    let program = vm::Program::new(graph);
    let mut instance = program.instantiate();
    let graph = program.graph().clone();
    for round in 0..2 {
        for (index, event) in graph.events.iter().enumerate() {
            let body = &graph.bodies[event.body as usize];
            let args: Vec<Value> = event
                .params
                .iter()
                .map(|r| Value::default_for(&body.registers[r.0 as usize]))
                .collect();
            if round == 0 {
                let _ = vm::fire(&program, &mut instance, &mut vm::NoHost, index, &args);
            } else {
                let _ = vm::fire(&program, &mut instance, &mut Obliging, index, &args);
            }
        }
        for (name, body) in &graph.functions {
            let ackee_graph::compile::BodyKind::Function { params, .. } =
                &graph.bodies[*body as usize].kind
            else {
                continue;
            };
            let body = &graph.bodies[*body as usize];
            let args: Vec<Value> = params
                .iter()
                .map(|r| Value::default_for(&body.registers[r.0 as usize]))
                .collect();
            let _ = vm::call(&program, &mut instance, &mut Obliging, name, &args);
        }
        for _ in 0..3 {
            let _ = vm::tick(&program, &mut instance, &mut Obliging, 0.4);
        }
    }
}

#[test]
fn random_graphs_compile_without_panicking() {
    let registry = support::registry();
    let mut rng = Rng(0x0ACE_E0A5_5E75);
    let mut compiled = 0;
    let mut outcomes: BTreeMap<&str, usize> = BTreeMap::new();
    for _ in 0..iterations(300) {
        let asset = random_asset(&mut rng);
        let text = asset.to_ron();
        let reread = GraphAsset::parse(&text, Path::new("random.graph.ron"))
            .unwrap_or_else(|e| panic!("a written asset doesn't read back: {e}\n{text}"));
        assert_eq!(reread.to_ron(), text);
        let output = std::panic::catch_unwind(|| asset.compile(&registry))
            .unwrap_or_else(|_| panic!("the compiler panicked on\n{text}"));
        if let Some(graph) = &output.graph {
            compiled += 1;
            for body in &graph.bodies {
                assert_eq!(body.code.len(), body.origins.len());
                let _ = graph.disassemble(body);
            }
            std::panic::catch_unwind(|| run_everything(graph.clone())).unwrap_or_else(|_| {
                panic!(
                    "the VM panicked on
{text}"
                )
            });
        }
        *outcomes
            .entry(if output.graph.is_some() {
                "compiled"
            } else {
                "refused"
            })
            .or_default() += 1;
    }
    // The generator should reach code generation sometimes, not only the checks.
    println!("{outcomes:?}");
    assert!(compiled > 0, "{outcomes:?}");
}

#[test]
fn edited_graph_files_load_or_fail_cleanly() {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/door.graph.ron"),
    )
    .unwrap();
    let registry = support::registry();
    let mut rng = Rng(0xD00D_F00D);
    let alphabet = b"(){}[]:,\"\\ 0123456789.-eE_abcxyzSomeNnuvtr\n";
    for _ in 0..iterations(2000) {
        let mut bytes = text.clone().into_bytes();
        for _ in 0..rng.below(6) + 1 {
            let at = rng.below(bytes.len());
            match rng.below(3) {
                0 => bytes[at] = *rng.pick(alphabet),
                1 => {
                    bytes.remove(at);
                }
                _ => bytes.insert(at, *rng.pick(alphabet)),
            }
        }
        let Ok(edited) = String::from_utf8(bytes) else {
            continue;
        };
        let loaded =
            std::panic::catch_unwind(|| GraphAsset::parse(&edited, Path::new("edited.graph.ron")))
                .unwrap_or_else(|_| panic!("the loader panicked on\n{edited}"));
        if let Ok(asset) = loaded {
            std::panic::catch_unwind(|| asset.compile(&registry))
                .unwrap_or_else(|_| panic!("the compiler panicked on\n{edited}"));
        }
    }
}
