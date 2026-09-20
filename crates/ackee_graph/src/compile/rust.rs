//! A second backend: the typed representation to Rust source.
//!
//! [`bytecode`](super::bytecode) lowers the typed graph to registers the VM walks. This
//! lowers the *same* typed graph to Rust that `ackee build` compiles into a module, so a
//! shipped graph costs what hand-written gameplay costs rather than what interpreting it
//! costs. A profile of the spinner graph put half its tick in the VM's own dispatch and
//! another quarter in marshalling values across the native bridge; neither exists here.
//!
//! Both backends start from [`TypedBody`], after the same flattening, typing and conversion
//! insertion, so a graph means one thing and the backends only disagree about how it runs.
//! `ackee parity` is what holds them to that: the same sample, both ways, byte for byte.
//!
//! **This backend is young.** It emits the node kinds listed in [`emit`] and *refuses*
//! everything else with an error, because a backend that guesses at a node it does not
//! understand produces a game that runs differently from the one the author debugged. A
//! graph it cannot express fails to build; it never silently diverges.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use ackee_reflect::{PropertyValue, TypeDesc};

use super::typing::{Input, TypedBody, TypedNode};
use crate::asset::{GraphAsset, NodeId};
use crate::diagnostic::{Diagnostic, Location, Section};
use crate::registry::{EventOp, MathFn, NodeOp, NodeRegistry, PinDir};

/// Rust source for one graph, and the component it defines.
#[derive(Debug, Clone)]
pub struct RustSource {
    /// The component's Rust type name, which is the graph's name.
    pub component: String,
    pub source: String,
}

/// What [`emit`] produced, in the shape of [`CompileOutput`](super::CompileOutput).
#[derive(Debug, Default)]
pub struct RustOutput {
    pub source: Option<RustSource>,
    pub diagnostics: Vec<Diagnostic>,
}

/// An engine function as Rust: how many arguments it takes (after the entity), and a
/// template for the call. `{e}` is the entity expression, `{0}`, `{1}` the other arguments.
///
/// The templates must match what `natives_context.rs` does to the letter, because a graph
/// and its transpiled twin have to produce the same frame. `location` and `rotation` read
/// the *world* transform, as the native does; `set_pose` reads once and writes once, which
/// is the read-modify-write the native performs.
struct NativeDef {
    /// Whether the native's first parameter is the entity it acts on (0 meaning "mine").
    entity: bool,
    args: usize,
    /// A Rust expression, or a statement when the native returns nothing.
    template: &'static str,
}

fn native_defs() -> BTreeMap<&'static str, NativeDef> {
    BTreeMap::from([
        (
            "elapsed",
            NativeDef {
                entity: false,
                args: 0,
                template: "ctx.elapsed()",
            },
        ),
        (
            "location",
            NativeDef {
                entity: true,
                args: 0,
                template: "{e}.translation",
            },
        ),
        (
            "rotation",
            NativeDef {
                entity: true,
                args: 0,
                template: "{e}.rotation",
            },
        ),
        (
            "set_pose",
            NativeDef {
                entity: true,
                args: 2,
                template: "{ let mut __t = {e}; __t.translation = {0}; __t.rotation = {1}; \
                           ctx.set_transform(&__t); }",
            },
        ),
    ])
}

