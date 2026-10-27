//! Custom WGSL nodes: validated by naga, held to the surface interface, and run on the CPU.
//!
//! A custom node is a function body over its own inputs. It is compiled alone -- the function
//! and nothing else, in a module with no bindings -- and refused unless that module is exactly
//! the one function: so it can read its inputs and nothing else, whatever its text says (a
//! closing brace and a binding after it make a second declaration, which is refused).
//!
//! The CPU evaluator runs the same naga IR the GPU is given: an interpreter for the
//! expressions and statements a node's body is made of (arithmetic, comparisons, the maths
//! built-ins, locals, `if`, loops with a bound, `return`). A body that reaches past that is
//! still built for the GPU; the evaluator reports what it cannot run.

use std::collections::HashMap;

use naga::{
    BinaryOperator, Block, Expression, Handle, Literal, MathFunction, Module, ScalarKind,
    Statement, TypeInner, UnaryOperator,
};

use crate::eval::Value;
use crate::program::CustomFunction;
use crate::wgsl::type_name;

/// The function a custom node compiles to, alone.
fn source(function: &CustomFunction) -> String {
    let params: Vec<String> = function
        .inputs
        .iter()
        .map(|(name, width)| format!("{name}: {}", type_name(*width)))
        .collect();
    format!(
        "fn gm_custom({}) -> {} {{\n{}\n}}\n",
        params.join(", "),
        type_name(function.output),
        function.code
    )
}

fn parse(function: &CustomFunction) -> Result<Module, String> {
    let text = source(function);
    let module = naga::front::wgsl::parse_str(&text).map_err(|e| e.emit_to_string(&text))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(&text))?;
    if !module.global_variables.is_empty()
        || !module.entry_points.is_empty()
        || !module.overrides.is_empty()
        || module.functions.len() != 1
    {
        return Err(
            "a custom node is one function body over its inputs: it declares nothing else and \
             reads no bindings"
                .into(),
        );
    }
    Ok(module)
}

/// Checks a custom node's body compiles and stays within its inputs.
pub fn validate(function: &CustomFunction) -> Result<(), String> {
    parse(function).map(drop)
}

/// The kinds of value the interpreter keeps, as bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    F,
    I,
    U,
    B,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Val {
    Data {
        kind: Kind,
        n: u8,
        bits: [u32; 4],
    },
    /// A pointer to a local, or to one component of it.
    Pointer(Handle<naga::LocalVariable>, Option<u8>),
}

impl Val {
    fn float(v: [f32; 4], n: u8) -> Self {
        Self::Data {
            kind: Kind::F,
            n,
            bits: v.map(f32::to_bits),
        }
    }

    fn data(&self) -> Result<(Kind, u8, [u32; 4]), String> {
        match *self {
            Self::Data { kind, n, bits } => Ok((kind, n, bits)),
            Self::Pointer(..) => Err("a pointer where a value was expected".into()),
        }
    }
}

fn scalar_kind(kind: ScalarKind) -> Result<Kind, String> {
    Ok(match kind {
        ScalarKind::Float | ScalarKind::AbstractFloat => Kind::F,
        ScalarKind::Sint | ScalarKind::AbstractInt => Kind::I,
        ScalarKind::Uint => Kind::U,
        ScalarKind::Bool => Kind::B,
    })
}

fn type_shape(module: &Module, ty: Handle<naga::Type>) -> Result<(Kind, u8), String> {
    match module.types[ty].inner {
        TypeInner::Scalar(s) => Ok((scalar_kind(s.kind)?, 1)),
        TypeInner::Vector { size, scalar } => Ok((scalar_kind(scalar.kind)?, size as u8)),
        _ => Err("only scalars and vectors are evaluated on the CPU".into()),
    }
}

struct Interpreter<'m> {
    module: &'m Module,
    function: &'m naga::Function,
    args: &'m [Value],
    cache: HashMap<Handle<Expression>, Val>,
    locals: HashMap<Handle<naga::LocalVariable>, Val>,
    steps: u32,
}

enum Flow {
    Next,
    Break,
    Continue,
    Return(Val),
}

/// The most statements a body runs on the CPU before it is taken to loop for ever.
const MAX_STEPS: u32 = 1 << 20;

