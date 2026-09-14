//! Simulated network conditions: latency, jitter, loss, duplicates and reordering, applied
//! to packets in one direction of a link.
//!
//! [`Conditioner`] is a queue driven by an explicit clock, so the loopback transport runs it
//! on simulated time and the UDP socket wrapper on the wall clock. Its randomness comes from
//! a seed, so a run with the same seed, conditions and traffic delivers the same packets at
//! the same times on every platform.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::time::Duration;

/// What a link does to the packets it carries. Every field applies to each direction on its
/// own, so a round trip sees twice the latency.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkConditions {
    /// One-way delay.
    pub latency: Duration,
    /// Spread around the latency: each packet gets a delay in `latency ± jitter`.
    pub jitter: Duration,
    /// The share of packets that never arrive, 0 to 1.
    pub loss: f32,
    /// The share of packets that arrive twice, 0 to 1.
    pub duplicate: f32,
    /// The share of packets that arrive [`REORDER_DELAY`] late, so the packets sent after
    /// them overtake them, 0 to 1.
    pub reorder: f32,
}

impl NetworkConditions {
    /// No delay, no loss: packets arrive on the receiver's next update.
    pub const PERFECT: NetworkConditions = NetworkConditions {
        latency: Duration::ZERO,
        jitter: Duration::ZERO,
        loss: 0.0,
        duplicate: 0.0,
        reorder: 0.0,
    };

    /// Whether these conditions change nothing.
    pub fn is_perfect(&self) -> bool {
        *self == Self::PERFECT
    }
}

/// The extra delay a reordered packet gets: about the time a route change adds.
pub const REORDER_DELAY: Duration = Duration::from_millis(50);

impl Default for NetworkConditions {
    fn default() -> Self {
        Self::PERFECT
    }
}

/// SplitMix64: small, seedable and the same everywhere.
#[derive(Debug, Clone)]
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in `[-1, 1)`.
    fn signed_unit(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }

    fn chance(&mut self, probability: f32) -> bool {
        probability > 0.0 && self.unit() < probability
    }
}

#[derive(Debug)]
struct Delayed<T> {
    deliver_at: Duration,
    /// Breaks ties between packets due at the same time: first in, first out.
    order: u64,
    packet: T,
}

impl<T> PartialEq for Delayed<T> {
    fn eq(&self, other: &Self) -> bool {
        self.deliver_at == other.deliver_at && self.order == other.order
    }
}

impl<T> Eq for Delayed<T> {}

impl<T> PartialOrd for Delayed<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T> Ord for Delayed<T> {
    /// Reversed, so the binary heap pops the earliest packet first.
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .deliver_at
            .cmp(&self.deliver_at)
            .then_with(|| other.order.cmp(&self.order))
    }
}

/// A queue of packets that applies [`NetworkConditions`] on their way through.
///
/// [`push`](Self::push) a packet at the time it was sent and [`pop_ready`](Self::pop_ready)
/// the ones whose time has come. Both take the current time from the caller.
#[derive(Debug)]
pub struct Conditioner<T = Vec<u8>> {
    conditions: NetworkConditions,
    rng: Rng,
    queue: BinaryHeap<Delayed<T>>,
    next_order: u64,
    dropped: u64,
}

impl<T: Clone> Conditioner<T> {
    /// A conditioner whose random choices follow `seed`.
    pub fn new(conditions: NetworkConditions, seed: u64) -> Self {
        Self {
            conditions,
            rng: Rng(seed),
            queue: BinaryHeap::new(),
            next_order: 0,
            dropped: 0,
        }
    }

    pub fn conditions(&self) -> NetworkConditions {
        self.conditions
    }

    /// Changes the conditions for packets pushed from now on.
    pub fn set_conditions(&mut self, conditions: NetworkConditions) {
        self.conditions = conditions;
    }

    /// Packets waiting to be delivered.
    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// Packets lost so far.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Hands a packet sent at `now` to the link.
    pub fn push(&mut self, now: Duration, packet: T) {
        let conditions = self.conditions;
        if self.rng.chance(conditions.loss) {
            self.dropped += 1;
            return;
        }
        let copies = 1 + usize::from(self.rng.chance(conditions.duplicate));
        let mut packet = Some(packet);
        for copy in 0..copies {
            let mut deliver_at = now + self.delay();
            if self.rng.chance(conditions.reorder) {
                deliver_at += REORDER_DELAY;
            }
            let payload = if copy + 1 < copies {
                packet
                    .clone()
                    .expect("the packet is taken only by the last copy")
            } else {
                packet.take().expect("one packet per push")
            };
            let item = self.delayed(deliver_at, payload);
            self.queue.push(item);
        }
    }

