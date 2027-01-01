//! The quickest way over the lanes.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use crate::graph::{LaneGraph, LaneId, NO_LANE, Place};

/// Seconds a change of lanes counts for, so a route makes no more of them than it needs.
const CHANGE: f32 = 3.0;

/// A lane to look at next, the one that promises the quickest way first.
struct Open {
    promise: f32,
    lane: LaneId,
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        (other.promise.total_cmp(&self.promise)).then(other.lane.cmp(&self.lane))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl LaneGraph {
    /// The quickest way from one place to another for any of `kinds`: the lanes in the order they
    /// are driven, from the first to the last, and the seconds it takes. A lane followed by one
    /// beside it is a change of lanes. `busy` says how full a lane is, 0 to 1, and may be empty.
    pub fn route(
        &self,
        from: Place,
        to: Place,
        kinds: u32,
        busy: &[f32],
    ) -> Option<(Vec<LaneId>, f32)> {
        let (start, goal) = (self.lane(from.lane)?, self.lane(to.lane)?);
        if goal.desc.kinds & kinds == 0 {
            return None;
        }
        let seconds = |id: LaneId, metres: f32, speed: f32| {
            let full = busy.get(id as usize).copied().unwrap_or(0.0);
            metres / speed * (1.0 + 3.0 * full)
        };
        if from.lane == to.lane && to.distance >= from.distance {
            let time = seconds(from.lane, to.distance - from.distance, start.desc.speed);
            return Some((vec![from.lane], time));
        }
        let (end, _) = goal.at(to.distance);
        // Never more than it can take, so the first way found is the quickest. Counted from a
        // lane's end, where the time to it is.
        let hope = |id: LaneId| {
            let at = self.lane(id).map_or(end, |lane| lane.at(lane.length()).0);
            let past = if id == to.lane { 0.0 } else { at.distance(end) };
            past / self.top_speed()
        };
        // The way into each lane, and the seconds to its end. The start is not among them, so a
        // place behind on the same lane is reached by going round.
        let mut best: HashMap<LaneId, (f32, LaneId)> = HashMap::new();
        let mut open = BinaryHeap::new();
        let mut look = |id: LaneId, after: LaneId, time: f32, open: &mut BinaryHeap<Open>| {
            let known = best.get(&id).is_some_and(|(least, _)| *least <= time);
            if !known {
                best.insert(id, (time, after));
                open.push(Open {
                    promise: time + hope(id),
                    lane: id,
                });
            }
        };
        let mut arrived = None;
        let mut settled = vec![false; self.slots()];
        let mut at = (from.lane, NO_LANE);
        let mut time = seconds(from.lane, start.length() - from.distance, start.desc.speed);
        loop {
            let lane = self.lane(at.0)?;
            for &next in &lane.next {
                if let Some(into) = self.lane(next)
                    && into.desc.kinds & kinds != 0
                {
                    let metres = match next == to.lane {
                        true => to.distance,
                        false => into.length(),
                    };
                    look(
                        next,
                        at.0,
                        time + seconds(next, metres, into.desc.speed),
                        &mut open,
                    );
                }
            }
            for next in lane.beside {
                if let Some(into) = self.lane(next)
                    && into.desc.kinds & kinds != 0
                {
                    // Beside the start, a place already passed is no way there.
                    let share = from.distance / start.length();
                    let passed = next == to.lane
                        && at.1 == NO_LANE
                        && to.distance < share * into.length() + 1.0;
                    if !passed {
                        look(next, at.0, time + CHANGE, &mut open);
                    }
                }
            }
            // The next that is not settled.
            let found = loop {
                match open.pop() {
                    None => break None,
                    Some(next) if settled[next.lane as usize] => {}
                    Some(next) => break Some(next),
                }
            };
            let Some(next) = found else { break };
            settled[next.lane as usize] = true;
            if next.lane == to.lane {
                arrived = Some(next.promise);
                break;
            }
            time = next.promise - hope(next.lane);
            at = (next.lane, next.lane);
        }
        let total = arrived?;
        let mut lanes = vec![to.lane];
        let mut lane = best.get(&to.lane)?.1;
        // The start comes before everything; round a loop it may also be in the middle.
        while lanes.len() <= self.slots() {
            lanes.push(lane);
            match best.get(&lane) {
                Some(&(_, before)) if lane != from.lane => lane = before,
                _ => break,
            }
        }
        lanes.reverse();
        Some((lanes, total))
    }
}