/// Emits Rust for `asset`'s event graphs.
///
/// Supported today: the `BeginPlay` and `Tick` events; `GetVariable`; the arithmetic,
/// comparison, trigonometric and vector [`MathFn`]s covered by [`math_expr`]; `Convert`;
/// and the engine functions in [`native_defs`]. Everything else is an error naming the node,
/// so the VM stays the only way to run a graph this cannot yet express.
pub(super) fn emit(
    component: &str,
    asset: &GraphAsset,
    bodies: &[TypedBody],
    registry: &NodeRegistry,
) -> RustOutput {
    let mut out = RustOutput::default();
    let component = component.to_owned();
    let mut source = String::new();

    let _ = writeln!(
        source,
        "// Generated from the graph `{component}`. Do not edit: `ackee build` rewrites it.\n\
         #![allow(clippy::all, unused_variables, unused_mut, unused_parens)]\n\
         use ackee::prelude::*;\n"
    );

    // The graph's variables are the component's properties, in the order the graph declares
    // them, so the editor shows the same inspector either way.
    let _ = writeln!(
        source,
        "#[derive(Component, Debug)]\npub struct {component} {{"
    );
    let mut defaults = String::new();
    for variable in &asset.variables {
        let ty = match registry.resolve_type(&variable.ty) {
            Ok(ty) => ty,
            Err(error) => {
                out.diagnostics.push(Diagnostic::error(
                    Location::section(Section::Variable(variable.name.clone())),
                    error.to_string(),
                ));
                continue;
            }
        };
        let Some(rust) = rust_type(&ty) else {
            out.diagnostics.push(Diagnostic::error(
                Location::section(Section::Variable(variable.name.clone())),
                format!("the Rust backend has no type for `{ty}` yet"),
            ));
            continue;
        };
        let _ = writeln!(source, "    #[property]\n    {}: {rust},", variable.name);
        let default = variable
            .default_value(&ty)
            .as_ref()
            .and_then(literal)
            .unwrap_or_else(|| format!("<{rust} as Default>::default()"));
        let _ = writeln!(defaults, "            {}: {default},", variable.name);
    }
    let _ = writeln!(source, "}}\n");
    let _ = writeln!(
        source,
        "impl Default for {component} {{\n    fn default() -> Self {{\n        Self {{\n\
         {defaults}        }}\n    }}\n}}\n"
    );

    let mut methods = String::new();
    for body in bodies.iter().take(asset.event_graphs.len()) {
        for (id, node) in &body.nodes {
            let NodeOp::Event(op) = &node.def.op else {
                continue;
            };
            match op {
                EventOp::Tick => emit_event(
                    body,
                    *id,
                    "fn on_tick(&mut self, ctx: &mut Context<'_>, delta_seconds: f32)",
                    &mut methods,
                    &mut out.diagnostics,
                ),
                EventOp::BeginPlay => emit_event(
                    body,
                    *id,
                    "fn on_begin_play(&mut self, ctx: &mut Context<'_>)",
                    &mut methods,
                    &mut out.diagnostics,
                ),
                other => out.diagnostics.push(Diagnostic::error(
                    Location::section(body.section.clone()).node(node.origin.node),
                    format!("the Rust backend does not handle the `{other:?}` event yet"),
                )),
            }
        }
    }
    let _ = writeln!(
        source,
        "impl Behaviour for {component} {{\n{methods}}}\n\n\
         ackee::module!(\"{component}\", [{component}]);"
    );

    if out.diagnostics.iter().any(Diagnostic::is_error) {
        return out;
    }
    out.source = Some(RustSource { component, source });
    out
}

fn emit_event(
    body: &TypedBody,
    entry: NodeId,
    signature: &str,
    methods: &mut String,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut emitter = Emitter {
        body,
        natives: native_defs(),
        bound: BTreeSet::new(),
        statements: String::new(),
        diagnostics,
    };
    // The event's execution output leads to the first node that runs.
    let next = body.nodes[&entry]
        .next
        .iter()
        .find_map(|n| *n)
        .map(|(node, _)| node);
    emitter.chain(next);
    let statements = std::mem::take(&mut emitter.statements);
    let _ = writeln!(methods, "    {signature} {{\n{statements}    }}");
}

struct Emitter<'a> {
    body: &'a TypedBody,
    natives: BTreeMap<&'static str, NativeDef>,
    /// Pure nodes already bound to a `let`, so a value feeding two places is computed once --
    /// the rule the bytecode backend follows as well.
    bound: BTreeSet<NodeId>,
    statements: String,
    diagnostics: &'a mut Vec<Diagnostic>,
}

