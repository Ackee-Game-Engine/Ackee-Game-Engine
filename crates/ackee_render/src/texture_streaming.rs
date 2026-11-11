//! Texture streaming's decisions (Phase 28i, [ADR 0068](../../../docs/adr/0068-texture-streaming.md)):
//! which levels of which texture are resident, under a budget in bytes.
//!
//! A streamed texture is a real wgpu texture holding a contiguous run of its levels, from its
//! resident **top** down to 1×1. wgpu has no sparse textures and no way to make a level of a
//! live texture appear or disappear, so a change of residency is a new texture holding the new
//! run, swapped in under the same handle (the renderer does that, `Renderer::apply_texture_residency`).
//! The levels at most 128 texels a side -- the **tail** -- are always resident, so a material
//! always has something to sample.
//!
//! What a texture wants comes from the frames. The material shaders write, per texture, the
//! finest level any of the main camera's pixels sampled (`common/material.wgsl`,
//! `texture_feedback`), into a buffer that is read back two frames later; [`TextureStreamer`]
//! turns that into reads and evictions:
//!
//! - **Reads** go to the texture that is furthest from what it wants, weighted by how often the
//!   recent frames saw it (deficit times coverage, ties by slot), within a cap on reads in
//!   flight and on the bytes started each update. A texture has to want a finer level for two
//!   updates running before it is read (hysteresis), so one stray frame does not load
//!   megabytes.
//! - **Evictions** take one level at a time: first levels finer than their texture now wants,
//!   then the least recently seen texture's top level. A texture's tail is never evicted.
//! - **The budget** counts what is resident, what is being read and what has been read and
//!   waits for its swap.
//!
//! Like [`crate::virtual_geometry::PageStreamer`] it is deliberately free of wgpu: it deals in
//! slots, levels and bytes, and the renderer does the GPU work. Every decision walks slots in
//! order and breaks ties by slot, so the same feedback gives the same residency however a run
//! was scheduled, which is what lets a fixed-step run reproduce itself (with
//! `Renderer::set_deterministic_streaming`, the reads are waited for in the update that starts
//! them, so they land on the same frame every run).

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_asset::StreamedTexture;
use ackee_vfs::Pending;

/// A texture's index in the streamer, which is also its word in the feedback buffer.
pub(crate) type Slot = u32;

/// How the feedback buffer says "the finest level a pixel sampled": `32 - level`, so that the
/// largest value is the finest level and `atomicMax` keeps it, and 0 is "not seen at all".
/// Must match `common/material.wgsl`.
pub(crate) const FEEDBACK_LEVELS: u32 = 32;

/// The most textures the feedback buffer has a word for. A streamed texture past it is drawn
/// at its full residency rather than streamed (the renderer never registers it).
pub(crate) const MAX_STREAMED_TEXTURES: u32 = 1 << 16;

/// What streaming may do in one update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextureStreamingSettings {
    /// What every streamed texture's resident levels, the reads in flight and the reads
    /// waiting for their swap may come to, in bytes.
    pub budget_bytes: u64,
    /// Reads in flight at once.
    pub max_pending_reads: u32,
    /// Bytes of reads one update may start.
    pub max_read_bytes: u64,
    /// Textures one update may swap: each is a new texture, a copy of its kept levels and the
    /// materials that sample it rebuilt.
    pub max_swaps: u32,
    /// Updates running a texture has to want a finer level before it is read.
    pub promote_after: u32,
}

impl TextureStreamingSettings {
    pub fn with_budget(budget_bytes: u64) -> Self {
        Self {
            budget_bytes,
            max_pending_reads: 16,
            max_read_bytes: 48 << 20,
            max_swaps: 16,
            promote_after: 2,
        }
    }
}

/// What the streamer knows of a texture: its levels and what each costs on the GPU.
#[derive(Debug, Clone)]
pub(crate) struct StreamedInfo {
    /// Bytes each level takes on the GPU, level 0 first, down to 1×1.
    pub level_bytes: Vec<u64>,
    /// The first level of the tail, which is always resident.
    pub tail: u32,
    /// The finest level this texture may ever have: 0, or what the device's size limit and
    /// the scalability's `texture_quality` leave of it.
    pub floor: u32,
    /// How strongly its wants count against other textures': 16 for an ungrouped texture, and
    /// sixteenths of its group's `priority` for one in a texture group (Phase 75c).
    pub weight: u32,
}

impl StreamedInfo {
    /// Bytes of the levels `top` down to 1×1.
    pub fn bytes_from(&self, top: u32) -> u64 {
        self.level_bytes[top as usize..].iter().sum()
    }

