//! Timers (Phase 37e): the table in a graph's hidden [`TIMERS_VARIABLE`], the timer nodes'
//! operations on it, and the tick that runs those whose time is up.
//!
//! Each tick, every running timer's seconds left go down by the tick's length; then, in the
//! table's order, each that reached 0 is rescheduled (a looping one, by its period) or
//! removed, and its custom event runs. So an event that clears or pauses its own timer, or
//! another one, sees the table as it will be, and a timer cleared before it runs that tick
//! doesn't run. A looping timer runs at most once a tick.

use std::sync::Arc;

use super::value::Value;
use super::{Exec, Host, Instance, Program, RuntimeError};
use crate::registry::{TIMERS_VARIABLE, TimerOp};

/// One timer, as a row of the table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Timer {
    pub handle: i32,
    pub event: i32,
    pub left: f32,
    pub period: f32,
    pub looping: bool,
    pub paused: bool,
}

impl Timer {
    fn from_value(value: &Value) -> Option<Self> {
        let Value::Struct(fields) = value else {
            return None;
        };
        let field = |name: &str| fields.iter().find(|(n, _)| n == name).map(|(_, v)| v);
        Some(Self {
            handle: field("Handle")?.as_i32()?,
            event: field("Event")?.as_i32()?,
            left: field("Left")?.as_f32()?,
            period: field("Period")?.as_f32()?,
            looping: field("Looping")?.as_bool()?,
            paused: field("Paused")?.as_bool()?,
        })
    }

    fn to_value(self) -> Value {
        Value::Struct(Arc::new(vec![
            ("Handle".into(), Value::I32(self.handle)),
            ("Event".into(), Value::I32(self.event)),
            ("Left".into(), Value::F32(self.left)),
            ("Period".into(), Value::F32(self.period)),
            ("Looping".into(), Value::Bool(self.looping)),
            ("Paused".into(), Value::Bool(self.paused)),
        ]))
    }
}

fn read(table: &Value) -> Vec<Timer> {
    match table {
        Value::Array(rows) => rows.iter().filter_map(Timer::from_value).collect(),
        _ => Vec::new(),
    }
}

fn write(timers: &[Timer]) -> Value {
    Value::Array(Arc::new(timers.iter().map(|t| t.to_value()).collect()))
}

/// A timer node's operation on the table: the new table (when it changed) and the node's
/// output.
pub(super) fn op(
    op: TimerOp,
    table: &Value,
    event: u16,
    args: &[Value],
) -> (Option<Value>, Option<Value>) {
    let mut timers = read(table);
    let handle = args.first().and_then(Value::as_i32).unwrap_or(0);
    let at = timers
        .iter()
        .position(|t| t.handle == handle && handle != 0);
    match op {
        TimerOp::Set => {
            let time = args.first().and_then(Value::as_f32).unwrap_or(0.0);
            let looping = args.get(1).and_then(Value::as_bool).unwrap_or(false);
            if time.is_nan() || time <= 0.0 {
                return (None, Some(Value::I32(0)));
            }
            // Handles count up from the largest in the table, so a saved table goes on
            // without reusing one.
            let handle = timers.iter().map(|t| t.handle).max().unwrap_or(0).max(0) + 1;
            timers.push(Timer {
                handle,
                event: i32::from(event),
                left: time,
                period: time,
                looping,
                paused: false,
            });
            (Some(write(&timers)), Some(Value::I32(handle)))
        }
        TimerOp::Clear => {
            let Some(at) = at else { return (None, None) };
            timers.remove(at);
            (Some(write(&timers)), None)
        }
        TimerOp::Pause | TimerOp::Unpause => {
            let Some(at) = at else { return (None, None) };
            timers[at].paused = op == TimerOp::Pause;
            (Some(write(&timers)), None)
        }
        TimerOp::IsActive => (
            None,
            Some(Value::Bool(at.is_some_and(|i| !timers[i].paused))),
        ),
        TimerOp::IsPaused => (
            None,
            Some(Value::Bool(at.is_some_and(|i| timers[i].paused))),
        ),
        TimerOp::Remaining => (
            None,
            Some(Value::F32(at.map_or(-1.0, |i| timers[i].left.max(0.0)))),
        ),
    }
}

/// Counts every running timer down by `dt` and runs those whose time is up.
pub(super) fn run(
    program: &Program,
    instance: &mut Instance,
    host: &mut dyn Host,
    dt: f32,
) -> Vec<RuntimeError> {
    let Some(slot) = program.timers else {
        return Vec::new();
    };
    let mut timers = read(&instance.variables[slot]);
    if timers.is_empty() {
        return Vec::new();
    }
    for timer in timers.iter_mut().filter(|t| !t.paused) {
        timer.left -= dt;
    }
    let due: Vec<i32> = timers
        .iter()
        .filter(|t| !t.paused && t.left <= 0.0)
        .map(|t| t.handle)
        .collect();
    instance.variables[slot] = write(&timers);
    let mut errors = Vec::new();
    for handle in due {
        // The table as the events before this one left it.
        let mut timers = read(&instance.variables[slot]);
        let Some(at) = timers
            .iter()
            .position(|t| t.handle == handle && !t.paused && t.left <= 0.0)
        else {
            continue;
        };
        let timer = timers[at];
        if timer.looping {
            let left = timer.left + timer.period;
            timers[at].left = if left > 0.0 { left } else { timer.period };
        } else {
            timers.remove(at);
        }
        instance.variables[slot] = write(&timers);
        let mut exec = Exec::new(program, &mut *host, true);
        if let Err(error) = exec.fire(instance, timer.event as usize, &[]) {
            errors.push(*error);
        }
    }
    errors
}

/// The slot of a program's timer table, if it has one.
pub(super) fn slot(graph: &crate::CompiledGraph) -> Option<usize> {
    graph
        .variables
        .iter()
        .position(|v| v.name == TIMERS_VARIABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_round_trip_and_handles_count_up() {
        let empty = write(&[]);
        let (table, handle) = op(
            TimerOp::Set,
            &empty,
            3,
            &[Value::F32(0.5), Value::Bool(true)],
        );
        let table = table.unwrap();
        assert_eq!(handle, Some(Value::I32(1)));
        let (table2, second) = op(
            TimerOp::Set,
            &table,
            3,
            &[Value::F32(1.0), Value::Bool(false)],
        );
        assert_eq!(second, Some(Value::I32(2)));
        let table2 = table2.unwrap();
        assert_eq!(read(&table2).len(), 2);
        let (_, remaining) = op(TimerOp::Remaining, &table2, 0, &[Value::I32(2)]);
        assert_eq!(remaining, Some(Value::F32(1.0)));
        let (paused, _) = op(TimerOp::Pause, &table2, 0, &[Value::I32(1)]);
        let (_, active) = op(
            TimerOp::IsActive,
            paused.as_ref().unwrap(),
            0,
            &[Value::I32(1)],
        );
        assert_eq!(active, Some(Value::Bool(false)));
        let (cleared, _) = op(TimerOp::Clear, &table2, 0, &[Value::I32(1)]);
        assert_eq!(
            read(&cleared.unwrap())
                .iter()
                .map(|t| t.handle)
                .collect::<Vec<_>>(),
            [2]
        );
        let (none, zero) = op(
            TimerOp::Set,
            &empty,
            0,
            &[Value::F32(0.0), Value::Bool(false)],
        );
        assert!(none.is_none());
        assert_eq!(zero, Some(Value::I32(0)), "no time, no timer");
    }
}
