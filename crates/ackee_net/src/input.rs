//! Input commands: what a client's player did each tick, sent to the server, and the
//! server's jitter buffer that hands the right command to each tick.
//!
//! A client builds one [`InputCommand`] per tick from the input map's *networked* actions
//! and axes plus its view (yaw and pitch), keeps the last [`HISTORY`] and sends them all in
//! every packet, so a lost packet costs nothing unless eight in a row go missing. The
//! server keeps each client's commands by tick in an [`InputBuffer`] and, when it simulates
//! a tick, takes that tick's command or repeats the last one it had. The client runs its
//! own tick counter ahead of the server ([`ClientClock`]) by the round trip plus a small
//! buffer, and the server's [`InputAck`] tells it how far ahead it really is, so it speeds up
//! or slows down by up to [`ClientClock::MAX_RATE_CHANGE`] to keep the buffer on target.
//!
//! Both sides derive the [`InputSchema`] (which actions and axes travel, in what order) from
//! the same input map; its hash is part of what the handshake compares.

use std::collections::{BTreeMap, VecDeque};

use ackee_reflect::binary::{BitReader, BitWriter, DecodeError};

use crate::wire;

/// Commands a client sends in every packet.
pub const HISTORY: usize = 8;
/// Commands a client keeps, for re-simulating after a correction.
pub const KEEP: usize = 32;
/// The most commands a server holds for a client, and how far past the tick it simulated
/// (one second at 60 Hz). A client's commands for later ticks are dropped, so it cannot
/// make the server hold more.
pub const MAX_BUFFERED: usize = 64;
/// The most networked actions an input map may have (one bit each on the wire).
pub const MAX_ACTIONS: usize = 64;
/// The most networked axes an input map may have.
pub const MAX_AXES: usize = 32;
/// Bits per axis on the wire, over `[-1, 1]`.
const AXIS_BITS: u32 = 8;
/// Steps either side of zero: an axis goes on the wire as -127 to 127 (plus 127), so rest
/// and full deflection arrive exactly. An even number of steps over `[-1, 1]` has no zero,
/// and a released stick would drift on the server.
const AXIS_STEPS: f32 = 127.0;
/// Bits for yaw (over a full turn) and pitch (over half a turn).
const VIEW_BITS: u32 = 16;

/// The networked actions and axes, in wire order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputSchema {
    actions: Vec<String>,
    axes: Vec<String>,
}

impl InputSchema {
    /// Sorts and caps the names; the same names give the same schema on every machine.
    pub fn new(actions: &[String], axes: &[String]) -> Self {
        let mut actions: Vec<String> = actions.to_vec();
        actions.sort();
        actions.dedup();
        actions.truncate(MAX_ACTIONS);
        let mut axes: Vec<String> = axes.to_vec();
        axes.sort();
        axes.dedup();
        axes.truncate(MAX_AXES);
        Self { actions, axes }
    }

    pub fn actions(&self) -> &[String] {
        &self.actions
    }

    pub fn axes(&self) -> &[String] {
        &self.axes
    }

    pub fn action_index(&self, name: &str) -> Option<usize> {
        self.actions.iter().position(|a| a == name)
    }

    pub fn axis_index(&self, name: &str) -> Option<usize> {
        self.axes.iter().position(|a| a == name)
    }

    pub fn is_empty(&self) -> bool {
        self.actions.is_empty() && self.axes.is_empty()
    }

    /// A fingerprint of the names and their order, folded into the handshake's schema hash.
    pub fn hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |bytes: &[u8]| {
            for &b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(b"input");
        for list in [&self.actions, &self.axes] {
            feed(&(list.len() as u64).to_le_bytes());
            for name in list {
                feed(&(name.len() as u64).to_le_bytes());
                feed(name.as_bytes());
            }
        }
        hash
    }
}

/// What a client's player did in one tick.
#[derive(Debug, Clone, PartialEq)]
pub struct InputCommand {
    /// The client's tick the command is for.
    pub tick: u64,
    /// One bit per networked action: held.
    pub down: u64,
    /// One bit per networked action: pressed this tick.
    pub pressed: u64,
    /// One value per networked axis, in `[-1, 1]`.
    pub axes: Vec<f32>,
    /// View yaw in radians, `[-π, π]`.
    pub yaw: f32,
    /// View pitch in radians, `[-π/2, π/2]`.
    pub pitch: f32,
    /// The server tick the client was showing remote entities at when it made the command
    /// (fractional), once it knows the server's clock. Lag compensation rewinds to it.
    pub view_tick: Option<f64>,
}

