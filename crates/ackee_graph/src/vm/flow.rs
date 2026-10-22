//! Flow control with state of its own beyond a register or two (Phase 37e).

use ackee_core::mathf::Stream;

/// A MultiGate's state: which outputs have run (a bit each), the next in order (-1 before the
/// first run and after a reset, when `StartIndex` decides), and its random stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MultiGate {
    pub fired: u64,
    pub next: i32,
    pub stream: u64,
}

impl MultiGate {
    /// The output to run (or -1 for none) and the state after it. Every output runs once
    /// before any runs again; when all have, the gate stays shut unless `looped`, which starts
    /// it over. In order, it goes on from the last output run (from `start` the first time,
    /// when that is an output); at random, it draws among those not yet run.
    pub fn pick(self, count: u8, random: bool, looped: bool, start: i32) -> (Self, i32) {
        let count = u32::from(count.clamp(1, 64));
        let all = if count == 64 {
            u64::MAX
        } else {
            (1u64 << count) - 1
        };
        let mut state = self;
        if state.fired & all == all {
            if !looped {
                return (state, -1);
            }
            state.fired = 0;
        }
        let open = |i: u32| state.fired & (1 << i) == 0;
        let pick = if random {
            let left = (0..count).filter(|&i| open(i)).count() as u64;
            let mut stream = Stream::new(state.stream);
            let nth = (stream.next_u64() % left) as usize;
            state.stream = stream.state;
            (0..count)
                .filter(|&i| open(i))
                .nth(nth)
                .expect("one is open")
        } else {
            let from = match u32::try_from(state.next) {
                Ok(next) => next % count,
                Err(_) => u32::try_from(start)
                    .ok()
                    .filter(|&s| s < count)
                    .unwrap_or(0),
            };
            (0..count)
                .map(|step| (from + step) % count)
                .find(|&i| open(i))
                .expect("one is open")
        };
        state.fired |= 1 << pick;
        state.next = ((pick + 1) % count) as i32;
        (state, pick as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(times: usize, count: u8, random: bool, looped: bool, start: i32) -> Vec<i32> {
        let mut gate = MultiGate {
            fired: 0,
            next: -1,
            stream: 0,
        };
        (0..times)
            .map(|_| {
                let (next, pick) = gate.pick(count, random, looped, start);
                gate = next;
                pick
            })
            .collect()
    }

    #[test]
    fn each_output_runs_once_until_the_gate_loops() {
        assert_eq!(run(4, 3, false, false, -1), [0, 1, 2, -1]);
        assert_eq!(run(4, 3, false, false, 1), [1, 2, 0, -1]);
        assert_eq!(run(7, 3, false, true, 2), [2, 0, 1, 2, 0, 1, 2]);
        let random = run(8, 4, true, true, -1);
        for round in random.chunks(4) {
            let mut seen = round.to_vec();
            seen.sort();
            assert_eq!(seen, [0, 1, 2, 3], "{random:?}");
        }
        assert_eq!(
            random,
            run(8, 4, true, true, -1),
            "the same draws every time"
        );
    }
}