    /// Bytes of the levels `from` up to but not including `to`.
    fn bytes_between(&self, from: u32, to: u32) -> u64 {
        self.level_bytes[from as usize..to as usize].iter().sum()
    }
}

/// A change of residency for the renderer to make: `slot`'s texture becomes one holding the
/// levels `top` down to 1×1. `levels` are the ones it did not hold before, read for it, finest
/// first; an eviction has none, and keeps a run of the levels it had.
#[derive(Debug)]
pub(crate) struct Swap {
    pub slot: Slot,
    pub top: u32,
    pub levels: Vec<(u32, Vec<u8>)>,
}

/// A read in flight: levels `top` up to the resident top when it started.
struct Reading {
    top: u32,
    bytes: u64,
    pending: Pending<Result<Vec<Vec<u8>>, String>>,
}

/// A read that has arrived and waits for its swap.
struct Ready {
    top: u32,
    bytes: u64,
    levels: Vec<Vec<u8>>,
}

struct Entry {
    info: StreamedInfo,
    source: Arc<StreamedTexture>,
    /// The top level the GPU texture holds now.
    resident: u32,
    /// The top level it will hold once the evictions decided for it are swapped in.
    planned: u32,
    /// The finest level the frames asked for, in `floor..=tail`.
    wanted: u32,
    /// The update it was last seen in, 0 for never.
    last_seen: u64,
    /// One bit per recent update with feedback, set where it was seen: the newest is bit 0.
    seen_bits: u8,
    /// Updates running it has wanted a finer level than it has or is reading.
    streak: u32,
    reading: Option<Reading>,
    ready: Option<Ready>,
    /// A read failed: warned once, and not read again.
    failed: bool,
}

impl Entry {
    /// How many of the recent updates saw it.
    fn coverage(&self) -> u32 {
        self.seen_bits.count_ones()
    }

    /// The top level it is or will be at, counting what is being read.
    fn target(&self) -> u32 {
        match (&self.ready, &self.reading) {
            (Some(ready), _) => ready.top,
            (None, Some(reading)) => reading.top,
            (None, None) => self.planned,
        }
    }

    /// What the budget counts for it.
    fn committed(&self) -> u64 {
        self.info.bytes_from(self.planned)
            + self.reading.as_ref().map_or(0, |r| r.bytes)
            + self.ready.as_ref().map_or(0, |r| r.bytes)
    }

    fn busy(&self) -> bool {
        self.reading.is_some() || self.ready.is_some()
    }
}

/// Counters for the stats and the tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct StreamingCounters {
    pub reads_started: u64,
    pub levels_read: u64,
    pub bytes_read: u64,
    pub swaps: u64,
    pub evictions: u64,
}

/// Keeps the levels the frames want of every streamed texture resident, within a budget.
pub(crate) struct TextureStreamer {
    entries: BTreeMap<Slot, Entry>,
    /// Slots given back, lowest reused first.
    free: Vec<Slot>,
    next: Slot,
    settings: TextureStreamingSettings,
    update: u64,
    counters: StreamingCounters,
}

impl std::fmt::Debug for TextureStreamer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextureStreamer")
            .field("textures", &self.entries.len())
            .field("settings", &self.settings)
            .field("update", &self.update)
            .finish_non_exhaustive()
    }
}

impl TextureStreamer {
    pub fn new(settings: TextureStreamingSettings) -> Self {
        Self {
            entries: BTreeMap::new(),
            free: Vec::new(),
            next: 0,
            settings,
            update: 0,
            counters: StreamingCounters::default(),
        }
    }

    pub fn settings(&self) -> TextureStreamingSettings {
        self.settings
    }

    /// Takes a new budget (or caps), keeping what is resident; the next update evicts down to
    /// it.
    pub fn set_settings(&mut self, settings: TextureStreamingSettings) {
        self.settings = settings;
    }