impl Interpreter<'_> {
    fn expr(&mut self, h: Handle<Expression>) -> Result<Val, String> {
        if let Some(v) = self.cache.get(&h) {
            return Ok(*v);
        }
        let v = self.compute(h)?;
        self.cache.insert(h, v);
        Ok(v)
    }

    fn compute(&mut self, h: Handle<Expression>) -> Result<Val, String> {
        let e = &self.function.expressions[h];
        Ok(match *e {
            Expression::Literal(l) => match l {
                Literal::F32(x) => Val::float([x, 0.0, 0.0, 0.0], 1),
                Literal::F64(x) | Literal::AbstractFloat(x) => {
                    Val::float([x as f32, 0.0, 0.0, 0.0], 1)
                }
                Literal::I32(x) => Val::Data {
                    kind: Kind::I,
                    n: 1,
                    bits: [x as u32, 0, 0, 0],
                },
                Literal::AbstractInt(x) | Literal::I64(x) => Val::Data {
                    kind: Kind::I,
                    n: 1,
                    bits: [x as i32 as u32, 0, 0, 0],
                },
                Literal::U32(x) => Val::Data {
                    kind: Kind::U,
                    n: 1,
                    bits: [x, 0, 0, 0],
                },
                Literal::Bool(b) => Val::Data {
                    kind: Kind::B,
                    n: 1,
                    bits: [u32::from(b), 0, 0, 0],
                },
                _ => return Err("an unsupported literal".into()),
            },
            Expression::Constant(c) => {
                let init = self.module.constants[c].init;
                return const_value(self.module, init);
            }
            Expression::ZeroValue(ty) => {
                let (kind, n) = type_shape(self.module, ty)?;
                Val::Data {
                    kind,
                    n,
                    bits: [0; 4],
                }
            }
            Expression::FunctionArgument(i) => {
                let a = self.args[i as usize];
                Val::float(a.v, a.width)
            }
            Expression::LocalVariable(l) => Val::Pointer(l, None),
            Expression::Load { pointer } => {
                let p = self.expr(pointer)?;
                self.load(p)?
            }
            Expression::Compose { ty, ref components } => {
                let (kind, n) = type_shape(self.module, ty)?;
                let mut bits = [0u32; 4];
                let mut at = 0usize;
                for c in components.clone() {
                    let (_, cn, cb) = self.expr(c)?.data()?;
                    for b in cb.iter().take(cn as usize) {
                        if at < 4 {
                            bits[at] = *b;
                            at += 1;
                        }
                    }
                }
                Val::Data { kind, n, bits }
            }
            Expression::Splat { size, value } => {
                let (kind, _, b) = self.expr(value)?.data()?;
                Val::Data {
                    kind,
                    n: size as u8,
                    bits: [b[0]; 4],
                }
            }
            Expression::Swizzle {
                size,
                vector,
                pattern,
            } => {
                let (kind, _, b) = self.expr(vector)?.data()?;
                let mut bits = [0u32; 4];
                for (i, c) in pattern.iter().enumerate().take(size as usize) {
                    bits[i] = b[*c as usize];
                }
                Val::Data {
                    kind,
                    n: size as u8,
                    bits,
                }
            }
            Expression::AccessIndex { base, index } => match self.expr(base)? {
                Val::Pointer(l, None) => Val::Pointer(l, Some(index as u8)),
                v => {
                    let (kind, _, b) = v.data()?;
                    Val::Data {
                        kind,
                        n: 1,
                        bits: [b[index as usize], 0, 0, 0],
                    }
                }
            },
            Expression::Access { base, index } => {
                let (_, _, i) = self.expr(index)?.data()?;
                let i = (i[0] as usize).min(3);
                match self.expr(base)? {
                    Val::Pointer(l, None) => Val::Pointer(l, Some(i as u8)),
                    v => {
                        let (kind, _, b) = v.data()?;
                        Val::Data {
                            kind,
                            n: 1,
                            bits: [b[i], 0, 0, 0],
                        }
                    }
                }
            }
            Expression::Unary { op, expr } => {
                let (kind, n, b) = self.expr(expr)?.data()?;
                let mut bits = b;
                for x in bits.iter_mut().take(n as usize) {
                    *x = match (op, kind) {
                        (UnaryOperator::Negate, Kind::F) => (-f32::from_bits(*x)).to_bits(),
                        (UnaryOperator::Negate, _) => (*x as i32).wrapping_neg() as u32,
                        (UnaryOperator::LogicalNot, _) => u32::from(*x == 0),
                        (UnaryOperator::BitwiseNot, _) => !*x,
                    };
                }
                Val::Data { kind, n, bits }
            }
            Expression::Binary { op, left, right } => {
                let l = self.expr(left)?.data()?;
                let r = self.expr(right)?.data()?;
                binary(op, l, r)?
            }
            Expression::Select {
                condition,
                accept,
                reject,
            } => {
                let (_, cn, c) = self.expr(condition)?.data()?;
                let (kind, n, a) = self.expr(accept)?.data()?;
                let (_, _, r) = self.expr(reject)?.data()?;
                let mut bits = r;
                for i in 0..n as usize {
                    let take = if cn == 1 { c[0] } else { c[i] } != 0;
                    if take {
                        bits[i] = a[i];
                    }
                }
                Val::Data { kind, n, bits }
            }
            Expression::As {
                expr,
                kind: to,
                convert,
            } => {
                let (kind, n, b) = self.expr(expr)?.data()?;
                let to = scalar_kind(to)?;
                let mut bits = b;
                for x in bits.iter_mut().take(n as usize) {
                    *x = if convert.is_none() {
                        *x
                    } else {
                        match (kind, to) {
                            (Kind::F, Kind::I) => (f32::from_bits(*x) as i32) as u32,
                            (Kind::F, Kind::U) => f32::from_bits(*x) as u32,
                            (Kind::I, Kind::F) => (*x as i32 as f32).to_bits(),
                            (Kind::U, Kind::F) => (*x as f32).to_bits(),
                            (Kind::B, Kind::F) => (if *x != 0 { 1.0f32 } else { 0.0 }).to_bits(),
                            (_, Kind::B) => u32::from(*x != 0),
                            _ => *x,
                        }
                    };
                }
                Val::Data { kind: to, n, bits }
            }
            Expression::Math {
                fun,
                arg,
                arg1,
                arg2,
                ..
            } => {
                let a = self.expr(arg)?.data()?;
                let b = arg1
                    .map(|h| self.expr(h))
                    .transpose()?
                    .map(|v| v.data())
                    .transpose()?;
                let c = arg2
                    .map(|h| self.expr(h))
                    .transpose()?
                    .map(|v| v.data())
                    .transpose()?;
                math(fun, a, b, c)?
            }
            Expression::Relational { fun, argument } => {
                let (_, n, b) = self.expr(argument)?.data()?;
                let set = b.iter().take(n as usize).filter(|x| **x != 0).count();
                let r = match fun {
                    naga::RelationalFunction::All => set == n as usize,
                    naga::RelationalFunction::Any => set > 0,
                    _ => return Err("an unsupported relational function".into()),
                };
                Val::Data {
                    kind: Kind::B,
                    n: 1,
                    bits: [u32::from(r), 0, 0, 0],
                }
            }
            _ => return Err(format!("the CPU evaluator does not run {e:?}")),
        })
    }

    fn load(&self, p: Val) -> Result<Val, String> {
        match p {
            Val::Pointer(l, None) => self
                .locals
                .get(&l)
                .copied()
                .ok_or_else(|| "a local read before it is written".to_owned()),
            Val::Pointer(l, Some(i)) => {
                let (kind, _, b) = self
                    .locals
                    .get(&l)
                    .ok_or_else(|| "a local read before it is written".to_owned())?
                    .data()?;
                Ok(Val::Data {
                    kind,
                    n: 1,
                    bits: [b[i as usize], 0, 0, 0],
                })
            }
            v => Ok(v),
        }
    }

    fn store(&mut self, p: Val, v: Val) -> Result<(), String> {
        match p {
            Val::Pointer(l, None) => {
                self.locals.insert(l, v);
                Ok(())
            }
            Val::Pointer(l, Some(i)) => {
                let (_, _, vb) = v.data()?;
                let current = self
                    .locals
                    .get(&l)
                    .copied()
                    .ok_or("a local stored into before it is set")?;
                let Val::Data { kind, n, mut bits } = current else {
                    return Err("a pointer stored into a pointer".into());
                };
                bits[i as usize] = vb[0];
                self.locals.insert(l, Val::Data { kind, n, bits });
                Ok(())
            }
            _ => Err("a store through something that is not a pointer".into()),
        }
    }

    fn block(&mut self, block: &Block) -> Result<Flow, String> {
        for statement in block.iter() {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return Err("the body runs too long on the CPU".into());
            }
            match statement {
                Statement::Emit(range) => {
                    for h in range.clone() {
                        self.cache.remove(&h);
                        let v = self.compute(h)?;
                        self.cache.insert(h, v);
                    }
                }
                Statement::Block(inner) => match self.block(inner)? {
                    Flow::Next => {}
                    other => return Ok(other),
                },
                Statement::If {
                    condition,
                    accept,
                    reject,
                } => {
                    let (_, _, c) = self.expr(*condition)?.data()?;
                    let flow = if c[0] != 0 {
                        self.block(accept)?
                    } else {
                        self.block(reject)?
                    };
                    if !matches!(flow, Flow::Next) {
                        return Ok(flow);
                    }
                }
                Statement::Loop {
                    body,
                    continuing,
                    break_if,
                } => loop {
                    self.steps += 1;
                    if self.steps > MAX_STEPS {
                        return Err("the body runs too long on the CPU".into());
                    }
                    match self.block(body)? {
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                        Flow::Next | Flow::Continue => {}
                    }
                    if let Flow::Return(v) = self.block(continuing)? {
                        return Ok(Flow::Return(v));
                    }
                    if let Some(b) = break_if {
                        let (_, _, c) = self.expr(*b)?.data()?;
                        if c[0] != 0 {
                            break;
                        }
                    }
                },
                Statement::Break => return Ok(Flow::Break),
                Statement::Continue => return Ok(Flow::Continue),
                Statement::Return { value } => {
                    let v = match value {
                        Some(h) => self.expr(*h)?,
                        None => return Err("a custom node returns a value".into()),
                    };
                    return Ok(Flow::Return(v));
                }
                Statement::Store { pointer, value } => {
                    let p = self.expr(*pointer)?;
                    let v = self.expr(*value)?;
                    self.store(p, v)?;
                }
                other => return Err(format!("the CPU evaluator does not run {other:?}")),
            }
        }
        Ok(Flow::Next)
    }
}

