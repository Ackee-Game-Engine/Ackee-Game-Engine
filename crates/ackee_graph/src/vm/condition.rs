//! Expressions over a paused graph's pins and variables (Phase 38d): a breakpoint's
//! condition and the debugger's watches.
//!
//! An expression is written like a graph's maths and computed by the VM's own operations, so
//! `Index == 3` or `health / 2.0 < max_health * 0.25` answer what the equivalent nodes would:
//! integer division truncates, `f32` stays `f32`. A number with a point is an `f32`, one
//! without an `i32`; an integer meets a float as that float type, and integers of two kinds
//! meet as `i64`. Names:
//!
//! - `name`: the graph variable `name`, or else the value output `name` of the one node in
//!   the function or event graph that has one (write `#7.name` when several do);
//! - `#7.Index`: the output `Index` of node 7;
//! - `true`, `false`, numbers and `"text"`.
//!
//! Operators, loosest first: `||`; `&&`; `==` `!=` `<` `<=` `>` `>=`; `+` `-`; `*` `/` `%`;
//! unary `-` and `!`; and parentheses.

use super::Value;
use super::math;
use crate::asset::NodeId;
use crate::registry::MathFn;

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    text: String,
    expr: Expr,
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Literal(Value),
    Name(String),
    Pin(NodeId, String),
    Unary(MathFn, Box<Expr>),
    Binary(MathFn, Box<Expr>, Box<Expr>),
    /// `&&` and `||`, which skip their right side once the left decides.
    Logic(bool, Box<Expr>, Box<Expr>),
}

