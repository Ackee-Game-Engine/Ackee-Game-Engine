//! Voice limits and virtual voices (Phase 40d).
//!
//! A sound container's voices are kept in a table on the calling thread, each with its group
//! (the container), its group's voice limit, a priority and when it started on the record's
//! clock ([`crate::Audio::advance`]). A voice is **real** (mixed) or **virtual**: kept in time,
//! so it knows how far into its file it would be, but not mixed. Whenever the table changes:
//!
//! 1. A group with more real voices than its limit makes its lowest-priority real voice virtual
//!    (the oldest of equals, then the lowest handle), until it fits; the same for the table as
//!    a whole against [`Voices::max_real`].
//! 2. A virtual voice comes back, at the place in its file it has reached, when there is room
//!    for it in its group and in the table, highest priority first (the newest of equals); or in
//!    place of a real voice of strictly lower priority, which goes virtual.
//!
//! A voice that is not a loop ends when its file would have ended at its pitch, real or not,
//! so a virtual footstep that would be over by the time there is room never comes back. All of
//! it is ordered by numbers and handles, so it is the same on every machine and with no device.

use std::collections::BTreeMap;

use crate::SoundHandle;

/// One voice in the table.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceEntry {
    /// Which container it came from, and that container's limit on real voices.
    pub group: u32,
    pub limit: u32,
    /// Higher keeps playing.
    pub priority: u8,
    /// When it started, on the record's clock.
    pub start: f64,
    /// Its file's length in seconds at its own pitch of 1.
    pub length: f64,
    pub pitch: f32,
    pub looping: bool,
    pub real: bool,
}

impl VoiceEntry {
    /// How far into its file it is at `now`, in the file's seconds.
    pub fn offset(&self, now: f64) -> f64 {
        let at = (now - self.start).max(0.0) * f64::from(self.pitch.max(1.0e-3));
        if self.looping && self.length > 0.0 {
            at % self.length
        } else {
            at
        }
    }

    /// Whether it has played to its end by `now`.
    pub fn ended(&self, now: f64) -> bool {
        !self.looping
            && (now - self.start).max(0.0) * f64::from(self.pitch.max(1.0e-3)) >= self.length
    }
}

/// What a change to the table means for the device.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoiceChange {
    /// Stop mixing it.
    Virtual(SoundHandle),
    /// Play it again from this many seconds into its file.
    Real(SoundHandle, f64),
}

/// The table.
#[derive(Debug, Clone, PartialEq)]
pub struct Voices {
    entries: BTreeMap<SoundHandle, VoiceEntry>,
    /// The most real voices at once, over every container.
    pub max_real: u32,
}

/// Real voices at once over every container, unless a project says otherwise.
pub const DEFAULT_MAX_REAL: u32 = 64;

impl Default for Voices {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            max_real: DEFAULT_MAX_REAL,
        }
    }
}

/// Orders voices for going virtual: lowest priority, then oldest, then lowest handle first.
fn victim_key(handle: SoundHandle, entry: &VoiceEntry) -> (u8, f64, SoundHandle) {
    (entry.priority, entry.start, handle)
}

impl Voices {
    pub fn get(&self, handle: SoundHandle) -> Option<&VoiceEntry> {
        self.entries.get(&handle)
    }

    pub fn contains(&self, handle: SoundHandle) -> bool {
        self.entries.contains_key(&handle)
    }

    /// The voices, by handle.
    pub fn iter(&self) -> impl Iterator<Item = (SoundHandle, &VoiceEntry)> {
        self.entries.iter().map(|(h, e)| (*h, e))
    }

    pub fn real_count(&self) -> usize {
        self.entries.values().filter(|e| e.real).count()
    }

    /// Adds a voice, real; [`Voices::settle`] decides whether it stays so.
    pub fn add(&mut self, handle: SoundHandle, mut entry: VoiceEntry) {
        entry.real = true;
        self.entries.insert(handle, entry);
    }

    /// Takes a voice out (stopped); whether it was there.
    pub fn remove(&mut self, handle: SoundHandle) -> bool {
        self.entries.remove(&handle).is_some()
    }

    /// Takes out the voices that have ended by `now`, and gives their handles.
    pub fn end(&mut self, now: f64) -> Vec<SoundHandle> {
        let ended: Vec<SoundHandle> = self
            .entries
            .iter()
            .filter(|(_, e)| e.ended(now))
            .map(|(h, _)| *h)
            .collect();
        for handle in &ended {
            self.entries.remove(handle);
        }
        ended
    }

    fn group_real(&self, group: u32) -> usize {
        self.entries
            .values()
            .filter(|e| e.real && e.group == group)
            .count()
    }

    /// The real voice to make virtual among those `in_set` takes.
    fn lowest_real(&self, in_set: impl Fn(&VoiceEntry) -> bool) -> Option<SoundHandle> {
        self.entries
            .iter()
            .filter(|(_, e)| e.real && in_set(e))
            .min_by(|(ha, a), (hb, b)| {
                let (pa, sa, ha) = victim_key(**ha, a);
                let (pb, sb, hb) = victim_key(**hb, b);
                pa.cmp(&pb).then(sa.total_cmp(&sb)).then(ha.cmp(&hb))
            })
            .map(|(h, _)| *h)
    }

    fn set_real(&mut self, handle: SoundHandle, real: bool) {
        if let Some(entry) = self.entries.get_mut(&handle) {
            entry.real = real;
        }
    }