impl InputCommand {
    /// This command as the server will read it: axes, view and view tick at their wire
    /// precision. A client predicts with this, so it simulates exactly what the server will.
    pub fn quantized(&self, schema: &InputSchema) -> Self {
        let bytes = encode_input(std::slice::from_ref(self), schema);
        match decode_input(&bytes, schema) {
            Some(Ok(mut commands)) if commands.len() == 1 => commands.remove(0),
            _ => self.clone(),
        }
    }

    /// An empty command for `tick`: nothing held, nothing pressed, every axis 0.
    pub fn empty(tick: u64, schema: &InputSchema) -> Self {
        Self {
            tick,
            down: 0,
            pressed: 0,
            axes: vec![0.0; schema.axes.len()],
            yaw: 0.0,
            pitch: 0.0,
            view_tick: None,
        }
    }

    pub fn action_down(&self, index: usize) -> bool {
        index < MAX_ACTIONS && self.down & (1 << index) != 0
    }

    pub fn action_pressed(&self, index: usize) -> bool {
        index < MAX_ACTIONS && self.pressed & (1 << index) != 0
    }

    pub fn set_action(&mut self, index: usize, down: bool, pressed: bool) {
        if index >= MAX_ACTIONS {
            return;
        }
        let bit = 1 << index;
        self.down = if down {
            self.down | bit
        } else {
            self.down & !bit
        };
        self.pressed = if pressed {
            self.pressed | bit
        } else {
            self.pressed & !bit
        };
    }

    pub fn axis(&self, index: usize) -> f32 {
        self.axes.get(index).copied().unwrap_or(0.0)
    }

    /// The same command repeated for a later tick: held actions and axes stay, presses
    /// do not repeat.
    pub fn repeated(&self, tick: u64) -> Self {
        Self {
            tick,
            pressed: 0,
            // The client would have been showing that much later too.
            view_tick: self
                .view_tick
                .map(|view| view + tick.saturating_sub(self.tick) as f64),
            ..self.clone()
        }
    }
}

fn quantize(value: f32, min: f32, max: f32, bits: u32) -> u64 {
    ackee_reflect::binary::quantize_float(f64::from(value), f64::from(min), f64::from(max), bits)
}

fn quantize_axis(value: f32) -> u64 {
    let steps = if value.is_nan() {
        0.0
    } else {
        (value.clamp(-1.0, 1.0) * AXIS_STEPS).round()
    };
    (steps + AXIS_STEPS) as u64
}

fn dequantize_axis(raw: u64) -> f32 {
    ((raw as f32 - AXIS_STEPS) / AXIS_STEPS).clamp(-1.0, 1.0)
}

fn dequantize(raw: u64, min: f32, max: f32, bits: u32) -> f32 {
    ackee_reflect::binary::dequantize_float(raw, f64::from(min), f64::from(max), bits) as f32
}

const YAW_RANGE: f32 = std::f32::consts::PI;
const PITCH_RANGE: f32 = std::f32::consts::FRAC_PI_2;

/// A command as it goes on the wire, without its tick.
#[derive(Debug, Clone, PartialEq, Eq)]
struct WireCommand {
    down: u64,
    pressed: u64,
    axes: Vec<u64>,
    yaw: u64,
    pitch: u64,
    /// How far behind the command's tick the view was, in sixteenths of a tick.
    behind: Option<u64>,
}

impl WireCommand {
    fn of(command: &InputCommand, schema: &InputSchema) -> Self {
        let actions = schema.actions.len() as u32;
        Self {
            down: command.down & mask(actions),
            pressed: command.pressed & mask(actions),
            axes: (0..schema.axes.len())
                .map(|index| quantize_axis(command.axis(index)))
                .collect(),
            yaw: quantize(command.yaw, -YAW_RANGE, YAW_RANGE, VIEW_BITS),
            pitch: quantize(command.pitch, -PITCH_RANGE, PITCH_RANGE, VIEW_BITS),
            behind: command.view_tick.map(|view| {
                ((command.tick as f64 - view) * VIEW_TICK_UNITS)
                    .round()
                    .clamp(0.0, VIEW_TICK_MAX as f64) as u64
            }),
        }
    }

    fn write(&self, writer: &mut BitWriter, schema: &InputSchema) {
        let actions = schema.actions.len() as u32;
        if actions > 0 {
            writer.write_bits(self.down, actions);
            writer.write_bits(self.pressed, actions);
        }
        for &axis in &self.axes {
            writer.write_bits(axis, AXIS_BITS);
        }
        writer.write_bits(self.yaw, VIEW_BITS);
        writer.write_bits(self.pitch, VIEW_BITS);
        match self.behind {
            Some(behind) => {
                writer.write_bool(true);
                writer.write_bits(behind, VIEW_TICK_BITS);
            }
            None => writer.write_bool(false),
        }
    }

