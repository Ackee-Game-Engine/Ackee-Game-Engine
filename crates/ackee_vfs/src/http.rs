//! An [`Http`] source: a `.ackpak` served over HTTP, mounted like a local pack.
//!
//! The web player has no file system, so its content pack arrives from the page's origin. The
//! pack is small enough to hold in memory (a browser cannot read parts of a file on demand
//! anyway), so this fetches the whole thing once, reports progress while it arrives, and then
//! serves reads from it exactly as [`Pack`] does. Gameplay paths never change.
//!
//! ```no_run
//! # async fn example() -> Result<(), String> {
//! let progress = ackee_vfs::http::Progress::default();
//! let pack = ackee_vfs::http::fetch_pack("blaster.ackpak", &progress).await?;
//! ackee_vfs::mount("content", pack);
//! # Ok(())
//! # }
//! ```
//!
//! Progress is shared with whoever is drawing the loading screen: [`Progress::fraction`] is
//! `None` until the response says how long it is (a server that streams without a
//! `Content-Length` never gives a total, and the loading screen should say "loading", not "0%").

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::pack::Pack;

/// How much of a download has arrived, shared between the fetch and whatever draws it.
#[derive(Debug, Default)]
pub struct Progress {
    received: AtomicU64,
    total: AtomicU64,
    done: AtomicBool,
}

impl Progress {
    /// Bytes received so far.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// The download's length, if the response declared one.
    pub fn total(&self) -> Option<u64> {
        match self.total.load(Ordering::Relaxed) {
            0 => None,
            total => Some(total),
        }
    }

    /// How far along the download is, from 0 to 1, or `None` when the length is unknown.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total()?;
        Some((self.received() as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// Whether everything has arrived.
    pub fn is_done(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }

    pub(crate) fn set_total(&self, total: u64) {
        self.total.store(total, Ordering::Relaxed);
    }

    pub(crate) fn add_received(&self, bytes: u64) {
        self.received.fetch_add(bytes, Ordering::Relaxed);
    }

    pub(crate) fn finish(&self) {
        self.done.store(true, Ordering::Relaxed);
    }
}

/// Downloads a `.ackpak` from `url` and opens it as a pack, reporting progress as it arrives.
///
/// `url` is resolved against the page, so a game served with its pack beside it passes
/// `"blaster.ackpak"`.
#[cfg(target_arch = "wasm32")]
pub async fn fetch_pack(url: &str, progress: &Progress) -> Result<Pack, String> {
    let bytes = fetch(url, progress).await?;
    Pack::from_bytes(bytes).map_err(|e| format!("`{url}` is not a content pack: {e}"))
}

/// Fetches a whole file, filling in `progress` as the body streams in.
#[cfg(target_arch = "wasm32")]
pub async fn fetch(url: &str, progress: &Progress) -> Result<Vec<u8>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or("no window to fetch from")?;
    let response: web_sys::Response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(|e| format!("cannot fetch `{url}`: {}", error_text(&e)))?
        .dyn_into()
        .map_err(|_| format!("fetching `{url}` did not answer with a response"))?;
    if !response.ok() {
        return Err(format!(
            "cannot fetch `{url}`: {} {}",
            response.status(),
            response.status_text()
        ));
    }
    if let Some(length) = response
        .headers()
        .get("content-length")
        .ok()
        .flatten()
        .and_then(|value| value.parse::<u64>().ok())
    {
        progress.set_total(length);
    }

    // Read the body in chunks so a large pack shows progress instead of freezing the page.
    let mut bytes = Vec::new();
    match response.body() {
        Some(body) => {
            let reader: web_sys::ReadableStreamDefaultReader = body
                .get_reader()
                .dyn_into()
                .map_err(|_| "the response body cannot be read in chunks".to_string())?;
            loop {
                let chunk = JsFuture::from(reader.read())
                    .await
                    .map_err(|e| format!("cannot read `{url}`: {}", error_text(&e)))?;
                let done = js_sys::Reflect::get(&chunk, &"done".into())
                    .ok()
                    .and_then(|done| done.as_bool())
                    .unwrap_or(true);
                if done {
                    break;
                }
                let value = js_sys::Reflect::get(&chunk, &"value".into())
                    .map_err(|e| format!("cannot read `{url}`: {}", error_text(&e)))?;
                let array = js_sys::Uint8Array::new(&value);
                let start = bytes.len();
                bytes.resize(start + array.length() as usize, 0);
                array.copy_to(&mut bytes[start..]);
                progress.add_received(array.length() as u64);
            }
        }
        // A response without a body stream (a cached empty file, say) still has its bytes.
        None => {
            let buffer = JsFuture::from(
                response
                    .array_buffer()
                    .map_err(|e| format!("cannot read `{url}`: {}", error_text(&e)))?,
            )
            .await
            .map_err(|e| format!("cannot read `{url}`: {}", error_text(&e)))?;
            bytes = js_sys::Uint8Array::new(&buffer).to_vec();
            progress.add_received(bytes.len() as u64);
        }
    }
    progress.set_total(bytes.len() as u64);
    progress.finish();
    Ok(bytes)
}

/// A JS error's message, for an error string.
#[cfg(target_arch = "wasm32")]
fn error_text(value: &wasm_bindgen::JsValue) -> String {
    value
        .as_string()
        .or_else(|| {
            js_sys::Reflect::get(value, &"message".into())
                .ok()?
                .as_string()
        })
        .unwrap_or_else(|| "network error".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_unknown_until_the_length_is() {
        let progress = Progress::default();
        assert_eq!(progress.total(), None);
        assert_eq!(progress.fraction(), None);
        assert!(!progress.is_done());

        progress.set_total(100);
        progress.add_received(25);
        assert_eq!(progress.fraction(), Some(0.25));
        progress.add_received(25);
        assert_eq!(progress.received(), 50);

        // A server that sends more than it promised still reports a full bar, not 120%.
        progress.add_received(70);
        assert_eq!(progress.fraction(), Some(1.0));
        progress.finish();
        assert!(progress.is_done());
    }
}