    /// Enforces the limits and brings back what fits, as the module says; gives what changed,
    /// in the order it changed.
    pub fn settle(&mut self, now: f64) -> Vec<VoiceChange> {
        let mut changes = Vec::new();
        // 1. Over a group's limit or the table's, the lowest goes virtual.
        let groups: std::collections::BTreeSet<u32> =
            self.entries.values().map(|e| e.group).collect();
        for group in groups {
            let limit = self
                .entries
                .values()
                .find(|e| e.group == group)
                .map_or(u32::MAX, |e| e.limit) as usize;
            while self.group_real(group) > limit {
                let Some(victim) = self.lowest_real(|e| e.group == group) else {
                    break;
                };
                self.set_real(victim, false);
                changes.push(VoiceChange::Virtual(victim));
            }
        }
        while self.real_count() > self.max_real as usize {
            let Some(victim) = self.lowest_real(|_| true) else {
                break;
            };
            self.set_real(victim, false);
            changes.push(VoiceChange::Virtual(victim));
        }
        // 2. Virtual voices come back, highest priority first, newest of equals.
        let mut waiting: Vec<(SoundHandle, VoiceEntry)> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.real && !e.ended(now))
            .map(|(h, e)| (*h, *e))
            .collect();
        waiting.sort_by(|(ha, a), (hb, b)| {
            b.priority
                .cmp(&a.priority)
                .then(b.start.total_cmp(&a.start))
                .then(hb.cmp(ha))
        });
        for (handle, entry) in waiting {
            let group_room = self.group_real(entry.group) < entry.limit as usize;
            let table_room = self.real_count() < self.max_real as usize;
            // A place to take where there is no room: the lowest real voice of strictly lower
            // priority in whichever set is full.
            let displace = match (group_room, table_room) {
                (true, true) => None,
                (false, _) => self.lowest_real(|e| e.group == entry.group),
                (true, false) => self.lowest_real(|_| true),
            };
            match displace {
                None => {}
                Some(victim)
                    if self
                        .entries
                        .get(&victim)
                        .is_some_and(|v| v.priority < entry.priority) =>
                {
                    self.set_real(victim, false);
                    changes.push(VoiceChange::Virtual(victim));
                    // The table may still be full where the group was not, or the other way.
                    if self.group_real(entry.group) >= entry.limit as usize
                        || self.real_count() >= self.max_real as usize
                    {
                        continue;
                    }
                }
                Some(_) => continue,
            }
            self.set_real(handle, true);
            changes.push(VoiceChange::Real(handle, entry.offset(now)));
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(group: u32, limit: u32, priority: u8, start: f64, length: f64) -> VoiceEntry {
        VoiceEntry {
            group,
            limit,
            priority,
            start,
            length,
            pitch: 1.0,
            looping: false,
            real: true,
        }
    }

    #[test]
    fn past_the_limit_the_lowest_goes_virtual_and_comes_back_in_time() {
        let mut voices = Voices::default();
        voices.add(SoundHandle(1), voice(7, 2, 50, 0.0, 4.0));
        voices.add(SoundHandle(2), voice(7, 2, 80, 0.5, 4.0));
        assert!(voices.settle(0.5).is_empty());
        // A third, of the lowest priority, at once goes virtual; the first stays.
        voices.add(SoundHandle(3), voice(7, 2, 50, 1.0, 4.0));
        let changes = voices.settle(1.0);
        assert_eq!(
            changes,
            [VoiceChange::Virtual(SoundHandle(1))],
            "the oldest of equals"
        );
        assert!(voices.get(SoundHandle(3)).unwrap().real);
        // The second is stopped at 2 s: the first, virtual all the while, comes back where it
        // would have been, two seconds into its file.
        voices.remove(SoundHandle(2));
        let back = voices.settle(2.0);
        assert_eq!(back, [VoiceChange::Real(SoundHandle(1), 2.0)], "in time");
    }

    #[test]
    fn a_virtual_voice_that_would_have_ended_never_comes_back() {
        let mut voices = Voices::default();
        voices.add(SoundHandle(1), voice(1, 1, 10, 0.0, 1.0));
        voices.add(SoundHandle(2), voice(1, 1, 90, 0.2, 5.0));
        assert_eq!(voices.settle(0.2), [VoiceChange::Virtual(SoundHandle(1))]);
        assert_eq!(voices.end(1.0), [SoundHandle(1)], "over by its own clock");
        voices.remove(SoundHandle(2));
        assert!(voices.settle(1.5).is_empty());
    }

    #[test]
    fn a_higher_priority_voice_takes_the_place_of_a_lower_one() {
        let mut voices = Voices {
            max_real: 2,
            ..Voices::default()
        };
        voices.add(SoundHandle(1), voice(1, 8, 10, 0.0, 9.0));
        voices.add(SoundHandle(2), voice(2, 8, 20, 0.0, 9.0));
        voices.add(SoundHandle(3), voice(3, 8, 200, 1.0, 9.0));
        assert_eq!(voices.settle(1.0), [VoiceChange::Virtual(SoundHandle(1))]);
        // Pitch counts: a voice at twice its pitch is twice as far in.
        let mut fast = voice(4, 8, 250, 1.0, 9.0);
        fast.pitch = 2.0;
        voices.add(SoundHandle(4), fast);
        assert_eq!(voices.settle(2.0), [VoiceChange::Virtual(SoundHandle(2))]);
        voices.remove(SoundHandle(3));
        assert_eq!(voices.settle(3.0), [VoiceChange::Real(SoundHandle(2), 3.0)]);
        assert_eq!(voices.get(SoundHandle(4)).unwrap().offset(3.0), 4.0);
    }

    #[test]
    fn a_loop_wraps_its_offset_and_never_ends() {
        let mut entry = voice(1, 1, 1, 0.0, 2.0);
        entry.looping = true;
        assert_eq!(entry.offset(5.0), 1.0);
        assert!(!entry.ended(100.0));
    }
}