    fn read(reader: &mut BitReader<'_>, schema: &InputSchema) -> Result<Self, DecodeError> {
        let actions = schema.actions.len() as u32;
        let (down, pressed) = if actions > 0 {
            (reader.read_bits(actions)?, reader.read_bits(actions)?)
        } else {
            (0, 0)
        };
        let axes = (0..schema.axes.len())
            .map(|_| reader.read_bits(AXIS_BITS))
            .collect::<Result<_, _>>()?;
        let yaw = reader.read_bits(VIEW_BITS)?;
        let pitch = reader.read_bits(VIEW_BITS)?;
        let behind = if reader.read_bool()? {
            Some(reader.read_bits(VIEW_TICK_BITS)?)
        } else {
            None
        };
        Ok(Self {
            down,
            pressed,
            axes,
            yaw,
            pitch,
            behind,
        })
    }

    fn command(&self, tick: u64) -> InputCommand {
        InputCommand {
            tick,
            down: self.down,
            pressed: self.pressed,
            axes: self.axes.iter().map(|&raw| dequantize_axis(raw)).collect(),
            yaw: dequantize(self.yaw, -YAW_RANGE, YAW_RANGE, VIEW_BITS),
            pitch: dequantize(self.pitch, -PITCH_RANGE, PITCH_RANGE, VIEW_BITS),
            view_tick: self
                .behind
                .map(|behind| tick as f64 - behind as f64 / VIEW_TICK_UNITS),
        }
    }
}

/// Bits for how far behind a command's tick its view was.
const VIEW_TICK_BITS: u32 = 12;
/// Steps per tick of that distance.
const VIEW_TICK_UNITS: f64 = 16.0;
const VIEW_TICK_MAX: u64 = (1 << VIEW_TICK_BITS) - 1;

fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// Encodes commands for consecutive ticks (oldest first) as one input message. A command
/// the same as the one before it (a key held, a stick at rest) costs one bit.
pub fn encode_input(commands: &[InputCommand], schema: &InputSchema) -> Vec<u8> {
    let mut writer = BitWriter::new();
    writer.write_bits(u64::from(wire::INPUT), 8);
    let count = commands.len().min(HISTORY);
    let commands = &commands[commands.len() - count..];
    writer.write_bits(count as u64, 4);
    writer.write_varint(commands.first().map_or(0, |c| c.tick));
    let mut previous: Option<WireCommand> = None;
    for command in commands {
        let wire = WireCommand::of(command, schema);
        if let Some(previous) = &previous {
            let same = *previous == wire;
            writer.write_bool(same);
            if same {
                continue;
            }
        }
        wire.write(&mut writer, schema);
        previous = Some(wire);
    }
    writer.finish()
}

/// Decodes an input message; `None` for another kind of message. The commands come back
/// oldest first with consecutive ticks from the first one.
pub fn decode_input(
    bytes: &[u8],
    schema: &InputSchema,
) -> Option<Result<Vec<InputCommand>, DecodeError>> {
    let mut reader = BitReader::new(bytes);
    if reader.read_bits(8).ok()? != u64::from(wire::INPUT) {
        return None;
    }
    Some((|| {
        let count = reader.read_bits(4)? as usize;
        if count > HISTORY {
            return Err(DecodeError::Invalid("too many commands"));
        }
        let first = reader.read_varint()?;
        if first.checked_add(count as u64).is_none() {
            return Err(DecodeError::Invalid("tick out of range"));
        }
        let mut commands = Vec::with_capacity(count);
        let mut previous: Option<WireCommand> = None;
        for i in 0..count {
            let wire = match previous.take() {
                Some(previous) if reader.read_bool()? => previous,
                _ => WireCommand::read(&mut reader, schema)?,
            };
            commands.push(wire.command(first + i as u64));
            previous = Some(wire);
        }
        Ok(commands)
    })())
}

/// The server's word on a client's input timing: its tick, and how many ticks of commands
/// it holds beyond it (negative when it had to repeat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputAck {
    pub server_tick: u64,
    /// See [`InputBuffer::buffered`]; `None` before any command arrived.
    pub buffered: Option<i32>,
}

impl InputAck {
    pub fn encode(&self) -> Vec<u8> {
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::INPUT_ACK), 8);
        writer.write_varint(self.server_tick);
        writer.write_bool(self.buffered.is_some());
        writer.write_signed_varint(i64::from(self.buffered.unwrap_or(0)));
        writer.finish()
    }

    /// Decodes an input acknowledgement; `None` for another kind of message.
    pub fn decode(bytes: &[u8]) -> Option<InputAck> {
        let mut reader = BitReader::new(bytes);
        if reader.read_bits(8).ok()? != u64::from(wire::INPUT_ACK) {
            return None;
        }
        let server_tick = reader.read_varint().ok()?;
        let known = reader.read_bool().ok()?;
        let buffered = i32::try_from(reader.read_signed_varint().ok()?).ok()?;
        Some(InputAck {
            server_tick,
            buffered: known.then_some(buffered),
        })
    }
}

