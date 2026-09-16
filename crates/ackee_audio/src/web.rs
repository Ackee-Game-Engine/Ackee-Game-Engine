//! Audio in a browser: kira on the main thread, started by the first user gesture.
//!
//! Two things differ from a native build. There is no audio thread -- a web build has one
//! thread -- so the kira manager lives in the [`Audio`](crate::Audio) resource and mixes from
//! the audio callback the browser drives. And a page may not start audio before the player has
//! interacted with it: an `AudioContext` created earlier is suspended, and stays suspended even
//! once the game is running, which sounds exactly like broken audio.
//!
//! So the manager is not created with the game. A listener on the document waits for the first
//! pointer, key or touch event and sets a flag; the engine's audio system calls
//! [`Audio::poll_unlock`](crate::Audio::poll_unlock) every frame, and the manager is created
//! inside that first gesture's turn of the event loop, when the browser allows it. Sounds
//! played before then are recorded (so replays and tests still see them) but not heard.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use kira::sound::static_sound::StaticSoundData;
use kira::{AudioManager, AudioManagerSettings, DefaultBackend};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

/// Set by the first user gesture on the page.
static GESTURED: AtomicBool = AtomicBool::new(false);
/// Whether the listeners are installed (they are installed once per page).
static LISTENING: AtomicBool = AtomicBool::new(false);

/// The events a browser counts as "the player interacted with the page".
const GESTURES: [&str; 3] = ["pointerdown", "keydown", "touchend"];

/// Kira on the main thread, once the page is allowed to make noise.
pub(crate) struct WebAudio {
    manager: Option<AudioManager<DefaultBackend>>,
    cache: HashMap<PathBuf, StaticSoundData>,
}

impl std::fmt::Debug for WebAudio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebAudio")
            .field("started", &self.manager.is_some())
            .finish()
    }
}

impl WebAudio {
    /// Waits for a gesture, listening for one.
    pub(crate) fn waiting() -> Self {
        listen_for_gesture();
        Self {
            manager: None,
            cache: HashMap::new(),
        }
    }

    /// Whether sound is actually being mixed yet.
    pub(crate) fn started(&self) -> bool {
        self.manager.is_some()
    }

    /// Starts the manager once the page has seen a gesture. Cheap to call every frame.
    pub(crate) fn poll_unlock(&mut self) {
        if self.manager.is_some() || !GESTURED.load(Ordering::Relaxed) {
            return;
        }
        match AudioManager::<DefaultBackend>::new(AudioManagerSettings::default()) {
            Ok(manager) => {
                ackee_core::log::info!("audio started");
                self.manager = Some(manager);
            }
            Err(error) => {
                // Don't try again every frame for the rest of the session.
                GESTURED.store(false, Ordering::Relaxed);
                ackee_core::log::warn!(%error, "cannot start audio; the game stays silent");
            }
        }
    }

    pub(crate) fn play(&mut self, path: &Path, volume: f32) {
        let Some(manager) = &mut self.manager else {
            return;
        };
        let data = match self.cache.get(path) {
            Some(data) => data.clone(),
            None => match crate::load_sound(path) {
                Ok(data) => {
                    self.cache.insert(path.to_owned(), data.clone());
                    data
                }
                Err(error) => {
                    ackee_core::log::error!(%error, path = %path.display(), "cannot load sound");
                    return;
                }
            },
        };
        if let Err(error) = manager.play(data.volume(crate::linear_to_decibels(volume))) {
            ackee_core::log::warn!(%error, "cannot play sound");
        }
    }
}

/// Watches the document for the first gesture. The listeners stay: they cost nothing, and
/// removing them would need the closures kept alive for no reason.
fn listen_for_gesture() {
    if LISTENING.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    for event in GESTURES {
        let callback = Closure::<dyn FnMut()>::new(move || GESTURED.store(true, Ordering::Relaxed));
        if document
            .add_event_listener_with_callback(event, callback.as_ref().unchecked_ref())
            .is_ok()
        {
            callback.forget();
        }
    }
}
