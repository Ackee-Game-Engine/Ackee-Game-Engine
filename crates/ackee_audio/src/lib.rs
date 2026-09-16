//! Audio playback (kira).
//!
//! [`Audio`] is a world resource. Playback runs on a dedicated audio thread that owns
//! the kira manager, so the resource itself is `Send + Sync`. When no audio device is
//! available (CI, headless runs) or [`Audio::silent`] is used, sounds are recorded
//! but not played.
//!
//! A browser has neither threads nor audio before the player has touched the page, so a web
//! build mixes on the main thread and starts on the first gesture; see [`web`].

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{Receiver, channel};

use kira::Decibels;
use kira::sound::static_sound::StaticSoundData;
#[cfg(not(target_arch = "wasm32"))]
use kira::{AudioManager, AudioManagerSettings, DefaultBackend};

#[cfg(target_arch = "wasm32")]
mod web;

/// A sound that was requested, in order (useful for tests and replays).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayedSound {
    pub path: PathBuf,
    pub volume: f32,
}

/// A web build never sends one of these: it has no audio thread, and mixes in place.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum Command {
    Play { path: PathBuf, volume: f32 },
    Shutdown,
}

pub struct Audio {
    sender: Option<Sender<Command>>,
    thread: Option<std::thread::JoinHandle<()>>,
    played: Vec<PlayedSound>,
    /// The browser's output, which has no thread to live on.
    #[cfg(target_arch = "wasm32")]
    web: Option<web::WebAudio>,
}

impl std::fmt::Debug for Audio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Audio")
            .field("output", &self.sender.is_some())
            .field("played", &self.played.len())
            .finish()
    }
}

impl Audio {
    /// Starts audio output on the default device, falling back to silent if unavailable.
    ///
    /// In a browser this only arranges for output to start at the first user gesture; until
    /// then sounds are recorded and not heard.
    #[cfg(target_arch = "wasm32")]
    pub fn new() -> Self {
        Self {
            sender: None,
            thread: None,
            played: Vec::new(),
            web: Some(web::WebAudio::waiting()),
        }
    }

    /// Starts audio output on the default device, falling back to silent if unavailable.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new() -> Self {
        let (sender, receiver) = channel();
        let (ready_send, ready_recv) = channel();
        let thread = std::thread::Builder::new()
            .name("ackee-audio".into())
            .spawn(move || audio_thread(receiver, ready_send))
            .ok();
        match (thread, ready_recv.recv()) {
            (Some(thread), Ok(true)) => Self {
                sender: Some(sender),
                thread: Some(thread),
                played: Vec::new(),
            },
            (thread, _) => {
                if let Some(thread) = thread {
                    let _ = thread.join();
                }
                Self::silent()
            }
        }
    }

    /// Records sounds without playing them.
    pub fn silent() -> Self {
        Self {
            sender: None,
            thread: None,
            played: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            web: None,
        }
    }

    /// Whether sounds reach an audio device.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_output(&self) -> bool {
        self.sender.is_some()
    }

    /// Whether sounds reach an audio device. In a browser this is false until the first user
    /// gesture lets the page start audio.
    #[cfg(target_arch = "wasm32")]
    pub fn has_output(&self) -> bool {
        self.web.as_ref().is_some_and(web::WebAudio::started)
    }

    /// Starts browser audio once the page has seen a user gesture. The engine calls this every
    /// frame; it does nothing anywhere else.
    pub fn poll_unlock(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = &mut self.web {
            web.poll_unlock();
        }
    }

    /// Plays a sound file (WAV). `volume` is linear (1.0 = unchanged).
    pub fn play(&mut self, path: impl AsRef<Path>, volume: f32) {
        let path = path.as_ref().to_path_buf();
        self.played.push(PlayedSound {
            path: path.clone(),
            volume,
        });
        #[cfg(target_arch = "wasm32")]
        if let Some(web) = &mut self.web {
            web.play(&path, volume);
        }
        if let Some(sender) = &self.sender {
            let _ = sender.send(Command::Play { path, volume });
        }
    }

    pub fn played(&self) -> &[PlayedSound] {
        &self.played
    }
}

impl Default for Audio {
    fn default() -> Self {
        Self::silent()
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Command::Shutdown);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn audio_thread(commands: Receiver<Command>, ready: Sender<bool>) {
    let mut manager = match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
        Ok(manager) => manager,
        Err(error) => {
            ackee_core::log::warn!(%error, "no audio output device; sounds will be silent");
            let _ = ready.send(false);
            return;
        }
    };
    let _ = ready.send(true);
    let mut cache: HashMap<PathBuf, StaticSoundData> = HashMap::new();
    while let Ok(command) = commands.recv() {
        match command {
            Command::Play { path, volume } => {
                let data = match cache.get(&path) {
                    Some(data) => data.clone(),
                    None => match load_sound(&path) {
                        Ok(data) => {
                            cache.insert(path.clone(), data.clone());
                            data
                        }
                        Err(error) => {
                            ackee_core::log::error!(%error, path = %path.display(), "cannot load sound");
                            continue;
                        }
                    },
                };
                if let Err(error) = manager.play(data.volume(linear_to_decibels(volume))) {
                    ackee_core::log::warn!(%error, "cannot play sound");
                }
            }
            Command::Shutdown => break,
        }
    }
}

/// Decodes a sound from a mounted pack or the disk.
pub(crate) fn load_sound(path: &Path) -> Result<StaticSoundData, String> {
    let bytes = ackee_vfs::read(path).map_err(|e| e.to_string())?;
    StaticSoundData::from_cursor(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())
}

pub(crate) fn linear_to_decibels(volume: f32) -> Decibels {
    if volume <= 0.0 {
        Decibels::SILENCE
    } else {
        Decibels(20.0 * volume.log10())
    }
}

/// Writes a 16-bit mono PCM WAV file.
pub fn write_wav(path: &Path, sample_rate: u32, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_audio_records_requests() {
        let mut audio = Audio::silent();
        assert!(!audio.has_output());
        audio.play("sounds/pickup.wav", 0.5);
        assert_eq!(
            audio.played(),
            [PlayedSound {
                path: "sounds/pickup.wav".into(),
                volume: 0.5
            }]
        );
    }

    #[test]
    fn generated_wav_decodes() {
        let path = std::env::temp_dir().join(format!("ackee-audio-{}.wav", std::process::id()));
        let samples: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        write_wav(&path, 44_100, &samples).unwrap();
        let data = StaticSoundData::from_file(&path).expect("kira decodes the WAV");
        assert_eq!(data.sample_rate, 44_100);
        assert_eq!(data.frames.len(), 4410);
    }

    #[test]
    fn volume_conversion() {
        assert_eq!(linear_to_decibels(1.0), Decibels(0.0));
        assert!((linear_to_decibels(0.5).0 + 6.02).abs() < 0.01);
        assert_eq!(linear_to_decibels(0.0), Decibels::SILENCE);
    }
}