fn const_value(module: &Module, h: Handle<Expression>) -> Result<Val, String> {
    match module.global_expressions[h] {
        Expression::Literal(Literal::F32(x)) => Ok(Val::float([x, 0.0, 0.0, 0.0], 1)),
        Expression::Literal(Literal::I32(x)) => Ok(Val::Data {
            kind: Kind::I,
            n: 1,
            bits: [x as u32, 0, 0, 0],
        }),
        Expression::Literal(Literal::U32(x)) => Ok(Val::Data {
            kind: Kind::U,
            n: 1,
            bits: [x, 0, 0, 0],
        }),
        _ => Err("only scalar constants are evaluated on the CPU".into()),
    }
}

fn binary(
    op: BinaryOperator,
    l: (Kind, u8, [u32; 4]),
    r: (Kind, u8, [u32; 4]),
) -> Result<Val, String> {
    use BinaryOperator as B;
    let (kind, ln, lb) = l;
    let (_, rn, rb) = r;
    let n = ln.max(rn);
    let lane = |b: &[u32; 4], width: u8, i: usize| if width == 1 { b[0] } else { b[i] };
    let comparison = matches!(
        op,
        B::Equal | B::NotEqual | B::Less | B::LessEqual | B::Greater | B::GreaterEqual
    );
    let mut bits = [0u32; 4];
    for (i, out) in bits.iter_mut().enumerate().take(n as usize) {
        let (x, y) = (lane(&lb, ln, i), lane(&rb, rn, i));
        *out = match kind {
            Kind::F => {
                let (a, b) = (f32::from_bits(x), f32::from_bits(y));
                match op {
                    B::Add => (a + b).to_bits(),
                    B::Subtract => (a - b).to_bits(),
                    B::Multiply => (a * b).to_bits(),
                    B::Divide => (a / b).to_bits(),
                    B::Modulo => (a - b * (a / b).trunc()).to_bits(),
                    B::Equal => u32::from(a == b),
                    B::NotEqual => u32::from(a != b),
                    B::Less => u32::from(a < b),
                    B::LessEqual => u32::from(a <= b),
                    B::Greater => u32::from(a > b),
                    B::GreaterEqual => u32::from(a >= b),
                    _ => return Err(format!("{op:?} on floats")),
                }
            }
            Kind::I => {
                let (a, b) = (x as i32, y as i32);
                (match op {
                    B::Add => a.wrapping_add(b),
                    B::Subtract => a.wrapping_sub(b),
                    B::Multiply => a.wrapping_mul(b),
                    B::Divide => a.checked_div(b).unwrap_or(a),
                    B::Modulo => a.checked_rem(b).unwrap_or(0),
                    B::Equal => i32::from(a == b),
                    B::NotEqual => i32::from(a != b),
                    B::Less => i32::from(a < b),
                    B::LessEqual => i32::from(a <= b),
                    B::Greater => i32::from(a > b),
                    B::GreaterEqual => i32::from(a >= b),
                    B::And => a & b,
                    B::InclusiveOr => a | b,
                    B::ExclusiveOr => a ^ b,
                    B::ShiftLeft => a.wrapping_shl(y),
                    B::ShiftRight => a.wrapping_shr(y),
                    _ => return Err(format!("{op:?} on integers")),
                }) as u32
            }
            Kind::U | Kind::B => match op {
                B::Add => x.wrapping_add(y),
                B::Subtract => x.wrapping_sub(y),
                B::Multiply => x.wrapping_mul(y),
                B::Divide => x.checked_div(y).unwrap_or(x),
                B::Modulo => x.checked_rem(y).unwrap_or(0),
                B::Equal => u32::from(x == y),
                B::NotEqual => u32::from(x != y),
                B::Less => u32::from(x < y),
                B::LessEqual => u32::from(x <= y),
                B::Greater => u32::from(x > y),
                B::GreaterEqual => u32::from(x >= y),
                B::And | B::LogicalAnd => x & y,
                B::InclusiveOr | B::LogicalOr => x | y,
                B::ExclusiveOr => x ^ y,
                B::ShiftLeft => x.wrapping_shl(y),
                B::ShiftRight => x.wrapping_shr(y),
            },
        };
    }
    Ok(Val::Data {
        kind: if comparison { Kind::B } else { kind },
        n,
        bits,
    })
}