    /// The next packet due by `now`, if any.
    pub fn pop_ready(&mut self, now: Duration) -> Option<T> {
        if self.queue.peek()?.deliver_at > now {
            return None;
        }
        self.queue.pop().map(|item| item.packet)
    }

    fn delay(&mut self) -> Duration {
        let conditions = self.conditions;
        if conditions.jitter.is_zero() {
            return conditions.latency;
        }
        let jitter = conditions.jitter.as_secs_f64() * f64::from(self.rng.signed_unit());
        Duration::from_secs_f64((conditions.latency.as_secs_f64() + jitter).max(0.0))
    }

    fn delayed(&mut self, deliver_at: Duration, packet: T) -> Delayed<T> {
        let order = self.next_order;
        self.next_order += 1;
        Delayed {
            deliver_at,
            order,
            packet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    fn run(conditions: NetworkConditions, seed: u64, count: u32) -> Vec<(Duration, u32)> {
        let mut link = Conditioner::new(conditions, seed);
        let mut arrivals = Vec::new();
        // One packet per millisecond, then drain.
        for tick in 0..count + 1000 {
            let now = MS * tick;
            if tick < count {
                link.push(now, tick);
            }
            while let Some(packet) = link.pop_ready(now) {
                arrivals.push((now, packet));
            }
        }
        arrivals
    }

    #[test]
    fn perfect_delivers_in_order_at_once() {
        let arrivals = run(NetworkConditions::PERFECT, 1, 50);
        assert_eq!(arrivals.len(), 50);
        for (i, (at, packet)) in arrivals.iter().enumerate() {
            assert_eq!(*packet, i as u32);
            assert_eq!(*at, MS * (i as u32));
        }
    }

    #[test]
    fn latency_and_jitter_delay_every_packet() {
        let conditions = NetworkConditions {
            latency: Duration::from_millis(100),
            jitter: Duration::from_millis(20),
            ..NetworkConditions::PERFECT
        };
        let arrivals = run(conditions, 7, 200);
        assert_eq!(arrivals.len(), 200);
        let mut spread = false;
        for (at, packet) in &arrivals {
            let delay = *at - MS * *packet;
            assert!((80..=120).contains(&delay.as_millis()), "delay {delay:?}");
            spread |= delay != Duration::from_millis(100);
        }
        assert!(spread, "jitter changes the delay");
    }

    #[test]
    fn loss_drops_about_the_given_share() {
        let conditions = NetworkConditions {
            loss: 0.25,
            ..NetworkConditions::PERFECT
        };
        let arrivals = run(conditions, 3, 2000);
        let lost = 2000 - arrivals.len();
        assert!((400..=600).contains(&lost), "lost {lost} of 2000");
    }

    #[test]
    fn duplicates_arrive_twice() {
        let conditions = NetworkConditions {
            duplicate: 0.5,
            ..NetworkConditions::PERFECT
        };
        let arrivals = run(conditions, 5, 1000);
        assert!(
            (1400..=1600).contains(&arrivals.len()),
            "{} arrivals",
            arrivals.len()
        );
        let mut sorted: Vec<u32> = arrivals.iter().map(|(_, p)| *p).collect();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), 1000, "nothing lost");
    }

    #[test]
    fn reordered_packets_are_overtaken() {
        let conditions = NetworkConditions {
            reorder: 0.1,
            ..NetworkConditions::PERFECT
        };
        let arrivals = run(conditions, 11, 500);
        assert_eq!(arrivals.len(), 500, "nothing lost");
        let late = arrivals
            .iter()
            .filter(|(at, packet)| *at == MS * *packet + REORDER_DELAY)
            .count();
        assert!((25..=75).contains(&late), "{late} late packets");
        let order: Vec<u32> = arrivals.iter().map(|(_, p)| *p).collect();
        assert!(order.windows(2).any(|w| w[0] > w[1]), "out of order");
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..500).collect::<Vec<_>>());
    }

    #[test]
    fn a_reordered_packet_arrives_after_the_delay() {
        let mut link = Conditioner::new(
            NetworkConditions {
                reorder: 1.0,
                ..NetworkConditions::PERFECT
            },
            1,
        );
        link.push(Duration::ZERO, 1u32);
        assert_eq!(link.pending(), 1);
        assert_eq!(link.pop_ready(REORDER_DELAY - MS), None);
        assert_eq!(link.pop_ready(REORDER_DELAY), Some(1));
        assert_eq!(link.pending(), 0);
    }

    #[test]
    fn the_same_seed_gives_the_same_run() {
        let conditions = NetworkConditions {
            latency: Duration::from_millis(30),
            jitter: Duration::from_millis(10),
            loss: 0.1,
            duplicate: 0.1,
            reorder: 0.1,
        };
        assert_eq!(run(conditions, 42, 300), run(conditions, 42, 300));
        assert_ne!(run(conditions, 42, 300), run(conditions, 43, 300));
    }
}