    /// Registers a texture whose GPU texture holds its tail (and anything finer down to
    /// `resident`), and returns its slot. `None` when the feedback buffer has no word left.
    pub fn add(
        &mut self,
        info: StreamedInfo,
        source: Arc<StreamedTexture>,
        resident: u32,
    ) -> Option<Slot> {
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None if self.next < MAX_STREAMED_TEXTURES => {
                self.next += 1;
                self.next - 1
            }
            None => return None,
        };
        let resident = resident.clamp(info.floor, info.tail);
        self.entries.insert(
            slot,
            Entry {
                wanted: info.tail,
                info,
                source,
                resident,
                planned: resident,
                last_seen: 0,
                seen_bits: 0,
                streak: 0,
                reading: None,
                ready: None,
                failed: false,
            },
        );
        Some(slot)
    }

    /// Forgets a texture (it was freed or replaced); a read in flight for it is dropped.
    pub fn remove(&mut self, slot: Slot) {
        if self.entries.remove(&slot).is_some() {
            self.free.push(slot);
            // Lowest first, so a scene loaded twice gets the same slots.
            self.free.sort_unstable_by(|a, b| b.cmp(a));
        }
    }

    /// Slots ever handed out: how many words of the feedback buffer are in use.
    pub fn slot_span(&self) -> u32 {
        self.next
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// The top level a texture's GPU texture holds.
    #[cfg(test)]
    pub fn resident_top(&self, slot: Slot) -> Option<u32> {
        self.entries.get(&slot).map(|entry| entry.resident)
    }

    /// The finest level the frames asked of a texture.
    pub fn wanted(&self, slot: Slot) -> Option<u32> {
        self.entries.get(&slot).map(|entry| entry.wanted)
    }

    /// Bytes of every streamed texture's resident levels, as the GPU holds them now.
    pub fn resident_bytes(&self) -> u64 {
        self.entries
            .values()
            .map(|entry| entry.info.bytes_from(entry.resident))
            .sum()
    }

    /// What the budget counts: the resident levels as they will be after the evictions
    /// decided, the reads in flight and the reads waiting for their swap.
    pub fn committed_bytes(&self) -> u64 {
        self.entries.values().map(Entry::committed).sum()
    }

    /// Reads in flight.
    pub fn pending_reads(&self) -> usize {
        self.entries
            .values()
            .filter(|e| e.reading.is_some())
            .count()
    }

    /// Whether anything is in flight or waiting: a read, a read's swap, or an eviction's swap.
    pub fn is_busy(&self) -> bool {
        self.entries
            .values()
            .any(|e| e.busy() || e.planned != e.resident)
    }

    /// Whether every texture the last feedback saw has what it wants -- or as much of it as
    /// the budget allows, counting what it could take from textures seen less recently -- with
    /// nothing left to read, evict or swap. A texture out of view is settled whatever it has:
    /// nothing reads levels for what no frame is sampling.
    pub fn is_settled(&self) -> bool {
        if self.is_busy() {
            return false;
        }
        let committed = self.committed_bytes();
        let budget = self.settings.budget_bytes;
        let evictable = self.evictable();
        self.entries.values().all(|entry| {
            entry.failed
                || entry.seen_bits & 1 == 0
                || entry.resident <= entry.wanted
                // Wants more, and not even the next level fits.
                || committed.saturating_sub(evictable.bytes(entry.last_seen))
                    + entry.info.level_bytes[entry.resident as usize - 1]
                    > budget
        })
    }

    pub fn counters(&self) -> StreamingCounters {
        self.counters
    }

    /// Advances streaming by one frame's feedback (`None` where no readback arrived this
    /// update): takes the reads that finished, decides evictions and reads, and returns the
    /// swaps the renderer must make now, at most [`TextureStreamingSettings::max_swaps`].
    ///
    /// With `wait`, every read is finished before this returns, so what a run reads lands in
    /// the update that asked for it whatever the disk and the workers did.
    pub fn update(&mut self, feedback: Option<&[u32]>, wait: bool) -> Vec<Swap> {
        self.update += 1;
        if let Some(feedback) = feedback {
            self.take_feedback(feedback);
        }
        self.finish_reads(wait);
        self.evict_to_budget(None);
        self.start_reads();
        if wait {
            self.finish_reads(true);
        }
        self.swaps(self.settings.max_swaps as usize)
    }

    /// Finishes every read in flight and returns every swap waiting, with no cap: for the tools
    /// and tests that want a settled picture now ([`crate::Renderer::settle_texture_streaming`]).
    pub fn finish(&mut self) -> Vec<Swap> {
        self.finish_reads(true);
        self.swaps(usize::MAX)
    }

    fn take_feedback(&mut self, feedback: &[u32]) {
        let update = self.update;
        for (slot, entry) in &mut self.entries {
            let word = feedback.get(*slot as usize).copied().unwrap_or(0);
            let seen = word != 0;
            entry.seen_bits = (entry.seen_bits << 1) | u8::from(seen);
            if seen {
                let level = FEEDBACK_LEVELS.saturating_sub(word.min(FEEDBACK_LEVELS));
                entry.wanted = level.clamp(entry.info.floor, entry.info.tail);
                entry.last_seen = update;
            }
            // Hysteresis: only a texture that has wanted more for long enough is read.
            if seen && entry.wanted < entry.target() {
                entry.streak += 1;
            } else if seen {
                entry.streak = 0;
            }
        }
    }

    fn finish_reads(&mut self, wait: bool) {
        for (slot, entry) in &mut self.entries {
            let Some(mut reading) = entry.reading.take() else {
                continue;
            };
            let result = match wait {
                true => wait_for(reading.pending),
                false => match reading.pending.try_take() {
                    Some(result) => result,
                    None => {
                        entry.reading = Some(reading);
                        continue;
                    }
                },
            };
            match result {
                Ok(levels) => {
                    self.counters.levels_read += levels.len() as u64;
                    self.counters.bytes_read += reading.bytes;
                    entry.ready = Some(Ready {
                        top: reading.top,
                        bytes: reading.bytes,
                        levels,
                    });
                }
                Err(error) => {
                    tracing::warn!(%error, slot, "cannot stream a texture level; it stays as it is");
                    entry.failed = true;
                }
            }
        }
    }

    /// Evicts single levels until what is committed fits the budget, or until room is made for
    /// `room` more bytes for a texture last seen at `for_seen` (which may take only levels
    /// that are not wanted, or levels of textures seen less recently than it).
    fn evict_to_budget(&mut self, room: Option<(u64, u64, Slot)>) -> bool {
        let budget = self.settings.budget_bytes;
        let (needed, for_seen, for_slot) = room.unwrap_or((0, u64::MAX, Slot::MAX));
        let mut committed = self.committed_bytes();
        while committed + needed > budget {
            // Levels finer than wanted first, then the least recently seen; ties by slot.
            let victim = self
                .entries
                .iter()
                .filter(|(slot, entry)| {
                    **slot != for_slot && !entry.busy() && entry.planned < entry.info.tail
                })
                .filter_map(|(slot, entry)| {
                    let excess = entry.planned < entry.wanted;
                    let older = entry.last_seen < for_seen;
                    (excess || older).then_some((u8::from(!excess), entry.last_seen, *slot))
                })
                .min();
            let Some((_, _, slot)) = victim else {
                return false;
            };
            let entry = self.entries.get_mut(&slot).expect("just found");
            committed -= entry.info.level_bytes[entry.planned as usize];
            entry.planned += 1;
            entry.streak = 0;
            self.counters.evictions += 1;
        }
        true
    }

    /// What [`Self::evict_to_budget`] could free, indexed by when a texture was last seen.
    fn evictable(&self) -> Evictable {
        Evictable::new(self.entries.values().filter(|entry| !entry.busy()))
    }

    fn start_reads(&mut self) {
        let settings = self.settings;
        let mut pending = self.pending_reads() as u32;
        let mut started_bytes = 0u64;
        // The furthest from what they want, weighted by how often they are seen; then the most
        // recently seen; then by slot.
        let mut candidates: Vec<(u64, u64, Slot)> = self
            .entries
            .iter()
            .filter(|(_, entry)| {
                !entry.busy()
                    && !entry.failed
                    && entry.planned == entry.resident
                    && entry.wanted < entry.resident
                    && entry.streak >= settings.promote_after
            })
            .map(|(slot, entry)| {
                let deficit = u64::from(entry.resident - entry.wanted);
                let priority = deficit
                    * u64::from(entry.coverage().max(1))
                    * u64::from(entry.info.weight.max(1));
                (priority, entry.last_seen, *slot)
            })
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
        // What is committed and what could be evicted, made again only when a read starts:
        // a frame with thousands of textures wanting more and no room for any of them looks
        // at each once, not at every texture for each.
        let mut committed = self.committed_bytes();
        let mut evictable = self.evictable();
        for (_, last_seen, slot) in candidates {
            if pending >= settings.max_pending_reads || started_bytes >= settings.max_read_bytes {
                break;
            }
            let (resident, wanted) = {
                let entry = &self.entries[&slot];
                (entry.resident, entry.wanted)
            };
            // As many of the wanted levels as fit, finest first: a texture that cannot have all
            // it wants gets as much of it as there is room for, which is at least the next
            // level up from what it has or nothing.
            let free = settings
                .budget_bytes
                .saturating_sub(committed)
                .saturating_add(evictable.bytes(last_seen));
            let info = &self.entries[&slot].info;
            let Some(top) = (wanted..resident).find(|&top| {
                let bytes = info.bytes_between(top, resident);
                bytes <= free
                    && (started_bytes + bytes <= settings.max_read_bytes || top + 1 == resident)
            }) else {
                continue;
            };
            let bytes = info.bytes_between(top, resident);
            let made_room = self.evict_to_budget(Some((bytes, last_seen, slot)));
            debug_assert!(made_room, "the room was counted before it was made");
            let entry = self.entries.get_mut(&slot).expect("a candidate");
            let bytes = entry.info.bytes_between(top, resident);
            let source = Arc::clone(&entry.source);
            entry.reading = Some(Reading {
                top,
                bytes,
                pending: ackee_vfs::spawn_blocking(move || {
                    (top..resident)
                        .map(|level| source.read_level(level as usize))
                        .collect()
                }),
            });
            entry.streak = 0;
            pending += 1;
            started_bytes += bytes;
            self.counters.reads_started += 1;
            committed = self.committed_bytes();
            evictable = self.evictable();
        }
    }

    /// The swaps due: evictions first, since they free what the reads were counted against,
    /// then the reads that arrived; each in slot order, at most `cap` of them.
    fn swaps(&mut self, cap: usize) -> Vec<Swap> {
        let mut swaps = Vec::new();
        for (slot, entry) in &mut self.entries {
            if swaps.len() >= cap {
                break;
            }
            if entry.planned != entry.resident && !entry.busy() {
                entry.resident = entry.planned;
                swaps.push(Swap {
                    slot: *slot,
                    top: entry.resident,
                    levels: Vec::new(),
                });
            }
        }
        for (slot, entry) in &mut self.entries {
            if swaps.len() >= cap {
                break;
            }
            let Some(ready) = entry.ready.take() else {
                continue;
            };
            let levels = (ready.top..).zip(ready.levels).collect();
            entry.resident = ready.top;
            entry.planned = ready.top;
            swaps.push(Swap {
                slot: *slot,
                top: ready.top,
                levels,
            });
        }
        self.counters.swaps += swaps.len() as u64;
        swaps
    }
}