/// The positions of a node's value inputs, in order, skipping its execution pins.
fn value_inputs(node: &TypedNode) -> Vec<usize> {
    node.def
        .pins
        .iter()
        .enumerate()
        .filter(|(_, pin)| pin.dir == PinDir::In && !pin.kind.is_exec())
        .map(|(index, _)| index)
        .collect()
}

impl Emitter<'_> {
    fn error(&mut self, node: &TypedNode, message: String) {
        self.diagnostics.push(Diagnostic::error(
            Location::section(self.body.section.clone()).node(node.origin.node),
            message,
        ));
    }

    /// Emits the statements for a chain of execution, following each node's first execution
    /// output until the wire ends.
    fn chain(&mut self, mut next: Option<NodeId>) {
        let mut guard = 0;
        while let Some(id) = next {
            guard += 1;
            if guard > 10_000 {
                return;
            }
            let Some(node) = self.body.nodes.get(&id) else {
                return;
            };
            self.statement(id, node);
            next = node.next.iter().find_map(|n| *n).map(|(node, _)| node);
        }
    }

    /// One impure node, as a statement.
    fn statement(&mut self, id: NodeId, node: &TypedNode) {
        match &node.def.op {
            NodeOp::CallNative { name, .. } => {
                let Some(call) = self.native_call(id, node, name) else {
                    return;
                };
                // A native that returns something is bound so later nodes can read it.
                if node
                    .def
                    .pins
                    .iter()
                    .any(|p| p.dir == PinDir::Out && p.name != "then")
                {
                    let _ = writeln!(self.statements, "        let n{id} = {call};");
                    self.bound.insert(id);
                } else {
                    let _ = writeln!(self.statements, "        {call};");
                }
            }
            NodeOp::SetVariable(name) => {
                let Some(pin) = value_inputs(node).first().copied() else {
                    return self.error(node, "this Set node has no value input".to_owned());
                };
                let Some(value) = self.input(node, pin) else {
                    return;
                };
                let _ = writeln!(self.statements, "        self.{name} = {value};");
            }
            other => self.error(
                node,
                format!("the Rust backend does not handle `{other:?}` yet"),
            ),
        }
    }

    /// The Rust expression for the value on an input pin.
    fn input(&mut self, node: &TypedNode, pin: usize) -> Option<String> {
        match node.inputs.get(pin) {
            Some(Input::Const(value)) => literal(value).or_else(|| {
                self.error(
                    node,
                    format!("the Rust backend cannot write `{value:?}` yet"),
                );
                None
            }),
            Some(Input::Link {
                node: from,
                pin: from_pin,
                convert,
            }) => {
                let (from, from_pin, convert) = (*from, *from_pin, *convert);
                let value = self.value(from, from_pin)?;
                Some(match convert {
                    Some((_, to)) => match rust_type_of_property(to) {
                        Some(ty) => format!("(({value}) as {ty})"),
                        None => value,
                    },
                    None => value,
                })
            }
            _ => {
                self.error(node, "this input has no value".to_owned());
                None
            }
        }
    }

    /// The expression for an output pin of `id`, emitting the node that produces it first.
    fn value(&mut self, id: NodeId, pin: usize) -> Option<String> {
        let node = self.body.nodes.get(&id)?.clone();
        // An event's outputs are its parameters rather than a computed value.
        if let NodeOp::Event(op) = &node.def.op {
            let name = node.def.pins.get(pin).map(|p| p.name.as_str());
            return match (op, name) {
                (EventOp::Tick, Some("DeltaSeconds")) => Some("delta_seconds".to_owned()),
                _ => {
                    self.error(
                        &node,
                        "the Rust backend cannot read this event output yet".to_owned(),
                    );
                    None
                }
            };
        }
        // A node with several outputs -- `Break` is the one so far -- binds its *input* once
        // and each output pin is a field of it, so a graph that breaks a vector and uses two
        // of the parts still evaluates the vector once.
        if let NodeOp::Math(op) = &node.def.op
            && op.func == MathFn::Break
        {
            if !self.bound.contains(&id) {
                let value = self.input(&node, *value_inputs(&node).first()?)?;
                let _ = writeln!(self.statements, "        let n{id} = {value};");
                self.bound.insert(id);
            }
            let name = node.def.pins.get(pin).map(|p| p.name.as_str());
            let field = match name {
                Some("X") | Some("R") => "x",
                Some("Y") | Some("G") => "y",
                Some("Z") | Some("B") => "z",
                Some("W") | Some("A") => "w",
                _ => {
                    self.error(
                        &node,
                        "the Rust backend cannot read this part yet".to_owned(),
                    );
                    return None;
                }
            };
            return Some(format!("n{id}.{field}"));
        }
        if self.bound.contains(&id) {
            return Some(format!("n{id}"));
        }
        let expression = match &node.def.op {
            NodeOp::GetVariable(name) => format!("self.{name}"),
            NodeOp::Convert { to, .. } => {
                let value = self.input(&node, *value_inputs(&node).first()?)?;
                match rust_type(to) {
                    Some(ty) => format!("(({value}) as {ty})"),
                    None => value,
                }
            }
            NodeOp::Math(op) => {
                let mut args = Vec::new();
                for index in value_inputs(&node) {
                    args.push(self.input(&node, index)?);
                }
                match math_expr(op.func, &op.ty, &args) {
                    Some(expression) => expression,
                    None => {
                        self.error(
                            &node,
                            format!("the Rust backend has no `{:?}` on `{}` yet", op.func, op.ty),
                        );
                        return None;
                    }
                }
            }
            NodeOp::CallNative { name, .. } => {
                let name = name.clone();
                self.native_call(id, &node, &name)?
            }
            other => {
                self.error(
                    &node,
                    format!("the Rust backend does not handle `{other:?}` yet"),
                );
                return None;
            }
        };
        let _ = writeln!(self.statements, "        let n{id} = {expression};");
        self.bound.insert(id);
        Some(format!("n{id}"))
    }

    fn native_call(&mut self, _id: NodeId, node: &TypedNode, name: &str) -> Option<String> {
        let Some(def) = self.natives.get(name) else {
            self.error(
                node,
                format!("the Rust backend has no engine function `{name}` yet"),
            );
            return None;
        };
        let (entity, args, template) = (def.entity, def.args, def.template);
        let pins = value_inputs(node);
        let mut pin = 0;
        let entity_expression = if entity {
            let target = self.input(node, *pins.get(pin)?)?;
            pin += 1;
            // 0 is the pin default and means "the entity I am on", as `target` does.
            if target.trim() == "Entity::NONE" || target.trim() == "0" {
                "ctx.transform()".to_owned()
            } else {
                format!("ctx.transform_of({target}).unwrap_or_default()")
            }
        } else {
            String::new()
        };
        let mut values = Vec::new();
        for _ in 0..args {
            values.push(self.input(node, *pins.get(pin)?)?);
            pin += 1;
        }
        let mut out = template.replace("{e}", &entity_expression);
        for (index, value) in values.iter().enumerate() {
            out = out.replace(&format!("{{{index}}}"), value);
        }
        Some(out)
    }
}