/// A client's last [`HISTORY`] commands.
#[derive(Debug, Default)]
pub struct InputSender {
    history: VecDeque<InputCommand>,
}

impl InputSender {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds this tick's command (a tick out of sequence starts the history over).
    pub fn push(&mut self, command: InputCommand) {
        if self
            .history
            .back()
            .is_some_and(|last| command.tick != last.tick + 1)
        {
            self.history.clear();
        }
        self.history.push_back(command);
        while self.history.len() > KEEP {
            self.history.pop_front();
        }
    }

    /// The commands kept (the last [`KEEP`]), oldest first; the last [`HISTORY`] are sent.
    pub fn commands(&self) -> impl Iterator<Item = &InputCommand> + '_ {
        self.history.iter()
    }

    /// The command built for `tick`, while it is in the history.
    pub fn command(&self, tick: u64) -> Option<&InputCommand> {
        self.history.iter().find(|c| c.tick == tick)
    }

    pub fn latest(&self) -> Option<&InputCommand> {
        self.history.back()
    }

    /// The input message with every command in the history, if any.
    pub fn encode(&self, schema: &InputSchema) -> Option<Vec<u8>> {
        if self.history.is_empty() {
            return None;
        }
        let commands: Vec<InputCommand> = self.history.iter().cloned().collect();
        Some(encode_input(&commands, schema))
    }
}

/// The server's commands from one client, by tick.
#[derive(Debug, Default)]
pub struct InputBuffer {
    commands: BTreeMap<u64, InputCommand>,
    current: Option<InputCommand>,
    consumed: Option<u64>,
    /// The newest tick any received command was for, consumed or not.
    newest: Option<u64>,
    /// Ticks simulated with a repeated command because the client's was missing.
    pub misses: u64,
    /// Ticks simulated with the client's own command.
    pub hits: u64,
}

impl InputBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores received commands. Ticks already simulated are dropped, and so are ticks more
    /// than [`MAX_BUFFERED`] past the last one simulated; the buffer never holds more than
    /// that many.
    pub fn receive(&mut self, commands: Vec<InputCommand>) {
        for command in commands {
            self.newest = Some(self.newest.map_or(command.tick, |n| n.max(command.tick)));
            if self.consumed.is_some_and(|consumed| {
                command.tick <= consumed || command.tick - consumed > MAX_BUFFERED as u64
            }) {
                continue;
            }
            self.commands.entry(command.tick).or_insert(command);
            if self.commands.len() > MAX_BUFFERED {
                self.commands.pop_last();
            }
        }
    }

    /// The command for `tick`: the client's, or the last one repeated (a miss). Older
    /// commands are dropped.
    pub fn advance(&mut self, tick: u64) -> Option<&InputCommand> {
        let older: Vec<u64> = self.commands.range(..tick).map(|(&t, _)| t).collect();
        for t in older {
            self.commands.remove(&t);
        }
        match self.commands.remove(&tick) {
            Some(command) => {
                self.hits += 1;
                self.current = Some(command);
            }
            None => {
                if let Some(last) = &self.current {
                    self.misses += 1;
                    self.current = Some(last.repeated(tick));
                }
            }
        }
        self.consumed = Some(tick);
        self.current.as_ref()
    }

    /// The command in force for the tick last advanced to.
    pub fn current(&self) -> Option<&InputCommand> {
        self.current.as_ref()
    }

    /// How far beyond `tick` the newest command received reaches: positive when commands
    /// wait in the buffer, negative when the client's newest command was already too old
    /// (by that many ticks), `None` when nothing has arrived yet.
    pub fn buffered(&self, tick: u64) -> Option<i32> {
        let newest = self.newest?;
        Some(i32::try_from(newest as i64 - tick as i64).unwrap_or(i32::MAX))
    }
}

/// The client's tick counter, kept ahead of the server's so its commands arrive in time.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientClock {
    /// The tick the client builds commands for and predicts.
    pub tick: u64,
    /// How many ticks of commands the server should hold when a tick comes due: the default
    /// plus the jitter seen in the server's reports.
    pub target_buffer: i32,
    rate: f32,
    /// After a jump, acknowledgements before this server tick still describe the old
    /// commands and are ignored.
    settle_until: Option<u64>,
    /// The server's reports of the buffer, smoothed, and how much one differs from the one
    /// before (the jitter, smoothed).
    average: Option<f32>,
    last_report: Option<f32>,
    deviation: f32,
}