/// Where an expression's names come from.
pub trait Scope {
    /// A variable, or a node's output by pin name alone.
    fn name(&self, name: &str) -> Result<Value, String>;
    /// A node's output.
    fn pin(&self, node: NodeId, pin: &str) -> Result<Value, String>;
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(String),
    Text(String),
    Name(String),
    Pin(u32, String),
    Op(&'static str),
}

const OPERATORS: [&str; 17] = [
    "==", "!=", "<=", ">=", "&&", "||", "<", ">", "+", "-", "*", "/", "%", "!", "(", ")", ",",
];

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let word = |i: &mut usize| {
        let start = *i;
        while *i < chars.len() && (chars[*i].is_alphanumeric() || chars[*i] == '_') {
            *i += 1;
        }
        chars[start..*i].iter().collect::<String>()
    };
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            out.push(Token::Number(chars[start..i].iter().collect()));
        } else if c == '"' {
            let start = i + 1;
            i = start;
            while i < chars.len() && chars[i] != '"' {
                i += 1;
            }
            if i == chars.len() {
                return Err("a text has no closing `\"`".into());
            }
            out.push(Token::Text(chars[start..i].iter().collect()));
            i += 1;
        } else if c == '#' {
            i += 1;
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let id: u32 = chars[start..i]
                .iter()
                .collect::<String>()
                .parse()
                .map_err(|_| "`#` is followed by a node's number: `#7.Index`".to_owned())?;
            if chars.get(i) != Some(&'.') {
                return Err(format!("name a pin of node {id}: `#{id}.Value`"));
            }
            i += 1;
            let pin = word(&mut i);
            if pin.is_empty() {
                return Err(format!("name a pin of node {id}: `#{id}.Value`"));
            }
            out.push(Token::Pin(id, pin));
        } else if c.is_alphabetic() || c == '_' {
            out.push(Token::Name(word(&mut i)));
        } else {
            let rest: String = chars[i..].iter().take(2).collect();
            let op = OPERATORS
                .iter()
                .find(|op| rest.starts_with(**op))
                .ok_or_else(|| format!("`{c}` means nothing in a condition"))?;
            i += op.chars().count();
            out.push(Token::Op(op));
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek_op(&self) -> Option<&'static str> {
        match self.tokens.get(self.at) {
            Some(Token::Op(op)) => Some(op),
            _ => None,
        }
    }

    fn eat(&mut self, op: &str) -> bool {
        if self.peek_op() == Some(op) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn binary(
        &mut self,
        ops: &[(&str, MathFn)],
        next: fn(&mut Self) -> Result<Expr, String>,
    ) -> Result<Expr, String> {
        let mut left = next(self)?;
        'more: loop {
            for (op, func) in ops {
                if self.eat(op) {
                    let right = next(self)?;
                    left = Expr::Binary(*func, Box::new(left), Box::new(right));
                    continue 'more;
                }
            }
            return Ok(left);
        }
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat("||") {
            left = Expr::Logic(false, Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.compare()?;
        while self.eat("&&") {
            left = Expr::Logic(true, Box::new(left), Box::new(self.compare()?));
        }
        Ok(left)
    }

    fn compare(&mut self) -> Result<Expr, String> {
        self.binary(
            &[
                ("==", MathFn::Equal),
                ("!=", MathFn::NotEqual),
                ("<=", MathFn::LessEqual),
                (">=", MathFn::GreaterEqual),
                ("<", MathFn::Less),
                (">", MathFn::Greater),
            ],
            Self::sum,
        )
    }

    fn sum(&mut self) -> Result<Expr, String> {
        self.binary(
            &[("+", MathFn::Add), ("-", MathFn::Subtract)],
            Self::product,
        )
    }

    fn product(&mut self) -> Result<Expr, String> {
        self.binary(
            &[
                ("*", MathFn::Multiply),
                ("/", MathFn::Divide),
                ("%", MathFn::Modulo),
            ],
            Self::unary,
        )
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat("-") {
            return Ok(Expr::Unary(MathFn::Negate, Box::new(self.unary()?)));
        }
        if self.eat("!") {
            return Ok(Expr::Unary(MathFn::Not, Box::new(self.unary()?)));
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Expr, String> {
        if self.eat("(") {
            let inner = self.or()?;
            if !self.eat(")") {
                return Err("a `(` has no closing `)`".into());
            }
            return Ok(inner);
        }
        let token = self
            .tokens
            .get(self.at)
            .cloned()
            .ok_or("the condition ends too soon")?;
        self.at += 1;
        Ok(match token {
            Token::Number(text) if text.contains('.') => Expr::Literal(Value::F32(
                text.parse()
                    .map_err(|_| format!("`{text}` is not a number"))?,
            )),
            Token::Number(text) => {
                Expr::Literal(Value::I32(text.parse().map_err(|_| {
                    format!("`{text}` is not a whole number an i32 holds")
                })?))
            }
            Token::Text(text) => Expr::Literal(Value::String(text.into())),
            Token::Name(name) if name == "true" => Expr::Literal(Value::Bool(true)),
            Token::Name(name) if name == "false" => Expr::Literal(Value::Bool(false)),
            Token::Name(name) => Expr::Name(name),
            Token::Pin(node, pin) => Expr::Pin(NodeId(node), pin),
            Token::Op(op) => return Err(format!("`{op}` where a value should be")),
        })
    }
}

impl Condition {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut parser = Parser {
            tokens: tokens(text)?,
            at: 0,
        };
        if parser.tokens.is_empty() {
            return Err("the condition is empty".into());
        }
        let expr = parser.or()?;
        if let Some(extra) = parser.tokens.get(parser.at) {
            return Err(format!("unexpected {extra:?} after the condition"));
        }
        Ok(Self {
            text: text.trim().to_owned(),
            expr,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The expression's value.
    pub fn value(&self, scope: &dyn Scope) -> Result<Value, String> {
        eval(&self.expr, scope)
    }

    /// Whether the condition holds; it must be a `bool`.
    pub fn holds(&self, scope: &dyn Scope) -> Result<bool, String> {
        match self.value(scope)? {
            Value::Bool(b) => Ok(b),
            other => Err(format!(
                "the condition is a {}, not a bool",
                other.kind_name()
            )),
        }
    }
}

/// Two numbers of different kinds as one kind: an integer meets a float as that float, and
/// integers of two kinds meet as `i64`.
fn unify(a: Value, b: Value) -> (Value, Value) {
    fn int(v: &Value) -> Option<i64> {
        match v {
            Value::I32(x) => Some(i64::from(*x)),
            Value::I64(x) => Some(*x),
            Value::U32(x) => Some(i64::from(*x)),
            Value::U64(x) => i64::try_from(*x).ok(),
            _ => None,
        }
    }
    if std::mem::discriminant(&a) == std::mem::discriminant(&b) {
        return (a, b);
    }
    match (&a, &b, int(&a), int(&b)) {
        (Value::F32(_), _, _, Some(y)) => (a, Value::F32(y as f32)),
        (_, Value::F32(_), Some(x), _) => (Value::F32(x as f32), b),
        (Value::F64(_), _, _, Some(y)) => (a, Value::F64(y as f64)),
        (_, Value::F64(_), Some(x), _) => (Value::F64(x as f64), b),
        (Value::F64(_), Value::F32(y), _, _) => (a, Value::F64(f64::from(*y))),
        (Value::F32(x), Value::F64(_), _, _) => (Value::F64(f64::from(*x)), b),
        (_, _, Some(x), Some(y)) => (Value::I64(x), Value::I64(y)),
        _ => (a, b),
    }
}

fn eval(expr: &Expr, scope: &dyn Scope) -> Result<Value, String> {
    match expr {
        Expr::Literal(value) => Ok(value.clone()),
        Expr::Name(name) => scope.name(name),
        Expr::Pin(node, pin) => scope.pin(*node, pin),
        Expr::Unary(func, inner) => {
            let value = eval(inner, scope)?;
            math::math(*func, ackee_reflect::PropertyType::Bool, &[value])
        }
        Expr::Binary(func, left, right) => {
            let (a, b) = unify(eval(left, scope)?, eval(right, scope)?);
            math::math(*func, ackee_reflect::PropertyType::Bool, &[a, b])
        }
        Expr::Logic(and, left, right) => {
            let side = |e: &Expr| match eval(e, scope)? {
                Value::Bool(b) => Ok(b),
                other => Err(format!(
                    "`{}` takes bools, not a {}",
                    if *and { "&&" } else { "||" },
                    other.kind_name()
                )),
            };
            let first = side(left)?;
            Ok(Value::Bool(if *and {
                first && side(right)?
            } else {
                first || side(right)?
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl Scope for Fixed {
        fn name(&self, name: &str) -> Result<Value, String> {
            match name {
                "Index" => Ok(Value::I32(3)),
                "health" => Ok(Value::F32(40.0)),
                "alive" => Ok(Value::Bool(true)),
                _ => Err(format!("no `{name}`")),
            }
        }

        fn pin(&self, node: NodeId, pin: &str) -> Result<Value, String> {
            if node == NodeId(7) && pin == "Value" {
                Ok(Value::I32(10))
            } else {
                Err("no such pin".into())
            }
        }
    }

    fn eval(text: &str) -> Result<Value, String> {
        Condition::parse(text)?.value(&Fixed)
    }

    #[test]
    fn conditions_compute_like_the_graphs_maths() {
        assert_eq!(eval("Index == 3"), Ok(Value::Bool(true)));
        assert_eq!(eval("Index + 1 * 2"), Ok(Value::I32(5)));
        assert_eq!(eval("(Index + 1) * 2"), Ok(Value::I32(8)));
        assert_eq!(
            eval("7 / 2"),
            Ok(Value::I32(3)),
            "integers divide as integers"
        );
        assert_eq!(eval("health / 2 < 25.0"), Ok(Value::Bool(true)));
        assert_eq!(eval("#7.Value % 4"), Ok(Value::I32(2)));
        assert_eq!(eval("!alive || -Index < 0"), Ok(Value::Bool(true)));
        assert_eq!(eval("\"a\" == \"a\""), Ok(Value::Bool(true)));
        // `&&` stops at a false left side: the unknown name on the right is never read.
        assert_eq!(eval("false && missing"), Ok(Value::Bool(false)));
    }

    #[test]
    fn bad_conditions_say_why() {
        assert!(eval("Index ==").unwrap_err().contains("ends too soon"));
        assert!(eval("(Index").unwrap_err().contains("closing"));
        assert!(eval("missing > 1").unwrap_err().contains("missing"));
        assert!(eval("#7").unwrap_err().contains("pin"));
        assert!(eval("Index $ 2").unwrap_err().contains("means nothing"));
        assert!(
            Condition::parse("Index + 1")
                .unwrap()
                .holds(&Fixed)
                .unwrap_err()
                .contains("not a bool")
        );
    }
}