/// A `MathFn` as a Rust expression over already-emitted arguments.
fn math_expr(func: MathFn, ty: &TypeDesc, args: &[String]) -> Option<String> {
    let binary =
        |op: &str| (args.len() == 2).then(|| format!("(({}) {op} ({}))", args[0], args[1]));
    let method = |name: &str| (args.len() == 1).then(|| format!("({}).{name}()", args[0]));
    let method2 =
        |name: &str| (args.len() == 2).then(|| format!("({}).{name}({})", args[0], args[1]));
    match func {
        MathFn::Add => binary("+"),
        MathFn::Subtract => binary("-"),
        MathFn::Multiply => binary("*"),
        MathFn::Divide => binary("/"),
        MathFn::Sin => method("sin"),
        MathFn::Cos => method("cos"),
        MathFn::Sqrt => method("sqrt"),
        MathFn::ToRadians => method("to_radians"),
        MathFn::ToDegrees => method("to_degrees"),
        MathFn::Normalize => method("normalize"),
        MathFn::Length => method("length"),
        MathFn::Dot => method2("dot"),
        MathFn::Cross => method2("cross"),
        MathFn::Distance => method2("distance"),
        MathFn::RotationY => {
            (args.len() == 1).then(|| format!("Quat::from_rotation_y({})", args[0]))
        }
        MathFn::RotationX => {
            (args.len() == 1).then(|| format!("Quat::from_rotation_x({})", args[0]))
        }
        MathFn::RotationZ => {
            (args.len() == 1).then(|| format!("Quat::from_rotation_z({})", args[0]))
        }
        MathFn::Make if matches!(ty, TypeDesc::Vec3) && args.len() == 3 => {
            Some(format!("Vec3::new({}, {}, {})", args[0], args[1], args[2]))
        }
        MathFn::Break if matches!(ty, TypeDesc::Vec3) => None,
        _ => None,
    }
}