impl ClientClock {
    /// The most the simulation speeds up or slows down to correct its lead.
    pub const MAX_RATE_CHANGE: f32 = 0.05;
    /// Rate change per tick of smoothed error.
    pub const RATE_GAIN: f32 = 0.02;
    /// The buffer the server keeps on a steady link: one to two ticks.
    pub const DEFAULT_BUFFER: i32 = 2;
    /// The most the buffer grows to ride out jitter.
    pub const MAX_BUFFER: i32 = 8;
    /// Errors bigger than this many ticks, in the smoothed reports and the latest one, are
    /// corrected by a jump, not a rate change.
    pub const JUMP_THRESHOLD: i32 = 3;
    /// Ticks of slack after a jump before acknowledgements count again (jitter).
    pub const SETTLE_MARGIN: u64 = 4;
    /// How much of each report the smoothed buffer takes in.
    const SMOOTHING: f32 = 0.1;

    /// Starts at the server's tick plus half the round trip (in ticks) plus the buffer.
    pub fn start(server_tick: u64, half_rtt_ticks: u64) -> Self {
        Self {
            tick: server_tick + half_rtt_ticks + Self::DEFAULT_BUFFER as u64,
            target_buffer: Self::DEFAULT_BUFFER,
            rate: 1.0,
            settle_until: None,
            average: None,
            last_report: None,
            deviation: 0.0,
        }
    }

    /// Counts a tick and returns the new one.
    pub fn advance(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// Takes the server's word on the buffer. Reports arrive a round trip late and jitter
    /// makes them wander, so the clock steers by their running average: a small error runs
    /// the simulation up to 5% faster or slower, in proportion; a big one (the first report
    /// after joining, or a hiccup that lasts) jumps, since the commands in between are lost
    /// either way. The buffer it aims for grows with the jitter.
    pub fn feedback(&mut self, ack: InputAck) {
        let Some(buffered) = ack.buffered else {
            return;
        };
        if let Some(until) = self.settle_until {
            if ack.server_tick < until {
                return;
            }
            self.settle_until = None;
        }
        let report = buffered as f32;
        if let Some(last) = self.last_report {
            self.deviation += ((report - last).abs() - self.deviation) * Self::SMOOTHING;
        }
        self.last_report = Some(report);
        let average = match self.average {
            None => report,
            Some(average) => average + (report - average) * Self::SMOOTHING,
        };
        self.average = Some(average);
        self.target_buffer = (Self::DEFAULT_BUFFER as f32 + self.deviation)
            .ceil()
            .min(Self::MAX_BUFFER as f32) as i32;
        let target = self.target_buffer as f32;
        let error = target - average;
        let latest = self.target_buffer - buffered;
        if error.abs() > Self::JUMP_THRESHOLD as f32 && latest.abs() > Self::JUMP_THRESHOLD {
            let jump = error.round() as i64;
            self.tick = (self.tick as i64 + jump).max(0) as u64;
            self.rate = 1.0;
            self.average = None;
            // The jumped commands reach the server about `jump` ticks from now.
            self.settle_until = Some(ack.server_tick + jump.unsigned_abs() + Self::SETTLE_MARGIN);
        } else if error.abs() < 0.5 {
            self.rate = 1.0;
        } else {
            self.rate = 1.0
                + (error * Self::RATE_GAIN).clamp(-Self::MAX_RATE_CHANGE, Self::MAX_RATE_CHANGE);
        }
    }

    /// The simulation speed multiplier: ticks run this much faster or slower.
    pub fn rate(&self) -> f32 {
        self.rate
    }
}

/// The local player's view, put into every command: a world resource gameplay or the
/// camera keeps up to date.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LocalView {
    /// Radians, `[-π, π]`.
    pub yaw: f32,
    /// Radians, `[-π/2, π/2]`.
    pub pitch: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> InputSchema {
        InputSchema::new(
            &["Jump".into(), "Fire".into(), "Jump".into()],
            &["MoveRight".into(), "MoveForward".into()],
        )
    }

    #[test]
    fn schemas_sort_and_hash_their_names() {
        let schema = schema();
        assert_eq!(schema.actions(), ["Fire", "Jump"]);
        assert_eq!(schema.axes(), ["MoveForward", "MoveRight"]);
        assert_eq!(schema.action_index("Jump"), Some(1));
        assert_eq!(schema.axis_index("MoveRight"), Some(1));
        assert_eq!(schema.action_index("Crouch"), None);
        assert_eq!(
            schema.hash(),
            InputSchema::new(schema.actions(), schema.axes()).hash()
        );
        assert_ne!(
            schema.hash(),
            InputSchema::new(&["Fire".into()], &[]).hash()
        );
        assert_ne!(schema.hash(), InputSchema::default().hash());
        assert!(InputSchema::default().is_empty());
    }