fn math(
    fun: MathFunction,
    a: (Kind, u8, [u32; 4]),
    b: Option<(Kind, u8, [u32; 4])>,
    c: Option<(Kind, u8, [u32; 4])>,
) -> Result<Val, String> {
    use MathFunction as M;
    let (kind, n, ab) = a;
    if kind != Kind::F && !matches!(fun, M::Abs | M::Min | M::Max | M::Clamp) {
        return Err(format!("{fun:?} on integers"));
    }
    let f = |bits: &[u32; 4], width: u8, i: usize| {
        f32::from_bits(if width == 1 { bits[0] } else { bits[i] })
    };
    let x = |i| f(&ab, n, i);
    let y = |i| b.map_or(0.0, |(_, bn, bb)| f(&bb, bn, i));
    let z = |i| c.map_or(0.0, |(_, cn, cb)| f(&cb, cn, i));
    let lanes = |g: &dyn Fn(usize) -> f32| {
        let mut v = [0.0f32; 4];
        for (i, o) in v.iter_mut().enumerate().take(n as usize) {
            *o = g(i);
        }
        Val::float(v, n)
    };
    let dot = |p: &dyn Fn(usize) -> f32, q: &dyn Fn(usize) -> f32| {
        (0..n as usize).map(|i| p(i) * q(i)).sum::<f32>()
    };
    if kind != Kind::F {
        // Integer abs, min, max, clamp.
        let (_, bn, bb) = b.unwrap_or((kind, 1, [0; 4]));
        let (_, cn, cb) = c.unwrap_or((kind, 1, [0; 4]));
        let lane = |bits: &[u32; 4], w: u8, i: usize| if w == 1 { bits[0] } else { bits[i] };
        let mut bits = [0u32; 4];
        for (i, o) in bits.iter_mut().enumerate().take(n as usize) {
            let (p, q, r) = (lane(&ab, n, i), lane(&bb, bn, i), lane(&cb, cn, i));
            *o = match (kind, fun) {
                (Kind::I, M::Abs) => (p as i32).wrapping_abs() as u32,
                (Kind::I, M::Min) => (p as i32).min(q as i32) as u32,
                (Kind::I, M::Max) => (p as i32).max(q as i32) as u32,
                (Kind::I, _) => (p as i32).max(q as i32).min(r as i32) as u32,
                (_, M::Abs) => p,
                (_, M::Min) => p.min(q),
                (_, M::Max) => p.max(q),
                _ => p.max(q).min(r),
            };
        }
        return Ok(Val::Data { kind, n, bits });
    }
    Ok(match fun {
        M::Abs => lanes(&|i| x(i).abs()),
        M::Min => lanes(&|i| x(i).min(y(i))),
        M::Max => lanes(&|i| x(i).max(y(i))),
        M::Clamp => lanes(&|i| x(i).max(y(i)).min(z(i))),
        M::Saturate => lanes(&|i| x(i).clamp(0.0, 1.0)),
        M::Sin => lanes(&|i| x(i).sin()),
        M::Cos => lanes(&|i| x(i).cos()),
        M::Tan => lanes(&|i| x(i).tan()),
        M::Asin => lanes(&|i| x(i).asin()),
        M::Acos => lanes(&|i| x(i).acos()),
        M::Atan => lanes(&|i| x(i).atan()),
        M::Atan2 => lanes(&|i| x(i).atan2(y(i))),
        M::Floor => lanes(&|i| x(i).floor()),
        M::Ceil => lanes(&|i| x(i).ceil()),
        M::Round => lanes(&|i| x(i).round_ties_even()),
        M::Trunc => lanes(&|i| x(i).trunc()),
        M::Fract => lanes(&|i| x(i) - x(i).floor()),
        M::Exp => lanes(&|i| x(i).exp()),
        M::Exp2 => lanes(&|i| x(i).exp2()),
        M::Log => lanes(&|i| x(i).ln()),
        M::Log2 => lanes(&|i| x(i).log2()),
        M::Pow => lanes(&|i| x(i).powf(y(i))),
        M::Sqrt => lanes(&|i| x(i).sqrt()),
        M::InverseSqrt => lanes(&|i| 1.0 / x(i).sqrt()),
        M::Sign => lanes(&|i| {
            let v = x(i);
            if v > 0.0 {
                1.0
            } else if v < 0.0 {
                -1.0
            } else {
                0.0
            }
        }),
        M::Step => lanes(&|i| if y(i) >= x(i) { 1.0 } else { 0.0 }),
        M::Mix => lanes(&|i| x(i) + (y(i) - x(i)) * z(i)),
        M::SmoothStep => lanes(&|i| {
            let t = ((z(i) - x(i)) / (y(i) - x(i))).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }),
        M::Fma => lanes(&|i| x(i).mul_add(y(i), z(i))),
        M::Dot => Val::float([dot(&x, &y), 0.0, 0.0, 0.0], 1),
        M::Length => Val::float([dot(&x, &x).sqrt(), 0.0, 0.0, 0.0], 1),
        M::Distance => {
            let d = |i| x(i) - y(i);
            Val::float([dot(&d, &d).sqrt(), 0.0, 0.0, 0.0], 1)
        }
        M::Normalize => {
            let l = dot(&x, &x).sqrt();
            lanes(&|i| x(i) / l)
        }
        M::Cross => Val::float(
            [
                x(1) * y(2) - x(2) * y(1),
                x(2) * y(0) - x(0) * y(2),
                x(0) * y(1) - x(1) * y(0),
                0.0,
            ],
            3,
        ),
        M::Reflect => {
            let d = dot(&x, &y);
            lanes(&|i| x(i) - 2.0 * d * y(i))
        }
        M::Radians => lanes(&|i| x(i).to_radians()),
        M::Degrees => lanes(&|i| x(i).to_degrees()),
        other => return Err(format!("the CPU evaluator does not run {other:?}")),
    })
}

