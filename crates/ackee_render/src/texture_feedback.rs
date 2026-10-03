//! Texture streaming's feedback on the GPU (Phase 28i, ADR 0068): the buffer the material
//! shaders write the levels they sampled into, and the ring of buffers it is read back through.
//!
//! The material shaders, built with `TEXTURE_FEEDBACK` (only once a texture streams), write one
//! word per streamed texture: `32 - level` of the finest level one pixel in sixteen of the main
//! camera's forward pass sampled, by `atomicMax` (`common/material.wgsl`). The frame half
//! clears the words in use as the frame starts, copies them into a free readback buffer at the
//! end of the frame, and maps it once the frame is submitted. The assets half takes frame F's
//! words while it reads frame F + 2 ([`FeedbackRing::take`]): two frames is long enough for the
//! map to have finished on any GPU worth streaming for, and with deterministic streaming the
//! take waits for exactly that frame's words, so what a run streams follows the frame counter
//! and not the GPU's timing.
//!
//! The ring is shared between the halves behind locks, never borrowed across them: a buffer is
//! written by the frame half only while it is free, mapped by the frame half only after the
//! submit that filled it, and read and unmapped by the assets half only once mapped.

use std::sync::{Arc, Mutex};

/// Readback buffers in the ring: the frame being read back two frames late, the one after it,
/// the one being drawn, and one to spare for a GPU that is a frame behind.
const RING: usize = 4;

/// Where one readback buffer is in its round trip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Free,
    /// Copied into by frame `frame`'s commands, which have not been submitted yet.
    Recorded {
        frame: u64,
        words: u32,
    },
    /// Submitted and asked to map.
    Mapping {
        frame: u64,
        words: u32,
    },
    Ready {
        frame: u64,
        words: u32,
    },
    /// The map failed (a lost device): the frame's feedback is gone.
    Failed {
        frame: u64,
    },
}

struct Slot {
    buffer: wgpu::Buffer,
    state: Mutex<SlotState>,
}

impl Slot {
    fn lock(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The feedback buffer and its readback ring, shared by both halves.
pub(crate) struct FeedbackRing {
    /// What the material bind groups bind at binding 13.
    words: wgpu::Buffer,
    /// The readback buffers, made when the first frame asks for feedback.
    slots: std::sync::OnceLock<Vec<Slot>>,
}

impl std::fmt::Debug for FeedbackRing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FeedbackRing")
            .field("slots", &self.slots().len())
            .finish_non_exhaustive()
    }
}

impl FeedbackRing {
    /// The buffer and ring for `capacity` textures. The readback buffers are made when the
    /// first frame asks for feedback, so a renderer that never streams pays for the words
    /// alone.
    pub fn new(device: &wgpu::Device, capacity: u32) -> Arc<Self> {
        let bytes = u64::from(capacity.max(2)) * 4;
        let words = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee texture feedback"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Arc::new(Self {
            words,
            slots: std::sync::OnceLock::new(),
        })
    }

    /// The readback buffers, none until the first frame asked for feedback.
    fn slots(&self) -> &[Slot] {
        self.slots.get().map_or(&[], Vec::as_slice)
    }

    /// The buffer the material shaders write.
    pub fn words(&self) -> &wgpu::Buffer {
        &self.words
    }

    /// Bytes a frame's `words` take, rounded so a map's range is aligned.
    fn bytes(words: u32) -> u64 {
        u64::from(words.max(1).next_multiple_of(2)) * 4
    }

    /// Clears the words a frame will use: a queued write, which lands before the frame's
    /// first command.
    pub fn clear(&self, queue: &wgpu::Queue, words: u32) {
        let bytes = Self::bytes(words).min(self.words.size());
        queue.write_buffer(&self.words, 0, &vec![0; bytes as usize]);
    }

    /// Copies the words out at the end of frame `frame`, into the first free readback buffer.
    /// A frame that finds none -- a GPU four frames behind -- loses its feedback, which only
    /// delays what it would have read.
    pub fn record(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: u64,
        words: u32,
    ) {
        let bytes = Self::bytes(words).min(self.words.size());
        let slots = self.slots.get_or_init(|| {
            (0..RING)
                .map(|_| Slot {
                    buffer: device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("ackee texture feedback readback"),
                        size: self.words.size(),
                        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }),
                    state: Mutex::new(SlotState::Free),
                })
                .collect()
        });
        for slot in slots {
            let mut state = slot.lock();
            if *state == SlotState::Free {
                encoder.copy_buffer_to_buffer(&self.words, 0, &slot.buffer, 0, bytes);
                *state = SlotState::Recorded { frame, words };
                return;
            }
        }
    }

    /// Asks for what [`FeedbackRing::record`] copied to be mapped, once the frame has been
    /// submitted.
    pub fn submitted(self: &Arc<Self>) {
        for (index, slot) in self.slots().iter().enumerate() {
            let mut state = slot.lock();
            let SlotState::Recorded { frame, words } = *state else {
                continue;
            };
            *state = SlotState::Mapping { frame, words };
            drop(state);
            let ring = Arc::clone(self);
            slot.buffer
                .slice(..Self::bytes(words))
                .map_async(wgpu::MapMode::Read, move |result| {
                    *ring.slots()[index].lock() = match result {
                        Ok(()) => SlotState::Ready { frame, words },
                        Err(_) => SlotState::Failed { frame },
                    };
                });
        }
    }

    /// Frame `frame`'s words, if they have arrived: with `wait`, waits for them if that frame
    /// copied any. Older frames' buffers are let go of, read or not.
    pub fn take(&self, device: &wgpu::Device, frame: u64, wait: bool) -> Option<Vec<u32>> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let mut pending = false;
            let mut found = None;
            for slot in self.slots() {
                let mut state = slot.lock();
                match *state {
                    SlotState::Ready { frame: f, words } if f <= frame => {
                        if f == frame {
                            if let Ok(view) = slot.buffer.get_mapped_range(..Self::bytes(words)) {
                                let all: &[u32] = bytemuck::cast_slice(&view);
                                found = Some(all[..words as usize].to_vec());
                            }
                        }
                        slot.buffer.unmap();
                        *state = SlotState::Free;
                    }
                    SlotState::Failed { frame: f } if f <= frame => *state = SlotState::Free,
                    SlotState::Mapping { frame: f, .. } | SlotState::Recorded { frame: f, .. }
                        if f == frame =>
                    {
                        pending = true;
                    }
                    _ => {}
                }
            }
            if found.is_some() || !pending || !wait || std::time::Instant::now() > deadline {
                return found;
            }
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_millis(100)),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_covers_whole_aligned_words() {
        assert_eq!(FeedbackRing::bytes(0), 8);
        assert_eq!(FeedbackRing::bytes(3), 16, "an even number of words");
        assert_eq!(FeedbackRing::bytes(4), 16);
    }
}