/// What evictions could free for a texture last seen at a given update: every level down to its
/// tail of a texture seen less recently, and the levels finer than it wants of any other (a
/// texture that wants more than it has has none of those, so it never counts towards itself).
/// Prefix sums over the textures by when they were seen, so each question is a binary search.
struct Evictable {
    /// When each texture was last seen, in order.
    seen: Vec<u64>,
    /// The levels down to the tail of the textures before each index.
    older: Vec<u64>,
    /// The levels finer than wanted of the textures from each index on.
    excess: Vec<u64>,
}

impl Evictable {
    fn new<'a>(entries: impl Iterator<Item = &'a Entry>) -> Self {
        let mut rows: Vec<(u64, u64, u64)> = entries
            .filter(|entry| entry.planned < entry.info.tail)
            .map(|entry| {
                let whole = entry.info.bytes_between(entry.planned, entry.info.tail);
                let excess = match entry.planned < entry.wanted {
                    true => entry
                        .info
                        .bytes_between(entry.planned, entry.wanted.min(entry.info.tail)),
                    false => 0,
                };
                (entry.last_seen, whole, excess)
            })
            .collect();
        rows.sort_unstable();
        let mut older = Vec::with_capacity(rows.len() + 1);
        let mut sum = 0;
        older.push(0);
        for row in &rows {
            sum += row.1;
            older.push(sum);
        }
        let mut excess = vec![0; rows.len() + 1];
        for (i, row) in rows.iter().enumerate().rev() {
            excess[i] = excess[i + 1] + row.2;
        }
        Self {
            seen: rows.iter().map(|row| row.0).collect(),
            older,
            excess,
        }
    }

    /// Bytes evictable for a texture last seen at `for_seen`.
    fn bytes(&self, for_seen: u64) -> u64 {
        let at = self.seen.partition_point(|&seen| seen < for_seen);
        self.older[at] + self.excess[at]
    }
}