/// A custom node's value for its arguments, on the CPU.
pub fn evaluate(function: &CustomFunction, args: &[Value]) -> Result<Value, String> {
    let module = parse(function)?;
    let (_, body) = module.functions.iter().next().ok_or("no function")?;
    let mut interpreter = Interpreter {
        module: &module,
        function: body,
        args,
        cache: HashMap::new(),
        locals: HashMap::new(),
        steps: 0,
    };
    // Locals with an initializer hold it from the start.
    for (handle, local) in body.local_variables.iter() {
        let v = match local.init {
            Some(init) => interpreter.expr(init)?,
            // A `var` with no initializer is zero.
            None => {
                let (kind, n) = type_shape(&module, local.ty)?;
                Val::Data {
                    kind,
                    n,
                    bits: [0; 4],
                }
            }
        };
        interpreter.locals.insert(handle, v);
    }
    match interpreter.block(&body.body)? {
        Flow::Return(v) => {
            let (kind, n, bits) = v.data()?;
            if kind != Kind::F {
                return Err("a custom node returns floats".into());
            }
            Ok(Value::new(bits.map(f32::from_bits), n))
        }
        _ => Err("the body ends without returning".into()),
    }
}

/// How many naga expressions and statements a custom body is: its part of the instruction
/// estimate.
pub fn size(function: &CustomFunction) -> usize {
    parse(function).map_or(0, |m| {
        m.functions.iter().map(|(_, f)| f.expressions.len()).sum()
    })
}
