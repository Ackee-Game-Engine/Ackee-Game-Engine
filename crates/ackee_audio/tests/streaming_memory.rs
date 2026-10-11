//! Phase 39b: a long track that streams holds a fixed amount of memory while it plays, from a
//! file on the disk or from a pack, however long the track is.
//!
//! An allocator of the test's own counts the bytes live in the whole process, the decoding
//! thread's included, and keeps the most there ever were. The track is played to its end on
//! kira's mock device, so every byte of it is read and decoded on the way.

#![expect(
    unsafe_code,
    reason = "a global allocator of the test's own, which counts what it hands to the system's"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use kira::backend::mock::{MockBackend, MockBackendSettings};
use kira::sound::PlaybackState;
use kira::{AudioManager, AudioManagerSettings};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed straight to the system allocator; the counters only add up the
// sizes it was asked for.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds `alloc`'s contract, which is `System`'s.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: as above.
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            if new_size >= layout.size() {
                let live = LIVE.fetch_add(new_size - layout.size(), Ordering::Relaxed) + new_size
                    - layout.size();
                PEAK.fetch_max(live, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        moved
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The most bytes live above where they were when `f` started, while it ran.
fn peak_during(f: impl FnOnce()) -> usize {
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    f();
    PEAK.load(Ordering::Relaxed).saturating_sub(base)
}

const RATE: u32 = 8_000;
/// Ten minutes: 9.6 MB of 16-bit samples.
const SECONDS: u32 = 600;

fn long_track(dir: &Path) -> PathBuf {
    let samples: Vec<f32> = (0..RATE * SECONDS).map(|i| tone(i) * 0.5).collect();
    let path = dir.join("long.wav");
    ackee_audio::write_wav(&path, RATE, &samples).unwrap();
    path
}

/// A tone with a little movement in it, so no stretch of the file is like another.
fn tone(i: u32) -> f32 {
    let t = i as f32 / RATE as f32;
    (t * 220.0 * std::f32::consts::TAU + (t * 0.3).sin() * 4.0).sin()
}

/// The mock device: a sound mixed when the test says, a buffer at a time.
fn device() -> AudioManager<MockBackend> {
    AudioManager::<MockBackend>::new(AudioManagerSettings {
        backend_settings: MockBackendSettings { sample_rate: RATE },
        internal_buffer_size: 4_096,
        ..Default::default()
    })
    .unwrap()
}

/// Plays the track at `path` to its end on `manager`. False if it did not end by the deadline.
fn play_to_the_end(manager: &mut AudioManager<MockBackend>, path: &Path) -> bool {
    let data = ackee_audio::open_streaming(path).expect("it opens");
    let handle = manager.play(data).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        manager.backend_mut().on_start_processing();
        manager.backend_mut().process();
        if handle.state() == PlaybackState::Stopped {
            return true;
        }
        // Room for the decoding thread, which fills a ring of 16,384 frames ahead.
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

#[test]
fn a_long_streamed_track_holds_a_fixed_amount_of_memory() {
    let dir = std::env::temp_dir().join(format!("ackee_audio_stream_mem_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let on_disk = long_track(&dir);
    let file_size = std::fs::metadata(&on_disk).unwrap().len() as usize;
    assert!(file_size > 9_000_000, "{file_size}");

    // The same file in a pack on the disk, stored as it is, mounted where nothing is.
    let pack_path = dir.join("game.ackpak");
    {
        let mut writer = ackee_vfs::PackWriter::new();
        writer
            .add("music/long.wav", std::fs::read(&on_disk).unwrap(), false)
            .unwrap();
        writer.write(&pack_path).unwrap();
    }
    let root = dir.join("content");
    ackee_vfs::mount(&root, ackee_vfs::Pack::open(&pack_path).unwrap());
    let packed = root.join("music/long.wav");

    // The measure itself: reading the file whole costs at least the file.
    let whole = peak_during(|| {
        let bytes = ackee_vfs::read(&packed).unwrap();
        assert_eq!(bytes.len(), file_size);
    });
    assert!(whole >= file_size, "{whole}");

    for path in [&on_disk, &packed] {
        // The device's own buffers are made before the measure starts: what is measured is
        // what playing the track adds.
        let mut manager = device();
        let mut ended = false;
        let peak = peak_during(|| ended = play_to_the_end(&mut manager, path));
        assert!(ended, "{} played to its end", path.display());
        eprintln!(
            "{}: at most {peak} bytes more while a {file_size}-byte track played",
            path.display()
        );
        // A ring of 16,384 decoded frames (128 KiB), the decoder's packets and the reader's
        // buffers: under half a megabyte, against a file of nearly ten.
        assert!(
            peak < 512 * 1024,
            "{}: {peak} bytes at most while a {file_size}-byte track played",
            path.display()
        );
    }
    ackee_vfs::unmount(&root);
    let _ = std::fs::remove_dir_all(&dir);
}
