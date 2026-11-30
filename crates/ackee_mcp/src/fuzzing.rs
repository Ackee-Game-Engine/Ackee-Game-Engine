//! Fuzz targets for the protocol: the decoder and a whole `tools/call`.
//!
//! Neither may panic and neither may leave the server unable to answer the next message,
//! whatever the bytes are. The targets are built the same way as `ackee_net`'s and
//! `ackee_graph`'s, so `scripts/fuzz.sh` runs all three: through cargo-fuzz where it is
//! installed (`crates/ackee_mcp/fuzz`), through [`fuzz`] otherwise
//! (`crates/ackee_mcp/tests/robustness.rs`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Map, Value, json};

use crate::desc::{Param, ParamType, ToolDesc};
use crate::jsonrpc;
use crate::testing::{DEMO_TOOLS, Harness};

/// The largest input the targets take. A message this size already holds a large scene edit.
pub const MAX_INPUT: usize = 16 * 1024;

/// What the bytes are fed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// One line through [`jsonrpc::decode`], and, when it decodes, back out through the
    /// encoder: framing, ids, `jsonrpc`, methods and parameter shapes.
    Decode,
    /// Choices for a `tools/call` against the demo table (a tool, then a value per parameter,
    /// often of the wrong type), dispatched to a server that has finished its handshake.
    /// Reaches the table's checks and the handlers far more often than text does.
    Call,
}

impl Target {
    pub const ALL: [Self; 2] = [Self::Decode, Self::Call];

    /// The target's name: its libFuzzer binary in `crates/ackee_mcp/fuzz` and its corpus
    /// directory.
    pub fn name(self) -> &'static str {
        match self {
            Self::Decode => "mcp_decode",
            Self::Call => "mcp_call",
        }
    }
}

/// How far an input got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not a message the server could read.
    Unreadable,
    /// A message, answered with a JSON-RPC error or a failed tool.
    Refused,
    /// Answered with a result.
    Handled,
}

/// Counts of outcomes over many inputs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub unreadable: u64,
    pub refused: u64,
    pub handled: u64,
}

impl Tally {
    pub fn add(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Unreadable => self.unreadable += 1,
            Outcome::Refused => self.refused += 1,
            Outcome::Handled => self.handled += 1,
        }
    }

    pub fn merge(&mut self, other: Tally) {
        self.unreadable += other.unreadable;
        self.refused += other.refused;
        self.handled += other.handled;
    }

    pub fn total(&self) -> u64 {
        self.unreadable + self.refused + self.handled
    }
}

// ----- Choices ---------------------------------------------------------------------------

/// Where random choices come from.
pub trait Source {
    fn next_u64(&mut self) -> u64;

    fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

fn pick<'a, T>(source: &mut impl Source, items: &'a [T]) -> &'a T {
    &items[source.below(items.len())]
}

/// xorshift64*: small, deterministic, good enough to pick things.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
}

impl Source for Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Choices read from fuzzer bytes, eight at a time; past the end, a generator seeded from the
/// bytes carries on, so short inputs still build whole calls.
struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
    rest: Rng,
}

impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Self {
        let seed = data.iter().fold(0x9E37_79B9_7F4A_7C15_u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01B3)
        });
        Self {
            data,
            at: 0,
            rest: Rng::new(seed),
        }
    }
}

impl Source for Bytes<'_> {
    fn next_u64(&mut self) -> u64 {
        match self.data.get(self.at..self.at + 8) {
            Some(chunk) => {
                self.at += 8;
                u64::from_le_bytes(chunk.try_into().expect("eight bytes"))
            }
            None => self.rest.next_u64(),
        }
    }
}

// ----- Running -----------------------------------------------------------------------------

/// Runs one input through a target. Panics (the fuzzers' crash) if the decoder or the server
/// misbehave.
pub fn run(target: Target, data: &[u8]) -> Outcome {
    let data = &data[..data.len().min(MAX_INPUT)];
    match target {
        Target::Decode => decode(data),
        Target::Call => {
            // Without `live` the fuzzer cannot start `demo.forever`, which by design only
            // stops when a client cancels it.
            let mut harness = Harness::with(
                Box::new(crate::testing::DemoTools::default()),
                crate::desc::Permission::DEFAULT.to_vec(),
            );
            harness.initialize();
            let call = build(&mut Bytes::new(data));
            answer(harness.request("tools/call", call))
        }
    }
}

