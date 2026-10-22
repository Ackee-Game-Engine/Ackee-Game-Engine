//! The decoded-sound cache and its budget.
//!
//! Decoding is the expensive part of playing a sound, so a decoded clip is kept and handed
//! out again the next time the same file is asked for. Kept forever, though, a level's worth
//! of ambience beds is tens of megabytes of `f32` frames that nothing will ask for again, so
//! the cache has a size in bytes and drops the entries that have gone longest unused once it
//! is over.
//!
//! One thing is never dropped: a clip a loop is still playing. The loop would have to decode
//! it again the moment its volume changed, and it is by definition in use. Everything else,
//! including the clip that was just asked for, can go — a single file larger than the whole
//! budget is handed out and then evicted straight away, which is the right answer, because it
//! plays and it does not push everything else out on the way.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use kira::Frame;
use kira::sound::static_sound::StaticSoundData;

/// 64 MiB of decoded frames: about six minutes of 44.1 kHz stereo.
pub const DEFAULT_CACHE_BUDGET: usize = 64 * 1024 * 1024;

/// How much memory a decoded clip holds, which is its frames (the rest is a handful of
/// settings and an `Arc`).
fn sound_bytes(data: &StaticSoundData) -> usize {
    data.frames.len() * size_of::<Frame>()
}

#[derive(Debug)]
struct Entry {
    data: StaticSoundData,
    bytes: usize,
    /// The value of the cache's clock when this entry was last handed out.
    used: u64,
}

/// Decoded sounds by path, under a budget in bytes.
#[derive(Debug)]
pub struct SoundCache {
    budget: usize,
    bytes: usize,
    clock: u64,
    entries: HashMap<PathBuf, Entry>,
}

impl SoundCache {
    pub fn new(budget: usize) -> Self {
        Self {
            budget,
            bytes: 0,
            clock: 0,
            entries: HashMap::new(),
        }
    }

    /// The decoded clip for `path`, decoding it with `load` if it is not already here.
    ///
    /// `pinned` are the files loops are playing right now; they are never evicted. The clip
    /// being returned may be, if it alone is over the budget: the caller already has it.
    pub fn get_or_load<E>(
        &mut self,
        path: &Path,
        pinned: &HashSet<PathBuf>,
        load: impl FnOnce(&Path) -> Result<StaticSoundData, E>,
    ) -> Result<StaticSoundData, E> {
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(path) {
            entry.used = self.clock;
            return Ok(entry.data.clone());
        }
        let data = load(path)?;
        let bytes = sound_bytes(&data);
        self.bytes += bytes;
        self.entries.insert(
            path.to_path_buf(),
            Entry {
                data: data.clone(),
                bytes,
                used: self.clock,
            },
        );
        self.evict(pinned);
        Ok(data)
    }

    /// Drops the least recently used entries until the budget is met, skipping the clips
    /// `pinned` loops are playing.
    fn evict(&mut self, pinned: &HashSet<PathBuf>) {
        while self.bytes > self.budget {
            let victim = self
                .entries
                .iter()
                .filter(|(path, _)| !pinned.contains(*path))
                .min_by_key(|(_, entry)| entry.used)
                .map(|(path, _)| path.clone());
            let Some(victim) = victim else { return };
            if let Some(entry) = self.entries.remove(&victim) {
                self.bytes -= entry.bytes;
            }
        }
    }
}

impl SoundCache {
    /// Whether `path` is decoded and kept.
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }
}

/// What the tests look at: the budget is an invariant of the cache, not of anything the crate
/// hands out, so it is checked from inside.
#[cfg(test)]
impl SoundCache {
    /// How many bytes of decoded frames the cache is holding.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip of `frames` silent frames, with no device and no file.
    fn clip(frames: usize) -> StaticSoundData {
        StaticSoundData {
            sample_rate: 44_100,
            frames: vec![Frame::ZERO; frames].into(),
            settings: Default::default(),
            slice: None,
        }
    }

    fn load(frames: usize) -> impl FnOnce(&Path) -> Result<StaticSoundData, ()> {
        move |_| Ok(clip(frames))
    }

    #[test]
    fn a_second_ask_does_not_decode_again() {
        let mut cache = SoundCache::new(DEFAULT_CACHE_BUDGET);
        let pinned = HashSet::new();
        cache
            .get_or_load(Path::new("a.wav"), &pinned, load(100))
            .unwrap();
        cache
            .get_or_load(Path::new("a.wav"), &pinned, |_| -> Result<_, ()> {
                panic!("the cache decoded a.wav twice")
            })
            .unwrap();
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 100 * size_of::<Frame>());
    }

    #[test]
    fn the_budget_drops_the_least_recently_used() {
        // Room for two clips of a hundred frames, not three.
        let mut cache = SoundCache::new(250 * size_of::<Frame>());
        let pinned = HashSet::new();
        for name in ["a.wav", "b.wav"] {
            cache
                .get_or_load(Path::new(name), &pinned, load(100))
                .unwrap();
        }
        // Touching `a` makes `b` the oldest.
        cache
            .get_or_load(Path::new("a.wav"), &pinned, load(100))
            .unwrap();
        cache
            .get_or_load(Path::new("c.wav"), &pinned, load(100))
            .unwrap();
        assert!(cache.contains(Path::new("a.wav")));
        assert!(cache.contains(Path::new("c.wav")));
        assert!(!cache.contains(Path::new("b.wav")), "b was the oldest");
        assert_eq!(cache.bytes(), 200 * size_of::<Frame>());
    }

    #[test]
    fn a_clip_a_loop_is_playing_survives_the_budget() {
        let mut cache = SoundCache::new(150 * size_of::<Frame>());
        let pinned: HashSet<PathBuf> = ["rain.ogg"].iter().map(PathBuf::from).collect();
        cache
            .get_or_load(Path::new("rain.ogg"), &pinned, load(100))
            .unwrap();
        cache
            .get_or_load(Path::new("step.wav"), &pinned, load(100))
            .unwrap();
        assert!(cache.contains(Path::new("rain.ogg")), "the loop is playing");
        assert!(!cache.contains(Path::new("step.wav")), "the one-shot went");
    }

    #[test]
    fn a_clip_larger_than_the_budget_plays_and_leaves() {
        let mut cache = SoundCache::new(10 * size_of::<Frame>());
        let pinned = HashSet::new();
        let data = cache
            .get_or_load(Path::new("huge.wav"), &pinned, load(1000))
            .unwrap();
        assert_eq!(data.frames.len(), 1000, "it is still handed out");
        assert!(cache.is_empty(), "and not kept");
        assert_eq!(cache.bytes(), 0);
    }
}