/// Waits for a read. On wasm32 reads finish on the calling thread, so they are already done.
fn wait_for(pending: Pending<Result<Vec<Vec<u8>>, String>>) -> Result<Vec<Vec<u8>>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        pending.wait()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut pending = pending;
        pending
            .try_take()
            .unwrap_or_else(|| Err("a texture read did not finish".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_asset::{CookedTexture, TextureEncoding};

    /// A `size`² BC7 texture whose levels are memory: level `l` is filled with `l`.
    fn texture(size: u32) -> Arc<StreamedTexture> {
        let levels = ackee_asset::mip_level_count(size, size) as usize;
        let cooked = CookedTexture {
            width: size,
            height: size,
            encoding: TextureEncoding::Bc7,
            levels: (0..levels)
                .map(|level| {
                    let side = (size >> level).max(1);
                    vec![level as u8; TextureEncoding::Bc7.level_bytes(side, side)]
                })
                .collect(),
        };
        Arc::new(StreamedTexture::from_cooked(&cooked, 256).expect("streams"))
    }

    fn info(source: &StreamedTexture, floor: u32) -> StreamedInfo {
        StreamedInfo {
            level_bytes: (0..source.level_count())
                .map(|level| {
                    let (w, h) = source.level_size(level);
                    source.encoding.level_bytes(w, h) as u64
                })
                .collect(),
            tail: source.streamed() as u32,
            floor,
            weight: 16,
        }
    }

    fn streamer(budget: u64) -> TextureStreamer {
        TextureStreamer::new(TextureStreamingSettings::with_budget(budget))
    }

    fn add(streamer: &mut TextureStreamer, size: u32) -> Slot {
        let source = texture(size);
        let info = info(&source, 0);
        let tail = info.tail;
        streamer.add(info, source, tail).unwrap()
    }

    /// Feedback asking each slot for a level (`None`: not seen).
    fn feedback(wants: &[Option<u32>]) -> Vec<u32> {
        wants
            .iter()
            .map(|want| want.map_or(0, |level| FEEDBACK_LEVELS - level))
            .collect()
    }

    /// Runs updates with the same feedback until nothing changes; returns every swap.
    fn run(streamer: &mut TextureStreamer, wants: &[Option<u32>], updates: usize) -> Vec<Swap> {
        let words = feedback(wants);
        let mut all = Vec::new();
        for _ in 0..updates {
            all.extend(streamer.update(Some(&words), true));
        }
        all
    }

    const MIB: u64 = 1 << 20;

    #[test]
    fn a_texture_streams_up_to_what_it_wants_after_the_hysteresis() {
        let mut s = streamer(64 * MIB);
        let slot = add(&mut s, 2048);
        assert_eq!(s.resident_top(slot), Some(4), "2048 starts at its 128 tail");
        // One frame wanting level 0 is not enough.
        let swaps = s.update(Some(&feedback(&[Some(0)])), true);
        assert!(swaps.is_empty() && s.pending_reads() == 0);
        // The second is.
        let swaps = s.update(Some(&feedback(&[Some(0)])), true);
        assert_eq!(swaps.len(), 1);
        assert_eq!((swaps[0].slot, swaps[0].top), (slot, 0));
        let levels: Vec<u32> = swaps[0].levels.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            levels,
            [0, 1, 2, 3],
            "the levels it did not have, finest first"
        );
        assert!(
            swaps[0]
                .levels
                .iter()
                .all(|(l, bytes)| bytes[0] == *l as u8)
        );
        assert_eq!(s.resident_top(slot), Some(0));
        assert_eq!(s.resident_bytes(), info(&texture(2048), 0).bytes_from(0));
        assert!(s.is_settled());
        // A frame that does not see it changes nothing.
        assert!(s.update(Some(&feedback(&[None])), true).is_empty());
        assert_eq!(s.resident_top(slot), Some(0));
    }

    #[test]
    fn the_tail_is_never_evicted_and_the_budget_holds() {
        // Room for the tails and not a level more.
        let tails: u64 = (0..4).map(|_| info(&texture(1024), 0).bytes_from(3)).sum();
        let mut s = streamer(tails);
        let slots: Vec<Slot> = (0..4).map(|_| add(&mut s, 1024)).collect();
        run(&mut s, &[Some(0); 4], 6);
        for slot in &slots {
            assert_eq!(
                s.resident_top(*slot),
                Some(3),
                "nothing above the tail fits"
            );
        }
        assert_eq!(s.resident_bytes(), tails);
        assert!(
            s.is_settled(),
            "wanting more than fits is settled, not stuck"
        );
        // A budget of nothing still keeps every tail.
        s.set_settings(TextureStreamingSettings::with_budget(0));
        assert!(run(&mut s, &[Some(0); 4], 3).is_empty());
        assert_eq!(s.resident_bytes(), tails);
    }

    #[test]
    fn least_recently_seen_textures_give_way_one_level_at_a_time() {
        let level0 = TextureEncoding::Bc7.level_bytes(1024, 1024) as u64;
        let full = info(&texture(1024), 0).bytes_from(0);
        // Room for one texture whole and the other's tail.
        let budget = full + info(&texture(1024), 0).bytes_from(3);
        let mut s = streamer(budget);
        let a = add(&mut s, 1024);
        let b = add(&mut s, 1024);
        run(&mut s, &[Some(0), None], 3);
        assert_eq!(s.resident_top(a), Some(0));
        assert_eq!(s.resident_top(b), Some(3));
        // Now only b is seen: a is the least recently seen, and gives way.
        run(&mut s, &[None, Some(0)], 6);
        assert!(s.committed_bytes() <= budget);
        assert_eq!(s.resident_top(b), Some(0), "b gets all of it");
        assert_eq!(s.resident_top(a), Some(3), "a is back to its tail");
        assert!(s.counters().evictions >= 3);
        // Evictions are one level at a time: b's levels down to 1 need half of a's top level
        // freed, and a loses that one level, not its whole chain.
        let mut s = streamer(full + info(&texture(1024), 0).bytes_from(1) - level0 / 2);
        let a = add(&mut s, 1024);
        let b = add(&mut s, 1024);
        run(&mut s, &[Some(0), None], 3);
        run(&mut s, &[None, Some(1)], 6);
        assert_eq!(s.resident_top(b), Some(1));
        assert_eq!(
            s.resident_top(a),
            Some(1),
            "a lost one level, not its whole chain"
        );
    }

    #[test]
    fn levels_no_longer_wanted_go_before_wanted_ones() {
        let one = info(&texture(1024), 0);
        let budget = one.bytes_from(0) * 2 + one.bytes_from(3);
        let mut s = streamer(budget);
        let a = add(&mut s, 1024);
        let b = add(&mut s, 1024);
        let c = add(&mut s, 1024);
        run(&mut s, &[Some(0), Some(0), None], 3);
        assert_eq!((s.resident_top(a), s.resident_top(b)), (Some(0), Some(0)));
        // a now wants only level 2 and b still wants 0: c's room comes from a's excess, even
        // though a was seen as recently as b, and only as much of it as c needs.
        run(&mut s, &[Some(2), Some(0), Some(1)], 6);
        assert_eq!(s.resident_top(b), Some(0));
        assert_eq!(s.resident_top(a), Some(1));
        assert_eq!(s.resident_top(c), Some(1));
        assert!(s.committed_bytes() <= budget);
    }

    #[test]
    fn the_largest_deficit_seen_most_often_is_read_first() {
        let mut s = TextureStreamer::new(TextureStreamingSettings {
            max_pending_reads: 1,
            ..TextureStreamingSettings::with_budget(256 * MIB)
        });
        let near = add(&mut s, 2048);
        let far = add(&mut s, 2048);
        // Both seen; `near` wants four levels more, `far` one.
        let words = feedback(&[Some(0), Some(3)]);
        s.update(Some(&words), false);
        s.update(Some(&words), true);
        assert_eq!(
            s.resident_top(near),
            Some(0),
            "the larger deficit went first"
        );
        assert_eq!(s.resident_top(far), Some(4));
        s.update(Some(&words), true);
        assert_eq!(s.resident_top(far), Some(3));
        // Equal deficits: the lower slot.
        let mut s = TextureStreamer::new(TextureStreamingSettings {
            max_pending_reads: 1,
            ..TextureStreamingSettings::with_budget(256 * MIB)
        });
        let first = add(&mut s, 2048);
        let second = add(&mut s, 2048);
        let words = feedback(&[Some(1), Some(1)]);
        s.update(Some(&words), true);
        s.update(Some(&words), true);
        assert_eq!(s.resident_top(first), Some(1));
        assert_eq!(s.resident_top(second), Some(4));
    }

    #[test]
    fn the_quality_floor_caps_what_is_read() {
        let mut s = streamer(256 * MIB);
        let source = texture(2048);
        let info = info(&source, 2);
        let slot = s.add(info, source, 4).unwrap();
        let swaps = run(&mut s, &[Some(0)], 4);
        assert_eq!(s.resident_top(slot), Some(2), "never above the floor");
        assert_eq!(s.wanted(slot), Some(2));
        assert_eq!(swaps.len(), 1);
    }

    #[test]
    fn swaps_per_update_are_capped_and_the_rest_wait() {
        let mut s = TextureStreamer::new(TextureStreamingSettings {
            max_swaps: 3,
            ..TextureStreamingSettings::with_budget(1 << 40)
        });
        let slots: Vec<Slot> = (0..8).map(|_| add(&mut s, 512)).collect();
        let words = feedback(&[Some(0); 8]);
        s.update(Some(&words), true);
        let first = s.update(Some(&words), true);
        assert_eq!(first.len(), 3);
        assert!(s.is_busy());
        let second = s.update(Some(&words), true);
        assert_eq!(second.len(), 3);
        let rest = s.finish();
        assert_eq!(rest.len(), 2, "finish takes the rest with no cap");
        for slot in slots {
            assert_eq!(s.resident_top(slot), Some(0));
        }
        let order: Vec<Slot> = first
            .iter()
            .chain(&second)
            .chain(&rest)
            .map(|s| s.slot)
            .collect();
        assert_eq!(order, [0, 1, 2, 3, 4, 5, 6, 7], "slot order");
    }

    #[test]
    fn in_flight_and_waiting_reads_count_against_the_budget() {
        let one = info(&texture(1024), 0);
        let budget = one.bytes_from(0) + one.bytes_from(3);
        let mut s = TextureStreamer::new(TextureStreamingSettings {
            max_swaps: 0,
            ..TextureStreamingSettings::with_budget(budget)
        });
        let a = add(&mut s, 1024);
        let b = add(&mut s, 1024);
        let words = feedback(&[Some(0), Some(0)]);
        s.update(Some(&words), true);
        s.update(Some(&words), true);
        // a's read arrived and waits for a swap that cannot happen this update: b still only
        // gets what is left after it.
        assert!(s.committed_bytes() <= budget);
        assert_eq!(s.resident_top(a), Some(3));
        assert_eq!(s.resident_top(b), Some(3));
        s.set_settings(TextureStreamingSettings::with_budget(budget));
        let swaps = s.update(Some(&words), true);
        assert_eq!(swaps.len(), 1);
        assert_eq!(s.resident_top(a), Some(0));
        assert_eq!(s.resident_top(b), Some(3));
        assert!(s.committed_bytes() <= budget);
    }

    #[test]
    fn the_same_feedback_gives_the_same_residency() {
        let script: Vec<Vec<Option<u32>>> = (0..24)
            .map(|frame: u32| {
                (0..12u32)
                    .map(|t| (!(t * 7 + frame).is_multiple_of(5)).then_some((t + frame / 4) % 4))
                    .collect()
            })
            .collect();
        let trace = || {
            let budget = 9 * info(&texture(1024), 0).bytes_from(1);
            let mut s = streamer(budget);
            for _ in 0..12 {
                add(&mut s, 1024);
            }
            let mut out = Vec::new();
            for wants in &script {
                for swap in s.update(Some(&feedback(wants)), true) {
                    out.push((swap.slot, swap.top, swap.levels.len()));
                }
                assert!(s.committed_bytes() <= budget);
            }
            out
        };
        let first = trace();
        assert!(!first.is_empty());
        assert_eq!(first, trace());
    }

    /// A scene of thousands of textures that all want more than the budget holds costs an
    /// update a walk or two of them, not a walk per texture.
    #[test]
    fn thousands_of_textures_wanting_more_update_quickly() {
        let source = texture(256);
        let info = info(&source, 0);
        let count = 4000;
        let mut s = streamer(info.bytes_from(1) * count as u64);
        for _ in 0..count {
            s.add(info.clone(), Arc::clone(&source), 1).unwrap();
        }
        let words = feedback(&vec![Some(0); count]);
        s.update(Some(&words), true);
        let started = std::time::Instant::now();
        for _ in 0..4 {
            s.update(Some(&words), true);
        }
        let elapsed = started.elapsed();
        assert!(s.committed_bytes() <= s.settings().budget_bytes);
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "four updates of {count} textures took {elapsed:?}"
        );
    }

    #[test]
    fn slots_are_reused_lowest_first() {
        let mut s = streamer(MIB);
        let slots: Vec<Slot> = (0..4).map(|_| add(&mut s, 256)).collect();
        assert_eq!(slots, [0, 1, 2, 3]);
        s.remove(2);
        s.remove(0);
        assert_eq!(add(&mut s, 256), 0);
        assert_eq!(add(&mut s, 256), 2);
        assert_eq!(add(&mut s, 256), 4);
        assert_eq!(s.slot_span(), 5);
    }

    #[test]
    fn a_failed_read_leaves_the_texture_as_it_was() {
        let mut s = streamer(64 * MIB);
        let source = texture(512);
        let info = info(&source, 0);
        let broken = Arc::new((*source).clone().with_pack_base("no/such/texture"));
        let slot = s.add(info, broken, 2).unwrap();
        let swaps = run(&mut s, &[Some(0)], 4);
        assert!(swaps.is_empty());
        assert_eq!(s.resident_top(slot), Some(2));
        assert!(s.is_settled());
    }
}