    #[test]
    fn commands_round_trip_through_a_message() {
        let schema = schema();
        let mut a = InputCommand::empty(10, &schema);
        a.set_action(1, true, true);
        a.axes[1] = -0.5;
        a.yaw = 1.25;
        a.pitch = -0.4;
        a.view_tick = Some(3.3);
        let mut b = a.repeated(11);
        assert_eq!(b.view_tick, Some(4.3), "a repeat was seen a tick later too");
        b.view_tick = None;
        b.set_action(0, true, true);
        b.axes[0] = 1.0;
        let bytes = encode_input(&[a.clone(), b.clone()], &schema);
        assert_eq!(wire::kind(&bytes), Some(wire::INPUT));
        assert!(bytes.len() <= 18, "{} bytes for two commands", bytes.len());
        let back = decode_input(&bytes, &schema).unwrap().unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].tick, 10);
        assert_eq!(back[1].tick, 11);
        assert!(back[0].action_down(1) && back[0].action_pressed(1));
        assert!(!back[0].action_down(0));
        assert!(
            back[1].action_down(1) && !back[1].action_pressed(1),
            "presses do not repeat"
        );
        assert!(back[1].action_pressed(0));
        assert!((back[0].axis(1) + 0.5).abs() < 0.01);
        assert_eq!(back[1].axis(0), 1.0);
        assert!((back[0].yaw - 1.25).abs() < 0.001);
        assert!((back[0].pitch + 0.4).abs() < 0.001);
        let view = back[0].view_tick.expect("the view travels");
        assert!(
            (view - 3.3).abs() <= 1.0 / 32.0,
            "to a sixteenth of a tick: {view}"
        );
        assert_eq!(back[1].view_tick, None);
        assert!(decode_input(&bytes[..2], &schema).unwrap().is_err());
        assert!(
            decode_input(
                &InputAck {
                    server_tick: 1,
                    buffered: Some(0)
                }
                .encode(),
                &schema
            )
            .is_none()
        );

        let ack = InputAck {
            server_tick: 500,
            buffered: Some(-1),
        };
        assert_eq!(InputAck::decode(&ack.encode()), Some(ack));
        let none = InputAck {
            server_tick: 501,
            buffered: None,
        };
        assert_eq!(InputAck::decode(&none.encode()), Some(none));
        assert_eq!(InputAck::decode(&bytes), None);
    }

    #[test]
    fn the_sender_keeps_the_last_eight_consecutive_commands() {
        let schema = schema();
        let mut sender = InputSender::new();
        assert!(sender.encode(&schema).is_none());
        for tick in 1..=12 {
            sender.push(InputCommand::empty(tick, &schema));
        }
        let ticks: Vec<u64> = sender.commands().map(|c| c.tick).collect();
        assert_eq!(ticks, (1..=12).collect::<Vec<_>>(), "all kept");
        assert!(sender.command(1).is_some());
        for tick in 13..=40 {
            sender.push(InputCommand::empty(tick, &schema));
        }
        assert_eq!(sender.commands().count(), KEEP);
        assert!(sender.command(8).is_none() && sender.command(9).is_some());
        assert_eq!(sender.latest().unwrap().tick, 40);
        let back = decode_input(&sender.encode(&schema).unwrap(), &schema)
            .unwrap()
            .unwrap();
        assert_eq!(back.len(), 8);
        assert_eq!(back[0].tick, 33, "the last eight are sent");
        // A jump in ticks starts over.
        sender.push(InputCommand::empty(20, &schema));
        assert_eq!(sender.commands().count(), 1);
    }

    #[test]
    fn the_buffer_hands_out_commands_by_tick_and_repeats_the_last() {
        let schema = schema();
        let mut buffer = InputBuffer::new();
        assert!(buffer.advance(1).is_none(), "nothing yet");
        assert_eq!(buffer.buffered(1), None);
        let mut c2 = InputCommand::empty(2, &schema);
        c2.set_action(0, true, true);
        let c3 = InputCommand::empty(3, &schema);
        let c5 = InputCommand::empty(5, &schema);
        buffer.receive(vec![c2.clone(), c3.clone(), c5.clone()]);
        assert_eq!(buffer.buffered(1), Some(4));
        assert_eq!(buffer.advance(2), Some(&c2));
        assert_eq!(buffer.buffered(2), Some(3));
        assert_eq!(buffer.advance(3), Some(&c3));
        // Tick 4 is missing: 3 is repeated, presses cleared.
        let repeated = buffer.advance(4).unwrap().clone();
        assert_eq!(repeated.tick, 4);
        assert_eq!(repeated.down, c3.down);
        assert_eq!(buffer.misses, 1);
        assert_eq!(buffer.advance(5), Some(&c5));
        assert_eq!(buffer.hits, 3);
        assert_eq!(buffer.buffered(5), Some(0));
        assert_eq!(
            buffer.buffered(8),
            Some(-3),
            "the newest command is three ticks too old"
        );
        // Late arrivals for simulated ticks are dropped; duplicates keep the first.
        buffer.receive(vec![
            InputCommand::empty(4, &schema),
            InputCommand::empty(6, &schema),
        ]);
        assert_eq!(buffer.advance(6).unwrap().tick, 6);
        assert_eq!(buffer.hits, 4);
    }

    #[test]
    fn the_clock_runs_ahead_and_corrects_its_lead() {
        let ack = |server_tick, buffered| InputAck {
            server_tick,
            buffered: Some(buffered),
        };
        let mut clock = ClientClock::start(100, 5);
        assert_eq!(clock.tick, 107);
        assert_eq!(clock.advance(), 108);
        assert_eq!(clock.rate(), 1.0);
        clock.feedback(InputAck {
            server_tick: 100,
            buffered: None,
        });
        assert_eq!(clock.rate(), 1.0, "nothing received yet says nothing");
        clock.feedback(ack(101, 2));
        assert_eq!(clock.rate(), 1.0, "on target");
        // Steadily too few buffered: speed up, more the further off, never past 5%.
        for tick in 102..140 {
            clock.feedback(ack(tick, 0));
        }
        assert!(
            clock.rate() > 1.03 && clock.rate() <= 1.05,
            "{}",
            clock.rate()
        );
        for tick in 140..200 {
            clock.feedback(ack(tick, 4));
        }
        assert!(clock.rate() < 1.0, "too many: slow down");
        // A single wild report moves nothing much.
        let rate = clock.rate();
        clock.feedback(ack(200, -6));
        assert_eq!(clock.tick, 108, "no jump for one report");
        assert!((clock.rate() - rate).abs() <= 0.05);
        let tick = clock.tick;

        // Far behind for a while (commands arrive after their ticks): jump ahead by the
        // deficit, then ignore acknowledgements until the jumped commands can have arrived.
        let mut server = 201;
        while clock.tick == tick {
            clock.feedback(ack(server, -6));
            server += 1;
            assert!(server < 260, "jumps eventually");
        }
        assert!(clock.tick >= tick + 3, "{} -> {}", tick, clock.tick);
        assert_eq!(clock.rate(), 1.0);
        let jumped = clock.tick;
        clock.feedback(ack(server, -6));
        assert_eq!(clock.tick, jumped, "still settling");
        clock.feedback(ack(server + 20, 14));
        assert!(clock.tick < jumped, "far ahead after settling: jump back");
    }

    #[test]
    fn jitter_grows_the_buffer_without_rocking_the_clock() {
        let mut clock = ClientClock::start(0, 3);
        let mut rates = Vec::new();
        for tick in 0..600u64 {
            // Reports wander two ticks either side of four.
            let wander = [0, 2, -2, 1, -1][(tick % 5) as usize];
            clock.feedback(InputAck {
                server_tick: tick,
                buffered: Some(4 + wander),
            });
            rates.push(clock.rate());
        }
        assert!(
            clock.target_buffer > ClientClock::DEFAULT_BUFFER,
            "{}",
            clock.target_buffer
        );
        assert!(clock.target_buffer <= ClientClock::MAX_BUFFER);
        assert_eq!(
            clock.tick,
            3 + ClientClock::DEFAULT_BUFFER as u64,
            "no jumps"
        );
        let late = &rates[300..];
        assert!(
            late.iter().all(|r| (r - late[0]).abs() < 0.01),
            "the rate holds steady"
        );
    }

    #[test]
    fn a_client_cannot_fill_the_servers_buffer() {
        let schema = InputSchema::new(&["Fire".to_string()], &[]);
        let mut buffer = InputBuffer::new();
        // Before anything is simulated: at most MAX_BUFFERED, the earliest kept.
        for start in (0..10_000).step_by(HISTORY) {
            let commands = (0..HISTORY as u64)
                .map(|i| InputCommand::empty(1_000 + start + i, &schema))
                .collect();
            buffer.receive(commands);
        }
        assert_eq!(buffer.commands.len(), MAX_BUFFERED);
        assert_eq!(buffer.advance(1_000).map(|c| c.tick), Some(1_000));
        // Once simulating, ticks far ahead are dropped on arrival.
        buffer.receive(vec![InputCommand::empty(u64::MAX, &schema)]);
        buffer.receive(vec![InputCommand::empty(
            1_000 + MAX_BUFFERED as u64 + 1,
            &schema,
        )]);
        assert!(buffer.commands.len() < MAX_BUFFERED);
        assert!(
            buffer
                .commands
                .keys()
                .all(|&t| t <= 1_000 + MAX_BUFFERED as u64)
        );
    }

    #[test]
    fn input_messages_cannot_overflow_ticks() {
        let schema = InputSchema::new(&[], &[]);
        let commands: Vec<InputCommand> = (0..3)
            .map(|i| InputCommand::empty(u64::MAX - 5 + i, &schema))
            .collect();
        let bytes = encode_input(&commands, &schema);
        assert!(matches!(decode_input(&bytes, &schema), Some(Ok(_))));
        let mut writer = BitWriter::new();
        writer.write_bits(u64::from(wire::INPUT), 8);
        writer.write_bits(HISTORY as u64, 4);
        writer.write_varint(u64::MAX - 1);
        let bytes = writer.finish();
        assert!(matches!(decode_input(&bytes, &schema), Some(Err(_))));
    }

    #[test]
    fn the_largest_input_message_fits_its_limit() {
        let names =
            |prefix: &str, n: usize| (0..n).map(|i| format!("{prefix}{i}")).collect::<Vec<_>>();
        let schema = InputSchema::new(&names("a", MAX_ACTIONS), &names("x", MAX_AXES));
        let commands: Vec<InputCommand> = (0..HISTORY as u64)
            .map(|i| {
                let mut c = InputCommand::empty(u64::MAX / 2 + i, &schema);
                c.view_tick = Some(0.0);
                c
            })
            .collect();
        let bytes = encode_input(&commands, &schema);
        assert!(
            bytes.len() <= wire::max_from_client(wire::INPUT).unwrap(),
            "{} bytes",
            bytes.len()
        );
    }

    #[test]
    fn axes_at_rest_and_full_deflection_arrive_exactly() {
        let schema = InputSchema::new(&[], &["X".to_string()]);
        for value in [0.0, 1.0, -1.0, 0.5, -0.25, 2.0, f32::NAN] {
            let mut command = InputCommand::empty(1, &schema);
            command.axes[0] = value;
            let back = command.quantized(&schema).axis(0);
            match value {
                v if v.is_nan() => assert_eq!(back, 0.0),
                v if v.abs() >= 1.0 => assert_eq!(back, v.clamp(-1.0, 1.0)),
                0.0 => assert_eq!(back, 0.0, "rest is exact"),
                v => assert!((back - v).abs() <= 0.5 / AXIS_STEPS, "{v} -> {back}"),
            }
            // Quantizing again changes nothing.
            let again = command.quantized(&schema).quantized(&schema);
            assert_eq!(again.axis(0), back);
        }
    }

    #[test]
    fn repeated_commands_cost_a_bit() {
        let names =
            |prefix: &str, n: usize| (0..n).map(|i| format!("{prefix}{i}")).collect::<Vec<_>>();
        let schema = InputSchema::new(&names("a", 2), &names("x", 3));
        let mut held = InputCommand::empty(100, &schema);
        held.set_action(0, true, false);
        held.axes[1] = 1.0;
        held.view_tick = Some(96.5);
        let commands: Vec<InputCommand> = (0..HISTORY as u64)
            .map(|i| held.repeated(100 + i))
            .collect();
        let one = encode_input(&commands[..1], &schema);
        let all = encode_input(&commands, &schema);
        assert!(
            all.len() <= one.len() + 1,
            "{} vs {} bytes",
            all.len(),
            one.len()
        );
        let back = decode_input(&all, &schema).unwrap().unwrap();
        assert_eq!(back.len(), HISTORY);
        for (i, command) in back.iter().enumerate() {
            assert_eq!(command.tick, 100 + i as u64);
            assert!(command.action_down(0) && !command.action_pressed(0));
            assert_eq!(command.axis(1), 1.0);
            assert_eq!(command.view_tick, Some(96.5 + i as f64));
        }
        // A change in the middle is sent in full, and the run after it refers to it.
        let mut changed = commands.clone();
        for command in &mut changed[4..] {
            command.axes[1] = -1.0;
        }
        changed[4].set_action(1, true, true);
        let back = decode_input(&encode_input(&changed, &schema), &schema)
            .unwrap()
            .unwrap();
        assert_eq!(back[3].axis(1), 1.0);
        assert!(back[4].action_pressed(1) && back[4].axis(1) == -1.0);
        assert!(!back[5].action_pressed(1) && back[5].axis(1) == -1.0);
    }
}