/// A message as the line a client would have sent for it.
fn encode(message: &jsonrpc::Incoming) -> Value {
    match message {
        jsonrpc::Incoming::Request(request) => json!({
            "jsonrpc": jsonrpc::VERSION,
            "id": request.id.to_value(),
            "method": request.method,
            "params": Value::Object(request.params.clone()),
        }),
        jsonrpc::Incoming::Notification(notification) => jsonrpc::notification(
            &notification.method,
            Value::Object(notification.params.clone()),
        ),
        jsonrpc::Incoming::Response(id) => jsonrpc::response(id, Value::Null),
    }
}

/// Whether two JSON values are the same, with numbers that are not integers held only to what
/// the parser promises. `serde_json` reads such a number to its best effort unless built with
/// `float_roundtrip` (which the engine does not pay for), so one read from its own text can
/// come back a unit or two in the last place away. Everything else must match exactly.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y
                || (x.is_f64()
                    && y.is_f64()
                    && x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| {
                        (x - y).abs() <= x.abs().max(y.abs()) * 8.0 * f64::EPSILON
                    }))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, a)| b.get(key).is_some_and(|b| same(a, b)))
        }
        _ => a == b,
    }
}

/// A line through the decoder, then — when it decoded — back out through the encoder and in
/// again, which must give the same message.
fn decode(data: &[u8]) -> Outcome {
    let Ok(text) = std::str::from_utf8(data) else {
        return Outcome::Unreadable;
    };
    // One line only: the transport splits on newlines before the decoder ever sees the text.
    let line = text.lines().next().unwrap_or_default();
    match jsonrpc::decode(line) {
        Err(_) => Outcome::Unreadable,
        Ok(message) => {
            let encoded = encode(&message);
            let again = jsonrpc::decode(&encoded.to_string())
                .expect("a message the decoder produced did not decode again");
            assert!(
                same(&encoded, &encode(&again)),
                "encoding a message changed it: {message:?} came back as {again:?}"
            );
            Outcome::Handled
        }
    }
}

/// How the server answered.
fn answer(message: Value) -> Outcome {
    if message.get("error").is_some() {
        return Outcome::Unreadable;
    }
    match message.pointer("/result/isError") {
        Some(Value::Bool(true)) => Outcome::Refused,
        _ => Outcome::Handled,
    }
}

/// Builds `tools/call` parameters: a tool from the demo table and a value per parameter,
/// right about half the time.
pub fn build(source: &mut impl Source) -> Value {
    let tool: &ToolDesc = pick(source, DEMO_TOOLS);
    let mut arguments = Map::new();
    for param in tool.params {
        if !param.required && source.chance(30) {
            continue;
        }
        arguments.insert(param.name.into(), value_for(source, param.ty));
    }
    if source.chance(10) {
        arguments.insert(random_word(source), value_for(source, ParamType::Any));
    }
    let name = if source.chance(5) {
        random_word(source)
    } else {
        tool.name.to_string()
    };
    json!({ "name": name, "arguments": arguments })
}

fn value_for(source: &mut impl Source, ty: ParamType) -> Value {
    // Now and then the wrong type, which is what the table's check is there to catch.
    if source.chance(20) {
        return match source.below(6) {
            0 => Value::Null,
            1 => json!(source.next_u64() as i64),
            2 => json!(random_word(source)),
            3 => json!(source.chance(50)),
            4 => json!([random_word(source)]),
            _ => json!({ "surprise": random_word(source) }),
        };
    }
    match ty {
        ParamType::Bool => json!(source.chance(50)),
        ParamType::Int { min, max } => {
            let value = source.next_u64() as i64;
            json!(value.clamp(min.unwrap_or(i64::MIN), max.unwrap_or(i64::MAX)))
        }
        ParamType::Number => json!(source.below(1000) as f64 / 8.0),
        ParamType::Text | ParamType::Path => json!(random_word(source)),
        ParamType::Enum(values) => json!(pick(source, values)),
        ParamType::Array(item) => {
            let values: Vec<Value> = (0..source.below(4))
                .map(|_| value_for(source, *item))
                .collect();
            Value::Array(values)
        }
        ParamType::Object(fields) => {
            let mut object = Map::new();
            for field in fields {
                if !field.required && source.chance(40) {
                    continue;
                }
                object.insert(field.name.into(), value_for(source, field.ty));
            }
            Value::Object(object)
        }
        ParamType::Any => json!({ "any": source.below(100) }),
    }
}

fn random_word(source: &mut impl Source) -> String {
    const WORDS: &[&str] = &[
        "",
        "a",
        "text",
        "../escape",
        "scene/level.ron",
        "🙂",
        "\"quoted\"",
        "name with spaces",
        "shape",
        "kind",
        "times",
    ];
    pick(source, WORDS).to_string()
}