/// The Rust type a graph type is written as.
fn rust_type(ty: &TypeDesc) -> Option<&'static str> {
    Some(match ty {
        TypeDesc::Bool => "bool",
        TypeDesc::I32 => "i32",
        TypeDesc::I64 => "i64",
        TypeDesc::U32 => "u32",
        TypeDesc::U64 => "u64",
        TypeDesc::F32 => "f32",
        TypeDesc::F64 => "f64",
        TypeDesc::Vec2 => "Vec2",
        TypeDesc::Vec3 => "Vec3",
        TypeDesc::Vec4 => "Vec4",
        TypeDesc::Quat => "Quat",
        TypeDesc::Color => "Color",
        TypeDesc::Entity => "Entity",
        TypeDesc::String => "String",
        _ => return None,
    })
}

fn rust_type_of_property(ty: ackee_reflect::PropertyType) -> Option<&'static str> {
    use ackee_reflect::PropertyType as P;
    Some(match ty {
        P::Bool => "bool",
        P::I32 => "i32",
        P::I64 => "i64",
        P::U32 => "u32",
        P::U64 => "u64",
        P::F32 => "f32",
        P::F64 => "f64",
        _ => return None,
    })
}

/// A constant as a Rust literal.
fn literal(value: &PropertyValue) -> Option<String> {
    Some(match value {
        PropertyValue::Bool(v) => v.to_string(),
        PropertyValue::I32(v) => format!("{v}i32"),
        PropertyValue::I64(v) => format!("{v}i64"),
        PropertyValue::U32(v) => format!("{v}u32"),
        PropertyValue::U64(v) => format!("{v}u64"),
        PropertyValue::F32(v) => format!("{v:?}f32"),
        PropertyValue::F64(v) => format!("{v:?}f64"),
        PropertyValue::Vec2([x, y]) => format!("Vec2::new({x:?}, {y:?})"),
        PropertyValue::Vec3([x, y, z]) => format!("Vec3::new({x:?}, {y:?}, {z:?})"),
        PropertyValue::Vec4([x, y, z, w]) => format!("Vec4::new({x:?}, {y:?}, {z:?}, {w:?})"),
        PropertyValue::Quat([x, y, z, w]) => {
            format!("Quat::from_xyzw({x:?}, {y:?}, {z:?}, {w:?})")
        }
        PropertyValue::String(v) => format!("{v:?}.to_owned()"),
        PropertyValue::Entity(0) => "Entity::NONE".to_owned(),
        _ => return None,
    })
}
