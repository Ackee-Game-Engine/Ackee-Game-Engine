//! The clipboard gameplay copies to and pastes from (ABI 1.51, Phase 70d).
//!
//! [`Clipboard`] is a world resource. The engine holds the last text set on it, so a headless
//! run, a server or a test copies and pastes inside the run; the windowed player makes it with
//! [`Clipboard::system`], which reaches the operating system's clipboard (`arboard`, which the
//! editor's egui already uses; UIKit's pasteboard on iOS and iPadOS) and falls back to the held text where the system has none or
//! refuses. What a paste reads from the system is the player's machine, not the frame's input,
//! so it is not recorded with the input.

/// The clipboard as gameplay sees it: the engine's own text, and the system's where the
/// player's window gave it one.
#[derive(Default)]
pub struct Clipboard {
    /// The text last set, which a paste reads where the system answers nothing.
    held: String,
    #[cfg(not(target_arch = "wasm32"))]
    system: Option<System>,
}

/// The operating system's clipboard: `arboard` on the desktop.
#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
struct System(std::sync::Mutex<arboard::Clipboard>);

#[cfg(not(any(target_arch = "wasm32", target_os = "ios")))]
impl System {
    fn new() -> Result<Self, String> {
        arboard::Clipboard::new()
            .map(|clipboard| Self(std::sync::Mutex::new(clipboard)))
            .map_err(|error| error.to_string())
    }

    fn text(&self) -> Option<String> {
        self.0.lock().ok()?.get_text().ok()
    }

    fn set_text(&self, text: &str) -> Result<(), String> {
        let mut clipboard = self.0.lock().map_err(|error| error.to_string())?;
        clipboard.set_text(text).map_err(|error| error.to_string())
    }
}

/// The operating system's clipboard: UIKit's general pasteboard on iOS and iPadOS.
#[cfg(target_os = "ios")]
struct System(crate::pasteboard::Pasteboard);

#[cfg(target_os = "ios")]
impl System {
    fn new() -> Result<Self, String> {
        crate::pasteboard::Pasteboard::new()
            .map(Self)
            .ok_or_else(|| "UIKit has no UIPasteboard".to_owned())
    }

    fn text(&self) -> Option<String> {
        self.0.text()
    }

    fn set_text(&self, text: &str) -> Result<(), String> {
        self.0.set_text(text).map_err(str::to_owned)
    }
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clipboard")
            .field("held", &self.held)
            .field("system", &self.is_system())
            .finish()
    }
}

impl Clipboard {
    /// The engine's clipboard alone: copies and pastes inside the run.
    pub fn held() -> Self {
        Self::default()
    }

    /// The operating system's clipboard, for the player's window; the engine's alone where the
    /// system has none to give (a headless machine, a Linux box without a display).
    pub fn system() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            match System::new() {
                Ok(system) => {
                    return Self {
                        held: String::new(),
                        system: Some(system),
                    };
                }
                Err(error) => {
                    ackee_core::log::warn!(%error, "no system clipboard: copies stay in the game");
                }
            }
        }
        Self::default()
    }

    /// Whether it reaches the operating system's clipboard.
    pub fn is_system(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.system.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// The text a paste takes: the system's where it has text, else what was last set here.
    pub fn text(&self) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(text) = self.system.as_ref().and_then(System::text) {
            return text;
        }
        self.held.clone()
    }

    /// Copies `text`: held here, and handed to the system's clipboard where there is one.
    pub fn set_text(&mut self, text: &str) {
        self.held = text.to_owned();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(system) = &self.system
            && let Err(error) = system.set_text(text)
        {
            ackee_core::log::warn!(%error, "the system clipboard refused the copy");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_holds_what_was_copied_without_a_system_clipboard() {
        let mut clipboard = Clipboard::held();
        assert!(!clipboard.is_system());
        assert_eq!(clipboard.text(), "");
        clipboard.set_text("日本 and more");
        assert_eq!(clipboard.text(), "日本 and more");
        clipboard.set_text("");
        assert_eq!(clipboard.text(), "");
    }
}