/// Inputs a target starts from.
pub fn seeds(target: Target) -> Vec<Vec<u8>> {
    match target {
        Target::Decode => [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{}}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":"abc","method":"tools/call","params":{"name":"demo.echo","arguments":{"text":"hi"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":3}}"#,
            r#"{"jsonrpc":"2.0","id":4,"result":{}}"#,
            r#"{"jsonrpc":"1.0","id":5,"method":"ping"}"#,
            r#"[{"jsonrpc":"2.0","id":6,"method":"ping"}]"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            "not json at all",
        ]
        .iter()
        .map(|seed| seed.as_bytes().to_vec())
        .collect(),
        Target::Call => (0..DEMO_TOOLS.len() as u64 + 8)
            .map(|index| {
                let mut rng = Rng::new(index * 0x9E37_79B9 + 1);
                (0..64).map(|_| rng.next_u64() as u8).collect()
            })
            .collect(),
    }
}

/// A new input from `input`, possibly with a piece of `other`: bytes replaced, inserted or
/// removed, spans removed, repeated or copied from the other input, and protocol tokens
/// spliced in. At most [`MAX_INPUT`] bytes.
pub fn mutate(source: &mut impl Source, input: &[u8], other: &[u8]) -> Vec<u8> {
    const ALPHABET: &[u8] = b"{}[]:,\"\\ 0123456789.-eE_/abcdilmnorstuv\n";
    const TOKENS: &[&str] = &[
        "0",
        "-1",
        "1e999",
        "99999999999999999999",
        "null",
        "true",
        "\"\"",
        "\"jsonrpc\"",
        "\"2.0\"",
        "\"id\"",
        "\"method\"",
        "\"params\"",
        "\"arguments\"",
        "\"tools/call\"",
        "\"tools/list\"",
        "\"resources/read\"",
        "\"initialize\"",
        "\"demo.echo\"",
        "\"demo.slow\"",
        "\"_meta\"",
        "\"progressToken\"",
    ];
    let mut out = input.to_vec();
    for _ in 0..source.below(4) + 1 {
        let at = source.below(out.len() + 1);
        match source.below(8) {
            0 if at < out.len() => out[at] = *pick(source, ALPHABET),
            1 if at < out.len() => {
                out.remove(at);
            }
            2 => out.insert(at, *pick(source, ALPHABET)),
            3 if at < out.len() => {
                let end = (at + source.below(64) + 1).min(out.len());
                out.drain(at..end);
            }
            4 if at < out.len() => {
                let end = (at + source.below(128) + 1).min(out.len());
                let span = out[at..end].to_vec();
                let to = source.below(out.len() + 1);
                out.splice(to..to, span);
            }
            5 if !other.is_empty() => {
                let from = source.below(other.len());
                let end = (from + source.below(256) + 1).min(other.len());
                out.splice(at..at, other[from..end].iter().copied());
            }
            _ => {
                let token = pick(source, TOKENS).as_bytes();
                out.splice(at..at, token.iter().copied());
            }
        }
    }
    out.truncate(MAX_INPUT);
    out
}

/// An input that made a target panic.
#[derive(Debug, Clone)]
pub struct Crash {
    pub target: Target,
    pub input: Vec<u8>,
    pub message: String,
}

/// Runs `iterations` mutated inputs through a target, starting from its seeds and keeping
/// inputs that were handled as further starting points. Stops at the first panic.
pub fn fuzz(target: Target, iterations: u64, seed: u64) -> Result<Tally, Crash> {
    let mut rng = Rng::new(seed);
    let mut corpus = seeds(target);
    let mut tally = Tally::default();
    for _ in 0..iterations {
        let input = {
            let a = pick(&mut rng, &corpus).clone();
            let b = pick(&mut rng, &corpus).clone();
            if target == Target::Call && rng.chance(20) {
                (0..rng.below(256) + 1)
                    .map(|_| rng.next_u64() as u8)
                    .collect()
            } else {
                mutate(&mut rng, &a, &b)
            }
        };
        let outcome =
            catch_unwind(AssertUnwindSafe(|| run(target, &input))).map_err(|payload| Crash {
                target,
                message: payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| {
                        payload
                            .downcast_ref::<&str>()
                            .map(|text| (*text).to_owned())
                    })
                    .unwrap_or_default(),
                input: input.clone(),
            })?;
        tally.add(outcome);
        if outcome == Outcome::Handled && corpus.len() < 512 && rng.chance(10) {
            corpus.push(input);
        }
    }
    Ok(tally)
}

/// The parameters of a tool, for a fuzz target that wants to build its own call.
pub fn params_of(name: &str) -> Option<&'static [Param]> {
    DEMO_TOOLS
        .iter()
        .find(|tool| tool.name == name)
        .map(|tool| tool.params)
}
